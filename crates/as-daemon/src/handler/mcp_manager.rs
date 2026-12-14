//! MCP manager requests: inventory, health, test, paste parsing, plan/apply/undo, sign-in.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use as_core::mcp::{self, McpEntry, McpHealth, McpHealthState};
use as_proto::{Request, Response};

use crate::mcp_clients;
use crate::services::Daemon;

type Reply = Result<Response, String>;

/// A health report younger than this is served from the cache (unless forced).
const HEALTH_TTL: Duration = Duration::from_secs(300);

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("task failed: {e}"))
}

fn project(dir: &Option<String>) -> Option<PathBuf> {
    dir.as_deref().filter(|d| !d.is_empty()).map(PathBuf::from)
}

async fn scan(
    daemon: &Arc<Daemon>,
    project_dir: &Option<String>,
) -> Result<mcp::McpInventory, String> {
    let opts = daemon.mcp_configs.clone();
    let dir = project(project_dir);
    blocking(move || mcp::scan(&opts, dir.as_deref())).await
}

/// An entry of the scan, or a connector the last health check discovered.
async fn find_entry(
    daemon: &Arc<Daemon>,
    project_dir: &Option<String>,
    id: &str,
) -> Result<McpEntry, String> {
    if let Some(e) = scan(daemon, project_dir).await?.find(id) {
        return Ok(e.clone());
    }
    daemon
        .mcp_health
        .lock()
        .values()
        .flat_map(|r| r.discovered.iter())
        .find(|e| e.id == id)
        .cloned()
        .ok_or_else(|| "MCP server not found (the config changed?)".to_string())
}

fn cwd_for(daemon: &Daemon, project_dir: &Option<String>) -> PathBuf {
    project(project_dir).unwrap_or_else(|| daemon.mcp_configs.home.clone())
}

fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

/// Claude's own status of one server (`claude mcp get`), for a test after a sign-in.
async fn claude_status(
    daemon: &Arc<Daemon>,
    e: &McpEntry,
    cwd: &Path,
) -> Option<(McpHealthState, String)> {
    if !daemon.mcp_cli_checks || e.provider != as_core::ProviderId::Claude {
        return None;
    }
    let bin = which::which("claude").ok()?;
    let mut cmd = as_core::process::background_tokio_command(bin);
    cmd.args(["mcp", "get", &e.name])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    if Path::new(&e.config_dir) == daemon.mcp_configs.home.join(".claude") {
        cmd.env_remove("CLAUDE_CONFIG_DIR");
    } else {
        cmd.env("CLAUDE_CONFIG_DIR", &e.config_dir);
    }
    if cwd.is_dir() {
        cmd.current_dir(cwd);
    }
    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let status = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("Status:"))?;
    let status = status
        .trim()
        .trim_start_matches(['✔', '✓', '✗', '✘', '!', '⏸', '○', ' '])
        .to_string();
    Some((mcp::cli_list::state_of(&status), status))
}

fn remember(daemon: &Daemon, project_dir: &Option<String>, h: &McpHealth) {
    let key = project_dir.clone().unwrap_or_default();
    if let Some(report) = daemon.mcp_health.lock().get_mut(&key) {
        match report.results.iter_mut().find(|r| r.entry_id == h.entry_id) {
            Some(r) => *r = h.clone(),
            None => report.results.push(h.clone()),
        }
    }
}

pub async fn handle(daemon: &Arc<Daemon>, req: Request) -> Reply {
    match req {
        Request::McpInventory { project_dir } => Ok(Response::McpInventory(Box::new(
            scan(daemon, &project_dir).await?.masked(),
        ))),
        Request::McpCheckHealth { project_dir, force } => {
            let key = project_dir.clone().unwrap_or_default();
            if !force
                && let Some(r) = daemon.mcp_health.lock().get(&key)
                && now_ms().saturating_sub(r.checked_at) < HEALTH_TTL.as_millis() as u64
            {
                return Ok(Response::McpHealth(Box::new(r.clone())));
            }
            let inv = scan(daemon, &project_dir).await?;
            let report =
                mcp_clients::check_all(&inv, &daemon.mcp_configs.home, daemon.mcp_cli_checks).await;
            daemon.mcp_health.lock().insert(key, report.clone());
            Ok(Response::McpHealth(Box::new(report)))
        }
        Request::McpTestServer {
            entry_id,
            draft,
            project_dir,
        } => {
            let cwd = cwd_for(daemon, &project_dir);
            let (entry, spec) = match (&entry_id, draft) {
                (Some(id), _) => {
                    let e = find_entry(daemon, &project_dir, id).await?;
                    let spec = e.spec.clone();
                    (Some(e), spec)
                }
                (None, Some(d)) => (None, d.spec),
                (None, None) => return Err("nothing to test".into()),
            };
            let mut h = if entry
                .as_ref()
                .is_some_and(|e| e.scope == mcp::McpScope::Connector)
            {
                McpHealth {
                    state: McpHealthState::NotChecked,
                    checked_at: now_ms(),
                    ..Default::default()
                }
            } else {
                mcp_clients::probe(&spec, &cwd, mcp_clients::PROBE_TIMEOUT).await
            };
            if let Some(e) = &entry
                && h.state != McpHealthState::Connected
                && let Some((state, status)) = claude_status(daemon, e, &cwd).await
                && state != McpHealthState::NotChecked
            {
                h.state = state;
                h.detail = status.clone();
                h.from_cli = true;
                h.log.push(format!("claude mcp get: {status}"));
            }
            h.entry_id = entry_id.unwrap_or_default();
            if !h.entry_id.is_empty() {
                remember(daemon, &project_dir, &h);
            }
            Ok(Response::McpServerHealth(Box::new(h)))
        }
        Request::McpParseSnippet { text } => Ok(Response::McpDrafts(
            blocking(move || mcp::snippet::parse(&text)).await?,
        )),
        Request::McpPlan(op) => {
            let opts = daemon.mcp_configs.clone();
            let plan = blocking(move || mcp::plan(&opts, &op))
                .await?
                .map_err(|e| e.to_string())?;
            Ok(Response::McpPlan(Box::new(plan)))
        }
        Request::McpApply(op) => {
            let opts = daemon.mcp_configs.clone();
            let backups = daemon.paths.mcp_backups_dir();
            let applied = blocking(move || mcp::apply(&opts, &backups, &op))
                .await?
                .map_err(|e| e.to_string())?;
            daemon.mcp_health.lock().clear();
            tracing::info!(change = %applied.change_id, files = applied.changes.len(), "MCP config changed");
            Ok(Response::McpApplied(Box::new(applied)))
        }
        Request::McpUndo { change_id } => {
            let backups = daemon.paths.mcp_backups_dir();
            blocking(move || mcp::undo(&backups, &change_id))
                .await?
                .map_err(|e| e.to_string())?;
            daemon.mcp_health.lock().clear();
            Ok(Response::Ok)
        }
        Request::McpLogin {
            entry_id,
            project_dir,
        } => {
            let e = find_entry(daemon, &project_dir, &entry_id).await?;
            let cwd = cwd_for(daemon, &project_dir);
            let result = mcp_clients::login(&e, &daemon.mcp_configs.home, &cwd).await;
            daemon.mcp_health.lock().clear();
            Ok(Response::McpLogin(Box::new(result)))
        }
        other => Err(format!("not an MCP manager request: {other:?}")),
    }
}
