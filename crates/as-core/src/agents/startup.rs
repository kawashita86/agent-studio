//! Gate for the automatic startup input (`/rename <name>`, the initial prompt) and for Chat messages
//! sent while a CLI is not ready for them.
//!
//! On first use the CLIs ask questions that Enter would answer for the user: Claude "Do you trust
//! the files in this folder?" (with **"No, exit" pre-selected**), its MCP server approval, custom
//! API key prompt and bypass-permissions warning, and Codex its folder question and Windows sandbox
//! setup ([`DialogKind`]). [`TrustGate`] watches the agent's output and holds the writes meanwhile:
//!
//! 1. a dialog is detected in the (ANSI-stripped) output ([`contains_trust_prompt`]) or on the
//!    replayed screen ([`TrustGate::on_screen`]);
//! 2. the user answers it (they press Enter or a digit; arrow keys only move the selection);
//! 3. new output arrives that no longer shows it (the real UI is drawn); if it shows up again (a
//!    redraw) the wait restarts, and a dialog of another kind needs its own answer;
//! 4. [`StartupOptions::trust_settle`] later, and once the CLI is ready, the held writes go out.
//!
//! A progress screen (Codex setting up its sandbox) holds the same way but needs no answer. It is
//! over when the replayed screen no longer shows it.
//!
//! **Ready.** Claude and Codex set their own window title once their main window is up; the writes
//! go out a moment after it (longer after a slow start: a fifth of the time it took, at most
//! [`MAX_TITLE_SETTLE`]), for Claude once its input box shows too, or
//! [`StartupOptions::box_timeout`] later. Without a title time alone is never enough: for Claude,
//! [`StartupOptions::title_timeout`] after something visible was drawn, the replayed screen must
//! also show no dialog or progress. With nothing visible it is never ready. OpenCode only has the
//! [`TitleGate`] rules.
//!
//! **Codex is ready by its title only**: a slow start looks ready long before it is, and asks about
//! its sandbox afterwards. When [`StartupOptions::untitled_notice`] after its window was drawn
//! there is still no title, the agent asks the user ([`TrustGate::starting_slowly`], for those who
//! switched titles off) to press Enter in the terminal once it is ready.
//!
//! If the CLI is still not ready [`StartupOptions::trust_timeout`]
//! ([`StartupOptions::progress_timeout`] for progress) after the start or the last sighting or
//! answer of a dialog, the writes are dropped (and logged); when the process exits they are dropped
//! silently. A Codex without a title has [`StartupOptions::untitled_timeout`] from its start.
//!
//! The gate stays open, still watching, until the startup input is submitted; then it is closed for
//! good, so an agent that merely prints the words of a dialog is not held. The words of what is
//! being typed are not taken for a dialog ([`TrustGate::typing`]).

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use super::manager::CLAUDE_RENAME_DELAY;
use super::model_detect::strip_ansi;
use super::reported::ReportedStatus;
use super::reported::osc::TitleParser;
use super::submit::shows_claude_input_box;
use crate::overview::{OverviewStatus, WaitingReason};

/// The questions an Enter would answer for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    FolderTrust,
    McpApproval,
    ApiKey,
    BypassMode,
    /// Claude: make auto mode the default? Esc and any letter close it too.
    AutoMode,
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
    /// Is it over once the replayed screen no longer shows it?
    fn ends_by_itself(self) -> bool {
        matches!(
            self,
            Screen::Progress | Screen::Dialog(DialogKind::AutoMode)
        )
    }

    /// What a Codex without a title shows, see [`TrustGate::starting_slowly`].
    pub fn slow_start_report() -> ReportedStatus {
        ReportedStatus {
            status: OverviewStatus::NeedsYou,
            waiting_reason: Some(WaitingReason::Other),
            waiting_text: Some(
                "Codex is starting slowly. Press Enter in the terminal once it is ready".into(),
            ),
        }
    }

    /// The status an agent shows while this screen holds it.
    pub fn report(self) -> ReportedStatus {
        let text = match self {
            Screen::Progress => return ReportedStatus::plain(OverviewStatus::Working),
            Screen::Dialog(DialogKind::FolderTrust) => "Trust this folder?",
            Screen::Dialog(DialogKind::AutoMode) => "Make auto mode the default?",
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
const PHRASES: [(&str, Screen); 23] = {
    use DialogKind::{
        ApiKey, AutoMode, BypassMode, FolderTrust, McpApproval, Sandbox, SandboxFailed,
    };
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
        ("makeautomodeyourdefaultpermissionmode", Dialog(AutoMode)),
        ("yessetautomodeasmydefault", Dialog(AutoMode)),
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

/// Codex's first-run questions come at most this long after its title.
const DIALOGS_AFTER_TITLE: Duration = Duration::from_secs(10);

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
    /// Give up (drop the startup input) when a dialog is still unanswered, or the CLI still not
    /// ready, this long after the start or the last sighting or answer of a dialog.
    pub trust_timeout: Duration,
    /// The same while a progress screen was the last thing seen: its spinner may redraw one glyph.
    pub progress_timeout: Duration,
    /// At most this often the screen is replayed: progress screens, loading and CLIs without a
    /// title.
    pub progress_check: Duration,
    /// How often the held writes re-check the gate and look for the echo of typed text.
    pub poll: Duration,
    /// Least wait after the title before writing. Codex may still ask about its sandbox then, and
    /// OpenCode ignores an Enter that comes 0.5 s after it (first run, 1.19.6).
    pub title_settle: Duration,
    /// Without a title, wait this long after something visible was drawn.
    pub title_timeout: Duration,
    /// Codex: without a title this long after something visible was drawn, the user is asked.
    pub untitled_notice: Duration,
    /// Codex: without a title the held input is dropped this long after the start.
    pub untitled_timeout: Duration,
    /// OpenCode: without a title or anything visible (first-run installs), wait at most this long.
    pub blank_timeout: Duration,
    /// When the typed text has not shown this long, the user is asked. Enter is never pressed
    /// for it before it shows.
    pub echo_notice: Duration,
    /// After a question that came up before the Enter: type the text again when it has not shown
    /// this long.
    pub retype_after: Duration,
    /// Claude: how long a CLI that is otherwise ready is given to show its input box.
    pub box_timeout: Duration,
    /// Least time between writing `/rename` and the next input.
    pub rename_gap: Duration,
    /// Press Enter again when the text is still in the input box this long after it.
    pub enter_check: Duration,
    /// Claude: the same for the first Enter.
    pub claude_recheck: Duration,
    /// The user's keys, held while `/rename` is typed, go out at the latest after this long.
    pub hold_limit: Duration,
}

impl Default for StartupOptions {
    fn default() -> Self {
        Self {
            trust_settle: Duration::from_millis(1500),
            trust_timeout: Duration::from_secs(300),
            progress_timeout: Duration::from_secs(900),
            progress_check: Duration::from_secs(1),
            poll: Duration::from_millis(100),
            title_settle: Duration::from_millis(1500),
            title_timeout: Duration::from_secs(20),
            untitled_notice: Duration::from_secs(60),
            untitled_timeout: Duration::from_secs(900),
            blank_timeout: Duration::from_secs(120),
            echo_notice: Duration::from_secs(30),
            retype_after: Duration::from_secs(5),
            box_timeout: Duration::from_secs(20),
            rename_gap: CLAUDE_RENAME_DELAY,
            enter_check: Duration::from_secs(5),
            claude_recheck: Duration::from_millis(700),
            hold_limit: Duration::from_secs(10),
        }
    }
}

/// Longest wait after the title, however slow the start was.
const MAX_TITLE_SETTLE: Duration = Duration::from_secs(10);
/// Non-empty rows of the screen in which Codex's header says `loading`.
const HEADER_ROWS: usize = 12;

fn squash(text: &str) -> String {
    NON_ALNUM.replace_all(&text.to_lowercase(), "").into_owned()
}

/// The screen shown last in `raw` (terminal output, escapes allowed).
fn detect(raw: &str) -> Option<Screen> {
    detect_except(raw, 0)
}

/// [`detect`] without the [`PHRASES`] whose bit is set in `ignored`.
fn detect_except(raw: &str, ignored: u32) -> Option<Screen> {
    let squashed = squash(&strip_ansi(raw));
    PHRASES
        .iter()
        .enumerate()
        .filter(|(n, _)| ignored & (1 << n) == 0)
        .filter_map(|(_, (p, s))| squashed.rfind(p).map(|at| (at, *s)))
        .max_by_key(|(at, _)| *at)
        .map(|(_, s)| s)
}

fn says_loading(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|w| w.eq_ignore_ascii_case("loading"))
}

/// Does the header of the screen say that Codex is still loading?
fn loading_header(screen: &str) -> bool {
    screen
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(HEADER_ROWS)
        .any(says_loading)
}

/// A finished turn in the conversation says how long it took (`Build · m2 · 343ms`).
fn ends_with_duration(line: &str) -> bool {
    let last = line.rsplit(" · ").next().unwrap_or(line);
    let last = last.trim_matches(|c: char| !c.is_alphanumeric());
    last.starts_with(|c: char| c.is_ascii_digit())
        && last.ends_with(['s', 'm', 'h'])
        && last
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ' ' | 'm' | 's' | 'h'))
}

/// The model OpenCode shows under its input box (`Build · Sonnet 5 Anthropic`), compared with the
/// one chosen for the agent. 2.x sets its title before it has loaded its models. Until then it
/// ignores an Enter, opens its provider list, or **uses a free model of its own hosted service**.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShownModel {
    /// None yet, or not the chosen one by its name (names and ids can differ).
    Unclear,
    /// OpenCode's hosted service, which nobody chose.
    Hosted,
    Chosen,
}

/// The model part of an OpenCode row `Agent · Model` under the input box (not of a finished turn).
pub(super) fn model_row(line: &str) -> Option<&str> {
    let (agent, model) = line.split_once(" · ")?;
    let agent = agent.trim_matches(|c: char| !c.is_alphanumeric());
    let row = !agent.is_empty()
        && !agent.contains(char::is_whitespace)
        && model.trim_start().starts_with(char::is_alphanumeric)
        && !squash(model).starts_with("noproviderselected")
        && !ends_with_duration(model);
    row.then_some(model)
}

/// `chosen`: `provider/model`, empty when the agent uses OpenCode's own setting.
pub fn shown_model(screen: &str, chosen: &str) -> ShownModel {
    let shown = screen
        .lines()
        .rev()
        .find_map(|line| model_row(line).filter(|m| !m.contains("(unavailable)")));
    let Some(shown) = shown else {
        return ShownModel::Unclear;
    };
    // The provider comes after the model's name, a variant may follow (` · high`).
    let hosted = shown
        .split(" · ")
        .any(|part| part.split_whitespace().any(|word| word == "OpenCode"));
    if hosted && !chosen.starts_with("opencode") {
        return ShownModel::Hosted;
    }
    let shown = squash(shown);
    let model = chosen.rsplit('/').next().unwrap_or(chosen).to_lowercase();
    let same = model
        .split(|c: char| !c.is_alphanumeric())
        // Dates and `latest` are not part of the name shown.
        .filter(|w| *w != "latest" && !(w.len() >= 6 && w.chars().all(|c| c.is_ascii_digit())))
        .all(|w| shown.contains(w));
    if same {
        ShownModel::Chosen
    } else {
        ShownModel::Unclear
    }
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
    /// The dialog or progress screen seen last.
    seen: Option<Screen>,
    /// The kind the user answered; a redraw of it needs no second answer.
    answered: Option<DialogKind>,
    /// When a screen was last seen or answered.
    active_ms: u64,
    /// When the screen was last replayed by the periodic check.
    checked_ms: Option<u64>,
    cleared_at: Option<u64>,
    /// The CLI's own title and when something visible was drawn.
    title: TitleGate,
    codex: bool,
    /// The last replayed screen showed Codex loading.
    loading: bool,
    /// The last replayed screen showed nothing that holds.
    screen_clear: bool,
    /// Claude: its input box was on a replayed screen since the last dialog.
    boxed: bool,
    /// Codex: no title for [`StartupOptions::untitled_notice`].
    slow: bool,
    /// When the user said, with Enter, that such a Codex is ready.
    user_ready: Option<u64>,
    /// [`PHRASES`] (bits) and `loading` that are part of what was typed.
    ignored: u32,
    ignore_loading: bool,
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
            seen: None,
            answered: None,
            active_ms: now_ms,
            checked_ms: None,
            cleared_at: None,
            title: TitleGate::own(now_ms),
            codex: false,
            loading: false,
            screen_clear: false,
            boxed: false,
            slow: false,
            user_ready: None,
            ignored: 0,
            ignore_loading: false,
            startup_pending: false,
            closed: false,
        }
    }

    pub fn codex(now_ms: u64) -> Self {
        let mut gate = Self {
            codex: true,
            ..Self::new(now_ms)
        };
        gate.title.clears = true;
        gate
    }

    /// There is startup input: [`Self::close`] is called once it is submitted.
    pub fn expect_startup(&mut self) {
        self.startup_pending = true;
    }

    /// Startup is over: nothing holds any more.
    pub fn close(&mut self) {
        self.closed = true;
        self.tail = Vec::new();
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// A dialog or progress screen was seen and the agent has not got past it yet.
    pub fn holding(&self) -> bool {
        !self.closed && self.seen.is_some() && self.cleared_at.is_none()
    }

    /// Codex has set no title for a long while, on a screen that holds nothing: only the user can
    /// tell whether it is ready. Ends with a title, a dialog or their Enter.
    pub fn starting_slowly(&self) -> bool {
        self.slow
            && !self.closed
            && self.user_ready.is_none()
            && self.title.seen_at.is_none()
            && !self.blocked()
    }

    /// The startup input is submitted: close, unless a question came up meanwhile (it stays
    /// reported, and the gate closes once it is over).
    pub fn finish(&mut self) {
        self.startup_pending = false;
        if !self.holding() {
            self.close();
        }
    }

    /// Input must wait for [`Self::poll`]: the startup is not over.
    pub fn blocks_messages(&self) -> bool {
        !self.closed
    }

    /// Nothing may be typed or submitted right now.
    pub fn blocked(&self) -> bool {
        self.holding() || (!self.closed && self.loading)
    }

    /// `text` is about to be typed: its echo is not a dialog.
    pub fn typing(&mut self, text: &str) {
        let squashed = squash(text);
        for (n, (phrase, _)) in PHRASES.iter().enumerate() {
            if squashed.contains(phrase) {
                self.ignored |= 1 << n;
            }
        }
        self.ignore_loading |= says_loading(text);
    }

    /// Since when a CLI without a title has had its chance to set one.
    fn untitled_since(&self) -> Option<u64> {
        let visible = self.title.visible_at?;
        Some(visible.max(self.cleared_at.unwrap_or(0)))
    }

    /// Is it time to replay the screen for [`Self::on_screen`]? While a progress screen or
    /// Codex's loading header holds, for a CLI that has shown no title in time, and for a Claude
    /// that is ready but for its input box.
    pub fn screen_check_due(&mut self, now_ms: u64, options: &StartupOptions) -> bool {
        if self.closed {
            return false;
        }
        let progress = self.holding() && self.seen.is_some_and(Screen::ends_by_itself);
        let untitled = !self.holding()
            && self.title.seen_at.is_none()
            && self.untitled_since().is_some_and(|at| {
                let limit = if self.codex {
                    options.untitled_notice
                } else {
                    options.title_timeout
                };
                elapsed(now_ms, at) >= limit
            });
        let unboxed = !self.codex
            && !self.boxed
            && !self.holding()
            && self
                .ready_but_for_box(options)
                .is_some_and(|at| now_ms >= at && elapsed(now_ms, at) < options.box_timeout);
        let due = (progress || self.loading || untitled || unboxed)
            && self
                .checked_ms
                .is_none_or(|at| elapsed(now_ms, at) >= options.progress_check);
        if due {
            self.checked_ms = Some(now_ms);
        }
        due
    }

    /// `screen`: what the terminal shows now.
    pub fn on_screen(&mut self, screen: &str, now_ms: u64, options: &StartupOptions) {
        if self.closed {
            return;
        }
        match detect_except(screen, self.ignored) {
            Some(Screen::Progress) => {
                if !(self.holding() && self.seen == Some(Screen::Progress)) {
                    self.seen = Some(Screen::Progress);
                    self.answered = None;
                    self.cleared_at = None;
                }
                self.active_ms = now_ms;
            }
            // Still there since the answer, or left over above the UI: the output tells.
            Some(Screen::Dialog(kind)) if self.answered == Some(kind) => {}
            Some(dialog) => {
                // Only a new sighting restarts the timeout.
                if !(self.holding() && self.seen == Some(dialog)) {
                    self.seen = Some(dialog);
                    self.answered = None;
                    self.cleared_at = None;
                    self.active_ms = now_ms;
                    self.tail.clear();
                }
            }
            // Gone. Any other dialog goes only with an answer.
            None => {
                if self.holding() && self.seen.is_some_and(Screen::ends_by_itself) {
                    self.cleared_at = Some(now_ms);
                }
            }
        }
        self.loading = self.codex && !self.ignore_loading && loading_header(screen);
        self.screen_clear = !self.blocked();
        self.boxed =
            !self.holding() && (self.boxed || (!self.codex && shows_claude_input_box(screen)));
        if self.holding() {
            self.user_ready = None;
        }
        self.slow = self.codex
            && self.screen_clear
            && self.title.seen_at.is_none()
            && self
                .untitled_since()
                .is_some_and(|at| elapsed(now_ms, at) >= options.untitled_notice);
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
        let titled = self.title.on_output(data, now_ms);
        push_tail(&mut self.tail, data);
        let text = String::from_utf8_lossy(&self.tail);
        if let Some(screen) = detect_except(&text, self.ignored) {
            // (Re)drawn: still on screen. Forget the text so a later chunk is judged on its own.
            match screen {
                Screen::Dialog(kind) if self.answered == Some(kind) => {}
                // Work started by an answer uses it up: the same question may come again.
                _ => self.answered = None,
            }
            self.seen = Some(screen);
            self.active_ms = now_ms;
            self.cleared_at = None;
            self.screen_clear = false;
            self.boxed = false;
            self.slow = false;
            self.user_ready = None;
            self.tail.clear();
            return;
        }
        let past = match self.seen {
            Some(Screen::Dialog(kind)) => self.answered == Some(kind),
            // Its clock keeps drawing and Codex has its title by then: see `on_screen`.
            Some(Screen::Progress) | None => false,
        };
        if past && (titled || visible_chars(&text) >= MIN_VISIBLE_AFTER_ANSWER) {
            self.cleared_at.get_or_insert(now_ms);
        }
        // Not at the title itself: Codex may still ask about its sandbox then.
        let settled = self
            .title
            .seen_at
            .is_some_and(|at| elapsed(now_ms, at) >= DIALOGS_AFTER_TITLE);
        if settled && !self.startup_pending && !self.holding() {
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
            // Mouse reports and the terminal's own replies are full of digits.
            let typed = !data.contains(&0x1b);
            let answers = data.iter().any(|b| match b {
                b'\r' | b'\n' => true,
                b'1'..=b'9' => typed,
                _ => false,
            });
            if answers && let Some(Screen::Dialog(kind)) = self.seen {
                self.answered = Some(kind);
                self.active_ms = now_ms;
                self.screen_clear = false;
                // Only what the agent prints from now on tells whether the dialog is gone.
                self.tail.clear();
            }
        } else if !data.contains(&b'\r') || self.loading {
        } else if self.starting_slowly() {
            // Terminal replies and pasted text carry escapes: only a typed Enter says "ready".
            if !data.contains(&0x1b) {
                self.user_ready = Some(now_ms);
            }
        } else if !self.startup_pending
            && (self.title.seen_at.is_some()
                || (self.screen_clear && (!self.codex || self.user_ready.is_some())))
        {
            // The user is working with a CLI that is ready.
            self.close();
        }
    }

    /// Claude and a Codex with a title: since when all but Claude's input box says ready.
    fn ready_but_for_box(&self, options: &StartupOptions) -> Option<u64> {
        let millis = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        let at = match self.title.seen_at {
            Some(at) => {
                let slow_start = (elapsed(at, self.started_ms) / 5).min(MAX_TITLE_SETTLE);
                at.saturating_add(millis(options.title_settle.max(slow_start)))
            }
            None if self.codex || !self.screen_clear => return None,
            None => self
                .untitled_since()?
                .saturating_add(millis(options.title_timeout)),
        };
        let settled = self
            .cleared_at
            .map_or(0, |at| at.saturating_add(millis(options.trust_settle)));
        Some(at.max(settled))
    }

    fn ready(&self, now_ms: u64, options: &StartupOptions) -> bool {
        let settling = self
            .cleared_at
            .is_some_and(|at| elapsed(now_ms, at) < options.trust_settle);
        if settling || self.loading {
            return false;
        }
        if self.codex && self.title.seen_at.is_none() {
            return self.screen_clear
                && self
                    .user_ready
                    .is_some_and(|at| elapsed(now_ms, at) >= options.trust_settle);
        }
        self.ready_but_for_box(options).is_some_and(|at| {
            // An unknown layout only costs time: the Enter still waits for the text.
            now_ms >= at && (self.codex || self.boxed || elapsed(now_ms, at) >= options.box_timeout)
        })
    }

    pub fn poll(&self, now_ms: u64, options: &StartupOptions) -> GateState {
        if self.closed {
            return GateState::Proceed;
        }
        let limit = match self.seen.filter(|_| self.holding()) {
            Some(Screen::Progress) => options.progress_timeout,
            Some(Screen::Dialog(_)) => options.trust_timeout,
            None if self.ready(now_ms, options) => return GateState::Proceed,
            None if self.codex && self.title.seen_at.is_none() => {
                let over = elapsed(now_ms, self.started_ms) >= options.untitled_timeout
                    && elapsed(now_ms, self.active_ms) >= options.trust_timeout;
                return if over {
                    GateState::Expired
                } else {
                    GateState::Wait
                };
            }
            None => options.trust_timeout,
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

/// Claude and Codex: any title they set themselves.
fn own_title(title: &str) -> bool {
    !title.trim().is_empty() && !looks_like_program(title)
}

/// Waits for the window title of a CLI that needs seconds to start and loses what was typed before
/// (OpenCode: 5 s measured with 1.19.6, much longer on its first run). [`TrustGate`] uses its
/// title and drawing times for Claude and Codex, with stricter rules than [`TitleGate::poll`].
#[derive(Debug)]
pub struct TitleGate {
    started_ms: u64,
    parser: TitleParser,
    accepts: fn(&str) -> bool,
    /// An empty title takes the earlier one back.
    clears: bool,
    seen_at: Option<u64>,
    /// Output until something visible was drawn.
    drawn: Vec<u8>,
    visible_at: Option<u64>,
}

impl TitleGate {
    pub fn opencode(now_ms: u64) -> Self {
        Self::new(now_ms, opencode_title)
    }

    fn own(now_ms: u64) -> Self {
        Self::new(now_ms, own_title)
    }

    fn new(now_ms: u64, accepts: fn(&str) -> bool) -> Self {
        Self {
            started_ms: now_ms,
            parser: TitleParser::default(),
            accepts,
            clears: false,
            seen_at: None,
            drawn: Vec::new(),
            visible_at: None,
        }
    }

    /// Returns whether `data` set a title of the CLI. An empty one after it: Codex is closing.
    pub fn on_output(&mut self, data: &[u8], now_ms: u64) -> bool {
        let accepts = self.accepts;
        let mut titled = false;
        let mut closing = false;
        self.parser.feed(data, &mut |t| {
            titled |= accepts(&t);
            closing = t.trim().is_empty();
        });
        if closing && self.clears {
            self.seen_at = None;
            titled = false;
        } else if titled {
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

    /// May the prompt go to the model shown? `chosen` as for [`shown_model`].
    pub fn model_ok(
        &self,
        shown: ShownModel,
        chosen: &str,
        now_ms: u64,
        options: &StartupOptions,
    ) -> bool {
        let waited = |limit| self.seen_at.is_none_or(|at| elapsed(now_ms, at) >= limit);
        match shown {
            ShownModel::Chosen => true,
            // Without a choice it may be what the user works with.
            ShownModel::Hosted if chosen.is_empty() => waited(options.title_timeout / 4),
            ShownModel::Hosted => false,
            ShownModel::Unclear => waited(options.title_timeout),
        }
    }

    pub fn poll(&self, now_ms: u64, options: &StartupOptions) -> GateState {
        let ready = match (self.seen_at, self.visible_at) {
            (Some(at), _) => elapsed(now_ms, at) >= options.title_settle,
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
