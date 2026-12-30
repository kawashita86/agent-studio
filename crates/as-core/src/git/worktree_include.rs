//! `.worktreeinclude` (gitignore syntax, the file Claude Code reads too): a new worktree gets a
//! copy of the files that match it and that git ignores, e.g. `.env`.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::error::GitResult;
use super::runner::{GitRunner, args};

const INCLUDE_FILE: &str = ".worktreeinclude";

/// What [`GitRunner::copy_worktree_includes`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IncludeReport {
    pub copied: u32,
    pub failed: u32,
}

impl GitRunner {
    /// Copy the files of checkout `from` that match its `.worktreeinclude` and are ignored and
    /// untracked into worktree `to`. Existing files stay, symlinks are skipped. A file that
    /// cannot be copied is counted, not an error.
    pub fn copy_worktree_includes(&self, from: &Path, to: &Path) -> GitResult<IncludeReport> {
        let mut report = IncludeReport::default();
        let include = from.join(INCLUDE_FILE);
        if !include.is_file() {
            return Ok(report);
        }
        let mut exclude_from = OsString::from("--exclude-from=");
        exclude_from.push(&include);
        let wanted = self.ignored_files(from, exclude_from)?;
        if wanted.is_empty() {
            return Ok(report);
        }
        let ignored: HashSet<PathBuf> = self
            .ignored_files(from, "--exclude-standard".into())?
            .into_iter()
            .collect();
        for rel in wanted.iter().filter(|p| ignored.contains(*p)) {
            if !is_allowed(rel) {
                continue;
            }
            match copy_new_file(from, to, rel) {
                Ok(true) => report.copied += 1,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(file = %rel.display(), %error, "could not copy into the worktree");
                    report.failed += 1;
                }
            }
        }
        Ok(report)
    }

    fn ignored_files(&self, dir: &Path, excludes: OsString) -> GitResult<Vec<PathBuf>> {
        let out = self.git_raw(
            dir,
            &args!["ls-files", "-z", "--others", "--ignored", excludes],
        )?;
        Ok(out
            .stdout
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(path_from_git)
            .collect())
    }
}

#[cfg(unix)]
fn path_from_git(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn path_from_git(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

/// A plain relative path outside git's folder and the worktrees.
fn is_allowed(rel: &Path) -> bool {
    rel.components().all(|c| match c {
        Component::Normal(name) => {
            !name.eq_ignore_ascii_case(OsStr::new(".git"))
                && !name.eq_ignore_ascii_case(OsStr::new(".worktrees"))
        }
        _ => false,
    })
}

/// Is a folder between `root` and `rel` a symlink (which could lead out of the repository)?
fn through_symlink(root: &Path, rel: &Path) -> bool {
    let mut path = root.to_path_buf();
    let parents = rel.parent().into_iter().flat_map(Path::components);
    for part in parents {
        path.push(part);
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

/// `Ok(false)`: nothing to do (not a regular file, or the target exists).
fn copy_new_file(from: &Path, to: &Path, rel: &Path) -> io::Result<bool> {
    if through_symlink(from, rel) || through_symlink(to, rel) {
        return Ok(false);
    }
    let source = from.join(rel);
    let meta = fs::symlink_metadata(&source)?;
    if !meta.is_file() {
        return Ok(false);
    }
    let target = to.join(rel);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut input = fs::File::open(&source)?;
    let mut output = match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e),
    };
    io::copy(&mut input, &mut output)?;
    output.set_permissions(meta.permissions())?;
    Ok(true)
}
