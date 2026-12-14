// Add a server (paste a snippet from any README, or fill the form) or copy an existing one to other CLIs. Shows exactly what will be
// written (the daemon's plan, secrets masked) before anything changes; every file is backed up and the change can be undone.
import { useEffect, useMemo, useState } from 'react'
import type { ProviderId } from '@shared/types'
import type { McpDraft, McpHealth, McpInventory, McpOp, McpPlan, McpScope, McpServerSpec, McpTarget } from '../../bridge/generated'
import { PROVIDERS, PROVIDER_LABEL, profileName, tildify, type McpRow } from './mcpModel'
import type { McpManager } from './useMcpManager'
import { StatusPill } from './StatusPill'
import { entryLabel } from './McpServerDrawer'
import styles from './McpView.module.css'

export type AddDialogMode = { kind: 'add' } | { kind: 'copy'; row: McpRow; provider: ProviderId }

interface DialogProps {
  mode: AddDialogMode
  inventory: McpInventory
  projectDir: string | null
  projectName: string
  mcp: McpManager
  onClose: () => void
}

interface TargetState {
  on: boolean
  scope: McpScope
  /** Claude: the profiles to install to. */
  dirs: string[]
}

const NAME_RE = /^[A-Za-z0-9_.-]{1,64}$/

/** Split a command line on spaces, keeping quoted parts together. */
export function splitArgs(text: string): string[] {
  const out: string[] = []
  const re = /"([^"]*)"|'([^']*)'|(\S+)/g
  let m: RegExpExecArray | null
  while ((m = re.exec(text)) !== null) out.push(m[1] ?? m[2] ?? m[3])
  return out
}

export function joinArgs(args: string[]): string {
  return args.map((a) => (/\s/.test(a) || a === '' ? `"${a}"` : a)).join(' ')
}

/** `KEY=value` (env) or `Name: value` (headers) lines to a map; lines without the separator are skipped. */
export function parsePairs(text: string, sep: '=' | ':'): Record<string, string> {
  const out: Record<string, string> = {}
  for (const line of text.split('\n')) {
    const i = line.indexOf(sep)
    if (i <= 0) continue
    const key = line.slice(0, i).trim()
    if (key) out[key] = line.slice(i + 1).trim()
  }
  return out
}

function pairsText(map: Record<string, string>, sep: '=' | ': '): string {
  return Object.entries(map)
    .map(([k, v]) => `${k}${sep}${v}`)
    .join('\n')
}

interface FormState {
  name: string
  transport: McpServerSpec['transport']
  command: string
  args: string
  env: string
  cwd: string
  url: string
  headers: string
  bearer: string
}

const EMPTY_FORM: FormState = { name: '', transport: 'stdio', command: '', args: '', env: '', cwd: '', url: '', headers: '', bearer: '' }

function formFromDraft(d: McpDraft): FormState {
  return {
    name: d.name,
    transport: d.spec.transport,
    command: d.spec.command,
    args: joinArgs(d.spec.args),
    env: pairsText(d.spec.env, '='),
    cwd: d.spec.cwd,
    url: d.spec.url,
    headers: pairsText(d.spec.headers, ': '),
    bearer: d.spec.bearerTokenEnvVar
  }
}

export function draftFromForm(f: FormState): McpDraft {
  const stdio = f.transport === 'stdio'
  return {
    name: f.name.trim(),
    spec: {
      transport: f.transport,
      command: stdio ? f.command.trim() : '',
      args: stdio ? splitArgs(f.args) : [],
      env: stdio ? parsePairs(f.env, '=') : {},
      cwd: stdio ? f.cwd.trim() : '',
      url: stdio ? '' : f.url.trim(),
      headers: stdio ? {} : parsePairs(f.headers, ':'),
      bearerTokenEnvVar: stdio ? '' : f.bearer.trim()
    }
  }
}

function formProblem(f: FormState): string | null {
  if (!NAME_RE.test(f.name.trim())) return 'Name: letters, digits, "-", "_" or "." (up to 64)'
  if (f.transport === 'stdio' && !f.command.trim()) return 'Command is required'
  if (f.transport !== 'stdio' && !/^https?:\/\/\S+$/.test(f.url.trim())) return 'URL must start with http:// or https://'
  return null
}

export function AddMcpServerDialog({ mode, inventory, projectDir, projectName, mcp, onClose }: DialogProps) {
  const copying = mode.kind === 'copy'
  const sourceChoices = copying ? mode.row.entries.filter((e) => e.scope !== 'connector') : []
  const [sourceId, setSourceId] = useState<string>(sourceChoices[0]?.id ?? '')
  const [tab, setTab] = useState<'paste' | 'form'>('paste')
  const [paste, setPaste] = useState('')
  const [drafts, setDrafts] = useState<McpDraft[]>([])
  const [form, setForm] = useState<FormState>(EMPTY_FORM)
  const [test, setTest] = useState<McpHealth | null>(null)
  const [testing, setTesting] = useState(false)
  const [plan, setPlan] = useState<McpPlan | null>(null)
  const [planError, setPlanError] = useState<string | null>(null)
  const [overwrite, setOverwrite] = useState(false)
  const [saving, setSaving] = useState(false)
  const profiles = inventory.claudeConfigDirs
  const hasConfig = (p: ProviderId) => inventory.sources.some((s) => s.provider === p && s.exists)
  const projectSection = copying && mode.row.section === 'project'

  const [targets, setTargets] = useState<Record<ProviderId, TargetState>>(() => {
    const scope: McpScope = projectSection && projectDir ? 'project' : 'user'
    const on = (p: ProviderId) => (copying ? mode.provider === p : p === 'claude' || hasConfig(p))
    return {
      claude: { on: on('claude'), scope, dirs: profiles.slice(0, 1) },
      codex: { on: on('codex'), scope, dirs: [] },
      opencode: { on: on('opencode'), scope, dirs: [] }
    }
  })

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  // Recognise pasted text (debounced).
  useEffect(() => {
    if (copying || !paste.trim()) {
      setDrafts([])
      return
    }
    const timer = window.setTimeout(() => {
      void window.hydra
        .mcpParseSnippet(paste)
        .then((found) => {
          setDrafts(found)
          if (found.length > 0) setForm(formFromDraft(found[0]))
        })
        .catch(() => setDrafts([]))
    }, 250)
    return () => window.clearTimeout(timer)
  }, [paste, copying])

  const targetList = useMemo<McpTarget[]>(() => {
    const out: McpTarget[] = []
    for (const p of PROVIDERS) {
      const t = targets[p]
      if (!t.on) continue
      if (p === 'claude') for (const dir of t.dirs) out.push({ provider: p, scope: t.scope, configDir: dir })
      else out.push({ provider: p, scope: t.scope, configDir: '' })
    }
    return out
  }, [targets])

  const problem = copying ? null : formProblem(form)
  const draft = useMemo(() => draftFromForm(form), [form])
  const op = useMemo<McpOp | null>(() => {
    if (targetList.length === 0) return null
    if (copying) return sourceId ? { kind: 'copy_to', entry_id: sourceId, targets: targetList, project_dir: projectDir ?? '', overwrite } : null
    if (problem) return null
    return { kind: 'add', draft, targets: targetList, project_dir: projectDir ?? '', overwrite }
  }, [copying, sourceId, targetList, projectDir, overwrite, problem, draft])

  // What would be written (debounced).
  useEffect(() => {
    setPlanError(null)
    if (!op) {
      setPlan(null)
      return
    }
    const timer = window.setTimeout(() => {
      void window.hydra
        .mcpPlan(op)
        .then(setPlan)
        .catch((err: unknown) => {
          setPlan(null)
          setPlanError(err instanceof Error ? err.message : String(err))
        })
    }, 250)
    return () => window.clearTimeout(timer)
  }, [op])

  const runTest = async () => {
    setTesting(true)
    setTest(null)
    try {
      setTest(copying ? await mcp.test(sourceId) : await window.hydra.mcpTestServer({ draft, projectDir: projectDir ?? undefined }))
    } catch (err) {
      setTest({ entryId: '', state: 'failed', detail: err instanceof Error ? err.message : String(err), latencyMs: null, tools: [], fromCli: false, log: [], checkedAt: Date.now() })
    } finally {
      setTesting(false)
    }
  }

  const submit = async () => {
    if (!op) return
    setSaving(true)
    const applied = await mcp.apply(op)
    setSaving(false)
    if (applied) onClose()
  }

  const setTarget = (p: ProviderId, patch: Partial<TargetState>) => setTargets((prev) => ({ ...prev, [p]: { ...prev[p], ...patch } }))
  const cliCount = PROVIDERS.filter((p) => targets[p].on && (p !== 'claude' || targets.claude.dirs.length > 0)).length
  const changes = plan?.changes ?? []
  const sse = copying ? mode.row.transport === 'sse' : form.transport === 'sse'

  return (
    <div className={styles.modalScrim} onClick={onClose}>
      <div className={styles.modal} role="dialog" aria-modal="true" aria-label={copying ? `Copy ${mode.row.name}` : 'Add MCP server'} onClick={(e) => e.stopPropagation()}>
        <header className={styles.modalHead}>
          <div>
            <h2>{copying ? `Copy ${mode.row.name} to other CLIs` : 'Add MCP server'}</h2>
            <p className={styles.muted}>
              {copying ? 'The same definition, written in each CLI’s own format (secrets are copied, never shown).' : 'Define it once, install it in any of your agent CLIs.'}
            </p>
          </div>
          <button type="button" className={styles.iconButton} aria-label="Close" onClick={onClose}>
            ✕
          </button>
        </header>

        <div className={styles.modalBody}>
          <div className={styles.modalCol}>
            {copying ? (
              <label className={styles.field}>
                <span>Copy from</span>
                <select value={sourceId} onChange={(e) => setSourceId(e.target.value)}>
                  {sourceChoices.map((e) => (
                    <option key={e.id} value={e.id}>
                      {entryLabel(e, profiles.length)} — {tildify(e.sourcePath)}
                    </option>
                  ))}
                </select>
              </label>
            ) : (
              <>
                <div className={styles.tabs} role="tablist">
                  {(['paste', 'form'] as const).map((t) => (
                    <button key={t} type="button" role="tab" aria-selected={tab === t} className={tab === t ? styles.tabActive : styles.tab} onClick={() => setTab(t)}>
                      {t === 'paste' ? 'Paste' : 'Form'}
                    </button>
                  ))}
                </div>
                {tab === 'paste' ? (
                  <label className={styles.field}>
                    <span>Paste a command, JSON or TOML snippet from any README</span>
                    <textarea
                      className={styles.textarea}
                      rows={5}
                      value={paste}
                      onChange={(e) => setPaste(e.target.value)}
                      placeholder={'claude mcp add --transport http sentry https://mcp.sentry.dev/mcp\n{ "mcpServers": { "playwright": { "command": "npx", "args": ["@playwright/mcp@latest"] } } }'}
                      spellCheck={false}
                    />
                    <span className={styles.hint}>
                      {paste.trim() === ''
                        ? 'Reads claude / codex / opencode mcp add commands, mcpServers JSON, [mcp_servers] TOML, OpenCode mcp blocks, npx lines and URLs.'
                        : drafts.length === 0
                          ? 'Nothing recognised yet: check the snippet or use the form.'
                          : drafts.length === 1
                            ? `Recognised ${drafts[0].spec.transport === 'stdio' ? 'a stdio server' : 'an HTTP server'} “${drafts[0].name}”. Check the fields below.`
                            : `Recognised ${drafts.length} servers; pick one:`}
                    </span>
                    {drafts.length > 1 ? (
                      <div className={styles.chips}>
                        {drafts.map((d) => (
                          <button key={d.name} type="button" className={form.name === d.name ? styles.chipActive : styles.chip} onClick={() => setForm(formFromDraft(d))}>
                            {d.name}
                          </button>
                        ))}
                      </div>
                    ) : null}
                  </label>
                ) : null}
                {tab === 'form' || drafts.length > 0 ? (
                  <div className={styles.formGrid}>
                    <label className={styles.field}>
                      <span>Name</span>
                      <input className={styles.input} value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} placeholder="github" />
                    </label>
                    <label className={styles.field}>
                      <span>Transport</span>
                      <select value={form.transport} onChange={(e) => setForm({ ...form, transport: e.target.value as FormState['transport'] })}>
                        <option value="stdio">stdio (local command)</option>
                        <option value="http">Streamable HTTP</option>
                        <option value="sse">SSE (legacy, Claude only)</option>
                      </select>
                    </label>
                    {form.transport === 'stdio' ? (
                      <>
                        <label className={styles.field}>
                          <span>Command</span>
                          <input className={styles.input} value={form.command} onChange={(e) => setForm({ ...form, command: e.target.value })} placeholder="npx" spellCheck={false} />
                        </label>
                        <label className={styles.field}>
                          <span>Arguments</span>
                          <input className={styles.input} value={form.args} onChange={(e) => setForm({ ...form, args: e.target.value })} placeholder="-y @playwright/mcp@latest" spellCheck={false} />
                        </label>
                        <label className={`${styles.field} ${styles.wide}`}>
                          <span>Environment (KEY=value, one per line; prefer ${'{'}VAR{'}'} references to keep secrets out of config files)</span>
                          <textarea className={styles.textarea} rows={2} value={form.env} onChange={(e) => setForm({ ...form, env: e.target.value })} spellCheck={false} />
                        </label>
                      </>
                    ) : (
                      <>
                        <label className={`${styles.field} ${styles.wide}`}>
                          <span>URL</span>
                          <input className={styles.input} value={form.url} onChange={(e) => setForm({ ...form, url: e.target.value })} placeholder="https://mcp.example.com/mcp" spellCheck={false} />
                        </label>
                        <label className={styles.field}>
                          <span>Bearer token from environment variable</span>
                          <input className={styles.input} value={form.bearer} onChange={(e) => setForm({ ...form, bearer: e.target.value })} placeholder="GITHUB_TOKEN" spellCheck={false} />
                        </label>
                        <label className={styles.field}>
                          <span>Headers (Name: value, one per line)</span>
                          <textarea className={styles.textarea} rows={2} value={form.headers} onChange={(e) => setForm({ ...form, headers: e.target.value })} spellCheck={false} />
                        </label>
                        <p className={`${styles.hint} ${styles.wide}`}>
                          Servers with OAuth sign-in need no token: after adding, use “Sign in” in the server’s details (each CLI signs in once).
                        </p>
                      </>
                    )}
                  </div>
                ) : null}
              </>
            )}

            <div className={styles.testRow}>
              <button type="button" className={styles.button} disabled={testing || (!copying && !!problem)} onClick={() => void runTest()}>
                {testing ? 'Testing…' : test ? 'Test again' : 'Test'}
              </button>
              {test ? (
                <>
                  <StatusPill state={test.state} detail={test.detail} />
                  <span className={styles.muted}>{test.detail}</span>
                </>
              ) : !copying && problem && (tab === 'form' || drafts.length > 0) ? (
                <span className={styles.muted}>{problem}</span>
              ) : null}
            </div>
          </div>

          <div className={styles.modalCol}>
            <div className={styles.railTitle}>Install to</div>
            {PROVIDERS.map((p) => {
              const t = targets[p]
              const noSse = sse && p !== 'claude'
              const scopes: Array<[McpScope, string]> =
                p === 'claude'
                  ? [
                      ['user', 'User — every project'],
                      ['project', 'Project — .mcp.json, in git'],
                      ['local', 'Local — this project, only me']
                    ]
                  : [
                      ['user', p === 'codex' ? 'Global — ~/.codex/config.toml' : 'Global — opencode.json'],
                      ['project', p === 'codex' ? 'Project — .codex/config.toml' : `Project — ${projectName}/opencode.json`]
                    ]
              return (
                <div key={p} className={styles.targetCard}>
                  <label className={styles.targetHead}>
                    <input type="checkbox" checked={t.on && !noSse} disabled={noSse} onChange={(e) => setTarget(p, { on: e.target.checked })} />
                    <b>{PROVIDER_LABEL[p]}</b>
                    {noSse ? <span className={styles.muted}>cannot use SSE servers</span> : null}
                  </label>
                  {t.on && !noSse ? (
                    <>
                      {p === 'claude' && profiles.length > 1 ? (
                        <div className={styles.chips} role="group" aria-label="Claude profiles">
                          {profiles.map((dir) => {
                            const active = t.dirs.includes(dir)
                            return (
                              <button
                                key={dir}
                                type="button"
                                aria-pressed={active}
                                className={active ? styles.chipActive : styles.chip}
                                title={dir}
                                onClick={() => setTarget(p, { dirs: active ? t.dirs.filter((d) => d !== dir) : [...t.dirs, dir] })}
                              >
                                {profileName(dir)}
                              </button>
                            )
                          })}
                        </div>
                      ) : null}
                      <div className={styles.scopes} role="radiogroup" aria-label={`${PROVIDER_LABEL[p]} scope`}>
                        {scopes.map(([scope, label]) => (
                          <label key={scope} className={!projectDir && scope !== 'user' ? styles.disabledLabel : ''}>
                            <input
                              type="radio"
                              name={`scope-${p}`}
                              checked={t.scope === scope}
                              disabled={!projectDir && scope !== 'user'}
                              onChange={() => setTarget(p, { scope })}
                            />
                            {label}
                          </label>
                        ))}
                      </div>
                    </>
                  ) : null}
                </div>
              )
            })}

            <div className={styles.railTitle}>
              What will change{' '}
              {changes.length > 0 ? (
                <span className={styles.muted}>
                  · {changes.length} {changes.length === 1 ? 'file' : 'files'} · backups kept
                </span>
              ) : null}
            </div>
            {planError ? <div className={styles.errorBar}>{planError}</div> : null}
            {plan?.warnings.map((w) => (
              <div key={w} className={styles.warnBar}>
                {w}
              </div>
            ))}
            {plan && plan.warnings.some((w) => w.includes('already')) ? (
              <label className={styles.railCheck}>
                <input type="checkbox" checked={overwrite} onChange={(e) => setOverwrite(e.target.checked)} /> Replace the existing servers with this name
              </label>
            ) : null}
            {changes.map((c) => (
              <div key={c.path} className={styles.change}>
                <div className={styles.changeHead}>
                  <span className={styles.mono} title={c.path}>
                    {tildify(c.path)}
                  </span>
                  {c.created ? <span className={styles.badge}>new file</span> : null}
                </div>
                <pre className={styles.code}>{c.preview}</pre>
              </div>
            ))}
            {!plan && !planError ? <p className={styles.muted}>{op ? 'Preparing the preview…' : 'Pick where to install it.'}</p> : null}
          </div>
        </div>

        <footer className={styles.modalFoot}>
          <span className={styles.muted}>Running agents pick this up when restarted. Claude asks once to approve project servers.</span>
          <button type="button" className={styles.button} onClick={onClose}>
            Cancel
          </button>
          <button type="button" className={styles.primary} disabled={!op || !plan || changes.length === 0 || saving} onClick={() => void submit()}>
            {saving ? 'Saving…' : `${copying ? 'Copy' : 'Add'} to ${cliCount} ${cliCount === 1 ? 'CLI' : 'CLIs'}`}
          </button>
        </footer>
      </div>
    </div>
  )
}
