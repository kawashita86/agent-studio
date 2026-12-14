// Detail drawer of one server row: where it is defined (per CLI / Claude profile) with test, sign-in, on/off and remove; its tools with a
// switch per CLI; each definition's configuration (secrets masked); and the last check's log.
import { useEffect, useState } from 'react'
import type { ProviderId } from '@shared/types'
import type { McpEntry, McpInventory } from '../../bridge/generated'
import { PROVIDERS, PROVIDER_LABEL, profileName, relativeTime, tildify, toolEnabled, type McpRow } from './mcpModel'
import type { McpManager } from './useMcpManager'
import { StatusPill } from './StatusPill'
import styles from './McpView.module.css'

type Tab = 'tools' | 'config' | 'logs'

interface DrawerProps {
  row: McpRow
  inventory: McpInventory
  mcp: McpManager
  onClose: () => void
  onCopy: (provider: ProviderId) => void
}

export function entryLabel(e: McpEntry, profiles: number): string {
  const where =
    e.scope === 'connector'
      ? 'claude.ai'
      : e.scope === 'plugin'
        ? 'plugin'
        : e.scope === 'project'
          ? 'project'
          : e.scope === 'local'
            ? 'local'
            : e.provider === 'claude'
              ? 'user'
              : 'global'
  const profile = e.provider === 'claude' && profiles > 1 ? ` · ${profileName(e.configDir)}` : ''
  return `${PROVIDER_LABEL[e.provider]}${profile} · ${where}`
}

export function McpServerDrawer({ row, inventory, mcp, onClose, onCopy }: DrawerProps) {
  const [tab, setTab] = useState<Tab>('tools')
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null)
  const [loginNote, setLoginNote] = useState<Record<string, string>>({})
  const [toolFilter, setToolFilter] = useState('')
  const profiles = inventory.claudeConfigDirs.length
  const projectDir = inventory.projectDir

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  const editable = row.entries.filter((e) => !e.readOnly)
  const missing = row.claudeOnly ? [] : PROVIDERS.filter((p) => row.cells[p].entries.length === 0 && !(p !== 'claude' && row.transport === 'sse'))
  const tools = row.entries
    .map((e) => mcp.health[e.id])
    .flatMap((h) => h?.tools ?? [])
    .reduce<Map<string, { description: string; readOnly: boolean | null; destructive: boolean | null }>>((acc, t) => {
      if (!acc.has(t.name)) acc.set(t.name, { description: t.description, readOnly: t.readOnly, destructive: t.destructive })
      return acc
    }, new Map())
  const toolList = [...tools.entries()].filter(([name, t]) => {
    const q = toolFilter.trim().toLowerCase()
    return !q || name.toLowerCase().includes(q) || t.description.toLowerCase().includes(q)
  })

  const login = async (e: McpEntry) => {
    setLoginNote((prev) => ({ ...prev, [e.id]: 'Waiting for the sign-in in your browser…' }))
    const result = await mcp.login(e.id)
    if (!result) {
      setLoginNote((prev) => ({ ...prev, [e.id]: '' }))
      return
    }
    setLoginNote((prev) => ({
      ...prev,
      [e.id]: result.ok
        ? 'Signed in.'
        : `Sign-in did not finish${result.output ? `: ${result.output.split('\n').slice(-2).join(' ')}` : ''}. In a terminal: ${result.command}`
    }))
  }

  return (
    <div className={styles.drawerScrim} onClick={onClose}>
      <aside className={styles.drawer} role="dialog" aria-modal="true" aria-label={`MCP server ${row.name}`} onClick={(e) => e.stopPropagation()}>
        <header className={styles.drawerHead}>
          <div className={styles.drawerTitle}>
            <h2>{row.name}</h2>
            <span className={styles.mono}>{row.target}</span>
          </div>
          <div className={styles.drawerActions}>
            <button type="button" className={styles.button} onClick={() => row.entries.forEach((e) => void mcp.test(e.id))}>
              Test now
            </button>
            {missing.length > 0 ? (
              <button type="button" className={styles.button} onClick={() => onCopy(missing[0])}>
                Copy to…
              </button>
            ) : null}
            <button type="button" className={styles.iconButton} aria-label="Close" onClick={onClose}>
              ✕
            </button>
          </div>
        </header>

        <div className={styles.defs}>
          {row.entries.map((e) => {
            const h = mcp.health[e.id]
            const busy = mcp.busy.has(e.id)
            return (
              <div key={e.id} className={styles.defCard}>
                <div className={styles.defTop}>
                  <span className={styles.defLabel}>{entryLabel(e, profiles)}</span>
                  <StatusPill state={busy ? null : (h?.state ?? null)} detail={h?.detail} checking={busy || mcp.checking} />
                </div>
                <div className={styles.defDetail}>
                  {busy ? 'Checking…' : h?.detail || (e.approval === 'pending' ? 'Waiting for approval in Claude' : '')}
                  {h?.fromCli ? <span className={styles.muted}> · reported by claude mcp</span> : null}
                </div>
                {e.sourcePath ? (
                  <div className={styles.mono} title={e.sourcePath}>
                    {tildify(e.sourcePath)}
                  </div>
                ) : null}
                {loginNote[e.id] ? <div className={styles.defNote}>{loginNote[e.id]}</div> : null}
                <div className={styles.defButtons}>
                  <button type="button" className={styles.small} disabled={busy} onClick={() => void mcp.test(e.id)}>
                    Test
                  </button>
                  {h?.state === 'needs_auth' && e.scope !== 'connector' ? (
                    <button type="button" className={styles.smallPrimary} disabled={busy} onClick={() => void login(e)}>
                      Sign in
                    </button>
                  ) : null}
                  {e.scope === 'connector' && h?.state === 'needs_auth' ? (
                    <span className={styles.muted}>Connect it in claude.ai › Settings › Connectors</span>
                  ) : null}
                  {e.readOnly ? (
                    <span className={styles.muted}>{e.scope === 'plugin' ? 'Managed by its Claude plugin' : 'Managed in claude.ai'}</span>
                  ) : (
                    <>
                      <button
                        type="button"
                        className={styles.small}
                        disabled={(e.scope === 'project' || e.scope === 'local') && !projectDir}
                        onClick={() =>
                          void mcp.apply({ kind: 'set_enabled', entry_id: e.id, enabled: e.approval === 'pending' || e.approval === 'rejected' || !e.enabled, project_dir: projectDir })
                        }
                      >
                        {e.approval === 'pending' ? 'Approve' : e.enabled && e.approval !== 'rejected' ? 'Turn off' : 'Turn on'}
                      </button>
                      {confirmRemove === e.id ? (
                        <span className={styles.confirm}>
                          Remove from {tildify(e.sourcePath)}?
                          <button
                            type="button"
                            className={styles.smallDanger}
                            onClick={() => {
                              setConfirmRemove(null)
                              void mcp.apply({ kind: 'remove', entry_ids: [e.id], project_dir: projectDir })
                            }}
                          >
                            Remove
                          </button>
                          <button type="button" className={styles.small} onClick={() => setConfirmRemove(null)}>
                            Cancel
                          </button>
                        </span>
                      ) : (
                        <button type="button" className={styles.small} onClick={() => setConfirmRemove(e.id)}>
                          Remove
                        </button>
                      )}
                    </>
                  )}
                </div>
              </div>
            )
          })}
        </div>

        <div className={styles.tabs} role="tablist">
          {(
            [
              ['tools', `Tools · ${tools.size}`],
              ['config', row.differs ? 'Configuration differs' : 'Configuration'],
              ['logs', 'Logs']
            ] as Array<[Tab, string]>
          ).map(([id, label]) => (
            <button key={id} type="button" role="tab" aria-selected={tab === id} className={tab === id ? styles.tabActive : styles.tab} onClick={() => setTab(id)}>
              {label}
            </button>
          ))}
        </div>

        <div className={styles.drawerBody}>
          {tab === 'tools' ? (
            tools.size === 0 ? (
              <p className={styles.muted}>The tools appear after a successful check.</p>
            ) : (
              <>
                <input
                  className={styles.input}
                  placeholder="Filter tools…"
                  aria-label="Filter tools"
                  value={toolFilter}
                  onChange={(e) => setToolFilter(e.target.value)}
                />
                <table className={styles.toolTable}>
                  <thead>
                    <tr>
                      <th scope="col">Tool</th>
                      {editable.map((e) => (
                        <th key={e.id} scope="col" className={styles.center}>
                          {entryLabel(e, profiles).replace(/ · (user|global|project|local)$/, '')}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {toolList.map(([name, t]) => (
                      <tr key={name}>
                        <th scope="row">
                          <div className={styles.toolName}>
                            {name}
                            {t.readOnly === false || t.destructive ? (
                              <span className={styles.badgeWarn}>{t.destructive ? 'destructive' : 'writes'}</span>
                            ) : null}
                          </div>
                          {t.description ? <div className={styles.toolDesc}>{t.description}</div> : null}
                        </th>
                        {editable.map((e) => (
                          <td key={e.id} className={styles.center}>
                            <input
                              type="checkbox"
                              checked={toolEnabled(e, name)}
                              aria-label={`${name} in ${entryLabel(e, profiles)}`}
                              onChange={(ev) =>
                                void mcp.apply({ kind: 'set_tool_enabled', entry_id: e.id, tool: name, enabled: ev.target.checked, project_dir: projectDir })
                              }
                            />
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
                <p className={styles.note}>
                  Turning a tool off writes <code>permissions.deny</code> for Claude Code, <code>disabled_tools</code> for Codex and a deny rule for
                  OpenCode. New agents get the change; running ones keep their tools until restarted.
                </p>
              </>
            )
          ) : null}

          {tab === 'config' ? (
            <div className={styles.configGrid}>
              {row.entries.map((e) => (
                <div key={e.id} className={styles.configCard}>
                  <div className={styles.defLabel}>{entryLabel(e, profiles)}</div>
                  <pre className={styles.code}>{specText(e)}</pre>
                </div>
              ))}
              {row.entries.some((e) => e.masked) ? <p className={styles.note}>Secret values are masked; references like ${'{'}VAR{'}'} are shown as written.</p> : null}
            </div>
          ) : null}

          {tab === 'logs' ? (
            <div>
              {row.entries.map((e) => {
                const h = mcp.health[e.id]
                return (
                  <div key={e.id} className={styles.logBlock}>
                    <div className={styles.defLabel}>
                      {entryLabel(e, profiles)}
                      {h ? <span className={styles.muted}> · {relativeTime(h.checkedAt)}</span> : null}
                    </div>
                    <pre className={styles.code}>{h ? [h.detail, ...h.log].filter(Boolean).join('\n') || 'No output.' : 'Not checked yet.'}</pre>
                  </div>
                )
              })}
            </div>
          ) : null}
        </div>
      </aside>
    </div>
  )
}

function specText(e: McpEntry): string {
  const s = e.spec
  const lines: string[] = [`transport: ${s.transport}`]
  if (s.transport === 'stdio') {
    lines.push(`command:   ${s.command}`)
    if (s.args.length) lines.push(`args:      ${s.args.join(' ')}`)
    if (s.cwd) lines.push(`cwd:       ${s.cwd}`)
    for (const [k, v] of Object.entries(s.env)) lines.push(`env:       ${k}=${v}`)
  } else {
    lines.push(`url:       ${s.url}`)
    for (const [k, v] of Object.entries(s.headers)) lines.push(`header:    ${k}: ${v}`)
    if (s.bearerTokenEnvVar) lines.push(`bearer:    $${s.bearerTokenEnvVar}`)
  }
  if (!e.enabled) lines.push('enabled:   false')
  if (e.disabledTools.length) lines.push(`tools off: ${e.disabledTools.join(', ')}`)
  if (e.enabledTools) lines.push(`tools on:  ${e.enabledTools.join(', ')}`)
  return lines.join('\n')
}
