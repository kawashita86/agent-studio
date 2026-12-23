//! Gate for the automatic startup input (`/rename <name>`, the initial prompt) and for Chat messages
//! sent while a CLI is not ready for them.
//!
//! On first use the CLIs ask questions that Enter would answer for the user: Claude "Do you trust
//! the files in this folder?" (with **"No, exit" pre-selected**), its MCP server approval, custom
//! API key prompt and bypass-permissions warning, and Codex its folder question and Windows sandbox
//! setup ([`DialogKind`]). [`TrustGate`] watches the agent's output and holds the writes meanwhile:
//!
//! 1. a dialog is detected in the (ANSI-stripped) output ([`contains_trust_prompt`]);
//! 2. the user answers it (they press Enter or a digit; arrow keys only move the selection);
//! 3. new output arrives that no longer shows it (the real UI is drawn); if it shows up again (a
//!    redraw) the wait restarts, and a dialog of another kind needs its own answer;
//! 4. [`StartupOptions::trust_settle`] later the held writes go out.
//!
//! A progress screen (Codex setting up its sandbox) holds the same way but needs no answer. It is
//! over when the replayed screen no longer shows it ([`TrustGate::on_progress_screen`]).
//!
//! If nothing happens for [`StartupOptions::trust_timeout`] ([`StartupOptions::progress_timeout`]
//! for progress) after the last sighting or answer, the writes are dropped (and logged); when the
//! process exits they are dropped silently. Without a dialog, Claude is written to once it printed
//! anything (or after [`StartupOptions::no_output_grace`]). Codex and OpenCode are ready when they
//! set their own window title ([`TitleGate`]): Codex only does so once its composer is up.
//!
//! Once startup is over the gate is closed for good, so an agent that merely prints the words of a
//! dialog is not held.

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use super::manager::CLAUDE_RENAME_DELAY;
use super::model_detect::strip_ansi;
use super::reported::ReportedStatus;
use super::reported::osc::TitleParser;
use crate::overview::{OverviewStatus, WaitingReason};

/// The questions an Enter would answer for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    FolderTrust,
    McpApproval,
    ApiKey,
    BypassMode,
    Sandbox,
    /// Its setup failed: try again, do without, or quit.
    SandboxFailed,
}

/// What a dialog or progress screen is recognised as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Dialog(DialogKind),
    /// Work that takes no input ("Setting up sandbox...").
    Progress,
}

impl Screen {
    /// The status an agent shows while this screen holds it.
    pub fn report(self) -> ReportedStatus {
        let text = match self {
            Screen::Progress => return ReportedStatus::plain(OverviewStatus::Working),
            Screen::Dialog(DialogKind::FolderTrust) => "Trust this folder?",
            Screen::Dialog(_) => "Answer the question in the terminal",
        };
        ReportedStatus {
            status: OverviewStatus::NeedsYou,
            waiting_reason: Some(WaitingReason::Other),
            waiting_text: Some(text.to_string()),
        }
    }
}

/// Phrases of the screens, compared after removing everything but letters and digits (the terminal
/// UI may position words with cursor moves instead of spaces).
const PHRASES: [(&str, Screen); 21] = {
    use DialogKind::{ApiKey, BypassMode, FolderTrust, McpApproval, Sandbox, SandboxFailed};
    use Screen::{Dialog, Progress};
    [
        ("trustthisfolder", Dialog(FolderTrust)),
        ("trustthefilesinthisfolder", Dialog(FolderTrust)),
        ("doyoutrust", Dialog(FolderTrust)),
        ("isthisaprojectyou", Dialog(FolderTrust)),
        ("yesitrust", Dialog(FolderTrust)),
        // Project MCP server approval (`.mcp.json`).
        ("newmcpserverfound", Dialog(McpApproval)),
        ("newmcpserversfound", Dialog(McpApproval)),
        ("usethisandallfuturemcpservers", Dialog(McpApproval)),
        ("continuewithoutusingthismcpserver", Dialog(McpApproval)),
        ("continuewithoutusingthesemcpservers", Dialog(McpApproval)),
        ("detectedacustomapikey", Dialog(ApiKey)),
        ("doyouwanttousethisapikey", Dialog(ApiKey)),
        // Not just "bypasspermissions": the footer of a bypass-mode session says that.
        ("runninginbypasspermissionsmode", Dialog(BypassMode)),
        ("yesiaccept", Dialog(BypassMode)),
        ("setupdefaultsandbox", Dialog(Sandbox)),
        ("usenonadminsandbox", Dialog(Sandbox)),
        ("setupyoursandboxwithadministrator", Dialog(SandboxFailed)),
        ("trysettingupadminsandbox", Dialog(SandboxFailed)),
        ("usecodexwithnonadminsandbox", Dialog(SandboxFailed)),
        ("settingupsandbox", Progress),
        ("inputdisableduntilsetupcompletes", Progress),
    ]
};
/// Output kept to look for the screens in (bytes).
const TAIL_BYTES: usize = 8192;
/// Visible characters that count as something drawn (a dialog is gone, a window is coming up).
const MIN_VISIBLE_AFTER_ANSWER: usize = 40;

static NON_ALNUM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").expect("static regex"));
/// Window titles and other OSC strings are not drawn; `strip_ansi` leaves their text.
static OSC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1B\][^\x07\x1B]*(?:\x07|\x1B\\)?").expect("static regex"));

/// Timing knobs (tests shrink them).
#[derive(Debug, Clone, Copy)]
pub struct StartupOptions {
    /// Wait after the dialog disappeared before writing.
    pub trust_settle: Duration,
    /// Give up (drop the startup input) when a dialog is still unanswered this long after it was
    /// last seen or answered.
    pub trust_timeout: Duration,
    /// The same while a progress screen was the last thing seen: its spinner may redraw one glyph.
    pub progress_timeout: Duration,
    /// How often the screen is replayed to see whether a progress screen is over.
    pub progress_check: Duration,
    /// How often the held writes re-check the gate.
    pub poll: Duration,
    /// Claude: without any output from the CLI, write anyway after this long.
    pub no_output_grace: Duration,
    /// Codex and OpenCode: wait after their title before writing.
    pub title_settle: Duration,
    /// Without a title, wait this long after something visible was drawn.
    pub title_timeout: Duration,
    /// Without a title or anything visible (first-run installs), wait at most this long.
    pub blank_timeout: Duration,
    /// Least time between writing `/rename` and the next input.
    pub rename_gap: Duration,
}

impl Default for StartupOptions {
    fn default() -> Self {
        Self {
            trust_settle: Duration::from_millis(1500),
            trust_timeout: Duration::from_secs(300),
            progress_timeout: Duration::from_secs(900),
            progress_check: Duration::from_secs(1),
            poll: Duration::from_millis(100),
            no_output_grace: Duration::from_secs(10),
            title_settle: Duration::from_millis(500),
            title_timeout: Duration::from_secs(20),
            blank_timeout: Duration::from_secs(120),
            rename_gap: CLAUDE_RENAME_DELAY,
        }
    }
}

/// The screen shown last in `raw` (terminal output, escapes allowed).
fn detect(raw: &str) -> Option<Screen> {
    let plain = strip_ansi(raw).to_lowercase();
    let squashed = NON_ALNUM.replace_all(&plain, "");
    PHRASES
        .iter()
        .filter_map(|(p, s)| squashed.rfind(p).map(|at| (at, *s)))
        .max_by_key(|(at, _)| *at)
        .map(|(_, s)| s)
}

/// Is a first-run dialog or setup screen of Claude or Codex in `raw`?
pub fn contains_trust_prompt(raw: &str) -> bool {
    detect(raw).is_some()
}

fn visible_chars(raw: &str) -> usize {
    strip_ansi(&OSC.replace_all(raw, ""))
        .chars()
        .filter(|c| c.is_alphanumeric())
        .count()
}

fn push_tail(tail: &mut Vec<u8>, data: &[u8]) {
    tail.extend_from_slice(data);
    if tail.len() > TAIL_BYTES {
        let cut = tail.len() - TAIL_BYTES;
        tail.drain(..cut);
    }
}

fn elapsed(now_ms: u64, since_ms: u64) -> Duration {
    Duration::from_millis(now_ms.saturating_sub(since_ms))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateState {
    /// Write now.
    Proceed,
    /// Keep holding.
    Wait,
    /// Held too long: drop the startup input.
    Expired,
}

/// Per-process state of the startup gate; time is epoch/monotonic milliseconds from the caller.
#[derive(Debug)]
pub struct TrustGate {
    started_ms: u64,
    /// Output since the last sighting or answer, raw bytes.
    tail: Vec<u8>,
    saw_output: bool,
    /// The dialog or progress screen seen last.
    seen: Option<Screen>,
    /// The kind the user answered; a redraw of it needs no second answer.
    answered: Option<DialogKind>,
    /// When a screen was last seen or answered.
    active_ms: u64,
    /// When the screen was last replayed for a progress screen.
    checked_ms: u64,
    cleared_at: Option<u64>,
    /// Codex: a title that arrived after the screen (its composer is up).
    titled_at: Option<u64>,
    /// Codex: its title tells that it is ready.
    titles: Option<TitleGate>,
    /// Startup input is still to be written; only then does the manager close the gate.
    startup_pending: bool,
    closed: bool,
}

impl TrustGate {
    /// Claude.
    pub fn new(now_ms: u64) -> Self {
        Self {
            started_ms: now_ms,
            tail: Vec::new(),
            saw_output: false,
            seen: None,
            answered: None,
            active_ms: now_ms,
            checked_ms: now_ms,
            cleared_at: None,
            titled_at: None,
            titles: None,
            startup_pending: false,
            closed: false,
        }
    }

    pub fn codex(now_ms: u64) -> Self {
        Self {
            titles: Some(TitleGate::codex(now_ms)),
            ..Self::new(now_ms)
        }
    }

    /// There is startup input: [`Self::close`] is called once it is written.
    pub fn expect_startup(&mut self) {
        self.startup_pending = true;
    }

    /// Startup is over: nothing holds any more.
    pub fn close(&mut self) {
        self.closed = true;
        self.tail = Vec::new();
    }

    /// A dialog or progress screen was seen and the agent has not got past it yet.
    pub fn holding(&self) -> bool {
        !self.closed && self.seen.is_some() && self.cleared_at.is_none()
    }

    /// Input must wait for [`Self::poll`]: a screen was seen during startup, or Codex is starting.
    pub fn blocks_messages(&self) -> bool {
        !self.closed && (self.seen.is_some() || self.titles.is_some())
    }

    /// Is it time to look whether the progress screen is still there?
    pub fn progress_check_due(&mut self, now_ms: u64, options: &StartupOptions) -> bool {
        let due = self.holding()
            && self.seen == Some(Screen::Progress)
            && elapsed(now_ms, self.checked_ms) >= options.progress_check;
        if due {
            self.checked_ms = now_ms;
        }
        due
    }

    /// `screen`: what the terminal shows now. Without the progress text the work is over.
    pub fn on_progress_screen(&mut self, screen: &str, now_ms: u64) {
        if !self.holding() || self.seen != Some(Screen::Progress) {
            return;
        }
        match detect(screen) {
            Some(Screen::Progress) => self.active_ms = now_ms,
            // The question about a failed setup.
            Some(dialog) => {
                self.seen = Some(dialog);
                self.active_ms = now_ms;
            }
            None => self.cleared_at = Some(now_ms),
        }
    }

    /// What the user (a dialog) or the agent (progress) is busy with right now.
    pub fn waiting_on(&self) -> Option<Screen> {
        let screen = self.seen.filter(|_| self.holding())?;
        match screen {
            Screen::Dialog(kind) if self.answered == Some(kind) => None,
            _ => Some(screen),
        }
    }

    pub fn on_output(&mut self, data: &[u8], now_ms: u64) {
        if data.is_empty() || self.closed {
            return;
        }
        self.saw_output = true;
        let titled = self
            .titles
            .as_mut()
            .is_some_and(|t| t.on_output(data, now_ms));
        push_tail(&mut self.tail, data);
        let text = String::from_utf8_lossy(&self.tail);
        if let Some(screen) = detect(&text) {
            // (Re)drawn: still on screen. Forget the text so a later chunk is judged on its own.
            match screen {
                Screen::Dialog(kind) if self.answered == Some(kind) => {}
                // Work started by an answer uses it up: the same question may come again.
                _ => self.answered = None,
            }
            if screen == Screen::Progress && self.seen != Some(screen) {
                self.checked_ms = now_ms;
            }
            self.seen = Some(screen);
            self.active_ms = now_ms;
            self.cleared_at = None;
            self.titled_at = None;
            self.tail.clear();
            return;
        }
        let past = match self.seen {
            Some(Screen::Dialog(kind)) => self.answered == Some(kind),
            // Its clock keeps drawing and Codex has its title by then: see `on_progress_screen`.
            Some(Screen::Progress) | None => false,
        };
        if past {
            if titled {
                self.titled_at.get_or_insert(now_ms);
                self.cleared_at.get_or_insert(now_ms);
            } else if self.cleared_at.is_none() && visible_chars(&text) >= MIN_VISIBLE_AFTER_ANSWER
            {
                self.cleared_at = Some(now_ms);
            }
        }
        if titled && !self.startup_pending && !self.holding() {
            self.close();
        }
    }

    /// The user sent `data` to the agent (keys or paste). Enter or a digit answers a dialog; arrow
    /// keys and other keys do not.
    pub fn on_user_input(&mut self, data: &[u8], now_ms: u64) {
        if self.closed {
            return;
        }
        if self.holding() {
            let answers = data
                .iter()
                .any(|b| matches!(b, b'\r' | b'\n' | b'1'..=b'9'));
            if answers && let Some(Screen::Dialog(kind)) = self.seen {
                self.answered = Some(kind);
                self.active_ms = now_ms;
                // Only what the agent prints from now on tells whether the dialog is gone.
                self.tail.clear();
            }
        } else if !self.startup_pending && self.saw_output && data.contains(&b'\r') {
            self.close();
        }
    }

    pub fn poll(&self, now_ms: u64, options: &StartupOptions) -> GateState {
        if self.closed {
            return GateState::Proceed;
        }
        let Some(screen) = self.seen else {
            return match &self.titles {
                Some(titles) => titles.poll(now_ms, options),
                None if self.saw_output
                    || elapsed(now_ms, self.started_ms) >= options.no_output_grace =>
                {
                    GateState::Proceed
                }
                None => GateState::Wait,
            };
        };
        if let Some(at) = self.cleared_at {
            let titled = self
                .titled_at
                .is_some_and(|t| elapsed(now_ms, t) >= options.title_settle);
            return if titled || elapsed(now_ms, at) >= options.trust_settle {
                GateState::Proceed
            } else {
                GateState::Wait
            };
        }
        let limit = match screen {
            Screen::Progress => options.progress_timeout,
            Screen::Dialog(_) => options.trust_timeout,
        };
        if elapsed(now_ms, self.active_ms) >= limit {
            GateState::Expired
        } else {
            GateState::Wait
        }
    }
}

/// Is this window title the path or command line of a program? ConPTY on Windows sets such a title
/// as soon as the program starts, long before it is ready.
fn looks_like_program(title: &str) -> bool {
    const EXTENSIONS: [&str; 4] = [".exe", ".cmd", ".bat", ".ps1"];
    let t = title.trim().to_ascii_lowercase();
    // A project folder may be called `example.com`: that extension counts in a path only.
    let path =
        t.contains(['\\', '/']) && (t.contains(".com") || EXTENSIONS.iter().any(|e| t.contains(e)));
    path || EXTENSIONS.iter().any(|e| t.ends_with(e)) || t == "npm" || t.starts_with("npm ")
}

/// Is this a title the CLI set itself once its window is up?
fn opencode_title(title: &str) -> bool {
    let title = title.trim();
    title == "OpenCode" || title.starts_with("OC | ")
}

fn codex_title(title: &str) -> bool {
    !title.trim().is_empty() && !looks_like_program(title)
}

/// Waits for the window title of a CLI that needs seconds to start and loses what was typed before
/// (OpenCode: 5 s measured with 1.19.6, much longer on its first run).
#[derive(Debug)]
pub struct TitleGate {
    started_ms: u64,
    parser: TitleParser,
    accepts: fn(&str) -> bool,
    /// Codex asks about its sandbox right after it set its title: leave it time for that.
    slow: bool,
    seen_at: Option<u64>,
    /// Output until something visible was drawn.
    drawn: Vec<u8>,
    visible_at: Option<u64>,
}

impl TitleGate {
    pub fn opencode(now_ms: u64) -> Self {
        Self::new(now_ms, opencode_title)
    }

    fn codex(now_ms: u64) -> Self {
        Self {
            slow: true,
            ..Self::new(now_ms, codex_title)
        }
    }

    fn new(now_ms: u64, accepts: fn(&str) -> bool) -> Self {
        Self {
            started_ms: now_ms,
            parser: TitleParser::default(),
            accepts,
            slow: false,
            seen_at: None,
            drawn: Vec::new(),
            visible_at: None,
        }
    }

    /// Returns whether `data` set a title of the CLI.
    pub fn on_output(&mut self, data: &[u8], now_ms: u64) -> bool {
        let accepts = self.accepts;
        let mut titled = false;
        self.parser.feed(data, &mut |t| titled |= accepts(&t));
        if titled {
            self.seen_at.get_or_insert(now_ms);
        }
        if self.visible_at.is_none() {
            push_tail(&mut self.drawn, data);
            if visible_chars(&String::from_utf8_lossy(&self.drawn)) >= MIN_VISIBLE_AFTER_ANSWER {
                self.visible_at = Some(now_ms);
                self.drawn = Vec::new();
            }
        }
        titled
    }

    pub fn poll(&self, now_ms: u64, options: &StartupOptions) -> GateState {
        let settle = if self.slow {
            options.trust_settle
        } else {
            options.title_settle
        };
        let ready = match (self.seen_at, self.visible_at) {
            (Some(at), _) => elapsed(now_ms, at) >= settle,
            // The user may have switched titles off.
            (None, Some(at)) => elapsed(now_ms, at) >= options.title_timeout,
            (None, None) => elapsed(now_ms, self.started_ms) >= options.blank_timeout,
        };
        if ready {
            GateState::Proceed
        } else {
            GateState::Wait
        }
    }
}

#[cfg(test)]
mod tests;
