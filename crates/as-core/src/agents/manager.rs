//! The agent manager (Hydra `electron/agents/AgentManager.ts`).
//!
//! Owns every agent: state, PTY process, 2 MB raw output buffer, status machine,
//! submit queue and idle detection. It is `Clone` (an `Arc` inside), runs on tokio
//! and publishes [`AgentEvent`]s on a broadcast channel (see [`AgentManager::subscribe`]).
//!
//! Threading model: one blocking reader thread and one blocking waiter thread per
//! running PTY (`pty::pump_with_eof`, shared with the free terminals); delayed work (submit queue, `/rename`, initial prompt, force kill)
//! are tokio tasks spawned on the runtime that created the manager. A single
//! `parking_lot::Mutex` guards the state and is never held across an `.await`.
//! PTY writes go through a per-process writer mutex, outside the state lock.
//!
//! Sessions (P4): after a spawn the manager asks the [`SessionLocator`] for the provider session id on
//! a backoff schedule ([`DiscoverySchedule`]); [`AgentManager::import_sessions`] adds catalog sessions
//! as idle agents without a process. Input (`/rename`, initial prompt, messages) is held back until
//! the CLI is ready and while it asks something (see `agents::startup`).
//!
//! Worktree mode (F4): `create` with `WorkMode::Worktree` first makes a `git worktree` on branch
//! `studio/<slug>-<id>` under `<repo>/.worktrees/` and runs the agent there (its `project_dir` is the
//! worktree, like Hydra). `remove` deletes the worktree afterwards only when git agrees it is clean.
//! What the new folder gets is in `agents::worktree_setup`; the setup command runs as a first
//! process of the agent (`setup_run`).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use chrono::SecondsFormat;
use parking_lot::Mutex;
use regex::Regex;
use tokio::runtime::{Handle, RuntimeFlavor};
use tokio::sync::broadcast;

use super::draft::{Draft, Scanner};
use super::env::{EnvOverrides, build_agent_env_from_process, claude_profile_env};
use super::model_detect::{detect_latest_model_from_terminal_output, strip_ansi};
use super::opencode_version::VersionCache;
use super::output::{AltScreenFilter, OutputBuffer};
use super::providers::{PreflightResult, get_provider};
use super::pty::{NativePtyBackend, PtyBackend, PtyControl, PtySpawnRequest};
use super::reported::codex::{self, CodexTitle};
use super::reported::opencode::{self, OpencodeStatus, Report, StatusFile};
use super::reported::{LiveReport, ReportedStatus};
use super::sandbox::{self, SandboxHost};
use super::shell::{Os, ShellConfig, SpawnSpec, wrap_with_shell_current};
use super::startup::{
    GateState, Screen, ShownModel, StartupOptions, TitleGate, TrustGate, shown_model,
};
use super::submit::{self, PasteMode};
use super::usage_limit::{self, ScreenLimit};
use super::worktree_setup;
use crate::overview::permission_prompt::{
    PermissionPrompt, RENDER_TAIL_BYTES, detect_in_output, detect_in_rows, render_rows,
};
use crate::overview::{OverviewStatus, UsageLimit, WaitingReason};
use crate::sessions::SessionSummary;
use crate::types::{
    AgentConfig, AgentState, AgentStatus, CreateAgentPayload, MAX_CONCURRENT_AGENTS_HARD_LIMIT,
    ModelId, ProviderId, WorkMode,
};
use crate::usage::status_line::{ClaudeStatusLine, inline_args};
use crate::workspace::PersistedWorkspaceAgent;

mod setup_run;

// ── Timing and size constants (same values as Hydra) ────────────────────────

/// SIGTERM, then SIGKILL after this long.
pub const GRACEFUL_KILL_TIMEOUT: Duration = Duration::from_millis(5000);
pub use super::submit::INPUT_SUBMIT_DELAY;
pub const DEFAULT_PTY_COLS: u16 = 120;
pub const DEFAULT_PTY_ROWS: u16 = 30;
/// A running agent with no output for this long is "waiting".
pub const IDLE_DETECTION_MS: u64 = 5000;
/// Period of the idle detection poll.
pub const ACTIVITY_POLL_INTERVAL: Duration = Duration::from_millis(2000);
/// Claude `/rename <name>` is written this long after spawn (`--name` does not name sessions).
pub const CLAUDE_RENAME_DELAY: Duration = Duration::from_millis(1500);
pub const INITIAL_PROMPT_DELAY: Duration = Duration::from_millis(1500);
/// Initial prompt delay when a `/rename` is sent first.
pub const INITIAL_PROMPT_DELAY_AFTER_RENAME: Duration = Duration::from_millis(3000);
const SESSION_HINT_MAX_LENGTH: usize = 400;
/// A session of the project touched this long before the spawn still counts as the agent's own.
pub const SESSION_DISCOVERY_GRACE_MS: i64 = 5 * 60 * 1000;
/// Output window scanned for the active model.
const MODEL_DETECTION_WINDOW: usize = 12_000;
const EVENT_CHANNEL_CAPACITY: usize = 4096;

static LEADING_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^<[^>]+>").expect("static regex"));

// ── Public types ────────────────────────────────────────────────────────────

/// Pushed to every subscriber. `Output` carries raw PTY bytes (already stripped of
/// Codex alt-screen sequences); a chunk may split a UTF-8 sequence.
#[derive(Debug, Clone)]
pub enum AgentEvent {
    Output {
        agent_id: String,
        data: Bytes,
    },
    /// Status, session id or model changed (also sent on rename).
    Status {
        agent_id: String,
        status: AgentStatus,
        session_id: Option<String>,
        model: ModelId,
    },
    /// Running agent produced no output for 5 s (once, until the next input).
    Waiting {
        agent_id: String,
    },
    /// What a Codex agent says about itself changed (its title).
    Reported {
        agent_id: String,
    },
    /// A Codex or OpenCode agent that reports its status finished a turn.
    TurnFinished {
        agent_id: String,
    },
    /// The agent list changed: created, removed, renamed or hydrated.
    Changed,
    /// A new process replaces the old one (restart, YOLO/model switch, global YOLO): the output buffer was just cleared, so a
    /// client that keeps its own copy of the screen must drop it. Sent before any output of the new process.
    Restarted {
        agent_id: String,
    },
}

/// Output/exit facts for the Overview (`getActivity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentActivity {
    /// Epoch milliseconds of the last output; `0` when none yet.
    pub last_output_at: u64,
    /// Exit code of the last PTY run; `None` while running or never run.
    pub last_exit_code: Option<i32>,
}

#[derive(Debug, thiserror::Error)]
pub enum ManagerError {
    #[error("Maximum concurrent agents ({MAX_CONCURRENT_AGENTS_HARD_LIMIT}) reached")]
    MaxAgents,
    #[error("could not create the worktree: {0}")]
    Worktree(#[from] crate::git::GitError),
    /// The sandbox was asked for and cannot work on this machine.
    #[error("{0}")]
    Sandbox(String),
}

/// Why [`AgentManager::answer_permission`] wrote nothing.
#[derive(Debug, thiserror::Error)]
pub enum PermissionAnswerError {
    #[error("agent {0} not found")]
    AgentNotFound(String),
    /// No dialog on the screen, another dialog than the one the user saw, or not a Claude agent.
    #[error("The prompt changed; open the agent to answer it")]
    PromptChanged,
    #[error("could not write to the agent")]
    WriteFailed,
}

/// `studio/<slug of the name>-<id>`; the slug keeps ASCII letters, digits, `-`, `_` and `.`.
pub fn worktree_branch_name(name: &str, id: &str) -> String {
    let mut slug = String::new();
    for c in name.trim().to_lowercase().chars() {
        let c = if c.is_ascii_alphanumeric() || c == '_' || c == '.' {
            c
        } else {
            '-'
        };
        if c == '-' && slug.ends_with('-') {
            continue;
        }
        slug.push(c);
    }
    let slug = slug
        .trim_matches(|c| c == '-' || c == '.')
        .chars()
        .take(40)
        .collect::<String>();
    let slug = slug.trim_end_matches(['-', '.']);
    let slug = if slug.is_empty() { "agent" } else { slug };
    format!("studio/{slug}-{id}")
}

/// Remove an agent's worktree and branch if it is clean; otherwise keep everything and log.
fn cleanup_worktree(path: &str, branch: &str) {
    let git = crate::git::GitRunner::new();
    let wt = Path::new(path);
    let repo = match git.main_worktree(wt) {
        Ok(r) => r,
        Err(e) => {
            tracing::debug!(path, error = %e, "worktree already gone or not a repository");
            return;
        }
    };
    match git.worktree_remove(&repo, wt, Some(branch), false) {
        Ok(()) => tracing::info!(path, branch, "removed agent worktree"),
        Err(e) => tracing::warn!(
            path,
            branch,
            error = %e,
            "kept the agent's worktree (uncommitted work or git error)"
        ),
    }
}

/// What a [`SessionLocator`] gets to work with.
#[derive(Debug, Clone)]
pub struct SessionQuery {
    pub agent: AgentState,
    /// First words the user typed (for matching a transcript's first prompt).
    pub latest_user_prompt: Option<String>,
    /// Session ids already owned by other agents.
    pub used_session_ids: Vec<String>,
    /// Rescan the catalog instead of reusing a recent snapshot (first probe after a spawn, exit).
    pub force_refresh: bool,
}

/// Finds the provider session id of an agent from the CLI's own catalogs (Hydra
/// `probeSessionIdFromCatalog`). Blocking: the manager calls it from `spawn_blocking`.
///
/// `Some(id)` settles the agent on that session (the manager stops looking; when `id` differs from the
/// current one, e.g. Codex resuming into a new rollout, the agent switches to it); `None` means
/// "not found yet" and the manager asks again later.
pub trait SessionLocator: Send + Sync + 'static {
    fn locate(&self, query: &SessionQuery) -> Option<String>;

    /// The name the user gave a Claude session with `/rename` (last `customTitle` of its
    /// transcript), if any. Reads files: never call it under the manager lock.
    fn custom_title(&self, _provider: ProviderId, _session_id: &str) -> Option<String> {
        None
    }

    /// `false` when the locator never finds anything (no point in polling).
    fn enabled(&self) -> bool {
        true
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoSessionLocator;
impl SessionLocator for NoSessionLocator {
    fn locate(&self, _query: &SessionQuery) -> Option<String> {
        None
    }
    fn enabled(&self) -> bool {
        false
    }
}

/// Backoff of the session-id discovery after a spawn: `initial`, then `initial * factor^n`, at most `max`.
#[derive(Debug, Clone, Copy)]
pub struct DiscoverySchedule {
    pub initial: Duration,
    pub max: Duration,
    pub factor: f64,
}

impl Default for DiscoverySchedule {
    fn default() -> Self {
        Self {
            initial: Duration::from_millis(2500),
            max: Duration::from_secs(30),
            factor: 1.6,
        }
    }
}

impl DiscoverySchedule {
    /// Pause before probe number `attempt + 1` (attempt 0 is the first pause).
    pub fn delay(&self, attempt: u32) -> Duration {
        let exp = i32::try_from(attempt).unwrap_or(i32::MAX);
        let secs = self.initial.as_secs_f64() * self.factor.powi(exp);
        if secs.is_finite() && secs < self.max.as_secs_f64() {
            Duration::from_secs_f64(secs)
        } else {
            self.max
        }
    }
}

/// Lowercase, whitespace-collapsed, cut to 400 chars: what prompts are compared by.
pub(crate) fn normalize_prompt_hint(input: Option<&str>) -> String {
    input
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .chars()
        .take(SESSION_HINT_MAX_LENGTH)
        .collect()
}

/// Replaces the provider CLI invocation (tests, or a custom launcher).
pub type CommandOverride = Arc<dyn Fn(&AgentState) -> Option<SpawnSpec> + Send + Sync>;
/// `(project_dir, session_id) -> CLAUDE_CONFIG_DIR`: `Some(dir)` selects a profile,
/// `Some("")` forces the default one, `None` keeps the daemon's env.
pub type ClaudeProfileResolver =
    Arc<dyn Fn(&str, Option<&str>, Option<&str>) -> Option<String> + Send + Sync>;
/// `main checkout -> setup command` of a new worktree.
pub type WorktreeSetupResolver = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
pub type ShellConfigProvider = Arc<dyn Fn() -> ShellConfig + Send + Sync>;

pub struct ManagerOptions {
    pub backend: Arc<dyn PtyBackend>,
    pub locator: Arc<dyn SessionLocator>,
    /// When it returns `Some`, the spec is spawned as is (no provider path, no shell wrapping).
    pub command_override: Option<CommandOverride>,
    /// Grace period between SIGTERM and SIGKILL.
    pub kill_grace: Duration,
    pub discovery: DiscoverySchedule,
    pub startup: StartupOptions,
    pub sandbox_host: SandboxHost,
}

impl Default for ManagerOptions {
    fn default() -> Self {
        Self {
            backend: Arc::new(NativePtyBackend),
            locator: Arc::new(NoSessionLocator),
            command_override: None,
            kill_grace: GRACEFUL_KILL_TIMEOUT,
            discovery: DiscoverySchedule::default(),
            startup: StartupOptions::default(),
            sandbox_host: SandboxHost::default(),
        }
    }
}

// ── Internal state ──────────────────────────────────────────────────────────

struct Run {
    run_id: u64,
    /// The worktree's setup command, not the CLI.
    setup: bool,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    control: Box<dyn PtyControl>,
    alt_filter: AltScreenFilter,
    /// Claude and Codex: holds input until the CLI is ready and while a dialog is up.
    gate: Option<TrustGate>,
    /// OpenCode: holds the startup input until its window is up.
    title_gate: Option<TitleGate>,
    /// OpenCode: until a message was submitted or the user pressed Enter, the model it shows is
    /// compared with the chosen one.
    check_model: bool,
    /// It shows its hosted model instead: input is held, the user has to look.
    wrong_model: bool,
    reporter: Reporter,
    screen: ScreenCache,
    paste_mode: PasteMode,
    /// Tells the user's keys from the terminal's replies, as they arrive.
    keys: Scanner,
    /// What the user has typed and not sent, by what was written to the PTY.
    draft: Draft,
    /// Set while `/rename` is typed: the user's keys wait here.
    held: Option<Held>,
    /// Set while a text of the app is typed and not yet submitted.
    typed: Option<Typed>,
}

#[derive(Default)]
struct Typed {
    /// The user pressed Enter in the terminal: the app must not press another one.
    by_user: bool,
    /// It has not shown for [`StartupOptions::echo_notice`]: the agent asks the user.
    unseen: bool,
}

/// Switches off what a program that is gone may have left on in the terminal: mouse, focus and
/// paste reports and the hidden cursor. Not the alternate screen: its last picture stays.
const TERMINAL_RESET: &str = "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1004l\x1b[?2004l\x1b[?25h";

/// The status of an agent whose typed text never showed.
fn unseen_report() -> ReportedStatus {
    ReportedStatus {
        status: OverviewStatus::NeedsYou,
        waiting_reason: Some(WaitingReason::Other),
        waiting_text: Some("Press Enter in the terminal if your message is still there".into()),
    }
}

/// Callers are synchronous but run on the daemon's async workers: hand their other tasks over
/// while `f` blocks.
fn blocking<T>(f: impl FnOnce() -> T) -> T {
    if Handle::try_current().is_ok_and(|h| h.runtime_flavor() == RuntimeFlavor::MultiThread) {
        tokio::task::block_in_place(f)
    } else {
        f()
    }
}

struct Held {
    /// Tells this hold from a later one, for its time limit.
    seq: u64,
    chunks: Vec<Vec<u8>>,
}

/// How this process tells its status itself (Claude's session registry is read by the tracker).
enum Reporter {
    None,
    Codex(CodexTitle),
    /// The status file of the plugin and the last report read from it.
    Opencode(StatusFile, Option<Report>),
}

/// What was read from the screen (usage-limit notice, Codex's question), keyed like the permission prompt cache.
#[derive(Default)]
struct ScreenCache {
    key: Option<(u64, u16, u16)>,
    found: Option<(ScreenLimit, UsageLimit)>,
    /// Codex: what it asks, while it asks.
    prompt: Option<ReportedStatus>,
}

struct Managed {
    state: AgentState,
    /// Imported from a provider catalog rather than created here (P4); never persisted.
    imported: bool,
    /// Claude only: renamed in the studio while it had no process, so the next spawn must write
    /// `/rename` even though the session is resumed (otherwise the transcript's title wins).
    rename_pending: bool,
    /// Setup command that the next spawn runs before the CLI; taken by that spawn.
    pending_setup: Option<String>,
    run: Option<Run>,
    output: OutputBuffer,
    stop_requested: bool,
    cols: u16,
    rows: u16,
    latest_user_prompt: Option<String>,
    notified_idle: bool,
    last_output_at: u64,
    last_exit_code: Option<i32>,
    /// Serializes submitted inputs of this agent; replaced on restart so stale queued inputs die.
    input_lock: Arc<tokio::sync::Mutex<()>>,
    /// Last permission-dialog detection, keyed by (bytes ever pushed, cols, rows).
    prompt_cache: Option<((u64, u16, u16), Option<PermissionPrompt>)>,
}

impl Managed {
    fn new(state: AgentState, latest_user_prompt: Option<String>) -> Self {
        Self {
            state,
            imported: false,
            rename_pending: false,
            pending_setup: None,
            run: None,
            output: OutputBuffer::default(),
            stop_requested: false,
            cols: DEFAULT_PTY_COLS,
            rows: DEFAULT_PTY_ROWS,
            latest_user_prompt,
            notified_idle: false,
            last_output_at: 0,
            last_exit_code: None,
            input_lock: Arc::default(),
            prompt_cache: None,
        }
    }

    /// May the locator name a session for this agent?
    fn discoverable(&self) -> bool {
        !self.imported && get_provider(self.state.provider).supports_resume
    }

    fn is_active(&self) -> bool {
        self.run.is_some()
            || matches!(
                self.state.status,
                AgentStatus::Running | AgentStatus::Starting
            )
    }
}

struct Inner {
    agents: Vec<Managed>,
    provider_paths: HashMap<ProviderId, String>,
    shell_config: ShellConfigProvider,
    claude_profile: ClaudeProfileResolver,
    worktree_setup: WorktreeSetupResolver,
    /// Gives Claude agents the status line that reports the plan limits.
    status_line: Option<Arc<ClaudeStatusLine>>,
    /// Extra env for every spawned agent (e.g. the daemon's fixed PATH).
    env_overrides: EnvOverrides,
    /// Adds the status plugin to OpenCode agents.
    opencode_status: Option<Arc<OpencodeStatus>>,
}

impl Inner {
    fn idx(&self, id: &str) -> Option<usize> {
        self.agents.iter().position(|m| m.state.id == id)
    }

    /// What to ask the locator about the agent at `idx`.
    fn session_query(&self, idx: usize, force_refresh: bool) -> SessionQuery {
        let m = &self.agents[idx];
        SessionQuery {
            agent: m.state.clone(),
            latest_user_prompt: m.latest_user_prompt.clone(),
            used_session_ids: self
                .agents
                .iter()
                .filter(|a| a.state.id != m.state.id)
                .filter_map(|a| a.state.session_id.clone())
                .collect(),
            force_refresh,
        }
    }

    fn count_active(&self, exclude: Option<&str>) -> usize {
        self.agents
            .iter()
            .filter(|m| Some(m.state.id.as_str()) != exclude && m.is_active())
            .count()
    }

    /// Ports are held by every known agent, stopped ones too.
    fn free_port(&self) -> Option<u16> {
        worktree_setup::free_port_block(self.agents.iter().filter_map(|m| m.state.worktree_port))
    }

    fn unique_id(&self, preferred: &str) -> String {
        if self.idx(preferred).is_none() {
            return preferred.to_string();
        }
        (2..)
            .map(|n| format!("{preferred}-{n}"))
            .find(|c| self.idx(c).is_none())
            .unwrap_or_default()
    }
}

/// Something written to Claude shortly after the spawn.
enum StartupStep {
    Rename(String),
    Prompt(String),
}

enum GateOutcome {
    Go,
    /// The process is gone (or the manager is stopping): write nothing.
    Gone,
    Expired,
}

/// What is typed with [`Shared::submit`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Input {
    /// The first prompt.
    Prompt,
    Message,
    /// `/rename <name>`: one Enter, and no hint of what the session is about.
    Command,
}

impl Input {
    /// For the log, which never gets the text.
    fn kind(self) -> &'static str {
        match self {
            Input::Prompt => "prompt",
            Input::Message => "message",
            Input::Command => "rename",
        }
    }
}

/// How the wait for the typed text to show ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Echo {
    Shown,
    /// A question came up instead: the text may be gone with it.
    Asked,
    /// The user pressed Enter in the terminal.
    ByUser,
    /// The process is gone or was asked to stop.
    Gone,
}

/// How often a question may come up between the text and its Enter before giving up.
const MAX_ENTER_HOLDS: u32 = 3;
/// Further Enters for a text that stays in the input box.
const MAX_ENTER_RETRIES: u32 = 5;

/// How [`Shared::submit`] ended, unless the input was given up.
#[derive(Clone, Copy)]
enum Submitted {
    /// When the last Enter was written.
    Entered(tokio::time::Instant),
    /// `/rename` only: the input box holds the user's text, or the agent has another name by now.
    NotNow,
}

/// The screen replayed last during one wait: rendered again only after new output or a resize.
#[derive(Default)]
struct Replayed {
    key: Option<(u64, u16, u16)>,
    screen: Arc<str>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum SpawnOutcome {
    Spawned,
    Capped,
    Errored,
}

struct Shared {
    inner: Mutex<Inner>,
    events: broadcast::Sender<AgentEvent>,
    handle: Handle,
    backend: Arc<dyn PtyBackend>,
    locator: Arc<dyn SessionLocator>,
    command_override: Option<CommandOverride>,
    /// Read before every OpenCode spawn, outside the `inner` lock.
    opencode_version: VersionCache,
    kill_grace: Duration,
    discovery: DiscoverySchedule,
    startup: StartupOptions,
    sandbox_host: SandboxHost,
    next_run_id: AtomicU64,
    shutdown: AtomicBool,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Must a message wait for the startup gate: the startup is not over yet?
fn message_waits(run: &Run) -> bool {
    run.title_gate.is_some() || run.gate.as_ref().is_some_and(TrustGate::blocks_messages)
}

/// A submitted message (Chat, broadcast). One that has to wait neither answers a dialog nor ends
/// the startup (see `queue_locked`), so nothing is told.
fn note_message(m: &mut Managed, input: &str) {
    if !m.run.as_ref().is_some_and(message_waits) {
        note_user_input(m, format!("{input}\r").as_bytes());
    }
}

/// Tell the startup gate of `m`'s process that the user sent it `data`. True when that ended the
/// notice about a slow start.
fn note_user_input(m: &mut Managed, data: &[u8]) -> bool {
    let Some(run) = m.run.as_mut() else {
        return false;
    };
    if data.contains(&b'\r') {
        // The user works in the terminal: the model shown is their choice.
        run.check_model = false;
        run.wrong_model = false;
    }
    let at_dialog = run.gate.as_ref().is_some_and(TrustGate::holding);
    let slow = run.gate.as_ref().is_some_and(TrustGate::starting_slowly);
    if let Some(gate) = run.gate.as_mut() {
        gate.on_user_input(data, now_ms());
    }
    // Answering the folder question starts no turn.
    if let Reporter::Codex(title) = &mut run.reporter
        && !at_dialog
    {
        title.on_user_input(data);
    }
    slow && !run.gate.as_ref().is_some_and(TrustGate::starting_slowly)
}

fn rename_command(name: &str) -> String {
    format!("/rename {}", name.trim())
}

/// What the gate asks the user for, to tell when it changes.
fn gate_notice(gate: &TrustGate) -> (Option<Screen>, bool) {
    (gate.waiting_on(), gate.starting_slowly())
}

/// Something is about to be submitted: reset idle detection so the user is notified again.
fn mark_submitted(m: &mut Managed) {
    m.notified_idle = false;
    m.last_output_at = now_ms();
    m.state.last_activity_at = now_iso();
}

fn write_pty(writer: &Arc<Mutex<Box<dyn Write + Send>>>, data: &[u8]) -> bool {
    write_locked(&mut **writer.lock(), data)
}

fn write_locked(w: &mut dyn Write, data: &[u8]) -> bool {
    match w.write_all(data).and_then(|()| w.flush()) {
        Ok(()) => true,
        Err(err) => {
            tracing::debug!(%err, "PTY write failed");
            false
        }
    }
}

impl Shared {
    fn emit(&self, event: AgentEvent) {
        let _ = self.events.send(event); // no subscribers is fine
    }

    fn emit_status(&self, m: &Managed) {
        self.emit(AgentEvent::Status {
            agent_id: m.state.id.clone(),
            status: m.state.status,
            session_id: m.state.session_id.clone(),
            model: m.state.model.clone(),
        });
    }

    fn update_status(&self, m: &mut Managed, status: AgentStatus) {
        m.state.status = status;
        self.emit_status(m);
    }

    fn update_session_id(&self, m: &mut Managed, session_id: &str) {
        let normalized = session_id.trim();
        if normalized.is_empty() || m.state.session_id.as_deref() == Some(normalized) {
            return;
        }
        m.state.session_id = Some(normalized.to_string());
        self.emit_status(m);
    }

    fn capture_session_id(&self, m: &mut Managed, data: &[u8]) {
        if m.state.session_id.is_some() {
            return;
        }
        // Only the provider's own pattern: Hydra also accepted any UUID in the output, which would
        // adopt ids from the conversation text; the catalog discovery is the real source.
        let text = strip_ansi(&String::from_utf8_lossy(data));
        if let Some(caps) = get_provider(m.state.provider)
            .session_id_regex()
            .and_then(|re| re.captures(&text))
            && let Some(id) = caps.get(1)
        {
            self.update_session_id(m, id.as_str());
        }
    }

    /// Take over the session OpenCode's plugin names in the status file of the running process,
    /// before that process goes away. Reads one small file, outside the lock.
    fn adopt_opencode_session(&self, id: &str) {
        let (run_id, file) = {
            let inner = self.inner.lock();
            let Some(run) = inner.idx(id).and_then(|i| inner.agents[i].run.as_ref()) else {
                return;
            };
            let Reporter::Opencode(file, _) = &run.reporter else {
                return;
            };
            (run.run_id, file.clone())
        };
        let Some(session) = file.read().and_then(|r| r.session) else {
            return;
        };
        let mut inner = self.inner.lock();
        let Some(idx) = inner.idx(id) else { return };
        let m = &mut inner.agents[idx];
        if m.run.as_ref().is_some_and(|r| r.run_id == run_id) {
            self.update_session_id(m, &session);
        }
    }

    fn capture_model(&self, m: &mut Managed) {
        let recent = m.output.recent_text(MODEL_DETECTION_WINDOW);
        let Some(detected) = detect_latest_model_from_terminal_output(m.state.provider, &recent)
        else {
            return;
        };
        if detected == m.state.model {
            return;
        }
        m.state.model = detected;
        self.emit_status(m);
    }

    /// Append already-filtered output: buffer, model capture, event, activity stamps.
    fn push_output(&self, m: &mut Managed, data: Vec<u8>) {
        if data.is_empty() {
            return;
        }
        m.output.push(&data);
        if !m.run.as_ref().is_some_and(|r| r.setup) {
            self.capture_model(m);
        }
        self.emit_output(m, data);
        m.last_output_at = now_ms();
        m.state.last_activity_at = now_iso();
    }

    fn emit_output(&self, m: &Managed, data: Vec<u8>) {
        self.emit(AgentEvent::Output {
            agent_id: m.state.id.clone(),
            data: Bytes::from(data),
        });
    }

    fn on_data(&self, id: &str, run_id: u64, data: &[u8]) {
        let mut inner = self.inner.lock();
        let Some(idx) = inner.idx(id) else { return };
        let m = &mut inner.agents[idx];
        let Some(run) = m.run.as_mut().filter(|r| r.run_id == run_id) else {
            return;
        };
        if run.setup {
            self.push_output(m, data.to_vec());
            return;
        }
        let codex = m.state.provider == ProviderId::Codex;
        let filtered = if codex {
            run.alt_filter.filter(data)
        } else {
            data.to_vec()
        };
        if let Some(gate) = run.gate.as_mut() {
            let was = gate_notice(gate);
            gate.on_output(data, now_ms());
            if gate_notice(gate) != was {
                tracing::info!(agent = %id, waiting_on = ?gate.waiting_on(), "startup screen changed");
                self.emit(AgentEvent::Reported {
                    agent_id: id.to_string(),
                });
            }
        }
        run.paste_mode.feed(data);
        if let Some(gate) = run.title_gate.as_mut() {
            gate.on_output(data, now_ms());
        }
        if let Reporter::Codex(title) = &mut run.reporter {
            let change = title.feed(data);
            if change.status {
                self.emit(AgentEvent::Reported {
                    agent_id: id.to_string(),
                });
            }
            if change.turn_finished {
                self.emit(AgentEvent::TurnFinished {
                    agent_id: id.to_string(),
                });
            }
        }
        // Hydra scans the raw chunk (before filtering) for the session id.
        self.capture_session_id(m, data);
        self.push_output(m, filtered);
    }

    fn on_eof(&self, id: &str, run_id: u64) {
        let mut inner = self.inner.lock();
        let Some(idx) = inner.idx(id) else { return };
        let m = &mut inner.agents[idx];
        let Some(run) = m.run.as_mut().filter(|r| r.run_id == run_id) else {
            return;
        };
        let rest = run.alt_filter.flush();
        self.push_output(m, rest);
    }

    fn on_exit(self: &Arc<Self>, id: &str, run_id: u64, exit_code: i32) {
        self.adopt_opencode_session(id);
        let query = {
            let mut inner = self.inner.lock();
            let Some(idx) = inner.idx(id) else { return };
            if !inner.agents[idx]
                .run
                .as_ref()
                .is_some_and(|r| r.run_id == run_id)
            {
                return; // stale callback from a replaced PTY
            }
            let m = &mut inner.agents[idx];
            let ended = m.run.take(); // drops the PTY handle
            let setup = ended.as_ref().is_some_and(|r| r.setup);
            let unseen = ended.is_some_and(|r| r.typed.is_some_and(|t| t.unseen));
            if unseen {
                self.emit(AgentEvent::Reported {
                    agent_id: id.to_string(),
                });
            }
            // Not activity of the agent: no stamps, no model.
            m.output.push(TERMINAL_RESET.as_bytes());
            self.emit_output(m, TERMINAL_RESET.into());
            m.state.pid = None;
            if setup {
                self.finish_setup(&mut inner, idx, exit_code);
                return;
            }
            m.state.ended_at = Some(now_iso());
            m.last_exit_code = Some(exit_code);
            let status = if m.stop_requested || exit_code == 0 {
                AgentStatus::Idle
            } else {
                AgentStatus::Errored
            };
            m.stop_requested = false;
            self.update_status(m, status);
            ((m.state.session_id.is_none() || m.state.provider == ProviderId::Codex)
                && m.discoverable())
            .then(|| inner.session_query(idx, true))
        };
        // Outside the lock: a locator may read files.
        if let Some(query) = query
            && let Some(found) = self.locator.locate(&query)
        {
            let mut inner = self.inner.lock();
            if let Some(idx) = inner.idx(id) {
                let m = &mut inner.agents[idx];
                self.update_session_id(m, &found);
            }
        }
    }

    // ── spawning ────────────────────────────────────────────────────────────

    fn spawn_locked(self: &Arc<Self>, inner: &mut Inner, idx: usize) -> SpawnOutcome {
        let id = inner.agents[idx].state.id.clone();
        if inner.count_active(Some(&id)) >= MAX_CONCURRENT_AGENTS_HARD_LIMIT {
            return SpawnOutcome::Capped;
        }
        if let Some(command) = inner.agents[idx].pending_setup.take() {
            return self.spawn_setup(inner, idx, command);
        }
        let worktree_env = self.worktree_env(inner, idx);
        let provider_path = inner
            .provider_paths
            .get(&inner.agents[idx].state.provider)
            .cloned();
        let shell_config = (inner.shell_config)();
        let claude_profile = inner.claude_profile.clone();
        let base_overrides = inner.env_overrides.clone();
        let status_line = inner.status_line.clone();
        let opencode_status = inner.opencode_status.clone();
        let opencode_major = self.opencode_version.major();
        let m = &mut inner.agents[idx];

        m.last_exit_code = None;
        let provider = get_provider(m.state.provider);

        let mut overrides: EnvOverrides = base_overrides;
        if m.state.provider == ProviderId::Claude {
            let dir = claude_profile(
                &m.state.project_dir,
                m.state.session_id.as_deref(),
                m.state.claude_config_dir.as_deref(),
            );
            overrides.extend(claude_profile_env(dir.as_deref()));
        }
        overrides.insert("TERM".into(), Some("xterm-256color".into()));
        overrides.insert("FORCE_COLOR".into(), Some("1".into()));
        overrides.extend(worktree_env);
        let mut env = build_agent_env_from_process(&overrides);
        if m.state.sandbox
            && let Err(missing) = self.sandbox_host.check(&env)
        {
            self.print(m, format!("{missing}\r\n"));
            m.state.ended_at = Some(now_iso());
            self.update_status(m, AgentStatus::Errored);
            return SpawnOutcome::Errored;
        }
        let reporter = match m.state.provider {
            ProviderId::Codex => Reporter::Codex(CodexTitle::default()),
            ProviderId::Opencode => {
                let file = opencode_status
                    .and_then(|o| o.prepare(&id, &mut env, opencode_major, &m.state.model));
                if file.is_none() && opencode_major >= 2 {
                    opencode::add_model(&mut env, &m.state.model);
                }
                file.map_or(Reporter::None, |file| Reporter::Opencode(file, None))
            }
            ProviderId::Claude => Reporter::None,
        };

        let overridden = self.command_override.as_ref().and_then(|f| f(&m.state));
        let (cmd, args) = match overridden {
            Some(spec) => (spec.cmd, spec.args),
            None => {
                let mut args = provider.build_args(&m.state, opencode_major);
                if m.state.provider == ProviderId::Claude {
                    let extra = if m.state.sandbox {
                        sandbox::settings()
                    } else {
                        Default::default()
                    };
                    if let Some(status_line) = &status_line {
                        // The profile Claude Code will read, from the environment it is about to get.
                        let config_dir = env
                            .get("CLAUDE_CONFIG_DIR")
                            .filter(|d| !d.is_empty())
                            .map_or_else(|| status_line.home().join(".claude"), Into::into);
                        args.extend(status_line.spawn_args(
                            &id,
                            &m.state.project_dir,
                            &config_dir,
                            &env,
                            &extra,
                        ));
                    } else {
                        args.extend(inline_args(&extra));
                    }
                }
                let raw = SpawnSpec {
                    cmd: provider_path.unwrap_or_else(|| provider.command.to_string()),
                    args,
                };
                let wrapped = wrap_with_shell_current(&raw, &shell_config);
                (wrapped.cmd, wrapped.args)
            }
        };

        let request = PtySpawnRequest {
            cmd,
            args,
            cwd: m.state.project_dir.clone(),
            env,
            cols: m.cols,
            rows: m.rows,
        };

        tracing::info!(agent = %id, provider = %m.state.provider, cmd = %request.cmd, args = ?request.args, cwd = %request.cwd, "spawning agent");
        let process = match self.backend.spawn(&request) {
            Ok(p) => Ok(p),
            Err(direct_err) if cfg!(windows) => {
                // CLI tools are often `.cmd` shims that cannot be executed directly: retry through cmd.exe.
                tracing::warn!(agent = %id, err = %direct_err, "direct spawn failed, retrying via cmd.exe");
                let mut fallback = request.clone();
                fallback.args.insert(0, request.cmd.clone());
                fallback.args.insert(0, "/c".into());
                fallback.cmd = "cmd.exe".into();
                self.backend.spawn(&fallback)
            }
            Err(err) => Err(err),
        };
        let process = match process {
            Ok(p) => p,
            Err(err) => {
                tracing::error!(agent = %id, err = %format!("{err:#}"), "spawn failed");
                m.state.ended_at = Some(now_iso());
                self.update_status(m, AgentStatus::Errored);
                return SpawnOutcome::Errored;
            }
        };

        let run_id = self.next_run_id.fetch_add(1, Ordering::Relaxed) + 1;
        let writer = Arc::new(Mutex::new(process.writer));
        m.run = Some(Run {
            run_id,
            setup: false,
            writer: writer.clone(),
            control: process.control,
            alt_filter: AltScreenFilter::default(),
            gate: match m.state.provider {
                ProviderId::Claude => Some(TrustGate::new(now_ms())),
                ProviderId::Codex => Some(TrustGate::codex(now_ms())),
                ProviderId::Opencode => None,
            },
            title_gate: (m.state.provider == ProviderId::Opencode)
                .then(|| TitleGate::opencode(now_ms())),
            check_model: true,
            wrong_model: false,
            reporter,
            screen: ScreenCache::default(),
            paste_mode: PasteMode::default(),
            keys: Scanner::default(),
            draft: Draft::default(),
            held: None,
            typed: None,
        });
        m.stop_requested = false;
        m.state.pid = process.pid;
        m.state.started_at = Some(now_iso());
        m.state.ended_at = None;
        self.update_status(m, AgentStatus::Running);

        self.start_io_threads(&id, run_id, process.reader, process.waiter);

        // `--name` does not name Claude sessions: write /rename after startup. A resumed session
        // already carries its title in the transcript (and may have been renamed inside Claude),
        // so it is only re-sent when the studio renamed the agent while it was stopped.
        let is_claude = m.state.provider == ProviderId::Claude;
        let resumed = m.state.session_id.is_some();
        let rename =
            (is_claude && !m.state.name.trim().is_empty() && (!resumed || m.rename_pending))
                .then(|| m.state.name.trim().to_string());
        if is_claude && !m.state.name.trim().is_empty() && rename.is_none() {
            // Resumed without a pending rename: adopt the title the transcript holds.
            if let Some(sid) = m.state.session_id.clone() {
                self.spawn_title_sync(&id, sid, m.state.name.clone());
            }
        }
        let mut steps = Vec::new();
        if let Some(name) = &rename {
            steps.push((CLAUDE_RENAME_DELAY, StartupStep::Rename(name.clone())));
        }
        // Initial prompt, once, after startup (fresh and resumed sessions).
        if !m.state.initial_prompt.is_empty() {
            let prompt = std::mem::take(&mut m.state.initial_prompt);
            let delay = if rename.is_some() {
                INITIAL_PROMPT_DELAY_AFTER_RENAME
            } else {
                INITIAL_PROMPT_DELAY
            };
            steps.push((delay, StartupStep::Prompt(prompt)));
        }
        // Inputs queued for an earlier process of this agent must not delay this one.
        m.input_lock = Arc::default();
        if !steps.is_empty() {
            if let Some(gate) = m.run.as_mut().and_then(|r| r.gate.as_mut()) {
                gate.expect_startup();
            }
            self.spawn_startup(&id, run_id, m.input_lock.clone(), writer, steps, true);
        }
        if self.locator.enabled()
            && !m.imported
            && provider.supports_resume
            && (m.state.session_id.is_none() || m.state.provider == ProviderId::Codex)
        {
            self.spawn_discovery(&id, run_id);
        }
        SpawnOutcome::Spawned
    }

    // ── OpenCode version ────────────────────────────────────────────────────

    /// Before a spawn, and never under the lock: learn the OpenCode version when one of the
    /// agents `spawns` selects runs it. A process runs only for a new or changed program.
    fn check_opencode_version(&self, spawns: impl Fn(&Managed) -> bool) {
        if self.command_override.is_some() {
            return;
        }
        let wanted = self
            .inner
            .lock()
            .agents
            .iter()
            .any(|m| m.state.provider == ProviderId::Opencode && spawns(m));
        if !wanted {
            return;
        }
        blocking(|| self.refresh_opencode_version());
    }

    /// Blocks while `--version` runs; see [`VersionCache::refresh`].
    fn refresh_opencode_version(&self) {
        let (known, overrides) = {
            let inner = self.inner.lock();
            let known = inner.provider_paths.get(&ProviderId::Opencode).cloned();
            (known, inner.env_overrides.clone())
        };
        let env = build_agent_env_from_process(&overrides);
        // The same program the spawn will run: preflight's, else the one on the agents' PATH.
        let path = known.map(std::path::PathBuf::from).or_else(|| {
            let search = env
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
                .map(|(_, v)| v.clone());
            let cwd = std::env::current_dir().unwrap_or_default();
            which::which_in(get_provider(ProviderId::Opencode).command, search, cwd).ok()
        });
        if let Some(path) = path {
            self.opencode_version.refresh(&path, &env);
        }
    }

    // ── startup input (held while a CLI shows a dialog) ─────────────────────

    /// Write the steps once the gate allows; `closes` when they are the startup of the process,
    /// which is over after the last one. The agent's input lock is held throughout, so that
    /// messages sent meanwhile come after them.
    fn spawn_startup(
        self: &Arc<Self>,
        id: &str,
        run_id: u64,
        lock: Arc<tokio::sync::Mutex<()>>,
        writer: Arc<Mutex<Box<dyn Write + Send>>>,
        steps: Vec<(Duration, StartupStep)>,
        closes: bool,
    ) {
        let (shared, id) = (self.clone(), id.to_string());
        // Taken here, not in the task: a message queued right after this call must not get first.
        let turn = lock.clone().try_lock_owned().ok();
        self.handle.spawn(async move {
            let t0 = tokio::time::Instant::now();
            let _turn = match turn {
                Some(turn) => turn,
                None => lock.clone().lock_owned().await,
            };
            let last = steps.len().saturating_sub(1);
            for (n, (delay, step)) in steps.into_iter().enumerate() {
                tokio::time::sleep_until(t0 + delay).await;
                match step {
                    StartupStep::Rename(name) => {
                        let command = rename_command(&name);
                        let Some(submitted) = shared
                            .submit(&id, run_id, &writer, &command, Input::Command)
                            .await
                        else {
                            return;
                        };
                        if closes && n == last {
                            shared.close_gate(&id, run_id);
                        }
                        match submitted {
                            Submitted::Entered(at) => {
                                shared.finish_rename(&id, run_id, &name, at).await;
                            }
                            // The rest of the startup does not wait for the user.
                            Submitted::NotNow => shared.spawn_deferred_rename(
                                &id,
                                run_id,
                                lock.clone(),
                                writer.clone(),
                                name,
                            ),
                        }
                    }
                    StartupStep::Prompt(text) => {
                        {
                            let mut inner = shared.inner.lock();
                            if let Some(idx) = inner.idx(&id) {
                                mark_submitted(&mut inner.agents[idx]);
                            }
                        }
                        if shared
                            .submit(&id, run_id, &writer, &text, Input::Prompt)
                            .await
                            .is_none()
                        {
                            return;
                        }
                        if closes && n == last {
                            shared.close_gate(&id, run_id);
                        }
                    }
                }
            }
        });
    }

    /// Type a `/rename` that found the user's text in the input box, once that text is gone. The
    /// input lock is not held meanwhile.
    fn spawn_deferred_rename(
        self: &Arc<Self>,
        id: &str,
        run_id: u64,
        lock: Arc<tokio::sync::Mutex<()>>,
        writer: Arc<Mutex<Box<dyn Write + Send>>>,
        name: String,
    ) {
        let (shared, id) = (self.clone(), id.to_string());
        self.handle.spawn(async move {
            loop {
                match shared.rename_ready(&id, run_id, &name) {
                    None => return,
                    Some(false) => {
                        tokio::time::sleep(shared.startup.poll).await;
                        continue;
                    }
                    Some(true) => {}
                }
                // What follows the user's Enter at once is read as one paste with it.
                tokio::time::sleep(shared.startup.rename_gap).await;
                let _turn = lock.lock().await;
                // Another task may have typed it meanwhile.
                if shared.rename_ready(&id, run_id, &name).is_none() {
                    return;
                }
                let command = rename_command(&name);
                match shared
                    .submit(&id, run_id, &writer, &command, Input::Command)
                    .await
                {
                    Some(Submitted::NotNow) => {}
                    Some(Submitted::Entered(at)) => {
                        return shared.finish_rename(&id, run_id, &name, at).await;
                    }
                    None => return,
                }
            }
        });
    }

    /// `None`: this rename is over (written, renamed again, or the process is gone or stopping).
    /// Else whether the input box is free for it.
    fn rename_ready(&self, id: &str, run_id: u64, name: &str) -> Option<bool> {
        if !self.alive(id, run_id) {
            return None;
        }
        let inner = self.inner.lock();
        let m = &inner.agents[inner.idx(id)?];
        let run = m.run.as_ref()?;
        (m.rename_pending && m.state.name.trim() == name).then(|| run.draft.is_empty())
    }

    /// After the Enter of `/rename`, with the input lock still held.
    async fn finish_rename(
        &self,
        id: &str,
        run_id: u64,
        name: &str,
        entered: tokio::time::Instant,
    ) {
        self.rename_written(id, run_id, name);
        // What follows too soon is read as one paste with the command.
        tokio::time::sleep_until(entered + self.startup.rename_gap).await;
    }

    /// `/rename name` was submitted: nothing is pending, unless the agent was renamed again.
    fn rename_written(&self, id: &str, run_id: u64, name: &str) {
        let cleared = {
            let mut inner = self.inner.lock();
            inner.idx(id).is_some_and(|idx| {
                let m = &mut inner.agents[idx];
                let ours = m.run.as_ref().is_some_and(|r| r.run_id == run_id);
                ours && m.state.name.trim() == name && std::mem::take(&mut m.rename_pending)
            })
        };
        if cleared {
            // Persist the cleared flag.
            self.emit(AgentEvent::Changed);
        }
    }

    fn close_gate(&self, id: &str, run_id: u64) {
        let mut inner = self.inner.lock();
        let Some(idx) = inner.idx(id) else { return };
        if let Some(run) = inner.agents[idx]
            .run
            .as_mut()
            .filter(|r| r.run_id == run_id)
            && let Some(gate) = run.gate.as_mut()
        {
            gate.finish();
        }
    }

    /// Resumed Claude session: take over the title the user may have set with `/rename` inside
    /// Claude (the last `customTitle` of its transcript). The file is read on a blocking thread,
    /// never under the lock. Skipped when the name changed meanwhile (a studio rename wins).
    fn spawn_title_sync(self: &Arc<Self>, id: &str, session_id: String, name_at_spawn: String) {
        let (shared, id) = (self.clone(), id.to_string());
        self.handle.spawn(async move {
            let locator = shared.locator.clone();
            let title = tokio::task::spawn_blocking(move || {
                locator.custom_title(ProviderId::Claude, &session_id)
            })
            .await
            .ok()
            .flatten();
            let title = title.map(|t| t.trim().to_string());
            let Some(title) = title.filter(|t| !t.is_empty() && *t != name_at_spawn) else {
                return;
            };
            let state = {
                let mut inner = shared.inner.lock();
                let Some(idx) = inner.idx(&id) else { return };
                let m = &mut inner.agents[idx];
                if m.state.name != name_at_spawn || m.rename_pending {
                    return;
                }
                m.state.name = title;
                shared.emit_status(m);
                m.state.clone()
            };
            tracing::info!(agent = %state.id, name = %state.name, "adopted the Claude session title");
            shared.emit(AgentEvent::Changed);
        });
    }

    /// What to replay for the screen of the process, unless `known` is still what it shows.
    #[allow(clippy::type_complexity)]
    fn replay_input(
        &self,
        id: &str,
        run_id: u64,
        known: Option<(u64, u16, u16)>,
    ) -> Option<Option<((u64, u16, u16), Vec<u8>)>> {
        let inner = self.inner.lock();
        let m = &inner.agents[inner.idx(id)?];
        m.run.as_ref().filter(|r| r.run_id == run_id)?;
        let key = (m.output.total_pushed(), m.cols, m.rows);
        Some((known != Some(key)).then(|| (key, m.output.tail_vec(RENDER_TAIL_BYTES))))
    }

    /// The screen of the process, replayed from its output on a blocking thread, without the lock.
    /// `None`: the process is gone.
    async fn replay(&self, id: &str, run_id: u64, last: &mut Replayed) -> Option<Arc<str>> {
        if let Some((key, tail)) = self.replay_input(id, run_id, last.key)? {
            let screen =
                tokio::task::spawn_blocking(move || render_rows(&tail, key.1, key.2).join("\n"))
                    .await
                    .ok()?;
            *last = Replayed {
                key: Some(key),
                screen: screen.into(),
            };
        }
        Some(last.screen.clone())
    }

    /// Show the gate the screen of the process. `Some(true)`: nothing may be written now.
    fn apply_screen(&self, id: &str, run_id: u64, screen: &str) -> Option<bool> {
        let mut inner = self.inner.lock();
        let idx = inner.idx(id)?;
        let run = inner.agents[idx]
            .run
            .as_mut()
            .filter(|r| r.run_id == run_id)?;
        let Some(gate) = run.gate.as_mut() else {
            return Some(false);
        };
        let was = gate_notice(gate);
        gate.on_screen(screen, now_ms(), &self.startup);
        if gate_notice(gate) != was {
            tracing::info!(agent = %id, waiting_on = ?gate.waiting_on(), starting_slowly = gate.starting_slowly(), "startup screen changed");
            self.emit(AgentEvent::Reported {
                agent_id: id.to_string(),
            });
        }
        Some(gate.blocked())
    }

    /// Must the app keep its hands off now: a startup question, a wrong model, or a permission
    /// question? `None`: the process is gone.
    async fn look(&self, id: &str, run_id: u64, last: &mut Replayed) -> Option<bool> {
        Some(self.look_at_startup(id, run_id, last).await? || self.asks(id, run_id, last).await?)
    }

    /// Does the CLI ask for a permission or a choice? Enter would answer it. `None`: the process
    /// is gone.
    async fn asks(&self, id: &str, run_id: u64, last: &mut Replayed) -> Option<bool> {
        let file = {
            let inner = self.inner.lock();
            let m = &inner.agents[inner.idx(id)?];
            let run = m.run.as_ref().filter(|r| r.run_id == run_id)?;
            match (&run.reporter, m.state.provider) {
                (Reporter::Codex(title), _) => {
                    return Some(title.status() == Some(OverviewStatus::NeedsYou));
                }
                (Reporter::Opencode(file, _), _) => Some(file.clone()),
                (Reporter::None, ProviderId::Claude) => None,
                (Reporter::None, _) => return Some(false),
            }
        };
        if let Some(file) = file {
            let status = file.read().and_then(|r| r.live.status);
            return Some(status.is_some_and(|s| s.status == OverviewStatus::NeedsYou));
        }
        let screen = self.replay(id, run_id, last).await?;
        let rows: Vec<String> = screen.lines().map(str::to_string).collect();
        Some(detect_in_rows(&rows).is_some())
    }

    /// [`Self::apply_screen`] with the current screen, unless the startup is over (an agent that
    /// prints the words of a dialog then is not held). `None`: the process is gone.
    async fn look_at_startup(&self, id: &str, run_id: u64, last: &mut Replayed) -> Option<bool> {
        let (open, model) = {
            let inner = self.inner.lock();
            let run = inner.agents[inner.idx(id)?].run.as_ref()?;
            if run.run_id != run_id {
                return None;
            }
            (
                run.gate.as_ref().is_some_and(|g| !g.is_closed()),
                run.title_gate.is_some() && run.check_model,
            )
        };
        if model {
            let screen = self.replay(id, run_id, last).await?;
            self.look_at_model(id, run_id, &screen)
        } else if open {
            let screen = self.replay(id, run_id, last).await?;
            self.apply_screen(id, run_id, &screen)
        } else {
            Some(false)
        }
    }

    /// [`Self::look`] for a starting OpenCode: may a prompt go to the model it shows?
    fn look_at_model(&self, id: &str, run_id: u64, screen: &str) -> Option<bool> {
        let mut inner = self.inner.lock();
        let idx = inner.idx(id)?;
        let m = &mut inner.agents[idx];
        let chosen = m.state.model.trim();
        let run = m.run.as_mut().filter(|r| r.run_id == run_id)?;
        // The user may have pressed Enter meanwhile.
        if !run.check_model {
            return Some(false);
        }
        let shown = shown_model(screen, chosen);
        let ok = run
            .title_gate
            .as_ref()
            .is_none_or(|g| g.model_ok(shown, chosen, now_ms(), &self.startup));
        let wrong = shown == ShownModel::Hosted && !chosen.is_empty();
        if run.wrong_model != wrong {
            run.wrong_model = wrong;
            tracing::info!(agent = %id, wrong, "OpenCode shows its hosted model instead of the chosen one");
            self.emit(AgentEvent::Reported {
                agent_id: id.to_string(),
            });
        }
        Some(!ok)
    }

    /// The run to look at when the gate asks for a periodic look at the screen: that ends a
    /// progress screen or Codex's loading, and judges a CLI that sets no title. At most once per
    /// [`StartupOptions::progress_check`].
    fn screen_check_due(&self, id: &str) -> Option<u64> {
        let mut inner = self.inner.lock();
        let idx = inner.idx(id)?;
        let run = inner.agents[idx].run.as_mut()?;
        run.gate
            .as_mut()
            .is_some_and(|g| g.screen_check_due(now_ms(), &self.startup))
            .then_some(run.run_id)
    }

    /// The periodic look for [`AgentManager::live_report`], which is not async.
    fn check_screen(&self, id: &str) {
        if let Some(run_id) = self.screen_check_due(id)
            && let Some(Some((key, tail))) = self.replay_input(id, run_id, None)
        {
            let screen = render_rows(&tail, key.1, key.2).join("\n");
            self.apply_screen(id, run_id, &screen);
        }
    }

    /// Wait until the startup input of this run may be written.
    async fn wait_for_gate(&self, id: &str, run_id: u64, last: &mut Replayed) -> GateOutcome {
        loop {
            if let Some(due) = self.screen_check_due(id)
                && let Some(screen) = self.replay(id, due, last).await
            {
                self.apply_screen(id, due, &screen);
            }
            let state = {
                let inner = self.inner.lock();
                let run = inner
                    .idx(id)
                    .and_then(|i| inner.agents[i].run.as_ref())
                    .filter(|r| r.run_id == run_id);
                match run {
                    None => return GateOutcome::Gone,
                    Some(run) => match (&run.gate, &run.title_gate) {
                        (Some(gate), _) => gate.poll(now_ms(), &self.startup),
                        (None, Some(gate)) => gate.poll(now_ms(), &self.startup),
                        (None, None) => GateState::Proceed,
                    },
                }
            };
            match state {
                GateState::Proceed => return GateOutcome::Go,
                GateState::Expired => return GateOutcome::Expired,
                GateState::Wait if self.shutdown.load(Ordering::Relaxed) => {
                    return GateOutcome::Gone;
                }
                GateState::Wait => tokio::time::sleep(self.startup.poll).await,
            }
        }
    }

    // ── session id discovery ────────────────────────────────────────────────

    /// Ask the locator right away and then on the backoff schedule until it settles on a session,
    /// the process ends or the manager shuts down.
    fn spawn_discovery(self: &Arc<Self>, id: &str, run_id: u64) {
        let (shared, id) = (self.clone(), id.to_string());
        self.handle.spawn(async move {
            let mut attempt = 0u32;
            loop {
                let Some(query) = shared.discovery_query(&id, run_id, attempt == 0) else {
                    return;
                };
                let locator = shared.locator.clone();
                let found = tokio::task::spawn_blocking(move || locator.locate(&query))
                    .await
                    .ok()
                    .flatten();
                if let Some(found) = found {
                    shared.apply_discovered(&id, run_id, &found);
                    return;
                }
                tokio::time::sleep(shared.discovery.delay(attempt)).await;
                attempt = attempt.saturating_add(1);
            }
        });
    }

    /// The query for the next probe, or `None` when discovery is over for this run.
    fn discovery_query(&self, id: &str, run_id: u64, force_refresh: bool) -> Option<SessionQuery> {
        if self.shutdown.load(Ordering::Relaxed) {
            return None;
        }
        let inner = self.inner.lock();
        let idx = inner.idx(id)?;
        let m = &inner.agents[idx];
        if m.run.as_ref().is_none_or(|r| r.run_id != run_id) || m.imported {
            return None;
        }
        // Found by other means (output, `set_session_id`): done, except Codex which may move on.
        if m.state.session_id.is_some() && m.state.provider != ProviderId::Codex {
            return None;
        }
        Some(inner.session_query(idx, force_refresh))
    }

    /// Before a process is replaced or a stopped agent started: one more try for a session id
    /// discovery has not found yet, so that the spawn resumes the conversation. Never under the
    /// lock.
    fn find_session(&self, id: &str) {
        if !self.locator.enabled() {
            return;
        }
        let (query, run_id) = {
            let inner = self.inner.lock();
            let Some(idx) = inner.idx(id) else { return };
            let m = &inner.agents[idx];
            if m.state.session_id.is_some() || m.state.started_at.is_none() || !m.discoverable() {
                return;
            }
            let run_id = m.run.as_ref().map(|r| r.run_id);
            (inner.session_query(idx, true), run_id)
        };
        let Some(found) = blocking(|| self.locator.locate(&query)) else {
            return;
        };
        let mut inner = self.inner.lock();
        let Some(idx) = inner.idx(id) else { return };
        let m = &mut inner.agents[idx];
        if m.state.session_id.is_none()
            && m.run.as_ref().map(|r| r.run_id) == run_id
            && m.state.started_at == query.agent.started_at
        {
            self.update_session_id(m, &found);
        }
    }

    /// [`Self::find_session`] for an agent about to be started by its input.
    fn find_session_if_stopped(&self, id: &str) {
        let stopped = {
            let inner = self.inner.lock();
            inner.idx(id).is_some_and(|i| inner.agents[i].run.is_none())
        };
        if stopped {
            self.find_session(id);
        }
    }

    fn apply_discovered(&self, id: &str, run_id: u64, session_id: &str) {
        let mut inner = self.inner.lock();
        let Some(idx) = inner.idx(id) else { return };
        let m = &mut inner.agents[idx];
        if m.run.as_ref().is_some_and(|r| r.run_id == run_id) {
            tracing::debug!(agent = %id, session = %session_id, "session discovered");
            self.update_session_id(m, session_id);
        }
    }

    fn start_io_threads(
        self: &Arc<Self>,
        id: &str,
        run_id: u64,
        reader: Box<dyn Read + Send>,
        waiter: Box<dyn super::pty::PtyWaiter>,
    ) {
        // The shared pump runs the reader and waiter threads (and holds back the exit until the
        // reader had up to 500 ms to deliver the last output); the run id lets the callbacks of a
        // replaced PTY be ignored.
        let (on_data, on_eof, on_exit) = (self.clone(), self.clone(), self.clone());
        let (a_data, a_eof, a_exit) = (id.to_string(), id.to_string(), id.to_string());
        super::pty::pump_with_eof(
            &format!("agent-{id}"),
            reader,
            waiter,
            move |data| on_data.on_data(&a_data, run_id, data),
            move || on_eof.on_eof(&a_eof, run_id),
            move |code| on_exit.on_exit(&a_exit, run_id, code),
        );
    }

    fn ensure_process(self: &Arc<Self>, inner: &mut Inner, idx: usize) -> bool {
        if inner.agents[idx].run.is_some() {
            return true;
        }
        if inner.count_active(Some(&inner.agents[idx].state.id.clone()))
            >= MAX_CONCURRENT_AGENTS_HARD_LIMIT
        {
            return false;
        }
        self.spawn_locked(inner, idx) == SpawnOutcome::Spawned
    }

    // ── input ───────────────────────────────────────────────────────────────

    /// Queue `input` + Enter for the agent (see module docs). False when it has no process.
    fn queue_locked(self: &Arc<Self>, inner: &mut Inner, idx: usize, input: String) -> bool {
        let m = &mut inner.agents[idx];
        let Some(run) = m.run.as_ref().filter(|r| !r.setup) else {
            return false;
        };
        let (run_id, writer) = (run.run_id, run.writer.clone());
        mark_submitted(m);
        let lock = m.input_lock.clone();
        let id = m.state.id.clone();
        let shared = self.clone();
        self.handle.spawn(async move {
            let _turn = lock.lock().await;
            shared
                .submit(&id, run_id, &writer, &input, Input::Message)
                .await;
        });
        true
    }

    /// Wait until the gate allows and the screen agrees. False (and logged, unless the process
    /// is gone): write nothing.
    async fn wait_until_clear(&self, id: &str, run_id: u64, last: &mut Replayed) -> bool {
        // The gate has its own limit; this one is for a wrong model.
        let mut deadline = None;
        // It asked for a permission or a choice; since when it no longer does.
        let mut asked = false;
        let mut answered = None;
        loop {
            match self.wait_for_gate(id, run_id, last).await {
                GateOutcome::Go => {}
                GateOutcome::Gone => return false,
                GateOutcome::Expired => {
                    tracing::warn!(agent = %id, "not ready or dialog not answered in time: input dropped");
                    return false;
                }
            }
            match self.look_at_startup(id, run_id, last).await {
                None => return false,
                Some(false) => match self.asks(id, run_id, last).await {
                    None => return false,
                    // A slow CLI takes a while to get over the answer.
                    Some(false) => {
                        let since = *answered.get_or_insert_with(tokio::time::Instant::now);
                        if !asked || since.elapsed() >= self.startup.trust_settle {
                            return true;
                        }
                        if !self.alive(id, run_id) {
                            return false;
                        }
                        tokio::time::sleep(self.startup.poll).await;
                    }
                    // The user answers when they like: no limit, and nothing is lost.
                    Some(true) => {
                        if !self.alive(id, run_id) {
                            return false;
                        }
                        answered = None;
                        if !std::mem::replace(&mut asked, true) {
                            tracing::info!(agent = %id, "the input waits for the answer to a question");
                        }
                        tokio::time::sleep(self.startup.poll).await;
                    }
                },
                Some(true) => {
                    let now = tokio::time::Instant::now();
                    if now >= *deadline.get_or_insert(now + self.startup.trust_timeout) {
                        tracing::warn!(agent = %id, "still not ready: input dropped");
                        return false;
                    }
                    tokio::time::sleep(self.startup.poll).await;
                }
            }
        }
    }

    /// Wait for the typed text to show, however long it takes: an Enter pressed before may wait
    /// in the CLI's input and answer a question it asks later.
    async fn wait_for_echo(
        &self,
        id: &str,
        run_id: u64,
        expected: &submit::Expected<'_>,
        last: &mut Replayed,
    ) -> Echo {
        let since = tokio::time::Instant::now();
        loop {
            if !self.alive(id, run_id) {
                return Echo::Gone;
            }
            if self.entered_by_user(id, run_id) {
                return Echo::ByUser;
            }
            let Some(screen) = self.replay(id, run_id, last).await else {
                return Echo::Gone;
            };
            match self.look(id, run_id, last).await {
                None => return Echo::Gone,
                Some(true) => {
                    self.end_notice(id, run_id);
                    return Echo::Asked;
                }
                Some(false) if expected.shows(&screen) => {
                    self.end_notice(id, run_id);
                    return Echo::Shown;
                }
                Some(false) => {}
            }
            let noticed = self.with_typed(id, run_id, |t| {
                if !t.unseen && since.elapsed() >= self.startup.echo_notice {
                    t.unseen = true;
                    tracing::warn!(agent = %id, "the typed text has not shown: waiting for it");
                    self.emit(AgentEvent::Reported {
                        agent_id: id.to_string(),
                    });
                }
                t.unseen
            });
            // A long wait needs no quick looks.
            tokio::time::sleep(if noticed == Some(true) {
                self.startup.progress_check
            } else {
                self.startup.poll
            })
            .await;
        }
    }

    /// The record of the text being typed into this process.
    fn with_typed<T>(&self, id: &str, run_id: u64, f: impl FnOnce(&mut Typed) -> T) -> Option<T> {
        let mut inner = self.inner.lock();
        let idx = inner.idx(id)?;
        let run = inner.agents[idx].run.as_mut()?;
        (run.run_id == run_id)
            .then(|| run.typed.as_mut().map(f))
            .flatten()
    }

    fn entered_by_user(&self, id: &str, run_id: u64) -> bool {
        self.with_typed(id, run_id, |t| t.by_user) == Some(true)
    }

    /// The notice that the typed text has not shown is over, if it was up.
    fn end_notice(&self, id: &str, run_id: u64) {
        if self.with_typed(id, run_id, |t| std::mem::take(&mut t.unseen)) == Some(true) {
            self.emit(AgentEvent::Reported {
                agent_id: id.to_string(),
            });
        }
    }

    /// Nothing is being typed any more.
    fn end_typing(&self, id: &str, run_id: u64) {
        self.end_notice(id, run_id);
        let mut inner = self.inner.lock();
        if let Some(i) = inner.idx(id)
            && let Some(run) = inner.agents[i].run.as_mut()
            && run.run_id == run_id
        {
            run.typed = None;
        }
    }

    /// Submitted: from now on the model shown is the user's business.
    fn submitted(&self, id: &str, run_id: u64, entered: tokio::time::Instant) -> Submitted {
        let mut inner = self.inner.lock();
        if let Some(i) = inner.idx(id)
            && let Some(run) = inner.agents[i].run.as_mut()
            && run.run_id == run_id
        {
            run.check_model = false;
        }
        Submitted::Entered(entered)
    }

    // ── the user's keys ─────────────────────────────────────────────────────

    /// The user's `data` is being written to the PTY.
    fn user_typed(&self, m: &mut Managed, data: &[u8]) {
        if let Some(run) = m.run.as_mut() {
            let answering = run.gate.as_ref().is_some_and(TrustGate::holding);
            run.draft.feed(data, !answering);
        }
        // A typed Enter, not one inside a paste or a reply.
        let enter = data.contains(&b'\r') && !data.contains(&0x1b);
        let mut noticed = false;
        if let Some(run) = m.run.as_mut()
            && enter
            && !run.gate.as_ref().is_some_and(TrustGate::holding)
            && let Some(typed) = run.typed.as_mut()
        {
            typed.by_user = true;
            noticed = std::mem::take(&mut typed.unseen);
        }
        if note_user_input(m, data) || noticed {
            self.emit(AgentEvent::Reported {
                agent_id: m.state.id.clone(),
            });
        }
    }

    /// Before `/rename` or its Enter. False when the input box holds the user's text; else their
    /// keys are held from here on, until [`Self::release_keys`].
    fn claim_input_box(
        self: &Arc<Self>,
        m: &mut Managed,
        writer: &Arc<Mutex<Box<dyn Write + Send>>>,
    ) -> bool {
        let Some(run) = m.run.as_mut() else {
            return false;
        };
        if !run.draft.is_empty() {
            tracing::info!(agent = %m.state.id, "rename waits for the text the user has not sent");
            m.rename_pending = true;
            self.emit(AgentEvent::Changed);
            return false;
        }
        if run.held.is_none() {
            // Only has to be unique.
            let seq = self.next_run_id.fetch_add(1, Ordering::Relaxed);
            run.held = Some(Held {
                seq,
                chunks: Vec::new(),
            });
            let (shared, id, run_id) = (self.clone(), m.state.id.clone(), run.run_id);
            let writer = writer.clone();
            self.handle.spawn(async move {
                tokio::time::sleep(shared.startup.hold_limit).await;
                shared.release_keys(&id, run_id, &writer, Some(seq));
            });
        }
        true
    }

    /// Write the held keys, if any; `only` this hold. The writer is locked before the keys are
    /// taken (as in `send_raw_input`), so that nothing gets between them.
    fn release_keys(
        &self,
        id: &str,
        run_id: u64,
        writer: &Arc<Mutex<Box<dyn Write + Send>>>,
        only: Option<u64>,
    ) {
        let mut out = writer.lock();
        let chunks = {
            let mut inner = self.inner.lock();
            let Some(idx) = inner.idx(id) else { return };
            let m = &mut inner.agents[idx];
            let Some(run) = m.run.as_mut().filter(|r| r.run_id == run_id) else {
                return;
            };
            if only.is_some_and(|seq| run.held.as_ref().is_none_or(|h| h.seq != seq)) {
                return;
            }
            let Some(held) = run.held.take() else { return };
            for chunk in &held.chunks {
                self.user_typed(m, chunk);
            }
            held.chunks
        };
        if !chunks.is_empty() {
            let bytes: usize = chunks.iter().map(Vec::len).sum();
            tracing::info!(agent = %id, chunks = chunks.len(), bytes, "held keys released");
        }
        for chunk in chunks {
            write_locked(&mut **out, &chunk);
        }
    }

    fn has_draft(&self, id: &str) -> bool {
        let inner = self.inner.lock();
        let run = inner.idx(id).and_then(|i| inner.agents[i].run.as_ref());
        run.is_some_and(|r| !r.draft.is_empty())
    }

    /// Is this process still there, and not asked to stop?
    fn alive(&self, id: &str, run_id: u64) -> bool {
        let inner = self.inner.lock();
        !self.shutdown.load(Ordering::Relaxed)
            && inner.idx(id).is_some_and(|i| {
                let m = &inner.agents[i];
                !m.stop_requested && m.run.as_ref().is_some_and(|r| r.run_id == run_id)
            })
    }

    /// After the first Enter of a text that was seen in the input box: press Enter again while it
    /// stays there. Returns when the last further Enter was written, if there was one; `None`
    /// when the process is gone or the input was given up.
    async fn press_until_gone(
        &self,
        id: &str,
        run_id: u64,
        writer: &Arc<Mutex<Box<dyn Write + Send>>>,
        input: &str,
        kind: Input,
        last: &mut Replayed,
    ) -> Option<Option<tokio::time::Instant>> {
        let provider = {
            let inner = self.inner.lock();
            inner.agents[inner.idx(id)?].state.provider
        };
        let mut entered = None;
        let mut attempt = 1;
        loop {
            // Claude keeps a long paste ("[Pasted text ...]") for a second Enter: look again soon.
            let wait = if provider == ProviderId::Claude && attempt == 1 {
                self.startup.claude_recheck
            } else {
                self.startup.enter_check
            };
            let deadline = tokio::time::Instant::now() + wait;
            let left = loop {
                let screen = self.replay(id, run_id, last).await?;
                if !self.alive(id, run_id) {
                    return None;
                }
                if !submit::text_in_input(&screen, provider, input) {
                    break true;
                }
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    break false;
                }
                tokio::time::sleep(self.startup.poll.min(deadline - now)).await;
            };
            if left {
                tracing::debug!(agent = %id, kind = kind.kind(), "the text left the input box");
                break;
            }
            if attempt > MAX_ENTER_RETRIES {
                tracing::warn!(agent = %id, kind = kind.kind(), "the text stays in the input box");
                break;
            }
            // The same checks as before the first Enter.
            let screen = loop {
                let screen = self.replay(id, run_id, last).await?;
                if !self.look(id, run_id, last).await? {
                    break screen;
                }
                // The keys may be what answers the question.
                self.release_keys(id, run_id, writer, None);
                if !self.wait_until_clear(id, run_id, last).await {
                    return None;
                }
            };
            if !submit::text_in_input(&screen, provider, input) {
                break;
            }
            if !self.alive(id, run_id) {
                return None;
            }
            // Keys released meanwhile: the Enter would send them along.
            if kind == Input::Command && self.has_draft(id) {
                break;
            }
            attempt += 1;
            tracing::info!(agent = %id, kind = kind.kind(), attempt, "Enter pressed");
            write_pty(writer, b"\r");
            entered = Some(tokio::time::Instant::now());
        }
        Some(entered)
    }

    /// Type `input`, wait until it shows, then Enter, and again while the text stays in the input
    /// box; nothing while the gate sees a question, and no Enter before the text was seen. The
    /// caller holds the agent's input lock.
    /// `None` when the input was given up.
    async fn submit(
        self: &Arc<Self>,
        id: &str,
        run_id: u64,
        writer: &Arc<Mutex<Box<dyn Write + Send>>>,
        input: &str,
        kind: Input,
    ) -> Option<Submitted> {
        let submitted = self.type_and_enter(id, run_id, writer, input, kind).await;
        self.end_typing(id, run_id);
        if kind == Input::Command {
            self.release_keys(id, run_id, writer, None);
        }
        submitted
    }

    async fn type_and_enter(
        self: &Arc<Self>,
        id: &str,
        run_id: u64,
        writer: &Arc<Mutex<Box<dyn Write + Send>>>,
        input: &str,
        kind: Input,
    ) -> Option<Submitted> {
        let mut last = Replayed::default();
        let mut holds = 0;
        let (provider, screen) = 'typing: loop {
            if !self.wait_until_clear(id, run_id, &mut last).await {
                return None;
            }
            let before = self.replay(id, run_id, &mut last).await?;
            let (provider, paste_mode) = {
                let mut inner = self.inner.lock();
                let i = inner.idx(id)?;
                let m = &mut inner.agents[i];
                m.run.as_ref().filter(|r| r.run_id == run_id)?;
                // Asked to stop while the gate was waiting.
                if m.stop_requested || self.shutdown.load(Ordering::Relaxed) {
                    return None;
                }
                if kind == Input::Command
                    && (input != rename_command(&m.state.name) || !self.claim_input_box(m, writer))
                {
                    return Some(Submitted::NotNow);
                }
                let run = m.run.as_mut()?;
                let paste_mode = run.paste_mode.on();
                run.typed = Some(Typed::default());
                if let Some(gate) = run.gate.as_mut() {
                    gate.typing(input);
                }
                let hint = input.trim();
                if kind != Input::Command && !hint.is_empty() && m.state.session_id.is_none() {
                    m.latest_user_prompt =
                        Some(hint.chars().take(SESSION_HINT_MAX_LENGTH).collect());
                }
                (m.state.provider, paste_mode)
            };
            let expected = submit::Expected::new(&before, provider, input);
            let (typed, delay) = submit::typed(provider, input, paste_mode, cfg!(windows));
            tracing::info!(agent = %id, kind = kind.kind(), "input typed");
            write_pty(writer, typed.as_bytes());
            let echo = match &expected {
                Some(expected) => self.wait_for_echo(id, run_id, expected, &mut last).await,
                None => Echo::Shown,
            };
            let mut asked = match echo {
                Echo::Shown => false,
                Echo::Asked => true,
                Echo::ByUser => {
                    return Some(self.submitted(id, run_id, tokio::time::Instant::now()));
                }
                Echo::Gone => return None,
            };
            if !asked {
                tokio::time::sleep(delay).await;
            }

            loop {
                if !asked && self.entered_by_user(id, run_id) {
                    return Some(self.submitted(id, run_id, tokio::time::Instant::now()));
                }
                // Replayed first: nothing is awaited between the look and the Enter.
                let screen = self.replay(id, run_id, &mut last).await?;
                match self.look(id, run_id, &mut last).await {
                    None => return None,
                    Some(false) if !asked => break 'typing (provider, screen),
                    Some(_) => asked = false,
                }
                holds += 1;
                if holds > MAX_ENTER_HOLDS {
                    tracing::warn!(agent = %id, "questions keep coming up: input not submitted");
                    return None;
                }
                tracing::info!(agent = %id, "a question came up before Enter: holding it");
                self.release_keys(id, run_id, writer, None);
                if !self.wait_until_clear(id, run_id, &mut last).await {
                    return None;
                }
                // Their Enter answered the question.
                self.with_typed(id, run_id, |t| t.by_user = false);
                // The text is gone with the question: type it again. But a slow CLI may still have
                // it before it, and would get it twice.
                let deadline = tokio::time::Instant::now() + self.startup.retype_after;
                loop {
                    let screen = self.replay(id, run_id, &mut last).await?;
                    if expected.as_ref().is_some_and(|e| e.shows(&screen)) {
                        break;
                    }
                    if !self.alive(id, run_id) {
                        return None;
                    }
                    if expected.is_none() || tokio::time::Instant::now() >= deadline {
                        continue 'typing;
                    }
                    tokio::time::sleep(self.startup.poll).await;
                }
            }
        };

        {
            let mut inner = self.inner.lock();
            let i = inner.idx(id)?;
            let m = &mut inner.agents[i];
            m.run.as_ref().filter(|r| r.run_id == run_id)?;
            if m.stop_requested || self.shutdown.load(Ordering::Relaxed) {
                return None;
            }
            if m.run.as_ref()?.typed.as_ref().is_some_and(|t| t.by_user) {
                drop(inner);
                return Some(self.submitted(id, run_id, tokio::time::Instant::now()));
            }
            // The hold may have ended meanwhile, and the user typed.
            if kind == Input::Command && !self.claim_input_box(m, writer) {
                return Some(Submitted::NotNow);
            }
            let run = m.run.as_mut()?;
            // A message takes what the user had typed with it.
            if kind != Input::Command {
                run.draft.clear();
            }
            // Also the first prompt, which is not user input: a turn starts.
            if let Reporter::Codex(title) = &mut run.reporter {
                title.on_user_input(b"\r");
            }
        }
        // Only a text seen in the box can be seen to leave it.
        let recognised = submit::text_in_input(&screen, provider, input);
        tracing::info!(agent = %id, kind = kind.kind(), attempt = 1, "Enter pressed");
        write_pty(writer, b"\r");
        let mut entered = tokio::time::Instant::now();
        if kind == Input::Command && !recognised {
            // Nothing tells when the box is free: keys right after the Enter would be a paste.
            tokio::time::sleep(submit::INPUT_SUBMIT_DELAY).await;
            self.release_keys(id, run_id, writer, None);
        }
        if recognised {
            entered = self
                .press_until_gone(id, run_id, writer, input, kind, &mut last)
                .await?
                .unwrap_or(entered);
        }
        Some(self.submitted(id, run_id, entered))
    }

    // ── killing ─────────────────────────────────────────────────────────────

    fn kill_locked(self: &Arc<Self>, m: &mut Managed) {
        let Some(run) = m.run.as_mut() else { return };
        m.stop_requested = true;
        run.control.terminate(false);
        let (shared, id, run_id) = (self.clone(), m.state.id.clone(), run.run_id);
        self.handle.spawn(async move {
            tokio::time::sleep(shared.kill_grace).await;
            // Only if that very process is still the current one (a restart replaces it).
            let mut inner = shared.inner.lock();
            if let Some(i) = inner.idx(&id)
                && let Some(run) = inner.agents[i].run.as_mut().filter(|r| r.run_id == run_id)
            {
                run.control.terminate(true);
            }
        });
    }

    fn poll_activity_at(&self, now: u64) {
        let mut inner = self.inner.lock();
        for m in &mut inner.agents {
            if m.state.status != AgentStatus::Running
                || m.run.is_none()
                || m.notified_idle
                || m.last_output_at == 0
            {
                continue;
            }
            if now.saturating_sub(m.last_output_at) >= IDLE_DETECTION_MS {
                m.notified_idle = true;
                self.emit(AgentEvent::Waiting {
                    agent_id: m.state.id.clone(),
                });
            }
        }
    }
}

// ── Public API ──────────────────────────────────────────────────────────────

/// See the module docs. Cheap to clone; all clones share the same agents.
#[derive(Clone)]
pub struct AgentManager {
    shared: Arc<Shared>,
}

impl AgentManager {
    /// Real PTYs, default options. Must be called inside a tokio runtime.
    pub fn new() -> Self {
        Self::with_options(ManagerOptions::default())
    }

    /// Must be called inside a tokio runtime (delayed work runs on it).
    pub fn with_options(options: ManagerOptions) -> Self {
        let (events, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                agents: Vec::new(),
                provider_paths: HashMap::new(),
                // Default 'direct' so a bare manager spawns the CLI as is; the daemon installs the real config.
                shell_config: Arc::new(ShellConfig::direct),
                claude_profile: Arc::new(|_, _, _| None),
                worktree_setup: Arc::new(|_| None),
                status_line: None,
                env_overrides: EnvOverrides::new(),
                opencode_status: None,
            }),
            events,
            handle: Handle::current(),
            backend: options.backend,
            locator: options.locator,
            command_override: options.command_override,
            opencode_version: VersionCache::default(),
            kill_grace: options.kill_grace,
            discovery: options.discovery,
            startup: options.startup,
            sandbox_host: options.sandbox_host,
            next_run_id: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
        });
        Self::start_activity_polling(Arc::downgrade(&shared), &shared.handle);
        Self { shared }
    }

    fn start_activity_polling(weak: Weak<Shared>, handle: &Handle) {
        handle.spawn(async move {
            let mut interval = tokio::time::interval(ACTIVITY_POLL_INTERVAL);
            loop {
                interval.tick().await;
                let Some(shared) = weak.upgrade() else { break };
                if shared.shutdown.load(Ordering::Relaxed) {
                    break;
                }
                shared.poll_activity_at(now_ms());
            }
        });
    }

    /// Subscribe to [`AgentEvent`]s. A slow subscriber that falls 4096 events behind gets
    /// `RecvError::Lagged` and should resync from [`AgentManager::get_buffer`].
    pub fn subscribe(&self) -> broadcast::Receiver<AgentEvent> {
        self.shared.events.subscribe()
    }

    /// Shell wrapping settings, read at every spawn (so config changes apply to the next spawn).
    pub fn set_shell_config_provider(
        &self,
        provider: impl Fn() -> ShellConfig + Send + Sync + 'static,
    ) {
        self.shared.inner.lock().shell_config = Arc::new(provider);
    }

    /// Env overrides applied to every agent spawned from now on (`Some` sets, `None` removes);
    /// the daemon uses it to hand agents `shell::fixed_path()` without touching its own env.
    pub fn set_env_overrides(&self, overrides: EnvOverrides) {
        self.shared.inner.lock().env_overrides = overrides;
    }

    /// Give Claude agents the status line that reports the plan limits (off by default).
    pub fn set_claude_status_line(&self, status_line: Arc<ClaudeStatusLine>) {
        self.shared.inner.lock().status_line = Some(status_line);
    }

    /// Give OpenCode agents the plugin that reports their status (off by default).
    pub fn set_opencode_status(&self, status: Arc<OpencodeStatus>) {
        self.shared.inner.lock().opencode_status = Some(status);
    }

    /// Claude profile (`CLAUDE_CONFIG_DIR`) resolver; defaults to "keep the daemon's env".
    pub fn set_claude_profile_resolver(
        &self,
        resolver: impl Fn(&str, Option<&str>, Option<&str>) -> Option<String> + Send + Sync + 'static,
    ) {
        self.shared.inner.lock().claude_profile = Arc::new(resolver);
    }

    /// The setup command of a project's new worktrees, by main checkout (default: none).
    pub fn set_worktree_setup_resolver(
        &self,
        resolver: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) {
        self.shared.inner.lock().worktree_setup = Arc::new(resolver);
    }

    // ── preflight ───────────────────────────────────────────────────────────

    /// Check one provider CLI and remember its resolved path for spawning.
    pub async fn preflight(&self, provider: ProviderId) -> PreflightResult {
        let result = get_provider(provider).preflight().await;
        if let (true, Some(path)) = (result.ok, &result.path) {
            self.shared
                .inner
                .lock()
                .provider_paths
                .insert(provider, path.clone());
            if let (ProviderId::Opencode, Some(version)) = (provider, &result.version) {
                self.shared
                    .opencode_version
                    .remember(std::path::Path::new(path), version);
            }
            tracing::info!(%provider, %path, version = ?result.version, "preflight ok");
        } else {
            tracing::warn!(%provider, error = ?result.error, "preflight failed");
        }
        result
    }

    /// The major version of the OpenCode `program` in `cwd`, asked now; `None` when unknown.
    /// Blocks while `--version` runs.
    pub fn opencode_major_of(&self, program: &str, cwd: &std::path::Path) -> Option<u32> {
        let overrides = self.shared.inner.lock().env_overrides.clone();
        let env = build_agent_env_from_process(&overrides);
        super::opencode_version::read_major(std::path::Path::new(program), &env, cwd)
    }

    // ── lifecycle ───────────────────────────────────────────────────────────

    /// Create an agent and start its process (up to 10 active at once).
    pub async fn create(&self, payload: CreateAgentPayload) -> Result<AgentState, ManagerError> {
        let id = uuid::Uuid::new_v4().to_string()[..8].to_string();
        let mut worktree = None;
        let mut main_checkout = None;
        let mut notice = String::new();
        let mut setup = None;
        let (yolo, sandbox) =
            self.shared
                .sandbox_host
                .permissions(payload.provider, payload.yolo, payload.sandbox);
        if sandbox {
            // Before anything is made; a restart checks again at its spawn.
            let overrides = self.shared.inner.lock().env_overrides.clone();
            self.shared
                .sandbox_host
                .check(&build_agent_env_from_process(&overrides))
                .map_err(ManagerError::Sandbox)?;
        }
        if payload.work_mode == WorkMode::Worktree && !payload.project_dir.is_empty() {
            if self.shared.inner.lock().count_active(None) >= MAX_CONCURRENT_AGENTS_HARD_LIMIT {
                return Err(ManagerError::MaxAgents);
            }
            let dir = std::path::PathBuf::from(&payload.project_dir);
            let branch = worktree_branch_name(&payload.name, &id);
            let base = payload.worktree_base.clone();
            let resolve = self.shared.inner.lock().worktree_setup.clone();
            let (made, command) = tokio::task::spawn_blocking(move || {
                let made = worktree_setup::prepare(&dir, &branch, base.as_deref())?;
                let command = resolve(&made.main).filter(|c| !c.trim().is_empty());
                Ok::<_, crate::git::GitError>((made, command))
            })
            .await
            .map_err(|e| crate::git::GitError::Io(std::io::Error::other(e)))??;
            worktree = Some(made.worktree);
            main_checkout = Some(made.main);
            notice = made.notice;
            setup = command;
        }
        if payload.provider == ProviderId::Opencode && self.shared.command_override.is_none() {
            let shared = self.shared.clone();
            let _ = tokio::task::spawn_blocking(move || shared.refresh_opencode_version()).await;
        }
        let mut inner = self.shared.inner.lock();
        if inner.count_active(None) >= MAX_CONCURRENT_AGENTS_HARD_LIMIT {
            drop(inner);
            Self::discard_worktree(worktree);
            return Err(ManagerError::MaxAgents);
        }
        let resumed = payload.resume_session_id.clone();
        let (project_dir, worktree_path, worktree_branch) = match &worktree {
            Some(w) => (w.path.clone(), Some(w.path.clone()), w.branch.clone()),
            None => (payload.project_dir, None, None),
        };
        let now = now_iso();
        let state = AgentState {
            config: AgentConfig {
                id,
                name: payload.name,
                project_dir,
                provider: payload.provider,
                model: payload.model,
                reasoning_effort: payload.reasoning_effort,
                claude_config_dir: payload.claude_config_dir,
                yolo,
                sandbox,
                is_manager: payload.is_manager,
                session_id: payload.resume_session_id,
                initial_prompt: payload.initial_prompt.clone(),
                created_at: now.clone(),
                work_mode: payload.work_mode,
                worktree_path,
                worktree_branch,
                worktree_port: worktree.as_ref().and_then(|_| inner.free_port()),
                worktree_root: main_checkout,
            },
            status: AgentStatus::Starting,
            pid: None,
            restart_count: 0,
            started_at: None,
            ended_at: None,
            last_activity_at: now,
        };
        let hint = payload.initial_prompt.trim();
        let mut managed = Managed::new(state, (!hint.is_empty()).then(|| hint.to_string()));
        managed.pending_setup = setup;
        inner.agents.push(managed);
        let idx = inner.agents.len() - 1;
        if !notice.is_empty() {
            self.shared.print(&mut inner.agents[idx], notice);
        }
        let outcome = self.shared.spawn_locked(&mut inner, idx);
        if outcome == SpawnOutcome::Capped {
            inner.agents.pop();
            drop(inner);
            Self::discard_worktree(worktree);
            return Err(ManagerError::MaxAgents);
        }
        let state = inner.agents[idx].state.clone();
        // Resuming a session that is listed as an idle imported agent: the new agent takes its place.
        if let Some(sid) = resumed {
            inner.agents.retain(|m| {
                !(m.imported
                    && m.run.is_none()
                    && m.state.id != state.id
                    && m.state.session_id.as_deref() == Some(sid.as_str())
                    && m.state.provider == state.provider)
            });
        }
        drop(inner);
        self.shared.emit(AgentEvent::Changed);
        Ok(state)
    }

    /// Drop a worktree made for an agent that was never created (cleanup runs in the background).
    fn discard_worktree(worktree: Option<crate::git::GitWorktree>) {
        if let Some(w) = worktree {
            let branch = w.branch.unwrap_or_default();
            std::thread::spawn(move || cleanup_worktree(&w.path, &branch));
        }
    }

    /// Ask the agent's process to stop (SIGTERM, SIGKILL after the grace period). An explicit
    /// stop ends as `idle` even when the exit code is not zero. False for an unknown agent.
    pub fn kill(&self, id: &str) -> bool {
        self.shared.adopt_opencode_session(id);
        let mut inner = self.shared.inner.lock();
        let Some(idx) = inner.idx(id) else {
            return false;
        };
        self.shared.kill_locked(&mut inner.agents[idx]);
        true
    }

    /// Stop and forget an agent. The process gets SIGTERM, then SIGKILL after the grace period.
    pub async fn remove(&self, id: &str) -> bool {
        let (removed, status_line) = {
            let mut inner = self.shared.inner.lock();
            let Some(idx) = inner.idx(id) else {
                return false;
            };
            (inner.agents.remove(idx), inner.status_line.clone())
        };
        if let Some(status_line) = status_line {
            status_line.forget(id);
        }
        let worktree = removed
            .state
            .worktree_path
            .clone()
            .zip(removed.state.worktree_branch.clone());
        if let Some(mut run) = removed.run {
            run.control.terminate(false);
            let grace = self.shared.kill_grace;
            self.shared.handle.spawn(async move {
                tokio::time::sleep(grace).await;
                run.control.terminate(true);
                if let Some((path, branch)) = worktree {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    let _ =
                        tokio::task::spawn_blocking(move || cleanup_worktree(&path, &branch)).await;
                }
            });
        } else if let Some((path, branch)) = worktree {
            self.shared.handle.spawn(async move {
                let _ = tokio::task::spawn_blocking(move || cleanup_worktree(&path, &branch)).await;
            });
        }
        self.shared.emit(AgentEvent::Changed);
        true
    }

    /// Kill the process (if any) and start a fresh one, resuming the session when known.
    /// Allowed at the cap for an agent that already counts; when blocked by the cap the agent
    /// is returned unchanged. `None` for an unknown agent.
    pub fn restart(&self, id: &str) -> Option<AgentState> {
        let shared = &self.shared;
        shared.check_opencode_version(|m| m.state.id == id);
        // A restart right after the first message keeps the conversation.
        shared.adopt_opencode_session(id);
        shared.find_session(id);
        let mut inner = shared.inner.lock();
        let idx = inner.idx(id)?;
        let previous = inner.agents[idx].state.status;
        if inner.count_active(Some(id)) >= MAX_CONCURRENT_AGENTS_HARD_LIMIT {
            return Some(inner.agents[idx].state.clone());
        }
        let m = &mut inner.agents[idx];
        if let Some(mut run) = m.run.take() {
            run.control.terminate(true); // the old waiter's exit callback is ignored (generation check)
        }
        m.state.restart_count += 1;
        m.state.status = AgentStatus::Starting;
        m.output.clear();
        shared.emit(AgentEvent::Restarted {
            agent_id: id.to_string(),
        });
        m.input_lock = Arc::default();
        m.stop_requested = false;
        m.notified_idle = false;
        m.last_output_at = 0;
        if shared.spawn_locked(&mut inner, idx) == SpawnOutcome::Capped {
            shared.update_status(&mut inner.agents[idx], previous);
        }
        Some(inner.agents[idx].state.clone())
    }

    /// Set the YOLO flag and restart so it takes effect (the session is resumed).
    pub fn toggle_yolo(&self, id: &str, yolo: bool) -> Option<AgentState> {
        {
            let mut inner = self.shared.inner.lock();
            let idx = inner.idx(id)?;
            let m = &mut inner.agents[idx];
            m.state.yolo = yolo;
            m.state.sandbox &= !yolo;
            // The CLI has not started: it reads the flag when the setup is over.
            if m.run.as_ref().is_some_and(|r| r.setup) {
                self.shared.emit_status(m);
                return Some(m.state.clone());
            }
        }
        self.restart(id)
    }

    /// Set YOLO on every agent (the global YOLO toggle); each one restarts. Returns the updated states.
    pub fn set_global_yolo(&self, yolo: bool) -> Vec<AgentState> {
        let ids: Vec<String> = self
            .shared
            .inner
            .lock()
            .agents
            .iter()
            .map(|m| m.state.id.clone())
            .collect();
        let agents = ids
            .iter()
            .filter_map(|id| self.toggle_yolo(id, yolo))
            .collect();
        // A restart only reports the status: clients read `yolo` and `sandbox` again.
        self.shared.emit(AgentEvent::Changed);
        agents
    }

    /// Rename; for a running Claude agent also types `/rename <name>`. Empty names are ignored.
    pub fn rename_agent(&self, id: &str, name: &str) -> Option<AgentState> {
        let mut inner = self.shared.inner.lock();
        let idx = inner.idx(id)?;
        let trimmed = name.trim();
        let m = &mut inner.agents[idx];
        if trimmed.is_empty() {
            return Some(m.state.clone());
        }
        m.state.name = trimmed.to_string();
        if m.state.provider == ProviderId::Claude {
            // Pending until written; without a process the next spawn writes it (see
            // `spawn_locked`).
            m.rename_pending = true;
            if let Some(run) = m.run.as_ref().filter(|r| !r.setup) {
                // Typed like a message, in turn with them, and held while the CLI asks something
                // (Enter would answer it).
                self.shared.spawn_startup(
                    &m.state.id,
                    run.run_id,
                    m.input_lock.clone(),
                    run.writer.clone(),
                    vec![(Duration::ZERO, StartupStep::Rename(trimmed.to_string()))],
                    false,
                );
            }
        }
        self.shared.emit_status(m);
        let state = m.state.clone();
        drop(inner);
        self.shared.emit(AgentEvent::Changed);
        Some(state)
    }

    pub fn set_model(&self, id: &str, model: &str) -> Option<AgentState> {
        let mut inner = self.shared.inner.lock();
        let idx = inner.idx(id)?;
        let m = &mut inner.agents[idx];
        let trimmed = model.trim();
        if trimmed.is_empty() {
            return Some(m.state.clone());
        }
        m.state.model = trimmed.to_string();
        self.shared.emit_status(m);
        Some(m.state.clone())
    }

    pub fn set_session_id(&self, id: &str, session_id: &str) {
        let mut inner = self.shared.inner.lock();
        if let Some(idx) = inner.idx(id) {
            self.shared
                .update_session_id(&mut inner.agents[idx], session_id);
        }
    }

    // ── input ───────────────────────────────────────────────────────────────

    /// Submit a message: text, its echo, a pause, Enter (and for Claude another Enter after
    /// 100 ms). How the text is typed and how long the pause is: [`submit::typed`].
    /// Inputs to one agent are serialized. Starts the process of a stopped/restored agent
    /// first (lazy spawn, like Hydra). False when the agent is unknown or cannot start.
    pub fn send_input(&self, id: &str, input: &str) -> bool {
        self.shared
            .check_opencode_version(|m| m.state.id == id && m.run.is_none());
        self.shared.find_session_if_stopped(id);
        let mut inner = self.shared.inner.lock();
        let Some(idx) = inner.idx(id) else {
            return false;
        };
        if !self.shared.ensure_process(&mut inner, idx) {
            return false;
        }
        note_message(&mut inner.agents[idx], input);
        self.shared.queue_locked(&mut inner, idx, input.to_string())
    }

    /// Write raw bytes (keystrokes) to the PTY, starting the process when needed. While `/rename`
    /// is typed, keys are held and written after it. What the terminal sends by itself (focus,
    /// mouse, replies) starts nothing: without a process it is dropped.
    pub fn send_raw_input(&self, id: &str, data: &[u8]) -> bool {
        let starts = Scanner::default().has_keys(data);
        if starts {
            self.shared
                .check_opencode_version(|m| m.state.id == id && m.run.is_none());
            self.shared.find_session_if_stopped(id);
        }
        let (run_id, writer) = {
            let mut inner = self.shared.inner.lock();
            let Some(idx) = inner.idx(id) else {
                return false;
            };
            if !starts && inner.agents[idx].run.is_none() {
                return true;
            }
            if !self.shared.ensure_process(&mut inner, idx) {
                return false;
            }
            let Some(run) = &inner.agents[idx].run else {
                return false;
            };
            (run.run_id, run.writer.clone())
        };
        // Before deciding what to write: see `Shared::release_keys`.
        let mut out = writer.lock();
        let chunks = {
            let mut inner = self.shared.inner.lock();
            let Some(idx) = inner.idx(id) else {
                return false;
            };
            let m = &mut inner.agents[idx];
            let Some(run) = m.run.as_mut().filter(|r| r.run_id == run_id) else {
                return false;
            };
            let keys = run.keys.has_keys(data);
            let asking = run.gate.as_ref().is_some_and(TrustGate::holding);
            let mut chunks = Vec::new();
            if asking {
                chunks = run.held.take().map(|h| h.chunks).unwrap_or_default();
            } else if keys && let Some(held) = run.held.as_mut() {
                held.chunks.push(data.to_vec());
                return true;
            }
            chunks.push(data.to_vec());
            for chunk in &chunks {
                self.shared.user_typed(m, chunk);
            }
            chunks
        };
        for chunk in chunks {
            write_locked(&mut **out, &chunk);
        }
        true
    }

    /// The permission dialog a Claude agent shows on its screen right now. Replays the tail of
    /// the output into a terminal of the agent's size; cached until the output or size changes.
    /// `None` for other providers, agents without a process, and screens without a dialog.
    pub fn permission_prompt(&self, id: &str) -> Option<PermissionPrompt> {
        let (key, tail) = {
            let inner = self.shared.inner.lock();
            let m = &inner.agents[inner.idx(id)?];
            if m.state.provider != ProviderId::Claude || m.run.as_ref().is_none_or(|r| r.setup) {
                return None;
            }
            let key = (m.output.total_pushed(), m.cols, m.rows);
            if let Some((cached, prompt)) = &m.prompt_cache
                && *cached == key
            {
                return prompt.clone();
            }
            (key, m.output.tail_vec(RENDER_TAIL_BYTES))
        };
        // The replay runs without the lock.
        let prompt = detect_in_output(&tail, key.1, key.2);
        let mut inner = self.shared.inner.lock();
        if let Some(i) = inner.idx(id) {
            inner.agents[i].prompt_cache = Some((key, prompt.clone()));
        }
        prompt
    }

    /// What a running agent's CLI says about itself, and whether a usage limit stops it.
    /// Reads OpenCode's status file and, when the output changed, replays the screen of a Claude
    /// or Codex agent: blocking.
    pub fn live_report(&self, id: &str) -> LiveReport {
        enum Source {
            Screen(ProviderId, (u64, u16, u16), Vec<u8>, bool),
            File(u64, StatusFile),
            Done,
        }
        let mut report = LiveReport::default();
        self.shared.check_screen(id);
        let source = {
            let mut inner = self.shared.inner.lock();
            let Some(idx) = inner.idx(id) else {
                return report;
            };
            let m = &mut inner.agents[idx];
            let provider = m.state.provider;
            let key = (m.output.total_pushed(), m.cols, m.rows);
            let Some(run) = m.run.as_mut().filter(|r| !r.setup) else {
                return report;
            };
            if let Some(screen) = run.gate.as_ref().and_then(TrustGate::waiting_on) {
                report.status = Some(Screen::report(screen));
                return report;
            }
            if run.gate.as_ref().is_some_and(TrustGate::starting_slowly) {
                report.status = Some(Screen::slow_start_report());
                return report;
            }
            if run.wrong_model {
                report.status = Some(ReportedStatus {
                    status: OverviewStatus::NeedsYou,
                    waiting_reason: Some(WaitingReason::Other),
                    waiting_text: Some("Choose the model in the terminal".into()),
                });
                return report;
            }
            if run.typed.as_ref().is_some_and(|t| t.unseen) {
                report.status = Some(unseen_report());
                return report;
            }
            if let Reporter::Codex(title) = &run.reporter {
                report.status = title.status().map(ReportedStatus::plain);
            }
            let is = |s: OverviewStatus| report.status.as_ref().is_some_and(|r| r.status == s);
            let (working, asking) = (is(OverviewStatus::Working), is(OverviewStatus::NeedsYou));
            match &run.reporter {
                Reporter::Opencode(file, _) => Source::File(run.run_id, file.clone()),
                // A new turn is running: an older notice on the screen is over.
                _ if working && provider == ProviderId::Codex => {
                    run.screen = ScreenCache::default();
                    Source::Done
                }
                _ if provider == ProviderId::Opencode => Source::Done,
                _ if run.screen.key == Some(key) && asking == run.screen.prompt.is_some() => {
                    report.usage_limit = run.screen.found.as_ref().map(|(_, l)| *l);
                    if asking {
                        report.status = run.screen.prompt.clone();
                    }
                    Source::Done
                }
                _ => Source::Screen(provider, key, m.output.tail_vec(RENDER_TAIL_BYTES), asking),
            }
        };
        match source {
            Source::Done => {}
            Source::Screen(provider, key, tail, asking) => {
                // The replay runs without the lock.
                let rows = render_rows(&tail, key.1, key.2);
                let found = usage_limit::detect(provider, &rows);
                let prompt = asking.then(|| codex::prompt_on_screen(&rows));
                if asking {
                    report.status = prompt.clone();
                }
                let mut inner = self.shared.inner.lock();
                if let Some(idx) = inner.idx(id)
                    && let Some(run) = inner.agents[idx].run.as_mut()
                {
                    let previous = run.screen.found.as_ref().map(|(s, l)| (s, l));
                    let found = found.map(|f| {
                        let limit =
                            usage_limit::to_usage_limit(&f, previous, &chrono::Local::now());
                        (f, limit)
                    });
                    report.usage_limit = found.as_ref().map(|(_, l)| *l);
                    run.screen = ScreenCache {
                        key: Some(key),
                        found,
                        prompt,
                    };
                }
            }
            Source::File(run_id, file) => {
                let read = file.read();
                let session = read.as_ref().and_then(|r| r.session.clone());
                let mut inner = self.shared.inner.lock();
                if let Some(idx) = inner.idx(id)
                    && let Some(run) = inner.agents[idx].run.as_mut()
                    && run.run_id == run_id
                    && let Reporter::Opencode(_, last) = &mut run.reporter
                {
                    // An unreadable file keeps the last report.
                    if let Some(new) = read {
                        if new.turns > last.as_ref().map_or(0, |l| l.turns) {
                            self.shared.emit(AgentEvent::TurnFinished {
                                agent_id: id.to_string(),
                            });
                        }
                        *last = Some(new);
                    }
                    if let Some(last) = last {
                        report = last.live.clone();
                    }
                    if let Some(session) = session {
                        self.shared
                            .update_session_id(&mut inner.agents[idx], &session);
                    }
                }
            }
        }
        report
    }

    /// Whether the agent's CLI currently tells its status (Codex, OpenCode).
    pub fn has_reported_status(&self, id: &str) -> bool {
        let inner = self.shared.inner.lock();
        let run = inner.idx(id).and_then(|i| inner.agents[i].run.as_ref());
        // At a dialog the "needs you" notification replaces the one about silence.
        if run.is_some_and(|r| {
            r.gate
                .as_ref()
                .is_some_and(|g| gate_notice(g) != (None, false))
                || r.typed.as_ref().is_some_and(|t| t.unseen)
        }) {
            return true;
        }
        match run.map(|r| &r.reporter) {
            Some(Reporter::Codex(title)) => title.status().is_some(),
            Some(Reporter::Opencode(_, last)) => last.is_some(),
            _ => false,
        }
    }

    /// Answer the permission dialog `prompt_id` of a Claude agent: its "Yes" key when `allow`,
    /// Esc otherwise. The screen is re-read first; nothing is written when the dialog is gone or
    /// is another one than the user saw.
    pub fn answer_permission(
        &self,
        id: &str,
        prompt_id: &str,
        allow: bool,
    ) -> Result<(), PermissionAnswerError> {
        if self.get(id).is_none() {
            return Err(PermissionAnswerError::AgentNotFound(id.to_string()));
        }
        let prompt = self
            .permission_prompt(id)
            .filter(|p| p.id == prompt_id)
            .ok_or(PermissionAnswerError::PromptChanged)?;
        let key = if allow {
            // `allow_key` is a single digit in practice; two-digit option numbers are not Claude's.
            let digit = char::from_digit(u32::from(prompt.allow_key), 10)
                .ok_or(PermissionAnswerError::PromptChanged)?;
            vec![digit as u8]
        } else {
            vec![0x1b]
        };
        tracing::info!(agent = id, allow, prompt = %prompt.id, "answering permission prompt");
        // Not through `send_raw_input`: an answer is no text in the input box, and is not held.
        let writer = {
            let mut inner = self.shared.inner.lock();
            let m = inner.idx(id).map(|i| &mut inner.agents[i]);
            let m = m.ok_or(PermissionAnswerError::WriteFailed)?;
            note_user_input(m, &key);
            let run = m.run.as_ref().ok_or(PermissionAnswerError::WriteFailed)?;
            run.writer.clone()
        };
        if write_pty(&writer, &key) {
            Ok(())
        } else {
            Err(PermissionAnswerError::WriteFailed)
        }
    }

    /// Submit `input` to every agent of `project_dir`; returns the ids it reached.
    pub fn broadcast(&self, project_dir: &str, input: &str) -> Vec<String> {
        self.shared
            .check_opencode_version(|m| m.state.project_dir == project_dir && m.run.is_none());
        let stopped: Vec<String> = self
            .shared
            .inner
            .lock()
            .agents
            .iter()
            .filter(|m| m.state.project_dir == project_dir && m.run.is_none())
            .map(|m| m.state.id.clone())
            .collect();
        for id in stopped {
            self.shared.find_session(&id);
        }
        let mut inner = self.shared.inner.lock();
        let mut sent = Vec::new();
        for idx in 0..inner.agents.len() {
            if inner.agents[idx].state.project_dir != project_dir {
                continue;
            }
            if self.shared.ensure_process(&mut inner, idx) {
                // A submitted message ends with Enter.
                note_message(&mut inner.agents[idx], input);
            }
            if inner.agents[idx].run.is_some()
                && self.shared.queue_locked(&mut inner, idx, input.to_string())
            {
                sent.push(inner.agents[idx].state.id.clone());
            }
        }
        sent
    }

    /// Resize the PTY (remembered for agents that are not running yet). Sizes below 2 are ignored.
    pub fn resize(&self, id: &str, cols: u16, rows: u16) {
        if cols < 2 || rows < 2 {
            return;
        }
        let mut inner = self.shared.inner.lock();
        let Some(idx) = inner.idx(id) else { return };
        let m = &mut inner.agents[idx];
        m.cols = cols;
        m.rows = rows;
        if let Some(run) = m.run.as_mut()
            && let Err(err) = run.control.resize(cols, rows)
        {
            tracing::debug!(%err, "PTY resize failed");
        }
    }

    // ── queries ─────────────────────────────────────────────────────────────

    pub fn list(&self) -> Vec<AgentState> {
        self.shared
            .inner
            .lock()
            .agents
            .iter()
            .map(|m| m.state.clone())
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<AgentState> {
        let inner = self.shared.inner.lock();
        inner.idx(id).map(|i| inner.agents[i].state.clone())
    }

    /// The raw output buffer (at most 2 MB, oldest bytes dropped first). Replay it into a
    /// terminal emulator before applying live [`AgentEvent::Output`].
    pub fn get_buffer(&self, id: &str) -> Vec<u8> {
        let inner = self.shared.inner.lock();
        inner
            .idx(id)
            .map(|i| inner.agents[i].output.to_vec())
            .unwrap_or_default()
    }

    /// The last `max_chars` bytes of output as text (never cut inside a UTF-8 character).
    pub fn get_recent_output(&self, id: &str, max_chars: usize) -> String {
        let inner = self.shared.inner.lock();
        inner
            .idx(id)
            .map(|i| inner.agents[i].output.recent_text(max_chars))
            .unwrap_or_default()
    }

    pub fn get_activity(&self, id: &str) -> Option<AgentActivity> {
        let inner = self.shared.inner.lock();
        inner.idx(id).map(|i| AgentActivity {
            last_output_at: inner.agents[i].last_output_at,
            last_exit_code: inner.agents[i].last_exit_code,
        })
    }

    /// Agents that have a process or are starting (what counts against the cap of 10).
    pub fn active_count(&self) -> usize {
        self.shared.inner.lock().count_active(None)
    }

    pub fn project_dirs(&self) -> Vec<String> {
        let inner = self.shared.inner.lock();
        let mut dirs: Vec<String> = Vec::new();
        for m in &inner.agents {
            if !dirs.contains(&m.state.project_dir) {
                dirs.push(m.state.project_dir.clone());
            }
        }
        dirs
    }

    // ── workspace persistence ───────────────────────────────────────────────

    /// Restore persisted agents as `idle` agents without a process; each one starts lazily on
    /// its first input (or restart). Returns how many were restored.
    pub fn hydrate_workspace_agents(&self, agents: &[PersistedWorkspaceAgent]) -> usize {
        let mut restored = 0;
        let mut inner = self.shared.inner.lock();
        for p in agents {
            if p.id.is_empty() || p.project_dir.is_empty() {
                continue;
            }
            if let Some(sid) = &p.session_id
                && inner
                    .agents
                    .iter()
                    .any(|m| m.state.session_id.as_deref() == Some(sid))
            {
                continue;
            }
            let created_at = if p.created_at.is_empty() {
                now_iso()
            } else {
                p.created_at.clone()
            };
            let (yolo, sandbox) = self.shared.sandbox_host.permissions(
                p.provider.unwrap_or(ProviderId::Claude),
                p.yolo,
                p.sandbox,
            );
            let state = AgentState {
                config: AgentConfig {
                    id: inner.unique_id(&p.id),
                    name: p.name.clone(),
                    project_dir: p.project_dir.clone(),
                    provider: p.provider.unwrap_or(ProviderId::Claude),
                    model: p.model.clone(),
                    reasoning_effort: None,
                    yolo,
                    sandbox,
                    is_manager: p.is_manager.unwrap_or(false),
                    session_id: p.session_id.clone(),
                    initial_prompt: String::new(),
                    created_at: created_at.clone(),
                    work_mode: p.work_mode.unwrap_or_default(),
                    worktree_path: p.worktree_path.clone(),
                    worktree_branch: p.worktree_branch.clone(),
                    worktree_port: p.worktree_port,
                    worktree_root: p.worktree_root.clone(),
                    claude_config_dir: p.claude_config_dir.clone(),
                },
                status: AgentStatus::Idle,
                pid: None,
                restart_count: 0,
                started_at: None,
                ended_at: p.ended_at.clone(),
                last_activity_at: p.last_activity_at.clone().unwrap_or(created_at),
            };
            let mut managed = Managed::new(state, None);
            managed.rename_pending = p.rename_pending;
            inner.agents.push(managed);
            restored += 1;
        }
        drop(inner);
        if restored > 0 {
            self.shared.emit(AgentEvent::Changed);
        }
        restored
    }

    /// Add catalog sessions as idle agents without a process (Hydra `importSessions`): a session
    /// already held by an agent, or without id/project, is skipped. Each agent resumes its
    /// session (`--resume <id>`) on its first input or restart, with the provider that created it.
    /// Imported agents are not persisted in the workspace (the catalog is the source of truth).
    /// Returns how many were added.
    pub fn import_sessions(
        &self,
        sessions: &[SessionSummary],
        default_model: &str,
        provider: ProviderId,
    ) -> usize {
        // The `/rename` title of each Claude session, read before taking the lock (file IO). Callers
        // on an async runtime run this on a blocking thread.
        let titles: Vec<Option<String>> = sessions
            .iter()
            .map(|s| {
                (provider == ProviderId::Claude && !s.session_id.is_empty())
                    .then(|| self.shared.locator.custom_title(provider, &s.session_id))
                    .flatten()
            })
            .collect();
        let mut inner = self.shared.inner.lock();
        let mut imported = 0;
        for (session, title) in sessions.iter().zip(titles) {
            if session.session_id.is_empty() || session.project_path.is_empty() {
                continue;
            }
            if inner
                .agents
                .iter()
                .any(|m| m.state.session_id.as_deref() == Some(session.session_id.as_str()))
            {
                continue;
            }
            let short: String = session.session_id.chars().take(8).collect();
            let created_at = if session.created_at.is_empty() {
                now_iso()
            } else {
                session.created_at.clone()
            };
            let modified = [&session.modified_at, &session.created_at]
                .into_iter()
                .find(|t| !t.is_empty())
                .cloned();
            let state = AgentState {
                config: AgentConfig {
                    id: inner.unique_id(&format!("sess-{short}")),
                    name: title.unwrap_or_else(|| {
                        Self::generate_name(&session.first_prompt, &session.project_path)
                    }),
                    project_dir: session.project_path.clone(),
                    provider,
                    model: default_model.to_string(),
                    reasoning_effort: None,
                    yolo: false,
                    sandbox: false,
                    is_manager: false,
                    session_id: Some(session.session_id.clone()),
                    initial_prompt: String::new(),
                    created_at: created_at.clone(),
                    work_mode: WorkMode::Local,
                    worktree_path: None,
                    worktree_branch: None,
                    worktree_port: None,
                    worktree_root: None,
                    claude_config_dir: None,
                },
                status: AgentStatus::Idle,
                pid: None,
                restart_count: 0,
                started_at: None,
                ended_at: modified.clone(),
                last_activity_at: modified.unwrap_or(created_at),
            };
            let prompt = session.first_prompt.trim();
            let mut managed = Managed::new(state, (!prompt.is_empty()).then(|| prompt.to_string()));
            managed.imported = true;
            inner.agents.push(managed);
            imported += 1;
        }
        drop(inner);
        if imported > 0 {
            self.shared.emit(AgentEvent::Changed);
        }
        imported
    }

    /// Agents to persist. `ending_now` stamps still-running agents as ended now
    /// (daemon shutdown, before their PTYs are killed).
    pub fn export_workspace_agents(&self, ending_now: bool) -> Vec<PersistedWorkspaceAgent> {
        let mut inner = self.shared.inner.lock();
        if ending_now {
            let now = now_iso();
            for m in inner.agents.iter_mut().filter(|m| m.run.is_some()) {
                m.state.ended_at = Some(now.clone());
            }
        }
        inner
            .agents
            .iter()
            .filter(|m| !m.imported)
            .map(|m| PersistedWorkspaceAgent {
                id: m.state.id.clone(),
                name: m.state.name.clone(),
                project_dir: m.state.project_dir.clone(),
                provider: Some(m.state.provider),
                model: m.state.model.clone(),
                yolo: m.state.yolo,
                sandbox: m.state.sandbox,
                is_manager: Some(m.state.is_manager),
                session_id: m.state.session_id.clone(),
                created_at: m.state.created_at.clone(),
                last_activity_at: Some(m.state.last_activity_at.clone()),
                ended_at: m.state.ended_at.clone(),
                work_mode: Some(m.state.work_mode),
                worktree_path: m.state.worktree_path.clone(),
                worktree_branch: m.state.worktree_branch.clone(),
                worktree_port: m.state.worktree_port,
                worktree_root: m.state.worktree_root.clone(),
                claude_config_dir: m.state.claude_config_dir.clone(),
                rename_pending: m.rename_pending,
            })
            .collect()
    }

    // ── shutdown ────────────────────────────────────────────────────────────

    /// Stop idle polling and kill every agent (SIGTERM, SIGKILL for stragglers after grace + 1 s).
    /// Use [`AgentManager::wait_all_stopped`] to wait for the processes to go away.
    pub fn kill_all(&self) {
        self.shared.shutdown.store(true, Ordering::Relaxed);
        for agent in self.list() {
            self.shared.adopt_opencode_session(&agent.id);
        }
        {
            let mut inner = self.shared.inner.lock();
            for m in &mut inner.agents {
                self.shared.kill_locked(m);
            }
        }
        let shared = self.shared.clone();
        self.shared.handle.spawn(async move {
            tokio::time::sleep(shared.kill_grace + Duration::from_secs(1)).await;
            let mut inner = shared.inner.lock();
            for run in inner.agents.iter_mut().filter_map(|m| m.run.as_mut()) {
                run.control.terminate(true);
            }
        });
    }

    /// Wait until no agent has a process; false on timeout.
    pub async fn wait_all_stopped(&self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if !self
                .shared
                .inner
                .lock()
                .agents
                .iter()
                .any(|m| m.run.is_some())
            {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Run the idle ("waiting") check as of `now_ms` (epoch ms). Called by the 2 s timer; public for tests.
    pub fn poll_activity_at(&self, now_ms: u64) {
        self.shared.poll_activity_at(now_ms);
    }

    // ── helpers ─────────────────────────────────────────────────────────────

    /// A display name from a prompt (first 44 chars) or `<project dir name> <6 random hex>`.
    pub fn generate_name(prompt: &str, project_dir: &str) -> String {
        let collapsed = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        let cleaned = LEADING_TAG.replace(&collapsed, "").into_owned();
        if !cleaned.is_empty() {
            return if cleaned.chars().count() > 44 {
                format!("{}...", cleaned.chars().take(44).collect::<String>())
            } else {
                cleaned
            };
        }
        let project = Path::new(project_dir)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Agent".to_string());
        format!("{project} {}", &uuid::Uuid::new_v4().to_string()[..6])
    }
}

impl Default for AgentManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::fake_pty::{FakePty, FakePtyBackend};
    use pretty_assertions::assert_eq;

    mod sandbox;
    mod worktree_setup;

    type ProfileCalls = Vec<(String, Option<String>, Option<String>)>;

    /// Startup gate timing small enough for tests.
    fn fast_startup() -> StartupOptions {
        StartupOptions {
            trust_settle: Duration::from_millis(80),
            trust_timeout: Duration::from_secs(30),
            poll: Duration::from_millis(10),
            title_settle: Duration::from_millis(50),
            title_timeout: Duration::from_millis(500),
            rename_gap: Duration::from_millis(200),
            retype_after: Duration::from_millis(100),
            // Tests of further Enters shorten these: no other one may run into them.
            claude_recheck: Duration::from_secs(10),
            enter_check: Duration::from_secs(10),
            progress_check: Duration::from_millis(50),
            ..Default::default()
        }
    }

    fn manager_with(backend: &FakePtyBackend) -> AgentManager {
        AgentManager::with_options(ManagerOptions {
            backend: Arc::new(backend.clone()),
            kill_grace: Duration::from_millis(80),
            startup: fast_startup(),
            ..Default::default()
        })
    }

    fn payload() -> CreateAgentPayload {
        CreateAgentPayload {
            name: "EP".into(),
            project_dir: "/tmp/project".into(),
            provider: ProviderId::Claude,
            model: "sonnet".into(),
            ..Default::default()
        }
    }

    /// The program preflight found, so tests never probe an OpenCode of this machine.
    fn use_opencode(manager: &AgentManager, path: &str) {
        let mut inner = manager.shared.inner.lock();
        inner
            .provider_paths
            .insert(ProviderId::Opencode, path.into());
    }

    /// No `/rename`: no startup input that a message would wait behind.
    fn unnamed() -> CreateAgentPayload {
        CreateAgentPayload {
            name: String::new(),
            ..payload()
        }
    }

    /// The CLI's main window is up: it sets its title.
    fn ready(pty: &FakePty) {
        pty.emit_data(b"\x1b]0;\xe2\x9c\xb3 project\x07");
        // Claude's empty input box.
        pty.emit_data("\x1b[17;1H\u{2500}\u{2500}\u{2500}\u{2500}\r\n\u{276f} ".as_bytes());
    }

    async fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
        for _ in 0..2000 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("timed out waiting for: {what}");
    }

    fn drain(rx: &mut broadcast::Receiver<AgentEvent>) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            out.push(ev);
        }
        out
    }

    fn waiting_count(rx: &mut broadcast::Receiver<AgentEvent>) -> usize {
        drain(rx)
            .iter()
            .filter(|e| matches!(e, AgentEvent::Waiting { .. }))
            .count()
    }

    fn statuses(events: &[AgentEvent]) -> Vec<AgentStatus> {
        events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Status { status, .. } => Some(*status),
                _ => None,
            })
            .collect()
    }

    fn persisted(id: &str, session: &str, ended: Option<&str>) -> PersistedWorkspaceAgent {
        PersistedWorkspaceAgent {
            id: id.into(),
            name: format!("name-{id}"),
            project_dir: "/tmp/project".into(),
            provider: None,
            model: "sonnet".into(),
            yolo: false,
            sandbox: false,
            is_manager: None,
            session_id: Some(session.into()),
            created_at: "2026-01-01T00:00:00.000Z".into(),
            last_activity_at: None,
            ended_at: ended.map(str::to_string),
            work_mode: None,
            worktree_path: None,
            worktree_branch: None,
            worktree_port: None,
            worktree_root: None,
            claude_config_dir: None,
            rename_pending: false,
        }
    }

    #[tokio::test]
    async fn codex_gets_a_message_as_one_paste_once_it_asked_for_pastes() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let agent = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                ..payload()
            })
            .await
            .unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data("\x1b[?2004h\x1b]0;\u{280b} proj\x07".as_bytes());
        wait_for("ready", || manager.has_reported_status(&agent.id)).await;
        assert!(manager.send_input(&agent.id, "one\ntwo"));
        let expected = if cfg!(windows) {
            "one\ntwo\r"
        } else {
            "\x1b[200~one\ntwo\x1b[201~\r"
        };
        wait_for("submitted", || pty.written() == expected).await;
    }

    #[tokio::test]
    async fn the_first_prompt_does_not_answer_codexs_folder_question() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let agent = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                initial_prompt: "do it".into(),
                ..payload()
            })
            .await
            .unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(b"Trust this folder? Codex can read, edit, and run files here");
        tokio::time::sleep(INITIAL_PROMPT_DELAY + Duration::from_millis(300)).await;
        assert_eq!(pty.written(), "");
        manager.send_raw_input(&agent.id, b"\r");
        pty.emit_data(
            b"\x1b[2J>_ OpenAI Codex (v0.179.0) Ask Codex to do anything ? for shortcuts",
        );
        let mut events = manager.subscribe();
        // The spinner of the start-up, then the one of the turn.
        pty.emit_data("\x1b]0;\u{280b} proj\x07\x1b]0;proj\x07".as_bytes());
        wait_for("prompt", || pty.written() == "\rdo it\r").await;
        let finished = |events: &mut _| {
            drain(events)
                .iter()
                .filter(|e| matches!(e, AgentEvent::TurnFinished { .. }))
                .count()
        };
        assert_eq!(finished(&mut events), 0);
        pty.emit_data("\x1b]0;\u{280b} proj\x07\x1b]0;proj\x07\x1b]0;done\x07".as_bytes());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(finished(&mut events), 1);
    }

    #[tokio::test]
    async fn codex_reports_its_status_and_a_restart_forgets_it() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let mut events = manager.subscribe();
        let agent = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                ..payload()
            })
            .await
            .unwrap();
        assert!(!manager.has_reported_status(&agent.id));
        let pty = backend.ptys()[0].clone();
        pty.emit_data("\x1b]0;\u{280b} proj\x07\x1b]0;proj\x07".as_bytes());
        wait_for("ready", || manager.has_reported_status(&agent.id)).await;
        manager.send_raw_input(&agent.id, b"go\r");
        pty.emit_data("\x1b]0;\u{280b} proj\x07".as_bytes());
        pty.emit_data(b"\r\nWould you like to run the following command?\r\n\r\n  $ ls\r\n\r\n");
        pty.emit_data(b"\x1b]0;[ ! ] Action Required | proj\x07");
        let status = || manager.live_report(&agent.id).status;
        wait_for("needs you", || {
            status().is_some_and(|s| s.status == OverviewStatus::NeedsYou)
        })
        .await;
        // Read from the screen, then from the cache.
        for _ in 0..2 {
            assert_eq!(status().unwrap().waiting_text.as_deref(), Some("Run: ls"));
        }
        pty.emit_data(b"\x1b]0;proj\x07");
        wait_for("idle", || {
            status().is_some_and(|s| s.status == OverviewStatus::Idle)
        })
        .await;
        let finished = drain(&mut events)
            .iter()
            .filter(|e| matches!(e, AgentEvent::TurnFinished { .. }))
            .count();
        assert_eq!(finished, 1);
        manager.restart(&agent.id);
        assert!(!manager.has_reported_status(&agent.id));
    }

    #[tokio::test]
    async fn a_usage_limit_on_the_screen_lasts_until_the_next_codex_turn() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let agent = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                ..payload()
            })
            .await
            .unwrap();
        let pty = backend.ptys()[0].clone();
        let limit = || manager.live_report(&agent.id).usage_limit;
        assert_eq!(limit(), None);
        pty.emit_data(
            "\x1b]0;proj\x07\u{25a0} You\u{2019}ve hit your usage limit. Or try again at 3:15\r\nAM.\r\n\r\n"
                .as_bytes(),
        );
        wait_for("limit", || limit().is_some()).await;
        let first = limit().unwrap();
        assert!(first.resets_at.is_some() && !first.continues_by_itself);
        assert_eq!(limit(), Some(first));
        pty.emit_data("\x1b]0;\u{280b} proj\x07".as_bytes());
        wait_for("cleared", || limit().is_none()).await;
    }

    #[tokio::test]
    async fn opencode_reports_through_the_file_named_in_its_environment() {
        let dir = tempfile::tempdir().unwrap();
        let status = OpencodeStatus::new(dir.path().join("opencode-status"));
        status.install().unwrap();
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        manager.set_opencode_status(Arc::new(status));
        use_opencode(&manager, "/no/opencode");
        let mut events = manager.subscribe();
        let agent = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Opencode,
                ..payload()
            })
            .await
            .unwrap();
        let env = backend.env_of(0);
        assert!(env["OPENCODE_CONFIG_CONTENT"].contains("agent-studio.js"));
        assert_eq!(manager.live_report(&agent.id), LiveReport::default());
        let token = &env["AGENT_STUDIO_OPENCODE_STATUS_TOKEN"];
        let write = |body: String| {
            std::fs::write(&env["AGENT_STUDIO_OPENCODE_STATUS_FILE"], body).unwrap();
        };
        // A turn that started and ended between two reads still counts.
        write(format!(r#"{{"state":"idle","turns":1,"token":"{token}"}}"#));
        let report = manager.live_report(&agent.id);
        assert_eq!(report.status.unwrap().status, OverviewStatus::Idle);
        // Half written: the last report stays.
        write("{".into());
        assert!(manager.live_report(&agent.id).status.is_some());
        assert!(manager.has_reported_status(&agent.id));
        let finished = drain(&mut events)
            .iter()
            .filter(|e| matches!(e, AgentEvent::TurnFinished { .. }))
            .count();
        assert_eq!(finished, 1);
    }

    #[tokio::test]
    async fn a_restart_keeps_the_session_the_opencode_plugin_named() {
        let dir = tempfile::tempdir().unwrap();
        let status = OpencodeStatus::new(dir.path().join("opencode-status"));
        status.install().unwrap();
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        manager.set_opencode_status(Arc::new(status));
        use_opencode(&manager, "/no/opencode");
        let agent = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Opencode,
                ..unnamed()
            })
            .await
            .unwrap();
        let write = |n: usize, session: &str| {
            let env = backend.env_of(n);
            let token = &env["AGENT_STUDIO_OPENCODE_STATUS_TOKEN"];
            std::fs::write(
                &env["AGENT_STUDIO_OPENCODE_STATUS_FILE"],
                format!(r#"{{"state":"idle","token":"{token}","session":{session}}}"#),
            )
            .unwrap();
        };
        let session = || manager.get(&agent.id).unwrap().session_id.clone();
        for bad in [r#""ses_x; rm -rf""#, r#""--help""#, "7", "null"] {
            write(0, bad);
            assert!(manager.live_report(&agent.id).status.is_some(), "{bad}");
            assert_eq!(session(), None, "{bad}");
        }
        // Not read by any poll before the restart.
        write(0, r#""ses_abcdef123456""#);
        manager.restart(&agent.id).unwrap();
        let args = backend.request(1).unwrap().args.join(" ");
        assert!(args.contains("--session ses_abcdef123456"), "{args}");
        // A new conversation replaces it, and it is saved.
        write(1, r#""ses_zzzzzz123456""#);
        manager.live_report(&agent.id);
        assert_eq!(session().as_deref(), Some("ses_zzzzzz123456"));
        assert_eq!(
            manager.export_workspace_agents(false)[0]
                .session_id
                .as_deref(),
            Some("ses_zzzzzz123456")
        );
    }

    /// A 2.x gets its arguments and model on every way to a spawn, and an upgrade is noticed.
    #[cfg(unix)]
    #[tokio::test]
    async fn opencode_is_started_by_its_installed_version() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("opencode");
        let install = |version: &str| {
            std::fs::write(&program, format!("#!/bin/sh\necho '{version}'\n")).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        use_opencode(&manager, program.to_str().unwrap());
        install("opencode v2.6.7");
        let agent = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Opencode,
                model: "p/m".into(),
                ..payload()
            })
            .await
            .unwrap();
        let args = |n: usize| backend.request(n).unwrap().args.join(" ");
        assert!(args(0).ends_with("--standalone"), "{}", args(0));
        assert!(!args(0).contains("--model"));
        let env = backend.env_of(0);
        assert_eq!(env["OPENCODE_CONFIG_CONTENT"], r#"{"model":"p/m"}"#);

        install("1.19.60");
        manager.restart(&agent.id).unwrap();
        assert!(args(1).contains("--model p/m"), "{}", args(1));
    }

    #[tokio::test]
    async fn create_spawns_with_env_cwd_size_and_status_running() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager.create(payload()).await.unwrap();
        assert_eq!(created.id.len(), 8);
        assert_eq!(created.status, AgentStatus::Running);
        assert_eq!(created.pid, Some(1234));
        assert!(created.started_at.is_some());
        let req = backend.request(0).unwrap();
        assert_eq!((req.cols, req.rows), (120, 30));
        assert_eq!(req.cwd, "/tmp/project");
        assert_eq!(req.cmd, "claude");
        assert_eq!(req.args, ["--model", "sonnet"]);
        assert_eq!(req.env["TERM"], "xterm-256color");
        assert_eq!(req.env["FORCE_COLOR"], "1");
        assert!(!req.env.contains_key("CLAUDE_CODE_CHILD_SESSION"));
    }

    #[tokio::test]
    async fn claude_agents_get_the_status_line_settings_until_removed() {
        let home = tempfile::tempdir().unwrap();
        let status = Arc::new(ClaudeStatusLine::new(
            home.path().join("data/claude-status"),
            home.path().to_path_buf(),
        ));
        status.install().unwrap();
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        manager.set_claude_status_line(status);
        // Never the developer's profile.
        let config = home.path().join(".claude").to_string_lossy().into_owned();
        manager.set_env_overrides(EnvOverrides::from([(
            "CLAUDE_CONFIG_DIR".to_string(),
            Some(config),
        )]));

        let claude = manager.create(payload()).await.unwrap();
        let args = backend.request(0).unwrap().args;
        assert_eq!(args[..3], ["--model", "sonnet", "--settings"]);
        let settings = std::path::PathBuf::from(&args[3]);
        assert!(settings.is_file());

        let mut codex = payload();
        codex.provider = ProviderId::Codex;
        manager.create(codex).await.unwrap();
        assert!(
            !backend
                .request(1)
                .unwrap()
                .args
                .contains(&"--settings".into())
        );

        assert!(manager.remove(&claude.id).await);
        assert!(!settings.exists());
    }

    /// A repository with one commit, isolated from the user's git configuration.
    fn temp_repo() -> Option<tempfile::TempDir> {
        if which::which("git").is_err() {
            eprintln!("skipped: git is not installed");
            return None;
        }
        let tmp = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(tmp.path())
                .args([
                    "-c",
                    "init.defaultBranch=main",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .env(
                    "GIT_CONFIG_GLOBAL",
                    std::env::temp_dir().join("as-no-such-gitconfig"),
                )
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "T")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "T")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q"]);
        std::fs::write(tmp.path().join("a.txt"), "a\n").unwrap();
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "init"]);
        Some(tmp)
    }

    #[test]
    fn worktree_branch_names_are_slugged_and_prefixed() {
        assert_eq!(
            worktree_branch_name("My Agent", "ab12cd34"),
            "studio/my-agent-ab12cd34"
        );
        assert_eq!(
            worktree_branch_name("  Fix: the ~bug?? ", "id"),
            "studio/fix-the-bug-id"
        );
        assert_eq!(worktree_branch_name("", "id"), "studio/agent-id");
        assert_eq!(worktree_branch_name("***", "id"), "studio/agent-id");
        assert!(worktree_branch_name(&"x".repeat(100), "id").len() < 60);
    }

    #[tokio::test]
    async fn worktree_mode_runs_the_agent_in_a_new_worktree() {
        let Some(repo) = temp_repo() else { return };
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager
            .create(CreateAgentPayload {
                name: "Wt Agent".into(),
                project_dir: repo.path().to_string_lossy().into_owned(),
                work_mode: WorkMode::Worktree,
                ..payload()
            })
            .await
            .unwrap();
        let branch = created.worktree_branch.clone().unwrap();
        assert_eq!(branch, format!("studio/wt-agent-{}", created.id));
        let wt = std::path::PathBuf::from(created.worktree_path.clone().unwrap());
        assert!(wt.join("a.txt").is_file());
        assert_eq!(created.work_mode, WorkMode::Worktree);
        assert_eq!(created.project_dir, wt.to_string_lossy());
        assert_eq!(backend.request(0).unwrap().cwd, wt.to_string_lossy());

        // A clean worktree goes away with the agent, branch included.
        assert!(manager.remove(&created.id).await);
        wait_for("worktree removed", || !wt.exists()).await;
        let repo_path = repo.path().to_path_buf();
        wait_for("branch deleted", || {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo_path)
                .args(["branch", "--list", &branch])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().is_empty()
        })
        .await;
    }

    #[tokio::test]
    async fn removing_an_agent_keeps_a_worktree_with_uncommitted_work() {
        let Some(repo) = temp_repo() else { return };
        let manager = manager_with(&FakePtyBackend::new());
        let created = manager
            .create(CreateAgentPayload {
                project_dir: repo.path().to_string_lossy().into_owned(),
                work_mode: WorkMode::Worktree,
                ..payload()
            })
            .await
            .unwrap();
        let wt = std::path::PathBuf::from(created.worktree_path.clone().unwrap());
        std::fs::write(wt.join("wip.txt"), "unsaved work\n").unwrap();
        assert!(manager.remove(&created.id).await);
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert!(
            wt.join("wip.txt").is_file(),
            "uncommitted work must survive"
        );
        assert!(manager.list().is_empty());
    }

    #[tokio::test]
    async fn worktree_mode_outside_a_repository_is_an_error() {
        if which::which("git").is_err() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let manager = manager_with(&FakePtyBackend::new());
        let err = manager
            .create(CreateAgentPayload {
                project_dir: tmp.path().to_string_lossy().into_owned(),
                work_mode: WorkMode::Worktree,
                ..payload()
            })
            .await
            .unwrap_err();
        assert!(matches!(err, ManagerError::Worktree(_)), "{err}");
        assert!(manager.list().is_empty());
    }

    #[tokio::test]
    async fn splits_submitted_input_into_text_and_delayed_carriage_returns() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let agent = manager.create(unnamed()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        assert!(manager.send_input(&agent.id, "Hi Claude"));
        wait_for("text", || pty.written() == "Hi Claude").await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            pty.written(),
            "Hi Claude",
            "Enter must not come before 100 ms"
        );
        wait_for("Enter", || pty.written() == "Hi Claude\r").await;
    }

    #[tokio::test]
    async fn codex_gets_a_single_enter_and_inputs_are_serialized() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let agent = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                model: "gpt-5.4".into(),
                ..payload()
            })
            .await
            .unwrap();
        manager.send_input(&agent.id, "one");
        manager.send_input(&agent.id, "two");
        let pty = backend.ptys()[0].clone();
        // Codex loses what is typed before its composer is up (its title says so).
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(pty.written(), "");
        pty.emit_data(b"\x1b]0;px1\x07");
        wait_for("both inputs", || pty.written() == "one\rtwo\r").await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(pty.written(), "one\rtwo\r");
    }

    #[tokio::test]
    async fn raw_input_is_written_verbatim() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let agent = manager.create(payload()).await.unwrap();
        assert!(manager.send_raw_input(&agent.id, b"\x1b[A"));
        assert_eq!(backend.ptys()[0].written(), "\u{1b}[A");
        assert!(!manager.send_raw_input("missing", b"x"));
    }

    #[tokio::test]
    async fn claude_name_is_written_as_rename_and_initial_prompt_follows() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let agent = manager
            .create(CreateAgentPayload {
                initial_prompt: "do it".into(),
                ..payload()
            })
            .await
            .unwrap();
        let pty = backend.ptys()[0].clone();
        assert_eq!(pty.written(), "");
        ready(&pty);
        wait_for("/rename", || pty.written().starts_with("/rename EP\r")).await;
        wait_for("initial prompt (3 s after a rename)", || {
            pty.written().contains("do it")
        })
        .await;
        assert!(manager.get(&agent.id).unwrap().initial_prompt.is_empty());
    }

    #[tokio::test]
    async fn rename_writes_slash_rename_for_running_claude() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let agent = manager.create(payload()).await.unwrap();
        let mut rx = manager.subscribe();
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        wait_for("startup /rename", || pty.written() == "/rename EP\r").await;
        assert_eq!(
            manager.rename_agent(&agent.id, "  New name ").unwrap().name,
            "New name"
        );
        wait_for("/rename", || {
            pty.written() == "/rename EP\r/rename New name\r"
        })
        .await;
        assert_eq!(
            manager.rename_agent(&agent.id, "   ").unwrap().name,
            "New name"
        );
        let events = drain(&mut rx);
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Changed)));
        assert!(manager.rename_agent("missing", "x").is_none());
    }

    #[tokio::test]
    async fn output_is_buffered_as_raw_bytes_and_broadcast() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let agent = manager.create(payload()).await.unwrap();
        let mut rx = manager.subscribe();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(b"he");
        pty.emit_data(&[0xC3]); // half of "é": raw bytes are kept as they come
        pty.emit_data(&[0xA9, b'!']);
        wait_for("buffer", || manager.get_buffer(&agent.id).len() == 5).await;
        assert_eq!(manager.get_buffer(&agent.id), "heé!".as_bytes());
        assert_eq!(manager.get_recent_output(&agent.id, 100), "heé!");
        let outputs: Vec<u8> = drain(&mut rx)
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::Output { data, .. } => Some(data.to_vec()),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(outputs, "heé!".as_bytes());
        assert!(manager.get_activity(&agent.id).unwrap().last_output_at > 0);
    }

    #[tokio::test]
    async fn updates_codex_model_from_terminal_output() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                model: "gpt-5.3-codex".into(),
                ..payload()
            })
            .await
            .unwrap();
        let mut rx = manager.subscribe();
        backend.ptys()[0].emit_data(b"Model changed to gpt-5.4 high");
        wait_for("model", || {
            manager.get(&created.id).unwrap().model == "gpt-5.4"
        })
        .await;
        let models: Vec<String> = drain(&mut rx)
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::Status { model, .. } => Some(model),
                _ => None,
            })
            .collect();
        assert!(models.contains(&"gpt-5.4".to_string()));
    }

    #[tokio::test]
    async fn strips_codex_alternate_screen_sequences_even_when_split() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                model: "gpt-5.4".into(),
                ..payload()
            })
            .await
            .unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(b"\x1b[?1049hhello\x1b[?1049l");
        wait_for("hello", || manager.get_buffer(&created.id) == b"hello").await;
        pty.emit_data(b" wor\x1b[?10");
        pty.emit_data(b"47lld");
        wait_for("split", || {
            manager.get_buffer(&created.id) == b"hello world"
        })
        .await;
    }

    #[tokio::test]
    async fn claude_output_keeps_alt_screen_sequences() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager.create(payload()).await.unwrap();
        backend.ptys()[0].emit_data(b"\x1b[?1049hx");
        wait_for("raw", || manager.get_buffer(&created.id) == b"\x1b[?1049hx").await;
    }

    #[tokio::test]
    async fn captures_session_id_from_output_once() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager.create(payload()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(b"Session ID: 5f1c9a2e-77aa-4b1c-9d3e-0123456789ab");
        wait_for("sid", || {
            manager.get(&created.id).unwrap().session_id.is_some()
        })
        .await;
        assert_eq!(
            manager.get(&created.id).unwrap().session_id.as_deref(),
            Some("5f1c9a2e-77aa-4b1c-9d3e-0123456789ab")
        );
        pty.emit_data(b"session id: ffffffff-ffff-4fff-8fff-ffffffffffff");
        pty.emit_data(b"x");
        wait_for("drain", || manager.get_buffer(&created.id).ends_with(b"x")).await;
        assert_eq!(
            manager.get(&created.id).unwrap().session_id.as_deref(),
            Some("5f1c9a2e-77aa-4b1c-9d3e-0123456789ab")
        );
    }

    #[tokio::test]
    async fn codex_uses_resume_on_restart_once_a_session_id_is_known() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                model: "gpt-5.3-codex".into(),
                ..payload()
            })
            .await
            .unwrap();
        manager.set_session_id(&created.id, "codex-session-01");
        manager.restart(&created.id).unwrap();
        assert_eq!(backend.spawn_count(), 2);
        assert_eq!(
            backend.request(1).unwrap().args,
            ["resume", "codex-session-01", "--model", "gpt-5.3-codex"]
        );
    }

    #[tokio::test]
    async fn ignores_stale_exit_callbacks_from_replaced_ptys() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager
            .create(CreateAgentPayload {
                name: String::new(), // no /rename before the message
                ..payload()
            })
            .await
            .unwrap();
        let restarted = manager.restart(&created.id).unwrap();
        assert_eq!(restarted.restart_count, 1);
        assert_eq!(backend.spawn_count(), 2);
        let (first, second) = (backend.ptys()[0].clone(), backend.ptys()[1].clone());
        assert_eq!(
            first.signals(),
            [true],
            "restart force-kills the old process"
        );
        first.emit_exit(137);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(
            manager.get(&created.id).unwrap().status,
            AgentStatus::Running
        );
        ready(&second);
        assert!(manager.send_input(&created.id, "still attached"));
        wait_for("write to new pty", || {
            second.written().starts_with("still attached")
        })
        .await;
        assert_eq!(first.written(), "");
    }

    #[tokio::test]
    async fn force_kill_timeout_does_not_terminate_a_restarted_pty() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager.create(payload()).await.unwrap();
        assert!(manager.kill(&created.id));
        manager.restart(&created.id).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await; // > kill_grace
        let (first, second) = (backend.ptys()[0].clone(), backend.ptys()[1].clone());
        assert_eq!(first.signals(), [false, true]);
        assert_eq!(second.signals(), Vec::<bool>::new());
    }

    #[tokio::test]
    async fn kill_is_graceful_then_forced_after_the_grace_period() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager.create(payload()).await.unwrap();
        assert!(manager.kill(&created.id));
        let pty = backend.ptys()[0].clone();
        assert_eq!(pty.signals(), [false]);
        wait_for("force", || pty.signals() == [false, true]).await;
        assert!(!manager.kill("missing"));
    }

    #[tokio::test]
    async fn explicit_stop_is_idle_even_with_non_zero_exit() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager
            .create(CreateAgentPayload {
                name: "stop-check".into(),
                ..payload()
            })
            .await
            .unwrap();
        let mut rx = manager.subscribe();
        manager.kill(&created.id);
        backend.ptys()[0].emit_exit(1);
        wait_for("idle", || {
            manager.get(&created.id).unwrap().status == AgentStatus::Idle
        })
        .await;
        let seen = statuses(&drain(&mut rx));
        assert_eq!(seen.last(), Some(&AgentStatus::Idle));
        assert!(!seen.contains(&AgentStatus::Errored));
    }

    #[tokio::test]
    async fn exit_zero_is_idle_and_non_zero_is_errored() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let a = manager.create(payload()).await.unwrap();
        let b = manager.create(payload()).await.unwrap();
        backend.ptys()[0].emit_exit(0);
        backend.ptys()[1].emit_exit(3);
        wait_for("a", || {
            manager.get(&a.id).unwrap().status == AgentStatus::Idle
        })
        .await;
        wait_for("b", || {
            manager.get(&b.id).unwrap().status == AgentStatus::Errored
        })
        .await;
        assert_eq!(manager.get_activity(&b.id).unwrap().last_exit_code, Some(3));
        assert_eq!(manager.get(&b.id).unwrap().pid, None);
    }

    #[tokio::test]
    async fn tracks_exit_code_in_activity_and_resets_it_on_restart() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager.create(payload()).await.unwrap();
        assert_eq!(
            manager.get_activity(&created.id),
            Some(AgentActivity {
                last_output_at: 0,
                last_exit_code: None
            })
        );
        assert_eq!(manager.get_activity("missing"), None);
        backend.ptys()[0].emit_data(b"hello");
        wait_for("output", || {
            manager.get_activity(&created.id).unwrap().last_output_at > 0
        })
        .await;
        backend.ptys()[0].emit_exit(3);
        wait_for("exit", || {
            manager.get_activity(&created.id).unwrap().last_exit_code == Some(3)
        })
        .await;
        manager.restart(&created.id);
        assert_eq!(
            manager.get_activity(&created.id),
            Some(AgentActivity {
                last_output_at: 0,
                last_exit_code: None
            })
        );
        assert!(
            manager.get_buffer(&created.id).is_empty(),
            "restart clears the buffer"
        );
    }

    #[tokio::test]
    async fn restart_announces_itself_before_the_new_process_writes() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager.create(payload()).await.unwrap();
        backend.ptys()[0].emit_data(b"old screen");
        wait_for("old output", || {
            manager.get_buffer(&created.id) == b"old screen"
        })
        .await;
        let mut rx = manager.subscribe();
        drain(&mut rx);
        manager.restart(&created.id);
        wait_for("new pty", || backend.ptys().len() == 2).await;
        backend.ptys()[1].emit_data(b"fresh");
        wait_for("new output", || manager.get_buffer(&created.id) == b"fresh").await;
        let events = drain(&mut rx);
        let restarted = events
            .iter()
            .position(
                |e| matches!(e, AgentEvent::Restarted { agent_id } if *agent_id == created.id),
            )
            .expect("a Restarted event");
        let first_output = events
            .iter()
            .position(|e| matches!(e, AgentEvent::Output { .. }))
            .expect("the new output");
        assert!(restarted < first_output, "{events:?}");
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::Restarted { .. }))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn stamps_ended_at_on_exit_and_clears_it_on_respawn() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let created = manager.create(payload()).await.unwrap();
        assert_eq!(created.ended_at, None);
        backend.ptys()[0].emit_exit(0);
        wait_for("ended", || {
            manager.get(&created.id).unwrap().ended_at.is_some()
        })
        .await;
        manager.restart(&created.id);
        assert_eq!(manager.get(&created.id).unwrap().ended_at, None);
    }

    #[tokio::test]
    async fn stamps_ended_at_when_the_pty_fails_to_spawn() {
        let backend = FakePtyBackend::new();
        backend.set_fail(Some("boom"));
        let manager = manager_with(&backend);
        let created = manager
            .create(CreateAgentPayload {
                name: "spawn-fail".into(),
                ..payload()
            })
            .await
            .unwrap();
        assert_eq!(created.status, AgentStatus::Errored);
        assert!(manager.get(&created.id).unwrap().ended_at.is_some());
        assert_eq!(manager.active_count(), 0);
    }

    #[tokio::test]
    async fn hydrated_agents_are_idle_without_a_process_and_start_lazily() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let mut rx = manager.subscribe();
        let n = manager.hydrate_workspace_agents(&[
            persisted("a1", "sess-1", Some("2026-01-02T00:00:00.000Z")),
            persisted("a2", "sess-2", None),
        ]);
        assert_eq!(n, 2);
        assert!(
            drain(&mut rx)
                .iter()
                .any(|e| matches!(e, AgentEvent::Changed))
        );
        assert_eq!(backend.spawn_count(), 0);
        let by_name: HashMap<String, AgentState> = manager
            .list()
            .into_iter()
            .map(|a| (a.name.clone(), a))
            .collect();
        assert_eq!(by_name["name-a1"].status, AgentStatus::Idle);
        assert_eq!(
            by_name["name-a1"].ended_at.as_deref(),
            Some("2026-01-02T00:00:00.000Z")
        );
        assert_eq!(by_name["name-a2"].ended_at, None);

        let exported = manager.export_workspace_agents(false);
        assert_eq!(exported.len(), 2);
        assert_eq!(
            exported[0].ended_at.as_deref(),
            Some("2026-01-02T00:00:00.000Z")
        );
        assert_eq!(exported[1].ended_at, None);

        // First input spawns it, resuming the persisted session.
        assert!(manager.send_input("a1", "wake up"));
        assert_eq!(
            backend.request(0).unwrap().args,
            ["--model", "sonnet", "--resume", "sess-1"]
        );
        assert_eq!(manager.get("a1").unwrap().status, AgentStatus::Running);
    }

    #[tokio::test]
    async fn hydrate_skips_known_sessions_and_dedupes_ids() {
        let manager = manager_with(&FakePtyBackend::new());
        manager.hydrate_workspace_agents(&[persisted("a1", "s1", None)]);
        let n = manager
            .hydrate_workspace_agents(&[persisted("a1", "s1", None), persisted("a1", "s2", None)]);
        assert_eq!(n, 1);
        let ids: Vec<String> = manager.list().into_iter().map(|a| a.config.id).collect();
        assert_eq!(ids, ["a1", "a1-2"]);
    }

    #[tokio::test]
    async fn export_ending_now_stamps_running_agents_only() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        manager.hydrate_workspace_agents(&[persisted(
            "stopped",
            "s",
            Some("2026-01-02T00:00:00.000Z"),
        )]);
        let running = manager.create(payload()).await.unwrap();
        let plain = manager.export_workspace_agents(false);
        assert_eq!(
            plain.iter().find(|a| a.id == running.id).unwrap().ended_at,
            None
        );
        let ending = manager.export_workspace_agents(true);
        assert!(
            ending
                .iter()
                .find(|a| a.id == running.id)
                .unwrap()
                .ended_at
                .is_some()
        );
        assert_eq!(
            ending
                .iter()
                .find(|a| a.id == "stopped")
                .unwrap()
                .ended_at
                .as_deref(),
            Some("2026-01-02T00:00:00.000Z")
        );
    }

    #[tokio::test]
    async fn enforces_the_hard_cap_and_remove_frees_a_slot() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let mut ids = Vec::new();
        for i in 0..MAX_CONCURRENT_AGENTS_HARD_LIMIT {
            let a = manager
                .create(CreateAgentPayload {
                    name: format!("agent-{i}"),
                    ..payload()
                })
                .await
                .unwrap();
            assert_eq!(a.status, AgentStatus::Running);
            ids.push(a.id.clone());
        }
        for _ in 0..20 {
            let err = manager.create(payload()).await.unwrap_err();
            assert_eq!(err.to_string(), "Maximum concurrent agents (30) reached");
            assert_eq!(manager.active_count(), MAX_CONCURRENT_AGENTS_HARD_LIMIT);
        }
        assert_eq!(backend.spawn_count(), MAX_CONCURRENT_AGENTS_HARD_LIMIT);
        assert!(manager.remove(&ids[0]).await);
        assert!(!manager.remove(&ids[0]).await);
        assert_eq!(manager.active_count(), MAX_CONCURRENT_AGENTS_HARD_LIMIT - 1);
        assert_eq!(
            manager.create(payload()).await.unwrap().status,
            AgentStatus::Running
        );
        // the removed agent's process was asked to stop, then forced
        let removed = backend.ptys()[0].clone();
        assert_eq!(removed.signals().first(), Some(&false));
        wait_for("forced", || removed.signals() == [false, true]).await;
    }

    #[tokio::test]
    async fn idle_agents_do_not_auto_start_at_the_cap_and_restart_is_blocked() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        for _ in 0..MAX_CONCURRENT_AGENTS_HARD_LIMIT {
            manager.create(payload()).await.unwrap();
        }
        manager.hydrate_workspace_agents(&[persisted("idle1", "s1", None)]);
        assert!(!manager.send_input("idle1", "start please"));
        assert!(!manager.send_raw_input("idle1", b"x"));
        assert_eq!(backend.spawn_count(), MAX_CONCURRENT_AGENTS_HARD_LIMIT);
        let restarted = manager.restart("idle1").unwrap();
        assert_eq!(restarted.status, AgentStatus::Idle);
        assert_eq!(manager.get("idle1").unwrap().status, AgentStatus::Idle);
        assert_eq!(backend.spawn_count(), MAX_CONCURRENT_AGENTS_HARD_LIMIT);
    }

    #[tokio::test]
    async fn restart_of_a_running_agent_is_allowed_at_the_cap() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let mut first = String::new();
        for i in 0..MAX_CONCURRENT_AGENTS_HARD_LIMIT {
            let a = manager.create(payload()).await.unwrap();
            if i == 0 {
                first = a.id.clone();
            }
        }
        assert!(manager.restart(&first).is_some());
        assert_eq!(backend.spawn_count(), MAX_CONCURRENT_AGENTS_HARD_LIMIT + 1);
        assert!(manager.restart("missing").is_none());
    }

    #[tokio::test]
    async fn a_restart_of_an_idle_session_never_sends_what_the_user_types() {
        for provider in [ProviderId::Claude, ProviderId::Codex, ProviderId::Opencode] {
            let backend = FakePtyBackend::new();
            let manager = manager_with(&backend);
            use_opencode(&manager, "/nonexistent/opencode");
            let mut p = persisted("idle1", "s1", None);
            p.provider = Some(provider);
            manager.hydrate_workspace_agents(&[p]);
            manager.restart("idle1").unwrap();
            let pty = backend.ptys()[0].clone();
            assert!(manager.send_raw_input("idle1", b"a"));
            match provider {
                ProviderId::Opencode => pty.emit_data(b"\x1b]0;OpenCode\x07"),
                _ => ready(&pty),
            }
            pause(500).await;
            assert!(manager.send_raw_input("idle1", b"b"));
            pause(2000).await;
            assert_eq!(pty.written(), "ab", "{provider:?}");
        }
    }

    // ── the user's text ─────────────────────────────────────────────────────

    #[tokio::test]
    async fn a_rename_waits_for_the_users_text_and_messages_do_not() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let pty = ready_agent(&manager, &backend, ProviderId::Claude).await;
        let id = backend_id(&manager);
        manager.send_raw_input(&id, b"hel");
        manager.rename_agent(&id, "A");
        manager.rename_agent(&id, "B");
        pause(800).await;
        assert_eq!(pty.written(), "hel");
        assert!(manager.export_workspace_agents(false)[0].rename_pending);
        manager.send_input(&id, "chat");
        wait_for("rename", || pty.written() == "helchat\r/rename B\r").await;
        wait_for("flag cleared", || {
            !manager.export_workspace_agents(false)[0].rename_pending
        })
        .await;
        pause(800).await;
        assert_eq!(pty.written(), "helchat\r/rename B\r", "once");
    }

    #[tokio::test]
    async fn a_rename_follows_the_users_own_enter() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let pty = ready_agent(&manager, &backend, ProviderId::Claude).await;
        let id = backend_id(&manager);
        manager.send_raw_input(&id, b"hel");
        manager.rename_agent(&id, "A");
        pause(500).await;
        assert_eq!(pty.written(), "hel");
        manager.send_raw_input(&id, b"\r");
        wait_for("rename", || pty.written() == "hel\r/rename A\r").await;
    }

    #[tokio::test]
    async fn the_first_prompt_does_not_wait_for_a_deferred_rename() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        manager.create(named_with_prompt()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        manager.send_raw_input(&backend_id(&manager), b"x");
        ready(&pty);
        // The prompt takes the typed text with it, which frees the box.
        wait_for("prompt, then rename", || {
            pty.written() == "xdo it\r/rename EP\r"
        })
        .await;
    }

    /// A ready Claude agent whose `/rename N` is typed and not yet entered.
    async fn renaming(manager: &AgentManager, backend: &FakePtyBackend) -> (String, FakePty) {
        let pty = ready_agent(manager, backend, ProviderId::Claude).await;
        let id = backend_id(manager);
        manager.rename_agent(&id, "N");
        wait_for("command", || pty.written() == "/rename N").await;
        (id, pty)
    }

    #[tokio::test]
    async fn keys_typed_during_a_rename_follow_it_and_replies_do_not_wait() {
        let backend = FakePtyBackend::new();
        let manager = manager_timed(&backend, |o| {
            o.hold_limit = Duration::from_secs(60);
        });
        let (id, pty) = renaming(&manager, &backend).await;
        assert!(manager.send_raw_input(&id, b"ab"));
        assert!(manager.send_raw_input(&id, b"\x1b[I"));
        assert!(manager.send_raw_input(&id, b"c"));
        assert_eq!(pty.written(), "/rename N\x1b[I");
        input_box(&pty, ProviderId::Claude, "/rename N");
        wait_for("Enter", || enters(&pty) == 1).await;
        input_box(&pty, ProviderId::Claude, "");
        wait_for("keys", || pty.written() == "/rename N\x1b[I\rabc").await;
        pause(500).await;
        assert_eq!(pty.written(), "/rename N\x1b[I\rabc");
    }

    #[tokio::test]
    async fn held_keys_go_out_after_the_limit_and_are_not_entered() {
        let backend = FakePtyBackend::new();
        let manager = manager_timed(&backend, |o| {
            o.hold_limit = Duration::from_millis(300);
        });
        let (id, pty) = renaming(&manager, &backend).await;
        manager.send_raw_input(&id, b"abc");
        wait_for("released", || pty.written() == "/rename Nabc").await;
        input_box(&pty, ProviderId::Claude, "/rename Nabc");
        pause(800).await;
        assert_eq!(
            pty.written(),
            "/rename Nabc",
            "an Enter would send their text"
        );
        assert!(manager.export_workspace_agents(false)[0].rename_pending);
    }

    #[tokio::test]
    async fn held_keys_go_out_when_a_question_comes_up() {
        let backend = FakePtyBackend::new();
        let manager = manager_timed(&backend, |o| {
            o.hold_limit = Duration::from_secs(60);
        });
        create_prompted(&manager, ProviderId::Claude, "EP").await;
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        wait_for("command", || pty.written() == "/rename EP").await;
        manager.send_raw_input(&backend_id(&manager), b"x");
        assert_eq!(pty.written(), "/rename EP");
        pty.emit_data(TRUST);
        wait_for("released", || pty.written() == "/rename EPx").await;
    }

    #[tokio::test]
    async fn nothing_is_typed_once_the_agent_was_asked_to_stop() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let agent = manager.create(named_with_prompt()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(TRUST);
        wait_for("dialog seen", || manager.has_reported_status(&agent.id)).await;
        assert!(manager.kill(&agent.id));
        // The question goes away while the process is still there.
        manager.send_raw_input(&agent.id, b"1");
        pty.emit_data(MAIN_UI);
        pause(3600).await;
        assert_eq!(pty.written(), "1");
    }

    #[tokio::test]
    async fn opencode_gets_no_prompt_before_it_shows_the_chosen_model() {
        let backend = FakePtyBackend::echoing();
        let manager = AgentManager::with_options(ManagerOptions {
            backend: Arc::new(backend.clone()),
            startup: StartupOptions {
                title_timeout: Duration::from_secs(60),
                ..fast_startup()
            },
            ..Default::default()
        });
        let mut p = payload();
        p.provider = ProviderId::Opencode;
        p.model = "mock/m2".into();
        p.initial_prompt = "fix it".into();
        let id = manager.create(p).await.unwrap().id.clone();
        let pty = backend.ptys()[0].clone();
        let needs_you = || {
            let report = manager.live_report(&id).status;
            report.is_some_and(|r| r.status == OverviewStatus::NeedsYou)
        };
        pty.emit_data(b"\x1b]0;OpenCode\x07\x1b[HBuild \xc2\xb7 No provider selected");
        tokio::time::sleep(INITIAL_PROMPT_DELAY + Duration::from_millis(200)).await;
        assert!(!needs_you());
        pty.emit_data(b"\x1b[HBuild \xc2\xb7 Big Pickle OpenCode    ");
        wait_for("needs you", needs_you).await;
        assert_eq!(pty.written(), "", "nobody chose that model");
        pty.emit_data(b"\x1b[HBuild \xc2\xb7 m2 mock                ");
        wait_for("the prompt", || pty.written().ends_with("fix it\r")).await;
        assert!(!needs_you());
    }

    #[tokio::test]
    async fn applies_the_claude_profile_to_claude_agents_only() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let calls: Arc<Mutex<ProfileCalls>> = Arc::default();
        let seen = calls.clone();
        manager.set_claude_profile_resolver(move |dir, sid, explicit| {
            seen.lock().push((
                dir.to_string(),
                sid.map(str::to_string),
                explicit.map(str::to_string),
            ));
            Some("/home/me/.claude-work".into())
        });
        manager.create(payload()).await.unwrap();
        assert_eq!(*calls.lock(), [("/tmp/project".to_string(), None, None)]);
        assert_eq!(
            backend.env_of(0)["CLAUDE_CONFIG_DIR"],
            "/home/me/.claude-work"
        );

        manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                model: "gpt-5.3-codex".into(),
                ..payload()
            })
            .await
            .unwrap();
        assert_eq!(calls.lock().len(), 1, "resolver is not called for codex");
        assert_eq!(
            backend.env_of(1).get("CLAUDE_CONFIG_DIR"),
            std::env::var("CLAUDE_CONFIG_DIR").ok().as_ref()
        );
    }

    #[tokio::test]
    async fn explicit_claude_config_dir_is_passed_to_the_resolver_and_persisted() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let calls: Arc<Mutex<ProfileCalls>> = Arc::default();
        let seen = calls.clone();
        manager.set_claude_profile_resolver(move |dir, sid, explicit| {
            seen.lock().push((
                dir.to_string(),
                sid.map(str::to_string),
                explicit.map(str::to_string),
            ));
            explicit.map(str::to_string)
        });
        let created = manager
            .create(CreateAgentPayload {
                claude_config_dir: Some("/home/me/.claude-alternative".into()),
                ..payload()
            })
            .await
            .unwrap();
        assert_eq!(
            created.claude_config_dir.as_deref(),
            Some("/home/me/.claude-alternative")
        );
        assert_eq!(
            calls.lock()[0].2.as_deref(),
            Some("/home/me/.claude-alternative")
        );
        assert_eq!(
            backend.env_of(0)["CLAUDE_CONFIG_DIR"],
            "/home/me/.claude-alternative"
        );

        // Persisted, and kept after hydrating a fresh manager and restarting.
        let saved = manager.export_workspace_agents(false);
        assert_eq!(
            saved[0].claude_config_dir.as_deref(),
            Some("/home/me/.claude-alternative")
        );
        let backend2 = FakePtyBackend::new();
        let manager2 = manager_with(&backend2);
        manager2.set_claude_profile_resolver(|_, _, explicit| explicit.map(str::to_string));
        manager2.hydrate_workspace_agents(&saved);
        manager2.restart(&saved[0].id).unwrap();
        assert_eq!(
            backend2.env_of(0)["CLAUDE_CONFIG_DIR"],
            "/home/me/.claude-alternative"
        );
    }

    #[test]
    fn old_workspace_entries_and_payloads_load_without_the_field() {
        let a: PersistedWorkspaceAgent = serde_json::from_value(serde_json::json!({
            "id": "a", "name": "n", "projectDir": "/p", "model": "sonnet",
            "yolo": false, "createdAt": "2026-01-01T00:00:00.000Z"
        }))
        .unwrap();
        assert_eq!(a.claude_config_dir, None);
        let p: CreateAgentPayload =
            serde_json::from_value(serde_json::json!({"name": "n"})).unwrap();
        assert_eq!(p.claude_config_dir, None);
        let v = serde_json::to_value(&p).unwrap();
        assert!(v.get("claudeConfigDir").is_none());
    }

    #[tokio::test]
    async fn shell_config_provider_wraps_the_command() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        manager.set_shell_config_provider(|| ShellConfig {
            mode: crate::types::TerminalShellMode::Custom,
            path: "/usr/bin/fish".into(),
            args: "-lc".into(),
        });
        manager.create(payload()).await.unwrap();
        let req = backend.request(0).unwrap();
        assert!(req.cmd == "/usr/bin/fish" || cfg!(windows));
        assert!(req.args.last().unwrap().contains("--model sonnet") || cfg!(windows));
    }

    #[tokio::test]
    async fn resize_is_remembered_for_idle_agents_and_forwarded_to_running_ones() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        manager.hydrate_workspace_agents(&[persisted("idle1", "s1", None)]);
        manager.resize("idle1", 96, 28);
        manager.resize("idle1", 1, 28); // ignored
        assert!(manager.send_input("idle1", "Start"));
        let req = backend.request(0).unwrap();
        assert_eq!(
            (req.cols, req.rows, req.cwd.as_str()),
            (96, 28, "/tmp/project")
        );
        manager.resize("idle1", 100, 40);
        assert_eq!(backend.ptys()[0].resizes(), [(100, 40)]);
    }

    #[tokio::test]
    async fn broadcast_reaches_every_agent_of_the_project() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let a = manager.create(unnamed()).await.unwrap();
        let b = manager.create(unnamed()).await.unwrap();
        let other = manager
            .create(CreateAgentPayload {
                project_dir: "/tmp/other".into(),
                ..unnamed()
            })
            .await
            .unwrap();
        backend.ptys().iter().for_each(ready);
        let mut sent = manager.broadcast("/tmp/project", "hello all");
        sent.sort();
        let mut expected = vec![a.id.clone(), b.id.clone()];
        expected.sort();
        assert_eq!(sent, expected);
        let ptys = backend.ptys();
        wait_for("both", || {
            ptys[0].written().starts_with("hello all") && ptys[1].written().starts_with("hello all")
        })
        .await;
        assert_eq!(ptys[2].written(), "");
        assert_eq!(manager.project_dirs(), ["/tmp/project", "/tmp/other"]);
        let _ = other;
    }

    #[tokio::test]
    async fn toggle_yolo_restarts_with_the_flag() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let a = manager.create(payload()).await.unwrap();
        let state = manager.toggle_yolo(&a.id, true).unwrap();
        assert!(state.yolo);
        assert_eq!(
            backend.request(1).unwrap().args,
            ["--dangerously-skip-permissions", "--model", "sonnet"]
        );
        let all = manager.set_global_yolo(false);
        assert_eq!(all.len(), 1);
        assert_eq!(backend.request(2).unwrap().args, ["--model", "sonnet"]);
    }

    #[tokio::test]
    async fn detects_waiting_once_until_the_next_input() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let a = manager.create(payload()).await.unwrap();
        let mut rx = manager.subscribe();
        manager.poll_activity_at(now_ms() + 60_000);
        assert_eq!(waiting_count(&mut rx), 0, "no output yet");

        backend.ptys()[0].emit_data(b"done.");
        wait_for("output", || {
            manager.get_activity(&a.id).unwrap().last_output_at > 0
        })
        .await;
        manager.poll_activity_at(now_ms() + 1_000);
        assert_eq!(waiting_count(&mut rx), 0, "under 5 s");
        manager.poll_activity_at(now_ms() + 6_000);
        manager.poll_activity_at(now_ms() + 7_000);
        let waiting: Vec<_> = drain(&mut rx)
            .into_iter()
            .filter(|e| matches!(e, AgentEvent::Waiting { .. }))
            .collect();
        assert_eq!(waiting.len(), 1);

        manager.send_input(&a.id, "next");
        manager.poll_activity_at(now_ms() + 6_000);
        assert_eq!(
            drain(&mut rx)
                .iter()
                .filter(|e| matches!(e, AgentEvent::Waiting { .. }))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn set_model_and_kill_all() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let a = manager.create(payload()).await.unwrap();
        assert_eq!(manager.set_model(&a.id, " opus ").unwrap().model, "opus");
        assert_eq!(manager.set_model(&a.id, " ").unwrap().model, "opus");
        manager.kill_all();
        assert_eq!(backend.ptys()[0].signals(), [false]);
        backend.ptys()[0].emit_exit(0);
        assert!(manager.wait_all_stopped(Duration::from_secs(2)).await);
        assert_eq!(manager.get(&a.id).unwrap().status, AgentStatus::Idle);
    }

    #[test]
    fn generate_name_matches_hydra() {
        assert_eq!(
            AgentManager::generate_name("  fix   the\nlogin bug ", "/p/api"),
            "fix the login bug"
        );
        assert_eq!(
            AgentManager::generate_name("<ide_opened_file>x</ide_opened_file> hi", "/p"),
            "x</ide_opened_file> hi"
        );
        let long = "a".repeat(60);
        assert_eq!(
            AgentManager::generate_name(&long, "/p"),
            format!("{}...", "a".repeat(44))
        );
        let fallback = AgentManager::generate_name("   ", "/work/api");
        assert!(
            fallback.starts_with("api ") && fallback.len() == "api ".len() + 6,
            "{fallback}"
        );
        assert!(AgentManager::generate_name("", "/").starts_with("Agent "));
    }

    struct FixedLocator(&'static str);
    impl SessionLocator for FixedLocator {
        fn locate(&self, query: &SessionQuery) -> Option<String> {
            assert!(query.used_session_ids.is_empty());
            Some(self.0.to_string())
        }
    }

    #[tokio::test]
    async fn session_locator_hook_runs_when_the_process_exits() {
        let backend = FakePtyBackend::new();
        let manager = AgentManager::with_options(ManagerOptions {
            backend: Arc::new(backend.clone()),
            locator: Arc::new(FixedLocator("found-session-1")),
            ..Default::default()
        });
        let a = manager.create(payload()).await.unwrap();
        backend.ptys()[0].emit_exit(0);
        wait_for("sid", || {
            manager.get(&a.id).unwrap().session_id.as_deref() == Some("found-session-1")
        })
        .await;
    }

    // ── session discovery ───────────────────────────────────────────────────

    /// `(force_refresh, prompt hint, ids owned by other agents)` of one `locate` call.
    type LocateCall = (bool, Option<String>, Vec<String>);

    struct ScriptedLocator {
        calls: Mutex<Vec<LocateCall>>,
        answer_on_call: usize,
        id: &'static str,
    }
    impl ScriptedLocator {
        fn new(answer_on_call: usize, id: &'static str) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::default(),
                answer_on_call,
                id,
            })
        }
        fn call_count(&self) -> usize {
            self.calls.lock().len()
        }
    }
    impl SessionLocator for Arc<ScriptedLocator> {
        fn locate(&self, q: &SessionQuery) -> Option<String> {
            let mut calls = self.calls.lock();
            calls.push((
                q.force_refresh,
                q.latest_user_prompt.clone(),
                q.used_session_ids.clone(),
            ));
            (calls.len() >= self.answer_on_call).then(|| self.id.to_string())
        }
    }

    fn discovering(backend: &FakePtyBackend, locator: Arc<ScriptedLocator>) -> AgentManager {
        AgentManager::with_options(ManagerOptions {
            backend: Arc::new(backend.clone()),
            locator: Arc::new(locator),
            kill_grace: Duration::from_millis(80),
            startup: fast_startup(),
            discovery: DiscoverySchedule {
                initial: Duration::from_millis(15),
                max: Duration::from_millis(40),
                factor: 2.0,
            },
            ..Default::default()
        })
    }

    #[test]
    fn discovery_backoff_is_hydras_schedule() {
        let d = DiscoverySchedule::default();
        let secs = |n| d.delay(n).as_secs_f64();
        assert_eq!(secs(0), 2.5);
        assert_eq!(secs(1), 4.0);
        assert!((secs(2) - 6.4).abs() < 1e-9);
        assert!((secs(3) - 10.24).abs() < 1e-9);
        assert_eq!(secs(7), 30.0);
        assert_eq!(secs(500), 30.0);
    }

    #[tokio::test]
    async fn discovery_polls_after_spawn_until_the_locator_finds_the_session() {
        let backend = FakePtyBackend::new();
        let locator = ScriptedLocator::new(3, "found-by-discovery");
        let manager = discovering(&backend, locator.clone());
        let agent = manager
            .create(CreateAgentPayload {
                initial_prompt: "fix the bug".into(),
                ..payload()
            })
            .await
            .unwrap();
        wait_for("session id", || {
            manager.get(&agent.id).unwrap().session_id.as_deref() == Some("found-by-discovery")
        })
        .await;
        assert_eq!(locator.call_count(), 3);
        {
            let calls = locator.calls.lock();
            assert!(calls[0].0, "the first probe forces a rescan");
            assert!(!calls[1].0);
            assert_eq!(calls[0].1.as_deref(), Some("fix the bug"), "prompt hint");
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(locator.call_count(), 3, "stops once settled");
    }

    #[tokio::test]
    async fn discovery_hands_the_locator_the_ids_of_other_agents() {
        let backend = FakePtyBackend::new();
        let locator = ScriptedLocator::new(1_000_000, "never");
        let manager = discovering(&backend, locator.clone());
        let other = manager.create(payload()).await.unwrap();
        manager.set_session_id(&other.id, "owned-elsewhere");
        let second = manager.create(payload()).await.unwrap();
        wait_for("second probe", || {
            locator
                .calls
                .lock()
                .iter()
                .any(|c| c.2 == ["owned-elsewhere"])
        })
        .await;
        assert!(manager.get(&second.id).unwrap().session_id.is_none());
    }

    #[tokio::test]
    async fn discovery_stops_when_the_process_exits_and_probes_once_more() {
        let backend = FakePtyBackend::new();
        let locator = ScriptedLocator::new(1_000_000, "never");
        let manager = discovering(&backend, locator.clone());
        let a = manager.create(payload()).await.unwrap();
        wait_for("a few probes", || locator.call_count() >= 2).await;
        backend.ptys()[0].emit_exit(0);
        wait_status_idle(&manager, &a.id).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let after_exit = locator.call_count();
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            locator.call_count(),
            after_exit,
            "no polling without a process"
        );
        assert!(
            locator.calls.lock().last().is_some_and(|c| c.0),
            "exit probe rescans"
        );
    }

    async fn wait_status_idle(manager: &AgentManager, id: &str) {
        wait_for("idle", || {
            manager.get(id).unwrap().status == AgentStatus::Idle
        })
        .await;
    }

    #[tokio::test]
    async fn no_discovery_for_a_resumed_claude_session_but_codex_keeps_checking() {
        let backend = FakePtyBackend::new();
        let locator = ScriptedLocator::new(1, "codex-new-rollout");
        let manager = discovering(&backend, locator.clone());
        manager
            .create(CreateAgentPayload {
                resume_session_id: Some("known".into()),
                ..payload()
            })
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(locator.call_count(), 0, "a Claude session id is final");

        let codex = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                resume_session_id: Some("old-rollout".into()),
                ..payload()
            })
            .await
            .unwrap();
        wait_for("codex switches", || {
            manager.get(&codex.id).unwrap().session_id.as_deref() == Some("codex-new-rollout")
        })
        .await;
    }

    #[tokio::test]
    async fn output_regex_wins_and_ends_discovery() {
        let backend = FakePtyBackend::new();
        let locator = ScriptedLocator::new(1_000_000, "never");
        let manager = discovering(&backend, locator.clone());
        let a = manager.create(payload()).await.unwrap();
        backend.ptys()[0]
            .emit_data(b"\x1b[1mSession ID:\x1b[0m 5f1c9a2e-77aa-4b1c-9d3e-0123456789ab");
        wait_for("sid from output", || {
            manager.get(&a.id).unwrap().session_id.is_some()
        })
        .await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        let n = locator.call_count();
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(locator.call_count(), n);
        // Loose words are not ids.
        let b = manager.create(payload()).await.unwrap();
        backend.ptys()[1].emit_data(b"session management is on; session: abcdefgh");
        backend.ptys()[1].emit_data(b"x");
        wait_for("drain", || manager.get_buffer(&b.id).ends_with(b"x")).await;
        assert!(manager.get(&b.id).unwrap().session_id.is_none());
    }

    // ── import ──────────────────────────────────────────────────────────────

    fn catalog_session(id: &str, project: &str, prompt: &str) -> SessionSummary {
        SessionSummary {
            session_id: id.into(),
            project_path: project.into(),
            first_prompt: prompt.into(),
            created_at: "2026-01-01T10:00:00.000Z".into(),
            modified_at: "2026-01-02T10:00:00.000Z".into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn imported_sessions_are_idle_agents_that_resume_on_first_input() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let sessions = vec![
            catalog_session(
                "abcdef12-0000-0000-0000-000000000001",
                "/work/api",
                "Fix the login bug",
            ),
            catalog_session("abcdef12-0000-0000-0000-000000000002", "/work/web", ""),
            catalog_session("abcdef12-0000-0000-0000-000000000001", "/work/api", "dup"),
            catalog_session("", "/work/x", "no id"),
            catalog_session("zzz", "", "no project"),
        ];
        let mut rx = manager.subscribe();
        assert_eq!(
            manager.import_sessions(&sessions, "sonnet", ProviderId::Claude),
            2
        );
        assert!(
            drain(&mut rx)
                .iter()
                .any(|e| matches!(e, AgentEvent::Changed))
        );
        assert_eq!(backend.spawn_count(), 0, "imported agents have no process");
        let agents = manager.list();
        assert_eq!(agents.len(), 2);
        assert_eq!(agents[0].id, "sess-abcdef12");
        assert_eq!(agents[1].id, "sess-abcdef12-2");
        assert_eq!(agents[0].name, "Fix the login bug");
        assert!(agents[1].name.starts_with("web "), "{}", agents[1].name);
        assert!(
            agents
                .iter()
                .all(|a| a.status == AgentStatus::Idle && a.pid.is_none())
        );
        assert_eq!(agents[0].project_dir, "/work/api");
        assert_eq!(agents[0].model, "sonnet");
        assert_eq!(agents[0].created_at, "2026-01-01T10:00:00.000Z");
        assert_eq!(agents[0].last_activity_at, "2026-01-02T10:00:00.000Z");
        assert_eq!(
            agents[0].ended_at.as_deref(),
            Some("2026-01-02T10:00:00.000Z")
        );
        assert!(
            manager.export_workspace_agents(false).is_empty(),
            "not persisted"
        );
        // Importing again adds nothing.
        assert_eq!(
            manager.import_sessions(&sessions, "sonnet", ProviderId::Claude),
            0
        );

        // First input resumes the session.
        assert!(manager.send_input("sess-abcdef12", "continue"));
        let args = backend.request(0).unwrap().args;
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--resume" && w[1] == "abcdef12-0000-0000-0000-000000000001"),
            "{args:?}"
        );
    }

    #[tokio::test]
    async fn imported_codex_sessions_keep_their_provider_and_never_probe() {
        let backend = FakePtyBackend::new();
        let locator = ScriptedLocator::new(1, "x");
        let manager = discovering(&backend, locator.clone());
        manager.import_sessions(
            &[catalog_session("c1", "/w", "p")],
            "gpt-5.4",
            ProviderId::Codex,
        );
        assert!(manager.send_input("sess-c1", "go"));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(manager.get("sess-c1").unwrap().provider, ProviderId::Codex);
        assert_eq!(locator.call_count(), 0, "imported agents do not discover");
    }

    #[tokio::test]
    async fn resuming_a_session_replaces_its_idle_imported_agent() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        manager.import_sessions(
            &[
                catalog_session("s-1", "/tmp/project", "p"),
                catalog_session("s-2", "/tmp/project", "q"),
            ],
            "sonnet",
            ProviderId::Claude,
        );
        let created = manager
            .create(CreateAgentPayload {
                resume_session_id: Some("s-1".into()),
                ..payload()
            })
            .await
            .unwrap();
        let ids: Vec<String> = manager.list().into_iter().map(|a| a.id.clone()).collect();
        assert_eq!(ids, ["sess-s-2".to_string(), created.id.clone()]);
        assert_eq!(created.session_id.as_deref(), Some("s-1"));
    }

    // ── trust prompt ────────────────────────────────────────────────────────

    const TRUST: &[u8] = b"\x1b[1m Do you trust the files in this folder?\x1b[0m\r\n \x1b[36m\xe2\x9d\xaf 1. Yes, I trust this folder\x1b[0m\r\n   2. No, exit\r\n";
    const MAIN_UI: &[u8] = b"\x1b]0;project\x07\x1b[2J\x1b[H Welcome to Claude Code!\r\n\xe2\x94\x80\xe2\x94\x80\r\n > Try \"how does this project work?\"\r\n ? for shortcuts";

    fn named_with_prompt() -> CreateAgentPayload {
        CreateAgentPayload {
            initial_prompt: "do it".into(),
            ..payload()
        }
    }

    #[tokio::test]
    async fn startup_input_is_held_while_the_trust_prompt_is_unanswered() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let agent = manager.create(named_with_prompt()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(TRUST);
        // Well past /rename (1.5 s) and the initial prompt (3 s): still nothing was typed.
        tokio::time::sleep(Duration::from_millis(3600)).await;
        assert_eq!(pty.written(), "", "Enter would have pressed 'No, exit'");
        assert_eq!(manager.get(&agent.id).unwrap().status, AgentStatus::Running);

        // Navigating does not release it.
        assert!(manager.send_raw_input(&agent.id, b"\x1b[B"));
        pty.emit_data(TRUST);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(pty.written(), "\x1b[B");

        // The user answers; Claude draws its UI: the held input follows.
        assert!(manager.send_raw_input(&agent.id, b"\x1b[A"));
        pty.emit_data(TRUST);
        assert!(manager.send_raw_input(&agent.id, b"\r"));
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(pty.written(), "\x1b[B\x1b[A\r", "nothing before new output");
        pty.emit_data(MAIN_UI);
        wait_for("/rename after the answer", || {
            pty.written().contains("/rename EP\r")
        })
        .await;
        wait_for("initial prompt", || pty.written().contains("do it\r")).await;
        let written = pty.written();
        assert!(
            written.find("/rename EP").unwrap() < written.find("do it").unwrap(),
            "{written:?}"
        );
        assert!(manager.get(&agent.id).unwrap().initial_prompt.is_empty());
    }

    #[tokio::test]
    async fn startup_input_flows_normally_when_there_is_no_trust_prompt() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        manager.create(named_with_prompt()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(MAIN_UI);
        wait_for("/rename", || pty.written().starts_with("/rename EP\r")).await;
        wait_for("prompt", || pty.written().contains("do it")).await;
    }

    #[tokio::test]
    async fn an_unanswered_trust_prompt_drops_the_startup_input_after_the_timeout() {
        let backend = FakePtyBackend::new();
        let manager = AgentManager::with_options(ManagerOptions {
            backend: Arc::new(backend.clone()),
            startup: StartupOptions {
                trust_timeout: Duration::from_millis(1800),
                ..fast_startup()
            },
            ..Default::default()
        });
        manager.create(named_with_prompt()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(TRUST);
        tokio::time::sleep(Duration::from_millis(2500)).await;
        // Even an answer now does not bring the dropped input back.
        pty.emit_data(MAIN_UI);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(pty.written(), "");
    }

    #[tokio::test]
    async fn nothing_is_written_when_the_process_exits_at_the_trust_prompt() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let agent = manager.create(named_with_prompt()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(TRUST);
        pty.emit_exit(1);
        wait_for("errored", || {
            manager.get(&agent.id).unwrap().status == AgentStatus::Errored
        })
        .await;
        tokio::time::sleep(Duration::from_millis(3300)).await;
        assert_eq!(pty.written(), "");
    }

    #[tokio::test]
    async fn rename_while_the_trust_prompt_is_up_is_deferred() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let agent = manager
            .create(CreateAgentPayload {
                name: String::new(),
                ..payload()
            })
            .await
            .unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(TRUST);
        wait_for("prompt buffered", || {
            !manager.get_buffer(&agent.id).is_empty()
        })
        .await;
        manager.rename_agent(&agent.id, "New name");
        tokio::time::sleep(Duration::from_millis(1800)).await;
        assert_eq!(pty.written(), "");
        assert_eq!(manager.get(&agent.id).unwrap().name, "New name");
        manager.send_raw_input(&agent.id, b"1");
        pty.emit_data(MAIN_UI);
        wait_for("deferred rename", || {
            pty.written().ends_with("/rename New name\r")
        })
        .await;
    }

    #[tokio::test]
    async fn the_first_prompt_keeps_its_distance_from_rename_after_a_long_hold() {
        let backend = FakePtyBackend::echoing();
        let manager = AgentManager::with_options(ManagerOptions {
            backend: Arc::new(backend.clone()),
            startup: StartupOptions {
                rename_gap: Duration::from_millis(600),
                ..fast_startup()
            },
            ..Default::default()
        });
        let agent = manager.create(named_with_prompt()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(TRUST);
        // Both steps are due when the dialog is answered.
        tokio::time::sleep(INITIAL_PROMPT_DELAY_AFTER_RENAME + Duration::from_millis(200)).await;
        manager.send_raw_input(&agent.id, b"\r");
        pty.emit_data(MAIN_UI);
        wait_for("/rename", || pty.written().contains("/rename EP\r")).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(pty.written(), "\r/rename EP\r");
        wait_for("prompt", || pty.written().contains("do it\r")).await;
    }

    #[tokio::test]
    async fn a_chat_message_at_a_dialog_neither_answers_it_nor_is_lost() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let agent = manager.create(named_with_prompt()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(TRUST);
        wait_for("dialog seen", || manager.has_reported_status(&agent.id)).await;
        let report = manager.live_report(&agent.id).status.unwrap();
        assert_eq!(report.status, OverviewStatus::NeedsYou);
        assert_eq!(report.waiting_text.as_deref(), Some("Trust this folder?"));
        assert!(manager.send_input(&agent.id, "chat"));
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(pty.written(), "");
        manager.send_raw_input(&agent.id, b"\r");
        pty.emit_data(MAIN_UI);
        wait_for("message", || pty.written().contains("chat\r")).await;
        let written = pty.written();
        let at = |s: &str| written.find(s).unwrap();
        assert!(at("/rename EP") < at("do it") && at("do it") < at("chat"));
    }

    /// Codex's clock keeps drawing during the setup and its title is set already: only the screen
    /// tells when it is over.
    #[tokio::test]
    async fn the_first_prompt_waits_until_codexs_sandbox_is_set_up() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let agent = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                ..named_with_prompt()
            })
            .await
            .unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(b"\x1b]0;px1\x07\x1b[2J\x1b[1;1HSet up default sandbox (requires Administrator permissions)");
        wait_for("dialog seen", || manager.has_reported_status(&agent.id)).await;
        manager.send_raw_input(&agent.id, b"\r");
        pty.emit_data(b"\x1b[2J\x1b[1;1HSetting up sandbox... (0s)\x1b[2;1HInput disabled until setup completes.");
        for n in 0..60 {
            pty.emit_data(format!("\x1b[1;24H{}s)\x1b]0;px{n}\x07", n + 10).as_bytes());
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert_eq!(pty.written(), "\r");
        let report = manager.live_report(&agent.id).status.unwrap();
        assert_eq!(report.status, OverviewStatus::Working);
        pty.emit_data(b"\x1b[1;1H\x1b[2K\x1b[2;1H\x1b[2KAsk Codex");
        wait_for("prompt", || pty.written().contains("do it")).await;
    }

    #[tokio::test]
    async fn a_chat_message_is_dropped_when_the_dialog_is_never_answered() {
        let backend = FakePtyBackend::new();
        let manager = AgentManager::with_options(ManagerOptions {
            backend: Arc::new(backend.clone()),
            startup: StartupOptions {
                trust_timeout: Duration::from_millis(400),
                ..fast_startup()
            },
            ..Default::default()
        });
        let agent = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                ..payload()
            })
            .await
            .unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(b"Set up default sandbox (requires Administrator permissions)");
        wait_for("dialog seen", || manager.has_reported_status(&agent.id)).await;
        assert!(manager.send_input(&agent.id, "chat"));
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert_eq!(pty.written(), "");
    }

    // ── readiness and submitting ────────────────────────────────────────────

    const SANDBOX: &[u8] = b"\x1b[2J\x1b[HSet up the Codex agent sandbox.\r\n> 1. Set up default sandbox (requires Administrator permissions)\r\n  2. Use non-admin sandbox\r\n  3. Quit\r\n";
    const CODEX_LOADING: &[u8] = b"\x1b[2J\x1b[H>_ OpenAI Codex (v0.180.0)\r\n   model:     loading   /model to change\r\n   directory: /tmp/project\r\n\r\n> Ask Codex to do anything\r\n";
    const CODEX_READY: &[u8] = b"\x1b[2J\x1b[H>_ OpenAI Codex (v0.180.0)\r\n   model:     gpt-5.4   /model to change\r\n   directory: /tmp/project\r\n\r\n> Ask Codex to do anything\r\n";

    const CODEX_READY_BOX: &[u8] = b"\x1b[19;1H\x1b[2K> Ask Codex to do anything";

    /// Fast timing, with these changes.
    fn manager_timed(
        backend: &FakePtyBackend,
        change: impl FnOnce(&mut StartupOptions),
    ) -> AgentManager {
        let mut startup = fast_startup();
        change(&mut startup);
        AgentManager::with_options(ManagerOptions {
            backend: Arc::new(backend.clone()),
            startup,
            ..Default::default()
        })
    }

    async fn create_prompted(
        manager: &AgentManager,
        provider: ProviderId,
        name: &str,
    ) -> AgentState {
        manager
            .create(CreateAgentPayload {
                provider,
                name: name.into(),
                ..named_with_prompt()
            })
            .await
            .unwrap()
    }

    /// The CLI shows what was typed in its input box.
    fn echo(pty: &FakePty, text: &str) {
        pty.emit_data(format!("\x1b[20;1H\x1b[2K> {text}").as_bytes());
    }

    async fn pause(ms: u64) {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }

    #[tokio::test]
    async fn a_slow_codex_gets_nothing_while_loading_nor_before_its_sandbox_question() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_timed(&backend, |o| {
            o.title_settle = Duration::from_millis(3000);
        });
        let agent = create_prompted(&manager, ProviderId::Codex, "").await;
        let pty = backend.ptys()[0].clone();
        pty.emit_data(CODEX_LOADING);
        // Well past the first prompt's delay and the title timeout.
        tokio::time::sleep(INITIAL_PROMPT_DELAY + Duration::from_millis(900)).await;
        assert_eq!(pty.written(), "");
        ready(&pty);
        pause(500).await;
        pty.emit_data(SANDBOX);
        wait_for("dialog seen", || manager.has_reported_status(&agent.id)).await;
        pause(4000).await;
        assert_eq!(pty.written(), "", "Enter would have set up the sandbox");
        manager.send_raw_input(&agent.id, b"2");
        pty.emit_data(CODEX_READY);
        wait_for("prompt", || pty.written() == "2do it\r").await;
    }

    #[tokio::test]
    async fn a_question_between_the_text_and_its_enter_holds_the_enter() {
        for text_survives in [true, false] {
            let backend = FakePtyBackend::new();
            let manager = manager_with(&backend);
            let agent = create_prompted(&manager, ProviderId::Codex, "").await;
            let pty = backend.ptys()[0].clone();
            ready(&pty);
            pty.emit_data(CODEX_READY);
            wait_for("text", || pty.written() == "do it").await;
            pty.emit_data(SANDBOX);
            wait_for("dialog seen", || manager.has_reported_status(&agent.id)).await;
            pause(600).await;
            assert_eq!(pty.written(), "do it", "no Enter at a question");
            manager.send_raw_input(&agent.id, b"2");
            pty.emit_data(CODEX_READY);
            if text_survives {
                echo(&pty, "do it");
                wait_for("Enter", || pty.written() == "do it2\r").await;
            } else {
                wait_for("typed again", || pty.written() == "do it2do it").await;
                echo(&pty, "do it");
                wait_for("Enter", || pty.written() == "do it2do it\r").await;
            }
            let written = pty.written();
            pause(400).await;
            assert_eq!(pty.written(), written, "submitted once");
        }
    }

    #[tokio::test]
    async fn without_a_title_a_ready_screen_gets_claude_the_prompt() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        create_prompted(&manager, ProviderId::Claude, "").await;
        let pty = backend.ptys()[0].clone();
        // Nothing visible: never ready, however long it takes.
        pty.emit_data(b"\x1b[?2004l\x1b[2J");
        tokio::time::sleep(INITIAL_PROMPT_DELAY + Duration::from_millis(900)).await;
        assert_eq!(pty.written(), "");
        pty.emit_data(
            b"Welcome to Claude Code!\r\n\xe2\x94\x80\xe2\x94\x80\r\n > Try \"how does this project work?\"\r\n ? for shortcuts",
        );
        wait_for("prompt", || pty.written() == "do it\r").await;
    }

    fn asks_for_enter(manager: &AgentManager, id: &str) -> bool {
        manager.live_report(id).status.is_some_and(|s| {
            s.status == OverviewStatus::NeedsYou
                && s.waiting_text
                    .is_some_and(|t| t.starts_with("Codex is starting slowly"))
        })
    }

    /// Loading goes away long before Codex is ready, its title comes much later and the sandbox
    /// question after that.
    #[tokio::test]
    async fn a_very_slow_codex_gets_nothing_before_its_title_and_question() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_timed(&backend, |o| {
            o.untitled_notice = Duration::from_millis(2500);
            o.title_settle = Duration::from_millis(3000);
        });
        let mut events = manager.subscribe();
        let agent = create_prompted(&manager, ProviderId::Codex, "").await;
        let pty = backend.ptys()[0].clone();
        pty.emit_data(CODEX_LOADING);
        pause(300).await;
        pty.emit_data(CODEX_READY);
        wait_for("notice", || asks_for_enter(&manager, &agent.id)).await;
        assert!(manager.has_reported_status(&agent.id));
        assert!(
            drain(&mut events)
                .iter()
                .any(|e| matches!(e, AgentEvent::Reported { .. }))
        );
        pause(500).await;
        assert_eq!(pty.written(), "");
        ready(&pty);
        pause(500).await;
        assert!(!asks_for_enter(&manager, &agent.id));
        pty.emit_data(SANDBOX);
        wait_for("dialog seen", || manager.has_reported_status(&agent.id)).await;
        pause(4000).await;
        assert_eq!(pty.written(), "", "Enter would have set up the sandbox");
        manager.send_raw_input(&agent.id, b"2");
        pty.emit_data(CODEX_READY);
        wait_for("prompt", || pty.written() == "2do it\r").await;
    }

    #[tokio::test]
    async fn an_enter_says_that_a_codex_without_a_title_is_ready() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_timed(&backend, |o| {
            o.untitled_notice = Duration::from_millis(3000);
        });
        let agent = create_prompted(&manager, ProviderId::Codex, "").await;
        let pty = backend.ptys()[0].clone();
        pty.emit_data(CODEX_READY);
        wait_for("screen", || !manager.get_buffer(&agent.id).is_empty()).await;
        // Too early: it says nothing.
        manager.send_raw_input(&agent.id, b"\r");
        wait_for("notice", || asks_for_enter(&manager, &agent.id)).await;
        pause(500).await;
        assert_eq!(pty.written(), "\r");
        manager.send_raw_input(&agent.id, b"\r");
        assert!(!asks_for_enter(&manager, &agent.id));
        wait_for("prompt", || pty.written() == "\r\rdo it\r").await;
    }

    // ── a text that stays in the input box ──────────────────────────────────

    fn asks_to_press_enter(manager: &AgentManager, id: &str) -> bool {
        manager.live_report(id).status.is_some_and(|s| {
            s.waiting_text
                .is_some_and(|t| t.starts_with("Press Enter in the terminal"))
        })
    }

    fn backend_id(manager: &AgentManager) -> String {
        manager.list()[0].id.clone()
    }

    fn enters(pty: &FakePty) -> usize {
        pty.written().matches('\r').count()
    }

    /// Claude's or Codex's input box holds `text` (empty: nothing), with an empty line under it
    /// when an Enter was taken as a line break.
    fn input_box(pty: &FakePty, provider: ProviderId, text: &str) {
        let marker = if provider == ProviderId::Codex {
            "\u{203a}"
        } else {
            "\u{276f}"
        };
        pty.emit_data(format!("\x1b[20;1H\x1b[2K{marker} {text}\r\n\x1b[2K  ").as_bytes());
    }

    async fn ready_agent(
        manager: &AgentManager,
        backend: &FakePtyBackend,
        p: ProviderId,
    ) -> FakePty {
        manager
            .create(CreateAgentPayload {
                provider: p,
                ..unnamed()
            })
            .await
            .unwrap();
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        pty
    }

    #[tokio::test]
    async fn an_ignored_enter_is_pressed_again_and_an_accepted_one_is_not() {
        for provider in [ProviderId::Claude, ProviderId::Codex] {
            for ignored in [true, false] {
                let backend = FakePtyBackend::new();
                let manager = manager_timed(&backend, |o| {
                    // The first look again; the next is far off.
                    o.claude_recheck = Duration::from_secs(2);
                    o.enter_check = if provider == ProviderId::Claude {
                        Duration::from_secs(10)
                    } else {
                        Duration::from_secs(2)
                    };
                });
                let pty = ready_agent(&manager, &backend, provider).await;
                manager.send_input(&backend_id(&manager), "do it");
                wait_for("text", || pty.written() == "do it").await;
                input_box(&pty, provider, "do it");
                wait_for("Enter", || enters(&pty) == 1).await;
                if ignored {
                    wait_for("Enter again", || enters(&pty) == 2).await;
                }
                input_box(&pty, provider, "");
                pause(2500).await;
                let again = if ignored { "\r" } else { "" };
                assert_eq!(pty.written(), format!("do it\r{again}"), "{provider:?}");
            }
        }
    }

    #[tokio::test]
    async fn enter_is_pressed_at_most_five_more_times_and_only_for_a_text_seen_in_the_box() {
        for seen in [true, false] {
            let backend = FakePtyBackend::new();
            let manager = manager_timed(&backend, |o| {
                o.claude_recheck = Duration::from_millis(50);
                o.enter_check = Duration::from_millis(50);
            });
            let pty = ready_agent(&manager, &backend, ProviderId::Claude).await;
            manager.send_input(&backend_id(&manager), "do it");
            wait_for("text", || pty.written() == "do it").await;
            if seen {
                input_box(&pty, ProviderId::Claude, "do it");
            } else {
                pty.emit_data(b"\x1b[5;1Hdo it");
            }
            let expected = if seen { 6 } else { 1 };
            wait_for("Enters", || enters(&pty) == expected).await;
            pause(600).await;
            assert_eq!(enters(&pty), expected);
        }
    }

    #[tokio::test]
    async fn a_text_that_shows_after_a_long_time_gets_exactly_one_enter() {
        let backend = FakePtyBackend::new();
        let manager = manager_timed(&backend, |o| o.echo_notice = Duration::from_millis(100));
        let mut events = manager.subscribe();
        let pty = ready_agent(&manager, &backend, ProviderId::Claude).await;
        let id = backend_id(&manager);
        manager.send_input(&id, "do it");
        manager.send_input(&id, "next");
        wait_for("notice", || asks_to_press_enter(&manager, &id)).await;
        assert!(manager.has_reported_status(&id));
        assert!(
            drain(&mut events)
                .iter()
                .any(|e| matches!(e, AgentEvent::Reported { .. }))
        );
        pause(600).await;
        assert_eq!(pty.written(), "do it", "never an Enter for unseen text");
        input_box(&pty, ProviderId::Claude, "do it");
        wait_for("Enter", || enters(&pty) == 1).await;
        input_box(&pty, ProviderId::Claude, "");
        wait_for("next", || pty.written() == "do it\rnext").await;
        assert!(
            drain(&mut events)
                .iter()
                .any(|e| matches!(e, AgentEvent::Reported { .. }))
        );
    }

    #[tokio::test]
    async fn the_users_own_enter_during_the_notice_submits_the_text() {
        let backend = FakePtyBackend::new();
        let manager = manager_timed(&backend, |o| o.echo_notice = Duration::from_millis(100));
        let pty = ready_agent(&manager, &backend, ProviderId::Claude).await;
        let id = backend_id(&manager);
        manager.send_input(&id, "do it");
        manager.send_input(&id, "next");
        wait_for("notice", || asks_to_press_enter(&manager, &id)).await;
        // Replies of the terminal are no Enter.
        manager.send_raw_input(&id, b"\x1b[I");
        assert!(asks_to_press_enter(&manager, &id));
        manager.send_raw_input(&id, b"\r");
        assert!(!asks_to_press_enter(&manager, &id));
        wait_for("next", || pty.written() == "do it\x1b[I\rnext").await;
        input_box(&pty, ProviderId::Claude, "next");
        wait_for("Enter", || pty.written() == "do it\x1b[I\rnext\r").await;
    }

    #[tokio::test]
    async fn a_question_that_comes_long_after_the_text_gets_no_enter() {
        let codex_asks: &[u8] = b"\x1b]0;[ ! ] Action Required | p\x07";
        for (provider, question) in [(ProviderId::Claude, TRUST), (ProviderId::Codex, codex_asks)] {
            let backend = FakePtyBackend::new();
            let manager = manager_timed(&backend, |o| o.echo_notice = Duration::from_millis(100));
            let agent = create_prompted(&manager, provider, "").await;
            let pty = backend.ptys()[0].clone();
            ready(&pty);
            pty.emit_data(CODEX_READY_BOX);
            wait_for("text", || pty.written() == "do it").await;
            wait_for("notice", || asks_to_press_enter(&manager, &agent.id)).await;
            pty.emit_data(question);
            wait_for("notice over", || !asks_to_press_enter(&manager, &agent.id)).await;
            pause(600).await;
            assert_eq!(pty.written(), "do it", "{provider:?}");
        }
    }

    #[tokio::test]
    async fn after_an_answer_the_input_waits_for_the_cli_to_settle() {
        let backend = FakePtyBackend::new();
        let manager = manager_timed(&backend, |o| o.trust_settle = Duration::from_millis(600));
        let pty = ready_agent(&manager, &backend, ProviderId::Codex).await;
        pty.emit_data(b"\x1b]0;[ ! ] Action Required | p\x07");
        wait_for("screen", || {
            !manager.get_buffer(&backend_id(&manager)).is_empty()
        })
        .await;
        manager.send_input(&backend_id(&manager), "do it");
        pause(200).await;
        let answered = tokio::time::Instant::now();
        pty.emit_data("\x1b]0;\u{280b} p\x07".as_bytes());
        wait_for("text", || pty.written() == "do it").await;
        assert!(
            answered.elapsed() >= Duration::from_millis(600),
            "{:?}",
            answered.elapsed()
        );
    }

    #[tokio::test]
    async fn no_further_enter_at_a_question_or_a_permission_dialog() {
        for (provider, question) in [
            (ProviderId::Claude, PERMISSION_DIALOG),
            (ProviderId::Codex, SANDBOX),
        ] {
            let backend = FakePtyBackend::new();
            let manager = manager_timed(&backend, |o| {
                // Time enough for the question to arrive before the next look.
                o.claude_recheck = Duration::from_secs(2);
                o.enter_check = Duration::from_secs(2);
            });
            let pty = ready_agent(&manager, &backend, provider).await;
            manager.send_input(&backend_id(&manager), "do it");
            wait_for("text", || pty.written() == "do it").await;
            input_box(&pty, provider, "do it");
            wait_for("Enter", || enters(&pty) == 1).await;
            // It opens right after the Enter.
            pty.emit_data(question);
            pause(4500).await;
            assert_eq!(pty.written(), "do it\r", "{provider:?}");
        }
    }

    #[tokio::test]
    async fn nothing_is_typed_at_a_permission_question_until_it_is_answered() {
        let codex_asks = "\x1b]0;[ ! ] Action Required | p\x07";
        for (provider, question, answered) in [
            (
                ProviderId::Claude,
                PERMISSION_DIALOG,
                "\x1b[2J\x1b[Hback to work\r\n\u{2500}\u{2500}\r\n\u{276f} ",
            ),
            (
                ProviderId::Codex,
                codex_asks.as_bytes(),
                "\x1b]0;\u{280b} p\x07",
            ),
        ] {
            let backend = FakePtyBackend::echoing();
            let manager = manager_with(&backend);
            let pty = ready_agent(&manager, &backend, provider).await;
            let id = backend_id(&manager);
            pty.emit_data(question);
            manager.send_input(&id, "do 1 thing");
            manager.send_input(&id, "and another");
            pause(400).await;
            manager.rename_agent(&id, "name 1");
            pause(400).await;
            assert_eq!(pty.written(), "", "{provider:?}");
            pty.emit_data(answered.as_bytes());
            wait_for("both messages, in order", || {
                pty.written().starts_with("do 1 thing\rand another\r")
            })
            .await;
        }
    }

    #[tokio::test]
    async fn a_text_that_shows_late_after_a_question_is_not_typed_twice() {
        let backend = FakePtyBackend::new();
        let manager = manager_timed(&backend, |o| o.retype_after = Duration::from_secs(30));
        let pty = ready_agent(&manager, &backend, ProviderId::Codex).await;
        manager.send_input(&backend_id(&manager), "do it");
        wait_for("text", || pty.written() == "do it").await;
        pty.emit_data(b"\x1b]0;[ ! ] Action Required | p\x07");
        pause(300).await;
        pty.emit_data("\x1b]0;\u{280b} p\x07".as_bytes());
        pause(500).await;
        assert_eq!(pty.written(), "do it");
        input_box(&pty, ProviderId::Codex, "do it");
        wait_for("Enter", || pty.written() == "do it\r").await;
    }

    #[tokio::test]
    async fn an_ignored_rename_holds_the_prompt_back() {
        let backend = FakePtyBackend::new();
        let manager = manager_timed(&backend, |o| {
            o.claude_recheck = Duration::from_millis(100);
        });
        create_prompted(&manager, ProviderId::Claude, "EP").await;
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        wait_for("command", || pty.written() == "/rename EP").await;
        input_box(&pty, ProviderId::Claude, "/rename EP");
        wait_for("Enter again", || enters(&pty) == 2).await;
        pause(600).await;
        assert_eq!(pty.written(), "/rename EP\r\r");
        input_box(&pty, ProviderId::Claude, "");
        wait_for("prompt", || pty.written() == "/rename EP\r\rdo it").await;
    }

    #[tokio::test]
    async fn claudes_late_trust_question_is_not_answered() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_timed(&backend, |o| {
            o.title_timeout = Duration::from_secs(30);
        });
        let agent = create_prompted(&manager, ProviderId::Claude, "EP").await;
        let pty = backend.ptys()[0].clone();
        pty.emit_data(b"Starting Claude Code, checking your configuration and more");
        tokio::time::sleep(INITIAL_PROMPT_DELAY_AFTER_RENAME + Duration::from_millis(500)).await;
        assert_eq!(pty.written(), "", "output alone is not ready");
        pty.emit_data(TRUST);
        wait_for("dialog seen", || manager.has_reported_status(&agent.id)).await;
        pause(500).await;
        assert_eq!(pty.written(), "");
        manager.send_raw_input(&agent.id, b"\r");
        pty.emit_data(MAIN_UI);
        wait_for("prompt", || pty.written() == "\r/rename EP\rdo it\r").await;
    }

    #[tokio::test]
    async fn enter_waits_for_a_new_echo() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let a = manager.create(unnamed()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        // The same words are on the screen already.
        pty.emit_data(b"\x1b[5;1Hearlier: run the tests");
        wait_for("screen", || !manager.get_buffer(&a.id).is_empty()).await;
        manager.send_input(&a.id, "run the tests");
        wait_for("text", || pty.written() == "run the tests").await;
        pty.emit_data(b"\x1b[10;1Hsomething else");
        pause(500).await;
        assert_eq!(pty.written(), "run the tests", "no new echo yet");
        echo(&pty, "run the tests");
        wait_for("Enter", || pty.written() == "run the tests\r").await;
    }

    #[tokio::test]
    async fn rename_and_the_prompt_stay_apart_when_the_echo_is_slow() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        create_prompted(&manager, ProviderId::Claude, "EP").await;
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        wait_for("command", || pty.written() == "/rename EP").await;
        pause(500).await;
        assert_eq!(pty.written(), "/rename EP");
        echo(&pty, "/rename EP");
        wait_for("command", || pty.written() == "/rename EP\r").await;
        echo(&pty, "");
        wait_for("prompt", || pty.written() == "/rename EP\rdo it").await;
        pause(500).await;
        assert_eq!(pty.written(), "/rename EP\rdo it");
        echo(&pty, "do it");
        wait_for("Enter", || pty.written() == "/rename EP\rdo it\r").await;
    }

    #[tokio::test]
    async fn after_the_startup_printed_dialog_words_hold_nothing() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let agent = create_prompted(&manager, ProviderId::Claude, "").await;
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        wait_for("prompt", || pty.written() == "do it\r").await;
        pty.emit_data(TRUST);
        wait_for("printed", || !manager.get_buffer(&agent.id).is_empty()).await;
        manager.send_input(&agent.id, "next");
        wait_for("message", || pty.written() == "do it\rnext\r").await;
        assert!(!manager.has_reported_status(&agent.id));
    }

    #[tokio::test]
    async fn typed_dialog_words_are_no_dialog() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let text = "Explain the loading of Do you trust the files";
        let a = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                name: String::new(),
                initial_prompt: text.into(),
                ..payload()
            })
            .await
            .unwrap();
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        wait_for("text", || pty.written() == text).await;
        echo(&pty, text);
        wait_for("Enter", || pty.written() == format!("{text}\r")).await;
        let report = manager.live_report(&a.id).status;
        assert!(report.is_none_or(|r| r.status != OverviewStatus::NeedsYou));
    }

    #[tokio::test]
    async fn a_restart_while_waiting_for_the_echo_writes_nothing_more() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let a = create_prompted(&manager, ProviderId::Claude, "").await;
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        wait_for("text", || pty.written() == "do it").await;
        manager.restart(&a.id);
        pause(1200).await;
        assert_eq!(pty.written(), "do it");
    }

    // ── a stopped agent ─────────────────────────────────────────────────────

    #[tokio::test]
    async fn the_terminals_reports_do_not_start_a_stopped_agent() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let mut events = manager.subscribe();
        let agent = manager.create(unnamed()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(b"bye");
        assert!(manager.kill(&agent.id));
        pty.emit_exit(0);
        wait_status_idle(&manager, &agent.id).await;
        let shown = String::from_utf8(manager.get_buffer(&agent.id)).unwrap();
        assert_eq!(shown, format!("bye{TERMINAL_RESET}"));
        let sent = drain(&mut events)
            .iter()
            .filter(|e| matches!(e, AgentEvent::Output { data, .. } if data.as_ref() == TERMINAL_RESET.as_bytes()))
            .count();
        assert_eq!(sent, 1);
        for report in [
            &b"\x1b[I"[..],
            b"\x1b[O",
            b"\x1b[<35;10;5M",
            b"\x1b[<0;10;5m",
            b"\x1b[M !!",
            b"\x1b[12;40R",
            b"\x1b[?1;2c",
            b"\x1b]11;rgb:0/0/0\x1b\\",
            b"\x1b[O\x1b[<35;1;1M\x1b[<35;2;1M\x1b]10;rgb:f/f/f\x07\x1b[?997;1n",
        ] {
            assert!(manager.send_raw_input(&agent.id, report), "{report:?}");
            assert_eq!(backend.spawn_count(), 1, "{report:?}");
        }
        assert!(!manager.send_raw_input("nobody", b"\x1b[I"));
        assert!(manager.send_raw_input(&agent.id, b"a"));
        assert_eq!(backend.spawn_count(), 2);
    }

    /// Finds the session only when asked for the second time.
    fn late_locator(backend: &FakePtyBackend, locator: Arc<ScriptedLocator>) -> AgentManager {
        AgentManager::with_options(ManagerOptions {
            backend: Arc::new(backend.clone()),
            locator: Arc::new(locator),
            discovery: DiscoverySchedule {
                initial: Duration::from_secs(600),
                max: Duration::from_secs(600),
                factor: 1.0,
            },
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn a_quick_restart_or_start_looks_for_the_session_first() {
        for restart in [true, false] {
            let backend = FakePtyBackend::new();
            let locator = ScriptedLocator::new(2, "found-late");
            let manager = late_locator(&backend, locator.clone());
            let agent = manager.create(unnamed()).await.unwrap();
            wait_for("first probe", || locator.call_count() == 1).await;
            if restart {
                manager.restart(&agent.id);
            } else {
                manager.kill(&agent.id);
                backend.ptys()[0].emit_exit(0);
                wait_status_idle(&manager, &agent.id).await;
                manager.send_raw_input(&agent.id, b"a");
            }
            let args = backend.request(1).unwrap().args.join(" ");
            assert!(args.contains("found-late"), "{restart}: {args}");
        }
    }

    // ── permission prompt answers ───────────────────────────────────────────

    const PERMISSION_DIALOG: &[u8] = b"\x1b[2J\x1b[H Bash command\r\n mkdir x\r\n Do you want to proceed?\r\n \xe2\x9d\xaf 1. Yes\r\n   2. No\r\n Esc to cancel";

    #[tokio::test]
    async fn answering_a_permission_prompt_writes_the_key_only_for_the_dialog_on_screen() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        let agent = manager.create(payload()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        assert_eq!(manager.permission_prompt(&agent.id), None);
        pty.emit_data(PERMISSION_DIALOG);
        wait_for("dialog buffered", || {
            manager.permission_prompt(&agent.id).is_some()
        })
        .await;
        let prompt = manager.permission_prompt(&agent.id).unwrap();
        assert_eq!(prompt.allow_key, 1);

        // A stale or wrong id writes nothing.
        let err = manager
            .answer_permission(&agent.id, "other", true)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "The prompt changed; open the agent to answer it"
        );
        assert!(matches!(
            manager.answer_permission("nope", &prompt.id, true),
            Err(PermissionAnswerError::AgentNotFound(_))
        ));
        assert_eq!(pty.written(), "");

        manager
            .answer_permission(&agent.id, &prompt.id, true)
            .unwrap();
        assert_eq!(pty.written(), "1");
        manager
            .answer_permission(&agent.id, &prompt.id, false)
            .unwrap();
        assert_eq!(pty.written(), "1\x1b");

        // The dialog is gone from the screen: refused, nothing written.
        pty.emit_data(b"\x1b[2J\x1b[Hworking");
        wait_for("dialog gone", || {
            manager.permission_prompt(&agent.id).is_none()
        })
        .await;
        assert!(
            manager
                .answer_permission(&agent.id, &prompt.id, true)
                .is_err()
        );
        assert_eq!(pty.written(), "1\x1b");
    }

    // ── /rename on resume ───────────────────────────────────────────────────

    /// Answers `custom_title` from a fixed table (stands in for a transcript on disk).
    struct TitleLocator(Vec<(&'static str, &'static str)>);
    impl SessionLocator for TitleLocator {
        fn locate(&self, _q: &SessionQuery) -> Option<String> {
            None
        }
        fn custom_title(&self, _p: ProviderId, session_id: &str) -> Option<String> {
            self.0
                .iter()
                .find(|(id, _)| *id == session_id)
                .map(|(_, t)| (*t).to_string())
        }
    }

    fn titled(backend: &FakePtyBackend, titles: Vec<(&'static str, &'static str)>) -> AgentManager {
        AgentManager::with_options(ManagerOptions {
            backend: Arc::new(backend.clone()),
            locator: Arc::new(TitleLocator(titles)),
            kill_grace: Duration::from_millis(80),
            startup: fast_startup(),
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn fresh_claude_session_still_gets_rename() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        manager.create(payload()).await.unwrap();
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        wait_for("/rename", || pty.written() == "/rename EP\r").await;
    }

    #[tokio::test]
    async fn resumed_claude_session_gets_no_rename() {
        let backend = FakePtyBackend::new();
        let manager = manager_with(&backend);
        manager.hydrate_workspace_agents(&[persisted("a", "sess-1", None)]);
        assert!(manager.send_input("a", "hi"));
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        tokio::time::sleep(Duration::from_millis(1800)).await;
        assert!(!pty.written().contains("/rename"), "{:?}", pty.written());
        assert!(!manager.export_workspace_agents(false)[0].rename_pending);
    }

    #[tokio::test]
    async fn rename_while_stopped_is_written_on_the_next_resume_and_cleared() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        manager.hydrate_workspace_agents(&[persisted("a", "sess-1", None)]);
        manager.rename_agent("a", "New");
        assert!(backend.ptys().is_empty(), "no process, nothing written");
        assert!(manager.export_workspace_agents(false)[0].rename_pending);
        assert!(manager.send_input("a", "hi"));
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        wait_for("/rename New", || pty.written().contains("/rename New\r")).await;
        wait_for("flag cleared", || {
            !manager.export_workspace_agents(false)[0].rename_pending
        })
        .await;
        // The next resume leaves the name alone.
        assert!(manager.kill("a"));
        pty.emit_exit(0);
        wait_for("idle", || {
            manager.get("a").unwrap().status == AgentStatus::Idle
        })
        .await;
        assert!(manager.send_input("a", "again"));
        let pty2 = backend.ptys()[1].clone();
        ready(&pty2);
        tokio::time::sleep(Duration::from_millis(1800)).await;
        assert!(!pty2.written().contains("/rename"), "{:?}", pty2.written());
    }

    #[tokio::test]
    async fn rename_pending_survives_a_workspace_round_trip() {
        let backend = FakePtyBackend::echoing();
        let manager = manager_with(&backend);
        let mut p = persisted("a", "sess-1", None);
        p.rename_pending = true;
        manager.hydrate_workspace_agents(&[p]);
        let exported = manager.export_workspace_agents(false);
        assert!(exported[0].rename_pending);
        assert!(manager.send_input("a", "hi"));
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        wait_for("/rename name-a", || {
            pty.written().contains("/rename name-a\r")
        })
        .await;
    }

    #[tokio::test]
    async fn resumed_session_adopts_the_transcript_title() {
        let backend = FakePtyBackend::new();
        let manager = titled(&backend, vec![("sess-1", "  brand-generator ")]);
        manager.hydrate_workspace_agents(&[persisted("a", "sess-1", None)]);
        let mut rx = manager.subscribe();
        assert!(manager.send_input("a", "hi"));
        ready(&backend.ptys()[0]);
        wait_for("title adopted", || {
            manager.get("a").unwrap().name == "brand-generator"
        })
        .await;
        assert!(
            drain(&mut rx)
                .iter()
                .any(|e| matches!(e, AgentEvent::Changed))
        );
        assert_eq!(
            manager.export_workspace_agents(false)[0].name,
            "brand-generator"
        );
        tokio::time::sleep(Duration::from_millis(1800)).await;
        assert!(!backend.ptys()[0].written().contains("/rename"));
    }

    #[tokio::test]
    async fn a_pending_rename_beats_the_transcript_title() {
        let backend = FakePtyBackend::echoing();
        let manager = titled(&backend, vec![("sess-1", "old-title")]);
        manager.hydrate_workspace_agents(&[persisted("a", "sess-1", None)]);
        manager.rename_agent("a", "Mine");
        assert!(manager.send_input("a", "hi"));
        let pty = backend.ptys()[0].clone();
        ready(&pty);
        wait_for("/rename Mine", || pty.written().contains("/rename Mine\r")).await;
        assert_eq!(manager.get("a").unwrap().name, "Mine");
    }

    #[tokio::test]
    async fn import_uses_the_transcript_custom_title() {
        let backend = FakePtyBackend::new();
        let manager = titled(&backend, vec![("sess-t", "brand-generator")]);
        let sessions = vec![
            catalog_session("sess-t", "/work/api", "Invalid argument: high We were"),
            catalog_session("sess-u", "/work/api", "Fix the login bug"),
        ];
        assert_eq!(
            manager.import_sessions(&sessions, "sonnet", ProviderId::Claude),
            2
        );
        let agents = manager.list();
        assert_eq!(agents[0].name, "brand-generator");
        assert_eq!(agents[1].name, "Fix the login bug");
    }

    #[tokio::test]
    async fn opencode_gets_the_first_prompt_once_its_window_is_up() {
        let backend = FakePtyBackend::echoing();
        let manager = AgentManager::with_options(ManagerOptions {
            backend: Arc::new(backend.clone()),
            startup: StartupOptions {
                title_timeout: Duration::from_secs(30),
                ..fast_startup()
            },
            ..Default::default()
        });
        use_opencode(&manager, "/no/opencode");
        manager
            .create(CreateAgentPayload {
                provider: ProviderId::Opencode,
                model: "mock/m2".into(),
                initial_prompt: "go".into(),
                ..payload()
            })
            .await
            .unwrap();
        let pty = backend.ptys()[0].clone();
        pty.emit_data(b"loading");
        tokio::time::sleep(INITIAL_PROMPT_DELAY + Duration::from_millis(300)).await;
        assert_eq!(pty.written(), "");
        pty.emit_data(b"\x1b]0;OpenCode\x07\r\nBuild \xc2\xb7 m2 mock\r\n");
        wait_for("prompt written", || pty.written() == "go\r").await;
    }

    // ── real PTY integration ────────────────────────────────────────────────

    fn real_manager(script_unix: &'static str, script_windows: &'static str) -> AgentManager {
        AgentManager::with_options(ManagerOptions {
            command_override: Some(Arc::new(move |_| {
                Some(if cfg!(windows) {
                    SpawnSpec {
                        cmd: "cmd".into(),
                        args: vec!["/c".into(), script_windows.into()],
                    }
                } else {
                    SpawnSpec {
                        cmd: "sh".into(),
                        args: vec!["-c".into(), script_unix.into()],
                    }
                })
            })),
            kill_grace: Duration::from_secs(2),
            ..Default::default()
        })
    }

    /// `payload()` with a project dir that exists on every OS (`/tmp/project` does not on Windows).
    fn real_payload() -> CreateAgentPayload {
        CreateAgentPayload {
            project_dir: std::env::temp_dir().to_string_lossy().into_owned(),
            ..payload()
        }
    }

    async fn wait_status(manager: &AgentManager, id: &str, status: AgentStatus) {
        for _ in 0..600 {
            if manager.get(id).unwrap().status == status {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("agent never reached {status:?}: {:?}", manager.get(id));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn real_pty_runs_a_command_and_ends_idle_on_exit_zero() {
        let manager = real_manager("echo hello; sleep 0.2", "echo hello");
        let mut rx = manager.subscribe();
        let a = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                model: "gpt-5.4".into(),
                ..real_payload()
            })
            .await
            .unwrap();
        assert_eq!(a.status, AgentStatus::Running);
        assert!(a.pid.is_some());
        wait_status(&manager, &a.id, AgentStatus::Idle).await;
        let out = String::from_utf8_lossy(&manager.get_buffer(&a.id)).into_owned();
        assert!(out.contains("hello"), "output was {out:?}");
        assert_eq!(manager.get_activity(&a.id).unwrap().last_exit_code, Some(0));
        let events = drain(&mut rx);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::Output { .. }))
        );
        assert_eq!(statuses(&events), [AgentStatus::Running, AgentStatus::Idle]);
        assert_eq!(manager.get(&a.id).unwrap().pid, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn real_pty_non_zero_exit_is_errored() {
        let manager = real_manager("echo oops; exit 3", "exit 3");
        let a = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                model: "gpt-5.4".into(),
                ..real_payload()
            })
            .await
            .unwrap();
        wait_status(&manager, &a.id, AgentStatus::Errored).await;
        assert_eq!(manager.get_activity(&a.id).unwrap().last_exit_code, Some(3));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn real_pty_spawn_failure_is_errored() {
        let manager = AgentManager::with_options(ManagerOptions {
            command_override: Some(Arc::new(|_| {
                Some(SpawnSpec {
                    cmd: "definitely-not-a-command-xyz".into(),
                    args: vec![],
                })
            })),
            ..Default::default()
        });
        let a = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                model: "gpt-5.4".into(),
                ..real_payload()
            })
            .await
            .unwrap();
        // On Windows the failed direct spawn is retried through `cmd.exe`, which starts fine and
        // then exits non-zero: the agent turns Errored a moment later instead of at creation.
        wait_status(&manager, &a.id, AgentStatus::Errored).await;
        assert!(manager.get(&a.id).unwrap().ended_at.is_some());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn real_pty_accepts_input_resize_and_graceful_kill() {
        let manager = real_manager(
            "printf '\\033]0;px1\\007'; while read line; do echo \"got:$line\"; done",
            "",
        );
        let a = manager
            .create(CreateAgentPayload {
                provider: ProviderId::Codex,
                model: "gpt-5.4".into(),
                ..real_payload()
            })
            .await
            .unwrap();
        manager.resize(&a.id, 100, 40);
        assert!(manager.send_input(&a.id, "ping"));
        for _ in 0..300 {
            if manager.get_recent_output(&a.id, 1000).contains("got:ping") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            manager.get_recent_output(&a.id, 1000).contains("got:ping"),
            "{:?}",
            manager.get_recent_output(&a.id, 1000)
        );
        assert!(manager.kill(&a.id));
        wait_status(&manager, &a.id, AgentStatus::Idle).await; // SIGTERM exit counts as an explicit stop
    }
}
