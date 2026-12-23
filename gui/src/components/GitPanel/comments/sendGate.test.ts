import { describe, expect, it } from 'vitest'
import type { OverviewSession } from '@shared/overview/types'
import { sendBlocker } from './sendGate'

const agent = { name: 'bob', status: 'running' as const }
const session = (status: OverviewSession['status'], waitingReason?: OverviewSession['waitingReason']) =>
  ({ status, waitingReason }) as OverviewSession

describe('sendBlocker', () => {
  it('allows a running agent that is working or idle, also without a snapshot', () => {
    expect(sendBlocker(agent, undefined)).toBeNull()
    expect(sendBlocker(agent, session('working'))).toBeNull()
    expect(sendBlocker(agent, session('idle'))).toBeNull()
  })

  it('says why it cannot send', () => {
    expect(sendBlocker(agent, session('needs-you', 'permission'))).toContain('permission question')
    expect(sendBlocker(agent, session('needs-you', 'question'))).toContain('waiting for your answer')
    expect(sendBlocker({ ...agent, status: 'starting' }, undefined)).toContain('starting')
    expect(sendBlocker({ ...agent, status: 'idle' }, session('finished'))).toContain('not running')
    expect(sendBlocker({ ...agent, status: 'errored' }, undefined)).toContain('not running')
    expect(sendBlocker(undefined, undefined)).toContain('no longer exists')
  })
})
