//! The user's effective status line, and the settings file Agent Studio passes with `--settings`.
//! The user's files are only read.

use std::path::Path;

use serde_json::{Map, Value};

use super::account::read_capped;
use crate::usage::types::LimitsReason;

const MAX_SETTINGS_BYTES: u64 = 4 * 1024 * 1024;

/// What the settings say, highest level first.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct UserSettings {
    pub hooks_disabled: bool,
    /// The `statusLine` value of the highest level that sets one.
    pub status_line: Option<Value>,
}

/// Project `settings.local.json`, project `settings.json` (when `project_dir` is given), then the
/// profile's `settings.json`. A missing or unreadable file says nothing.
pub fn read_user_settings(project_dir: Option<&Path>, config_dir: &Path) -> UserSettings {
    let mut files = Vec::new();
    if let Some(project) = project_dir {
        files.push(project.join(".claude").join("settings.local.json"));
        files.push(project.join(".claude").join("settings.json"));
    }
    files.push(config_dir.join("settings.json"));
    let mut hooks = None;
    let mut status_line = None;
    for file in files {
        let Some(Value::Object(settings)) = read_capped(&file, MAX_SETTINGS_BYTES)
            .ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
        else {
            continue;
        };
        if hooks.is_none() {
            hooks = settings.get("disableAllHooks").and_then(Value::as_bool);
        }
        if status_line.is_none() {
            status_line = settings.get("statusLine").filter(|v| !v.is_null()).cloned();
        }
    }
    UserSettings {
        hooks_disabled: hooks == Some(true),
        status_line,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// Use our status line, carrying over the user's fields.
    Inject {
        fields: Map<String, Value>,
        runner: Runner,
    },
    /// Leave the user's settings in charge.
    Blocked(LimitsReason),
}

/// What runs our command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runner {
    /// Linux and macOS: `status.sh`, chaining the user's command.
    Sh { user_command: Option<String> },
    /// Windows without an own status line: `status.ps1`, the form both Windows shells accept.
    PowerShell,
    /// Windows with an own status line: `status.sh` under Git Bash, chaining it.
    GitBash { bash: String, user_command: String },
}

/// `git_bash` is only asked on Windows when there is an own status line to keep.
pub fn plan(
    settings: &UserSettings,
    windows: bool,
    git_bash: impl FnOnce() -> Option<String>,
) -> Plan {
    if settings.hooks_disabled {
        return Plan::Blocked(LimitsReason::HooksDisabled);
    }
    let Some(status_line) = &settings.status_line else {
        return Plan::Inject {
            fields: Map::new(),
            runner: if windows {
                Runner::PowerShell
            } else {
                Runner::Sh { user_command: None }
            },
        };
    };
    let own = status_line
        .as_object()
        .filter(|o| o.get("type").and_then(Value::as_str) == Some("command"))
        .and_then(|o| {
            let command = o.get("command")?.as_str()?;
            (!command.trim().is_empty()).then(|| (o.clone(), command.to_string()))
        });
    let Some((fields, user_command)) = own else {
        return Plan::Blocked(LimitsReason::OwnStatusLine);
    };
    let runner = if !windows {
        Runner::Sh {
            user_command: Some(user_command),
        }
    } else if let Some(bash) = git_bash() {
        Runner::GitBash { bash, user_command }
    } else {
        return Plan::Blocked(LimitsReason::OwnStatusLine);
    };
    Plan::Inject { fields, runner }
}

/// One POSIX shell word, always single-quoted.
fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

fn script_command(shell: String, script: &str, out: &str, user_command: Option<&str>) -> String {
    let mut command = format!("{shell} {} {}", sh_quote(script), sh_quote(out));
    if let Some(user) = user_command {
        command.push(' ');
        command.push_str(&sh_quote(user));
    }
    command
}

pub fn unix_command(script: &str, out: &str, user_command: Option<&str>) -> String {
    script_command("sh".into(), script, out, user_command)
}

/// For Git Bash, which also takes `C:/...` paths. `bash` is named in full: a bare `bash` on a
/// Windows `PATH` can be WSL.
pub fn git_bash_command(bash: &str, script: &str, out: &str, user_command: &str) -> String {
    let slashes = |p: &str| p.replace('\\', "/");
    script_command(
        sh_quote(&slashes(bash)),
        &slashes(script),
        &slashes(out),
        Some(user_command),
    )
}

/// The same text works in Git Bash and PowerShell. `None` for a path that would be expanded or
/// end the quoting.
pub fn windows_command(script: &str, out: &str) -> Option<String> {
    let (script, out) = (script.replace('\\', "/"), out.replace('\\', "/"));
    if [&script, &out].iter().any(|p| p.contains(['"', '$', '`'])) {
        return None;
    }
    Some(format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -File \"{script}\" \"{out}\""
    ))
}

/// The content of the `--settings` file: `statusLine`, plus what the agent's options need (`extra`).
/// Claude Code gets one `--settings` only.
pub fn settings_json(
    mut fields: Map<String, Value>,
    command: String,
    extra: &Map<String, Value>,
) -> String {
    fields.insert("type".into(), "command".into());
    fields.insert("command".into(), command.into());
    let mut root = extra.clone();
    root.insert("statusLine".into(), Value::Object(fields));
    Value::Object(root).to_string()
}
