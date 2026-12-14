# MCP manager (2026-12-14)

One place in Agent Studio to see, check and manage the MCP servers that Claude Code, Codex and OpenCode agents can use. This is an
Agent Studio feature with no Hydra counterpart.

Mockups: four artboards (main inventory, detail drawer, add server, agent touchpoints) were reviewed and approved before implementation.

## Problem

Every CLI keeps its MCP servers in its own files, formats and scopes. A server added to Claude is missing in Codex. A token that
expired shows up only when an agent fails mid-task. A project `.mcp.json` waits for approval nobody gave. Nothing shows all of this
in one place: the CLIs list only their own servers (`claude mcp list`, `codex mcp list`, `opencode mcp list`), and desktop managers
for MCP servers (and the registries) target Claude Desktop / Cursor / VS Code rather than these three CLIs.

## Decisions (approved)

| Topic | Decision |
|-------|----------|
| Scope v1 | Boards 1–3: inventory with health and tools, detail drawer (test, sign in, on/off, remove, per-tool switches, configuration, logs), add / copy across CLIs with a preview of every file change. Board 4 (agent touchpoints: MCP chips on agents, "new agent" warnings) is a follow-up |
| Writes | Edit the CLIs' files directly, surgically: comments, order and unknown keys kept (`jsonc-parser` CST for JSON/JSONC, `toml_edit` for TOML), atomic rename, a backup of each file per change, Undo. No shelling out to `claude mcp add` (no preview, no undo, not available for every scope) |
| Health | Checked when the MCP view opens; the daemon caches the report for 5 minutes. "Check health" forces a new check, "Test" checks one server |
| Placement | A fourth header tab, "MCP" (`ViewMode::Mcp`), next to Chat / Grid / Overview, plus the palette command "Show MCP servers" |

## Config files (what `as_core::mcp` reads and writes)

| CLI | Scope | File | Shape |
|-----|-------|------|-------|
| Claude Code | user | `<profile>/.claude.json` (default profile: `~/.claude.json`) | `mcpServers.<name>` |
| | local | same file | `projects[<dir>].mcpServers.<name>` |
| | project | `<project>/.mcp.json` | `mcpServers.<name>`; approval in `projects[<dir>].{enabledMcpjsonServers,disabledMcpjsonServers}` or `enableAllProjectMcpServers` |
| | off per project | `<profile>/.claude.json` | `projects[<dir>].disabledMcpServers` |
| | tools | `<profile>/settings.json` | `permissions.deny: ["mcp__<server>__<tool>"]` |
| | plugin | `plugins/installed_plugins.json` + plugin `.mcp.json` / `plugin.json` | read only, name `plugin:<plugin>:<server>` |
| | claude.ai connectors | none (only `claude mcp list`) | read only, discovered during the health check |
| Codex | user / project | `$CODEX_HOME/config.toml` (`~/.codex`), `<project>/.codex/config.toml` | `[mcp_servers.<name>]` with `command/args/env/cwd` or `url/bearer_token_env_var/http_headers/env_http_headers`, `enabled`, `enabled_tools`, `disabled_tools`. No SSE |
| OpenCode | user / project | `~/.config/opencode/opencode.json(c)`, `<project>/opencode.json(c)` or `.opencode/` | V1 `mcp.<name>` (`type: local` + `command` array + `environment`, or `type: remote` + `url` + `headers`; `enabled`; `tools` map). V2 `mcp.servers.<name>` with `disabled` and `permissions` deny rules. `{env:NAME}` references. No SSE |

Every Claude profile known to Agent Studio is scanned (`sessions::profiles`). Unknown fields and broken files never fail the scan: a
file that cannot be parsed is listed with its error and is never written.

## Security

- The inventory sent to the GUI is masked: literal env/header values, secret URL query parameters and `--token x` style arguments become
  `••••••`; references (`${VAR}`, `{env:VAR}`) stay visible. Copying a server re-reads the real values in the daemon.
- The automatic check starts only servers the user already accepted. Claude project servers that are pending or rejected, and project
  stdio servers of Codex/OpenCode, are "not checked" until "Test". A probe kills its whole process group.
- Sign-in runs the CLI's own command (`claude mcp login`, `codex mcp login`, `opencode mcp auth`), with a 5-minute timeout. Agent Studio
  never handles OAuth tokens; on failure the view shows the command to run in a terminal.

## Architecture

- `as-core::mcp`: model (ts-rs wire types), scanners per CLI, `snippet` (paste parser: `claude/codex/opencode mcp add` commands,
  JSON dialects, TOML, URLs, `npx` lines), `apply` (plan / apply / undo with backups), `cli_list` (parser of `claude mcp list`).
- `as-daemon::mcp_clients`: probes (rmcp client over the child's stdio, or Streamable HTTP; 30 s, 4 in parallel, same spec probed once),
  `claude mcp list` merge, sign-in runner. `handler::mcp_manager`: the `Mcp*` requests and the 5-minute health cache.
- GUI: `bridge/mcpApi.ts` (+ `mcpMock.ts` for the browser mock), `components/Mcp/` (`McpView`, `McpServerDrawer`, `AddMcpServerDialog`,
  pure `mcpModel.ts`).

## Follow-ups

- Board 4: MCP chips and failures on agent cards, warning in "New agent" when a server the project needs is missing for the chosen CLI.
- Browse the official MCP registry from the add dialog.
- Edit a server in place (today: remove + add, or copy with overwrite).
- OAuth status for Codex/OpenCode (their CLIs expose no machine-readable status; a 401 is shown as "Needs sign-in").
