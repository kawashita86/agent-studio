import { describe, expect, it } from 'vitest'
import { createMcpMock } from '../../bridge/mcpMock'
import type { McpHealth, McpInventory } from '../../bridge/generated'
import {
  EMPTY_FILTER,
  buildRows,
  describeSpec,
  matchesFilter,
  onlyInOneCli,
  profileName,
  relativeTime,
  summarize,
  tildify,
  toolEnabled,
  worstState,
  type HealthMap
} from './mcpModel'

const mock = createMcpMock()
const PROJECT = '/home/you/code/agent-studio'

function fixture(): { inv: McpInventory; health: HealthMap } {
  const inv = mock.mcpInventory(PROJECT)
  const report = mock.mcpCheckHealth(PROJECT)
  return { inv, health: Object.fromEntries(report.results.map((h: McpHealth) => [h.entryId, h])) }
}

describe('mcpModel', () => {
  it('groups definitions by name, one cell per CLI, project servers first', () => {
    const { inv, health } = fixture()
    const rows = buildRows(inv, health)
    expect(rows.map((r) => `${r.section}:${r.name}`)).toEqual([
      'project:playwright',
      'project:postgres',
      'everywhere:github',
      'everywhere:headroom',
      'everywhere:tokensave',
      'everywhere:rust-analyzer'
    ])
    const tokensave = rows.find((r) => r.name === 'tokensave')!
    expect(tokensave.cells.claude.entries).toHaveLength(2)
    expect(tokensave.cells.claude.profiles).toBe('2/2')
    expect(tokensave.cells.codex.state).toBe('connected')
    expect(tokensave.cells.opencode.entries).toHaveLength(0)
    expect(tokensave.scopeLabel).toBe('User · 2 profiles')
    expect(tokensave.cells.claude.detail).toBe('default: Connected (4 tools · 120 ms)\nwork: Connected (4 tools · 120 ms)')
    const mixed = buildRows(inv, { ...health, [tokensave.cells.claude.entries[1].id]: { ...health[tokensave.cells.claude.entries[1].id], state: 'failed' } })
    expect(mixed.find((r) => r.name === 'tokensave')!.cells.claude).toMatchObject({ state: 'failed', profiles: '1 of 2' })
    expect(tokensave.toolCount).toBe(4)
  })

  it('marks differing definitions and the worst state', () => {
    const { inv, health } = fixture()
    const rows = buildRows(inv, health)
    const github = rows.find((r) => r.name === 'github')!
    expect(github.differs).toBe(false)
    expect(github.cells.claude.state).toBe('needs_auth')
    expect(github.status).toBe('attention')
    const playwright = rows.find((r) => r.name === 'playwright')!
    expect(playwright.cells.claude.state).toBe('disabled')
    expect(playwright.status).toBe('connected')
    expect(rows.find((r) => r.name === 'rust-analyzer')!.claudeOnly).toBe(true)
  })

  it('a row is off only when every definition is off', () => {
    expect(worstState(['disabled', 'connected'])).toBe('connected')
    expect(worstState(['disabled', 'disabled'])).toBe('disabled')
    expect(worstState(['failed', 'connected'])).toBe('failed')
    expect(worstState([null, 'disabled'])).toBe(null)
    expect(worstState([])).toBe(null)
  })

  it('filters by text (names, targets, tools), status, CLI and transport', () => {
    const { inv, health } = fixture()
    const rows = buildRows(inv, health)
    const names = (f: Partial<typeof EMPTY_FILTER>) => rows.filter((r) => matchesFilter(r, { ...EMPTY_FILTER, ...f })).map((r) => r.name)
    expect(names({ text: 'merge_pull' })).toEqual(['github'])
    expect(names({ text: 'npx' })).toEqual(['playwright', 'postgres'])
    expect(names({ status: 'failed' })).toEqual(['headroom'])
    expect(names({ providers: ['opencode'] })).toEqual(['github'])
    expect(names({ transport: 'http' })).toEqual(['github'])
  })

  it('summarizes and finds servers only one CLI has', () => {
    const { inv, health } = fixture()
    const rows = buildRows(inv, health)
    const s = summarize(rows)
    expect(s).toMatchObject({ servers: 6, failed: 1, attention: 2, connected: 3 })
    const insight = onlyInOneCli(rows)!
    expect(insight.provider).toBe('claude')
    expect(insight.rows.map((r) => r.name)).toEqual(['postgres', 'headroom'])
  })

  it('formats paths, profiles, specs and times', () => {
    expect(tildify('/home/you/.claude.json')).toBe('~/.claude.json')
    expect(tildify('C:\\x', 'C:')).toBe('~\\x')
    expect(profileName('/home/you/.claude')).toBe('default')
    expect(profileName('/home/you/.claude-work')).toBe('work')
    expect(describeSpec({ transport: 'http', url: 'https://x.dev/mcp', command: '', args: [], env: {}, cwd: '', headers: {}, bearerTokenEnvVar: '' })).toBe(
      'http · x.dev/mcp'
    )
    expect(relativeTime(1_000, 1_000 + 125_000)).toBe('2 min ago')
  })

  it('reads tool switches from both deny and allow lists', () => {
    const { inv } = fixture()
    const e = { ...inv.entries[0], disabledTools: ['a'], enabledTools: ['a', 'b'] }
    expect(toolEnabled(e, 'a')).toBe(false)
    expect(toolEnabled(e, 'b')).toBe(true)
    expect(toolEnabled(e, 'c')).toBe(false)
  })
})
