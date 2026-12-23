//! Incremental reader of the OSC sequences (`ESC ] code ; text BEL|ST`) in PTY output. A sequence may
//! be split across chunks at any byte.

/// Longest sequence kept; a longer one is dropped whole.
const MAX_OSC_BYTES: usize = 4096;

#[derive(Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Escape,
    Osc,
    /// `ESC` seen inside an OSC: `\` ends it.
    OscEscape,
}

#[derive(Debug, Default)]
pub(crate) struct OscParser {
    state: State,
    buf: Vec<u8>,
    overflow: bool,
}

/// A complete OSC sequence.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Osc {
    /// OSC 0 or 2.
    Title(String),
    /// OSC 9 with a message (ConEmu's numbered forms, such as `9;4` progress, are left out).
    Notification(String),
}

impl OscParser {
    pub fn feed(&mut self, data: &[u8], found: &mut impl FnMut(Osc)) {
        for &b in data {
            match self.state {
                State::Ground => {
                    if b == 0x1b {
                        self.state = State::Escape;
                    }
                }
                State::Escape => self.after_escape(b),
                State::Osc => match b {
                    0x07 => self.finish(found),
                    0x1b => self.state = State::OscEscape,
                    // CAN and SUB cancel a sequence.
                    0x18 | 0x1a => self.state = State::Ground,
                    _ if self.buf.len() >= MAX_OSC_BYTES => self.overflow = true,
                    _ => self.buf.push(b),
                },
                State::OscEscape => {
                    if b == b'\\' {
                        self.finish(found);
                    } else {
                        self.after_escape(b);
                    }
                }
            }
        }
    }

    fn after_escape(&mut self, b: u8) {
        self.state = match b {
            b']' => {
                self.buf.clear();
                self.overflow = false;
                State::Osc
            }
            0x1b => State::Escape,
            _ => State::Ground,
        };
    }

    fn finish(&mut self, found: &mut impl FnMut(Osc)) {
        self.state = State::Ground;
        if self.overflow {
            return;
        }
        let text = String::from_utf8_lossy(&self.buf);
        let Some((code, rest)) = text.split_once(';') else {
            return;
        };
        match code {
            "0" | "2" => found(Osc::Title(rest.to_string())),
            "9" => {
                let numbered = rest
                    .split(';')
                    .next()
                    .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
                if !numbered {
                    found(Osc::Notification(rest.to_string()));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(chunks: &[&[u8]]) -> Vec<Osc> {
        let mut p = OscParser::default();
        let mut out = Vec::new();
        for c in chunks {
            p.feed(c, &mut |o| out.push(o));
        }
        out
    }

    #[test]
    fn reads_titles_and_notifications_with_either_end() {
        let got = all(&[b"x\x1b]0;Ready\x07y\x1b]2;two\x1b\\\x1b]9;hello\x07"]);
        assert_eq!(
            got,
            [
                Osc::Title("Ready".into()),
                Osc::Title("two".into()),
                Osc::Notification("hello".into())
            ]
        );
    }

    #[test]
    fn a_sequence_split_at_any_byte_is_read() {
        let bytes = "\x1b]0;⠋ Working\x1b\\".as_bytes();
        for cut in 0..=bytes.len() {
            assert_eq!(
                all(&[&bytes[..cut], &bytes[cut..]]),
                [Osc::Title("⠋ Working".into())],
                "{cut}"
            );
        }
    }

    #[test]
    fn ignores_progress_other_codes_and_over_long_text() {
        assert!(all(&[b"\x1b]9;4;1;50\x07\x1b]10;?\x07\x1b]8;;http://x\x07"]).is_empty());
        let long = [b"\x1b]0;".as_slice(), &[b'a'; 10_000], b"\x07"].concat();
        assert_eq!(all(&[&long, b"\x1b]0;ok\x07"]), [Osc::Title("ok".into())]);
    }

    #[test]
    fn a_broken_sequence_does_not_eat_the_next_one() {
        assert_eq!(
            all(&[b"\x1b]0;abc\x1b]0;next\x07"]),
            [Osc::Title("next".into())]
        );
    }
}
