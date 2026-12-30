# Architecture

## Processes

```
 ┌──────────── agent-studio (desktop app, Tauri) ───────────┐  local socket  ┌──────── agent-studio daemon ────────┐
 │ webview: React UI (gui/) · xterm.js per agent             │◄─────────────►│ owns every PTY (portable-pty)        │
 │ Rust shell: connects; spawns the daemon if not running    │ framed JSON   │ AgentManager · Config · Workspace    │
 │ closing = stop an idle daemon, or leave it with agents    │ req/resp+evts │ Sessions · Overview · Usage · MCP    │
 └───────────────────────────────────────────────────────────┘               │ Headless · Notifications · Git       │
                                                                              └──────────────────────────────────────┘
```

The daemon is the same binary as the app (`agent-studio daemon --home <dir>`, hidden). There is no terminal UI and no CLI.

* The daemon is the **only** owner of state. The app holds view state only (selection, focus, scroll)
  plus a terminal emulator per attached agent, fed by output events.
* The daemon keeps running while agents run after the app closes. It stops when asked (`Shutdown`), or with the app when nothing runs.
* Single instance: `daemon.lock` (pid + version + socket name) in the data root. A client that finds a
  stale lock (dead pid) or a version mismatch restarts the daemon (Hydra: `electron/daemon/lifecycle.ts`).

## Transport

* `interprocess` local sockets (tokio): Unix domain socket `<root>/daemon.sock`; Windows named pipe
  `\\.\pipe\agent-studio-<hash(root)>` (`as_core::paths::Paths::daemon_socket_name`).
* Frames: `tokio_util::codec::LengthDelimitedCodec` (u32 BE length, max frame 16 MB) carrying one JSON value each.
* Messages (`as-proto`, adjacently tagged `{"type": "...", "payload": ...}`, snake_case names; `Vec<u8>` fields are base64):
  * client -> daemon: `ClientMsg::Request { id: u64, req: Request }`
  * daemon -> client: `ServerMsg::Response { id, result: Result<Response, String>, code? }` and
    `ServerMsg::Event(Event)` (pushed, no id). A frame that does not parse gets a `Response` with the request's id
    (0 when unknown) and an error string; the connection stays open (an oversized/broken frame closes it). `code` is an optional machine-readable error
    code next to an `Err` (today only `max-agents`, a `CreateAgent` refused by `maxAgents`); older peers omit or ignore it.
  * `Request` (P2): `Hello`, `Ping`, `ListAgents`, `GetAgent`, `CreateAgent`, `KillAgent`, `RemoveAgent`,
    `RestartAgent`, `SendInput` (submit queue; how text is typed per CLI: `agents::submit`), `SendRaw` (bytes), `Resize`, `Broadcast`, `RenameAgent`, `SetModel`,
    `ToggleYolo`, `SetGlobalYolo`, `Subscribe`, `Unsubscribe`, `GetConfig`, `UpdateConfig` (JSON patch), `Preflight`,
    `Status`, `Shutdown { stop_agents }`, `ClientFocus(bool)` (P3),
    `ListSessions(ListSessionsOptions)`, `HideSession { session_id, hidden }`, `ListClaudeProfiles`,
    `SetProjectProfile { project_dir, config_dir }`, `ListProviderModels { provider }` (P4, see *Sessions* below),
    `GetOverview`, `GetOverviewHistory { since_ms }`, `GetOverviewWaits`, `GetOverviewEvents { since_ms, limit }`,
    `GetAgentDetails { agent_id }` (P6, see *Overview* below), `AnswerPermission { agent_id, prompt_id, allow }` (Overview
    Allow / Deny, see *Overview* below),
    `GetUsageState`, `GetUsageSummary { period, project_key }`, `GetUsageReport { provider, days }` (7-90), `RefreshUsage`,
    `UsageVisible(bool)` (P7, see *Usage* below), `GetUpdateState`, `CheckForUpdates` (P10, see *Updates* below),
    `GetMcpStatus`, `StartHeadlessRun`, `ListHeadlessRuns`, `GetHeadlessRun`, `CancelHeadlessRun`, `GetHeadlessRunLog` (P8, see
    *MCP server* and *Headless runs* below), `GetGuiKeybindings`, `CreateGuiKeybindingsFile { content }` (G2b, the desktop app's
    `gui-keybindings.json`, see *GUI client* below).
  * `Response`: `Ok`, `Pong`, `Flag(bool)`, `Hello(HelloInfo)`, `Agents`, `Agent(Option)`, `Ids`, `Buffer { data }`,
    `Config`, `Preflight`, `Status`, `Sessions`, `Profiles`, `Models` (P4), `Overview`, `OverviewHistory`,
    `OverviewWaits`, `OverviewEvents`, `AgentDetails(Option)` (P6), `UsageState`, `UsageSummary`, `UsageReport` (P7), `UpdateState` (P10), `McpStatus { running, port, error, manager_workspace }`,
    `HeadlessRun`, `HeadlessRuns`, `HeadlessRunLog` (P8), `GuiKeybindings { path, exists, rules, error, stamp }` (G2b).
  * `Event`: `AgentOutput { agent_id, data }`, `AgentStatus { agent_id, status, session_id, model }`, `AgentWaiting`,
    `AgentsChanged`, `ConfigChanged`, `DaemonShuttingDown`, `Notification(StudioNotification)` (P3),
    `OverviewSnapshot`, `OverviewEvents` (P6), `UsageChanged(UsageState)` (P7), `UpdateAvailable(UpdateState)` (P10), `HeadlessRunEvent { run_id, data }`
    (one output line), `HeadlessRunChanged(HeadlessRun)` (started / session id captured / finished) (P8),
    `AgentRestarted { agent_id }` (G2b: a new process replaced the agent's old one; sent by `AgentManager::restart` right after the output buffer was
    cleared and before the new process writes. The GUI drops its copy of the screen. It is not part of the buffer and
    not repeated to a new subscriber). New phases add variants only. A client that talks to an older daemon
    gets an error for the Overview and Usage requests; the app then shows "The overview is not available" and keeps working.
* **Sessions (P4)**: `ListSessions` returns `SessionSummary`s (camelCase like Hydra's `ClaudeSessionSummary`, plus
  `provider` and `hidden`) newest first; the daemon scans off the async runtime (`spawn_blocking`) and adds the config's
  `hiddenSessionIds` (hidden sessions are left out unless `includeHidden`). Filters: provider, `limit`, `maxAgeDays`,
  `projectPathPrefix`, `query` (all words, case-insensitive), `includeSidechains`, `forceRefresh`. OpenCode has no
  catalog (empty list). `HideSession` and `SetProjectProfile` edit the config under its lock and answer `Config`
  (the change is also pushed as `ConfigChanged`). `SetProjectProfile.config_dir`: a dir, `""` = default profile, `None`
  removes the mapping. `CreateAgent` with `resume_session_id` resumes that session; for Claude the profile is the one
  that owns the session file, otherwise the project mapping (`claudeProfileByProject`, longest prefix wins).
  `ListProviderModels` merges nothing: discovered models (`codex app-server`, `opencode models --verbose`) replace the
  built-in list, which is the fallback (Claude: built-in aliases only); cached 5 min (failures 30 s).
* **Overview (P6, `as_core::overview` + `as-daemon::services`)**: the daemon runs one `OverviewTracker` (poll every 2 s and
  100 ms after an agent status event, in `spawn_blocking`). Per poll: running Claude agents are matched to the live
  registry entries `<configDir>/sessions/<pid>.json` of every Claude profile (files > 64 KB, symlinks, `.key` files and
  dead pids are ignored; an entry that fails to parse once is reused for one poll) in three tiers, each across all
  agents so an entry is never taken twice: (1) `sessionId`, (2) the entry pid is the agent's PTY pid **or one of its
  descendants** (`sysinfo` process table, at most every 10 s, only when tiers 1 and the agent pid did not match: the
  PTY child may be the login shell wrapping `claude`), (3) same cwd and start time within 10 s, when unambiguous.
  Status = registry (`busy|shell` working, `waiting` needs-you with reason `permission prompt|input needed|other`, `idle`)
  or what Codex / OpenCode report (below); without either, output within 5 s = working else idle; process states give
  starting/finished (exit seen in this run)/failed/not-running (restored or imported, never ran). `quietFor` (working,
  silent >= 5 min) and stale (idle >= 24 h) are flags. A needs-you Claude session also gets `waitingText` from the last
  256 KB of its transcript ("Run: npm test"; cached per agent on file size/mtime/inode). `OverviewSnapshot` is pushed
  only when something meaningful changed (never for timers; clients tick their own clock), `OverviewEvents` with every
  poll's new events (appeared / status with `waitedMs` when leaving needs-you / ended / resumed after a gap > 15 s).
  `GetAgentDetails` reads the last message and the token counts of the newest reply from the transcript on demand.
  **Changes (P8, `overview::changes`)**: each `OverviewSession` may carry `changes { added, removed, files, untracked,
  ahead?, behind?, pr? { number, state open|draft|merged|closed, url, checks? } }` for the agent's working folder (its worktree,
  else its project folder). The tracker never waits for git: `ChangesCache` returns the last value and, when it is
  older than 45 s (or the agent's status changed, debounced to 5 s), starts a background thread running `git status`
  + `git diff --numstat` through `GitRunner`; the PR (`gh pr view --json number,state,isDraft,url,statusCheckRollup`, 10 s
  timeout, only when `gh` is on `PATH`) at most every 5 min, every 60 s while its checks run (`pr.checks`
  passed|failed|running; a cancelled check is failed). At most 2 reads run at once, folders that are no repository give no
  `changes`, and any `git`/`gh` failure just leaves the field out. The field is optional on the wire both ways.
  **Allow / Deny (`overview::permission_prompt`)**: a Claude agent that is needs-you with reason `permission` may carry
  `permissionPrompt { id, question, summary? }`. The daemon replays the last 256 KB of the agent's raw output into a `vt100`
  screen of the agent's PTY size (only for Claude agents with a process; cached per agent on bytes-ever-pushed + size) and
  looks at the **visible rows only** for `Do you want to ...?`, numbered options (`1. Yes`, `2. No`, cursor glyph optional)
  and an `Esc to cancel` footer, with a plain `Yes` option. `id` is a hash of question, summary and options.
  `AnswerPermission` re-renders and re-detects; with no dialog, or another id, it fails with "The prompt changed; open the
  agent to answer it" and writes nothing; otherwise it writes the digit of the `Yes` option (allow) or Esc (deny) through
  `send_raw_input`, the path user keystrokes take, and logs agent id, allow/deny and prompt id at info (never the command).
  Not exposed through MCP. Limits: heuristic on an undocumented UI; Codex/OpenCode are not detected; a PTY resized
  mid-dialog can render differently from the user's terminal.
  **Reported status (`agents::reported`)**: Codex and OpenCode tell their status themselves; the session carries
  `statusReported` (also true for a Claude registry match; absent without a running process or from an older daemon).
  * *Codex*: its default terminal title, read from the PTY output: a spinner in front = working, `[ ! ] Action Required` =
    needs-you (the command it asks about is read from the replayed screen), neither = idle. No setting is passed. A
    changed status kicks a poll; the blinking title does not. A title that never showed a spinner: silence rule.
  * *OpenCode* gets the plugin `opencode-status/agent-studio.js` through `OPENCODE_CONFIG_CONTENT` (appended to the
    user's own value when that is a JSON object, else left alone). The plugin writes
    `opencode-status/<agentId>.json` (state, text, finished turns, a per-spawn token; 1.x also the
    session id, so that a restart continues the conversation), read at every poll. A CLI with
    another plugin API never writes and the silence rule applies.
    2.x (`agents::opencode_version`: `--version`, cached until the program file changes) loads plugins only from a folder
    (`opencode-status/agent-studio-v2/`), has no `--model` (the model goes into the same variable) and is started with
    `--standalone`: its shared background service would not see the agent's environment.
  **Usage limit (`agents::usage_limit`, display only)**: `usageLimit { resetsAt, continuesByItself }`. Claude and
  Codex: read from the replayed visible screen (only when the output changed; Claude: the bottom rows, Codex: the last
  `■` notice until something follows it or a turn runs). OpenCode: a `retry` status about a usage or rate limit
  (2.x: a turn that failed on one).
  Nothing is ever typed into the agent.
  **Notifications**: an agent entering needs-you raises "Needs you" / `<name> needs permission: Run: ls`; the 5 s
  silence notification (`AgentWaiting`) is suppressed for agents that report (Claude matched in the registry, Codex,
  OpenCode), and a Codex or OpenCode turn that ends raises "Agent Finished" once (`AgentEvent::TurnFinished`). Other
  agents keep the silence rule (the `AgentWaiting` event itself still goes to the clients for the sidebar flag).
* **Usage (P7, `as_core::usage` + `as-daemon::services`)**: one `UsageService` in the daemon, all of it synchronous and run from
  `spawn_blocking` (`usage_loop` calls `tick()` every 5 s: the plan limits are read each time, the logs when due).
  * *Tokens*: `UsageStore` scans `~/.claude*/projects/**/*.jsonl` (also `subagents/`) and `$CODEX_HOME|~/.codex/{sessions,archived_sessions}`
    incrementally: per file it remembers size, mtime, inode and the byte offset of the last complete line (a partial last line waits, a
    file that shrank or changed inode is forgotten and re-read, a deleted file keeps what it added). Claude lines count once per
    `message.id:requestId`, Codex lines per session id + the `(total, last)` usage signature (resumed/forked files replay history),
    uncarried Codex compactions are billed once the file is quiet for 10 min. Buckets are per (UTC hour, provider, model, project)
    and kept 400 days; cost is the "API-equivalent" estimate of `pricing::SPECS` (unknown models are tokens only, the total says `>=`).
    Day/week (from Monday)/month windows use the local zone (`chrono::Local`). Cache: `usage-cache.json` (mode 600, atomic, at most
    every 30 s and on shutdown; a version or pricing-version change means one full rescan); it holds counts, models, project paths and
    timestamps, never message text or credentials. Rescan every 60 s (cheap: only appended bytes), first full index of ~1 GB of
    logs takes ~20 s in a debug build and is shown as "Indexing usage... 40 %".
  * *Plan limits*: Claude's come from Claude Code's **status line** (`usage::status_line`), the only documented source; no token is
    read and no request is made. `spawn_locked` gives every interactive Claude agent `--settings
    <data>/claude-status/<agentId>.settings.json`, a file holding `statusLine` and, for a sandboxed agent, `sandbox` (headless runs
    are unchanged; any failure just leaves the status line out, see *Sandbox*). Its command saves the JSON Claude Code pipes in to `claude-status/<account key>/<agentId>.json`. The account
    key is a hash of `oauthAccount.accountUuid` + `organizationUuid` of the profile's `.claude.json` (of the config dir when
    missing), taken at spawn, so another sign-in starts with its own figures; the plan label comes from `organizationType` and the
    rate-limit tier. Because `--settings` hides the user's status line, the effective one is resolved first (project
    `settings.local.json`, project `settings.json`, profile `settings.json`), its other fields are carried over and its command is
    chained. `disableAllHooks` or an unknown `statusLine` shape: nothing is injected.

    | System | User status line | Command |
    |---|---|---|
    | Linux, macOS | any | `sh '<status.sh>' '<out>' ['<user command>']` (the user command is `exec`ed with `sh -c`) |
    | Windows | none | `powershell ... -File "<status.ps1>" "<out>"` (valid in Git Bash and PowerShell) |
    | Windows | yes, Git Bash found | `'<bash.exe>' '<status.sh>' '<out>' '<user command>'` (run by the same bash) |
    | Windows | yes, no Git Bash | not injected |

    Git Bash (`status_line::git_bash`) is `CLAUDE_CODE_GIT_BASH_PATH`, else `bin/bash.exe` of the `git.exe` on the agent's `PATH`,
    else a standard install folder; never a `bash.exe` under `System32` or `WindowsApps` (WSL). The scripts are rewritten at every
    daemon start (LF endings), which also deletes files older than 8 days; an agent's settings file goes with the agent.
    `StatusLimitsReader` runs on every tick: per window the latest `resets_at` (within 5 min = the same window) and inside it the
    **highest** percentage, because an idle session can rewrite old figures; passed windows are dropped; `fetchedAt` is the time of
    the file the figures came from. Two profiles of one account are shown once (the default wins). A profile without figures is
    `not-signed-in` or `unavailable` with a `reason` (`waiting`, `no-plan-limits`, `own-status-line`, `hooks-disabled`). New
    situations are new reasons, not new statuses, so that an older window can still decode a newer daemon. Codex limits are
    passive: the newest `rate_limits` of any rollout line (`ESTIMATED`, with its age).
  * *Alerts* (`usage.alertsEnabled`, default off): once per (provider, account, window, resetsAt, threshold) when a window passes the
    session/weekly alert level (default 80 % / 90 %, other windows 85 %); windows without a reset time, already reset, from a Claude
    account that is not `ok` or from a Codex line older than 30 min never alert. The config's soft daily budgets
    (`usageDailyTokenBudget`, `usageDailyCostBudgetUsd`, `usageBudgetWarningThresholdPct`, default 80 %) alert once at the warning
    level and once at 100 % per local day (the cost budget is skipped while `usage.showCost` is false). Sent keys are kept in
    `usage-alerts.json` (pruned when the window resets / the day ends) so a restart repeats nothing. Delivery is the normal
    notification path: `Event::Notification` with `NotificationKind::UsageLimit` (toast + OS notification when no client is focused).
    Alerts are re-evaluated on every usage change and when the config changes.
  * *Client*: the app holds `state` (pushed by `UsageChanged`), summaries per (period, project) and reports per provider, and asks
    again only when `data_version` moved; old values stay on screen meanwhile.
* **MCP server (P8, `as-daemon::mcp`)**: started with the daemon (`DaemonOptions::mcp`) on `127.0.0.1:<random port>` with
  `rmcp` 3.8 (streamable HTTP, sessions, mounted at `/mcp` of an `axum` router). Tools (Hydra's `hydra_*` renamed, same parameters
  and limits, input validated, errors are tool errors with `isError`): `studio_list_agents`, `studio_create_agent` (never a manager;
  `projectDir` must be an existing absolute folder; respects `maxAgents`, and the refusal suggests `studio_kill_agent`), `studio_send_prompt`, `studio_get_output` (recent output
  as plain text: escape sequences and control characters removed, `\r` redraws collapsed, last N lines, at most 100 000
  characters, the end is kept), `studio_broadcast`, `studio_kill_agent`, `studio_restart_agent`. **Auth**: every request needs
  `Authorization: Bearer <token>`; the token is random per daemon start (two v4 UUIDs), kept in memory and in the workspace's
  `.mcp.json` (`headers`, mode 0600 on Unix), which Claude Code reads for HTTP servers. rmcp also rejects non-loopback `Host`
  headers (DNS rebinding). **Manager workspace** (`<root>/manager-workspace/`, rewritten at every start because port and token
  change): `.mcp.json` (server `studio`), `CLAUDE.md` (Hydra's text with the `studio_*` names) and `.claude/settings.local.json`
  (`enabledMcpjsonServers: ["studio"]`; without it Claude asks to approve the server at start and the daemon-typed first prompt
  answers that dialog instead). `CreateAgent { is_manager: true }`: the daemon replaces the folder with the workspace, forces
  Claude and drops `resume_session_id`; it fails when the server is not running. No limit on the number of managers (Hydra has none).
* **Headless runs (P8, `as_core::headless`)**: `HeadlessOrchestrator` spawns the provider CLI with `build_headless_args` (Claude:
  `-p <prompt> --output-format stream-json --verbose --model <m> [--resume <id>]`) through the same shell wrapping, env sanitising and
  Claude profile env as agents (Windows: retry through `cmd.exe /c`; Unix: own process group), stdin closed. Files in
  `<root>/headless-runs/`: `<id>.jsonl` (stdout lines as they come; stderr as `{"type":"stderr","text":..}`) and `<id>.meta.json`
  (`{"schemaVersion":1,"run":{..}}`, written at every state change); legacy logs without meta are backfilled, a run found
  `running` at start (the daemon died) becomes `errored`. Statuses `running | completed | errored | canceled`; the session id is the
  first `session_id`/`sessionId` of a stdout line; exit code != 0 is `errored` with `CLI exited with code N: <stderr tail>`. Cancel
  = SIGTERM to the process group, SIGKILL after 3 s (Windows: `taskkill /T /F`); the daemon cancels every run at shutdown.
  `ListHeadlessRuns { query, status, limit }` (newest first; the query searches id, prompt, project, model, provider, status, session,
  error), `GetHeadlessRunLog { tailLines (400), maxChars (120 000) }` -> `{ content, totalLines, returnedLines, truncated }` (streams
  the file; the oldest characters are cut when over the cap). Finished runs raise `Notification` `HeadlessCompleted` ("Run <id>
  finished successfully") or `HeadlessErrored` ("Run <id> failed: <error>"). There is no retention (Hydra has none either).
* **P9 requests** (`as_daemon::handler::p9`; all blocking work under `spawn_blocking`):
  * *git* (`as_core::git::GitRunner`, shells out to `git`/`gh`): `GitStatus`, `GitLog`, `GitDiff` (whole/file/staged), `GitDiffStats`,
    `GitStage`/`GitUnstage`, `GitCommit` (stages the listed files, else commits the index), `GitPush`, `GitBranches`, `GitCheckout`,
    `GitCreateBranch`, `GitFileContents`, `GitWorktreeCreate`/`GitWorktreeRemove`, `GitPrFetch`/`GitPrFileDiff` (read-only `gh`).
    Pull request of the checked-out branch (see *Pull request loop* below): `GitPrStatus`, `GitPrRepo`, `GitPrRange`,
    `GitPrPush`, `GitPrCreate`, `GitPrMerge`, `GitPrCheckLog`. Review by a second model: `GetReviewScope`, `StartReview`, `GetReviewResult`.
    `GIT_TERMINAL_PROMPT=0`, timeouts (30 s, 60 s for push/gh), mutations serialized per repository root. A folder that is not a
    repository answers an empty `GitStatus { is_repo: false }`; a missing `git`/`gh` is an error text the panel shows.
  * *files*: `FsReadDir`, `FsReadFile` (1 MiB cap, binary and too-large placeholders), `FsReadImage` (png/jpg/gif/webp/svg/avif/bmp/ico only, 5 MiB cap, same path checks; answers `ImageData` with base64 bytes for the Markdown preview), `FsMtime` (the viewers poll it every second;
    there is no watcher; the GUI's `watchDir` is a poller over it), `FsWriteFile` (GUI editor save: same escape checks as the reads plus
    a dangling or escaping symlink is refused, parent must exist, a directory is an error, 5 MiB cap, `util::write_atomic` and the old
    permissions kept; answers `Ok`), `FsListDirs` (folders matching a typed absolute path or `~`, for the New Agent dialog; not confined to a
    project; answers `DirSuggestions`), `FsSearch` (gitignore-aware walk of at most 20 000 files, `nucleo-matcher` ranking). Relative paths use `/`;
    absolute paths, `..` and symlinks that leave the project are refused (`OutsideProject`).
  * *free terminals* (`as_core::terminals::TerminalManager`, shells per project, `agents::pty::pump` shared reader/waiter threads,
    the same `PtyBackend` as agents so the Windows DSR reply applies; the agent manager uses `pump_with_eof` of the same module): `SpawnTerminal` (new tab, or a pane of `group_id`: with `split_pane` / `split_dir` `horizontal` = to the right, `vertical` = below; both optional, an old client that sends neither splits the active pane to the right),
    `TerminalInput`, `TerminalResize`, `KillTerminal`, `RenameTerminal`, `SubscribeTerminal` (returns the scrollback, then
    `Event::TerminalOutput` goes to that connection only; subscribe first, snapshot second, so a chunk may repeat but never gets lost),
    `UnsubscribeTerminal`, `GetTerminalLayout`, `ActivateTerminal`, `ResizeTerminalPane { project_dir, pane_id, axis, delta }` (moves the divider nearest above the pane along `axis` by `delta` percentage points; answers the layout), `ListTerminals`. Events to everyone: `TerminalExit`,
    `TerminalLayoutChanged { project_dir, layout }` (groups, panes, labels; an exited terminal leaves the layout like in Hydra). **Layout tree**: a group (tab) carries `tree`, a `FreeTerminalNode` (`as_core::terminal_tree`): `{"type":"leaf","paneId":..}` or `{"type":"split","dir":"horizontal"|"vertical","ratio":1-99,"a":..,"b":..}` (`horizontal` = `a` left of `b`, `vertical` = `a` above `b`, `ratio` = percent for `a`, kept in 10-90 by resizes); `pane_ids` stays the leaves in reading order, so a client that ignores `tree` (or a daemon that never sent one) still draws the panes side by side. Closing a pane promotes its sibling.
    Lifecycle from the config at use time: `explicit` keeps all, `lru` evicts the least recently active terminal when spawning past
    `freeTerminalMaxCount`, `idle` is swept every minute (`freeTerminalIdleTimeoutMinutes` without input). Scrollback cap =
    `freeTerminalScrollbackLines` x 200 bytes. **Persistence**: the layout (not the shells) is written to `terminals.json` (atomic, debounced 500 ms after every layout change, once more before the shells are closed at shutdown and never after): per project the tabs with their trees, the active tab / pane, and per pane its label and working directory. At daemon start the file is only read (tolerantly: a corrupt file is kept as `terminals.json.corrupt` and means "nothing saved"). The first `GetTerminalLayout` (or `SpawnTerminal`) of a project spawns fresh shells into the saved layout, each in its saved folder (the project folder when that is gone), under new terminal ids and tab ids, at most `freeTerminalMaxCount` in total (further panes are dropped from the tree; with no room at all the saved layout is kept for later); a project that was never opened keeps its saved layout in the next write. Shells do not survive a daemon stop, their history does not either.
  * *skills*: `ScanSkills`, `ToggleSkill` (Claude: `enabledPlugins` of the profile's `settings.json`, atomic write, other keys kept;
    Codex: `SKILL.md` <-> `SKILL.md.disabled`, only for files the scan lists).
  * *open-in*: `ListOpenTargets` (editors found on PATH or as macOS app bundles, file manager, terminal, `$EDITOR`), `OpenIn`.
  * *Hydra import*: `PreviewHydraImport`/`ApplyHydraImport` (`as_core::hydra_import`; Hydra's files are only read; unknown config keys
    ignored, bad values skipped per key, agents merged by id and session id; Hydra's keybindings are not imported). `ExportDiagnostics` writes `<root>/diagnostics/<timestamp>/{snapshot.json, logs/}`
    (last 5 logs, 1 MiB each; keys named token/secret/password/credential/apikey/authorization are redacted).
  * *worktree mode*: `CreateAgent { work_mode: worktree }` creates `<repo>/.worktrees/<branch>` on branch `studio/<name>-<id>`
    before the spawn; the agent's `project_dir` is the worktree. Removing the agent deletes the worktree and branch only when clean.
    So that the project can run there (`agents::worktree_setup`):
    * `worktree_base` is the start point of the new branch (default: the current one), always with `--no-track`.
    * `.worktreeinclude` (repository root, gitignore syntax): files that match it, are ignored and untracked are copied
      (`git::worktree_include`; no overwrite, no symlinks, permissions kept; a failed copy is only reported).
    * A block of 10 ports per worktree agent, lowest free one from 20000 to 29999 among all known agents. Setup and CLI get
      `AGENT_STUDIO_PORT`, `AGENT_STUDIO_PORT_COUNT` and `AGENT_STUDIO_PROJECT_ROOT` (main checkout) at every spawn.
      The ports are only numbers: nothing checks that they are free on the machine.
    * One setup command per project, typed by the user (`GetWorktreeSetup` / `SetWorktreeSetup`, config
      `worktreeSetupByProject` keyed by the main checkout; never read from the repository). It is a first process of the agent
      (`agents::manager::setup_run`), in the user's shell (Windows without a login shell: `cmd.exe`), with status `starting`.
      The app types nothing into it (`SendInput` and `Broadcast` refuse; keys typed in the terminal pass). Exit 0 starts the
      CLI in the same agent; another code leaves it `errored` with the output, and a restart starts the CLI without the setup.
      Stop, restart or a daemon stop during it end it, and it does not run again. The first prompt goes to the CLI.
* **TypeScript types**: the wire types derive `ts_rs::TS`; `gui/src/bridge/generated/` is generated from them and checked by `crates/as-proto/tests/ts_bindings.rs` (see the AGENTLOG, "Cleanup").
* **Updates (P10, `as_core::updates`)**: `GetUpdateState` (no network) / `CheckForUpdates` (asks now, also with `checkForUpdates: false`)
  answer `Response::UpdateState`; `Event::UpdateAvailable(UpdateState)` is pushed once per newly found version. The daemon checks 10 s
  after start and every 6 h when `checkForUpdates` is on: one `GET https://api.github.com/repos/kawashita86/agent-studio/releases/latest`
  through the `HttpClient` seam of `as_core::http` (no credential). `404` = no release yet, network errors /
  rate limits only change `UpdateState.status` (`offline`, `rate_limited`, `failed`), drafts and prereleases are ignored, versions are
  compared as semver. The state carries the install method guessed from `$APPIMAGE` and `current_exe()` (`appimage`, `deb`,
  `mac_app`, `msi`, `manual` for dev builds and hand-copied binaries) and a one-sentence upgrade `hint` with the download URL of the installer that
  matches the install method (`agent-studio-<tag>-<os>-<arch>.AppImage|deb|dmg|msi`, named by the release workflow). The binary is never replaced. `AGENT_STUDIO_UPDATE_URL` overrides the API URL (tests,
  manual checks). The app shows a banner and a *Check for Updates* action in Settings > About.
* **Overview history (`<root>/overview-history/v1-YYYY-MM-DD.jsonl`, mode 600, folder 700)**: one writer (the daemon).
  Lines: `{"start":<ms>}` (each daemon start; time between the last point and the next one is *unmeasured*),
  `{"point":[at,needsYou,working,idle,total,{agentId:status}]}` every 5 s (a trailing `1` marks a delta line: only the
  changed statuses, `null` for a gone agent; the first point of a run and of each file is full; agents ended for over an
  hour and not-running ones are not written), `{"event":{...}}` (written field by field). Flushed every 5 s and on
  shutdown; files of days that ended more than 8 days ago are deleted, then the oldest until the total is <= 20 MB; a
  day over 2 MB goes on in `-2`, `-3`. Memory: 1 000 events, 6 h of points; the wait ledger (moves in/out of needs-you,
  measured stretches, starts; 9 days) is rebuilt from every file at start. Unknown formats, links, other file types and
  files > 4 MB are never read; malformed lines and records dated > 1 min ahead are skipped.
* **Startup import**: after the daemon is up, when `importSessionsOnStartup` is set, every catalog's sessions
  (`sessionImportLimit`, `sessionMaxAgeDays`, `sessionImportProjectPrefix`, minus `hiddenSessionIds`, minus sessions
  without prompt and messages) become idle `sess-<id8>` agents without process, each with the provider that saved it; they
  are not persisted in `workspace.json` and the first input resumes them.
* **Session-id discovery**: after every spawn the manager asks the `SessionLocator` (catalog based) at once and then after
  2.5 s x 1.6^n (max 30 s) until it settles, the process exits or the daemon stops; a match is by project dir (prefix),
  latest user prompt hint, or "modified since start - 5 min"; ids of other agents are skipped.
* Requests of one connection are answered **in order** (so `SendRaw` keystrokes never reorder); use several
  connections or pipeline by id for parallelism.
* Handshake: first request is `Hello { client_version }`; the reply carries daemon version, `PROTOCOL_VERSION` and pid.
  Version policy (`as_proto::lifecycle::ensure_daemon`): on a `major.minor` or protocol mismatch an **idle** daemon
  (no running agent) is shut down (`Shutdown { stop_agents: false }`) and replaced; a daemon with running agents is
  never restarted automatically: the client keeps using it (warning) when the protocol matches and fails with an
  actionable error when it does not.
* Notifications (P3, `as-daemon::notifications`, rules of Hydra's `DaemonNotificationService`): `agent_waiting` ("Agent Finished" / "<name> is waiting for input"), `agent_idle` ("Agent Completed"), `agent_errored` ("Agent Error"), `agent_started` ("Agent Started"); status notifications are de-duplicated per agent. Every notification is broadcast as `Event::Notification`; an OS notification (`notify-rust`, cargo feature `desktop-notifications`, default on) is shown only while no client reported `ClientFocus(true)`.
* Output streaming: `Subscribe { agent_id }` returns the buffered output (<= 2 MB raw bytes) and from then on
  `Event::AgentOutput` chunks are pushed to **that connection only**. Subscriptions belong to the connection: after a
  reconnect, subscribe again. Status/waiting/agents-changed/config events go to every client. A client whose outgoing
  queue overflows (8192 messages) is disconnected instead of silently losing PTY bytes.
* PTY output is **bytes** (`Vec<u8>`), not `String`: a chunk can split a UTF-8 sequence.
* Shutdown: `Shutdown { stop_agents: true }` kills all agents (waits up to 5 s), saves the workspace, broadcasts
  `DaemonShuttingDown`, exits. `stop_agents: false` is refused while any agent is active ("leave running" simply disconnects). SIGTERM/Ctrl+C behave like `stop_agents: true`; SIGHUP is ignored.
* Lock file `daemon.lock`: `{ pid, version, socket, started_at }`, written after the socket is bound. A daemon counts as
  alive only if the pid exists **and** the socket accepts a connection; otherwise lock + socket file are removed.
* Spawning (`spawn_daemon`): `current_exe daemon --home <root>`, stdio null; Unix: own process group; Windows:
  `CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS | CREATE_NO_WINDOW`. Clients retry connecting with backoff for 5 s.

## GUI client (Tauri)

`crates/as-gui` (member of the root workspace, `agent-studio` binary) is the only client. It hosts `gui/` (Hydra's React
renderer) in a webview. The only seam between UI and backend is `gui/src/bridge`; see its README for the method table.

The Modern Workspace layout is common to all color themes. `useAppearance` owns the DOM theme and the optional
`agentStudio.appearance:v1` webview-local override for Modern Workspace Soft. Without that override the renderer follows
`AppConfig.theme`; the three daemon theme identifiers and wire contracts are unchanged. Soft is never sent in an update-config request.


* **Shell (Rust, generic).** `as_gui::link::DaemonLink` owns one shared `DaemonClient`. Commands: `app_info`, `daemon_request`
  (JSON of `Request` in, JSON of `Response` out, daemon errors as a `{ message, code? }` rejection, no per-method code),
  `daemon_status` and `next_events` (below). At
  start, in the background (never blocking the window), it runs `ensure_daemon` (the GUI binary hosts the daemon: `current_exe daemon
  --home <root>`), queues every `Event` and every status change `{ connected, error? }` for the page. When the connection
  drops it reconnects with backoff (0.5 s doubling to 5 s) through `ensure_daemon` (so a stopped daemon is started again)
  and announces `connected: true`, which is the front end's cue to re-subscribe. Data dir: `AGENT_STUDIO_HOME` or `--home <dir>`.
  Closing the window stops the daemon only when no agent runs (see the quit flow).
* **Events are pulled** (`as_gui::event_queue`). The page calls `next_events { session }` in one loop (`tauriTransport.ts`) and gets
  the queued `{ event }` / `{ status }` items in order: at once, or when something arrives, or an empty batch after 25 s; about
  1 MB per batch. `emit` and `Channel` are not used for this, because Tauri runs them as `eval` scripts that WebKitGTK retains.
  A new `session` (page reload) takes over: the older request is released, queued events are dropped (the new page reads the state
  itself) and the latest queued status is kept. More than about 16 MB waiting: the queue is dropped and the page gets a
  disconnected then the current status, which makes it re-subscribe (the dropped terminal output is not replayed to open panes).
* **Subscriptions** live in the TypeScript layer (`daemonApi.ts` / `streams.ts`): the GUI subscribes every non-idle agent (the daemon
  pushes output only to subscribed connections), serves `getAgentBuffer` from `Subscribe`'s buffer, forgets removed agents and resubscribes
  after a reconnect. It reports window focus with `ClientFocus`, so OS notifications appear only while the GUI is unfocused.
* **G2a method groups** (`gitApi.ts`, `filesApi.ts`, `terminalsApi.ts`, `nativeApi.ts`, each a `MethodGroup` over `BridgeContext`): git panel
  (status as three path lists, "commit all" = status + `GitStage` + `GitCommit`, diff = HEAD vs work tree from two `GitFileContents`), editor
  (agent id -> project dir, `FsWriteFile`, a **polling watcher**: `watchDir` polls `FsMtime` every second for the root, the directories listed and
  the files opened, at most 64 paths per agent, and emits Hydra's `onFsWatchEvent`), free terminals (the daemon's layout passes through with its
  split `tree`; `SubscribeTerminal` per pane gives a streaming decoder per terminal; after a reconnect the layouts of projects that had terminals
  are fetched again, which respawns the shells of a restarted daemon, and announced), and native pieces (`OpenIn`/`ListOpenTargets`, `FsListDirs`,
  Tauri dialog + opener plugins, web clipboard). The shell stays generic: its only additions are the two plugins and
  `capabilities/default.json` (`dialog:allow-open`, `opener:allow-open-url` for `http(s)`/`mailto`).
* **Diff review comments** (front end only, `gui/src/components/GitPanel/comments/`, not in Hydra): drafts are kept in memory per agent
  id. A comment stores the lines it was written on; when the reloaded diff no longer has them at that place it is shown apart as
  outdated, never under other lines. Sending re-reads the commented files and asks `ListAgents` + `GetOverview` again, then uses the
  Chat box's `SendInput`. It refuses unless the agent runs and is not `needs-you` or starting, because the final Enter would answer
  an open dialog. Only what the Overview detects can be refused.
* **Pull request loop** (`as_core::git::{pr_flow, pr_status, pr_log}`, `gui/src/components/GitPanel/PullRequest/`, not in
  Hydra): the Git panel's *Pull request* tab takes the checked-out branch to a merged PR. `GitPrStatus` = `gh pr view <branch>`
  (only "no pull requests found for branch" means none; any other failure is an error, so nobody creates a duplicate).
  `GitPrCreate` pushes `refs/heads/<branch>` to origin with `-u`, never forced, then `gh pr create` with the body in a temp
  file (`gh` does not push when it cannot ask). `GitPrMerge` = `gh pr merge --squash|--merge|--rebase --match-head-commit`
  with the commit the confirmation showed; never `--admin`, `--auto` or `--delete-branch`. The app enables Merge only for an
  open, non-draft PR without failed, cancelled or running checks and with `mergeStateStatus` `CLEAN` or `HAS_HOOKS`. The tab
  reads again every 30 s only while it is open, the window is not hidden and checks or `mergeable` are pending.
  `GitPrCheckLog` reads `gh run view --job <id> --log-failed`, cut to the last 60 lines / 6000 characters around the last
  `##[error]`; "Send to agent" previews the message and uses the same `sendBlocker` as the diff comments.
  These requests are answered outside the client's request queue (`connection::answered_aside`), so a slow `gh` does not
  hold back typed keys. An older daemon answers "malformed request", which the bridge turns into a readable message.
* **Second-model review** (`as_core::{review, git::review_diff}`, `gui/src/components/GitPanel/SecondReview/`, not in
  Hydra): another CLI reads what an agent changed and can change nothing. `GetReviewScope` / `StartReview` diff the working
  tree against the merge base of the given base, else the branch this one was created from, else `origin/HEAD`, else the
  last commit (the branch itself as base: its upstream), plus untracked, not ignored text files. Binary files are left out,
  and whole files past 300 000 characters (named in the prompt and in the scope). The index is not written. The run is a
  headless run with its own arguments, the prompt on stdin and a short label as its stored `prompt`; `HeadlessRun.review`
  holds the scope. How each reviewer is kept read-only (`review::invocation`, pinned by tests):

  | CLI | What prevents writes |
  |---|---|
  | Claude | `--tools Read,Glob,Grep --permission-mode dontAsk --strict-mcp-config --setting-sources user` (plan mode is not read-only) |
  | Codex | `exec --sandbox read-only` |
  | OpenCode | no sandbox: `OPENCODE_CONFIG_CONTENT` denies `*` and allows read, grep, glob, list, globally and for the `build` agent; `OPENCODE_PERMISSION` is removed; 2.x gets `--standalone`; an unreadable version refuses the review |

  The program that passed preflight is the one that runs. `GetReviewResult` reads the answer out of the run's log (per CLI),
  parses the JSON object it ends with (else the plain text is offered) and compares a hash of the diff with the one that was
  reviewed. The three requests are answered aside of the request queue. A new request and not a flag of `StartHeadlessRun`,
  so that an older daemon refuses it. Not covered: hooks, plugins and MCP servers that the user's or the project's own
  CLI configuration start (Claude hooks, OpenCode plugins, Codex MCP servers are outside these limits).
* **G2b shell additions** (`as_gui::{native, quit, gui_log}`, glue in `shell.rs`; Tauri commands `log_event`, `open_in`, `list_open_targets`,
  `quit_app`, window event `confirm-quit`; all reached from TypeScript through `RawTransport.shell`):
  * *Quit flow.* The main window's `CloseRequested` is held (`prevent_close`), the shell asks the daemon for `Status` (2 s timeout) and `quit::decide_close`
    decides: no agents running or no answer -> exit at once; otherwise emit `confirm-quit` (running count) and keep the window. The renderer's dialog calls
    `quit_app { stopAgents }`: `true` sends `Shutdown { stop_agents: true }` (the daemon stops its agents and exits) and exits the app, `false` exits the app
    only (the daemon is a separate detached process and keeps the agents alive). Cancel is renderer-only. With nothing running the daemon is stopped on close.
    The same flow runs for quits that are not a window close (macOS Cmd+Q, the app menu's Quit, the Dock's Quit): `shell.rs` handles
    `RunEvent::ExitRequested`, and when `quit::ExitGate::intercepts(code)` (implicit request: `code` is `None`) it calls `prevent_exit` and spawns the flow. Every
    decision to exit goes through `exit_now` -> `ExitGate::begin_exit` -> `AppHandle::exit(0)`, whose own `ExitRequested` (with a code) is let through, so there is no loop.
    A `Confirm` shows, unminimizes and focuses the window first. There is no tray icon (Hydra has none).
  * *Window.* Created from `tauri.conf.json` like Hydra's `createWindow`: 1200x800, minimum 800x600, `backgroundColor` `#262624`, `visible: false` until the page
    finished loading (`on_page_load`; a 4 s fallback shows it anyway). On macOS `titleBarStyle: Overlay` + `hiddenTitle` + `trafficLightPosition` 16,14 (the other OSes
    ignore these keys); the header leaves 80 px for the traffic lights and is the drag area through `data-tauri-drag-region` (`-webkit-app-region` does not work in
    Tauri; capabilities `core:window:allow-start-dragging` / `allow-internal-toggle-maximize`). Size, position and maximized state are kept in `<config dir of the app
    identifier>/.window-state.json` by `tauri-plugin-window-state` (flags SIZE | POSITION | MAXIMIZED; the saved position is only used when it intersects a connected
    monitor). Tauri's default app menu on macOS gives Cmd+C/V/Q.
  * *Open-in* runs in this process (`as_core::open_in`), not in the daemon: a daemon started by systemd/launchd has no display. The dev bridge keeps the daemon route.
  * *Renderer log.* `window.hydra.logEvent` -> `log_event` -> `gui_log::record` -> `tracing` target `renderer` -> `<root>/logs/agent-studio-gui.<date>`
    (JSON lines, same daily rotation as the daemon's `daemon.<date>`; the dev bridge writes the same file). Credentials are redacted and sizes capped before writing.
    `ExportDiagnostics` takes the newest logs of that folder, so the bundle contains the GUI log.
  * *`gui-keybindings.json`.* The desktop app's `mod+x` rules (Hydra syntax, `gui/shared/keybindings.ts`). The daemon
    reads the raw file (`as_core::gui_keybindings::read`, tolerant) and creates a template on request (atomic, never replaces); TypeScript merges and validates; changes are
    found by polling `GetGuiKeybindings`' `stamp` once a second.
* **Dev bridge** (`agent-studio --dev-bridge [--home DIR]`, dev/test tool): no window, the same plumbing behind a WebSocket on
  `127.0.0.1:<random port>`; connections need `?token=<random token>`; one line `DEV_BRIDGE ws://127.0.0.1:<port> token=<token>` goes
  to stdout. Frames: `{id, request}` -> `{id, result|error, code?}`, pushes `{event}` / `{status}`. It lets the Vite UI run in a normal browser
  (`?bridge=...&token=...`) against a real daemon in a temp home, for browser automation and screenshots. Several tabs share the shell's
  one daemon connection (and its subscriptions). Besides protocol requests it answers `{"kind":"shell","command":"log_event","args":{"event":{..}}}` (the renderer log); no
  other shell command exists there.
* The library part of the crate holds everything unit-testable and does not link Tauri (test binaries linking Tauri do not start on
  Windows); the Tauri glue is `src/shell.rs`. `tests/bridge.rs` runs the link and the dev bridge against an in-process daemon with the fake PTY backend.

## Data root (`as_core::paths::Paths`)

`AGENT_STUDIO_HOME` or the OS config dir (`~/.config/agent-studio`, `~/Library/Application Support/agent-studio`,
`%APPDATA%\agent-studio`):

| File | Content |
|------|---------|
| `config.json` | `AppConfig` (Hydra `shared/types.ts` `AppConfig`, camelCase keys, defaults filled in, plus our own keys such as `worktreeSetupByProject`) |
| `gui-keybindings.json` | the **desktop app's** key overrides `[{ "command": "...", "keys": "mod+x" }]` (Hydra syntax, merged with the defaults by the front end; created when the user opens it from Settings > Shortcuts) |
| `workspace.json` | persisted agents, restored at daemon start |
| `terminals.json` | free-terminal layout per project (tabs, split trees, pane labels and folders); shells are respawned lazily after a restart |
| `daemon.lock`, `daemon.sock` | daemon single instance + socket |
| `logs/` | `tracing` JSONL logs, daily rotation: `daemon.<date>` (daemon), `agent-studio-gui.<date>` (desktop app + renderer events; also the dev bridge) |
| `headless-runs/` | `<id>.jsonl` log + `<id>.meta.json` index entry per headless run |
| `overview-history/` | overview events and samples (8 days, ≤ 20 MB) |
| `usage-cache.json` | usage store: file offsets, hourly buckets, dedupe keys, newest Codex limits (mode 600) |
| `usage-alerts.json` | usage alerts already sent (key + when it stops mattering) |
| `claude-status/` | the status line scripts, one `--settings` file per Claude agent, and what Claude Code reported per account (`<key>/<agentId>.json`; user-only, deleted after 8 days) |
| `opencode-status/` | the OpenCode status plugin and one status file per OpenCode agent |
| `manager-workspace/` | cwd of the MCP manager agent (`.mcp.json` with the bearer token, `CLAUDE.md`, `.claude/settings.local.json`); rewritten at every daemon start |

## External files read (never written, except skill toggles and the MCP manager)

| Path | Used for |
|------|----------|
| `~/.claude*/projects/<slug>/<session>.jsonl` (+ `$CLAUDE_CONFIG_DIR`, optional `sessions-index.json`) | session catalog (P4), resume, usage, transcript history |
| `~/.claude*/sessions/<pid>.json` | live status / "needs you" (undocumented) |
| `~/.claude*/.claude.json` (`oauthAccount` ids, plan type) and the `settings.json` / `settings.local.json` of profile and project (`statusLine`, `disableAllHooks`) | account key and plan label of the plan limits, the user's own status line. No sign-in token is read |
| `~/.codex/{sessions,archived_sessions}/**/rollout-*.jsonl` (`$CODEX_HOME`) | Codex session catalog (P4) + usage (tokens and passive limits) |
| `~/.claude/settings.json`, `~/.claude/plugins`, `~/.codex/skills` | skills tab |
| `~/.claude*/.claude.json` (`mcpServers`, `projects[dir].{mcpServers,disabledMcpServers,enabledMcpjsonServers,disabledMcpjsonServers}`), `~/.claude*/settings.json` (`permissions.deny` `mcp__<server>__<tool>`), `<project>/.mcp.json`, Claude plugin `.mcp.json` / `plugin.json`; `$CODEX_HOME/config.toml` + `<project>/.codex/config.toml` (`[mcp_servers.*]`); `~/.config/opencode/opencode.json(c)` + `<project>/opencode.json(c)` / `.opencode/` (`mcp`, V1 and V2 layouts) | MCP view (`as_core::mcp`). **Written** only by an explicit change in that view: surgical edits (comments and key order kept: `jsonc-parser` CST, `toml_edit`), atomic rename, a copy of every file first in `<data>/mcp-backups/<change id>/` (last 30 kept, `McpUndo` restores). Literal secrets are masked before anything reaches the GUI |

## Network access

Only one outgoing request exists, from the daemon with a short timeout: the update check
(`api.github.com/.../releases/latest`, no credential, opt-out `checkForUpdates: false`). Agents talk to their providers on their own.
The MCP view's health check (only while that view is open, or on "Test") connects to the MCP servers the user configured, exactly as
the agent CLIs would (`rmcp` client: stdio servers are started with the configured command and environment, HTTP servers are reached
with the configured headers), and runs `claude mcp list` per Claude profile. It never starts a server the user has not accepted
(Claude project servers pending or rejected, Codex/OpenCode project stdio servers) unless "Test" is pressed on that server.

## Sandbox

`AgentConfig.sandbox` (`as_core::agents::sandbox`) is the step between asking and YOLO, for Claude outside native Windows; the
daemon clears it otherwise. It excludes `yolo`: when both are asked the sandbox wins, and turning YOLO on (also globally) turns
the sandbox off. The CLI gets `--permission-mode acceptEdits` and `{"sandbox":{"enabled":true,"autoAllowBashIfSandboxed":true,
"failIfUnavailable":true}}`. There is exactly one `--settings`: the status line's file, or the JSON inline when the agent has no
such file (user's own rules, no service, write failure). It never starts without the sandbox: on Linux `bwrap` and `socat` must
be on the agent's `PATH` and a trial run must be able to nest a user namespace (AppArmor can forbid it; checked before the
worktree is made and at every spawn until it passed once), and `failIfUnavailable` makes Claude
exit, with its message in the terminal and the agent `errored`, when the sandbox fails for another reason. It covers shell
commands only, not Claude's file tools, hooks or MCP servers, and headless runs do not use it. Codex keeps its own sandbox.

## Startup dialogs and first prompts

`agents::startup` holds the automatic startup input (`/rename`, the first prompt) and Chat messages while a CLI cannot take them:

* **Dialogs** (`TrustGate`, Claude and Codex): folder trust, project MCP server approval, custom API key, Claude's bypass-mode
  warning, Codex's Windows sandbox question and the one after a failed setup. They are matched by tolerant phrases in the output;
  each kind needs its own answer (Enter or a digit typed by the user), then new output and a settle time. Meanwhile the agent
  reports "needs you". Unanswered for 5 minutes, the held input is dropped and logged.
* **Sandbox setup** (Codex on Windows) needs no answer. Its clock keeps drawing, so the screen is replayed once a second and the
  setup is over when its text is gone (limit 15 minutes).
* **Ready**: once the CLI set its own window title (`TitleGate`; the program path that ConPTY sets does not count), plus 1.5 s, or
  for Claude and Codex a fifth of the start time (at most 10 s). Claude must also show its input box (a `>` row under a rule
  or a box edge); if none is recognised 20 s later, the app goes on. Without a title, Claude is ready when the replayed screen, 20 s
  after something was drawn, shows no question. Codex never is: its screen looks ready long before it asks about the sandbox.
  After 60 s without a title it "needs you", and an Enter in the terminal then says that it is ready (titles switched off).
  An empty title takes Codex's earlier one back: it is closing.
* **Claude's auto-mode question** ("Make auto mode your default permission mode?", "Yes" preselected) is over once the replayed
  screen no longer shows it, because Esc and any letter close it too.
* **OpenCode's model**: its first input waits until the model line shows the chosen model (20 s at most when the name is unclear).
  While it shows its own hosted service instead, nothing is sent and the agent "needs you"; Enter in the terminal overrules.
* **Typing** (`Shared::submit`, all messages and `/rename`): look at the screen, type, wait until the text shows, look again,
  press Enter. **Enter is never pressed for a text that was not seen** (`submit::Expected`: it shows once more than before, or
  is new in the input box). The wait has no limit. After 30 s the agent "needs you" ("Press Enter in the terminal if your
  message is still there"); if the user presses Enter in the terminal meanwhile, the app presses none. Following messages
  wait their turn. A question in between holds the Enter; the text is typed again if it has not shown 5 s after
  the answer. Afterwards the text
  must have left the input box (`submit::text_in_input`); while it stays, Enter is pressed again (5 times at most), never at a
  question or permission dialog. Claude gets no second Enter otherwise.
* The input after `/rename` keeps 1.5 s distance from it. The gate closes for good after the last startup Enter.
* **The user's text**: an input box may hold what the user typed and did not send. The app writes no Enter of its own, and a
  restart writes nothing by itself. `agents::draft` follows the keys (not the terminal's replies): characters, pastes,
  Backspace, Enter, Ctrl-C, Ctrl-U; history recall makes the content unknown.
  * `/rename` is typed only into an empty box. Else it stays pending, the rest of the startup goes on, and it is typed 1.5 s
    after the box is empty. Messages and first prompts do not wait.
  * While `/rename` is typed, the user's keys are held and written after it, at the latest after 10 s, or at once when a
    question comes up. Terminal replies are never held. Keys released early are never followed by a further Enter.
* **Permission questions**: Enter answers them, so messages, first prompts and `/rename` wait, in order and without a limit, until
  the user has answered (`Shared::asks`: Claude by its screen, Codex by its title, OpenCode by its status file). After the
  answer the app waits 1.5 s more: a slow CLI is still busy with it.
* Nothing is typed once the agent was asked to stop.
* **A stopped agent stays stopped**: what the terminal sends by itself (focus, mouse and device replies) starts no process
  and is dropped. A real key starts it. When a process ends, the daemon adds a sequence to its output that switches off mouse,
  focus and paste reports and shows the cursor. The alternate screen stays.
* **Session id before a new process**: a restart, or input to a stopped agent, asks the session locator once when no id is
  known yet, so that the new process resumes the conversation.

**Windows Installer**: an app opened by the MSI inherits the Redirection Trust policy, and so do the daemon and agents: junctions made
by a normal user fail with error 448. `as_gui::redirection_trust` reopens the app once through Explorer (marker file in the data
folder against a loop); preflight tells a blocked CLI from a missing one.

## Crates

| Crate | Responsibility |
|-------|---------------|
| `as-core` | all domain services, synchronous or tokio-based, no UI, no socket (`agents::{manager, startup, model_catalog}`, `sessions::{claude, codex, transcript, profiles, locator}`) |
| `as-proto` | `Request`/`Response`/`Event` enums and frame codec helpers |
| `as-daemon` | socket server, client registry, event fan-out, lock/lifecycle, MCP server, OS notifications |
| `as-gui` (bin `agent-studio`) | Tauri shell: argv dispatch (`daemon` or window), `app_info`, `daemon_request` seam, quit flow, open-in, renderer log; front end in `gui/` |
