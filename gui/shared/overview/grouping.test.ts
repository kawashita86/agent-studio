import { describe, expect, it } from 'vitest'
import {
  boardLanes,
  ENDED_GROUP_LIMIT,
  groupByRepo,
  groupByStatus,
  isReadyForReview,
  NO_REPOSITORY
} from './grouping'
import type { AgentChanges, OverviewSession } from './types'

function s(id: string, status: OverviewSession['status'], extra: Partial<OverviewSession> = {}): OverviewSession {
  return {
    agentId: id,
    name: id,
    provider: 'claude',
    model: 'sonnet',
    projectDir: `/work/${id}`,
    worktreeBranch: null,
    status,
    statusSince: 0,
    stale: false,
    pid: null,
    startedAt: 0,
    lastOutputAt: 0,
    ...extra
  } as OverviewSession
}

describe('groupByStatus', () => {
  it('orders groups and leaves needs-you out', () => {
    const groups = groupByStatus([
      s('fin', 'finished'),
      s('start', 'starting'),
      s('need', 'needs-you'),
      s('stale', 'idle', { stale: true }),
      s('idle', 'idle'),
      s('fail', 'failed'),
      s('work', 'working'),
      s('nr', 'not-running')
    ])
    expect(groups.map((g) => g.label)).toEqual([
      'Working',
      'Idle',
      'Finished / Failed',
      'Not running',
      'Starting'
    ])
    expect(groups[1].sessions.map((x) => x.agentId)).toEqual(['idle', 'stale'])
    expect(groups[2].sessions.map((x) => x.agentId)).toEqual(['fail', 'fin'])
    expect(groups.flatMap((g) => g.sessions).some((x) => x.agentId === 'need')).toBe(false)
  })

  it('drops empty groups and puts the longest in status first', () => {
    const groups = groupByStatus([s('b', 'working', { statusSince: 20 }), s('a', 'working', { statusSince: 10 })])
    expect(groups).toHaveLength(1)
    expect(groups[0].sessions.map((x) => x.agentId)).toEqual(['a', 'b'])
  })
})

describe('ended ordering and limits', () => {
  it('sorts ended groups newest first and keeps working and idle ascending', () => {
    const groups = groupByStatus([
      s('f-old', 'finished', { statusSince: 10 }),
      s('f-new', 'finished', { statusSince: 30 }),
      s('x-fail', 'failed', { statusSince: 5 }),
      s('nr-old', 'not-running', { statusSince: 1 }),
      s('nr-new', 'not-running', { statusSince: 2 }),
      s('w-new', 'working', { statusSince: 20 }),
      s('w-old', 'working', { statusSince: 10 }),
      s('i-new', 'idle', { statusSince: 20 }),
      s('i-old', 'idle', { statusSince: 10 })
    ])
    const ids = (key: string) => groups.find((g) => g.key === key)?.sessions.map((x) => x.agentId)
    expect(ids('ended')).toEqual(['x-fail', 'f-new', 'f-old'])
    expect(ids('not-running')).toEqual(['nr-new', 'nr-old'])
    expect(ids('working')).toEqual(['w-old', 'w-new'])
    expect(ids('idle')).toEqual(['i-old', 'i-new'])
  })

  it('sets the limit on ended and not-running groups only', () => {
    const groups = groupByStatus([
      s('w', 'working'),
      s('i', 'idle'),
      s('f', 'finished'),
      s('nr', 'not-running'),
      s('st', 'starting')
    ])
    expect(Object.fromEntries(groups.map((g) => [g.key, g.limit]))).toEqual({
      working: undefined,
      idle: undefined,
      ended: ENDED_GROUP_LIMIT,
      'not-running': ENDED_GROUP_LIMIT,
      starting: undefined
    })
    expect(ENDED_GROUP_LIMIT).toBe(10)
    expect(groupByRepo([s('f', 'finished')], () => 'r')[0].limit).toBeUndefined()
  })
})

describe('groupByRepo', () => {
  it('sorts repositories, puts "No repository" last and keeps status order', () => {
    const repo = (x: OverviewSession) => ({ a: 'zeta', b: 'alpha', c: 'alpha' })[x.agentId] ?? null
    const groups = groupByRepo([s('a', 'working'), s('c', 'idle'), s('b', 'working'), s('d', 'finished')], repo)
    expect(groups.map((g) => g.label)).toEqual(['alpha', 'zeta', NO_REPOSITORY])
    expect(groups[0].sessions.map((x) => x.agentId)).toEqual(['b', 'c'])
  })
})

describe('boardLanes', () => {
  const withChanges = { changes: { added: 1, removed: 0, files: 1, untracked: 0 } }

  it('puts every session in exactly one lane', () => {
    const lanes = boardLanes([
      s('n', 'needs-you'),
      s('w', 'working'),
      s('st', 'starting'),
      s('i', 'idle'),
      s('r', 'idle', withChanges),
      s('rf', 'finished', withChanges),
      s('f', 'failed'),
      s('x', 'finished'),
      s('nr', 'not-running')
    ])
    expect(lanes.map((l) => l.key)).toEqual(['needs-you', 'working', 'review', 'idle', 'done'])
    const by = Object.fromEntries(lanes.map((l) => [l.key, l.sessions.map((x) => x.agentId)]))
    expect(by['needs-you']).toEqual(['n'])
    expect(by.working).toEqual(['w', 'st'])
    expect(by.review).toEqual(['r', 'rf'])
    expect(by.idle).toEqual(['i'])
    expect(by.done).toEqual(['f', 'x', 'nr'])
    expect(lanes.flatMap((l) => l.sessions)).toHaveLength(9)
  })

  it('counts stale idle sessions and lists them last', () => {
    const lanes = boardLanes([s('a', 'idle', { stale: true }), s('b', 'idle')])
    expect(lanes[3].sessions.map((x) => x.agentId)).toEqual(['b', 'a'])
    expect(lanes[3].stale).toBe(1)
    expect(lanes[1].stale).toBeUndefined()
  })

  it('returns empty lanes and lists the newest ended sessions first', () => {
    expect(boardLanes([]).every((l) => l.sessions.length === 0)).toBe(true)
    const lanes = boardLanes([s('o', 'finished', { statusSince: 1 }), s('n', 'finished', { statusSince: 9 })])
    expect(lanes[4].sessions.map((x) => x.agentId)).toEqual(['n', 'o'])
  })
})

const changes = (extra: Partial<AgentChanges> = {}): AgentChanges => ({
  added: 0,
  removed: 0,
  files: 0,
  untracked: 0,
  ...extra
})

describe('Ready for review', () => {
  it('holds idle and finished agents with something to look at, ahead of every other group', () => {
    const groups = groupByStatus([
      s('work', 'working'),
      s('plain', 'idle'),
      s('files', 'idle', { changes: changes({ files: 2 }) }),
      s('stale', 'idle', { stale: true, changes: changes({ untracked: 1 }) }),
      s('ahead', 'finished', { changes: changes({ ahead: 2 }) }),
      s('draft', 'idle', { changes: changes({ pr: { number: 1, state: 'draft', url: 'u' } }) })
    ])
    expect(groups.map((g) => g.label)).toEqual(['Ready for review', 'Working', 'Idle'])
    // Same order as the rest of the list: idle before stale before finished, then by name.
    expect(groups[0].sessions.map((x) => x.agentId)).toEqual(['draft', 'files', 'stale', 'ahead'])
    expect(groups[0].limit).toBeUndefined()
    expect(groups[2].sessions.map((x) => x.agentId)).toEqual(['plain'])
  })

  it('never takes working, failed, needs-you, not-running or starting agents', () => {
    const busy = changes({ files: 3, ahead: 1 })
    for (const status of ['working', 'failed', 'needs-you', 'not-running', 'starting'] as const) {
      expect(isReadyForReview(s('x', status, { changes: busy }))).toBe(false)
    }
    expect(groupByStatus([s('w', 'working', { changes: busy })]).map((g) => g.label)).toEqual(['Working'])
  })

  it('needs a reason: clean, merged or closed work, or no facts at all, is not ready', () => {
    const pr = (state: 'open' | 'merged' | 'closed') => changes({ pr: { number: 1, state, url: 'u' } })
    expect(isReadyForReview(s('a', 'idle'))).toBe(false)
    expect(isReadyForReview(s('b', 'idle', { changes: changes({ ahead: 0, behind: 3 }) }))).toBe(false)
    expect(isReadyForReview(s('c', 'finished', { changes: pr('merged') }))).toBe(false)
    expect(isReadyForReview(s('d', 'finished', { changes: pr('closed') }))).toBe(false)
    expect(isReadyForReview(s('e', 'finished', { changes: pr('open') }))).toBe(true)
  })

  it('does not change the Repos layout', () => {
    const groups = groupByRepo([s('a', 'idle', { repoName: 'r', changes: changes({ files: 1 }) })], (x) => x.repoName)
    expect(groups.map((g) => g.label)).toEqual(['r'])
  })
})
