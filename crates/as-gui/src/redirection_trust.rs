//! Windows: an app opened by the Windows Installer inherits the "Redirection Trust" process mitigation, and so do the daemon
//! and every agent. They cannot follow junctions made by a normal user (OS error 448), which is how some CLIs are installed.
//! The running Explorer is not restricted, so the app reopens itself through it before anything else starts.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use as_core::paths::Paths;

/// Marker in the data directory holding the time of the last reopen. Explorer passes neither arguments nor environment, so
/// a file is the only way to tell a reopened copy that reopening was already tried.
const MARKER: &str = "reopened-through-shell";
/// A marker younger than this means reopening did not lift the restriction: doing it again would loop.
const MARKER_MAX_AGE_SECS: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Unrestricted,
    /// Arguments (`--home`, ...) would be lost on the way through Explorer.
    HasArguments,
    AlreadyTried,
    Reopen,
}

fn decide(enforced: bool, has_args: bool, marker: Option<&str>, now: u64) -> Decision {
    if !enforced {
        return Decision::Unrestricted;
    }
    if has_args {
        return Decision::HasArguments;
    }
    // Unreadable content or a time far from now (either way, the clock may have moved) is a stale marker.
    let young = marker
        .and_then(|text| text.trim().parse::<u64>().ok())
        .is_some_and(|then| now.abs_diff(then) < MARKER_MAX_AGE_SECS);
    if young {
        Decision::AlreadyTried
    } else {
        Decision::Reopen
    }
}

/// What [`at_start`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    /// Another copy was started through Explorer: exit now.
    Exit,
    /// Carry on. The warning, if any, is for the caller to log once logging is up.
    Continue(Option<String>),
}

/// Call first thing, before the daemon is contacted or a window opened. `has_args`: started with any argument, which also
/// covers daemon and dev-bridge mode. Does nothing outside Windows.
pub fn at_start(has_args: bool) -> Start {
    if !enforced() {
        return Start::Continue(None);
    }
    let still = |why: &str| {
        Start::Continue(Some(format!(
            "Windows restricts this process (redirection trust), some CLIs may look missing: {why}"
        )))
    };
    // Nothing is created yet: with arguments the default data directory may not even be the one in use.
    let paths = match Paths::resolve() {
        Ok(paths) => paths,
        Err(err) => return still(&format!("no data directory: {err:#}")),
    };
    let marker = paths.root().join(MARKER);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let previous = std::fs::read_to_string(&marker).ok();
    match decide(true, has_args, previous.as_deref(), now) {
        Decision::Unrestricted => Start::Continue(None),
        Decision::HasArguments => still("not reopened, the arguments would be lost"),
        Decision::AlreadyTried => still("already reopened once"),
        Decision::Reopen => match reopen(&paths, &marker, now) {
            Ok(()) => Start::Exit,
            Err(err) => still(&format!("could not reopen through Explorer: {err:#}")),
        },
    }
}

/// The marker is written first: without it a restricted copy could reopen itself forever.
fn reopen(paths: &Paths, marker: &Path, now: u64) -> anyhow::Result<()> {
    paths.ensure()?;
    std::fs::write(marker, now.to_string())?;
    spawn_through_explorer()?;
    Ok(())
}

/// Whether the policy is enforced (audit mode blocks nothing). Any API failure counts as not restricted.
#[cfg(windows)]
#[allow(unsafe_code)]
fn enforced() -> bool {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessMitigationPolicy, ProcessRedirectionTrustPolicy,
    };
    let mut flags: u32 = 0;
    // SAFETY: the pseudo handle of the current process is always valid, and the buffer is a live u32 of the size passed,
    // which is the size of PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY.
    let ok = unsafe {
        GetProcessMitigationPolicy(
            GetCurrentProcess(),
            ProcessRedirectionTrustPolicy,
            (&raw mut flags).cast(),
            size_of::<u32>(),
        )
    };
    // Bit 0: enforce. Bit 1: audit only.
    ok != 0 && flags & 1 != 0
}

#[cfg(not(windows))]
fn enforced() -> bool {
    false
}

/// `explorer.exe "<this exe>"`. Its exit code means nothing, so only a failed spawn is an error.
#[cfg(windows)]
fn spawn_through_explorer() -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // From the Windows directory, not PATH: nothing else named explorer.exe must run.
    let windows_dir = std::env::var_os("SystemRoot")
        .ok_or_else(|| std::io::Error::other("SystemRoot is not set"))?;
    let explorer = Path::new(&windows_dir).join("explorer.exe");
    let exe = std::env::current_exe()?;
    // Always quoted: Explorer splits an unquoted argument at commas.
    std::process::Command::new(explorer)
        .raw_arg(format!("\"{}\"", exe.display()))
        .spawn()
        .map(drop)
}

#[cfg(not(windows))]
fn spawn_through_explorer() -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000;

    fn marker(age: u64) -> String {
        (NOW - age).to_string()
    }

    #[test]
    fn unrestricted_never_reopens() {
        assert_eq!(decide(false, false, None, NOW), Decision::Unrestricted);
        assert_eq!(decide(false, true, None, NOW), Decision::Unrestricted);
    }

    #[test]
    fn arguments_cannot_be_passed_on() {
        assert_eq!(decide(true, true, None, NOW), Decision::HasArguments);
    }

    #[test]
    fn reopens_without_a_marker_or_with_a_stale_one() {
        assert_eq!(decide(true, false, None, NOW), Decision::Reopen);
        for stale in [marker(60), marker(3600), "junk".into(), String::new()] {
            assert_eq!(decide(true, false, Some(&stale), NOW), Decision::Reopen);
        }
        // Written by a clock far ahead of ours.
        let future = (NOW + 3600).to_string();
        assert_eq!(decide(true, false, Some(&future), NOW), Decision::Reopen);
    }

    #[test]
    fn a_young_marker_stops_the_loop() {
        for young in [marker(0), marker(59), format!("{}\n", NOW + 1)] {
            assert_eq!(
                decide(true, false, Some(&young), NOW),
                Decision::AlreadyTried
            );
        }
    }

    #[test]
    fn nothing_to_do_outside_windows() {
        if cfg!(not(windows)) {
            assert_eq!(at_start(false), Start::Continue(None));
        }
    }
}
