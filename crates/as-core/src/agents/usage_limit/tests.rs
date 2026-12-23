use chrono::Utc;

use super::*;

fn rows(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

fn limit(clock: Option<&str>, continues: bool) -> Option<ScreenLimit> {
    Some(ScreenLimit {
        clock: clock.map(str::to_string),
        continues_by_itself: continues,
    })
}

#[test]
fn claude_notices_in_the_bottom_rows() {
    let detect = |t: &str| detect(ProviderId::Claude, &rows(t));
    assert_eq!(
        detect("> hi\n  ⎿  Usage limit reached · limit resets 3:45pm\n\n> \n"),
        limit(Some("3:45pm"), false)
    );
    assert_eq!(
        detect(
            "Usage limit reached · limit resets 3:45pm\nContinuing automatically at 3:45pm · esc to cancel"
        ),
        limit(Some("3:45pm"), true)
    );
    assert_eq!(
        detect("Continuing shortly · esc to cancel"),
        limit(None, true)
    );
    assert_eq!(detect("The text says \"Usage limit reached\" there"), None);
    // Scrolled far up.
    let scrolled = format!(
        "Usage limit reached · limit resets 3pm\n{}",
        "line\n".repeat(20)
    );
    assert_eq!(detect(&scrolled), None);
}

/// The screens of Codex 0.179.0 and 0.130.0.
#[test]
fn codex_notice_until_something_follows_it() {
    let detect = |t: &str| detect(ProviderId::Codex, &rows(t));
    let notice = "› RUNLIMIT now\n\n\n■ You’ve hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits or try again at 3:23\nAM.\n\n\n› Ask Codex to do anything\n\n  mock default · /tmp/proj\n  ← for agents · ? for shortcuts        ⚠ 2 warnings";
    assert_eq!(detect(notice), limit(Some("3:23 AM"), false));
    let dated = "■ You've hit your usage limit. Upgrade to Pro or try again at Dec 28th, 2026 3:15 AM.\n\n› Implement {feature}";
    assert_eq!(detect(dated), limit(Some("Dec 28th, 2026 3:15 AM"), false));
    assert_eq!(
        detect("■ You've hit your usage limit. Try again later.\n\n› x"),
        limit(None, false)
    );
    let answered = format!("{notice}\n").replace(
        "› Ask Codex to do anything",
        "› again\n\n• All done.\n\n› Ask Codex to do anything",
    );
    assert_eq!(detect(&answered), None);
    assert_eq!(detect("■ Conversation interrupted\n\n› usage limit"), None);
}

#[test]
fn clock_texts_become_the_next_matching_time() {
    let now = Utc.with_ymd_and_hms(2026, 12, 23, 15, 0, 0).unwrap();
    let at = |m, d, h, min| {
        Some(
            Utc.with_ymd_and_hms(2026, m, d, h, min, 0)
                .unwrap()
                .timestamp_millis(),
        )
    };
    assert_eq!(resets_at("3:45pm", &now), at(12, 23, 15, 45));
    assert_eq!(resets_at("3:15 AM", &now), at(12, 24, 3, 15));
    assert_eq!(resets_at("2:58pm", &now), at(12, 23, 14, 58));
    assert_eq!(resets_at("12am", &now), at(12, 24, 0, 0));
    assert_eq!(resets_at("17:30", &now), at(12, 23, 17, 30));
    assert_eq!(resets_at("Dec 28th, 2026 3:15 AM", &now), at(12, 28, 3, 15));
    assert_eq!(resets_at("Dec 28 at 3pm", &now), at(12, 28, 15, 0));
    assert_eq!(
        resets_at("Jan 2 at 3pm", &now),
        Some(
            Utc.with_ymd_and_hms(2027, 1, 2, 15, 0, 0)
                .unwrap()
                .timestamp_millis()
        )
    );
    for bad in ["soon", "3", "25:00", "13pm", "Feb 30 3pm", ""] {
        assert_eq!(resets_at(bad, &now), None, "{bad}");
    }
}

#[test]
fn an_unchanged_text_keeps_its_moment() {
    let found = limit(Some("3:45pm"), true).expect("limit");
    let noon = Utc.with_ymd_and_hms(2026, 12, 23, 12, 0, 0).unwrap();
    let first = to_usage_limit(&found, None, &noon);
    let later = Utc.with_ymd_and_hms(2026, 12, 23, 18, 0, 0).unwrap();
    assert_eq!(
        to_usage_limit(&found, Some((&found, &first)), &later),
        first
    );
}
