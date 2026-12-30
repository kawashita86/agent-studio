use std::path::PathBuf;

use super::*;
use pretty_assertions::assert_eq;

const COMMAND: &str = "npm ci";

fn with_setup(manager: &AgentManager) {
    manager.set_worktree_setup_resolver(|_| Some(COMMAND.into()));
}

fn in_worktree(repo: &tempfile::TempDir) -> CreateAgentPayload {
    CreateAgentPayload {
        project_dir: repo.path().to_string_lossy().into_owned(),
        work_mode: WorkMode::Worktree,
        initial_prompt: "do the thing".into(),
        ..unnamed()
    }
}

fn output(manager: &AgentManager, id: &str) -> String {
    String::from_utf8_lossy(&manager.get_buffer(id)).into_owned()
}

fn status(manager: &AgentManager, id: &str) -> AgentStatus {
    manager.get(id).unwrap().status
}

fn runs_setup(backend: &FakePtyBackend, n: usize) -> bool {
    backend
        .request(n)
        .unwrap()
        .args
        .iter()
        .any(|a| a.contains(COMMAND) || a.contains("AGENT_STUDIO_SETUP_COMMAND"))
}

async fn prompt_arrives(pty: &FakePty) {
    ready(pty);
    wait_for("prompt", || pty.written().contains("do the thing")).await;
}

#[tokio::test]
async fn the_setup_runs_first_and_then_the_cli_gets_the_prompt() {
    let Some(repo) = temp_repo() else { return };
    std::fs::write(repo.path().join(".gitignore"), ".env\n").unwrap();
    std::fs::write(repo.path().join(".env"), "SECRET=1\n").unwrap();
    std::fs::write(repo.path().join(".worktreeinclude"), ".env\n").unwrap();
    let backend = FakePtyBackend::echoing();
    let manager = manager_with(&backend);
    with_setup(&manager);
    let agent = manager.create(in_worktree(&repo)).await.unwrap();

    assert_eq!(agent.status, AgentStatus::Starting);
    assert_eq!(manager.active_count(), 1);
    assert!(PathBuf::from(&agent.project_dir).join(".env").is_file());
    let out = output(&manager, &agent.id);
    assert!(out.starts_with("Copied 1 file from .worktreeinclude\r\nSetup: npm ci\r\n"));
    assert!(runs_setup(&backend, 0));
    let env = backend.env_of(0);
    assert_eq!(env["AGENT_STUDIO_PORT"], "20000");
    assert_eq!(env["AGENT_STUDIO_PORT_COUNT"], "10");
    let root = PathBuf::from(&env["AGENT_STUDIO_PROJECT_ROOT"]);
    assert_eq!(
        std::fs::canonicalize(root).unwrap(),
        std::fs::canonicalize(repo.path()).unwrap()
    );

    // Nothing of the app's goes into the setup process; the user's keys do.
    let setup = backend.ptys()[0].clone();
    assert!(!manager.send_input(&agent.id, "hello"));
    assert_eq!(
        manager.broadcast(&agent.project_dir, "hello"),
        Vec::<String>::new()
    );
    assert!(manager.rename_agent(&agent.id, "Renamed").is_some());
    assert!(manager.toggle_yolo(&agent.id, true).unwrap().yolo);
    assert_eq!(backend.spawn_count(), 1);
    assert!(manager.send_raw_input(&agent.id, b"y\r"));
    setup.emit_data(b"added 3 packages\r\n");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(setup.written(), "y\r");

    setup.emit_exit(0);
    wait_for("cli", || backend.spawn_count() == 2).await;
    assert!(!runs_setup(&backend, 1));
    assert_eq!(status(&manager, &agent.id), AgentStatus::Running);
    assert_eq!(backend.env_of(1)["AGENT_STUDIO_PORT"], "20000");
    assert!(output(&manager, &agent.id).contains("added 3 packages"));
    let cli = backend.ptys()[1].clone();
    prompt_arrives(&cli).await;
    assert!(cli.written().contains("/rename Renamed"));
}

#[tokio::test]
async fn a_failed_setup_leaves_its_output_and_restart_starts_the_cli_without_it() {
    let Some(repo) = temp_repo() else { return };
    let backend = FakePtyBackend::echoing();
    let manager = manager_with(&backend);
    with_setup(&manager);
    let agent = manager.create(in_worktree(&repo)).await.unwrap();
    let setup = backend.ptys()[0].clone();
    setup.emit_data(b"npm ERR!\r\n");
    setup.emit_exit(3);
    wait_for("errored", || {
        status(&manager, &agent.id) == AgentStatus::Errored
    })
    .await;
    let out = output(&manager, &agent.id);
    assert!(out.contains("npm ERR!"));
    assert!(out.contains("Setup failed with code 3. Restart starts the agent without the setup."));
    assert_eq!(backend.spawn_count(), 1);
    assert_eq!(manager.active_count(), 0);

    manager.restart(&agent.id).unwrap();
    assert_eq!(backend.spawn_count(), 2);
    assert!(!runs_setup(&backend, 1));
    assert_eq!(backend.env_of(1)["AGENT_STUDIO_PORT"], "20000");
    prompt_arrives(&backend.ptys()[1]).await;
}

#[tokio::test]
async fn stopping_during_the_setup_kills_it_and_never_starts_the_cli() {
    let Some(repo) = temp_repo() else { return };
    let backend = FakePtyBackend::new();
    let manager = manager_with(&backend);
    with_setup(&manager);
    let agent = manager.create(in_worktree(&repo)).await.unwrap();
    assert!(manager.kill(&agent.id));
    let setup = backend.ptys()[0].clone();
    assert_eq!(setup.signals(), [false]);
    // Even a setup that handles the signal and succeeds.
    setup.emit_exit(0);
    wait_for("idle", || status(&manager, &agent.id) == AgentStatus::Idle).await;
    assert_eq!(backend.spawn_count(), 1);
}

#[tokio::test]
async fn removing_during_the_setup_kills_it_and_removes_the_worktree() {
    let Some(repo) = temp_repo() else { return };
    let backend = FakePtyBackend::new();
    let manager = manager_with(&backend);
    with_setup(&manager);
    let agent = manager.create(in_worktree(&repo)).await.unwrap();
    let worktree = PathBuf::from(&agent.project_dir);
    assert!(manager.remove(&agent.id).await);
    let setup = backend.ptys()[0].clone();
    setup.emit_exit(0);
    wait_for("worktree removed", || !worktree.exists()).await;
    assert_eq!(setup.signals()[0], false);
    assert_eq!(backend.spawn_count(), 1);
    assert!(manager.list().is_empty());
}

#[tokio::test]
async fn each_worktree_agent_holds_its_ports_until_it_is_removed() {
    let Some(repo) = temp_repo() else { return };
    let backend = FakePtyBackend::new();
    let manager = manager_with(&backend);
    let first = manager.create(in_worktree(&repo)).await.unwrap();
    let second = manager.create(in_worktree(&repo)).await.unwrap();
    assert_eq!(first.worktree_port, Some(20_000));
    assert_eq!(second.worktree_port, Some(20_010));
    // Without a setup command the CLI starts at once.
    assert_eq!(first.status, AgentStatus::Running);

    // A stopped agent keeps its block, also across a daemon restart.
    let saved = manager.export_workspace_agents(false);
    let backend2 = FakePtyBackend::new();
    let restored = manager_with(&backend2);
    restored.hydrate_workspace_agents(&saved);
    let third = restored.create(in_worktree(&repo)).await.unwrap();
    assert_eq!(third.worktree_port, Some(20_020));
    restored.restart(&second.id).unwrap();
    assert_eq!(backend2.env_of(1)["AGENT_STUDIO_PORT"], "20010");

    assert!(manager.remove(&first.id).await);
    let again = manager.create(in_worktree(&repo)).await.unwrap();
    assert_eq!(again.worktree_port, Some(20_000));

    let local = manager.create(payload()).await.unwrap();
    assert_eq!(local.worktree_port, None);
    let env = backend.env_of(backend.spawn_count() - 1);
    assert!(!env.contains_key("AGENT_STUDIO_PORT"));
}
