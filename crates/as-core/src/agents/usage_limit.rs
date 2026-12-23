//! "At usage limit", read from the **visible screen** of a Claude Code or Codex agent (display
//! only: nothing is ever sent to the agent). OpenCode tells it itself (`reported::opencode`).
//!
//! Claude Code (2.1.234 and later) waits and continues by itself:
//! `Usage limit reached · limit resets 3:45pm`, `Continuing automatically at 3:45pm · esc to cancel`.
//! Codex stops: `■ You’ve hit your usage limit. … try again at 3:15 AM.`

use std::sync::LazyLock;

use chrono::{DateTime, Datelike, NaiveDate, TimeZone};
use regex::Regex;

use crate::overview::UsageLimit;
use crate::types::ProviderId;

/// How many of the lowest non-blank rows Claude's notice is looked for in.
const CLAUDE_BOTTOM_ROWS: usize = 12;
/// A clock time this little in the past is still today's.
const CLOCK_GRACE_MS: i64 = 5 * 60 * 1000;

/// The notice on a screen. `clock` is the time as written ("3:45pm"); the caller turns it into a
/// moment once, with [`resets_at`], and keeps it while the text stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenLimit {
    pub clock: Option<String>,
    pub continues_by_itself: bool,
}

pub fn detect(provider: ProviderId, rows: &[String]) -> Option<ScreenLimit> {
    match provider {
        ProviderId::Claude => detect_claude(rows),
        ProviderId::Codex => detect_codex(rows),
        ProviderId::Opencode => None,
    }
}

fn after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let rest = &text[text.find(marker)? + marker.len()..];
    let end = rest.find(['·', '.', '(']).unwrap_or(rest.len());
    Some(rest[..end].trim()).filter(|s| !s.is_empty())
}

fn detect_claude(rows: &[String]) -> Option<ScreenLimit> {
    let mut found = false;
    let mut continues = false;
    let mut clock = None;
    for row in rows
        .iter()
        .rev()
        .filter(|r| !r.trim().is_empty())
        .take(CLAUDE_BOTTOM_ROWS)
    {
        // The notice starts its line, after at most a glyph: quoted text in a reply does not count.
        let line = row.trim_start_matches(|c: char| !c.is_alphanumeric());
        if line.starts_with("Usage limit reached") {
            found = true;
            clock = clock.or_else(|| after(line, "resets "));
        } else if line.contains("esc to cancel")
            && (line.starts_with("Continuing automatically at ")
                || line.starts_with("Continuing shortly"))
        {
            found = true;
            continues = true;
            clock = clock.or_else(|| after(line, "automatically at "));
        }
    }
    found.then(|| ScreenLimit {
        clock: clock.map(str::to_string),
        continues_by_itself: continues,
    })
}

fn detect_codex(rows: &[String]) -> Option<ScreenLimit> {
    let start = rows.iter().rposition(|r| r.trim_start().starts_with('■'))?;
    let block: Vec<&str> = rows[start..]
        .iter()
        .map(|r| r.trim())
        .take_while(|r| !r.is_empty())
        .collect();
    // The message wraps over lines.
    let text = block.join(" ").replace('’', "'");
    if !text.contains("hit your usage limit") {
        return None;
    }
    // Over once something followed: a reply, or a prompt besides the input line.
    let rest = &rows[start + block.len()..];
    let starts = |r: &String, c: &[char]| r.trim_start().starts_with(c);
    if rest.iter().any(|r| starts(r, &['•', '✗', '✓', '▸']))
        || rest.iter().filter(|r| starts(r, &['›'])).count() > 1
    {
        return None;
    }
    Some(ScreenLimit {
        clock: text
            .split_once("try again at ")
            .map(|(_, t)| t.trim_end().trim_end_matches('.').to_string()),
        continues_by_itself: false,
    })
}

static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.? +(\d{1,2})(?:st|nd|rd|th)?(?:,? +(\d{4}))?,? +(?:at +)?)?(\d{1,2})(?::(\d{2}))? *(am|pm)?\b",
    )
    .expect("static regex")
});

/// The next local moment that `clock` ("3:45pm", "3:15 AM", "Dec 28th, 2026 3:15 AM") names, in
/// epoch ms; `None` when it cannot be read.
pub fn resets_at<Z: TimeZone>(clock: &str, now: &DateTime<Z>) -> Option<i64> {
    let caps = CLOCK.captures(clock.trim())?;
    let number = |i: usize| caps.get(i).and_then(|m| m.as_str().parse::<u32>().ok());
    let half = caps.get(6).map(|m| m.as_str().to_ascii_lowercase());
    let minute = number(5);
    // A bare number is not a time.
    if half.is_none() && minute.is_none() {
        return None;
    }
    let mut hour = number(4)?;
    if let Some(half) = half {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + if half == "pm" { 12 } else { 0 };
    }
    let at = |date: NaiveDate| {
        let naive = date.and_hms_opt(hour, minute.unwrap_or(0), 0)?;
        let zone = now.timezone();
        // A time skipped by the clock change: an hour later.
        zone.from_local_datetime(&naive)
            .earliest()
            .or_else(|| {
                zone.from_local_datetime(&(naive + chrono::Duration::hours(1)))
                    .earliest()
            })
            .map(|d| d.timestamp_millis())
    };
    let today = now.naive_local().date();
    let earliest = now.timestamp_millis() - CLOCK_GRACE_MS;
    let Some(month) = caps.get(1) else {
        let ms = at(today)?;
        return if ms >= earliest {
            Some(ms)
        } else {
            at(today.succ_opt()?)
        };
    };
    let month = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ]
    .iter()
    .position(|m| month.as_str().eq_ignore_ascii_case(m))?;
    let month = u32::try_from(month).ok()? + 1;
    let day = number(2)?;
    if let Some(year) = number(3) {
        return at(NaiveDate::from_ymd_opt(
            i32::try_from(year).ok()?,
            month,
            day,
        )?);
    }
    let this_year = at(NaiveDate::from_ymd_opt(today.year(), month, day)?)?;
    if this_year >= earliest {
        Some(this_year)
    } else {
        at(NaiveDate::from_ymd_opt(today.year() + 1, month, day)?)
    }
}

/// The notice as sent to clients. `previous` keeps the moment of an unchanged text: recomputed
/// after it passed, "3:45pm" would mean tomorrow.
pub fn to_usage_limit<Z: TimeZone>(
    found: &ScreenLimit,
    previous: Option<(&ScreenLimit, &UsageLimit)>,
    now: &DateTime<Z>,
) -> UsageLimit {
    let resets_at = match previous {
        Some((old, limit)) if old.clock == found.clock => limit.resets_at,
        _ => found.clock.as_deref().and_then(|c| resets_at(c, now)),
    };
    UsageLimit {
        resets_at,
        continues_by_itself: found.continues_by_itself,
    }
}

#[cfg(test)]
mod tests;
