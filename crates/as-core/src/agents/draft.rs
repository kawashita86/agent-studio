//! What the user's terminal sends: keys, or the terminal's own replies and reports. From the keys,
//! whether the CLI's input box may hold text the user has not sent ([`Draft`]), so that nothing of
//! the app is typed into it.

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Esc,
    /// After `ESC [`: the private marker (`<?>=`, or 0), the number so far and a `$` seen.
    Csi {
        private: u8,
        number: Option<u32>,
        dollar: bool,
    },
    /// X10 mouse report: bytes still to skip.
    Mouse(u8),
    Ss3,
    /// After `ESC ]` or `ESC P`: a reply only if the next byte fits, else Alt and that key.
    StrStart {
        dcs: bool,
    },
    /// OSC or DCS string; `esc`: maybe its terminator.
    Str {
        esc: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    /// A character of the text (also a pasted line break).
    Char(u8),
    Enter,
    Erase,
    /// Ctrl-C, Ctrl-U.
    Clear,
    /// History or completion: the box may hold anything.
    Recall,
    /// Any other key.
    Other,
}

/// Splits the terminal's input into keys and replies. Sequences may be split across calls.
#[derive(Debug, Default)]
pub struct Scanner {
    state: State,
    /// Inside a bracketed paste.
    paste: bool,
}

impl Scanner {
    /// Is there anything of the user in `data`, or part of a sequence split across calls (which
    /// must stay in order with its other part)? `false`: only whole replies and reports.
    pub fn has_keys(&mut self, data: &[u8]) -> bool {
        // A lone Escape before another sequence was a key of its own.
        let continued =
            self.state != State::Ground && !(self.state == State::Esc && data.starts_with(b"\x1b"));
        let mut keys = false;
        self.scan(data, |_| keys = true);
        keys || continued || self.state != State::Ground
    }

    fn scan(&mut self, data: &[u8], mut key: impl FnMut(Key)) {
        for &b in data {
            self.byte(b, &mut key);
        }
    }

    fn byte(&mut self, b: u8, key: &mut impl FnMut(Key)) {
        let csi = State::Csi {
            private: 0,
            number: None,
            dollar: false,
        };
        match self.state {
            State::Ground => self.ground(b, key),
            State::Esc => match b {
                b'[' => self.state = csi,
                b'O' => self.state = State::Ss3,
                b']' => self.state = State::StrStart { dcs: false },
                b'P' => self.state = State::StrStart { dcs: true },
                0x1b => {}
                // Alt+Enter: a line break in the box.
                b'\r' | b'\n' => {
                    self.state = State::Ground;
                    key(Key::Char(b'\n'));
                }
                _ => {
                    self.state = State::Ground;
                    key(Key::Other);
                    self.ground(b, key);
                }
            },
            State::Csi {
                private,
                number,
                dollar,
            } => match b {
                b'0'..=b'9' => {
                    let digit = u32::from(b - b'0');
                    self.state = State::Csi {
                        private,
                        number: Some(number.unwrap_or(0).saturating_mul(10).saturating_add(digit)),
                        dollar,
                    };
                }
                b'<' | b'=' | b'>' | b'?' => {
                    self.state = State::Csi {
                        private: b,
                        number,
                        dollar,
                    };
                }
                b';' | b':' => {
                    self.state = State::Csi {
                        private,
                        number: None,
                        dollar,
                    };
                }
                b' '..=b'/' => {
                    self.state = State::Csi {
                        private,
                        number,
                        dollar: dollar || b == b'$',
                    };
                }
                0x40..=0x7e => {
                    self.state = State::Ground;
                    self.end_csi(b, private, number, dollar, key);
                }
                _ => {
                    self.state = State::Ground;
                    self.ground(b, key);
                }
            },
            State::Mouse(left) => {
                // UTF-8 coordinates have continuation bytes.
                if b & 0xc0 != 0x80 {
                    self.state = match left {
                        0 | 1 => State::Ground,
                        _ => State::Mouse(left - 1),
                    };
                }
            }
            State::Ss3 => {
                self.state = State::Ground;
                match b {
                    b'A' | b'B' => key(Key::Recall),
                    0x1b => self.state = State::Esc,
                    b'C' | b'D' | b'F' | b'H' | b'M' | b'P'..=b'S' => key(Key::Other),
                    // No key known: maybe Escape, then "O" and this typed.
                    _ => key(Key::Recall),
                }
            }
            State::StrStart { dcs } => {
                let reply = b.is_ascii_digit() || (dcs && b">!$+".contains(&b));
                if reply {
                    self.state = State::Str { esc: false };
                } else {
                    self.state = State::Ground;
                    key(Key::Other);
                    self.ground(b, key);
                }
            }
            State::Str { esc } => match b {
                0x07 => self.state = State::Ground,
                b'\\' if esc => self.state = State::Ground,
                0x1b => self.state = State::Str { esc: true },
                // Replies hold no control characters: this was typed.
                0x00..=0x1f => {
                    self.state = State::Ground;
                    self.ground(b, key);
                }
                _ => self.state = State::Str { esc: false },
            },
        }
    }

    fn end_csi(
        &mut self,
        last: u8,
        private: u8,
        number: Option<u32>,
        dollar: bool,
        key: &mut impl FnMut(Key),
    ) {
        let bare = private == 0 && number.is_none();
        match last {
            // Focus.
            b'I' | b'O' if bare => {}
            // Mouse.
            b'M' if bare => self.state = State::Mouse(3),
            b'M' | b'm' => {}
            // Cursor position, device attributes, mode, status, window and keyboard replies.
            b'R' if number.is_some() => {}
            b'c' if private != 0 => {}
            b'y' if dollar => {}
            b'n' | b't' => {}
            b'u' if private == b'?' => {}
            b'~' if number == Some(200) => {
                self.paste = true;
                key(Key::Other);
            }
            b'~' if number == Some(201) => {
                self.paste = false;
                key(Key::Other);
            }
            b'A' | b'B' if bare => key(Key::Recall),
            _ => key(Key::Other),
        }
    }

    fn ground(&mut self, b: u8, key: &mut impl FnMut(Key)) {
        match b {
            0x1b => self.state = State::Esc,
            // A UTF-8 continuation byte: its first byte was counted.
            0x80..=0xbf => key(Key::Other),
            _ if self.paste => key(Key::Char(b)),
            b'\r' => key(Key::Enter),
            0x03 | 0x15 => key(Key::Clear),
            0x08 | 0x7f => key(Key::Erase),
            // Tab, Ctrl-N, Ctrl-P, Ctrl-R, Ctrl-Y.
            b'\t' | 0x0e | 0x10 | 0x12 | 0x19 => key(Key::Recall),
            b'\n' => key(Key::Char(b)),
            0x00..=0x1f => key(Key::Other),
            _ => key(Key::Char(b)),
        }
    }
}

/// The text in the input box that the user has not sent, as far as their keys tell. When in doubt
/// it is not empty.
#[derive(Debug, Default)]
pub struct Draft {
    scanner: Scanner,
    chars: usize,
    unknown: bool,
    /// The last character is `\`: Claude takes the Enter after it as a line break.
    backslash: bool,
}

impl Draft {
    /// `counts`: false for keys that answer a question; they are no text.
    pub fn feed(&mut self, data: &[u8], counts: bool) {
        let Self {
            scanner,
            chars,
            unknown,
            backslash,
        } = self;
        scanner.scan(data, |key| {
            if !counts {
                return;
            }
            match key {
                Key::Char(c) => {
                    *chars += 1;
                    *backslash = c == b'\\';
                }
                Key::Enter if *backslash => *backslash = false,
                Key::Enter | Key::Clear => {
                    *chars = 0;
                    *unknown = false;
                    *backslash = false;
                }
                Key::Erase => {
                    *chars = chars.saturating_sub(1);
                    *backslash = false;
                }
                Key::Recall => *unknown = true,
                Key::Other => {}
            }
        });
    }

    /// The app submitted the box, with whatever the user had typed in it.
    pub fn clear(&mut self) {
        self.chars = 0;
        self.unknown = false;
        self.backslash = false;
    }

    pub fn is_empty(&self) -> bool {
        self.chars == 0 && !self.unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(chunks: &[&str]) -> Draft {
        let mut d = Draft::default();
        for c in chunks {
            d.feed(c.as_bytes(), true);
        }
        d
    }

    fn empty(chunks: &[&str]) -> bool {
        draft(chunks).is_empty()
    }

    #[test]
    fn typed_and_pasted_text_is_a_draft_until_sent_or_cleared() {
        assert!(empty(&[]));
        assert!(!empty(&["d"]));
        assert!(!empty(&["\u{e9}"]));
        assert!(empty(&["\u{e9}", "\x7f"]), "one character, one backspace");
        assert!(!empty(&["ab\x08"]));
        assert!(empty(&["ab\x7f\x7f\x7f"]));
        for end in ["\r", "\x03", "\x15"] {
            assert!(empty(&["hello", end]), "{end:?}");
        }
        assert!(!empty(&["\n"]), "Shift+Enter");
        assert!(!empty(&["a\x1b\r"]), "Alt+Enter");
        assert!(!empty(&["a\\", "\r"]), "a line break for Claude");
        assert!(empty(&["a\\", "\r", "\r"]));
        assert!(!empty(&["\x1b[200~one\rtwo\x1b[201~"]));
        assert!(!empty(&["\x1b[200~\r\x1b[201~"]));
        assert!(empty(&["\x1b[200~one\x1b[201~", "\r"]));
    }

    #[test]
    fn recalled_text_only_ends_with_enter_or_clear() {
        for recall in ["\x1b[A", "\x1b[B", "\x1bOA", "\x1bOB", "\t", "\x12"] {
            assert!(!empty(&[recall]), "{recall:?}");
            assert!(!empty(&[recall, "\x7f\x7f"]), "{recall:?}");
            assert!(empty(&[recall, "\r"]), "{recall:?}");
            assert!(empty(&[recall, "\x03"]), "{recall:?}");
        }
    }

    const REPLIES: [&str; 15] = [
        "\x1b[I",
        "\x1b[O",
        "\x1b[<0;12;3M",
        "\x1b[<0;12;3m",
        "\x1b[M !!",
        "\x1b[12;40R",
        "\x1b[?1;2c",
        "\x1b[>0;276;0c",
        "\x1b[?2004;2$y",
        "\x1b[0n",
        "\x1b]10;rgb:ffff/ffff/ffff\x07",
        "\x1b]11;rgb:0/0/0\x1b\\",
        "\x1bP1$r0m\x1b\\",
        "\x1bP>|xterm.js(5.5.0)\x1b\\",
        "\x1b[?0u",
    ];

    #[test]
    fn replies_and_reports_are_no_keys_even_when_split() {
        for reply in REPLIES {
            assert!(!Scanner::default().has_keys(reply.as_bytes()), "{reply:?}");
            assert!(empty(&[reply]), "{reply:?}");
            for at in 1..reply.len() {
                let (a, b) = reply.split_at(at);
                assert!(empty(&[a, b]), "{a:?} {b:?}");
                let mut scanner = Scanner::default();
                // Both halves are treated the same, so that their order stays.
                assert!(scanner.has_keys(a.as_bytes()), "{a:?}");
                assert!(scanner.has_keys(b.as_bytes()), "{b:?}");
                assert!(!scanner.has_keys(b"\x1b[I"), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn keys_are_told_from_replies() {
        for keys in [
            "a",
            "\r",
            "\x1b",
            "\x1b[C",
            "\x1b[3~",
            "\x1b[Z",
            "\x1bOP",
            "\x1b[I\x7f",
        ] {
            assert!(Scanner::default().has_keys(keys.as_bytes()), "{keys:?}");
        }
        // Other sequences are no text.
        assert!(empty(&["\x1b[C\x1b[D\x1b[3~\x1b[Z\x1bOP\x1b[1;5A\x1b"]));
        // Escape, then a report: the report is not held for it.
        let mut scanner = Scanner::default();
        assert!(scanner.has_keys(b"\x1b"));
        assert!(!scanner.has_keys(b"\x1b[I"));
        // Escape, or Alt with a key that starts a sequence, hides no text typed after it.
        assert!(!empty(&["\x1b", "a"]));
        assert!(!empty(&["\x1b]", "abc"]));
        assert!(!empty(&["\x1bP", "abc"]));
        assert!(!empty(&["\x1b", "O", "k"]));
    }

    #[test]
    fn answers_to_questions_are_no_text() {
        let mut d = draft(&["ab"]);
        d.feed(b"1\r", false);
        assert!(!d.is_empty(), "the text stays");
        d.clear();
        d.feed(b"1", false);
        assert!(d.is_empty());
    }
}
