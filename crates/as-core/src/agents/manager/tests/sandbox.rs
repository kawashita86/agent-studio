use std::sync::atomic::AtomicBool;

use super::*;
use pretty_assertions::assert_eq;

const SETTINGS: &str =
    r#"{"sandbox":{"autoAllowBashIfSandboxed":true,"enabled":true,"failIfUnavailable":true}}"#;

/// A Linux host whose two programs can be taken away.
fn manager_on(backend: &FakePtyBackend, os: Os, installed: Arc<AtomicBool>) -> AgentManager {
    AgentManager::with_options(ManagerOptions {
        backend: Arc::new(backend.clone()),
        kill_grace: Duration::from_millis(80),
        startup: fast_startup(),
        sandbox_host: SandboxHost::new(
            os,
            Arc::new(move |_, _| installed.load(Ordering::Relaxed)),
            Arc::new(|_| true),
        ),
        ..Default::default()
    })
}

fn linux(backend: &FakePtyBackend) -> AgentManager {
    manager_on(backend, Os::Linux, Arc::new(AtomicBool::new(true)))
}

fn sandboxed() -> CreateAgentPayload {
    CreateAgentPayload {
        sandbox: true,
        ..payload()
    }
}

/// The values of every `--settings` argument.
fn settings_args(args: &[String]) -> Vec<String> {
    args.windows(2)
        .filter(|w| w[0] == "--settings")
        .map(|w| w[1].clone())
        .collect()
}

fn accepts_edits(args: &[String]) -> bool {
    args.windows(2)
        .any(|w| w == ["--permission-mode", "acceptEdits"])
}

fn skips_all(args: &[String]) -> bool {
    args.iter().any(|a| a == "--dangerously-skip-permissions")
}

#[tokio::test]
async fn without_a_status_line_the_settings_go_inline_on_create_restart_and_resume() {
    let backend = FakePtyBackend::new();
    let manager = linux(&backend);
    let agent = manager
        .create(CreateAgentPayload {
            yolo: true,
            resume_session_id: Some("11111111-2222-3333-4444-555555555555".into()),
            ..sandboxed()
        })
        .await
        .unwrap();
    assert!(agent.sandbox && !agent.yolo);
    manager.restart(&agent.id).unwrap();
    for n in 0..2 {
        let args = backend.request(n).unwrap().args;
        assert!(accepts_edits(&args) && !skips_all(&args), "{args:?}");
        assert!(args.contains(&"--resume".into()), "{args:?}");
        assert_eq!(settings_args(&args), [SETTINGS]);
    }
    let saved = manager.export_workspace_agents(false);
    assert!(saved[0].sandbox && !saved[0].yolo);
}

#[tokio::test]
async fn an_agent_without_the_sandbox_gets_none_of_it() {
    let backend = FakePtyBackend::new();
    let manager = linux(&backend);
    for yolo in [false, true] {
        manager
            .create(CreateAgentPayload { yolo, ..payload() })
            .await
            .unwrap();
    }
    for (n, yolo) in [false, true].into_iter().enumerate() {
        let args = backend.request(n).unwrap().args;
        assert!(!accepts_edits(&args) && settings_args(&args).is_empty());
        assert_eq!(skips_all(&args), yolo);
    }
}

#[tokio::test]
async fn only_claude_off_windows_has_the_sandbox() {
    let backend = FakePtyBackend::new();
    let windows = manager_on(&backend, Os::Windows, Arc::new(AtomicBool::new(false)));
    let agent = windows.create(sandboxed()).await.unwrap();
    assert!(!agent.sandbox && !agent.yolo);
    let manager = linux(&backend);
    let codex = manager
        .create(CreateAgentPayload {
            provider: ProviderId::Codex,
            yolo: true,
            ..sandboxed()
        })
        .await
        .unwrap();
    assert!(!codex.sandbox && codex.yolo);
    for n in 0..2 {
        let args = backend.request(n).unwrap().args;
        assert!(!accepts_edits(&args) && settings_args(&args).is_empty());
    }
}

#[tokio::test]
async fn the_status_line_and_the_sandbox_share_one_settings_file() {
    let home = tempfile::tempdir().unwrap();
    let status = Arc::new(ClaudeStatusLine::new(
        home.path().join("data/claude-status"),
        home.path().to_path_buf(),
    ));
    status.install().unwrap();
    let config = home.path().join(".claude");
    let backend = FakePtyBackend::new();
    let manager = linux(&backend);
    manager.set_claude_status_line(status);
    manager.set_env_overrides(EnvOverrides::from([(
        "CLAUDE_CONFIG_DIR".to_string(),
        Some(config.to_string_lossy().into_owned()),
    )]));
    let project = home.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let in_project = CreateAgentPayload {
        project_dir: project.to_string_lossy().into_owned(),
        ..sandboxed()
    };

    manager.create(in_project.clone()).await.unwrap();
    let files = settings_args(&backend.request(0).unwrap().args);
    assert_eq!(files.len(), 1);
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
    assert_eq!(written["statusLine"]["type"], "command");
    assert_eq!(written["sandbox"]["enabled"], true);
    assert_eq!(written["sandbox"]["failIfUnavailable"], true);

    // The user's settings rule the status line out: the sandbox still goes, inline.
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("settings.json"), r#"{"disableAllHooks":true}"#).unwrap();
    manager.create(in_project.clone()).await.unwrap();
    assert_eq!(settings_args(&backend.request(1).unwrap().args), [SETTINGS]);

    // So it does when the settings file cannot be written.
    std::fs::remove_file(config.join("settings.json")).unwrap();
    std::fs::remove_dir_all(home.path().join("data")).unwrap();
    manager.create(in_project).await.unwrap();
    assert_eq!(settings_args(&backend.request(2).unwrap().args), [SETTINGS]);
}

#[tokio::test]
async fn missing_programs_refuse_the_creation_and_the_later_start() {
    let backend = FakePtyBackend::new();
    let installed = Arc::new(AtomicBool::new(false));
    let manager = manager_on(&backend, Os::Linux, installed.clone());
    let err = manager.create(sandboxed()).await.unwrap_err();
    assert!(
        err.to_string()
            .contains("sudo apt install bubblewrap socat"),
        "{err}"
    );
    assert_eq!((backend.spawn_count(), manager.list().len()), (0, 0));

    installed.store(true, Ordering::Relaxed);
    let agent = manager.create(sandboxed()).await.unwrap();
    installed.store(false, Ordering::Relaxed);
    let restarted = manager.restart(&agent.id).unwrap();
    assert_eq!(restarted.status, AgentStatus::Errored);
    assert_eq!(
        backend.spawn_count(),
        1,
        "nothing starts without the sandbox"
    );
    assert!(String::from_utf8_lossy(&manager.get_buffer(&agent.id)).contains("bubblewrap socat"));
}

#[tokio::test]
async fn a_claude_that_gives_up_at_once_leaves_its_message_and_is_errored() {
    let backend = FakePtyBackend::new();
    let manager = linux(&backend);
    let agent = manager.create(sandboxed()).await.unwrap();
    let pty = backend.ptys()[0].clone();
    pty.emit_data(b"Error: sandbox required but unavailable\r\n");
    pty.emit_exit(1);
    wait_for("errored", || {
        manager.get(&agent.id).unwrap().status == AgentStatus::Errored
    })
    .await;
    assert!(
        String::from_utf8_lossy(&manager.get_buffer(&agent.id))
            .contains("sandbox required but unavailable")
    );
}

#[tokio::test]
async fn yolo_and_the_sandbox_exclude_each_other() {
    let backend = FakePtyBackend::new();
    let manager = linux(&backend);
    let one = manager.create(sandboxed()).await.unwrap();
    let two = manager.create(sandboxed()).await.unwrap();

    // Turning YOLO off leaves a sandboxed agent as it is.
    assert!(manager.toggle_yolo(&one.id, false).unwrap().sandbox);
    let yolo = manager.toggle_yolo(&one.id, true).unwrap();
    assert!(yolo.yolo && !yolo.sandbox);
    let ask = manager.toggle_yolo(&one.id, false).unwrap();
    assert!(!ask.yolo && !ask.sandbox);

    let mut events = manager.subscribe();
    assert!(manager.set_global_yolo(true).iter().all(|a| !a.sandbox));
    assert!(!manager.get(&two.id).unwrap().sandbox);
    let mut changed = false;
    while let Ok(event) = events.try_recv() {
        changed |= matches!(event, AgentEvent::Changed);
    }
    assert!(changed, "clients must read the flags again");
}

#[tokio::test]
async fn a_restored_agent_keeps_the_sandbox_and_it_wins_over_yolo() {
    let backend = FakePtyBackend::new();
    let manager = linux(&backend);
    let mut saved = persisted("a", "s", None);
    saved.yolo = true;
    saved.sandbox = true;
    manager.hydrate_workspace_agents(&[saved]);
    let agent = manager.get("a").unwrap();
    assert!(agent.sandbox && !agent.yolo);
    manager.restart("a").unwrap();
    assert!(accepts_edits(&backend.request(0).unwrap().args));
}
