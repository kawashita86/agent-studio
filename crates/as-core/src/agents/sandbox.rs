//! Claude Code's own sandbox, the step between asking for everything and YOLO: shell commands run
//! inside the sandbox without asking, and file edits in the project are accepted.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::shell::Os;
use crate::types::ProviderId;

/// Whether a program is on the given `PATH`.
pub type ProgramLookup = Arc<dyn Fn(&str, Option<&str>) -> bool + Send + Sync>;

/// Whether bubblewrap can do what Claude needs, with the agent's environment.
pub type SandboxProbe = Arc<dyn Fn(&HashMap<String, String>) -> bool + Send + Sync>;

const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Claude makes a user namespace inside bubblewrap's. AppArmor profiles for bwrap (Ubuntu's, also
/// installed by Lutris and others) can allow the first and block the second: Claude then starts
/// and every command fails with a message about `apply-seccomp`.
fn nested_namespaces_work(env: &HashMap<String, String>) -> bool {
    let child = crate::process::background_command("bwrap")
        .args(["--unshare-user", "--unshare-pid", "--ro-bind", "/", "/"])
        .args(["--dev", "/dev", "--proc", "/proc"])
        .args(["unshare", "--user", "--map-root-user", "true"])
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return false };
    let deadline = Instant::now() + PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// The machine the agents run on, injectable so every OS is testable.
#[derive(Clone)]
pub struct SandboxHost {
    os: Os,
    has_program: ProgramLookup,
    probe: SandboxProbe,
    /// The probe passed once; a failure is probed again, as the user may have repaired it.
    works: Arc<AtomicBool>,
}

impl Default for SandboxHost {
    fn default() -> Self {
        Self::new(
            Os::current(),
            Arc::new(|name, path| which::which_in(name, path, Path::new(".")).is_ok()),
            Arc::new(nested_namespaces_work),
        )
    }
}

impl SandboxHost {
    pub fn new(os: Os, has_program: ProgramLookup, probe: SandboxProbe) -> Self {
        Self {
            os,
            has_program,
            probe,
            works: Arc::default(),
        }
    }

    /// The `(yolo, sandbox)` an agent gets for what was asked. Only Claude has this sandbox, and
    /// not on native Windows. The two exclude each other and the sandbox wins; where it was asked
    /// for but Claude cannot have it, the agent asks: it never skips everything instead.
    pub fn permissions(&self, provider: ProviderId, yolo: bool, sandbox: bool) -> (bool, bool) {
        if provider != ProviderId::Claude {
            return (yolo, false);
        }
        (yolo && !sandbox, sandbox && self.os != Os::Windows)
    }

    /// Whether a sandboxed Claude can start with this environment. Linux needs two programs and
    /// a system that lets them work.
    pub fn check(&self, env: &HashMap<String, String>) -> Result<(), String> {
        if self.os != Os::Linux {
            return Ok(());
        }
        let path = env.get("PATH").map(String::as_str);
        let missing: Vec<&str> = ["bwrap", "socat"]
            .into_iter()
            .filter(|name| !(self.has_program)(name, path))
            .collect();
        if missing.is_empty() {
            if self.works.load(Ordering::Relaxed) || (self.probe)(env) {
                self.works.store(true, Ordering::Relaxed);
                return Ok(());
            }
            return Err("Claude's sandbox cannot work on this system: bubblewrap is installed but not allowed to do what Claude needs, usually because of AppArmor. See https://code.claude.com/docs/en/sandbox-troubleshooting".into());
        }
        Err(format!(
            "Claude's sandbox needs the packages bubblewrap and socat (not found: {}). Install them, for example with: sudo apt install bubblewrap socat",
            missing.join(", ")
        ))
    }
}

/// The settings a sandboxed agent adds to `--settings`. `failIfUnavailable` keeps Claude from
/// running commands unsandboxed, without a word, where the sandbox does not work.
pub fn settings() -> Map<String, Value> {
    let mut root = Map::new();
    root.insert(
        "sandbox".into(),
        json!({
            "enabled": true,
            "autoAllowBashIfSandboxed": true,
            "failIfUnavailable": true,
        }),
    );
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn host(os: Os, installed: &'static [&'static str]) -> SandboxHost {
        SandboxHost::new(
            os,
            Arc::new(move |name, _| installed.contains(&name)),
            Arc::new(|_| true),
        )
    }

    #[test]
    fn only_claude_off_windows_gets_the_sandbox_and_it_wins_over_yolo() {
        use ProviderId::{Claude, Codex, Opencode};
        for os in [Os::Linux, Os::MacOs] {
            let h = host(os, &[]);
            assert_eq!(h.permissions(Claude, false, false), (false, false));
            assert_eq!(h.permissions(Claude, true, false), (true, false));
            assert_eq!(h.permissions(Claude, false, true), (false, true));
            assert_eq!(h.permissions(Claude, true, true), (false, true));
        }
        let windows = host(Os::Windows, &[]);
        assert_eq!(windows.permissions(Claude, false, true), (false, false));
        assert_eq!(windows.permissions(Claude, true, true), (false, false));
        assert_eq!(windows.permissions(Claude, true, false), (true, false));
        let linux = host(Os::Linux, &[]);
        assert_eq!(linux.permissions(Codex, true, true), (true, false));
        assert_eq!(linux.permissions(Opencode, false, true), (false, false));
    }

    #[test]
    fn linux_needs_bwrap_and_socat() {
        let env = HashMap::new();
        assert!(host(Os::Linux, &["bwrap", "socat"]).check(&env).is_ok());
        let err = host(Os::Linux, &["bwrap"]).check(&env).unwrap_err();
        assert!(err.contains("not found: socat)"), "{err}");
        assert!(err.contains("sudo apt install bubblewrap socat"), "{err}");
        let err = host(Os::Linux, &[]).check(&env).unwrap_err();
        assert!(err.contains("not found: bwrap, socat"), "{err}");
        assert!(host(Os::MacOs, &[]).check(&env).is_ok());
    }

    #[test]
    fn a_blocked_bubblewrap_is_refused_and_probed_again_until_it_works() {
        let allowed = Arc::new(AtomicBool::new(false));
        let now = allowed.clone();
        let host = SandboxHost::new(
            Os::Linux,
            Arc::new(|_, _| true),
            Arc::new(move |_| now.load(Ordering::Relaxed)),
        );
        let env = HashMap::new();
        assert!(host.check(&env).unwrap_err().contains("AppArmor"));
        allowed.store(true, Ordering::Relaxed);
        assert_eq!(host.check(&env), Ok(()));
        // Not probed at every start.
        allowed.store(false, Ordering::Relaxed);
        assert_eq!(host.check(&env), Ok(()));
    }
}
