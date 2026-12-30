//! The end of a failed GitHub Actions job log, cleaned and cut to what fits in a message.

const MAX_LINES: usize = 60;
const MAX_CHARS: usize = 6000;
const MAX_LINE_CHARS: usize = 500;
/// Lines kept after the last `##[error]`.
const AFTER_ERROR: usize = 10;

/// The job id of a check link `.../actions/runs/<run>/job/<job>`.
pub fn actions_job_id(link: &str) -> Option<String> {
    let rest = link.split_once("/actions/runs/")?.1;
    let (run, rest) = rest.split_once("/job/")?;
    let job: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let digits = !run.is_empty() && run.chars().all(|c| c.is_ascii_digit());
    (digits && !job.is_empty()).then_some(job)
}

/// Drop escape sequences (CSI, OSC and two-character ones) and other control characters.
fn strip_control(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\t' => out.push_str("    "),
            '\u{feff}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// `2024-01-02T03:04:05.1234567Z text` without the time.
fn strip_timestamp(line: &str) -> &str {
    let line = line.trim_start_matches('\u{feff}');
    match line.split_once(' ') {
        Some((stamp, rest))
            if stamp.len() >= 20
                && stamp.ends_with('Z')
                && stamp.as_bytes()[..4].iter().all(u8::is_ascii_digit)
                && stamp.as_bytes()[10] == b'T' =>
        {
            rest
        }
        _ => line,
    }
}

/// One line of `gh run view --log-failed` (`job<TAB>step<TAB>time text`), cleaned.
fn clean_line(raw: &str) -> String {
    let body = raw.splitn(3, '\t').nth(2).unwrap_or(raw);
    let line = strip_control(strip_timestamp(body));
    match line.char_indices().nth(MAX_LINE_CHARS) {
        Some((cut, _)) => format!("{}...", &line[..cut]),
        None => line,
    }
}

/// At most 60 lines and 6000 characters, around the last `##[error]` when there is one.
pub fn trim_log(log: &str) -> String {
    let lines: Vec<String> = log.lines().map(clean_line).collect();
    let error = lines.iter().rposition(|l| l.contains("##[error]"));
    let mut end = error.map_or(lines.len(), |i| lines.len().min(i + 1 + AFTER_ERROR));
    let mut start = end.saturating_sub(MAX_LINES);
    let size = |s: usize, e: usize| {
        lines[s..e]
            .iter()
            .map(|l| l.chars().count() + 1)
            .sum::<usize>()
    };
    while end - start > 1 && size(start, end) > MAX_CHARS {
        if error.is_none_or(|i| start < i) {
            start += 1;
        } else {
            end -= 1;
        }
    }
    lines[start..end].join("\n").trim_end().to_string()
}
