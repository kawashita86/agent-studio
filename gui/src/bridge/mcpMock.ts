// The MCP manager in the browser-only mock (`npm run dev` without a daemon): a small in-memory inventory that behaves like the daemon's
// (toggles and removals change it, health is made up but stable), so the MCP view can be developed and tested without real config files.
import type { McpEntry, McpHealth, McpHealthState, McpInventory, McpOp, McpPlan, McpServerSpec, McpToolInfo } from './generated'
import type { ProviderId } from '@shared/types'

const HOME = '/home/you'
const PROJECT = '/home/you/code/agent-studio'

function spec(partial: Partial<McpServerSpec>): McpServerSpec {
  return { transport: 'stdio', command: '', args: [], env: {}, cwd: '', url: '', headers: {}, bearerTokenEnvVar: '', ...partial }
}

function entry(
  name: string,
  provider: ProviderId,
  scope: McpEntry['scope'],
  s: McpServerSpec,
  extra: Partial<McpEntry> = {}
): McpEntry {
  const configDir = provider === 'claude' ? (extra.configDir ?? `${HOME}/.claude`) : ''
  const projectDir = scope === 'project' || scope === 'local' ? PROJECT : ''
  const sourcePath =
    provider === 'claude'
      ? scope === 'project'
        ? `${PROJECT}/.mcp.json`
        : `${configDir === `${HOME}/.claude` ? HOME : configDir}/.claude.json`
      : provider === 'codex'
        ? scope === 'project'
          ? `${PROJECT}/.codex/config.toml`
          : `${HOME}/.codex/config.toml`
        : scope === 'project'
          ? `${PROJECT}/opencode.json`
          : `${HOME}/.config/opencode/opencode.json`
  const identity = s.transport === 'stdio' ? `stdio:${s.command} ${s.args.join(' ')}`.trim() : `url:${s.url}`
  return {
    id: `${provider}|${scope}|${configDir}|${sourcePath}|${projectDir}|${name}`,
    name,
    provider,
    scope,
    configDir,
    sourcePath,
    projectDir,
    enabled: true,
    approval: null,
    readOnly: false,
    spec: s,
    masked: true,
    disabledTools: [],
    enabledTools: null,
    identity,
    ...extra
  }
}

function tools(prefix: string, names: string[]): McpToolInfo[] {
  return names.map((n, i) => ({
    name: n,
    description: `${prefix}: ${n.replace(/_/g, ' ')}`,
    readOnly: i % 3 !== 2,
    destructive: n.startsWith('delete') || n.startsWith('merge') ? true : null
  }))
}

const TOOLS: Record<string, McpToolInfo[]> = {
  github: tools('GitHub', ['search_code', 'get_pull_request', 'create_pull_request', 'merge_pull_request', 'delete_file', 'list_issues']),
  tokensave: tools('Code graph', ['tokensave_context', 'tokensave_search', 'tokensave_callers', 'tokensave_impact']),
  playwright: tools('Browser', ['browser_navigate', 'browser_click', 'browser_snapshot', 'browser_close']),
  postgres: tools('Database', ['query', 'list_tables', 'describe_table'])
}

function initialEntries(): McpEntry[] {
  const gh = spec({ transport: 'http', url: 'https://api.githubcopilot.com/mcp/', headers: { Authorization: 'Bearer ••••••' } })
  const ts = spec({ command: 'tokensave', args: ['serve'] })
  return [
    entry('tokensave', 'claude', 'user', ts),
    entry('tokensave', 'claude', 'user', ts, { configDir: `${HOME}/.claude-work` }),
    entry('tokensave', 'codex', 'user', ts),
    entry('github', 'claude', 'user', gh),
    entry('github', 'opencode', 'user', spec({ transport: 'http', url: 'https://api.githubcopilot.com/mcp/', headers: { Authorization: 'Bearer {env:GITHUB_TOKEN}' } })),
    entry('headroom', 'claude', 'user', spec({ command: 'headroom', args: ['mcp', 'serve'] })),
    entry('postgres', 'claude', 'project', spec({ command: 'npx', args: ['-y', '@modelcontextprotocol/server-postgres', 'postgresql://localhost/dev'] }), {
      approval: 'pending'
    }),
    entry('playwright', 'claude', 'local', spec({ command: 'npx', args: ['@playwright/mcp@latest'] }), { enabled: false }),
    entry('playwright', 'codex', 'project', spec({ command: 'npx', args: ['@playwright/mcp@latest'] }), { disabledTools: ['browser_close'] }),
    entry('plugin:rust-analyzer-lsp:rust-analyzer', 'claude', 'plugin', spec({ command: 'rust-analyzer-mcp' }), { readOnly: true })
  ]
}

function healthOf(e: McpEntry): McpHealth {
  const base = { entryId: e.id, latencyMs: null, tools: [] as McpToolInfo[], fromCli: false, log: [] as string[], checkedAt: Date.now() }
  const make = (state: McpHealthState, detail: string, extra: Partial<McpHealth> = {}): McpHealth => ({ ...base, state, detail, ...extra })
  if (e.approval === 'pending') return make('pending', 'waiting for approval in Claude')
  if (!e.enabled) return make('disabled', 'turned off')
  if (e.name === 'headroom') return make('failed', 'exit 1 · ModuleNotFoundError: No module named headroom', { log: ['Traceback (most recent call last):', 'ModuleNotFoundError: No module named headroom'] })
  if (e.name === 'github' && e.provider === 'claude') return make('needs_auth', 'Needs authentication', { fromCli: true })
  const list = TOOLS[e.name] ?? tools(e.name, ['status'])
  return make('connected', `${list.length} tools · 120 ms`, { latencyMs: 120, tools: list })
}

export function createMcpMock() {
  let entries = initialEntries()
  let undo: McpEntry[] | null = null
  const inventory = (projectDir?: string): McpInventory => ({
    projectDir: projectDir ?? '',
    entries: entries.filter((e) => !e.projectDir || e.projectDir === projectDir || !projectDir),
    sources: [
      { path: `${HOME}/.claude.json`, provider: 'claude', exists: true, error: null },
      { path: `${HOME}/.claude-work/.claude.json`, provider: 'claude', exists: true, error: null },
      { path: `${HOME}/.codex/config.toml`, provider: 'codex', exists: true, error: null },
      { path: `${HOME}/.config/opencode/opencode.json`, provider: 'opencode', exists: true, error: null },
      { path: `${PROJECT}/.mcp.json`, provider: 'claude', exists: true, error: null }
    ],
    claudeConfigDirs: [`${HOME}/.claude`, `${HOME}/.claude-work`]
  })
  const describe = (op: McpOp): McpPlan => {
    const what =
      op.kind === 'add' ? `add ${op.draft.name}` : op.kind === 'copy_to' ? 'copy' : op.kind === 'remove' ? 'remove' : op.kind === 'set_enabled' ? (op.enabled ? 'turn on' : 'turn off') : `${op.enabled ? 'allow' : 'block'} ${op.tool}`
    return { changes: [{ path: `${HOME}/.claude.json`, provider: 'claude', created: false, summary: what, preview: `// mock: ${what}` }], warnings: [] }
  }
  return {
    mcpInventory: (projectDir?: string) => inventory(projectDir),
    mcpCheckHealth: (projectDir?: string) => ({
      projectDir: projectDir ?? '',
      results: inventory(projectDir).entries.map(healthOf),
      discovered: [],
      checkedAt: Date.now()
    }),
    mcpTestServer: (req: { entryId?: string }) => {
      const e = entries.find((x) => x.id === req.entryId)
      return e ? healthOf({ ...e, approval: null, enabled: true }) : { ...healthOf(entry('draft', 'claude', 'user', spec({}))), entryId: '' }
    },
    mcpParseSnippet: (text: string) => {
      const url = text.match(/https?:\/\/\S+/)?.[0]
      if (!url) return []
      const name = text.match(/add(?:\s+--\S+\s+\S+)*\s+([A-Za-z0-9_.-]+)\s+https?:/)?.[1] ?? new URL(url).hostname.split('.').slice(-2, -1)[0] ?? 'server'
      return [{ name, spec: spec({ transport: 'http', url }) }]
    },
    mcpPlan: (op: McpOp) => describe(op),
    mcpApply: (op: McpOp) => {
      undo = entries.map((e) => ({ ...e }))
      if (op.kind === 'set_enabled') entries = entries.map((e) => (e.id === op.entry_id ? { ...e, enabled: op.enabled } : e))
      if (op.kind === 'remove') entries = entries.filter((e) => !op.entry_ids.includes(e.id))
      if (op.kind === 'set_tool_enabled')
        entries = entries.map((e) =>
          e.id === op.entry_id
            ? { ...e, disabledTools: op.enabled ? e.disabledTools.filter((t) => t !== op.tool) : [...e.disabledTools, op.tool] }
            : e
        )
      if (op.kind === 'add')
        for (const t of op.targets) entries.push(entry(op.draft.name, t.provider, t.scope, op.draft.spec, t.configDir ? { configDir: t.configDir } : {}))
      if (op.kind === 'copy_to') {
        const src = entries.find((e) => e.id === op.entry_id)
        if (src) for (const t of op.targets) entries.push(entry(src.name, t.provider, t.scope, src.spec, t.configDir ? { configDir: t.configDir } : {}))
      }
      return { changeId: 'mock-change', ...describe(op) }
    },
    mcpUndo: () => {
      if (undo) entries = undo
      undo = null
    },
    mcpLogin: (entryId: string) => ({ ok: true, command: `claude mcp login ${entries.find((e) => e.id === entryId)?.name ?? ''}`, output: 'Signed in (mock).' })
  }
}
