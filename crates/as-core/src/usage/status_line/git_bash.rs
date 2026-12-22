//! Where Git Bash is on Windows. Claude Code runs status line commands through it when it is
//! installed; a wrong guess would blank the user's line, so only sure places count.

use std::collections::HashMap;

pub const GIT_BASH_ENV: &str = "CLAUDE_CODE_GIT_BASH_PATH";

/// Windows variable names are not case sensitive.
fn var<'a>(env: &'a HashMap<String, String>, name: &str) -> Option<&'a str> {
    env.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

/// `bash.exe` in a Windows system folder or in `WindowsApps` starts WSL, not Git Bash.
fn is_wsl(path: &str) -> bool {
    path.to_ascii_lowercase()
        .split('/')
        .any(|part| ["system32", "syswow64", "sysnative", "windowsapps"].contains(&part))
}

fn clean(path: &str) -> String {
    path.trim_matches('"')
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string()
}

/// The install folder of the Git whose `git.exe` sits in `dir` (`cmd`, `bin` or `mingw64/bin`).
fn git_root(dir: &str) -> Option<&str> {
    let (parent, last) = dir.rsplit_once('/')?;
    if !["cmd", "bin"].iter().any(|n| last.eq_ignore_ascii_case(n)) {
        return None;
    }
    match parent.rsplit_once('/') {
        Some((root, name))
            if ["mingw64", "mingw32", "clangarm64"]
                .iter()
                .any(|n| name.eq_ignore_ascii_case(n)) =>
        {
            Some(root)
        }
        _ => Some(parent),
    }
}

/// `bash.exe` of Git for Windows, with forward slashes: `CLAUDE_CODE_GIT_BASH_PATH`, then next to
/// the `git.exe` on `PATH`, then the standard install folders. `env` is the agent's environment.
pub fn find_git_bash(
    env: &HashMap<String, String>,
    is_file: impl Fn(&str) -> bool,
) -> Option<String> {
    let usable = |path: &str| !is_wsl(path) && is_file(path);
    if let Some(set) = var(env, GIT_BASH_ENV) {
        // A broken setting is for the user to fix, not for us to guess around.
        return Some(clean(set)).filter(|p| usable(p));
    }
    let from_path = var(env, "PATH")
        .unwrap_or_default()
        .split(';')
        .map(clean)
        .filter(|dir| !dir.is_empty() && is_file(&format!("{dir}/git.exe")))
        .find_map(|dir| {
            let bash = format!("{}/bin/bash.exe", git_root(&dir)?);
            usable(&bash).then_some(bash)
        });
    if from_path.is_some() {
        return from_path;
    }
    [
        ("ProgramFiles", "Git"),
        ("ProgramW6432", "Git"),
        ("ProgramFiles(x86)", "Git"),
        ("LOCALAPPDATA", "Programs/Git"),
    ]
    .into_iter()
    .filter_map(|(name, rest)| Some(format!("{}/{rest}/bin/bash.exe", clean(var(env, name)?))))
    .find(|bash| usable(bash))
}
