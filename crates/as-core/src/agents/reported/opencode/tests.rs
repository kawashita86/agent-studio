use super::*;

#[test]
fn merges_the_plugin_into_the_users_config() {
    let p = "file:///x/agent-studio.js";
    let value = |s: Option<&str>| {
        merge_config(s, p).map(|c| serde_json::from_str::<Value>(&c).unwrap_or_default())
    };
    assert_eq!(value(None), Some(serde_json::json!({ "plugin": [p] })));
    assert_eq!(
        value(Some("  ")),
        Some(serde_json::json!({ "plugin": [p] }))
    );
    assert_eq!(
        value(Some(r#"{"model":"a","plugin":["mine"]}"#)),
        Some(serde_json::json!({ "model": "a", "plugin": ["mine", p] }))
    );
    // Already there (a daemon started from inside an agent).
    assert_eq!(
        value(Some(r#"{"plugin":["file:///x/agent-studio.js"]}"#)),
        Some(serde_json::json!({ "plugin": [p] }))
    );
    for bad in ["not json", "[1]", r#"{"plugin":"x"}"#, "{// comment\n}"] {
        assert_eq!(value(Some(bad)), None, "{bad}");
    }
}

#[test]
fn prepares_the_environment_with_an_encoded_file_url() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let status = OpencodeStatus::new(tmp.path().join("da ta #1"));
    status.install().expect("install");
    let mut env = HashMap::new();
    let file = status.prepare("../a b", &mut env).expect("prepared");
    assert!(env[CONFIG_ENV].contains("file:///"));
    assert!(env[CONFIG_ENV].contains("da%20ta%20%231/agent-studio.js"));
    assert_eq!(
        file.path.file_name().and_then(|n| n.to_str()),
        Some("___a_b.json")
    );
    assert_eq!(env[TOKEN_ENV], file.token);

    let mut bad = HashMap::from([(CONFIG_ENV.to_string(), "oops".to_string())]);
    assert!(status.prepare("a", &mut bad).is_none());
    assert_eq!(bad.len(), 1);
}

#[test]
fn reads_only_its_own_well_formed_file() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let file = StatusFile {
        path: tmp.path().join("a.json"),
        token: "t1".into(),
    };
    assert_eq!(file.read(), None);
    let write = |body: &str| std::fs::write(&file.path, body).expect("write");
    for bad in [
        "{",
        r#"{"state":"idle","token":"old"}"#,
        r#"{"state":"dancing","token":"t1"}"#,
    ] {
        write(bad);
        assert_eq!(file.read(), None, "{bad}");
    }
    write(&format!(
        r#"{{"state":"idle","token":"t1","pad":"{}"}}"#,
        "a".repeat(70_000)
    ));
    assert_eq!(file.read(), None);

    write(
        r#"{"state":"needs-you","reason":"permission","text":"Run: a\nb","turns":2,"token":"t1","pid":1}"#,
    );
    let report = file.read().expect("report");
    assert_eq!(report.turns, 2);
    let status = report.live.status.expect("status");
    assert_eq!(status.status, OverviewStatus::NeedsYou);
    assert_eq!(status.waiting_reason, Some(WaitingReason::Permission));
    assert_eq!(status.waiting_text.as_deref(), Some("Run: a b"));
}

#[test]
fn only_a_limit_retry_is_a_usage_limit() {
    let report = |message: &str| {
        parse(
            format!(
                r#"{{"state":"retry","token":"t","retry":{{"message":"{message}","next":1797989082919}}}}"#
            )
            .as_bytes(),
            "t",
        )
        .expect("report")
        .live
    };
    let limit = report("The usage limit has been reached");
    assert_eq!(
        limit.usage_limit,
        Some(UsageLimit {
            resets_at: Some(1_797_989_082_919),
            continues_by_itself: true
        })
    );
    let other = report("Overloaded");
    assert_eq!(other.usage_limit, None);
    assert_eq!(
        other.status.map(|s| s.status),
        Some(OverviewStatus::Working)
    );
}
