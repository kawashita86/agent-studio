//! How a message is typed into a CLI so that its final Enter submits it.
//!
//! Codex takes keys that arrive fast as a paste, and an Enter shortly after them as part of it;
//! OpenCode can lose long text typed in one go. Both take a bracketed paste as what it is. Measured
//! with Codex 0.130.0 and 0.179.0 and OpenCode 1.19.6.
//!
//! A program that reads slowly still takes text and Enter as one paste, so the Enter waits for
//! the text to show on the screen ([`echo_needle`], [`echo_count`]). It may even then be ignored
//! or become a line break, so afterwards the text must have left the input box ([`text_in_input`]).

use std::time::Duration;

use super::startup::model_row;
use crate::types::ProviderId;

/// Pause between the text and the `\r` of a submitted input.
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

/// Letters and digits of an echo that are looked for on the screen.
const NEEDLE_CHARS: usize = 10;

/// Only letters and digits: a terminal UI wraps, indents and frames what is typed.
fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Everything but the whitespace, for a text without letters or digits.
fn dense(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// What shows that `text` arrived: the end of its last non-empty line. `None` when it is all
/// whitespace.
pub fn echo_needle(text: &str) -> Option<String> {
    let last = text.lines().rfind(|l| !l.trim().is_empty())?;
    let line = Some(squash(last))
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| dense(last));
    let skip = line.chars().count().saturating_sub(NEEDLE_CHARS);
    Some(line.chars().skip(skip).collect()).filter(|n: &String| !n.is_empty())
}

/// How often `screen` shows the typed text: the needle, or the placeholder a CLI draws for a
/// paste. An echo is a count higher than before the typing.
pub fn echo_count(screen: &str, needle: &str) -> usize {
    if !needle.chars().any(char::is_alphanumeric) {
        return dense(screen).matches(needle).count();
    }
    let screen = squash(screen);
    let numbered = screen
        .match_indices("pasted")
        .filter(|(at, m)| screen[at + m.len()..].starts_with(|c: char| c.is_ascii_digit()))
        .count();
    screen.matches(needle).count()
        + screen.matches("pastedtext").count()
        + screen.matches("pastedcontent").count()
        + numbered
}

/// How to tell that a text about to be typed has arrived.
pub struct Expected<'a> {
    provider: ProviderId,
    text: &'a str,
    needle: String,
    count: usize,
    in_box: bool,
}

impl<'a> Expected<'a> {
    /// `screen`: before the typing. `None` when nothing of `text` can show.
    pub fn new(screen: &str, provider: ProviderId, text: &'a str) -> Option<Self> {
        let needle = echo_needle(text)?;
        Some(Self {
            provider,
            text,
            count: echo_count(screen, &needle),
            in_box: stands_in_input(screen, provider, text, &needle),
            needle,
        })
    }

    /// Shown once more than before, or new in the input box (an older copy may scroll away).
    pub fn shows(&self, screen: &str) -> bool {
        echo_count(screen, &self.needle) > self.count
            || (!self.in_box && stands_in_input(screen, self.provider, self.text, &self.needle))
    }
}

/// [`text_in_input`], and also a text too short for it that is all the box holds: enough to say
/// that it arrived, not to press Enter again.
fn stands_in_input(screen: &str, provider: ProviderId, text: &str, needle: &str) -> bool {
    if text_in_input(screen, provider, text) {
        return true;
    }
    let rows: Vec<&str> = screen.lines().collect();
    match provider {
        ProviderId::Claude | ProviderId::Codex => rows
            .iter()
            .rev()
            .find_map(|row| after_marker(row))
            .is_some_and(|content| {
                let content = content.trim_end_matches(['\u{2502}', '\u{2503}', '|', ' ']);
                dense(content).to_lowercase() == dense(text).to_lowercase()
            }),
        ProviderId::Opencode => in_opencode_box(&rows, needle),
    }
}

/// Is Claude's input box on the screen: its `>` under a rule or the edge of a box, and no option
/// of a question (`> 1. Yes`)?
pub fn shows_claude_input_box(screen: &str) -> bool {
    let rule = |row: &str| {
        row.trim_start().starts_with([
            '\u{2500}', '\u{2501}', '\u{256d}', '\u{250c}', '\u{250f}', '\u{2554}', '\u{2550}',
        ])
    };
    let numbered = |content: &str| {
        let content = content.trim_start();
        let rest = content.trim_start_matches(|c: char| c.is_ascii_digit());
        rest.len() < content.len() && rest.starts_with('.')
    };
    let rows: Vec<&str> = screen.lines().collect();
    rows.windows(2)
        .any(|w| rule(w[0]) && after_marker(w[1]).is_some_and(|c| !numbered(c)))
}

/// Least letters and digits by which a text is recognised in the input box.
const BOX_MIN_CHARS: usize = 3;
/// A first line at least this long is recognised by this much of its start.
const BOX_CHARS: usize = 20;

/// Is `text`, typed before, still in the input box of the replayed `screen`? Only letters and
/// digits are compared. `false` when in doubt: an Enter pressed for nothing may answer something.
pub fn text_in_input(screen: &str, provider: ProviderId, text: &str) -> bool {
    let all = squash(text);
    if all.chars().count() < BOX_MIN_CHARS {
        return false;
    }
    let rows: Vec<&str> = screen.lines().collect();
    match provider {
        ProviderId::Claude | ProviderId::Codex => in_marked_box(&rows, text),
        ProviderId::Opencode => {
            let mut needle = echo_needle(text).unwrap_or_default();
            if needle.chars().count() < BOX_MIN_CHARS {
                let skip = all.chars().count().saturating_sub(NEEDLE_CHARS);
                needle = all.chars().skip(skip).collect();
            }
            in_opencode_box(&rows, &needle)
        }
    }
}

/// The content of a row of an input box of Claude or Codex: what follows its `>` marker, after an
/// optional border.
fn after_marker(row: &str) -> Option<&str> {
    let row = row.trim_start();
    let row = row
        .strip_prefix(['\u{2502}', '\u{2503}', '|', '\u{258c}'])
        .unwrap_or(row)
        .trim_start();
    row.strip_prefix(['\u{276f}', '\u{203a}', '>'])
}

/// Claude and Codex: the input box is the last marked row (earlier ones are the conversation).
fn in_marked_box(rows: &[&str], text: &str) -> bool {
    let found = rows
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, row)| Some((at, after_marker(row)?)));
    let Some((at, content)) = found else {
        return false;
    };
    let shown = squash(content);
    if shown.starts_with("pastedtext") || shown.starts_with("pastedcontent") {
        return true;
    }
    let line = text
        .lines()
        .map(squash)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    let length = line.chars().count();
    let start: String = line.chars().take(BOX_CHARS).collect();
    if shown == line || (length >= BOX_CHARS && shown.starts_with(&start)) {
        return true;
    }
    // Wrapped: the rows below continue what this one starts.
    if shown.chars().count() < BOX_MIN_CHARS.min(length) || !line.starts_with(&shown) {
        return false;
    }
    let joined: String = rows[at..]
        .iter()
        .enumerate()
        .map(|(n, row)| squash(if n == 0 { content } else { row }))
        .collect();
    joined.starts_with(&start)
}

/// OpenCode: the input box is what stands right above the model it shows.
fn in_opencode_box(rows: &[&str], needle: &str) -> bool {
    let Some(model) = rows.iter().rposition(|r| model_row(r).is_some()) else {
        return false;
    };
    let border = rows[model]
        .trim_start()
        .chars()
        .next()
        .filter(|c| !c.is_alphanumeric());
    let mut inside: Vec<&str> = rows[..model]
        .iter()
        .rev()
        .take_while(|r| match border {
            Some(border) => r.trim_start().starts_with(border),
            None => !r.trim().is_empty(),
        })
        .copied()
        .collect();
    inside.reverse();
    // The needle, or the placeholder of a paste.
    echo_count(&inside.concat(), needle) > 0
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
    fn the_needle_is_the_end_of_the_last_line() {
        assert_eq!(echo_needle("do it").as_deref(), Some("doit"));
        assert_eq!(
            echo_needle("first\nFix the Login-Bug, please!\n\n  ").as_deref(),
            Some("nbugplease")
        );
        assert_eq!(
            echo_needle("caf\u{e9} \u{c9}T\u{c9}").as_deref(),
            Some("caf\u{e9}\u{e9}t\u{e9}")
        );
        for nothing in ["", "  \n "] {
            assert_eq!(echo_needle(nothing), None, "{nothing:?}");
        }
        assert_eq!(echo_needle("?!").as_deref(), Some("?!"));
        assert_eq!(echo_needle("text\n- - -").as_deref(), Some("---"));
        assert_eq!(echo_count("> ? !\n?!", "?!"), 2);
    }

    #[test]
    fn a_typed_text_is_seen_by_its_echo_or_new_in_the_box() {
        use ProviderId::Claude;
        let empty = screen(">", "");
        for text in ["do it", "y", "?", "\u{1f44d}"] {
            let expected = Expected::new(&empty, Claude, text).unwrap();
            assert!(!expected.shows(&empty), "{text:?}");
            assert!(expected.shows(&screen(">", text)), "{text:?}");
        }
        // A hint with the same letters goes away as the text comes.
        let hint = "\u{2500}\u{2500}\n> \n ? for shortcuts";
        let expected = Expected::new(hint, Claude, "s").unwrap();
        assert!(expected.shows("\u{2500}\u{2500}\n> s\n"));
        // The older copy scrolls away as the new one arrives.
        let expected = Expected::new("> do it\n> ", Claude, "do it").unwrap();
        assert!(expected.shows("> do it"));
        assert!(Expected::new(&empty, Claude, " \n").is_none());
    }

    #[test]
    fn knows_claudes_input_box() {
        use crate::overview::permission_prompt::render_rows;
        for shown in [
            "\u{2500}\u{2500}\u{2500}\n\u{276f} \n\u{2500}\u{2500}\u{2500}",
            "\u{2500}\u{2500} my-agent \u{2500}\u{2500}\n> Try \"x\"",
            "\u{256d}\u{2500}\u{2500}\u{256e}\n\u{2502} > \u{2502}",
        ] {
            assert!(shows_claude_input_box(shown), "{shown:?}");
        }
        for other in [
            "Welcome\n > Try",
            "\u{2500}\u{2500}\u{2500}\n \u{276f} 1. Yes, I trust this folder",
            "\u{2500}\u{2500}\u{2500}\n\n\u{276f} ",
            "\u{2500}\u{2500}\u{2500}\n Do you trust this folder?",
        ] {
            assert!(!shows_claude_input_box(other), "{other:?}");
        }
        let real =
            include_bytes!("../overview/permission_prompt/fixtures/claude-2.1.326-idle-prompt.bin");
        let rows = render_rows(real, 120, 40).join("\n");
        assert!(shows_claude_input_box(&rows), "{rows}");
    }

    #[test]
    fn counts_wrapped_and_framed_echoes_and_paste_placeholders() {
        let needle = "loginbugx1";
        assert_eq!(
            echo_count("> fix the login \u{2502}\n\u{2502}  bug x1", needle),
            1
        );
        assert_eq!(echo_count("LOGIN BUG X1 ... login bug x1", needle), 2);
        assert_eq!(echo_count("nothing here", needle), 0);
        for placeholder in [
            "[Pasted text #1 +3 lines]",
            "[Pasted Content 1024 chars]",
            "[Pasted ~3 lines]",
        ] {
            assert_eq!(echo_count(placeholder, needle), 1, "{placeholder}");
        }
        assert_eq!(echo_count("I pasted it", needle), 0);
    }

    #[test]
    fn the_text_cannot_end_the_paste() {
        let (sent, _) = typed(ProviderId::Codex, "a\x1b[201~\rb", true, false);
        assert_eq!(sent, "\x1b[200~a\rb\x1b[201~");
    }

    /// A screen of Claude or Codex: an earlier message, then the input box holding `content`.
    fn screen(marker: &str, content: &str) -> String {
        [
            "> do the earlier thing",
            "",
            "\u{25cf} Sure. As quoted:",
            "> do it",
            "",
            "\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}",
            &format!("{marker} {content}"),
            "\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}",
            "  ? for shortcuts",
        ]
        .join("\n")
    }

    #[test]
    fn finds_a_text_in_the_input_box_of_claude_and_codex() {
        use ProviderId::{Claude, Codex};
        let long = "please refactor the authentication module\nand add tests";
        for marker in ["\u{276f}", "\u{203a}", ">", "\u{2502} >"] {
            for provider in [Claude, Codex] {
                let holds = |content: &str, text: &str| {
                    text_in_input(&screen(marker, content), provider, text)
                };
                assert!(holds("do it", "do it"));
                assert!(holds("do it  \u{2502}", "do it\nand more"));
                assert!(holds("/rename My Agent", "/rename My Agent"));
                assert!(holds("please refactor the authentication", long));
                // Wrapped by a narrow window.
                assert!(holds("please refactor\n  the authentication module", long));
                assert!(holds("do i\n  t", "do it"));
                assert!(holds("[Pasted text #1 +3 lines]", long));
                assert!(holds("[Pasted Content 1200 chars]", long));
                // Empty, or holding something else.
                assert!(!holds("", "do it"));
                assert!(!holds("Try \"refactor the tests\"", "try it"));
                assert!(!holds("fix lint errors", "fix"));
                assert!(!holds("Ask Codex to do anything", long));
                assert!(!holds("ok", "ok"), "too short to tell");
            }
        }
        let dialog = "> do it\n Do you want to proceed?\n \u{276f} 1. Yes\n   2. No";
        assert!(!text_in_input(dialog, Claude, "do it"));
        assert!(!text_in_input("no box here: do it", Codex, "do it"));
    }

    #[test]
    fn finds_a_text_above_the_model_of_opencode() {
        let bordered = |content: &str, model: &str| {
            format!(
                "  \u{2503}\n  \u{2503}  fix the login bug\n  \u{2503}\n     \u{25a3} Build \u{b7} m2 \u{b7} 343ms\n\n  \u{2503}\n  \u{2503}  {content}\n  \u{2503}\n  \u{2503}  Build \u{b7} {model}\n  \u{2579}\u{2580}\u{2580}\u{2580}"
            )
        };
        let holds = |screen: &str, text: &str| text_in_input(screen, ProviderId::Opencode, text);
        let text = "fix the login bug";
        assert!(holds(&bordered("fix the login bug", "m2 mock"), text));
        assert!(holds(
            &bordered("fix the login\n  \u{2503}  bug", "m2 mock"),
            text
        ));
        assert!(holds(&bordered(text, "mock-model (unavailable)"), text));
        assert!(holds(
            &bordered("[Pasted ~3 lines]", "m2 mock"),
            "a\nb\nlonger c"
        ));
        assert!(
            !holds(&bordered("", "m2 mock"), text),
            "only in the transcript"
        );
        assert!(!holds(&bordered(text, "No provider selected"), text));
        let plain = "fix the login bug\n\nAsk anything\n\nBuild \u{b7} m2 mock";
        assert!(!holds(plain, text));
        assert!(holds("\nfix the login bug\nBuild \u{b7} m2 mock", text));
        assert!(!holds("fix the login bug", text), "no model row");
    }
}
