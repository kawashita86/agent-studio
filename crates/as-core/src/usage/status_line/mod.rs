//! Plan limits through Claude Code's status line, the documented source of `rate_limits`: every
//! interactive Claude agent gets a `--settings` file whose `statusLine` command saves the JSON
//! Claude Code sends to `<data dir>/claude-status/<account key>/<agent id>.json`, and
//! [`reader::StatusLimitsReader`] reads those files. No sign-in token is read and nothing is sent
//! anywhere.

pub mod account;
pub mod git_bash;
pub mod reader;
pub mod settings;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use parking_lot::Mutex;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use self::account::{Account, claude_json_path, parse_account, read_claude_json, unknown_account};
use self::git_bash::find_git_bash;
use self::settings::{
    Plan, Runner, git_bash_command, plan, read_user_settings, settings_json, unix_command,
    windows_command,
};
use crate::usage::types::LimitsReason;

const SCRIPT_SH: &str = include_str!("status.sh");
const SCRIPT_PS1: &str = include_str!("status.ps1");
/// Saved figures older than this are deleted when the daemon starts.
const MAX_AGE: Duration = Duration::from_secs(8 * 24 * 60 * 60);
const SETTINGS_SUFFIX: &str = ".settings.json";

struct CachedAccount {
    modified: Option<SystemTime>,
    len: u64,
    account: Account,
}

/// `--settings` with the JSON itself, for an agent without a settings file of ours.
pub fn inline_args(settings: &Map<String, Value>) -> Vec<String> {
    if settings.is_empty() {
        return Vec::new();
    }
    let json = Value::Object(settings.clone()).to_string();
    vec!["--settings".into(), json]
}

/// The `claude-status` folder: scripts, per-agent settings files and saved figures.
pub struct ClaudeStatusLine {
    dir: PathBuf,
    home: PathBuf,
    accounts: Mutex<HashMap<PathBuf, CachedAccount>>,
    /// Accounts whose latest spawn could not use the status line.
    blocked: Mutex<HashMap<String, LimitsReason>>,
}

/// A file name for an agent id; ids that could leave the folder are hashed.
fn file_stem(agent_id: &str) -> String {
    let safe = !agent_id.is_empty()
        && agent_id.len() <= 100
        && !agent_id.starts_with('.')
        && agent_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if safe {
        return agent_id.to_string();
    }
    Sha256::digest(agent_id.as_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Atomic write of a file only the user can read or change.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let _ = std::fs::remove_file(&tmp);
    let written = options
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Delete temp leftovers and files last written before `limit`.
fn delete_old(dir: &Path, limit: SystemTime, depth: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            if depth > 0 {
                delete_old(&path, limit, depth - 1);
            }
        } else if path.extension().is_some_and(|e| e == "tmp")
            || meta.modified().is_ok_and(|m| m < limit)
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

impl ClaudeStatusLine {
    /// `dir` is `<data dir>/claude-status`, `home` the user's home folder.
    pub fn new(dir: PathBuf, home: PathBuf) -> Self {
        Self {
            dir: std::path::absolute(&dir).unwrap_or(dir),
            home,
            accounts: Mutex::default(),
            blocked: Mutex::default(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    fn sh_script(&self) -> PathBuf {
        self.dir.join("status.sh")
    }

    fn ps_script(&self) -> PathBuf {
        self.dir.join("status.ps1")
    }

    fn settings_file(&self, agent_id: &str) -> PathBuf {
        self.dir
            .join(format!("{}{SETTINGS_SUFFIX}", file_stem(agent_id)))
    }

    /// Daemon start: drop old files and temp leftovers, rewrite the scripts.
    pub fn install(&self) -> std::io::Result<()> {
        create_private_dir(&self.dir)?;
        if let Some(limit) = SystemTime::now().checked_sub(MAX_AGE) {
            delete_old(&self.dir, limit, 1);
        }
        // A checkout on Windows may have CRLF line endings, which sh does not accept.
        write_private(&self.sh_script(), &SCRIPT_SH.replace('\r', ""))?;
        if cfg!(windows) {
            write_private(&self.ps_script(), SCRIPT_PS1)?;
        }
        Ok(())
    }

    /// The account of a profile now; the last good answer while the file cannot be parsed.
    pub fn account(&self, config_dir: &Path) -> Account {
        let path = claude_json_path(&self.home, config_dir);
        let Ok(meta) = std::fs::metadata(&path) else {
            return unknown_account(config_dir, false);
        };
        let (modified, len) = (meta.modified().ok(), meta.len());
        let mut cache = self.accounts.lock();
        if let Some(c) = cache.get(&path)
            && c.modified == modified
            && c.len == len
        {
            return c.account.clone();
        }
        let parsed = read_claude_json(&path)
            .ok()
            .and_then(|text| parse_account(&text, config_dir));
        match parsed {
            Some(account) => {
                cache.insert(
                    path,
                    CachedAccount {
                        modified,
                        len,
                        account: account.clone(),
                    },
                );
                account
            }
            None => cache
                .get(&path)
                .map_or_else(|| unknown_account(config_dir, true), |c| c.account.clone()),
        }
    }

    /// Why the latest spawn of this account went without the status line.
    pub fn blocked(&self, account_key: &str) -> Option<LimitsReason> {
        self.blocked.lock().get(account_key).copied()
    }

    /// Git Bash as the given environment has it (Windows).
    fn git_bash(env: &HashMap<String, String>) -> Option<String> {
        find_git_bash(env, |p| Path::new(p).is_file())
    }

    /// The arguments that give a Claude agent about to be spawned our status line and the `extra`
    /// settings. When the user's settings rule the status line out or anything fails, the agent
    /// starts without it, but never without `extra`: that then goes inline.
    /// `env` is the environment the agent gets.
    pub fn spawn_args(
        &self,
        agent_id: &str,
        project_dir: &str,
        config_dir: &Path,
        env: &HashMap<String, String>,
        extra: &Map<String, Value>,
    ) -> Vec<String> {
        match self.write_settings(agent_id, Path::new(project_dir), config_dir, env, extra) {
            Ok(Some(file)) => vec!["--settings".into(), file],
            Ok(None) => inline_args(extra),
            Err(err) => {
                tracing::warn!(agent = %agent_id, %err, "cannot set up the status line");
                inline_args(extra)
            }
        }
    }

    fn write_settings(
        &self,
        agent_id: &str,
        project_dir: &Path,
        config_dir: &Path,
        env: &HashMap<String, String>,
        extra: &Map<String, Value>,
    ) -> std::io::Result<Option<String>> {
        let key = self.account(config_dir).key;
        let user = read_user_settings(Some(project_dir), config_dir);
        let file = self.settings_file(agent_id);
        let (fields, runner) = match plan(&user, cfg!(windows), || Self::git_bash(env)) {
            Plan::Inject { fields, runner } => (fields, runner),
            Plan::Blocked(reason) => {
                self.blocked.lock().insert(key, reason);
                let _ = std::fs::remove_file(file);
                return Ok(None);
            }
        };
        let script = match runner {
            Runner::PowerShell => self.ps_script(),
            Runner::Sh { .. } | Runner::GitBash { .. } => self.sh_script(),
        };
        if !script.is_file() {
            return Err(std::io::Error::other("the status line script is missing"));
        }
        let out_dir = self.dir.join(&key);
        create_private_dir(&out_dir)?;
        let out = out_dir.join(format!("{}.json", file_stem(agent_id)));
        let (Some(script), Some(out), Some(path)) = (script.to_str(), out.to_str(), file.to_str())
        else {
            return Err(std::io::Error::other("the data folder path is not UTF-8"));
        };
        let command = match &runner {
            Runner::Sh { user_command } => unix_command(script, out, user_command.as_deref()),
            Runner::GitBash { bash, user_command } => {
                git_bash_command(bash, script, out, user_command)
            }
            Runner::PowerShell => windows_command(script, out).ok_or_else(|| {
                std::io::Error::other("the data folder path cannot be quoted safely")
            })?,
        };
        write_private(&file, &settings_json(fields, command, extra))?;
        self.blocked.lock().remove(&key);
        Ok(Some(path.to_string()))
    }

    /// An agent was removed. Its saved figures stay: they are still the account's.
    pub fn forget(&self, agent_id: &str) {
        let _ = std::fs::remove_file(self.settings_file(agent_id));
    }
}

#[cfg(test)]
mod tests;
