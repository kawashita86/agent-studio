// The MCP view (header tab "MCP"): every MCP server Claude Code, Codex and OpenCode can reach, one row per server and one column per CLI,
// with live health. Opening the view checks health (the daemon caches it for a few minutes); a row opens the detail drawer.
import { useEffect, useMemo, useState } from 'react'
import type { ProviderId } from '@shared/types'
import type { McpServerStatus } from '@shared/types'
import {
  EMPTY_FILTER,
  PROVIDERS,
  PROVIDER_LABEL,
  buildRows,
  matchesFilter,
  onlyInOneCli,
  relativeTime,
  summarize,
  tildify,
  type McpFilter,
  type McpRow,
  type McpStatusBucket
} from './mcpModel'
import { useMcpManager } from './useMcpManager'
import { StatusPill } from './StatusPill'
import { McpServerDrawer } from './McpServerDrawer'
import { AddMcpServerDialog, type AddDialogMode } from './AddMcpServerDialog'
import styles from './McpView.module.css'

export interface McpViewProject {
  dir: string
  name: string
}

interface McpViewProps {
  projects: McpViewProject[]
  initialProject: string | null
}

const STATUS_FILTERS: Array<{ id: McpStatusBucket | 'all'; label: string; tone?: string }> = [
  { id: 'all', label: 'All' },
  { id: 'connected', label: 'Connected', tone: styles.toneOk },
  { id: 'attention', label: 'Needs attention', tone: styles.toneWarn },
  { id: 'failed', label: 'Failed', tone: styles.toneErr },
  { id: 'disabled', label: 'Off', tone: styles.toneOff }
]

export function McpView({ projects, initialProject }: McpViewProps) {
  const [project, setProject] = useState<string | null>(
    initialProject && projects.some((p) => p.dir === initialProject) ? initialProject : (projects[0]?.dir ?? null)
  )
  const mcp = useMcpManager(project)
  const [filter, setFilter] = useState<McpFilter>(EMPTY_FILTER)
  const [openRow, setOpenRow] = useState<string | null>(null)
  const [dialog, setDialog] = useState<AddDialogMode | null>(null)
  const [insightDismissed, setInsightDismissed] = useState(false)
  const [studio, setStudio] = useState<McpServerStatus | null>(null)
  const [, setTick] = useState(0)

  useEffect(() => {
    void window.hydra
      .getMcpServerStatus()
      .then(setStudio)
      .catch(() => setStudio(null))
    // Keeps "checked 2 min ago" current.
    const timer = window.setInterval(() => setTick((t) => t + 1), 30_000)
    return () => window.clearInterval(timer)
  }, [])

  const rows = useMemo(
    () => (mcp.inventory ? buildRows(mcp.inventory, mcp.health, mcp.discovered) : []),
    [mcp.inventory, mcp.health, mcp.discovered]
  )
  const visible = rows.filter((r) => matchesFilter(r, filter))
  const summary = summarize(rows)
  const insight = insightDismissed ? null : onlyInOneCli(rows)
  const statusCounts = (id: McpStatusBucket | 'all') =>
    rows.filter((r) => matchesFilter(r, filter, ['status']) && (id === 'all' || r.status === id)).length
  const providerCount = (p: ProviderId) => rows.filter((r) => r.cells[p].entries.length > 0).length
  const projectName = projects.find((p) => p.dir === project)?.name ?? 'No project'
  const selected = openRow ? rows.find((r) => r.key === openRow) ?? null : null
  const sources = mcp.inventory?.sources.filter((s) => s.exists) ?? []
  const broken = mcp.inventory?.sources.filter((s) => s.error) ?? []

  const sections: Array<{ id: 'project' | 'everywhere'; title: string; hint: string }> = [
    { id: 'project', title: `This project · ${projectName}`, hint: 'project files (.mcp.json, .codex/config.toml, opencode.json) and Claude local scope' },
    { id: 'everywhere', title: 'Everywhere', hint: 'user scope, Claude plugins and claude.ai connectors' }
  ]

  return (
    <div className={styles.view}>
      <aside className={styles.rail} aria-label="Filters">
        <div className={styles.railGroup}>
          <div className={styles.railTitle}>Status</div>
          {STATUS_FILTERS.map((s) => (
            <button
              key={s.id}
              type="button"
              className={`${styles.railItem} ${filter.status === s.id ? styles.railItemActive : ''}`}
              aria-pressed={filter.status === s.id}
              onClick={() => setFilter({ ...filter, status: s.id })}
            >
              <span className={`${styles.railLabel} ${s.tone ?? ''}`}>
                {s.tone ? <span className={styles.dot} aria-hidden="true" /> : null}
                <span className={styles.capText}>{s.label}</span>
              </span>
              <span className={`${styles.count} ${styles.capText}`}>{statusCounts(s.id)}</span>
            </button>
          ))}
        </div>
        <div className={styles.railGroup}>
          <div className={styles.railTitle}>Agent CLI</div>
          {PROVIDERS.map((p) => (
            <label key={p} className={styles.railCheck}>
              <input
                type="checkbox"
                checked={filter.providers.includes(p)}
                onChange={(e) =>
                  setFilter({
                    ...filter,
                    providers: e.target.checked ? [...filter.providers, p] : filter.providers.filter((x) => x !== p)
                  })
                }
              />
              <span className={styles.capText}>{PROVIDER_LABEL[p]}</span>
              <span className={`${styles.count} ${styles.capText}`}>{providerCount(p)}</span>
            </label>
          ))}
        </div>
        <div className={styles.railGroup}>
          <div className={styles.railTitle}>Transport</div>
          <div className={styles.segmented} role="group" aria-label="Transport">
            {(['any', 'stdio', 'http'] as const).map((t) => (
              <button
                key={t}
                type="button"
                className={filter.transport === t ? styles.segmentActive : ''}
                aria-pressed={filter.transport === t}
                onClick={() => setFilter({ ...filter, transport: t })}
              >
                {t === 'any' ? 'Any' : t === 'http' ? 'HTTP' : 'stdio'}
              </button>
            ))}
          </div>
        </div>
        <div className={styles.railGroup}>
          <div className={styles.railTitle}>Sources read</div>
          <div className={styles.sources}>
            {sources.length === 0 ? <span>No config files found</span> : null}
            {sources.map((s) => (
              <span key={s.path} title={s.path} className={s.error ? styles.sourceError : ''}>
                {tildify(s.path)}
              </span>
            ))}
          </div>
        </div>
      </aside>

      <main className={styles.main}>
        <div className={styles.head}>
          <div>
            <h1 className={styles.title}>MCP servers</h1>
            <p className={styles.subtitle}>
              Every MCP server your agents can reach in Claude Code, Codex and OpenCode, with live health.
            </p>
          </div>
          <div className={styles.headActions}>
            <label className={styles.projectSelect}>
              <span>Project</span>
              <select value={project ?? ''} onChange={(e) => setProject(e.target.value || null)} aria-label="Project">
                <option value="">None (user scope only)</option>
                {projects.map((p) => (
                  <option key={p.dir} value={p.dir}>
                    {p.name}
                  </option>
                ))}
              </select>
            </label>
            <button type="button" className={styles.button} onClick={() => void mcp.checkHealth(true)} disabled={mcp.checking}>
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true" className={mcp.checking ? styles.spin : ''}>
                <path d="M21 12a9 9 0 1 1-3-6.7L21 8" />
                <path d="M21 3v5h-5" />
              </svg>
              {mcp.checking ? 'Checking…' : 'Check health'}
              {!mcp.checking && mcp.checkedAt ? <span className={styles.muted}>{relativeTime(mcp.checkedAt)}</span> : null}
            </button>
            <button type="button" className={styles.primary} onClick={() => setDialog({ kind: 'add' })}>
              + Add server
            </button>
          </div>
        </div>

        {mcp.error ? (
          <div className={styles.errorBar} role="alert">
            <span>{mcp.error}</span>
            <button type="button" className={styles.iconButton} aria-label="Dismiss" onClick={mcp.clearError}>
              ✕
            </button>
          </div>
        ) : null}
        {broken.map((s) => (
          <div key={s.path} className={styles.errorBar} role="alert">
            <span>
              Could not read <code>{tildify(s.path)}</code>: {s.error}. Its servers are not shown and Agent Studio will not write to it.
            </span>
          </div>
        ))}

        <div className={styles.summary} aria-label="Summary">
          <span className={styles.summaryPill}>
            <span className={styles.capText}>
              <b>{summary.servers}</b> servers
            </span>
          </span>
          <span className={`${styles.summaryPill} ${styles.toneOk}`}>
            <span className={styles.dot} aria-hidden="true" />
            <span className={styles.capText}>
              <b>{summary.connected}</b> connected
            </span>
          </span>
          {summary.attention > 0 ? (
            <span className={`${styles.summaryPill} ${styles.toneWarn}`}>
              <span className={styles.dot} aria-hidden="true" />
              <span className={styles.capText}>
                <b>{summary.attention}</b> need attention
              </span>
            </span>
          ) : null}
          {summary.failed > 0 ? (
            <span className={`${styles.summaryPill} ${styles.toneErr}`}>
              <span className={styles.dot} aria-hidden="true" />
              <span className={styles.capText}>
                <b>{summary.failed}</b> failed
              </span>
            </span>
          ) : null}
          <span className={styles.summaryPill}>
            <span className={styles.capText}>
              <b>{summary.tools}</b> tools exposed
            </span>
          </span>
        </div>

        {insight ? (
          <div className={styles.insight}>
            <span>
              <b>
                {insight.rows.length} {insight.rows.length === 1 ? 'server exists' : 'servers exist'} only in {PROVIDER_LABEL[insight.provider]}
              </b>
              <span className={styles.muted}>
                {' '}
                ({insight.rows.map((r) => r.name).join(', ')}). Agents of the other CLIs cannot use {insight.rows.length === 1 ? 'it' : 'them'}.
              </span>
            </span>
            <span className={styles.insightActions}>
              <button type="button" className={styles.button} onClick={() => setOpenRow(insight.rows[0].key)}>
                Review…
              </button>
              <button type="button" className={styles.iconButton} aria-label="Dismiss" onClick={() => setInsightDismissed(true)}>
                ✕
              </button>
            </span>
          </div>
        ) : null}

        {studio ? (
          <section className={styles.section}>
            <h2 className={styles.sectionTitle}>Built into Agent Studio</h2>
            <div className={styles.builtin}>
              <span className={styles.builtinBadge} aria-hidden="true">
                AS
              </span>
              <div className={styles.builtinText}>
                <div>
                  studio <span className={styles.mono}>· http · 127.0.0.1:{studio.port ?? '—'}/mcp</span>
                </div>
                <div className={styles.muted}>
                  Orchestration tools (studio_*) for manager agents, written to each manager workspace automatically.
                </div>
              </div>
              <StatusPill state={studio.running ? 'connected' : 'failed'} detail={studio.error ?? undefined} />
            </div>
          </section>
        ) : null}

        {rows.length > 0 ? (
          <div className={styles.toolbar}>
            <label className={styles.search}>
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
                <circle cx="11" cy="11" r="7" />
                <path d="m21 21-4.3-4.3" />
              </svg>
              <input
                value={filter.text}
                onChange={(e) => setFilter({ ...filter, text: e.target.value })}
                onKeyDown={(e) => {
                  if (e.key === 'Escape' && filter.text) {
                    e.stopPropagation()
                    setFilter({ ...filter, text: '' })
                  }
                }}
                placeholder="Search servers, commands, URLs or tools…"
                aria-label="Search servers"
              />
              {filter.text ? (
                <button type="button" className={styles.iconButton} aria-label="Clear search" onClick={() => setFilter({ ...filter, text: '' })}>
                  ✕
                </button>
              ) : null}
            </label>
            <span className={styles.muted}>
              {visible.length === rows.length ? `${rows.length} servers` : `${visible.length} of ${rows.length} servers`}
            </span>
          </div>
        ) : null}

        {mcp.loading ? <div className={styles.empty}>Reading the agent CLIs' config…</div> : null}
        {!mcp.loading && rows.length === 0 ? (
          <div className={styles.empty}>
            No MCP servers configured yet in Claude Code, Codex or OpenCode.{' '}
            <button type="button" className={styles.link} onClick={() => setDialog({ kind: 'add' })}>
              Add the first one
            </button>
          </div>
        ) : null}

        {sections.map((section) => {
          const list = visible.filter((r) => r.section === section.id)
          if (list.length === 0) return null
          return (
            <section key={section.id} className={styles.section}>
              <h2 className={styles.sectionTitle}>
                {section.title} <span className={styles.sectionHint}>— {section.hint}</span>
              </h2>
              <McpTable rows={list} checking={mcp.checking} onOpen={setOpenRow} onAdd={(row, provider) => setDialog({ kind: 'copy', row, provider })} />
            </section>
          )
        })}
        {!mcp.loading && rows.length > 0 && visible.length === 0 ? <div className={styles.empty}>No server matches the filters.</div> : null}
      </main>

      {selected && mcp.inventory ? (
        <McpServerDrawer
          row={selected}
          inventory={mcp.inventory}
          mcp={mcp}
          onClose={() => setOpenRow(null)}
          onCopy={(provider) => setDialog({ kind: 'copy', row: selected, provider })}
        />
      ) : null}
      {dialog && mcp.inventory ? (
        <AddMcpServerDialog mode={dialog} inventory={mcp.inventory} projectDir={project} projectName={projectName} mcp={mcp} onClose={() => setDialog(null)} />
      ) : null}

      {mcp.lastChange ? (
        <div className={styles.toast} role="status">
          <span>
            {mcp.lastChange.changes.length === 0
              ? 'Nothing to change.'
              : `Saved ${mcp.lastChange.changes.length} ${mcp.lastChange.changes.length === 1 ? 'file' : 'files'}: ${[...new Set(mcp.lastChange.changes.map((c) => c.summary))].join(', ')}.`}{' '}
            Running agents pick it up when restarted.
          </span>
          {mcp.lastChange.changes.length > 0 ? (
            <button type="button" className={styles.link} onClick={() => void mcp.undo()}>
              Undo
            </button>
          ) : null}
          <button type="button" className={styles.iconButton} aria-label="Dismiss" onClick={mcp.dismissChange}>
            ✕
          </button>
        </div>
      ) : null}
    </div>
  )
}

function McpTable({
  rows,
  checking,
  onOpen,
  onAdd
}: {
  rows: McpRow[]
  checking: boolean
  onOpen: (key: string) => void
  onAdd: (row: McpRow, provider: ProviderId) => void
}) {
  return (
    <div className={styles.tableWrap}>
      <table className={styles.table}>
        <thead>
          <tr>
            <th scope="col">Server</th>
            {PROVIDERS.map((p) => (
              <th key={p} scope="col">
                {PROVIDER_LABEL[p]}
              </th>
            ))}
            <th scope="col" className={styles.num}>
              Tools
            </th>
            <th scope="col">Scope</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={row.key} className={styles.row} onClick={() => onOpen(row.key)}>
              <th scope="row">
                <button
                  type="button"
                  className={styles.rowName}
                  onClick={(e) => {
                    e.stopPropagation()
                    onOpen(row.key)
                  }}
                >
                  <span className={styles.name}>
                    {row.name}
                    {row.differs ? (
                      <span className={styles.badge} title="The CLIs start different commands or reach different URLs for this name">
                        differs
                      </span>
                    ) : null}
                  </span>
                  <span className={styles.mono}>{row.target}</span>
                </button>
              </th>
              {PROVIDERS.map((p) => {
                const cell = row.cells[p]
                if (cell.entries.length > 0) {
                  return (
                    <td key={p}>
                      <StatusPill state={cell.state} detail={cell.detail} suffix={cell.profiles} checking={checking} />
                    </td>
                  )
                }
                if (row.claudeOnly) {
                  return (
                    <td key={p} className={styles.muted}>
                      Claude only
                    </td>
                  )
                }
                if (p !== 'claude' && row.transport === 'sse') {
                  return (
                    <td key={p} className={styles.muted} title={`${PROVIDER_LABEL[p]} cannot use legacy SSE servers`}>
                      No SSE
                    </td>
                  )
                }
                return (
                  <td key={p}>
                    <button
                      type="button"
                      className={styles.add}
                      onClick={(e) => {
                        e.stopPropagation()
                        onAdd(row, p)
                      }}
                      aria-label={`Add ${row.name} to ${PROVIDER_LABEL[p]}`}
                    >
                      + Add
                    </button>
                  </td>
                )
              })}
              <td className={styles.num}>{row.toolCount ?? '—'}</td>
              <td>
                <span className={styles.mono}>{row.scopeLabel}</span>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}
