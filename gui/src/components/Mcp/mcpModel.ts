// What the MCP view shows, computed from the daemon's inventory and health report: one row per server name (per section), one cell per
// agent CLI, row statuses for the filters and the summary, and the "only in one CLI" insight. Pure functions, tested in mcpModel.test.ts.
import type { ProviderId } from '@shared/types'
import type { McpEntry, McpHealth, McpHealthState, McpInventory, McpScope, McpServerSpec } from '../../bridge/generated'

export const PROVIDERS: ProviderId[] = ['claude', 'codex', 'opencode']

export const PROVIDER_LABEL: Record<ProviderId, string> = { claude: 'Claude Code', codex: 'Codex', opencode: 'OpenCode' }

/** The status filter buckets. */
export type McpStatusBucket = 'connected' | 'attention' | 'failed' | 'disabled' | 'unknown'

export type McpSection = 'project' | 'everywhere'

export interface McpCell {
  provider: ProviderId
  entries: McpEntry[]
  /** Worst state over the entries that are turned on (`disabled` only when all are off); `null` = not checked yet. */
  state: McpHealthState | null
  detail: string
  /** Claude: profiles that define it / profiles scanned ("2/3"); empty when there is one profile or another CLI. */
  profiles: string
}

export interface McpRow {
  key: string
  name: string
  section: McpSection
  cells: Record<ProviderId, McpCell>
  /** Every definition of this row, all CLIs. */
  entries: McpEntry[]
  /** One line describing what starts or reaches it ("stdio · npx @playwright/mcp"). */
  target: string
  transport: McpServerSpec['transport']
  scopeLabel: string
  /** Most tools any definition listed (null: none listed yet). */
  toolCount: number | null
  toolNames: string[]
  status: McpStatusBucket
  /** The definitions do not all start the same command / reach the same URL. */
  differs: boolean
  /** Plugins and connectors: only Claude can use them and they cannot be copied. */
  claudeOnly: boolean
}

export type HealthMap = Record<string, McpHealth>

/** Worse first. */
const SEVERITY: McpHealthState[] = ['failed', 'needs_auth', 'pending', 'not_checked', 'connected', 'disabled']

export function bucketOf(state: McpHealthState | null): McpStatusBucket {
  switch (state) {
    case 'connected':
      return 'connected'
    case 'needs_auth':
    case 'pending':
      return 'attention'
    case 'failed':
      return 'failed'
    case 'disabled':
      return 'disabled'
    default:
      return 'unknown'
  }
}

export function stateLabel(state: McpHealthState | null): string {
  switch (state) {
    case 'connected':
      return 'Connected'
    case 'needs_auth':
      return 'Needs sign-in'
    case 'pending':
      return 'Pending approval'
    case 'failed':
      return 'Failed'
    case 'disabled':
      return 'Off'
    case 'not_checked':
      return 'Not checked'
    default:
      return 'Checking…'
  }
}

export function worstState(states: Array<McpHealthState | null>): McpHealthState | null {
  const known = states.filter((s): s is McpHealthState => s !== null)
  if (known.length === 0) return null
  if (known.length < states.length && known.every((s) => s === 'disabled')) return null
  return SEVERITY.find((s) => known.includes(s) && (s !== 'disabled' || known.every((k) => k === 'disabled'))) ?? known[0]
}

/** Shorten a home path for display. */
export function tildify(path: string, home?: string): string {
  if (home && path.startsWith(home)) return `~${path.slice(home.length)}`
  return path.replace(/^\/(?:home|Users)\/[^/]+/, '~')
}

export function profileName(configDir: string): string {
  const base = configDir.split(/[\\/]/).filter(Boolean).pop() ?? configDir
  if (base === '.claude') return 'default'
  return base.replace(/^\.claude-?/, '') || base
}

export function describeSpec(spec: McpServerSpec): string {
  if (spec.transport === 'stdio') return ['stdio ·', spec.command, ...spec.args].join(' ').trim()
  const url = spec.url.replace(/^https?:\/\//, '')
  return `${spec.transport === 'sse' ? 'sse' : 'http'} · ${url}`
}

function scopeLabel(entries: McpEntry[], profiles: number): string {
  const scopes = [...new Set(entries.map((e) => e.scope))]
  const names: Record<McpScope, string> = {
    user: 'User',
    project: 'Project · shared in git',
    local: 'Local · only you',
    plugin: 'Plugin',
    connector: 'claude.ai connector'
  }
  const label = scopes.map((s) => names[s]).join(' + ')
  const claudeDirs = new Set(entries.filter((e) => e.provider === 'claude').map((e) => e.configDir))
  return profiles > 1 && claudeDirs.size > 1 ? `${label} · ${claudeDirs.size} profiles` : label
}

function sectionOf(scope: McpScope): McpSection {
  return scope === 'project' || scope === 'local' ? 'project' : 'everywhere'
}

function displayName(e: McpEntry): string {
  if (e.scope === 'plugin') return e.name.split(':').slice(2).join(':') || e.name
  if (e.scope === 'connector') return e.name.replace(/^claude\.ai /, '')
  return e.name
}

/** All rows of the inventory (+ connectors the health check discovered), sections in order, names sorted. */
export function buildRows(inventory: McpInventory, health: HealthMap, discovered: McpEntry[] = []): McpRow[] {
  const all = [...inventory.entries, ...discovered.filter((d) => !inventory.entries.some((e) => e.id === d.id))]
  const profiles = inventory.claudeConfigDirs.length
  const groups = new Map<string, McpEntry[]>()
  for (const e of all) {
    const key = `${sectionOf(e.scope)}|${e.scope === 'plugin' || e.scope === 'connector' ? e.scope : 'server'}|${displayName(e).toLowerCase()}`
    groups.set(key, [...(groups.get(key) ?? []), e])
  }
  const rows: McpRow[] = []
  for (const [key, entries] of groups) {
    const cells = {} as Record<ProviderId, McpCell>
    for (const provider of PROVIDERS) {
      const mine = entries.filter((e) => e.provider === provider)
      const states = mine.map((e) => health[e.id]?.state ?? null)
      const state = worstState(states)
      const worst = mine.find((e) => (health[e.id]?.state ?? null) === state)
      const dirs = new Set(mine.map((e) => e.configDir))
      const multi = provider === 'claude' && profiles > 1 && mine.length > 0
      const mixed = new Set(states).size > 1
      const worstCount = states.filter((st) => st === state).length
      cells[provider] = {
        provider,
        entries: mine,
        state,
        detail:
          multi && mine.length > 1
            ? mine.map((e) => `${profileName(e.configDir)}: ${stateLabel(health[e.id]?.state ?? null)}${health[e.id]?.detail ? ` (${health[e.id].detail})` : ''}`).join('\n')
            : worst
              ? (health[worst.id]?.detail ?? '')
              : '',
        profiles: !multi ? '' : mixed ? `${worstCount} of ${mine.length}` : `${dirs.size}/${profiles}`
      }
    }
    const healths = entries.map((e) => health[e.id]).filter((h): h is McpHealth => !!h)
    const listed = healths.filter((h) => h.tools.length > 0)
    const toolNames = [...new Set(listed.flatMap((h) => h.tools.map((t) => t.name)))].sort()
    const rowState = worstState(PROVIDERS.filter((p) => cells[p].entries.length > 0).map((p) => cells[p].state))
    const first = entries[0]
    rows.push({
      key,
      name: displayName(first),
      section: sectionOf(first.scope),
      cells,
      entries,
      target: first.scope === 'connector' ? 'claude.ai connector' : describeSpec(first.spec),
      transport: first.spec.transport,
      scopeLabel: scopeLabel(entries, profiles),
      toolCount: listed.length > 0 ? Math.max(...listed.map((h) => h.tools.length)) : null,
      toolNames,
      status: bucketOf(rowState),
      differs: new Set(entries.map((e) => e.identity)).size > 1,
      claudeOnly: first.scope === 'plugin' || first.scope === 'connector'
    })
  }
  const order = (r: McpRow) => (r.section === 'project' ? 0 : 1) * 10 + (r.claudeOnly ? (r.entries[0].scope === 'plugin' ? 1 : 2) : 0)
  return rows.sort((a, b) => order(a) - order(b) || a.name.localeCompare(b.name))
}

export interface McpFilter {
  text: string
  status: McpStatusBucket | 'all'
  providers: ProviderId[]
  transport: 'any' | 'stdio' | 'http'
}

export const EMPTY_FILTER: McpFilter = { text: '', status: 'all', providers: [...PROVIDERS], transport: 'any' }

export function matchesFilter(row: McpRow, f: McpFilter, ignore: Array<keyof McpFilter> = []): boolean {
  if (!ignore.includes('status') && f.status !== 'all' && row.status !== f.status) return false
  if (!ignore.includes('providers') && !f.providers.some((p) => row.cells[p].entries.length > 0)) return false
  if (!ignore.includes('transport') && f.transport !== 'any') {
    const t = row.transport === 'sse' ? 'http' : row.transport
    if (t !== f.transport) return false
  }
  const q = f.text.trim().toLowerCase()
  if (q && !ignore.includes('text')) {
    const hay = [row.name, row.target, ...row.toolNames].join('\n').toLowerCase()
    if (!hay.includes(q)) return false
  }
  return true
}

export interface McpSummary {
  servers: number
  connected: number
  attention: number
  failed: number
  disabled: number
  unknown: number
  tools: number
}

export function summarize(rows: McpRow[]): McpSummary {
  const s: McpSummary = { servers: rows.length, connected: 0, attention: 0, failed: 0, disabled: 0, unknown: 0, tools: 0 }
  for (const r of rows) {
    s[r.status] += 1
    if (r.status !== 'disabled') s.tools += r.toolCount ?? 0
  }
  return s
}

export interface McpInsight {
  provider: ProviderId
  rows: McpRow[]
}

/** Servers that only one CLI has (copyable ones), the CLI with most of them first. */
export function onlyInOneCli(rows: McpRow[], providers: ProviderId[] = PROVIDERS): McpInsight | null {
  const by = new Map<ProviderId, McpRow[]>()
  for (const r of rows) {
    if (r.claudeOnly) continue
    const present = PROVIDERS.filter((p) => r.cells[p].entries.length > 0)
    if (present.length === 1 && providers.includes(present[0])) by.set(present[0], [...(by.get(present[0]) ?? []), r])
  }
  const best = [...by.entries()].sort((a, b) => b[1].length - a[1].length)[0]
  return best ? { provider: best[0], rows: best[1] } : null
}

/** Whether `tool` is turned on for one definition. */
export function toolEnabled(e: McpEntry, tool: string): boolean {
  if (e.disabledTools.includes(tool)) return false
  if (e.enabledTools && !e.enabledTools.includes(tool)) return false
  return true
}

export function relativeTime(ms: number, now: number = Date.now()): string {
  const s = Math.max(0, Math.round((now - ms) / 1000))
  if (s < 10) return 'just now'
  if (s < 60) return `${s} s ago`
  const m = Math.round(s / 60)
  if (m < 60) return `${m} min ago`
  return `${Math.round(m / 60)} h ago`
}

/** The entry an action on a cell applies to: the one for `configDir` when given, else the first. */
export function cellEntry(cell: McpCell, configDir?: string): McpEntry | undefined {
  return (configDir ? cell.entries.find((e) => e.configDir === configDir) : undefined) ?? cell.entries[0]
}
