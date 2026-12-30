//! Reading the reviewer's answer out of a run's log. Every CLI reports differently, and their
//! formats change: unknown lines are skipped.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde_json::Value;

use super::types::{ReviewFinding, ReviewReport, ReviewSeverity};
use crate::agents::model_detect::strip_ansi;
use crate::types::ProviderId;

/// The error of an answer that says nothing about why.
pub const NO_ANSWER: &str = "The reviewer ended without an answer.";
/// Most findings that are kept.
const MAX_FINDINGS: usize = 200;

/// The final text of a reviewer, or why there is none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub text: String,
    pub error: Option<String>,
}

fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    path.iter().try_fold(v, |v, k| v.get(k))?.as_str()
}

fn kind(v: &Value) -> &str {
    str_at(v, &["type"]).unwrap_or_default()
}

fn claude(lines: impl Iterator<Item = String>) -> Answer {
    let mut out = Answer {
        error: Some(NO_ANSWER.into()),
        ..Answer::default()
    };
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if kind(&v) != "result" {
            continue;
        }
        let text = str_at(&v, &["result"]).unwrap_or_default().to_string();
        let subtype = str_at(&v, &["subtype"]).unwrap_or("success");
        let failed = v.get("is_error").and_then(Value::as_bool) == Some(true);
        out = if failed || subtype != "success" {
            let why = if text.is_empty() { subtype } else { &text };
            Answer {
                error: Some(why.to_string()),
                text: String::new(),
            }
        } else {
            Answer { text, error: None }
        };
    }
    out
}

/// The text of an agent message in any of the shapes `codex exec --json` has had.
fn codex_message(v: &Value) -> Option<String> {
    let item = v.get("item").or_else(|| v.get("msg")).unwrap_or(v);
    let kind = str_at(item, &["type"]).or_else(|| str_at(item, &["item_type"]))?;
    if !matches!(kind, "agent_message" | "assistant_message") {
        return None;
    }
    str_at(item, &["text"])
        .or_else(|| str_at(item, &["message"]))
        .map(str::to_string)
}

fn codex(lines: impl Iterator<Item = String>) -> Answer {
    let (mut text, mut error) = (None, None);
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(message) = codex_message(&v) {
            text = Some(message);
        }
        match kind(&v) {
            "turn.failed" => {
                error = str_at(&v, &["error", "message"]).map(str::to_string);
            }
            // Also used for retries, so it only counts when no answer follows.
            "error" => {
                error = error.or_else(|| str_at(&v, &["message"]).map(str::to_string));
            }
            "turn.completed" => error = None,
            _ => {}
        }
    }
    match (text, error) {
        (Some(text), None) => Answer { text, error: None },
        (_, error) => Answer {
            text: String::new(),
            error: Some(error.unwrap_or_else(|| NO_ANSWER.into())),
        },
    }
}

/// `opencode run` prints the answer as plain text; its progress goes to standard error.
fn opencode(lines: impl Iterator<Item = String>) -> Answer {
    let text = lines
        .filter(|l| !serde_json::from_str::<Value>(l).is_ok_and(|v| kind(&v) == "stderr"))
        .map(|l| strip_ansi(&l))
        .collect::<Vec<_>>()
        .join("\n");
    let error = text.trim().is_empty().then(|| NO_ANSWER.to_string());
    Answer { text, error }
}

/// The answer in the log file of a run.
pub fn read_answer(provider: ProviderId, log: &Path) -> Answer {
    let Ok(file) = File::open(log) else {
        return Answer {
            error: Some("The log of the review cannot be read.".into()),
            ..Answer::default()
        };
    };
    let lines = BufReader::new(file)
        .split(b'\n')
        .map_while(Result::ok)
        .map(|l| {
            String::from_utf8_lossy(&l)
                .trim_end_matches('\r')
                .to_string()
        });
    match provider {
        ProviderId::Claude => claude(lines),
        ProviderId::Codex => codex(lines),
        ProviderId::Opencode => opencode(lines),
    }
}

fn finding(v: &Value) -> Option<ReviewFinding> {
    let text = |k: &str| str_at(v, &[k]).unwrap_or_default().trim().to_string();
    let (title, comment) = (text("title"), text("comment"));
    if title.is_empty() && comment.is_empty() {
        return None;
    }
    let line = v.get("line").and_then(|l| {
        l.as_u64()
            .or_else(|| l.as_str()?.trim().parse().ok())
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
    });
    let severity = match text("severity").to_lowercase().as_str() {
        "high" | "critical" => ReviewSeverity::High,
        "low" | "minor" | "info" => ReviewSeverity::Low,
        _ => ReviewSeverity::Medium,
    };
    Some(ReviewFinding {
        file: text("file"),
        line,
        severity,
        title,
        comment,
    })
}

/// The JSON object the answer ends with; `None` when there is none.
pub fn parse_report(text: &str) -> Option<ReviewReport> {
    let end = text.rfind('}')?;
    // From the inside out: the first object with `findings` that ends there is the one.
    let v = text[..end].rmatch_indices('{').find_map(|(start, _)| {
        serde_json::from_str::<Value>(&text[start..=end])
            .ok()
            .filter(|v| v.get("findings").is_some_and(Value::is_array))
    })?;
    let listed = v.get("findings")?.as_array()?;
    let findings: Vec<_> = listed
        .iter()
        .filter_map(finding)
        .take(MAX_FINDINGS)
        .collect();
    // Entries that cannot be read must not look like "nothing is wrong".
    if findings.is_empty() && !listed.is_empty() {
        return None;
    }
    Some(ReviewReport {
        summary: str_at(&v, &["summary"]).unwrap_or_default().to_string(),
        findings,
    })
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn answer(provider: ProviderId, log: &str) -> Answer {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.jsonl");
        std::fs::write(&path, log).unwrap();
        read_answer(provider, &path)
    }

    fn ok(text: &str) -> Answer {
        Answer {
            text: text.into(),
            error: None,
        }
    }

    #[test]
    fn claude_answer_is_the_result_line() {
        let log = concat!(
            "{\"type\":\"system\"}\nnot json\n",
            "{\"type\":\"assistant\",\"message\":{}}\n",
            "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\"}\n",
        );
        assert_eq!(answer(ProviderId::Claude, log), ok("done"));
        let failed = "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,\"result\":\"Credit balance is too low\"}\n";
        assert_eq!(
            answer(ProviderId::Claude, failed).error.as_deref(),
            Some("Credit balance is too low")
        );
        let turns = "{\"type\":\"result\",\"subtype\":\"error_max_turns\"}\n";
        assert_eq!(
            answer(ProviderId::Claude, turns).error.as_deref(),
            Some("error_max_turns")
        );
        assert!(answer(ProviderId::Claude, "").error.is_some());
    }

    #[test]
    fn codex_answer_is_the_last_agent_message_in_either_shape() {
        let log = concat!(
            "{\"type\":\"error\",\"message\":\"reconnecting\"}\n",
            "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"first\"}}\n",
            "{\"type\":\"item.completed\",\"item\":{\"type\":\"reasoning\",\"text\":\"no\"}}\n",
            "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"last\"}}\n",
            "{\"type\":\"turn.completed\"}\n",
        );
        assert_eq!(answer(ProviderId::Codex, log), ok("last"));
        let old = "{\"id\":\"1\",\"msg\":{\"type\":\"agent_message\",\"message\":\"hi\"}}\n";
        assert_eq!(answer(ProviderId::Codex, old), ok("hi"));
        let failed = "{\"type\":\"turn.failed\",\"error\":{\"message\":\"no such model\"}}\n";
        assert_eq!(
            answer(ProviderId::Codex, failed).error.as_deref(),
            Some("no such model")
        );
    }

    #[test]
    fn opencode_answer_is_its_plain_output() {
        let log = "{\"type\":\"stderr\",\"text\":\"> build\"}\n\x1b[1mLooks fine\x1b[0m\n{\"summary\":\"ok\",\"findings\":[]}\n";
        assert_eq!(
            answer(ProviderId::Opencode, log),
            ok("Looks fine\n{\"summary\":\"ok\",\"findings\":[]}")
        );
        assert!(
            answer(
                ProviderId::Opencode,
                "{\"type\":\"stderr\",\"text\":\"x\"}\n"
            )
            .error
            .is_some()
        );
    }

    #[test]
    fn the_report_is_the_object_at_the_end() {
        let text = "I read {a} and {\"findings\": 1}.\n```json\n{\"summary\": \"One bug\", \"findings\": [\n {\"file\": \"a.rs\", \"line\": \"3\", \"severity\": \"HIGH\", \"title\": \"Off by one\", \"comment\": \"`{` is skipped\"},\n {\"file\": \"b.rs\", \"line\": null, \"title\": \"t\"}\n]}\n```\n";
        let report = parse_report(text).unwrap();
        assert_eq!(report.summary, "One bug");
        assert_eq!(report.findings.len(), 2);
        assert_eq!(report.findings[0].line, Some(3));
        assert_eq!(report.findings[0].severity, ReviewSeverity::High);
        assert_eq!(report.findings[1].line, None);
        assert_eq!(report.findings[1].severity, ReviewSeverity::Medium);
    }

    #[test]
    fn no_report_from_text_or_unreadable_findings() {
        assert_eq!(parse_report("All good."), None);
        assert_eq!(parse_report("{\"summary\":\"x\"}"), None);
        assert_eq!(parse_report("{\"findings\":[\"a bug\"]}"), None);
        assert_eq!(parse_report("{\"findings\":[]}").unwrap().findings, []);
    }
}
