use pretty_assertions::assert_eq;

use super::*;
use crate::git::MAX_REVIEW_CHARS;

fn commit_all(g: &GitRunner, dir: &Path, message: &str) {
    run(g, dir, &["add", "-A"]);
    run(g, dir, &["commit", "-q", "-m", message]);
}

#[test]
fn everything_since_the_branch_left_its_base_and_the_index_stays() {
    need_git!();
    let (tmp, g) = init_repo();
    let dir = tmp.path();
    write(dir, "old.txt", "a\nb\nc\nd\ne\nf\n");
    write(dir, ".gitignore", "secret.txt\n");
    commit_all(&g, dir, "base");
    run(&g, dir, &["checkout", "-q", "-b", "work", "main"]);
    run(&g, dir, &["mv", "old.txt", "new.txt"]);
    commit_all(&g, dir, "rename");
    // main moves on: its commits are not part of the review.
    run(&g, dir, &["checkout", "-q", "main"]);
    write(dir, "elsewhere.txt", "not mine\n");
    commit_all(&g, dir, "other");
    run(&g, dir, &["checkout", "-q", "work"]);
    write(dir, "a.txt", "one\nchanged\nthree\n");
    write(dir, "staged.txt", "staged\n");
    run(&g, dir, &["add", "staged.txt"]);
    write(dir, "sub/untracked.txt", "first\nsecond");
    write(dir, "secret.txt", "ignored\n");
    write(dir, "blob.bin", "a\0b");
    let index = fs::read(dir.join(".git/index")).unwrap();

    let found = g.review_diff(&dir.join("sub"), None).unwrap();

    assert_eq!(fs::read(dir.join(".git/index")).unwrap(), index);
    let s = &found.scope;
    assert_eq!(s.base, "main");
    assert_eq!((s.files, s.binary, s.omitted_total), (4, 1, 0));
    assert_eq!((s.additions, s.deletions), (4, 1));
    let text = &found.text;
    assert!(text.contains("rename from old.txt\nrename to new.txt"));
    assert!(text.contains("+changed") && text.contains("+staged"));
    assert!(text.contains("+++ b/sub/untracked.txt\n@@ -0,0 +1,2 @@\n+first\n+second\n"));
    for absent in ["not mine", "ignored\n", "blob.bin", "elsewhere"] {
        assert!(!text.contains(absent), "{absent}");
    }

    // Committing what was reviewed does not make the review outdated, a new edit does.
    assert!(!g.review_outdated(dir, s).unwrap());
    commit_all(&g, dir, "all of it");
    assert!(g.review_outdated(dir, s).unwrap());
}

#[test]
fn committing_the_reviewed_changes_keeps_the_review() {
    need_git!();
    let (tmp, g) = init_repo();
    write(tmp.path(), "a.txt", "other\n");
    let scope = g.review_diff(tmp.path(), None).unwrap().scope;
    commit_all(&g, tmp.path(), "it");
    assert!(!g.review_outdated(tmp.path(), &scope).unwrap());
    write(tmp.path(), "a.txt", "again\n");
    assert!(g.review_outdated(tmp.path(), &scope).unwrap());
}

#[test]
fn files_over_the_cap_are_left_out_whole_and_named() {
    need_git!();
    let (tmp, g) = init_repo();
    let dir = tmp.path();
    write(dir, "a.txt", &"x\n".repeat(MAX_REVIEW_CHARS));
    write(dir, "huge.txt", &"y".repeat(MAX_REVIEW_CHARS * 5));
    write(dir, "small.txt", "small\n");
    let found = g.review_diff(dir, None).unwrap();
    assert_eq!(found.scope.omitted, ["a.txt", "huge.txt"]);
    assert_eq!((found.scope.files, found.scope.omitted_total), (3, 2));
    assert!(found.text.contains("+small"));
    assert!(found.text.chars().count() <= MAX_REVIEW_CHARS);
}

#[test]
fn base_given_upstream_and_fallbacks() {
    need_git!();
    let (tmp, g) = init_repo();
    let dir = tmp.path();
    let first = run(&g, dir, &["rev-parse", "HEAD"]).trim().to_string();
    // On the only branch, without an upstream: the uncommitted changes.
    assert_eq!(
        g.review_diff(dir, None).unwrap().scope.base,
        "the last commit"
    );
    write(dir, "b.txt", "b\n");
    commit_all(&g, dir, "second");
    // A base that is the branch itself compares with its upstream.
    run(&g, dir, &["update-ref", "refs/remotes/origin/main", &first]);
    run(&g, dir, &["config", "remote.origin.url", "nowhere"]);
    run(
        &g,
        dir,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    );
    run(&g, dir, &["config", "branch.main.remote", "origin"]);
    run(&g, dir, &["config", "branch.main.merge", "refs/heads/main"]);
    let found = g.review_diff(dir, Some("main")).unwrap();
    assert_eq!(found.scope.base, "the upstream of main");
    assert_eq!(found.scope.files, 1);
    // Created from HEAD says nothing: origin's default branch counts.
    run(
        &g,
        dir,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    run(&g, dir, &["checkout", "-q", "-b", "topic"]);
    let found = g.review_diff(dir, None).unwrap();
    assert_eq!(
        (found.scope.base.as_str(), found.scope.base_oid.clone()),
        (
            "main",
            run(&g, dir, &["rev-parse", "main"]).trim().to_string()
        )
    );
    assert_eq!(found.scope.files, 0);
    assert!(g.review_diff(dir, Some("nope")).is_err());
    assert!(g.review_diff(dir, Some("--output=x")).is_err());
}

#[test]
fn a_repository_without_commits() {
    need_git!();
    let tmp = tempfile::tempdir().unwrap();
    let g = isolated();
    run(&g, tmp.path(), &["init", "-q"]);
    write(tmp.path(), "a.txt", "new\n");
    let found = g.review_diff(tmp.path(), None).unwrap();
    assert_eq!(found.scope.files, 1);
    assert!(found.text.contains("+new"));
}
