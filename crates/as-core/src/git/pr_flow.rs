//! From a branch to a merged pull request: push, create, read, merge (`git` and `gh`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::error::{GitError, GitResult};
use super::pr_log::{actions_job_id, trim_log};
use super::pr_status::{
    GitCheckLog, GitMergeMethod, GitPrRange, GitPrRepo, GitPrStatus, MAX_RANGE_COMMITS, gh_error,
    is_no_pr, parse_branch_pr, parse_repo,
};
use super::runner::{GitRunner, NETWORK_TIMEOUT, Program, args};

const PR_FIELDS: &str = "number,title,state,isDraft,url,baseRefName,headRefName,headRefOid,mergeable,mergeStateStatus,reviewDecision,statusCheckRollup";
const REPO_FIELDS: &str =
    "squashMergeAllowed,mergeCommitAllowed,rebaseMergeAllowed,defaultBranchRef";

fn is_oid(s: &str) -> bool {
    (40..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Deletes the file when dropped.
struct BodyFile(PathBuf);
impl Drop for BodyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl BodyFile {
    fn new(body: &str) -> GitResult<Self> {
        let name = format!("agent-studio-pr-{}.md", uuid::Uuid::new_v4());
        let file = Self(std::env::temp_dir().join(name));
        std::fs::write(&file.0, body)?;
        Ok(file)
    }
}

impl GitRunner {
    /// A branch name that cannot be read as an option or a refspec.
    fn check_branch(&self, root: &Path, name: &str) -> GitResult<()> {
        let bad = name.starts_with(['-', '+'])
            || !self.git_ok(
                root,
                &args!["check-ref-format", format!("refs/heads/{name}")],
            );
        if bad {
            return Err(GitError::InvalidInput(format!(
                "invalid branch name: {name:?}"
            )));
        }
        Ok(())
    }

    fn has_ref(&self, root: &Path, name: &str) -> bool {
        self.git_ok(root, &args!["show-ref", "--verify", "-q", name])
    }

    fn count(&self, root: &Path, range: &str) -> Option<u32> {
        self.git(root, &args!["rev-list", "--count", range, "--"])
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// The checked-out branch and its pull request.
    pub fn pr_status(&self, dir: &Path) -> GitResult<GitPrStatus> {
        let root = self.repo_root(dir)?;
        let Some(branch) = self.current_branch(&root) else {
            return Ok(GitPrStatus::default());
        };
        let mut a = args!["pr", "view"];
        // `gh` would read a name made of digits as a pull request number.
        let number_like = branch.trim_start_matches('#').parse::<u64>().is_ok();
        if !number_like && !branch.starts_with('-') {
            a.push(branch.as_str().into());
        }
        a.extend(args!["--json", PR_FIELDS]);
        let pr = match self.gh(&root, &a) {
            Ok(json) => Some(parse_branch_pr(&json)?),
            Err(e) if is_no_pr(&e) => None,
            Err(e) => return Err(gh_error(e)),
        };
        Ok(GitPrStatus {
            branch: Some(branch),
            pr,
        })
    }

    /// Default branch, allowed merge methods and the suggested base.
    pub fn pr_repo(&self, dir: &Path) -> GitResult<GitPrRepo> {
        let root = self.repo_root(dir)?;
        let json = self
            .gh(&root, &args!["repo", "view", "--json", REPO_FIELDS])
            .map_err(gh_error)?;
        let (default_branch, methods) = parse_repo(&json)?;
        let base = self
            .current_branch(&root)
            .and_then(|b| self.created_from(&root, &b))
            .unwrap_or_else(|| default_branch.clone());
        Ok(GitPrRepo {
            default_branch,
            base,
            methods,
        })
    }

    /// What `branch` was created from, by its reflog, without the ref prefixes.
    pub(crate) fn created_from_name(&self, root: &Path, branch: &str) -> Option<String> {
        let log = self
            .git(root, &args!["reflog", "show", "--format=%gs", branch, "--"])
            .ok()?;
        let from = log.lines().last()?.strip_prefix("branch: Created from ")?;
        let name = from.trim();
        let name = name.strip_prefix("refs/remotes/").unwrap_or(name);
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        let name = name.strip_prefix("origin/").unwrap_or(name);
        (name != branch && name != "HEAD" && !name.starts_with('-')).then(|| name.to_string())
    }

    /// [`Self::created_from_name`], when origin has that branch too.
    fn created_from(&self, root: &Path, branch: &str) -> Option<String> {
        self.created_from_name(root, branch)
            .filter(|name| self.has_ref(root, &format!("refs/remotes/origin/{name}")))
    }

    /// What a pull request of the current branch over `base` would hold; `head` is the commit an
    /// existing pull request ends at.
    pub fn pr_range(&self, dir: &Path, base: &str, head: Option<&str>) -> GitResult<GitPrRange> {
        let root = self.repo_root(dir)?;
        let mut range = GitPrRange {
            uncommitted: u32::try_from(self.status(&root)?.files.len()).unwrap_or(u32::MAX),
            ..GitPrRange::default()
        };
        if let Some(branch) = self.current_branch(&root) {
            let remote = format!("refs/remotes/origin/{branch}");
            if self.has_ref(&root, &remote) {
                range.unpushed = self.count(&root, &format!("{remote}..HEAD"));
            }
        }
        if let Some(oid) = head.filter(|h| is_oid(h)) {
            range.beyond_head = self.count(&root, &format!("{oid}..HEAD"));
        }
        if base.is_empty() {
            return Ok(range);
        }
        self.check_branch(&root, base)?;
        let found = [
            format!("refs/remotes/origin/{base}"),
            format!("refs/heads/{base}"),
        ]
        .into_iter()
        .find(|r| self.has_ref(&root, r));
        if let Some(from) = found {
            let revs = format!("{from}..HEAD");
            range.base_found = true;
            range.total = self.count(&root, &revs).unwrap_or(0);
            range.commits = self.log_range(&root, MAX_RANGE_COMMITS, &revs)?;
        }
        Ok(range)
    }

    /// Push `branch` with upstream, never forced. To origin, unless the branch already tracks its
    /// namesake elsewhere and `origin_only` is off.
    fn push_to_remote(&self, root: &Path, branch: &str, origin_only: bool) -> GitResult<String> {
        self.check_branch(root, branch)?;
        let config = |key: &str| {
            self.git(
                root,
                &args!["config", "--get", format!("branch.{branch}.{key}")],
            )
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty() && v != "." && !v.starts_with('-'))
        };
        let tracked = (!origin_only
            && config("merge").as_deref() == Some(format!("refs/heads/{branch}").as_str()))
        .then(|| config("remote"))
        .flatten();
        let remotes = self.git(root, &args!["remote"])?;
        let remotes: Vec<&str> = remotes.lines().map(str::trim).collect();
        let remote = match tracked {
            Some(r) => r,
            None => remotes
                .iter()
                .find(|r| **r == "origin")
                .or(remotes.first())
                .filter(|r| !r.is_empty() && !r.starts_with('-'))
                .map(|r| r.to_string())
                .ok_or_else(|| GitError::InvalidInput("no git remote configured".into()))?,
        };
        let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
        self.with_repo_lock(root, || {
            let a: Vec<OsString> = args!["push", "-u", remote.as_str(), refspec.as_str()];
            let out = self.exec(Program::Git, root, &a, NETWORK_TIMEOUT, &[])?;
            Ok(out.stderr)
        })
    }

    /// "Push N commits" of an open pull request.
    pub fn pr_push(&self, dir: &Path, branch: &str) -> GitResult<String> {
        let root = self.repo_root(dir)?;
        self.push_to_remote(&root, branch, false)
    }

    /// Push `branch`, then `gh pr create`; answers the URL. Running it again after a failed
    /// creation is safe.
    pub fn pr_create(
        &self,
        dir: &Path,
        branch: &str,
        base: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> GitResult<String> {
        let root = self.repo_root(dir)?;
        self.check_branch(&root, branch)?;
        self.check_branch(&root, base)?;
        if branch == base {
            return Err(GitError::InvalidInput(
                "the branch is the base: there is nothing to propose".into(),
            ));
        }
        let title = title.replace(['\r', '\n', '\0'], " ");
        let title = title.trim();
        if title.is_empty() {
            return Err(GitError::InvalidInput("empty title".into()));
        }
        let file = BodyFile::new(body)?;
        self.push_to_remote(&root, branch, true).map_err(|e| {
            GitError::Gh(format!(
                "The push failed, so no pull request was created: {e}"
            ))
        })?;
        let mut a = args!["pr", "create", format!("--title={title}"), "--body-file"];
        a.push(file.0.as_os_str().into());
        a.extend(args!["--base", base, "--head", branch]);
        if draft {
            a.push("--draft".into());
        }
        let out = self.gh(&root, &a).map_err(|e| {
            GitError::Gh(format!(
                "The branch was pushed to origin, but the pull request was not created: {}",
                gh_error(e)
            ))
        })?;
        Ok(out.trim().to_string())
    }

    /// `gh pr merge`, only if the pull request still ends at `head`.
    pub fn pr_merge(
        &self,
        dir: &Path,
        number: u32,
        method: GitMergeMethod,
        head: &str,
    ) -> GitResult<()> {
        if number == 0 || !is_oid(head) {
            return Err(GitError::InvalidInput(
                "invalid pull request number or commit".into(),
            ));
        }
        let root = self.repo_root(dir)?;
        let method = match method {
            GitMergeMethod::Squash => "--squash",
            GitMergeMethod::Merge => "--merge",
            GitMergeMethod::Rebase => "--rebase",
        };
        self.gh(
            &root,
            &args![
                "pr",
                "merge",
                number.to_string(),
                method,
                "--match-head-commit",
                head
            ],
        )
        .map(drop)
        .map_err(gh_error)
    }

    /// The end of the failed steps' log of the Actions job behind a check link. Why there is no
    /// log is part of the answer, not an error.
    pub fn pr_check_log(&self, dir: &Path, link: &str) -> GitResult<GitCheckLog> {
        let none = |why: String| GitCheckLog {
            text: None,
            unavailable: Some(why),
        };
        let Some(job) = actions_job_id(link) else {
            return Ok(none(
                "This check has no log that can be read from here.".into(),
            ));
        };
        let root = self.repo_root(dir)?;
        let out = self.gh(&root, &args!["run", "view", "--job", job, "--log-failed"]);
        Ok(match out {
            Ok(log) => match trim_log(&log) {
                t if t.is_empty() => none("GitHub returned an empty log.".into()),
                t => GitCheckLog {
                    text: Some(t),
                    unavailable: None,
                },
            },
            Err(GitError::Failed { stderr, .. }) if stderr.contains("still in progress") => none(
                "The run is still in progress: GitHub gives the log when it has finished.".into(),
            ),
            Err(e) => none(format!("The log could not be read: {}", gh_error(e))),
        })
    }
}
