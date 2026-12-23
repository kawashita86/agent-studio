//! How a message is typed into a CLI so that its final Enter submits it.
//!
//! Codex takes keys that arrive fast as a paste, and an Enter shortly after them as part of it;
//! OpenCode can lose long text typed in one go. Both take a bracketed paste as what it is. Measured
//! with Codex 0.130.0 and 0.179.0 and OpenCode 1.19.6.

use std::time::Duration;

use crate::types::ProviderId;

/// Pause between the text and the `\r` of a submitted input (and the second `\r` for Claude).
pub const INPUT_SUBMIT_DELAY: Duration = Duration::from_millis(100);
/// The same pause for a Codex that gets plain keys: one short line, or more text.
const CODEX_LINE_DELAY: Duration = Duration::from_millis(400);
const CODEX_TEXT_DELAY: Duration = Duration::from_millis(1500);
/// Longer text is not "one short line".
const SHORT_LINE_BYTES: usize = 500;

const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";

/// Follows `CSI ? … 2004 … h|l` in the output: whether the program wants bracketed pastes. A
/// sequence may be split across chunks at any byte.
#[derive(Debug, Default)]
pub struct PasteMode {
    on: bool,
    /// Bytes of a sequence that may be a private mode change.
    seq: Vec<u8>,
}

impl PasteMode {
    pub fn on(&self) -> bool {
        self.on
    }

    pub fn feed(&mut self, data: &[u8]) {
        const INTRO: &[u8] = b"\x1b[?";
        const MAX_SEQ: usize = 64;
        for &b in data {
            if b == 0x1b {
                self.seq.clear();
                self.seq.push(b);
                continue;
            }
            match self.seq.len() {
                0 => {}
                n if n < INTRO.len() => {
                    if INTRO[n] == b {
                        self.seq.push(b);
                    } else {
                        self.seq.clear();
                    }
                }
                n if (b.is_ascii_digit() || b == b';') && n < MAX_SEQ => self.seq.push(b),
                _ => {
                    let paste = self.seq[INTRO.len()..]
                        .split(|c| *c == b';')
                        .any(|p| p == b"2004");
                    if paste && matches!(b, b'h' | b'l') {
                        self.on = b == b'h';
                    }
                    self.seq.clear();
                }
            }
        }
    }
}

/// What to write for `text`, and how long to wait before Enter.
pub fn typed(
    provider: ProviderId,
    text: &str,
    paste_mode: bool,
    windows: bool,
) -> (String, Duration) {
    // Codex reads the Windows console through an API that has no bracketed paste.
    let paste = paste_mode
        && match provider {
            ProviderId::Claude => false,
            ProviderId::Codex => !windows,
            ProviderId::Opencode => true,
        };
    if paste {
        // The text cannot end the paste itself.
        let inner = text.replace(PASTE_END, "");
        return (
            format!("{PASTE_START}{inner}{PASTE_END}"),
            INPUT_SUBMIT_DELAY,
        );
    }
    let delay = match provider {
        ProviderId::Codex if text.contains(['\n', '\r']) || text.len() > SHORT_LINE_BYTES => {
            CODEX_TEXT_DELAY
        }
        ProviderId::Codex => CODEX_LINE_DELAY,
        _ => INPUT_SUBMIT_DELAY,
    };
    (text.to_string(), delay)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_paste_mode_across_chunks() {
        let mut mode = PasteMode::default();
        for b in b"x\x1b[?2004h" {
            assert!(!mode.on());
            mode.feed(&[*b]);
        }
        assert!(mode.on());
        mode.feed(b"\x1b[?25l\x1b[2004l\x1b[?12004l text 2004l");
        assert!(mode.on(), "other sequences do not count");
        mode.feed(b"\x1b[?1049;2004l");
        assert!(!mode.on());
        mode.feed(b"\x1b[\x1b[?2004h");
        assert!(mode.on());
    }

    #[test]
    fn pastes_only_where_the_program_reads_it() {
        use ProviderId::{Claude, Codex, Opencode};
        let pasted = |p, windows| typed(p, "a\nb", true, windows).0 == "\x1b[200~a\nb\x1b[201~";
        assert!(pasted(Codex, false) && pasted(Opencode, false) && pasted(Opencode, true));
        assert!(!pasted(Codex, true) && !pasted(Claude, false));
        assert_eq!(
            typed(Claude, "a\nb", true, false),
            ("a\nb".into(), INPUT_SUBMIT_DELAY)
        );
        assert_eq!(
            typed(Opencode, "a", false, false),
            ("a".into(), INPUT_SUBMIT_DELAY)
        );
    }

    #[test]
    fn codex_gets_time_before_enter_when_it_cannot_be_pasted() {
        let delay = |text: &str| typed(ProviderId::Codex, text, false, false).1;
        assert_eq!(delay("hi"), CODEX_LINE_DELAY);
        assert_eq!(delay("a\nb"), CODEX_TEXT_DELAY);
        assert_eq!(delay(&"x".repeat(SHORT_LINE_BYTES + 1)), CODEX_TEXT_DELAY);
    }

    #[test]
    fn the_text_cannot_end_the_paste() {
        let (sent, _) = typed(ProviderId::Codex, "a\x1b[201~\rb", true, false);
        assert_eq!(sent, "\x1b[200~a\rb\x1b[201~");
    }
}
