//! Codex's own status, from the terminal title it sets by default: a spinner in front while it
//! works (`⠋ project`), `[ ! ] Action Required | project` while it asks, the plain title when it is
//! done. Measured with Codex 0.130.0 and 0.179.0.
//!
//! Codex gets no settings for this: any `-c` override makes current versions leave their shared
//! background server and warn about it, and the user's own title and notification settings stay.
//! A title without a spinner (their choice) means "not reported".

use super::ReportedStatus;
use super::osc::TitleParser;
use crate::overview::waiting_text::one_line;
use crate::overview::{OverviewStatus, WaitingReason};

/// What one chunk of output changed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CodexChange {
    /// The reported status is another one now (not the blinking title).
    pub status: bool,
    /// A turn ended: Codex was working or asking and is done.
    pub turn_finished: bool,
}

/// Follows the title of one Codex process.
#[derive(Debug, Default)]
pub struct CodexTitle {
    parser: TitleParser,
    status: Option<OverviewStatus>,
    /// Only a title that has shown a spinner says anything by not showing it.
    spins: bool,
    /// Something was submitted. The spinner also turns while Codex starts, which is no turn.
    submitted: bool,
    in_turn: bool,
}

impl CodexTitle {
    pub fn status(&self) -> Option<OverviewStatus> {
        self.status
    }

    /// The user or the app sent `data` to the agent.
    pub fn on_user_input(&mut self, data: &[u8]) {
        self.submitted |= data.contains(&b'\r');
    }

    pub fn feed(&mut self, data: &[u8]) -> CodexChange {
        let mut titles = Vec::new();
        self.parser.feed(data, &mut |t| titles.push(t));
        let mut change = CodexChange::default();
        for title in titles {
            let before = self.status;
            change.turn_finished |= self.on_title(&title);
            change.status |= before != self.status;
        }
        change
    }

    /// Returns whether a turn ended with this title.
    fn on_title(&mut self, title: &str) -> bool {
        let title = title.trim_start();
        if title.starts_with(|c| ('\u{2800}'..='\u{28ff}').contains(&c)) {
            self.spins = true;
            self.in_turn |= self.submitted;
            self.status = Some(OverviewStatus::Working);
        } else if title.starts_with("[ ") && title.contains(" ] Action Required") {
            self.in_turn = true;
            self.status = Some(OverviewStatus::NeedsYou);
        } else {
            self.status = self.spins.then_some(OverviewStatus::Idle);
            return std::mem::take(&mut self.in_turn);
        }
        false
    }
}

/// What the prompt on the screen asks (`rows`: the visible screen).
pub fn prompt_on_screen(rows: &[String]) -> ReportedStatus {
    let asked = rows
        .iter()
        .rposition(|r| r.trim_start().starts_with("Would you like to "));
    let (reason, text) = match asked {
        None => (WaitingReason::Other, None),
        Some(at) => {
            let below = &rows[at + 1..];
            let command = below.iter().position(|r| r.trim_start().starts_with("$ "));
            let text = match command {
                // A long command wraps over rows, up to the blank row above the options.
                Some(start) => {
                    let lines: Vec<&str> = below[start..]
                        .iter()
                        .map(|r| r.trim())
                        .take_while(|r| !r.is_empty() && !r.starts_with('›'))
                        .collect();
                    format!("Run: {}", lines.join(" ").trim_start_matches("$ "))
                }
                None => rows[at].trim().to_string(),
            };
            (WaitingReason::Permission, one_line(&text))
        }
    };
    ReportedStatus {
        status: OverviewStatus::NeedsYou,
        waiting_reason: Some(reason),
        waiting_text: text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use OverviewStatus::{Idle, NeedsYou, Working};

    fn title(t: &str) -> Vec<u8> {
        format!("\x1b]0;{t}\x07").into_bytes()
    }

    /// The titles Codex 0.179.0 set for one approved turn (0.130.0 has no session name in them).
    #[test]
    fn a_turn_with_an_approval() {
        let mut c = CodexTitle::default();
        c.feed(&title("gproj"));
        assert_eq!(c.status(), None, "not known to use a spinner yet");
        c.feed(&title("⠋ gproj"));
        assert_eq!(c.status(), Some(Working));
        // Starting up is not a turn.
        assert!(!c.feed(&title("gproj")).turn_finished);
        assert_eq!(c.status(), Some(Idle));

        c.on_user_input(b"\x1b[200~do it\x1b[201~");
        c.on_user_input(b"\r");
        assert!(c.feed(&title("⠙ gproj")).status);
        assert_eq!(c.feed(&title("⠹ do it | gproj")), CodexChange::default());
        assert!(
            c.feed(&title("[ ! ] Action Required | do it | gproj"))
                .status
        );
        assert_eq!(c.status(), Some(NeedsYou));
        // The blinking title changes nothing.
        assert_eq!(
            c.feed(&title("[ . ] Action Required | do it | gproj")),
            CodexChange::default()
        );
        assert!(!c.feed(&title("⠋ do it | gproj")).turn_finished);
        let end = c.feed(&title("do it | gproj"));
        assert!(end.turn_finished && end.status);
        assert_eq!(c.status(), Some(Idle));
        assert!(!c.feed(&title("do it | gproj")).turn_finished);
    }

    #[test]
    fn a_title_without_a_spinner_is_not_reported() {
        let mut c = CodexTitle::default();
        c.on_user_input(b"\r");
        c.feed(&title("my-project"));
        c.feed(&title("[draft] Action Required notes"));
        assert_eq!(c.status(), None);
        c.feed(&title("[ ! ] Action Required | x"));
        assert_eq!(c.status(), Some(NeedsYou));
        c.feed(&title("my-project"));
        assert_eq!(c.status(), None);
    }

    fn asked(screen: &str) -> (Option<WaitingReason>, Option<String>) {
        let rows: Vec<String> = screen.lines().map(str::to_string).collect();
        let s = prompt_on_screen(&rows);
        (s.waiting_reason, s.waiting_text)
    }

    #[test]
    fn reads_the_command_from_the_approval_on_the_screen() {
        let screen = "› APPROVE please\n\n  Would you like to run the following command?\n\n  Environment: local\n\n  \
            Reason: May I touch /etc/zz?\n\n  $ touch /etc/zz &&\n    ls\n\n› 1. Yes, proceed (y)\n  3. No (esc)";
        assert_eq!(
            asked(screen),
            (
                Some(WaitingReason::Permission),
                Some("Run: touch /etc/zz && ls".into())
            )
        );
        assert_eq!(
            asked("  Would you like to make the following edits?\n\n› 1. Yes"),
            (
                Some(WaitingReason::Permission),
                Some("Would you like to make the following edits?".into())
            )
        );
        assert_eq!(asked("Pick a colour"), (Some(WaitingReason::Other), None));
    }
}
