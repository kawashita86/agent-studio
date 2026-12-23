// Whether a message may be typed into an agent now. A dialog on its screen would take the final Enter as the answer.
import type { AgentStatus } from '@shared/types'
import type { OverviewSession } from '@shared/overview/types'

export function sendBlocker(agent: { name: string; status: AgentStatus } | undefined, session: OverviewSession | undefined): string | null {
  if (!agent) return 'This agent no longer exists.'
  const { name, status } = agent
  if (session?.status === 'needs-you') {
    return session.waitingReason === 'permission'
      ? `${name} is waiting on a permission question. Answer it first.`
      : `${name} is waiting for your answer. Answer it first.`
  }
  if (status === 'starting' || session?.status === 'starting') return `${name} is still starting.`
  if (status !== 'running') return `${name} is not running. Start it to send the comments.`
  return null
}
