// In-memory fixtures served by the mock transport (plain browsers, tests, and the desktop app until G1 wires the daemon).
import {
  DEFAULT_CONFIG,
  type AgentState,
  type AppUpdateState,
  type AppConfig,
  type FreeTerminalLayout
} from '@shared/types'
import type {
  AgentChanges,
  OverviewCounts,
  OverviewSession,
  OverviewSnapshot,
  OverviewStatus,
  PermissionPromptInfo
} from '@shared/overview/types'
import type { UsageState } from '@shared/usage/types'
import type { HistoryResponse, OverviewEvent } from '@shared/overview/types'
import type { AppInfo } from './transport'

export const MOCK_APP_INFO: AppInfo = {
  name: 'Agent Studio',
  version: '0.1.0',
  dataDir: '~/.config/agent-studio',
  platform: 'browser'
}

export function defaultConfig(): AppConfig {
  // The daemon owns the real config from G1; until then the UI starts from Hydra's defaults.
  return structuredClone(DEFAULT_CONFIG)
}

const NOW = Date.now()
const iso = (msAgo: number): string => new Date(NOW - msAgo).toISOString()

function agent(partial: Partial<AgentState> & Pick<AgentState, 'id' | 'name' | 'projectDir' | 'status'>): AgentState {
  return {
    provider: 'claude',
    model: 'sonnet',
    yolo: false,
    isManager: false,
    sessionId: null,
    initialPrompt: '',
    createdAt: iso(3_600_000),
    workMode: 'local',
    worktreePath: null,
    worktreeBranch: null,
    pid: null,
    restartCount: 0,
    startedAt: iso(3_000_000),
    endedAt: null,
    lastActivityAt: iso(20_000),
    ...partial
  }
}

/** A few agents in different states, in two projects, so the sidebar, chat and grid views have something to show. */
export function fixtureAgents(): AgentState[] {
  return [
    agent({
      id: 'a1b2c3d4',
      name: 'refactor-parser',
      projectDir: '/home/you/projects/agent-studio',
      status: 'running',
      model: 'opus',
      pid: 4242,
      initialPrompt: 'Refactor the parser module'
    }),
    agent({
      id: 'e5f6a7b8',
      name: 'fix-flaky-tests',
      projectDir: '/home/you/projects/agent-studio',
      status: 'idle',
      pid: 4243,
      lastActivityAt: iso(600_000)
    }),
    agent({
      id: 'c9d0e1f2',
      name: 'codex-review',
      projectDir: '/home/you/projects/website',
      status: 'running',
      provider: 'codex',
      model: 'gpt-5.3-codex',
      pid: 4244,
      yolo: true
    }),
    agent({
      id: 'b7c8d9e0',
      name: 'update-deps',
      projectDir: '/home/you/projects/website',
      status: 'running',
      pid: 4245
    }),
    agent({
      id: '0a1b2c3d',
      name: 'migrate-db',
      projectDir: '/home/you/projects/website',
      status: 'errored',
      provider: 'opencode',
      model: 'opencode/big-pickle',
      startedAt: iso(900_000),
      endedAt: iso(300_000)
    })
  ]
}

/** Claude agents waiting for a permission, with the dialog the daemon found on their screen (Allow / Deny). */
const MOCK_PERMISSION_PROMPTS: Record<string, PermissionPromptInfo> = {
  b7c8d9e0: {
    id: 'mock-prompt-1',
    question: 'Do you want to proceed?',
    summary: 'Bash command\nUpdate the Composer dependencies\ncomposer update --no-interaction'
  }
}

const OVERVIEW_STATUS: Record<AgentState['status'], OverviewStatus> = {
  running: 'working',
  idle: 'idle',
  errored: 'failed',
  starting: 'starting'
}

/** Git change facts for two mock agents: one with a pull request, one with unpushed work. */
const MOCK_CHANGES: Record<string, AgentChanges> = {
  e5f6a7b8: {
    added: 142,
    removed: 37,
    files: 6,
    untracked: 1,
    ahead: 2,
    behind: 0,
    pr: { number: 31, state: 'open', url: 'https://github.com/you/website/pull/31', checks: 'failed' }
  },
  a1b2c3d4: { added: 18, removed: 4, files: 2, untracked: 0, ahead: 1 }
}

export function overviewSnapshot(agents: AgentState[]): OverviewSnapshot {
  const at = Date.now()
  const sessions: OverviewSession[] = agents.map((a, i) => {
    // Show one "needs you" session so the Overview is not all green.
    const status: OverviewStatus = a.id === 'c9d0e1f2' || a.id === 'b7c8d9e0' ? 'needs-you' : OVERVIEW_STATUS[a.status]
    return {
      agentId: a.id,
      name: a.name,
      provider: a.provider,
      model: a.model,
      projectDir: a.projectDir,
      worktreeBranch: a.worktreeBranch,
      repoName: a.projectDir.split('/').pop(),
      branch: i < 2 ? 'main' : 'develop',
      status,
      statusSince: at - 120_000 * (i + 1),
      ...(status === 'failed' ? { endedAt: at - 300_000, exitCode: 1 } : {}),
      ...(status === 'needs-you'
        ? {
            waitingReason: 'permission' as const,
            waitingText: a.id === 'b7c8d9e0' ? 'Run: composer update' : 'Run `cargo test --workspace`?'
          }
        : {}),
      ...(status === 'needs-you' && a.provider === 'claude' && MOCK_PERMISSION_PROMPTS[a.id]
        ? { permissionPrompt: MOCK_PERMISSION_PROMPTS[a.id] }
        : {}),
      stale: false,
      pid: a.pid,
      startedAt: a.startedAt ? Date.parse(a.startedAt) : 0,
      lastOutputAt: Date.parse(a.lastActivityAt),
      ...(MOCK_CHANGES[a.id] ? { changes: MOCK_CHANGES[a.id] } : {})
    }
  })
  const count = (s: OverviewStatus): number => sessions.filter((x) => x.status === s).length
  const counts: OverviewCounts = {
    working: count('working'),
    idle: count('idle'),
    stale: 0,
    needsYou: count('needs-you'),
    open: sessions.filter((s) => !['finished', 'failed', 'not-running'].includes(s.status)).length,
    finished: count('finished'),
    failed: count('failed'),
    notRunning: count('not-running'),
    total: sessions.length,
    longestWorkingMs: count('working') > 0 ? 240_000 : null,
    longestIdleMs: count('idle') > 0 ? 240_000 : null
  }
  return { at, sessions, counts }
}

/** Claude plan limits (5h at 42%, weekly at 78%) so the Overview limits bar renders in a plain browser. */
export function mockUsageState(): UsageState {
  const now = Date.now()
  const win = (id: string, kind: 'session' | 'weekly', label: string, usedPercent: number, resetsIn: number) => ({
    provider: 'claude' as const,
    account: 'default',
    id,
    kind,
    label,
    usedPercent,
    resetsAt: now + resetsIn
  })
  return {
    ...emptyUsageState(),
    claude: [
      {
        account: 'default',
        configDir: '~/.claude',
        plan: 'Max',
        status: 'ok',
        reason: null,
        windows: [
          win('session', 'session', '5-hour window', 42, 2 * 3_600_000 + 10 * 60_000),
          win('weekly', 'weekly', 'Weekly', 78, 3 * 86_400_000)
        ],
        fetchedAt: now,
        checkedAt: now
      }
    ]
  }
}

/** Events of the last hour (2 finished, 1 failed, 2 answered waits, 1 appeared) for the "Since you were away" card. */
export function mockOverviewHistory(sinceMs: number, agents: AgentState[]): HistoryResponse {
  const now = Date.now()
  const min = 60_000
  const pick = (i: number) => agents[i % Math.max(1, agents.length)]
  const ev = (i: number, minutesAgo: number, extra: Partial<OverviewEvent>): OverviewEvent => {
    const a = pick(i)
    const at = now - minutesAgo * min
    const kind = extra.kind ?? 'status'
    return {
      id: `${a?.id ?? 'mock'}@${at}:${kind}`,
      at,
      kind,
      agentId: a?.id ?? 'mock',
      name: a?.name ?? 'mock-agent',
      projectDir: a?.projectDir ?? '/work/mock',
      ...extra
    }
  }
  const events: OverviewEvent[] =
    agents.length === 0
      ? []
      : [
          ev(0, 52, { to: 'finished', from: 'working' }),
          ev(1, 44, { from: 'needs-you', to: 'working', waitedMs: 9 * min }),
          ev(2, 31, { to: 'failed', from: 'working' }),
          ev(3, 22, { to: 'finished', from: 'working' }),
          ev(1, 14, { from: 'needs-you', to: 'working', waitedMs: 5 * min }),
          ev(4, 6, { kind: 'appeared', to: 'working' })
        ]
  const known: HistoryResponse['agents'] = {}
  for (const e of events) known[e.agentId] = { name: e.name, projectDir: e.projectDir }
  return { since: sinceMs, startedAt: now - 2 * 3_600_000, starts: [], points: [], events, agents: known }
}

export function emptyUsageState(): UsageState {
  return {
    claude: [],
    codex: null,
    indexing: { indexing: false, progress: null, lastScanAt: null },
    dataVersion: 0,
    updatedAt: Date.now()
  }
}

/** "Up to date": nothing to download, no error. The desktop app has no self-updater yet (see plan §4). */
export function upToDateState(info: AppInfo): AppUpdateState {
  return {
    supported: true,
    platform: info.platform,
    checking: false,
    available: false,
    downloaded: false,
    downloading: false,
    currentVersion: info.version,
    latestVersion: info.version,
    releaseDate: null,
    releaseNotes: null,
    error: null,
    canAutoInstall: false,
    installMethod: null,
    downloadUrl: null,
    releaseUrl: null
  }
}

export function emptyTerminalLayout(projectDir: string): FreeTerminalLayout {
  return { projectDir, groups: [], activeGroupId: null, panes: [] }
}

/** Shown in an agent's terminal until real PTY output flows (G1). */
/** Invented terminal output of the browser-only demo (also used for the README screenshots). */
const DEMO_TERMINALS: Record<string, string[]> = {
  'refactor-parser': [
    '\x1b[38;5;173m>\x1b[0m Split the parser into a tokenizer and a tree builder.',
    '',
    '\x1b[32m●\x1b[0m The parser mixes both steps in one function. I will move the token rules first.',
    '',
    '\x1b[32m●\x1b[0m \x1b[1mEdit\x1b[0m src/parser/tokenizer.ts \x1b[32m+84\x1b[0m',
    '\x1b[32m●\x1b[0m \x1b[1mEdit\x1b[0m src/parser/index.ts \x1b[32m+18\x1b[0m \x1b[31m-71\x1b[0m',
    '\x1b[32m●\x1b[0m \x1b[1mRun\x1b[0m npm test -- parser',
    '  \x1b[2m42 passed, 0 failed (1.8 s)\x1b[0m',
    '',
    '\x1b[38;5;173m✳\x1b[0m Updating the callers…'
  ],
  'fix-flaky-tests': [
    '\x1b[38;5;173m>\x1b[0m The upload test fails one time in ten.',
    '',
    '\x1b[32m●\x1b[0m \x1b[1mRun\x1b[0m npm test -- upload --repeat 50',
    '  \x1b[2m46 passed, 4 failed\x1b[0m',
    '\x1b[32m●\x1b[0m The test reads the file before the write has finished. It now waits for the close event.',
    '\x1b[32m●\x1b[0m \x1b[1mRun\x1b[0m npm test -- upload --repeat 200',
    '  \x1b[2m200 passed, 0 failed\x1b[0m',
    '',
    'Fixed. The change is 6 lines in upload.test.ts.'
  ]
}

export function sampleTerminalBuffer(name: string): string[] {
  const lines = DEMO_TERMINALS[name] ?? [`\x1b[2magent:\x1b[0m ${name}`, '', '\x1b[32m✓\x1b[0m Demo output: no daemon is connected.']
  return [...lines, '', '\x1b[38;5;173m>\x1b[0m '].join('\r\n').split(/(?<=\r\n)/)
}
