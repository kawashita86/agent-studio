//! The pull request flow: parsers, log trimming and the runner against a stand-in `gh`.

use pretty_assertions::assert_eq;

use super::*;

const PR: &str = r#"{"number":12,"title":"Add login","state":"OPEN","isDraft":false,
 "url":"https://github.com/o/r/pull/12","baseRefName":"main","headRefName":"feat/login",
 "headRefOid":"0123456789012345678901234567890123456789","mergeable":"MERGEABLE",
 "mergeStateStatus":"BLOCKED","reviewDecision":"REVIEW_REQUIRED","somethingNew":{"a":1},
 "statusCheckRollup":[
  {"__typename":"CheckRun","name":"test","workflowName":"CI","status":"COMPLETED","conclusion":"FAILURE",
   "startedAt":"2026-12-01T10:00:00Z","detailsUrl":"https://github.com/o/r/actions/runs/5/job/6"},
  {"__typename":"CheckRun","name":"test","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS",
   "startedAt":"2026-12-01T11:00:00Z","detailsUrl":"https://github.com/o/r/actions/runs/7/job/8"},
  {"__typename":"CheckRun","name":"lint","workflowName":"CI","status":"QUEUED","conclusion":"",
   "startedAt":"0001-01-01T00:00:00Z"},
  {"__typename":"CheckRun","name":"docs","status":"COMPLETED","conclusion":"SKIPPED"},
  {"__typename":"StatusContext","context":"ci/other","state":"ERROR","targetUrl":"https://ci.example/1"},
  {"__typename":"Mystery"}
 ]}"#;

#[test]
fn parses_a_pull_request_tolerantly() {
    let pr = parse_branch_pr(PR).unwrap();
    assert_eq!((pr.number, pr.base_ref.as_str()), (12, "main"));
    assert_eq!(pr.merge_state_status, "BLOCKED");
    let checks: Vec<_> = pr
        .checks
        .iter()
        .map(|c| (c.name.as_str(), c.bucket))
        .collect();
    assert_eq!(
        checks,
        vec![
            ("test", GitCheckBucket::Pass),
            ("lint", GitCheckBucket::Pending),
            ("docs", GitCheckBucket::Skipping),
            ("ci/other", GitCheckBucket::Fail),
        ]
    );
    assert_eq!(
        pr.checks[0].link.as_deref().unwrap().rsplit('/').next(),
        Some("8")
    );

    let bare = parse_branch_pr(r#"{"number":1,"statusCheckRollup":null}"#).unwrap();
    assert!(bare.checks.is_empty() && bare.mergeable.is_empty());
    assert!(parse_branch_pr("{}").is_err());
    assert!(parse_branch_pr("oops").is_err());
}

#[test]
fn parses_the_repository() {
    let (branch, methods) = parse_repo(
        r#"{"defaultBranchRef":{"name":"develop"},"mergeCommitAllowed":false,"rebaseMergeAllowed":true,"squashMergeAllowed":true}"#,
    )
    .unwrap();
    assert_eq!(branch, "develop");
    assert_eq!(
        methods,
        vec![GitMergeMethod::Squash, GitMergeMethod::Rebase]
    );
    assert_eq!(parse_repo("{}").unwrap().1.len(), 3);
}

#[test]
fn finds_the_job_of_a_check_link() {
    let id = |l: &str| actions_job_id(l);
    assert_eq!(
        id("https://github.com/o/r/actions/runs/5/job/678?pr=1"),
        Some("678".into())
    );
    assert_eq!(id("https://github.com/o/r/actions/runs/5"), None);
    assert_eq!(id("https://github.com/o/r/actions/runs/x/job/6"), None);
    assert_eq!(id("https://ci.example/build/6"), None);
}

#[test]
fn a_log_loses_prefixes_and_escapes() {
    let log = "test\tRun tests\t\u{feff}2026-12-01T10:00:00.1234567Z \u{1b}[31mboom\u{1b}[0m\u{7}\n\
               test\tRun tests\t2026-12-01T10:00:01.0000000Z \u{1b}]8;;http://x\u{1b}\\link\n\
               plain\tline";
    assert_eq!(
        trim_log(log),
        "boom\nlink\nplain\tline".replace('\t', "    ")
    );
}

#[test]
fn a_long_log_keeps_the_part_around_the_last_error() {
    let mut log: Vec<String> = (0..300).map(|i| format!("j\ts\tline {i}")).collect();
    log[200] = "j\ts\t##[error]it broke".into();
    let out = trim_log(&log.join("\n"));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 60);
    assert_eq!(lines.last(), Some(&"line 210"));
    assert!(lines.contains(&"##[error]it broke"));

    // Without an error: the end.
    let end = trim_log(&log[..100].join("\n"));
    assert!(end.starts_with("line 40\n") && end.ends_with("line 99"));

    // The character limit never drops the error line.
    let wide = "x".repeat(400);
    let mut log: Vec<String> = (0..60).map(|_| wide.clone()).collect();
    log.insert(3, "##[error]early".into());
    let out = trim_log(&log.join("\n"));
    assert!(out.chars().count() <= 6000 && out.contains("##[error]early"));
}

#[cfg(unix)]
mod with_fake_gh {
    use std::path::{Path, PathBuf};

    use pretty_assertions::assert_eq;

    use super::*;

    const HEAD: &str = "0123456789012345678901234567890123456789";

    struct Rig {
        repo: tempfile::TempDir,
        gh: tempfile::TempDir,
        _origin: tempfile::TempDir,
        g: GitRunner,
    }

    impl Rig {
        fn dir(&self) -> &Path {
            self.repo.path()
        }
        fn answer(&self, key: &str, out: &str, err: &str, code: i32) {
            write(self.gh.path(), &format!("{key}.out"), out);
            write(self.gh.path(), &format!("{key}.err"), err);
            write(self.gh.path(), &format!("{key}.code"), &code.to_string());
        }
        fn calls(&self) -> String {
            fs::read_to_string(self.gh.path().join("calls")).unwrap_or_default()
        }
        fn remote_has(&self, branch: &str) -> bool {
            self.g.git_ok(
                self._origin.path(),
                &args![
                    "rev-parse",
                    "--verify",
                    "-q",
                    format!("refs/heads/{branch}")
                ],
            )
        }
    }

    /// A repository on `feat/login`, one commit over `main`, with a bare `origin`.
    fn rig() -> Rig {
        let (repo, g) = init_repo();
        let origin = tempfile::tempdir().unwrap();
        run(&g, origin.path(), &["init", "-q", "--bare"]);
        let url = origin.path().to_str().unwrap();
        run(&g, repo.path(), &["remote", "add", "origin", url]);
        run(&g, repo.path(), &["push", "-q", "-u", "origin", "main"]);
        run(
            &g,
            repo.path(),
            &["checkout", "-q", "-b", "feat/login", "origin/main"],
        );
        write(repo.path(), "login.txt", "x\n");
        run(&g, repo.path(), &["add", "login.txt"]);
        run(&g, repo.path(), &["commit", "-q", "-m", "Add login"]);

        let gh = tempfile::tempdir().unwrap();
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/git/tests/fake_gh.sh");
        std::os::unix::fs::symlink(script, gh.path().join("gh")).unwrap();
        let mut path = OsString::from(gh.path());
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        let g = g
            .with_path(path)
            .with_env("FAKE_GH_DIR", gh.path().as_os_str());
        Rig {
            repo,
            gh,
            _origin: origin,
            g,
        }
    }

    #[test]
    fn no_pull_request_is_an_answer_but_a_failure_is_not() {
        need_git!();
        let r = rig();
        r.answer(
            "pr-view",
            "",
            "no pull requests found for branch \"feat/login\"",
            1,
        );
        let status = r.g.pr_status(r.dir()).unwrap();
        assert_eq!(status.branch.as_deref(), Some("feat/login"));
        assert!(status.pr.is_none());
        assert!(r.calls().starts_with("pr view feat/login --json number,"));

        r.answer(
            "pr-view",
            "",
            "To get started with GitHub CLI, please run:  gh auth login",
            4,
        );
        let err = r.g.pr_status(r.dir()).unwrap_err().to_string();
        assert!(
            err.starts_with("gh is not signed in") && err.contains("gh auth login"),
            "{err}"
        );

        r.answer("pr-view", "", "error connecting to api.github.com", 1);
        let err = r.g.pr_status(r.dir()).unwrap_err().to_string();
        assert_eq!(err, "error connecting to api.github.com");

        r.answer("pr-view", PR, "", 0);
        assert_eq!(r.g.pr_status(r.dir()).unwrap().pr.unwrap().number, 12);
    }

    #[test]
    fn a_missing_gh_names_the_login_command() {
        need_git!();
        let r = rig();
        let only_git = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(which::which("git").unwrap(), only_git.path().join("git"))
            .unwrap();
        let g = isolated().with_path(only_git.path().as_os_str());
        let err = g.pr_status(r.dir()).unwrap_err().to_string();
        assert!(err.contains("gh auth login"), "{err}");
    }

    #[test]
    fn create_pushes_with_upstream_and_then_creates() {
        need_git!();
        let r = rig();
        r.answer("pr-create", "https://github.com/o/r/pull/13\n", "", 0);
        let url =
            r.g.pr_create(
                r.dir(),
                "feat/login",
                "main",
                "--Add\nlogin",
                "Body\ntext",
                true,
            )
            .unwrap();
        assert_eq!(url, "https://github.com/o/r/pull/13");
        assert!(r.remote_has("feat/login"));
        let upstream = run(&r.g, r.dir(), &["rev-parse", "--abbrev-ref", "@{upstream}"]);
        assert_eq!(upstream.trim(), "origin/feat/login");
        let calls = r.calls();
        assert!(
            calls.starts_with("pr create --title=--Add login --body-file "),
            "{calls}"
        );
        assert!(
            calls
                .trim_end()
                .ends_with("--base main --head feat/login --draft"),
            "{calls}"
        );
        assert_eq!(
            fs::read_to_string(r.gh.path().join("body")).unwrap(),
            "Body\ntext"
        );
    }

    #[test]
    fn a_failed_creation_says_the_branch_was_pushed_and_can_be_retried() {
        need_git!();
        let r = rig();
        r.answer("pr-create", "", "GraphQL: something went wrong", 1);
        let create = || r.g.pr_create(r.dir(), "feat/login", "main", "t", "", false);
        let err = create().unwrap_err().to_string();
        assert!(
            err.starts_with(
                "The branch was pushed to origin, but the pull request was not created"
            ),
            "{err}"
        );
        assert!(err.contains("something went wrong"));
        assert!(r.remote_has("feat/login"));

        r.answer("pr-create", "https://github.com/o/r/pull/14\n", "", 0);
        assert!(create().is_ok());
    }

    #[test]
    fn a_failed_push_creates_nothing_and_a_push_is_never_forced() {
        need_git!();
        let r = rig();
        r.g.pr_push(r.dir(), "feat/login").unwrap();
        run(
            &r.g,
            r.dir(),
            &["commit", "-q", "--amend", "-m", "rewritten"],
        );
        let err =
            r.g.pr_create(r.dir(), "feat/login", "main", "t", "", false)
                .unwrap_err()
                .to_string();
        assert!(err.starts_with("The push failed"), "{err}");
        assert_eq!(r.calls(), "");
    }

    #[test]
    fn hostile_names_are_refused() {
        need_git!();
        let r = rig();
        for bad in ["", "-x", "+main", "a b", "a:b", "a..b", "--force"] {
            assert!(
                matches!(r.g.pr_push(r.dir(), bad), Err(GitError::InvalidInput(_))),
                "{bad:?}"
            );
            assert!(
                r.g.pr_create(r.dir(), "feat/login", bad, "t", "", false)
                    .is_err()
            );
        }
        assert!(
            r.g.pr_create(r.dir(), "main", "main", "t", "", false)
                .is_err()
        );
        assert!(
            r.g.pr_merge(r.dir(), 1, GitMergeMethod::Merge, "--admin")
                .is_err()
        );
        assert!(
            r.g.pr_merge(r.dir(), 0, GitMergeMethod::Merge, HEAD)
                .is_err()
        );
        assert_eq!(r.calls(), "");
    }

    #[test]
    fn merge_passes_the_method_and_the_head_the_user_saw() {
        need_git!();
        let r = rig();
        r.g.pr_merge(r.dir(), 12, GitMergeMethod::Squash, HEAD)
            .unwrap();
        r.g.pr_merge(r.dir(), 12, GitMergeMethod::Rebase, HEAD)
            .unwrap();
        assert_eq!(
            r.calls(),
            format!(
                "pr merge 12 --squash --match-head-commit {HEAD}\npr merge 12 --rebase --match-head-commit {HEAD}\n"
            )
        );
        r.answer("pr-merge", "", "Head branch was modified", 1);
        assert!(
            r.g.pr_merge(r.dir(), 12, GitMergeMethod::Merge, HEAD)
                .is_err()
        );
    }

    #[test]
    fn the_range_counts_commits_changes_and_what_is_not_pushed() {
        need_git!();
        let r = rig();
        write(r.dir(), "wip.txt", "x\n");
        let range = r.g.pr_range(r.dir(), "main", None).unwrap();
        assert!(range.base_found);
        assert_eq!((range.total, range.uncommitted), (1, 1));
        assert_eq!(range.commits[0].message, "Add login");
        assert_eq!((range.unpushed, range.beyond_head), (None, None));

        r.g.pr_push(r.dir(), "feat/login").unwrap();
        let head = run(&r.g, r.dir(), &["rev-parse", "HEAD"]);
        run(
            &r.g,
            r.dir(),
            &["commit", "-q", "--allow-empty", "-m", "more"],
        );
        let range = r.g.pr_range(r.dir(), "nope", Some(head.trim())).unwrap();
        assert!(!range.base_found);
        assert_eq!((range.unpushed, range.beyond_head), (Some(1), Some(1)));
        assert_eq!(
            r.g.pr_range(r.dir(), "main", Some(HEAD))
                .unwrap()
                .beyond_head,
            None
        );
    }

    #[test]
    fn the_base_is_where_the_branch_was_created_from() {
        need_git!();
        let r = rig();
        run(&r.g, r.dir(), &["push", "-q", "origin", "main:release"]);
        run(&r.g, r.dir(), &["fetch", "-q", "origin"]);
        run(
            &r.g,
            r.dir(),
            &[
                "checkout",
                "-q",
                "-b",
                "fix/a",
                "--no-track",
                "origin/release",
            ],
        );
        r.answer(
            "repo-view",
            r#"{"defaultBranchRef":{"name":"main"},"squashMergeAllowed":true}"#,
            "",
            0,
        );
        let repo = r.g.pr_repo(r.dir()).unwrap();
        assert_eq!(
            (repo.default_branch.as_str(), repo.base.as_str()),
            ("main", "release")
        );
        assert_eq!(repo.methods, vec![GitMergeMethod::Squash]);
    }

    #[test]
    fn a_check_log_or_the_reason_for_none() {
        need_git!();
        let r = rig();
        let link = "https://github.com/o/r/actions/runs/5/job/6";
        r.answer(
            "run-view",
            "j\ts\t2026-12-01T10:00:00.0000000Z ##[error]boom\n",
            "",
            0,
        );
        assert_eq!(
            r.g.pr_check_log(r.dir(), link).unwrap().text.as_deref(),
            Some("##[error]boom")
        );
        assert_eq!(r.calls(), "run view --job 6 --log-failed\n");

        r.answer(
            "run-view",
            "",
            "run 5 is still in progress; logs will be available when it is complete",
            1,
        );
        let log = r.g.pr_check_log(r.dir(), link).unwrap();
        assert!(log.text.is_none() && log.unavailable.unwrap().contains("still in progress"));

        let other = r.g.pr_check_log(r.dir(), "https://ci.example/1").unwrap();
        assert!(other.text.is_none() && other.unavailable.is_some());
    }
}
