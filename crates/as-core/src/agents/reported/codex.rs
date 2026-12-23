//! Codex's own status. It is started with [`config_args`], so its terminal title reads `Ready`,
//! `⠋ Working` or `[ ! ] Action Required`, and an OSC 9 notification says what it asks.
//! Measured with Codex 0.130.0 and 0.179.0. An unknown title means "not reported".

use super::ReportedStatus;
use super::osc::{Osc, OscParser};
use crate::overview::waiting_text::one_line;
use crate::overview::{OverviewStatus, WaitingReason};

/// `-c` overrides of an interactive Codex (nothing is written to the user's files). TOML single
/// quotes: the arguments also pass through a login shell and, on Windows, `cmd.exe` shims.
pub fn config_args() -> impl Iterator<Item = String> {
    [
        "tui.terminal_title=['spinner','status']",
        "tui.notifications=['approval-requested','plan-mode-prompt','async-question']",
        "tui.notification_method='osc9'",
        "tui.notification_condition='always'",
    ]
    .into_iter()
    .flat_map(|v| ["-c".to_string(), v.to_string()])
}

/// What one chunk of output changed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CodexChange {
    /// The reported status is another one now (not the blinking title).
    pub status: bool,
    /// A turn ended: Codex was working or asking and is `Ready` again.
    pub turn_finished: bool,
}

/// Follows the title and notifications of one Codex process.
#[derive(Debug, Default)]
pub struct CodexTitle {
    parser: OscParser,
    status: Option<ReportedStatus>,
    /// Text of the last notification, until the prompt it announced is over.
    notice: Option<String>,
    in_turn: bool,
}

enum Title {
    Ready,
    /// Starting the CLI up: working, but not a turn.
    Starting,
    Working,
    ActionRequired,
    Unknown,
}

fn read_title(title: &str) -> Title {
    let spinner = |c: char| ('\u{2800}'..='\u{28ff}').contains(&c);
    let title = title.trim();
    let text = title.trim_start_matches(spinner).trim();
    if text.starts_with('[') && text.ends_with("Action Required") {
        return Title::ActionRequired;
    }
    match text {
        "Ready" => Title::Ready,
        "Starting" => Title::Starting,
        "Working" | "Thinking" => Title::Working,
        _ if title.starts_with(spinner) => Title::Working,
        _ => Title::Unknown,
    }
}

/// Reason and one-line text of a prompt, from the notification that announced it.
fn prompt_of(notice: Option<&str>) -> (WaitingReason, Option<String>) {
    let Some(notice) = notice else {
        return (WaitingReason::Other, None);
    };
    let (reason, text) = if let Some(cmd) = notice.strip_prefix("Approval requested: ") {
        (WaitingReason::Permission, format!("Run: {cmd}"))
    } else if let Some(file) = notice.strip_prefix("Codex wants to edit ") {
        (WaitingReason::Permission, format!("Edit {file}"))
    } else if notice.starts_with("Approval requested") {
        (WaitingReason::Permission, notice.to_string())
    } else if let Some(q) = notice
        .strip_prefix("Question: ")
        .or_else(|| notice.strip_prefix("Plan mode prompt: "))
    {
        (WaitingReason::Question, q.to_string())
    } else {
        (WaitingReason::Other, notice.to_string())
    };
    (reason, one_line(&text))
}

impl CodexTitle {
    pub fn status(&self) -> Option<&ReportedStatus> {
        self.status.as_ref()
    }

    pub fn feed(&mut self, data: &[u8]) -> CodexChange {
        let mut found = Vec::new();
        self.parser.feed(data, &mut |o| found.push(o));
        let mut change = CodexChange::default();
        for osc in found {
            let before = self.status.clone();
            match osc {
                Osc::Notification(text) => {
                    self.notice = Some(text);
                    // A second prompt while the title already asks.
                    if self.asking() {
                        self.status = Some(self.needs_you());
                    }
                }
                Osc::Title(title) => change.turn_finished |= self.on_title(&title),
            }
            change.status |= before != self.status;
        }
        change
    }

    fn asking(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|s| s.status == OverviewStatus::NeedsYou)
    }

    fn needs_you(&self) -> ReportedStatus {
        let (reason, text) = prompt_of(self.notice.as_deref());
        ReportedStatus {
            status: OverviewStatus::NeedsYou,
            waiting_reason: Some(reason),
            waiting_text: text,
        }
    }

    /// Returns whether a turn ended with this title.
    fn on_title(&mut self, title: &str) -> bool {
        let title = read_title(title);
        // The prompt is over: its text must not describe a later one.
        if self.asking() && !matches!(title, Title::ActionRequired) {
            self.notice = None;
        }
        let mut finished = false;
        self.status = match title {
            Title::Ready => {
                finished = std::mem::take(&mut self.in_turn);
                self.notice = None;
                Some(ReportedStatus::plain(OverviewStatus::Idle))
            }
            Title::Starting => Some(ReportedStatus::plain(OverviewStatus::Working)),
            Title::Working => {
                self.in_turn = true;
                Some(ReportedStatus::plain(OverviewStatus::Working))
            }
            Title::ActionRequired => {
                self.in_turn = true;
                Some(self.needs_you())
            }
            Title::Unknown => None,
        };
        finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(t: &str) -> Vec<u8> {
        format!("\x1b]0;{t}\x07").into_bytes()
    }

    fn status(c: &CodexTitle) -> Option<(OverviewStatus, Option<WaitingReason>, Option<&str>)> {
        c.status()
            .map(|s| (s.status, s.waiting_reason, s.waiting_text.as_deref()))
    }

    /// The bytes Codex 0.179.0 wrote for one approved turn.
    #[test]
    fn a_turn_with_an_approval() {
        use OverviewStatus::{Idle, NeedsYou, Working};
        let mut c = CodexTitle::default();
        assert!(!c.feed(&title("Ready")).turn_finished);
        c.feed(&title("⠋ Starting"));
        assert_eq!(status(&c), Some((Working, None, None)));
        // Start-up is not a turn.
        assert!(!c.feed(&title("Ready")).turn_finished);
        assert_eq!(status(&c), Some((Idle, None, None)));

        c.feed(&title("⠙ Working"));
        c.feed(b"\x1b]9;Approval requested: touch /etc/zz\x07");
        assert_eq!(status(&c), Some((Working, None, None)));
        assert!(c.feed(&title("[ . ] Action Required")).status);
        let asked = Some((
            NeedsYou,
            Some(WaitingReason::Permission),
            Some("Run: touch /etc/zz"),
        ));
        assert_eq!(status(&c), asked);
        // The blinking title changes nothing.
        assert_eq!(
            c.feed(&title("[ ! ] Action Required")),
            CodexChange::default()
        );
        assert!(!c.feed(&title("⠋ Working")).turn_finished);
        // A later prompt without a notification has no stale text.
        c.feed(&title("[ . ] Action Required"));
        assert_eq!(
            status(&c),
            Some((NeedsYou, Some(WaitingReason::Other), None))
        );
        c.feed(&title("⠋ Thinking"));
        let end = c.feed(&title("Ready"));
        assert!(end.turn_finished && end.status);
        assert!(!c.feed(&title("Ready")).turn_finished);
    }

    #[test]
    fn notification_texts() {
        use WaitingReason::{Other, Permission, Question};
        for (notice, reason, text) in [
            ("Codex wants to edit a.rs", Permission, "Edit a.rs"),
            (
                "Approval requested by github",
                Permission,
                "Approval requested by github",
            ),
            ("Question: Which colour?", Question, "Which colour?"),
            ("Plan mode prompt: Scope", Question, "Scope"),
            ("something\u{1}new", Other, "something new"),
        ] {
            assert_eq!(
                prompt_of(Some(notice)),
                (reason, Some(text.to_string())),
                "{notice}"
            );
        }
        let long = format!("Question: {}", "a".repeat(900));
        assert_eq!(prompt_of(Some(&long)).1.unwrap().chars().count(), 200);
    }

    #[test]
    fn unknown_titles_are_not_reported() {
        let mut c = CodexTitle::default();
        c.feed(&title("Ready"));
        c.feed(&title("my-project"));
        assert_eq!(c.status(), None);
        c.feed(&title("⠋ Compacting"));
        assert_eq!(status(&c), Some((OverviewStatus::Working, None, None)));
    }
}
