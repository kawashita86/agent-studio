//! OpenCode's own status: a plugin (written into the data folder) is added to the agent through
//! `OPENCODE_CONFIG_CONTENT` and writes `<data dir>/opencode-status/<agent>.json`. `opencode.js`
//! is for 1.x (measured with 1.19.6), the folder made from `opencode2.js` for 2.x (2.6.7), which
//! also gets its model this way. A version with another plugin API never writes, and then the
//! output-silence rule applies.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use super::{LiveReport, ReportedStatus};
use crate::agents::providers::get_provider;
use crate::overview::waiting_text::one_line;
use crate::overview::{OverviewStatus, UsageLimit, WaitingReason};
use crate::types::ProviderId;

const PLUGIN: &str = include_str!("opencode.js");
const PLUGIN_FILE: &str = "agent-studio.js";
const PLUGIN_V2: &str = include_str!("opencode2.js");
/// OpenCode 2.x loads a plugin only from a folder.
const PLUGIN_V2_DIR: &str = "agent-studio-v2";
const PLUGIN_V2_PACKAGE: &str = r#"{"name":"agent-studio-status","version":"1.0.0","type":"module","main":"./index.js","exports":{"./server":"./index.js",".":"./index.js"}}"#;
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
    /// The session the user talks in (1.x only: 2.x is given its id by the catalog search).
    pub session: Option<String>,
}

impl OpencodeStatus {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Write the plugins (at daemon start).
    pub fn install(&self) -> std::io::Result<()> {
        let v2 = self.dir.join(PLUGIN_V2_DIR);
        std::fs::create_dir_all(&v2)?;
        std::fs::write(self.dir.join(PLUGIN_FILE), PLUGIN)?;
        std::fs::write(v2.join("package.json"), PLUGIN_V2_PACKAGE)?;
        std::fs::write(v2.join("index.js"), PLUGIN_V2)
    }

    /// Add the plugin for this major version (and for 2.x the model) to the environment of a new
    /// agent. `None` (environment untouched) when the user's own `OPENCODE_CONFIG_CONTENT` cannot
    /// be merged.
    pub fn prepare(
        &self,
        agent_id: &str,
        env: &mut HashMap<String, String>,
        major: u32,
        model: &str,
    ) -> Option<StatusFile> {
        let (plugin, model) = if major >= 2 {
            (PLUGIN_V2_DIR, Some(model))
        } else {
            (PLUGIN_FILE, None)
        };
        let url = url::Url::from_file_path(self.dir.join(plugin)).ok()?;
        let content = merge_config(
            env.get(CONFIG_ENV).map(String::as_str),
            Some(url.as_str()),
            model,
        )?;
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

/// OpenCode 2.x has no `--model`: the model alone, for an agent without the status plugin.
pub fn add_model(env: &mut HashMap<String, String>, model: &str) {
    match merge_config(env.get(CONFIG_ENV).map(String::as_str), None, Some(model)) {
        Some(content) => {
            env.insert(CONFIG_ENV.into(), content);
        }
        None => tracing::warn!(
            "{CONFIG_ENV} is not a JSON object: OpenCode starts without the chosen model"
        ),
    }
}

/// `existing` with `plugin` added to its `plugin` array and `model` set (over the user's own);
/// `None` when `existing` is not a JSON object (or its `plugin` is not an array).
fn merge_config(
    existing: Option<&str>,
    plugin: Option<&str>,
    model: Option<&str>,
) -> Option<String> {
    let mut config = match existing.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => serde_json::from_str::<Value>(text).ok()?,
        None => Value::Object(Default::default()),
    };
    let object = config.as_object_mut()?;
    if let Some(model) = model.filter(|m| !m.is_empty()) {
        object.insert("model".into(), Value::String(model.to_string()));
    }
    if let Some(plugin) = plugin {
        let list = object
            .entry("plugin")
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()?;
        if !list.iter().any(|v| v.as_str() == Some(plugin)) {
            list.push(Value::String(plugin.to_string()));
        }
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
    /// 2.x: why the last execution failed.
    #[serde(default)]
    limit: Option<Retry>,
    #[serde(default)]
    turns: u64,
    #[serde(default)]
    session: Option<Value>,
}

#[derive(Deserialize)]
struct Retry {
    #[serde(default)]
    message: String,
    /// The error type of 2.x.
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    next: Option<f64>,
}

impl Retry {
    /// The usage limit this error stands for, if it is one.
    fn usage_limit(self, continues_by_itself: bool) -> Option<UsageLimit> {
        let limit_type = self.kind.as_deref().is_some_and(|k| {
            k == "provider.quota" || (k.starts_with("provider.") && k.ends_with("-limit"))
        });
        (limit_type || is_limit(&self.message)).then(|| UsageLimit {
            resets_at: self.next.filter(|n| *n > 0.0).map(|n| n as i64),
            continues_by_itself,
        })
    }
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

/// `value` when it is an OpenCode session id and nothing else: it goes on a command line.
fn session_id(value: &Value) -> Option<String> {
    let id = value.as_str()?;
    let found = get_provider(ProviderId::Opencode)
        .session_id_regex()?
        .find(id)?;
    (found.as_str() == id).then(|| id.to_string())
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
            usage_limit = raw.retry.and_then(|r| r.usage_limit(true));
            ReportedStatus::plain(OverviewStatus::Working)
        }
        "idle" => {
            usage_limit = raw.limit.and_then(|r| r.usage_limit(false));
            ReportedStatus::plain(OverviewStatus::Idle)
        }
        _ => return None,
    };
    Some(Report {
        live: LiveReport {
            status: Some(status),
            usage_limit,
        },
        turns: raw.turns,
        session: raw.session.as_ref().and_then(session_id),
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
