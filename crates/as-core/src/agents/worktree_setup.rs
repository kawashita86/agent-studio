//! What a "New Worktree" agent gets so that the project can run in its folder: the chosen base
//! branch, the files of `.worktreeinclude`, a block of ports and the project's setup command.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::env::EnvOverrides;
use super::shell::{Os, ShellConfig, SpawnSpec, split_args};
use crate::git::{GitResult, GitRunner, GitWorktree, IncludeReport};
use crate::types::TerminalShellMode;

const FIRST_PORT: u16 = 20_000;
const LAST_PORT: u16 = 29_999;
pub const PORTS_PER_WORKTREE: u16 = 10;

const PORT_VAR: &str = "AGENT_STUDIO_PORT";
const COUNT_VAR: &str = "AGENT_STUDIO_PORT_COUNT";
const ROOT_VAR: &str = "AGENT_STUDIO_PROJECT_ROOT";
/// Holds the command for `cmd.exe`, whose quoting rules an argument could not carry.
const COMMAND_VAR: &str = "AGENT_STUDIO_SETUP_COMMAND";

pub(super) struct Prepared {
    pub worktree: GitWorktree,
    /// Folder of the main checkout: the key of the setup command and the project root.
    pub main: String,
    /// Lines for the agent's terminal about the copied files.
    pub notice: String,
}

/// Make the worktree and copy the included files into it. Blocking.
pub(super) fn prepare(dir: &Path, branch: &str, base: Option<&str>) -> GitResult<Prepared> {
    let git = GitRunner::new();
    let main = git.main_worktree(dir)?;
    let checkout = git.repo_root(dir)?;
    let worktree = git.worktree_create(dir, branch, base)?;
    let notice = match git.copy_worktree_includes(&checkout, Path::new(&worktree.path)) {
        Ok(report) => include_notice(report),
        Err(error) => {
            tracing::warn!(%error, "could not apply .worktreeinclude");
            "Could not copy the files of .worktreeinclude\r\n".into()
        }
    };
    Ok(Prepared {
        worktree,
        main: main.to_string_lossy().into_owned(),
        notice,
    })
}

fn include_notice(report: IncludeReport) -> String {
    let files = |n: u32| if n == 1 { "file" } else { "files" };
    let mut out = String::new();
    if report.copied > 0 {
        let n = report.copied;
        out += &format!("Copied {n} {} from .worktreeinclude\r\n", files(n));
    }
    if report.failed > 0 {
        let n = report.failed;
        out += &format!("Could not copy {n} {} from .worktreeinclude\r\n", files(n));
    }
    out
}

/// First port of the lowest block that none of `taken` (first ports) holds.
pub(super) fn free_port_block(taken: impl IntoIterator<Item = u16>) -> Option<u16> {
    let taken: HashSet<u16> = taken.into_iter().collect();
    (FIRST_PORT..=LAST_PORT - (PORTS_PER_WORKTREE - 1))
        .step_by(usize::from(PORTS_PER_WORKTREE))
        .find(|port| !taken.contains(port))
}

/// The main checkout of an agent saved without it: `<root>/.worktrees/<branch>`.
pub(super) fn root_of_worktree(path: &str) -> Option<String> {
    let parent = Path::new(path).parent()?;
    let root: PathBuf = parent.parent()?.to_path_buf();
    (parent.file_name()? == ".worktrees").then(|| root.to_string_lossy().into_owned())
}

/// The variables of a worktree agent. Without one they are removed, so that a daemon started
/// from inside an agent does not pass that agent's ports on.
pub(super) fn env_overrides(port: Option<u16>, root: Option<String>) -> EnvOverrides {
    EnvOverrides::from([
        (PORT_VAR.into(), port.map(|p| p.to_string())),
        (
            COUNT_VAR.into(),
            port.map(|_| PORTS_PER_WORKTREE.to_string()),
        ),
        (ROOT_VAR.into(), root),
    ])
}

/// How to run the user's command line in their shell (`env` gets what that needs).
pub(super) fn setup_spawn_spec(
    command: &str,
    config: &ShellConfig,
    os: Os,
    env: &mut HashMap<String, String>,
) -> SpawnSpec {
    let custom = config.mode == TerminalShellMode::Custom && !config.path.is_empty();
    let login = config.mode == TerminalShellMode::Login
        || (config.mode == TerminalShellMode::Auto && os != Os::Windows);
    if !custom && !login {
        return if os == Os::Windows {
            env.insert(COMMAND_VAR.into(), command.into());
            SpawnSpec {
                cmd: "cmd.exe".into(),
                args: vec!["/d".into(), "/c".into(), format!("%{COMMAND_VAR}%")],
            }
        } else {
            SpawnSpec {
                cmd: "/bin/sh".into(),
                args: vec!["-c".into(), command.into()],
            }
        };
    }
    let set = |name: &str| env.get(name).filter(|v| !v.is_empty()).cloned();
    let cmd = if custom {
        config.path.clone()
    } else if os == Os::Windows {
        set("PWSH").unwrap_or_else(|| "powershell.exe".into())
    } else {
        set("SHELL").unwrap_or_else(|| "/bin/bash".into())
    };
    let mut args = if !config.args.is_empty() {
        split_args(&config.args)
    } else if os != Os::Windows {
        vec!["-lc".into()]
    } else if custom {
        vec!["-Command".into()]
    } else {
        vec!["-NoLogo".into(), "-NoProfile".into(), "-Command".into()]
    };
    args.push(if os == Os::Windows {
        // PowerShell would exit with 0 or 1 whatever the program returned.
        format!(
            "$global:LASTEXITCODE = 0\n{command}\nif ($?) {{ exit 0 }}\nif ($LASTEXITCODE) {{ exit $LASTEXITCODE }}\nexit 1"
        )
    } else {
        command.into()
    });
    SpawnSpec { cmd, args }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn takes_the_lowest_free_block() {
        assert_eq!(free_port_block([]), Some(20_000));
        assert_eq!(free_port_block([20_000, 20_020]), Some(20_010));
        assert_eq!(free_port_block([20_010]), Some(20_000));
        let all: Vec<u16> = (20_000..30_000).step_by(10).collect();
        assert_eq!(all.last(), Some(&29_990));
        assert_eq!(free_port_block(all[..999].iter().copied()), Some(29_990));
        assert_eq!(free_port_block(all), None);
    }

    #[test]
    fn derives_the_root_only_from_our_worktree_layout() {
        let path = Path::new("repo").join(".worktrees").join("studio-a");
        assert_eq!(
            root_of_worktree(&path.to_string_lossy()),
            Some("repo".to_string())
        );
        assert_eq!(root_of_worktree("repo/other/x"), None);
    }

    fn spec(mode: TerminalShellMode, os: Os) -> (SpawnSpec, HashMap<String, String>) {
        let config = ShellConfig {
            mode,
            ..Default::default()
        };
        let mut env = HashMap::from([("SHELL".to_string(), "/bin/zsh".to_string())]);
        let spec = setup_spawn_spec("a && b \"c\"", &config, os, &mut env);
        (spec, env)
    }

    #[test]
    fn runs_the_command_line_unquoted_in_the_users_shell() {
        let (login, _) = spec(TerminalShellMode::Auto, Os::Linux);
        assert_eq!(login.cmd, "/bin/zsh");
        assert_eq!(login.args, ["-lc", "a && b \"c\""]);
        let (direct, _) = spec(TerminalShellMode::Direct, Os::MacOs);
        assert_eq!(direct.cmd, "/bin/sh");
        assert_eq!(direct.args, ["-c", "a && b \"c\""]);
    }

    #[test]
    fn windows_uses_cmd_by_default_and_powershell_as_login_shell() {
        let (direct, env) = spec(TerminalShellMode::Auto, Os::Windows);
        assert_eq!(direct.cmd, "cmd.exe");
        assert_eq!(direct.args, ["/d", "/c", "%AGENT_STUDIO_SETUP_COMMAND%"]);
        assert_eq!(env["AGENT_STUDIO_SETUP_COMMAND"], "a && b \"c\"");
        let (login, _) = spec(TerminalShellMode::Login, Os::Windows);
        assert_eq!(login.cmd, "powershell.exe");
        assert!(login.args[3].contains("\na && b \"c\"\n"));
        assert!(login.args[3].contains("exit $LASTEXITCODE"));
    }
}
