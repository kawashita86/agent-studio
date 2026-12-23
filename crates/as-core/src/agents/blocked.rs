//! Windows: a process under the "Redirection Trust" mitigation may not follow junctions made by a normal user, so a CLI
//! installed through one looks missing. Telling the two apart gives the user something to do about it.

use std::io;
use std::path::{Path, PathBuf};

/// `ERROR_UNTRUSTED_MOUNT_POINT`.
const UNTRUSTED_MOUNT_POINT: i32 = 448;

/// What `PATHEXT` holds on a stock Windows.
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// The error to show when Windows refuses access to a place where `command` could be. `None` outside Windows.
pub(crate) fn blocked_error(command: &str, name: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| DEFAULT_PATHEXT.into());
    error_for(command, name, std::env::split_paths(&path), &pathext, |p| {
        std::fs::metadata(p).map(drop)
    })
}

/// The folder is probed as well as the files: the junction is usually the folder on `PATH` itself, and then Windows cannot
/// even say what is in it.
fn error_for(
    command: &str,
    name: &str,
    dirs: impl IntoIterator<Item = PathBuf>,
    pathext: &str,
    probe: impl Fn(&Path) -> io::Result<()>,
) -> Option<String> {
    let blocked =
        |p: &Path| probe(p).is_err_and(|e| e.raw_os_error() == Some(UNTRUSTED_MOUNT_POINT));
    let extensions: Vec<&str> = pathext.split(';').filter(|e| !e.is_empty()).collect();
    let found = dirs.into_iter().any(|dir| {
        blocked(&dir)
            || blocked(&dir.join(command))
            || extensions
                .iter()
                .any(|ext| blocked(&dir.join(format!("{command}{ext}"))))
    });
    found.then(|| {
        format!(
            "Windows blocks access to the {name} CLI for this copy of Agent Studio. \
             Quit the app completely (Quit All) and open it from the Start menu."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(probe: impl Fn(&Path) -> io::Result<()>) -> Option<String> {
        let dirs = [PathBuf::from("one"), PathBuf::from("two")];
        error_for("codex", "Codex", dirs, ".EXE;.CMD;", probe)
    }

    fn fails_at(bad: PathBuf, code: i32) -> impl Fn(&Path) -> io::Result<()> {
        move |p| {
            if p == bad {
                Err(io::Error::from_raw_os_error(code))
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        }
    }

    #[test]
    fn a_blocked_file_or_folder_gives_the_message() {
        for bad in [
            PathBuf::from("two"),
            Path::new("two").join("codex"),
            Path::new("two").join("codex.CMD"),
        ] {
            assert_eq!(
                run(fails_at(bad, 448)).unwrap(),
                "Windows blocks access to the Codex CLI for this copy of Agent Studio. \
                 Quit the app completely (Quit All) and open it from the Start menu."
            );
        }
    }

    #[test]
    fn other_errors_and_other_files_do_not() {
        assert_eq!(run(|_| Ok(())), None);
        assert_eq!(run(fails_at(PathBuf::from("two"), 5)), None);
        assert_eq!(
            run(fails_at(Path::new("two").join("claude.EXE"), 448)),
            None
        );
    }
}
