//! What a review looks at: everything that differs from a base, as one diff text. Commits,
//! uncommitted changes and untracked text files. Only reads; the user's index stays as it is.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::error::{GitError, GitResult};
use super::runner::{GitRunner, args};
use super::unified_diff::{parse_unified_diff, split_diff_by_file};
use crate::review::ReviewScope;

/// Most characters of diff a reviewer gets; files that do not fit are left out whole.
pub const MAX_REVIEW_CHARS: usize = 300_000;
/// Most left-out names that are listed; the total is always given.
const MAX_LISTED: usize = 100;

/// The diff of a review and what is in it.
#[derive(Debug, Clone)]
pub struct ReviewDiff {
    /// Top of the working tree: the paths of the diff are relative to it.
    pub root: std::path::PathBuf,
    pub text: String,
    pub scope: ReviewScope,
}

struct Collector {
    text: String,
    used: usize,
    hash: Sha256,
    scope: ReviewScope,
}

impl Collector {
    fn leave_out(&mut self, path: &str) {
        self.scope.omitted_total += 1;
        if self.scope.omitted.len() < MAX_LISTED {
            self.scope.omitted.push(path.replace(['\r', '\n'], " "));
        }
    }

    fn add(&mut self, path: &str, patch: &str, additions: u32, deletions: u32) {
        self.scope.files += 1;
        self.scope.additions = self.scope.additions.saturating_add(additions);
        self.scope.deletions = self.scope.deletions.saturating_add(deletions);
        let chars = patch.chars().count() + 1;
        if self.used + chars > MAX_REVIEW_CHARS {
            self.leave_out(path);
            return;
        }
        self.used += chars;
        self.text.push_str(patch);
        self.text.push('\n');
    }
}

impl GitRunner {
    fn rev(&self, root: &Path, name: &str) -> Option<String> {
        let out = self
            .git(
                root,
                &args![
                    "rev-parse",
                    "--verify",
                    "-q",
                    "--end-of-options",
                    format!("{name}^{{commit}}")
                ],
            )
            .ok()?;
        Some(out.trim().to_string()).filter(|o| !o.is_empty())
    }

    fn merge_base(&self, root: &Path, a: &str) -> Option<String> {
        let out = self.git(root, &args!["merge-base", a, "HEAD"]).ok()?;
        Some(out.trim().to_string()).filter(|o| !o.is_empty())
    }

    /// Where `HEAD` left the branch `name`. A local branch and `origin`'s can differ; the one
    /// that shares more with `HEAD` counts.
    fn fork_point(&self, root: &Path, name: &str) -> Option<String> {
        let mut best: Option<String> = None;
        for full in [
            format!("refs/remotes/origin/{name}"),
            format!("refs/heads/{name}"),
            format!("refs/remotes/{name}"),
        ] {
            let Some(found) = self
                .rev(root, &full)
                .and_then(|r| self.merge_base(root, &r))
            else {
                continue;
            };
            let newer = best.as_ref().is_none_or(|b| {
                self.git_ok(root, &args!["merge-base", "--is-ancestor", b, &found])
            });
            if newer {
                best = Some(found);
            }
        }
        // Not a branch: a tag or a commit.
        best.or_else(|| self.rev(root, name).and_then(|r| self.merge_base(root, &r)))
    }

    fn default_branch(&self, root: &Path) -> Option<String> {
        let out = self
            .git(
                root,
                &args!["symbolic-ref", "-q", "refs/remotes/origin/HEAD"],
            )
            .ok()?;
        out.trim()
            .strip_prefix("refs/remotes/origin/")
            .map(str::to_string)
    }

    /// `(label, commit)` the review compares against. No commit: the repository has none yet.
    fn review_base(&self, root: &Path, given: Option<&str>) -> GitResult<(String, String)> {
        if self.rev(root, "HEAD").is_none() {
            // The empty tree, so that everything counts as new.
            let empty = self.git(root, &args!["hash-object", "-t", "tree", "--stdin"])?;
            return Ok(("the empty repository".into(), empty.trim().to_string()));
        }
        let head = || {
            self.rev(root, "HEAD")
                .map(|oid| ("the last commit".to_string(), oid))
                .ok_or_else(|| GitError::Parse("HEAD cannot be read".into()))
        };
        let branch = self.current_branch(root);
        let named = match given.map(str::trim).filter(|b| !b.is_empty()) {
            Some(b) if b.starts_with('-') || b.contains('\0') => {
                return Err(GitError::InvalidInput(format!("invalid base: {b:?}")));
            }
            Some(b) => {
                if self.fork_point(root, b).is_none() {
                    return Err(GitError::InvalidInput(format!(
                        "the base {b:?} was not found in this repository"
                    )));
                }
                Some(b.strip_prefix("origin/").unwrap_or(b).to_string())
            }
            None => branch
                .as_deref()
                .and_then(|b| self.created_from_name(root, b))
                .filter(|n| self.fork_point(root, n).is_some())
                .or_else(|| self.default_branch(root)),
        };
        let Some(name) = named else { return head() };
        if branch.as_deref() == Some(name.as_str()) {
            let upstream = self
                .rev(root, &format!("{name}@{{upstream}}"))
                .and_then(|u| self.merge_base(root, &u));
            return match upstream {
                Some(oid) => Ok((format!("the upstream of {name}"), oid)),
                None => head(),
            };
        }
        match self.fork_point(root, &name) {
            Some(oid) => Ok((name, oid)),
            None => head(),
        }
    }

    fn untracked(&self, root: &Path, c: &mut Collector) -> GitResult<()> {
        let out = self.git_raw(
            root,
            &args!["ls-files", "--others", "--exclude-standard", "-z"],
        )?;
        for raw in out.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let rel = String::from_utf8_lossy(raw).into_owned();
            let full = root.join(&rel);
            // Not followed: a link could point at anything on this machine.
            let Ok(meta) = std::fs::symlink_metadata(&full) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            let name = rel.replace(['\r', '\n'], " ");
            // A character is at most 4 bytes, so anything bigger cannot fit.
            let room = (MAX_REVIEW_CHARS - c.used) as u64 * 4;
            let bytes = if meta.len() <= room {
                std::fs::read(&full).ok()
            } else {
                None
            };
            let Some(bytes) = bytes else {
                let _ = write!(c.hash, "{rel}\0{}\0{modified}\0", meta.len());
                c.scope.files += 1;
                c.leave_out(&name);
                continue;
            };
            c.hash.update(raw);
            c.hash.update([0]);
            c.hash.update(&bytes);
            c.hash.update([0]);
            if bytes.contains(&0) {
                c.scope.binary += 1;
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            let mut patch = format!(
                "diff --git a/{name} b/{name}\nnew file mode 100644\n--- /dev/null\n+++ b/{name}"
            );
            let lines = text.split_terminator('\n').count();
            if lines > 0 {
                let _ = write!(patch, "\n@@ -0,0 +1,{lines} @@");
                for line in text.split_terminator('\n') {
                    patch.push_str("\n+");
                    patch.push_str(line);
                }
            }
            c.add(&name, &patch, u32::try_from(lines).unwrap_or(u32::MAX), 0);
        }
        Ok(())
    }

    /// The changes of the working tree at `root` against the commit (or tree) `base_oid`.
    fn diff_against(&self, root: &Path, label: String, base_oid: String) -> GitResult<ReviewDiff> {
        let a: Vec<OsString> = args![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--find-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            base_oid.as_str(),
            "--"
        ];
        let tracked = self.git_raw(root, &a)?.stdout;
        let mut c = Collector {
            text: String::new(),
            used: 0,
            hash: Sha256::new(),
            scope: ReviewScope {
                base: label,
                base_oid,
                ..ReviewScope::default()
            },
        };
        let _ = c.hash.write_all(&tracked);
        for file in split_diff_by_file(&String::from_utf8_lossy(&tracked)) {
            let Some(parsed) = parse_unified_diff(&file.patch).into_iter().next() else {
                continue;
            };
            if parsed.binary {
                c.scope.binary += 1;
                continue;
            }
            c.add(&file.path, &file.patch, parsed.additions, parsed.deletions);
        }
        self.untracked(root, &mut c)?;
        c.scope.fingerprint = c
            .hash
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Ok(ReviewDiff {
            root: root.to_path_buf(),
            text: c.text,
            scope: c.scope,
        })
    }

    /// Everything that changed in `dir` since `base`, else since the branch it was created from,
    /// else since the default branch, else since the last commit.
    pub fn review_diff(&self, dir: &Path, base: Option<&str>) -> GitResult<ReviewDiff> {
        let root = self.repo_root(dir)?;
        let (label, oid) = self.review_base(&root, base)?;
        self.diff_against(&root, label, oid)
    }

    /// Whether the changes are still the ones `scope` was made from.
    pub fn review_outdated(&self, dir: &Path, scope: &ReviewScope) -> GitResult<bool> {
        let root = self.repo_root(dir)?;
        let now = self.diff_against(&root, scope.base.clone(), scope.base_oid.clone())?;
        Ok(now.scope.fingerprint != scope.fingerprint)
    }
}
