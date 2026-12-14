//! Health of the agent CLIs' MCP servers: Agent Studio connects to each server itself (stdio: start it,
//! HTTP: reach it), runs `initialize` + `tools/list`, and for Claude also asks `claude mcp list` per
//! profile, which knows what only Claude can know (its OAuth tokens, `.mcp.json` approvals, claude.ai
//! connectors). Also runs the CLIs' sign-in commands.
//!
//! Safety: the automatic check never starts a server the user has not accepted: Claude project servers
//! that are pending or rejected, and project-scoped stdio servers of Codex/OpenCode (a cloned repository
//! could ship any command), are only started by an explicit "Test".

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use as_core::ProviderId;
use as_core::mcp::cli_list::{self, CliServerStatus};
use as_core::mcp::{
    McpApproval, McpEntry, McpHealth, McpHealthReport, McpHealthState, McpInventory,
    McpLoginResult, McpScope, McpServerSpec, McpToolInfo, McpTransport,
};
use futures_util::StreamExt;
use parking_lot::Mutex;
use rmcp::model::ClientConfig;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::{ClientLifecycleMode, ClientServiceExt};
use tokio::io::AsyncBufReadExt;

/// How long one server may take to start and list its tools (`npx` may download a package first).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const CLI_TIMEOUT: Duration = Duration::from_secs(90);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const PARALLEL_PROBES: usize = 4;
const STDERR_TAIL: usize = 30;

fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

/// `${VAR}`, `${VAR:-default}`, `$VAR` and `{env:VAR}` replaced from the daemon's environment.
pub fn expand_env(value: &str) -> String {
    static VAR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        // Constant pattern: compiling it cannot fail.
        regex::Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)(?::-([^}]*))?\}|\{env:([A-Za-z_][A-Za-z0-9_]*)\}|\$([A-Za-z_][A-Za-z0-9_]*)")
            .expect("valid regex")
    });
    VAR.replace_all(value, |c: &regex::Captures| {
        let name = c
            .get(1)
            .or_else(|| c.get(3))
            .or_else(|| c.get(4))
            .map_or("", |m| m.as_str());
        std::env::var(name)
            .unwrap_or_else(|_| c.get(2).map_or(String::new(), |d| d.as_str().to_string()))
    })
    .into_owned()
}

fn tools_of(list: Vec<rmcp::model::Tool>) -> Vec<McpToolInfo> {
    let mut tools: Vec<McpToolInfo> = list
        .into_iter()
        .map(|t| McpToolInfo {
            name: t.name.to_string(),
            description: t.description.map(|d| d.to_string()).unwrap_or_default(),
            read_only: t.annotations.as_ref().and_then(|a| a.read_only_hint),
            destructive: t.annotations.as_ref().and_then(|a| a.destructive_hint),
        })
        .collect();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    tools
}

fn connected(tools: Vec<McpToolInfo>, started: Instant) -> McpHealth {
    let ms = started.elapsed().as_millis() as u64;
    McpHealth {
        state: McpHealthState::Connected,
        detail: format!(
            "{} tool{} · {ms} ms",
            tools.len(),
            if tools.len() == 1 { "" } else { "s" }
        ),
        latency_ms: Some(ms),
        tools,
        checked_at: now_ms(),
        ..Default::default()
    }
}

fn failed(state: McpHealthState, detail: impl Into<String>, log: Vec<String>) -> McpHealth {
    McpHealth {
        state,
        detail: detail.into(),
        log,
        checked_at: now_ms(),
        ..Default::default()
    }
}

fn looks_like_auth(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    e.contains("auth required")
        || e.contains("401")
        || e.contains("unauthorized")
        || e.contains("insufficient scope")
        || e.contains("403")
}

/// Stop a server and everything it started (`npx` -> `node`).
fn kill_tree(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        #[cfg(unix)]
        {
            use nix::sys::signal::{Signal, killpg};
            use nix::unistd::Pid;
            if let Ok(raw) = i32::try_from(pid) {
                let _ = killpg(Pid::from_raw(raw), Signal::SIGKILL);
            }
        }
        #[cfg(windows)]
        {
            let _ = as_core::process::background_command("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
    let _ = child.start_kill();
}

async fn probe_stdio(spec: &McpServerSpec, cwd: &Path, timeout: Duration) -> McpHealth {
    let program = match which::which(&spec.command) {
        Ok(p) => p,
        Err(_) if Path::new(&spec.command).is_file() => PathBuf::from(&spec.command),
        Err(_) => {
            return failed(
                McpHealthState::Failed,
                format!("command not found: {}", spec.command),
                Vec::new(),
            );
        }
    };
    let mut cmd = as_core::process::background_tokio_command(&program);
    cmd.args(spec.args.iter().map(|a| expand_env(a)))
        .envs(spec.env.iter().map(|(k, v)| (k, expand_env(v))))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let dir = if spec.cwd.is_empty() {
        cwd.to_path_buf()
    } else {
        PathBuf::from(expand_env(&spec.cwd))
    };
    if dir.is_dir() {
        cmd.current_dir(dir);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    let started = Instant::now();
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return failed(
                McpHealthState::Failed,
                format!("cannot start: {e}"),
                Vec::new(),
            );
        }
    };
    let tail: Arc<Mutex<VecDeque<String>>> = Arc::default();
    if let Some(stderr) = child.stderr.take() {
        let tail = tail.clone();
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut t = tail.lock();
                if t.len() == STDERR_TAIL {
                    t.pop_front();
                }
                t.push_back(line);
            }
        });
    }
    let (Some(stdout), Some(stdin)) = (child.stdout.take(), child.stdin.take()) else {
        kill_tree(&mut child);
        return failed(McpHealthState::Failed, "no stdio pipes", Vec::new());
    };
    let session = async {
        let client = ClientConfig::default()
            .serve_with_lifecycle((stdout, stdin), ClientLifecycleMode::Initialize)
            .await
            .map_err(|e| format!("{e}"))?;
        let tools = client
            .list_all_tools()
            .await
            .map_err(|e| format!("tools/list: {e}"));
        let _ = client.cancel().await;
        tools
    };
    let result = tokio::time::timeout(timeout, session).await;
    // The server may have printed its error and exited; give stderr a moment to arrive.
    let exit = tokio::time::timeout(Duration::from_millis(200), child.wait())
        .await
        .ok()
        .and_then(Result::ok);
    kill_tree(&mut child);
    let log: Vec<String> = tail.lock().iter().cloned().collect();
    match result {
        Ok(Ok(tools)) => connected(tools_of(tools), started),
        Ok(Err(e)) => {
            let why = match exit {
                Some(status) if !status.success() => match status.code() {
                    Some(code) => format!("exit {code}"),
                    None => "killed".into(),
                },
                _ => e.clone(),
            };
            let last = log.iter().rev().find(|l| !l.trim().is_empty()).cloned();
            let detail = match last {
                Some(l) if why.starts_with("exit") => format!("{why} · {}", l.trim()),
                _ => why,
            };
            let mut log = log;
            log.push(e);
            failed(McpHealthState::Failed, detail, log)
        }
        Err(_) => failed(
            McpHealthState::Failed,
            format!("no answer within {} s", timeout.as_secs()),
            log,
        ),
    }
}

async fn probe_http(spec: &McpServerSpec, timeout: Duration) -> McpHealth {
    let mut config = StreamableHttpClientTransportConfig::with_uri(expand_env(&spec.url));
    let mut headers = HashMap::new();
    for (k, v) in &spec.headers {
        let value = expand_env(v);
        if k.eq_ignore_ascii_case("authorization") {
            let token = value
                .strip_prefix("Bearer ")
                .or_else(|| value.strip_prefix("bearer "))
                .unwrap_or(&value);
            config = config.auth_header(token.to_string());
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            http::HeaderName::try_from(k.as_str()),
            http::HeaderValue::try_from(value),
        ) {
            headers.insert(name, val);
        }
    }
    if !spec.bearer_token_env_var.is_empty()
        && let Ok(token) = std::env::var(&spec.bearer_token_env_var)
    {
        config = config.auth_header(token);
    }
    if !headers.is_empty() {
        config = config.custom_headers(headers);
    }
    let started = Instant::now();
    let session = async {
        let client = ClientConfig::default()
            .serve_with_lifecycle(
                StreamableHttpClientTransport::from_config(config),
                ClientLifecycleMode::Initialize,
            )
            .await
            .map_err(|e| format!("{e:#}"))?;
        let tools = client
            .list_all_tools()
            .await
            .map_err(|e| format!("tools/list: {e}"));
        let _ = client.cancel().await;
        tools
    };
    match tokio::time::timeout(timeout, session).await {
        Ok(Ok(tools)) => connected(tools_of(tools), started),
        Ok(Err(e)) if looks_like_auth(&e) => {
            failed(McpHealthState::NeedsAuth, "sign-in required", vec![e])
        }
        Ok(Err(e)) => failed(
            McpHealthState::Failed,
            e.lines().next().unwrap_or("error").to_string(),
            vec![e],
        ),
        Err(_) => failed(
            McpHealthState::Failed,
            format!("no answer within {} s", timeout.as_secs()),
            Vec::new(),
        ),
    }
}

/// Connect to a server and list its tools.
pub async fn probe(spec: &McpServerSpec, cwd: &Path, timeout: Duration) -> McpHealth {
    match spec.transport {
        McpTransport::Stdio => probe_stdio(spec, cwd, timeout).await,
        McpTransport::Http => probe_http(spec, timeout).await,
        McpTransport::Sse => failed(
            McpHealthState::NotChecked,
            "legacy SSE server: only the CLI checks it",
            Vec::new(),
        ),
    }
}

/// Why the automatic check leaves an entry alone (`None` = probe it).
fn skip_reason(e: &McpEntry) -> Option<(McpHealthState, &'static str)> {
    match e.approval {
        Some(McpApproval::Pending) => {
            return Some((McpHealthState::Pending, "waiting for approval in Claude"));
        }
        Some(McpApproval::Rejected) => {
            return Some((McpHealthState::Disabled, "rejected for this project"));
        }
        _ => {}
    }
    if !e.enabled {
        return Some((McpHealthState::Disabled, "turned off"));
    }
    if e.scope == McpScope::Connector {
        return Some((McpHealthState::NotChecked, "claude.ai connector"));
    }
    if e.scope == McpScope::Project
        && e.provider != ProviderId::Claude
        && e.spec.transport == McpTransport::Stdio
    {
        return Some((
            McpHealthState::NotChecked,
            "project server: press Test to start it",
        ));
    }
    None
}

/// What makes two entries the same process/connection (so it is probed once).
fn probe_key(spec: &McpServerSpec) -> String {
    serde_json::to_string(spec).unwrap_or_default()
}

async fn claude_list(
    claude: &Path,
    config_dir: &Path,
    default_dir: &Path,
    cwd: &Path,
) -> Result<Vec<CliServerStatus>, String> {
    let mut cmd = as_core::process::background_tokio_command(claude);
    cmd.args(["mcp", "list"])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if config_dir == default_dir {
        cmd.env_remove("CLAUDE_CONFIG_DIR");
    } else {
        cmd.env("CLAUDE_CONFIG_DIR", config_dir);
    }
    if cwd.is_dir() {
        cmd.current_dir(cwd);
    }
    let out = tokio::time::timeout(CLI_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "claude mcp list timed out".to_string())?
        .map_err(|e| e.to_string())?;
    Ok(cli_list::parse(&String::from_utf8_lossy(&out.stdout)))
}

/// Check every entry of `inv`; `cli` also runs `claude mcp list` per profile.
pub async fn check_all(inv: &McpInventory, home: &Path, cli: bool) -> McpHealthReport {
    let project = PathBuf::from(&inv.project_dir);
    let cwd = if inv.project_dir.is_empty() {
        home.to_path_buf()
    } else {
        project.clone()
    };
    let mut results: HashMap<String, McpHealth> = HashMap::new();
    let mut to_probe: HashMap<String, McpServerSpec> = HashMap::new();
    for e in &inv.entries {
        match skip_reason(e) {
            Some((state, why)) => {
                let mut h = failed(state, why, Vec::new());
                h.entry_id = e.id.clone();
                results.insert(e.id.clone(), h);
            }
            None => {
                to_probe
                    .entry(probe_key(&e.spec))
                    .or_insert_with(|| e.spec.clone());
            }
        }
    }

    let probes = futures_util::stream::iter(to_probe.into_iter().map(|(key, spec)| {
        let cwd = cwd.clone();
        async move { (key, probe(&spec, &cwd, PROBE_TIMEOUT).await) }
    }))
    .buffer_unordered(PARALLEL_PROBES)
    .collect::<HashMap<String, McpHealth>>();

    let claude_bin = if cli {
        which::which("claude").ok()
    } else {
        None
    };
    let default_dir = home.join(".claude");
    let lists = futures_util::future::join_all(inv.claude_config_dirs.iter().map(|dir| {
        let claude_bin = claude_bin.clone();
        let (dir, cwd, default_dir) = (PathBuf::from(dir), cwd.clone(), default_dir.clone());
        async move {
            let list = match &claude_bin {
                Some(bin) => claude_list(bin, &dir, &default_dir, &cwd)
                    .await
                    .unwrap_or_else(|e| {
                        tracing::warn!(err = %e, "claude mcp list failed");
                        Vec::new()
                    }),
                None => Vec::new(),
            };
            (dir.to_string_lossy().into_owned(), list)
        }
    }));
    let (probed, lists) = tokio::join!(probes, lists);

    for e in &inv.entries {
        if results.contains_key(&e.id) {
            continue;
        }
        let mut h = probed.get(&probe_key(&e.spec)).cloned().unwrap_or_default();
        h.entry_id = e.id.clone();
        results.insert(e.id.clone(), h);
    }

    // Claude's own view wins for Claude entries (it holds the OAuth tokens); our probe keeps the tools.
    let mut discovered = Vec::new();
    for (config_dir, list) in &lists {
        for s in list {
            let entry = inv.entries.iter().find(|e| {
                e.provider == ProviderId::Claude && &e.config_dir == config_dir && e.name == s.name
            });
            match entry {
                Some(e) => {
                    if s.state == McpHealthState::NotChecked {
                        continue;
                    }
                    if let Some(h) = results.get_mut(&e.id) {
                        if s.state != McpHealthState::Connected {
                            h.tools.clear();
                        }
                        let agrees = h.state == s.state && !h.detail.is_empty();
                        if !agrees {
                            h.detail = if s.state == McpHealthState::Connected {
                                "connected with Claude's sign-in".into()
                            } else {
                                s.status.clone()
                            };
                        }
                        h.state = s.state;
                        h.from_cli = true;
                        h.log.push(format!("claude mcp list: {}", s.status));
                    }
                }
                None if s.name.starts_with("claude.ai ") => {
                    let id = format!(
                        "claude|connector|{config_dir}||{}|{}",
                        inv.project_dir, s.name
                    );
                    discovered.push(McpEntry {
                        id: id.clone(),
                        name: s.name.clone(),
                        provider: ProviderId::Claude,
                        scope: McpScope::Connector,
                        config_dir: config_dir.clone(),
                        enabled: s.state != McpHealthState::Disabled,
                        read_only: true,
                        spec: McpServerSpec {
                            transport: McpTransport::Http,
                            url: as_core::mcp::mask_url(&s.target),
                            ..Default::default()
                        },
                        identity: format!("connector:{}", s.name),
                        masked: true,
                        ..Default::default()
                    });
                    results.insert(
                        id.clone(),
                        McpHealth {
                            entry_id: id,
                            state: s.state,
                            detail: s.status.clone(),
                            from_cli: true,
                            checked_at: now_ms(),
                            ..Default::default()
                        },
                    );
                }
                None => {}
            }
        }
    }

    let mut results: Vec<McpHealth> = results.into_values().collect();
    results.sort_by(|a, b| a.entry_id.cmp(&b.entry_id));
    McpHealthReport {
        project_dir: inv.project_dir.clone(),
        results,
        discovered,
        checked_at: now_ms(),
    }
}

/// Environment changes of a command: `None` removes the variable.
type EnvChanges = Vec<(String, Option<String>)>;

/// The CLI's sign-in command for a server: program, arguments, environment.
pub fn login_command(e: &McpEntry, home: &Path) -> Option<(String, Vec<String>, EnvChanges)> {
    let name = e.name.clone();
    match e.provider {
        ProviderId::Claude => {
            let env = if Path::new(&e.config_dir) == home.join(".claude") || e.config_dir.is_empty()
            {
                vec![("CLAUDE_CONFIG_DIR".to_string(), None)]
            } else {
                vec![("CLAUDE_CONFIG_DIR".to_string(), Some(e.config_dir.clone()))]
            };
            Some((
                "claude".into(),
                vec!["mcp".into(), "login".into(), name],
                env,
            ))
        }
        ProviderId::Codex => Some((
            "codex".into(),
            vec!["mcp".into(), "login".into(), name],
            Vec::new(),
        )),
        ProviderId::Opencode => Some((
            "opencode".into(),
            vec!["mcp".into(), "auth".into(), name],
            Vec::new(),
        )),
    }
}

fn shell_quote(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:@".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Run the CLI's sign-in (it opens the browser and waits for the redirect).
pub async fn login(e: &McpEntry, home: &Path, cwd: &Path) -> McpLoginResult {
    let Some((program, args, env)) = login_command(e, home) else {
        return McpLoginResult {
            ok: false,
            command: String::new(),
            output: "this server has no sign-in".into(),
        };
    };
    let mut line: Vec<String> = env
        .iter()
        .filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}={}", shell_quote(v))))
        .collect();
    line.push(program.clone());
    line.extend(args.iter().map(|a| shell_quote(a)));
    let command = line.join(" ");
    let Ok(bin) = which::which(&program) else {
        return McpLoginResult {
            ok: false,
            command,
            output: format!("{program} is not installed or not on PATH"),
        };
    };
    let mut cmd = as_core::process::background_tokio_command(bin);
    cmd.args(&args).stdin(Stdio::null()).kill_on_drop(true);
    for (k, v) in env {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    if cwd.is_dir() {
        cmd.current_dir(cwd);
    }
    match tokio::time::timeout(LOGIN_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            McpLoginResult {
                ok: out.status.success(),
                command,
                output: text.trim().to_string(),
            }
        }
        Ok(Err(err)) => McpLoginResult {
            ok: false,
            command,
            output: err.to_string(),
        },
        Err(_) => McpLoginResult {
            ok: false,
            command,
            output: "sign-in did not finish within 5 minutes".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_variable_references() {
        // PATH is set on every OS (setting a variable would need `unsafe`).
        let path = std::env::var("PATH").unwrap_or_default();
        assert_eq!(expand_env("Bearer ${PATH}"), format!("Bearer {path}"));
        assert_eq!(expand_env("{env:PATH}|$PATH"), format!("{path}|{path}"));
        assert_eq!(expand_env("${AS_MCP_TEST_MISSING:-dflt}"), "dflt");
        assert_eq!(expand_env("plain"), "plain");
    }

    #[test]
    fn auth_errors_are_recognised() {
        assert!(looks_like_auth("Auth required"));
        assert!(looks_like_auth("HTTP status 401 Unauthorized"));
        assert!(!looks_like_auth("connection refused"));
    }

    #[test]
    fn unaccepted_servers_are_not_started() {
        let mut e = McpEntry {
            enabled: true,
            ..Default::default()
        };
        assert!(skip_reason(&e).is_none());
        e.approval = Some(McpApproval::Pending);
        assert_eq!(skip_reason(&e).map(|s| s.0), Some(McpHealthState::Pending));
        e.approval = None;
        e.scope = McpScope::Project;
        e.provider = ProviderId::Opencode;
        assert_eq!(
            skip_reason(&e).map(|s| s.0),
            Some(McpHealthState::NotChecked)
        );
        e.enabled = false;
        assert_eq!(skip_reason(&e).map(|s| s.0), Some(McpHealthState::Disabled));
    }

    #[test]
    fn login_commands_per_cli() {
        let home = Path::new("/h");
        let mut e = McpEntry {
            name: "github".into(),
            provider: ProviderId::Claude,
            config_dir: "/h/.claude-work".into(),
            ..Default::default()
        };
        let (p, a, env) = login_command(&e, home).unwrap();
        assert_eq!(
            (p.as_str(), a.join(" ").as_str()),
            ("claude", "mcp login github")
        );
        assert_eq!(env[0].1.as_deref(), Some("/h/.claude-work"));
        e.provider = ProviderId::Opencode;
        assert_eq!(
            login_command(&e, home).unwrap().1.join(" "),
            "mcp auth github"
        );
        assert_eq!(
            shell_quote("claude.ai Google Drive"),
            "'claude.ai Google Drive'"
        );
    }

    #[tokio::test]
    async fn a_missing_command_fails_fast() {
        let spec = McpServerSpec {
            command: "as-definitely-missing-mcp-binary".into(),
            ..Default::default()
        };
        let h = probe(&spec, Path::new("."), Duration::from_secs(5)).await;
        assert_eq!(h.state, McpHealthState::Failed);
        assert!(h.detail.contains("not found"));
    }
}
