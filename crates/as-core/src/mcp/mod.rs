//! MCP servers of the agent CLIs: scan, change and back up their config files.
//!
//! Agent Studio has no MCP config of its own: it reads and edits the files of Claude Code
//! (`~/.claude*/.claude.json`, `.mcp.json`, `settings.json`, plugins), Codex (`~/.codex/config.toml`,
//! `.codex/config.toml`) and OpenCode (`opencode.json(c)`, both the V1 `mcp.<name>` and the V2
//! `mcp.servers.<name>` layout). Files are parsed tolerantly (an unknown key never fails a scan) and
//! edited in place (comments, order and formatting are kept; JSONC via a CST, TOML via `toml_edit`).
//! Every write is backed up first so it can be undone.
//!
//! The scan returns real values (needed to start servers and to copy them); [`McpInventory::masked`]
//! is what goes to the GUI. Checking servers (network, child processes) lives in the daemon.

mod apply;
mod claude;
pub mod cli_list;
mod codex;
pub mod jsonedit;
mod model;
mod opencode;
pub mod snippet;

use std::path::{Path, PathBuf};

pub use apply::{apply, plan, prune_backups, undo};
pub use model::*;

use crate::types::ProviderId;

#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error("MCP server not found: {0}")]
    NotFound(String),
    #[error("{0} servers cannot be changed here")]
    ReadOnly(&'static str),
    #[error("choose a project first: this change applies to one project")]
    NeedsProject,
    #[error("{0}")]
    Invalid(String),
    #[error("cannot read {path}: {msg}")]
    Parse { path: String, msg: String },
    #[error("{0}")]
    Io(String),
}

/// Where the agent CLIs keep their config.
#[derive(Debug, Clone)]
pub struct McpScanOptions {
    pub home: PathBuf,
    /// Every Claude profile (config dir), default first.
    pub claude_config_dirs: Vec<PathBuf>,
    /// `$CODEX_HOME` or `~/.codex`.
    pub codex_home: PathBuf,
    /// `$XDG_CONFIG_HOME/opencode` or `~/.config/opencode`.
    pub opencode_config_dir: PathBuf,
}

impl McpScanOptions {
    pub fn from_env() -> Self {
        let home = crate::paths::home_dir();
        let env = std::env::var("CLAUDE_CONFIG_DIR").ok();
        let claude_config_dirs = crate::sessions::profiles::list_profiles(&home, env.as_deref())
            .into_iter()
            .map(|p| PathBuf::from(p.config_dir))
            .collect();
        let codex_home = std::env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"));
        let opencode_config_dir = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("opencode");
        Self {
            home,
            claude_config_dirs,
            codex_home,
            opencode_config_dir,
        }
    }

    /// Fixed locations under one folder (tests).
    pub fn under(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            claude_config_dirs: vec![home.join(".claude")],
            codex_home: home.join(".codex"),
            opencode_config_dir: home.join(".config").join("opencode"),
        }
    }
}

/// Every MCP server the three CLIs define, with project/local scopes resolved for `project_dir`.
pub fn scan(opts: &McpScanOptions, project_dir: Option<&Path>) -> McpInventory {
    let project_dir = project_dir.filter(|p| !p.as_os_str().is_empty());
    let mut inv = McpInventory {
        project_dir: project_dir
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        claude_config_dirs: opts
            .claude_config_dirs
            .iter()
            .map(|d| d.to_string_lossy().into_owned())
            .collect(),
        ..Default::default()
    };
    claude::scan(opts, project_dir, &mut inv);
    codex::scan(opts, project_dir, &mut inv);
    opencode::scan(opts, project_dir, &mut inv);
    inv
}

impl McpInventory {
    pub fn find(&self, id: &str) -> Option<&McpEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// The inventory with literal secrets replaced (what the GUI gets).
    pub fn masked(mut self) -> Self {
        for e in &mut self.entries {
            *e = e.masked();
        }
        self
    }
}

impl McpEntry {
    pub fn masked(&self) -> Self {
        let mut e = self.clone();
        e.spec = mask_spec(&e.spec);
        e.masked = true;
        e
    }
}

pub(crate) fn source(path: &Path, provider: ProviderId, error: Option<String>) -> McpSourceFile {
    McpSourceFile {
        path: path.to_string_lossy().into_owned(),
        provider,
        exists: path.exists(),
        error,
    }
}

pub(crate) fn entry_id(
    provider: ProviderId,
    scope: McpScope,
    config_dir: &str,
    source_path: &str,
    project_dir: &str,
    name: &str,
) -> String {
    let p = match provider {
        ProviderId::Claude => "claude",
        ProviderId::Codex => "codex",
        ProviderId::Opencode => "opencode",
    };
    let s = match scope {
        McpScope::User => "user",
        McpScope::Project => "project",
        McpScope::Local => "local",
        McpScope::Plugin => "plugin",
        McpScope::Connector => "connector",
    };
    format!("{p}|{s}|{config_dir}|{source_path}|{project_dir}|{name}")
}

/// Same value for two definitions that start the same program with the same arguments, or reach the
/// same URL (the folder of the program and a trailing `/` do not matter).
pub fn identity(spec: &McpServerSpec) -> String {
    match spec.transport {
        McpTransport::Stdio => {
            let program = Path::new(&spec.command)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| spec.command.clone());
            let program = program
                .trim_end_matches(".exe")
                .trim_end_matches(".cmd")
                .to_lowercase();
            format!("stdio:{program} {}", spec.args.join(" "))
        }
        McpTransport::Http | McpTransport::Sse => {
            format!(
                "url:{}",
                spec.url.trim().trim_end_matches('/').to_lowercase()
            )
        }
    }
}

/// A value that only names an environment variable (`${VAR}`, `$VAR`, `{env:VAR}`, `Bearer ${VAR}`).
pub fn is_reference(value: &str) -> bool {
    value.contains("${") || value.contains("{env:") || value.trim_start().starts_with('$')
}

const MASK: &str = "••••••";

pub fn mask_value(value: &str) -> String {
    if value.is_empty() || is_reference(value) {
        return value.to_string();
    }
    match value.split_once(' ') {
        Some((scheme, _))
            if matches!(
                scheme.to_ascii_lowercase().as_str(),
                "bearer" | "basic" | "token"
            ) =>
        {
            format!("{scheme} {MASK}")
        }
        _ => MASK.to_string(),
    }
}

fn is_secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "key",
        "token",
        "secret",
        "password",
        "pass",
        "auth",
        "sig",
        "credential",
    ]
    .iter()
    .any(|w| n.contains(w))
}

/// Mask secret-looking query parameters of a URL (`?api_key=...`).
pub fn mask_url(url: &str) -> String {
    let Some((base, query)) = url.split_once('?') else {
        return url.to_string();
    };
    let query: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) if is_secret_name(k) && !v.is_empty() => format!("{k}={MASK}"),
            _ => pair.to_string(),
        })
        .collect();
    format!("{base}?{}", query.join("&"))
}

pub fn mask_spec(spec: &McpServerSpec) -> McpServerSpec {
    let mut s = spec.clone();
    for v in s.env.values_mut() {
        *v = mask_value(v);
    }
    for v in s.headers.values_mut() {
        *v = mask_value(v);
    }
    s.url = mask_url(&s.url);
    // `--api-key VALUE` / `--token=VALUE` in arguments.
    let mut hide_next = false;
    for a in &mut s.args {
        if hide_next && !a.starts_with('-') {
            *a = MASK.to_string();
            hide_next = false;
            continue;
        }
        hide_next = false;
        if let Some(flag) = a.strip_prefix("--").or_else(|| a.strip_prefix('-')) {
            match flag.split_once('=') {
                Some((name, value))
                    if is_secret_name(name) && !value.is_empty() && !is_reference(value) =>
                {
                    *a = format!("{}={MASK}", &a[..a.len() - value.len() - 1]);
                }
                None if is_secret_name(flag) => hide_next = true,
                _ => {}
            }
        }
    }
    s
}

/// `[A-Za-z0-9_-]`, everything else `_` (how Claude and OpenCode build tool names from server names).
pub fn normalize_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Claude's permission rule for one MCP tool: `mcp__<server>__<tool>`.
pub fn claude_tool_rule(server: &str, tool: &str) -> String {
    format!("mcp__{}__{}", normalize_name(server), tool)
}

/// OpenCode's name for one MCP tool: `<server>_<tool>`.
pub fn opencode_tool_name(server: &str, tool: &str) -> String {
    format!("{}_{}", normalize_name(server), normalize_name(tool))
}

pub(crate) fn str_list(v: Option<&serde_json::Value>) -> Vec<String> {
    v.and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn str_map(v: Option<&serde_json::Value>) -> std::collections::BTreeMap<String, String> {
    v.and_then(serde_json::Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| match v {
                    serde_json::Value::String(s) => Some((k.clone(), s.clone())),
                    serde_json::Value::Number(n) => Some((k.clone(), n.to_string())),
                    serde_json::Value::Bool(b) => Some((k.clone(), b.to_string())),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn path_key(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests;
