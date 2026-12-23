// What the "agent limit reached" dialog lists: pure logic over the Overview snapshot (the status the sidebar and Overview show).
import type { AgentState } from '@shared/types'
import type { OverviewSnapshot } from '@shared/overview/types'
import { formatDuration, projectName } from '../Overview/format'

export interface IdleCandidate {
  id: string
  name: string
  project: string
  /** The CLI did not report its status: it is only known to be silent. */
  silenceOnly: boolean
  /** Epoch ms since when it is idle (or silent); `0` when it never wrote anything. */
  since: number
  /** No session id yet: starting it again would begin a new conversation. */
  noSession: boolean
}

export function isRunning(agent: Pick<AgentState, 'status'>): boolean {
  return agent.status === 'running' || agent.status === 'starting'
}

/**
 * Running agents the snapshot calls idle, longest idle first. Never working or needs-you ones. `agents` is the live list:
 * a snapshot can lag behind a stop.
 */
export function idleCandidates(snapshot: OverviewSnapshot | null, agents: AgentState[]): IdleCandidate[] {
  const byId = new Map(agents.filter(isRunning).map((a) => [a.id, a]))
  const out: IdleCandidate[] = []
  for (const session of snapshot?.sessions ?? []) {
    const agent = byId.get(session.agentId)
    if (!agent || session.status !== 'idle') continue
    // Older daemons do not say: then only Claude reports.
    const silenceOnly = !(session.statusReported ?? session.provider === 'claude')
    out.push({
      id: agent.id,
      name: session.name,
      project: session.repoName ?? projectName(session.projectDir),
      silenceOnly,
      since: silenceOnly ? session.lastOutputAt : session.statusSince,
      noSession: !agent.sessionId
    })
  }
  return out.sort((a, b) => a.since - b.since)
}

export function idleText(candidate: IdleCandidate, now: number): string {
  if (candidate.silenceOnly && candidate.since === 0) return 'no output yet'
  const duration = formatDuration(now - candidate.since, { compact: true })
  return candidate.silenceOnly ? `no output for ${duration}` : `idle for ${duration}`
}
