use super::*;

#[test]
fn merges_the_plugin_into_the_users_config() {
    let p = "file:///x/agent-studio.js";
    let value = |s: Option<&str>| {
        merge_config(s, Some(p), None)
            .map(|c| serde_json::from_str::<Value>(&c).unwrap_or_default())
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
    let file = status
        .prepare("../a b", &mut env, 1, "p/m")
        .expect("prepared");
    assert!(env[CONFIG_ENV].contains("file:///"));
    assert!(env[CONFIG_ENV].contains("da%20ta%20%231/agent-studio.js"));
    assert_eq!(
        file.path.file_name().and_then(|n| n.to_str()),
        Some("___a_b.json")
    );
    assert_eq!(env[TOKEN_ENV], file.token);
    assert!(!env[CONFIG_ENV].contains("model"));

    let mut bad = HashMap::from([(CONFIG_ENV.to_string(), "oops".to_string())]);
    assert!(status.prepare("a", &mut bad, 1, "p/m").is_none());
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

#[test]
fn installs_the_2x_plugin_folder_and_passes_the_model() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let status = OpencodeStatus::new(tmp.path().to_path_buf());
    status.install().expect("install");
    let dir = tmp.path().join(PLUGIN_V2_DIR);
    let package: Value =
        serde_json::from_slice(&std::fs::read(dir.join("package.json")).expect("package.json"))
            .expect("json");
    assert_eq!(package["exports"]["./server"], "./index.js");
    assert!(dir.join("index.js").is_file());
    assert!(tmp.path().join(PLUGIN_FILE).is_file());

    let mut env = HashMap::from([(
        CONFIG_ENV.to_string(),
        r#"{"model":"mine/x","plugin":["mine"]}"#.to_string(),
    )]);
    status.prepare("a", &mut env, 2, "p/m").expect("prepared");
    let config: Value = serde_json::from_str(&env[CONFIG_ENV]).expect("json");
    let url = url::Url::from_file_path(&dir).expect("url");
    assert_eq!(
        config,
        serde_json::json!({ "model": "p/m", "plugin": ["mine", url.as_str()] })
    );
}

#[test]
fn adds_only_the_model_without_the_plugin() {
    let mut env = HashMap::new();
    add_model(&mut env, "p/m");
    assert_eq!(env[CONFIG_ENV], r#"{"model":"p/m"}"#);
    let mut bad = HashMap::from([(CONFIG_ENV.to_string(), "oops".to_string())]);
    add_model(&mut bad, "p/m");
    assert_eq!(bad[CONFIG_ENV], "oops");
}

#[test]
fn a_failed_turn_on_a_limit_is_idle_with_the_limit() {
    let report = |limit: &str| {
        parse(
            format!(r#"{{"state":"idle","token":"t","limit":{limit}}}"#).as_bytes(),
            "t",
        )
        .expect("report")
        .live
    };
    let stopped = |resets_at| {
        Some(UsageLimit {
            resets_at,
            continues_by_itself: false,
        })
    };
    let quota = report(r#"{"message":"No more","type":"provider.quota","next":1797989082919}"#);
    assert_eq!(quota.usage_limit, stopped(Some(1_797_989_082_919)));
    assert_eq!(quota.status.map(|s| s.status), Some(OverviewStatus::Idle));
    assert_eq!(
        report(r#"{"message":"Slow down","type":"provider.rate-limit"}"#).usage_limit,
        stopped(None)
    );
    assert_eq!(
        report(r#"{"message":"Boom","type":"provider.internal"}"#).usage_limit,
        None
    );
}

/// Runs the 2.x plugin on events as 2.6.7 sends them; skipped where Node is not installed.
#[test]
fn the_2x_plugin_reports_what_the_events_say() {
    let Ok(node) = which::which("node") else {
        return;
    };
    let tmp = tempfile::tempdir().expect("tempdir");
    OpencodeStatus::new(tmp.path().to_path_buf())
        .install()
        .expect("install");
    let driver = tmp.path().join("driver.mjs");
    std::fs::write(&driver, DRIVER).expect("driver");
    let output = std::process::Command::new(node)
        .arg(&driver)
        .env(FILE_ENV, tmp.path().join("a.json"))
        .env(TOKEN_ENV, "t")
        .output()
        .expect("node");
    assert!(output.status.success(), "{output:?}");
    let seen: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| {
            let report = parse(line.as_bytes(), "t").expect(line);
            let status = report.live.status.expect("status");
            let limit = report
                .live
                .usage_limit
                .map(|l| format!(" limit {:?} {}", l.resets_at, l.continues_by_itself));
            format!(
                "{:?} {} {}{}",
                status.status,
                status.waiting_text.unwrap_or_default(),
                report.turns,
                limit.unwrap_or_default()
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            "Working  0",
            "NeedsYou Run: mkdir mock-dir-test 0",
            "Working  0",
            "NeedsYou Which colour? 0",
            "Working  0",
            "Idle  1",
            "Working  1",
            "Working  1 limit Some(5000) true",
            "Working  1",
            "Idle  2 limit Some(61000) false",
            "Working  2",
            "Idle  3",
        ]
    );
}

/// Loads the plugin twice (as for two projects) and prints the status file after each change.
const DRIVER: &str = r#"
import fs from "node:fs"
const plugin = (await import("./agent-studio-v2/index.js")).default
const queue = []
let wake
const ctx = {
  event: {
    async *subscribe() {
      for (;;) {
        while (queue.length) yield queue.shift()
        await new Promise((r) => (wake = r))
      }
    },
  },
}
const cleanup = await plugin.setup(ctx)
await plugin.setup({ ...ctx })
// The first project goes away: the second one's loop takes over.
cleanup()
let last = ""
const s = { sessionID: "ses_1" }
const error = { type: "provider.quota", message: "The usage limit has been reached" }
for (const [type, data, created] of [
  ["session.execution.started", s],
  ["permission.asked", { id: "per_1", ...s, action: "shell", resources: ["mkdir mock-dir-test"] }],
  ["permission.replied", { requestID: "per_1", ...s }],
  ["form.created", { form: { id: "frm_1", ...s, metadata: { kind: "question" }, fields: [{ title: "Colour", description: "Which colour?" }] } }],
  ["form.replied", { id: "frm_1", ...s }],
  ["session.execution.succeeded", s],
  ["session.step.ended", s],
  ["session.execution.started", s],
  ["session.retry.scheduled", { ...s, attempt: 1, at: 5000, error }],
  ["session.step.started", s],
  ["session.execution.failed", { ...s, error: { ...error, retryAfterMs: 60000 } }, 1000],
  ["session.execution.started", s],
  ["session.execution.interrupted", s],
]) {
  queue.push({ type, data, created })
  wake?.()
  await new Promise((r) => setTimeout(r, 5))
  const body = fs.readFileSync(new URL("./a.json", import.meta.url), "utf8")
  if (body !== last) console.log((last = body))
}
process.exit(0)
"#;

/// Runs the 1.x plugin: the session named is the root one that was busy last.
#[test]
fn the_1x_plugin_names_the_session_the_user_talks_in() {
    let Ok(node) = which::which("node") else {
        return;
    };
    let tmp = tempfile::tempdir().expect("tempdir");
    OpencodeStatus::new(tmp.path().to_path_buf())
        .install()
        .expect("install");
    let driver = tmp.path().join("driver1.mjs");
    std::fs::write(&driver, DRIVER_V1).expect("driver");
    // The plugin is an ES module under a `.js` name.
    std::fs::write(tmp.path().join("package.json"), r#"{"type":"module"}"#).expect("package");
    let output = std::process::Command::new(node)
        .arg(&driver)
        .env(FILE_ENV, tmp.path().join("a.json"))
        .env(TOKEN_ENV, "t")
        .output()
        .expect("node");
    assert!(output.status.success(), "{output:?}");
    let seen: Vec<Option<String>> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| parse(line.as_bytes(), "t").expect(line).session)
        .collect();
    let id = |n: &str| Some(format!("ses_{n}000000000"));
    assert_eq!(seen, [id("a"), id("a"), id("a"), id("b"), id("b"), id("a")]);
}

/// Prints the status file after each change.
const DRIVER_V1: &str = r#"
import fs from "node:fs"
const { AgentStudioStatus } = await import("./agent-studio.js")
const { event } = await AgentStudioStatus()
const [a, b, child] = ["a", "b", "c"].map((n) => "ses_" + n + "000000000")
let last = ""
for (const [type, properties] of [
  ["session.created", { info: { id: a } }],
  ["session.created", {}],
  ["session.status", { sessionID: a, status: { type: "busy" } }],
  ["session.created", { info: { id: child, parentID: a } }],
  ["session.status", { sessionID: child, status: { type: "busy" } }],
  ["session.status", { sessionID: child, status: { type: "idle" } }],
  ["session.status", { sessionID: a, status: { type: "idle" } }],
  ["session.updated", { info: { id: a } }],
  ["session.status", { sessionID: b, status: { type: "retry", message: "x" } }],
  ["session.status", { sessionID: b, status: { type: "idle" } }],
  ["session.deleted", { info: { id: b } }],
]) {
  await event({ event: { type, properties } })
  if (!fs.existsSync(new URL("./a.json", import.meta.url))) continue
  const body = fs.readFileSync(new URL("./a.json", import.meta.url), "utf8")
  if (body !== last) console.log((last = body))
}
"#;
