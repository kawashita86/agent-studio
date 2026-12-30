//! Which OpenCode major version is installed: 2.x takes other arguments and another plugin.
//! `--version` runs a process, so the answer is remembered until the program file changes.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime};

use parking_lot::Mutex;

use super::model_detect::strip_ansi;
use super::providers::VERSION_TIMEOUT;

/// The major number of `1.19.6` (1.x) or `opencode v2.6.7` (2.x), which may be coloured.
pub fn opencode_major(version: &str) -> Option<u32> {
    strip_ansi(version).split_whitespace().find_map(|word| {
        let (major, _) = word.strip_prefix('v').unwrap_or(word).split_once('.')?;
        major.parse().ok()
    })
}

/// The file a version was read from, as it was then.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    file: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
}

fn stamp(program: &Path) -> Option<Stamp> {
    let file = std::fs::canonicalize(program).ok()?;
    let meta = std::fs::metadata(&file).ok()?;
    Some(Stamp {
        modified: meta.modified().ok(),
        len: meta.len(),
        file,
    })
}

#[derive(Debug, Default)]
pub struct VersionCache(Mutex<Option<(Stamp, u32)>>);

impl VersionCache {
    /// The last version seen; 1 when there is none. Never blocks on a process.
    pub fn major(&self) -> u32 {
        self.0.lock().as_ref().map_or(1, |(_, major)| *major)
    }

    /// Keep what preflight read.
    pub fn remember(&self, program: &Path, version: &str) {
        if let Some(stamp) = stamp(program) {
            *self.0.lock() = Some((stamp, opencode_major(version).unwrap_or(1)));
        }
    }

    /// Ask `program --version` unless the file is the one already asked. Blocks for up to the
    /// preflight timeout; a failed run is not remembered.
    pub fn refresh(&self, program: &Path, env: &HashMap<String, String>) {
        let Some(stamp) = stamp(program) else { return };
        if self.0.lock().as_ref().is_some_and(|(s, _)| *s == stamp) {
            return;
        }
        if let Some(version) = run_version(program, env, None, VERSION_TIMEOUT) {
            let major = opencode_major(&version).unwrap_or(1);
            tracing::info!(%version, major, "OpenCode version");
            *self.0.lock() = Some((stamp, major));
        }
    }
}

/// The major version of `program` as started in `cwd`; `None` when it cannot be told, for
/// callers that must not assume one.
pub fn read_major(program: &Path, env: &HashMap<String, String>, cwd: &Path) -> Option<u32> {
    opencode_major(&run_version(program, env, Some(cwd), VERSION_TIMEOUT)?)
}

fn run_version(
    program: &Path,
    env: &HashMap<String, String>,
    cwd: Option<&Path>,
    timeout: Duration,
) -> Option<String> {
    let mut command = crate::process::background_command(program);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command
        .arg("--version")
        // The npm shim needs the agents' PATH to find `node`.
        .envs(env)
        // Plain text, whatever the agents' environment asks for.
        .env("NO_COLOR", "1")
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_version_formats() {
        assert_eq!(opencode_major("1.19.6"), Some(1));
        assert_eq!(opencode_major("opencode v2.6.7\n"), Some(2));
        assert_eq!(opencode_major("v3.0.0-beta.1"), Some(3));
        let coloured = "\x1b[1mopencode\x1b[0m \x1b[2mv\x1b[0m\x1b[1m2.6.7\x1b[0m";
        assert_eq!(opencode_major(coloured), Some(2));
        for unknown in ["", "opencode", "opencode next", "x.y"] {
            assert_eq!(opencode_major(unknown), None, "{unknown}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn asks_again_only_when_the_program_changed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let program = dir.path().join("opencode");
        let runs = dir.path().join("runs");
        let install = |version: &str| {
            let script = format!(
                "#!/bin/sh\necho x >> '{}'\necho '{version}'\n",
                runs.display()
            );
            std::fs::write(&program, script).expect("write");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
        };
        let count = || std::fs::read_to_string(&runs).map_or(0, |s| s.lines().count());
        let cache = VersionCache::default();
        assert_eq!(cache.major(), 1);
        install("1.19.6");
        cache.refresh(&program, &HashMap::new());
        cache.refresh(&program, &HashMap::new());
        assert_eq!((cache.major(), count()), (1, 1));
        install("opencode v2.6.7");
        cache.refresh(&program, &HashMap::new());
        assert_eq!((cache.major(), count()), (2, 2));
    }
}
