//! OpenCode's own status: the plugin `opencode.js` (written into the data folder) is added to the
//! agent through `OPENCODE_CONFIG_CONTENT` and writes `<data dir>/opencode-status/<agent>.json`.
//! Measured with OpenCode 1.19.6; a version with another plugin API never writes, and then the
//! output-silence rule applies.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use super::{LiveReport, ReportedStatus};
use crate::overview::waiting_text::one_line;
use crate::overview::{OverviewStatus, UsageLimit, WaitingReason};

const PLUGIN: &str = include_str!("opencode.js");
const PLUGIN_FILE: &str = "agent-studio.js";
const CONFIG_ENV: &str = "OPENCODE_CONFIG_CONTENT";
const FILE_ENV: &str = "AGENT_STUDIO_OPENCODE_STATUS_FILE";
const TOKEN_ENV: &str = "AGENT_STUDIO_OPENCODE_STATUS_TOKEN";
/// A status file is a few hundred bytes; anything large is not ours.
const MAX_FILE_BYTES: u64 = 64 * 1024;

/// The `opencode-status` folder.
#[derive(Debug, Clone)]
pub struct OpencodeStatus {
    dir: PathBuf,
}

/// The status file of one OpenCode process.
#[derive(Debug, Clone)]
pub struct StatusFile {
    pub path: PathBuf,
    token: String,
}

/// What a status file says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub live: LiveReport,
    /// Turns finished since the process started.
    pub turns: u64,
}

impl OpencodeStatus {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Write the plugin (at daemon start).
    pub fn install(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(self.dir.join(PLUGIN_FILE), PLUGIN)
    }

    /// Add the plugin to the environment of a new agent. `None` (environment untouched) when the
    /// user's own `OPENCODE_CONFIG_CONTENT` cannot be merged.
    pub fn prepare(&self, agent_id: &str, env: &mut HashMap<String, String>) -> Option<StatusFile> {
        let url = url::Url::from_file_path(self.dir.join(PLUGIN_FILE)).ok()?;
        let content = merge_config(env.get(CONFIG_ENV).map(String::as_str), url.as_str())?;
        let name: String = agent_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let file = StatusFile {
            path: self.dir.join(format!("{name}.json")),
            token: uuid::Uuid::new_v4().simple().to_string(),
        };
        // A file of an earlier run; the token rejects it anyway.
        let _ = std::fs::remove_file(&file.path);
        env.insert(CONFIG_ENV.into(), content);
        env.insert(FILE_ENV.into(), file.path.to_string_lossy().into_owned());
        env.insert(TOKEN_ENV.into(), file.token.clone());
        Some(file)
    }
}

/// `existing` with `plugin` added to its `plugin` array; `None` when `existing` is not a JSON
/// object (or its `plugin` is not an array).
fn merge_config(existing: Option<&str>, plugin: &str) -> Option<String> {
    let mut config = match existing.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => serde_json::from_str::<Value>(text).ok()?,
        None => Value::Object(Default::default()),
    };
    let list = config
        .as_object_mut()?
        .entry("plugin")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()?;
    if !list.iter().any(|v| v.as_str() == Some(plugin)) {
        list.push(Value::String(plugin.to_string()));
    }
    Some(config.to_string())
}

#[derive(Deserialize)]
struct Raw {
    token: String,
    state: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    retry: Option<Retry>,
    #[serde(default)]
    turns: u64,
}

#[derive(Deserialize)]
struct Retry {
    #[serde(default)]
    message: String,
    #[serde(default)]
    next: Option<f64>,
}

/// Whether a retry message says that a usage or rate limit was hit.
fn is_limit(message: &str) -> bool {
    let m = message.to_lowercase();
    [
        "usage limit",
        "rate limit",
        "rate_limit",
        "too many requests",
        "quota",
    ]
    .iter()
    .any(|p| m.contains(p))
}

fn parse(bytes: &[u8], token: &str) -> Option<Report> {
    let raw: Raw = serde_json::from_slice(bytes).ok()?;
    if raw.token != token {
        return None;
    }
    let mut usage_limit = None;
    let status = match raw.state.as_str() {
        "needs-you" => ReportedStatus {
            status: OverviewStatus::NeedsYou,
            waiting_reason: Some(match raw.reason.as_deref() {
                Some("permission") => WaitingReason::Permission,
                Some("question") => WaitingReason::Question,
                _ => WaitingReason::Other,
            }),
            waiting_text: raw.text.as_deref().and_then(one_line),
        },
        "working" => ReportedStatus::plain(OverviewStatus::Working),
        "retry" => {
            usage_limit = raw
                .retry
                .filter(|r| is_limit(&r.message))
                .map(|r| UsageLimit {
                    resets_at: r.next.filter(|n| *n > 0.0).map(|n| n as i64),
                    continues_by_itself: true,
                });
            ReportedStatus::plain(OverviewStatus::Working)
        }
        "idle" => ReportedStatus::plain(OverviewStatus::Idle),
        _ => return None,
    };
    Some(Report {
        live: LiveReport {
            status: Some(status),
            usage_limit,
        },
        turns: raw.turns,
    })
}

impl StatusFile {
    /// The current report; `None` when there is none yet or it cannot be trusted (not a regular
    /// file, too large, half written, another process's).
    pub fn read(&self) -> Option<Report> {
        read_capped(&self.path).and_then(|bytes| parse(&bytes, &self.token))
    }
}

fn read_capped(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut out = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_FILE_BYTES)
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
}

#[cfg(test)]
mod tests;
