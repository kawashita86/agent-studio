//! Wire types of the MCP manager: what the scan finds, what the health check reports and the
//! operations that change the agent CLIs' config files.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::types::ProviderId;

/// How the agent CLI talks to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
pub enum McpTransport {
    #[default]
    Stdio,
    /// Streamable HTTP.
    Http,
    /// Legacy HTTP + SSE.
    Sse,
}

/// Where a server is defined.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
    ts_rs::TS,
)]
#[serde(rename_all = "lowercase")]
pub enum McpScope {
    /// Every project: `~/.claude.json` `mcpServers`, `~/.codex/config.toml`, the global `opencode.json`.
    #[default]
    User,
    /// Shared with the repository: `.mcp.json`, `.codex/config.toml`, the project's `opencode.json`.
    Project,
    /// Claude only: this project, only this user (`~/.claude.json` `projects[dir].mcpServers`).
    Local,
    /// Claude only: shipped by an installed plugin (read only).
    Plugin,
    /// Claude only: a claude.ai connector of the signed-in account (read only, seen by `claude mcp list`).
    Connector,
}

/// Claude's answer to a project (`.mcp.json`) server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
pub enum McpApproval {
    Approved,
    Rejected,
    Pending,
}

/// What starts or reaches a server. In the inventory sent to the GUI, literal environment and header
/// values are masked (`McpEntry::masked`); references to environment variables are kept as written.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpServerSpec {
    pub transport: McpTransport,
    /// stdio: the program.
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// stdio: working directory ("" = the CLI's default).
    pub cwd: String,
    /// http / sse.
    pub url: String,
    pub headers: BTreeMap<String, String>,
    /// http: name of an environment variable holding a bearer token (Codex `bearer_token_env_var`;
    /// written as an `Authorization` header with a variable reference for Claude and OpenCode).
    pub bearer_token_env_var: String,
}

/// One server as one CLI sees it in one place.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpEntry {
    /// Stable key of this definition (provider, scope, file, project, name); ops refer to it.
    pub id: String,
    /// The name the CLI uses (Claude plugin servers: `plugin:<plugin>:<server>`).
    pub name: String,
    pub provider: ProviderId,
    pub scope: McpScope,
    /// Claude profile (config dir) the entry belongs to; "" for Codex and OpenCode.
    pub config_dir: String,
    /// The file that defines it ("" for connectors).
    pub source_path: String,
    /// Project of a project/local entry ("" otherwise).
    pub project_dir: String,
    /// Turned on for the scanned project (Claude: not in `disabledMcpServers`; Codex: `enabled`;
    /// OpenCode: `enabled` / not `disabled`).
    pub enabled: bool,
    /// Claude project servers only.
    pub approval: Option<McpApproval>,
    /// Plugins and connectors cannot be edited here.
    pub read_only: bool,
    pub spec: McpServerSpec,
    /// Literal secret values of `spec` were replaced by a mask.
    pub masked: bool,
    /// Tools turned off for this CLI (Claude `permissions.deny`, Codex `disabled_tools`, OpenCode deny rules).
    pub disabled_tools: Vec<String>,
    /// Codex `enabled_tools` (an allow list), when set.
    pub enabled_tools: Option<Vec<String>>,
    /// Same value for definitions that start the same command or reach the same URL.
    pub identity: String,
}

/// A config file the scan looked at.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpSourceFile {
    pub path: String,
    pub provider: ProviderId,
    pub exists: bool,
    /// Parse error, if the file could not be read.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpInventory {
    /// The project the project/local scopes were resolved for ("" = none).
    pub project_dir: String,
    pub entries: Vec<McpEntry>,
    pub sources: Vec<McpSourceFile>,
    /// Every Claude profile that was scanned.
    pub claude_config_dirs: Vec<String>,
}

// ── health ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum McpHealthState {
    Connected,
    /// The server wants a sign-in (OAuth) or a token.
    NeedsAuth,
    Failed,
    /// Claude project server waiting for approval.
    Pending,
    /// Turned off: not started.
    Disabled,
    #[default]
    NotChecked,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
    /// The server's `readOnlyHint`, when it gives one.
    pub read_only: Option<bool>,
    /// The server's `destructiveHint`, when it gives one.
    pub destructive: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpHealth {
    pub entry_id: String,
    pub state: McpHealthState,
    /// One line for the status pill tooltip ("exit 1", "401 Unauthorized", "38 tools · 312 ms").
    pub detail: String,
    pub latency_ms: Option<u64>,
    pub tools: Vec<McpToolInfo>,
    /// The state comes from the CLI itself (`claude mcp list`), not from Agent Studio's own probe.
    pub from_cli: bool,
    /// Probe transcript (stderr tail, errors), newest last.
    pub log: Vec<String>,
    pub checked_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpHealthReport {
    pub project_dir: String,
    pub results: Vec<McpHealth>,
    /// Servers only the CLI knows about (claude.ai connectors), found while checking.
    pub discovered: Vec<McpEntry>,
    pub checked_at: u64,
}

// ── operations ──────────────────────────────────────────────────────────────

/// A server to install: name + spec with real values.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpDraft {
    pub name: String,
    pub spec: McpServerSpec,
}

/// Where to install a server.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpTarget {
    pub provider: ProviderId,
    /// `user`, `project` or (Claude) `local`.
    pub scope: McpScope,
    /// Claude: the profile (config dir).
    pub config_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum McpOp {
    Add {
        draft: McpDraft,
        targets: Vec<McpTarget>,
        #[serde(default)]
        project_dir: String,
        /// Replace a server of the same name (otherwise that target is refused).
        #[serde(default)]
        overwrite: bool,
    },
    /// Install the definition of an existing entry (with its real values) somewhere else.
    CopyTo {
        entry_id: String,
        targets: Vec<McpTarget>,
        #[serde(default)]
        project_dir: String,
        #[serde(default)]
        overwrite: bool,
    },
    Remove {
        entry_ids: Vec<String>,
        #[serde(default)]
        project_dir: String,
    },
    /// Turn a server on/off (Claude: for `project_dir`; a Claude project server: approve/reject).
    SetEnabled {
        entry_id: String,
        enabled: bool,
        #[serde(default)]
        project_dir: String,
    },
    SetToolEnabled {
        entry_id: String,
        tool: String,
        enabled: bool,
        #[serde(default)]
        project_dir: String,
    },
}

/// One file an operation writes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpFileChange {
    pub path: String,
    pub provider: ProviderId,
    /// The file does not exist yet.
    pub created: bool,
    /// "add sentry", "turn off github", ...
    pub summary: String,
    /// What is written (masked), in the file's own syntax.
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpPlan {
    pub changes: Vec<McpFileChange>,
    /// Targets that were skipped and why.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpApplied {
    /// Pass to `McpUndo` to put the files back.
    pub change_id: String,
    pub changes: Vec<McpFileChange>,
    pub warnings: Vec<String>,
}

/// Result of running the CLI's own sign-in command.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpLoginResult {
    pub ok: bool,
    /// The command line, for running it by hand.
    pub command: String,
    pub output: String,
}
