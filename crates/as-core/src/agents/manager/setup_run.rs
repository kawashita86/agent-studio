//! The setup command of a new worktree: a first process of the agent, before its CLI. It runs
//! in the agent's terminal with the status `starting`; the app types nothing into it.

use super::*;
use crate::agents::worktree_setup::setup_spawn_spec;

impl Shared {
    /// Add the app's own lines to the agent's terminal.
    pub(super) fn print(&self, m: &mut Managed, text: String) {
        m.output.push(text.as_bytes());
        self.emit_output(m, text.into_bytes());
    }

    /// The environment of a worktree agent; gives one saved without ports its block.
    pub(super) fn worktree_env(&self, inner: &mut Inner, idx: usize) -> EnvOverrides {
        let state = &inner.agents[idx].state;
        let Some(path) = state.worktree_path.clone() else {
            return worktree_setup::env_overrides(None, None);
        };
        let port = state.worktree_port.or_else(|| inner.free_port());
        let state = &mut inner.agents[idx].state;
        state.worktree_port = port;
        let root = state
            .worktree_root
            .clone()
            .or_else(|| worktree_setup::root_of_worktree(&path));
        worktree_setup::env_overrides(port, root)
    }

    pub(super) fn spawn_setup(
        self: &Arc<Self>,
        inner: &mut Inner,
        idx: usize,
        command: String,
    ) -> SpawnOutcome {
        let mut overrides = inner.env_overrides.clone();
        overrides.insert("TERM".into(), Some("xterm-256color".into()));
        overrides.insert("FORCE_COLOR".into(), Some("1".into()));
        overrides.extend(self.worktree_env(inner, idx));
        let mut env = build_agent_env_from_process(&overrides);
        let shell_config = (inner.shell_config)();
        let spec = setup_spawn_spec(&command, &shell_config, Os::current(), &mut env);
        let m = &mut inner.agents[idx];
        let id = m.state.id.clone();
        m.last_exit_code = None;
        self.print(m, format!("Setup: {command}\r\n"));
        let request = PtySpawnRequest {
            cmd: spec.cmd,
            args: spec.args,
            cwd: m.state.project_dir.clone(),
            env,
            cols: m.cols,
            rows: m.rows,
        };
        tracing::info!(agent = %id, cmd = %request.cmd, cwd = %request.cwd, "running the worktree setup");
        let process = match self.backend.spawn(&request) {
            Ok(p) => p,
            Err(err) => {
                tracing::error!(agent = %id, err = %format!("{err:#}"), "setup did not start");
                self.print(
                    m,
                    "Setup could not be started. Restart starts the agent without the setup.\r\n"
                        .into(),
                );
                m.state.ended_at = Some(now_iso());
                self.update_status(m, AgentStatus::Errored);
                return SpawnOutcome::Errored;
            }
        };
        let run_id = self.next_run_id.fetch_add(1, Ordering::Relaxed) + 1;
        m.run = Some(Run {
            run_id,
            setup: true,
            writer: Arc::new(Mutex::new(process.writer)),
            control: process.control,
            alt_filter: AltScreenFilter::default(),
            gate: None,
            title_gate: None,
            check_model: false,
            wrong_model: false,
            reporter: Reporter::None,
            screen: ScreenCache::default(),
            paste_mode: PasteMode::default(),
            keys: Scanner::default(),
            draft: Draft::default(),
            held: None,
            typed: None,
        });
        m.stop_requested = false;
        m.state.pid = process.pid;
        m.state.started_at = Some(now_iso());
        m.state.ended_at = None;
        self.update_status(m, AgentStatus::Starting);
        self.start_io_threads(&id, run_id, process.reader, process.waiter);
        SpawnOutcome::Spawned
    }

    /// The setup process ended (its run is already taken): start the CLI, or say why not.
    pub(super) fn finish_setup(self: &Arc<Self>, inner: &mut Inner, idx: usize, exit_code: i32) {
        let m = &mut inner.agents[idx];
        m.last_exit_code = Some(exit_code);
        let stopped =
            std::mem::take(&mut m.stop_requested) || self.shutdown.load(Ordering::Relaxed);
        if !stopped && exit_code == 0 {
            // Scroll the setup's output away: the CLI's screen is read for its questions, and
            // must hold nothing else. The terminal keeps it in its scrollback.
            let clear = format!("{}\x1b[H", "\r\n".repeat(usize::from(m.rows)));
            self.print(m, clear);
            if self.spawn_locked(inner, idx) != SpawnOutcome::Capped {
                return;
            }
        }
        let m = &mut inner.agents[idx];
        m.state.ended_at = Some(now_iso());
        if stopped {
            self.update_status(m, AgentStatus::Idle);
            return;
        }
        self.print(
            m,
            format!(
                "\r\nSetup failed with code {exit_code}. Restart starts the agent without the setup.\r\n"
            ),
        );
        self.update_status(m, AgentStatus::Errored);
    }
}
