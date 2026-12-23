import { describe, expect, it } from 'vitest'
import type { AgentState } from '@shared/types'
import type { OverviewSession, OverviewSnapshot } from '@shared/overview/types'
import { idleCandidates } from './agentLimit'

const agent = (id: string) => ({ id, status: 'running', sessionId: 's' }) as AgentState

function session(agentId: string, extra: Partial<OverviewSession>): OverviewSession {
  return {
    agentId,
    name: agentId,
    provider: 'codex',
    projectDir: '/work/p',
    status: 'idle',
    statusSince: 2000,
    lastOutputAt: 1000,
    ...extra
  } as OverviewSession
}

describe('idle candidates', () => {
  it('counts from the status change when the CLI reports, else from the last output', () => {
    const sessions = [
      session('reported', { statusReported: true }),
      session('silent', { statusReported: false, provider: 'claude' }),
      // An older daemon does not say: only Claude reports.
      session('old-codex', {}),
      session('old-claude', { provider: 'claude' })
    ]
    const got = idleCandidates(
      { sessions } as OverviewSnapshot,
      sessions.map((s) => agent(s.agentId))
    )
    expect(Object.fromEntries(got.map((c) => [c.id, [c.silenceOnly, c.since]]))).toEqual({
      reported: [false, 2000],
      silent: [true, 1000],
      'old-codex': [true, 1000],
      'old-claude': [false, 2000]
    })
  })
})
