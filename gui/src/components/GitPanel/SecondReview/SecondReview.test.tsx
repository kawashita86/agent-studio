// @vitest-environment jsdom
// From the button to the message typed into the agent.
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { ReviewResult } from '../../../bridge/generated'
import { findingsMessage } from './message'
import { OpenReviewButton } from './OpenReviewButton'
import { SecondReview } from './SecondReview'
import { getSecondReview, resetSecondReviews, useSecondReview } from './store'

const agent = { id: 'a1', name: 'bob', status: 'running' as const, provider: 'claude' as const }
const scope = { base: 'main', baseOid: 'x', files: 4, additions: 9, deletions: 2, omitted: ['a.json', 'b.json', 'c.json'], omittedTotal: 3, binary: 0, fingerprint: 'f' }
const run = { id: 'r1', prompt: 'p', projectDir: '/p', provider: 'codex' as const, model: 'gpt', resumeSessionId: null, reasoningEffort: null, status: 'completed' as const, startedAt: '', endedAt: null, sessionId: null, error: null, review: scope }
const finding = (severity: 'high' | 'medium' | 'low', title: string) => ({ file: 'a.ts', line: 3, severity, title, comment: `${title}\u001b[31m comment` })
const good: ReviewResult = {
  run,
  text: '',
  error: null,
  outdated: false,
  report: { summary: 'Two problems.', findings: [finding('high', 'one'), finding('medium', 'two'), finding('low', 'three')] }
}

let result: ReviewResult
let running: boolean
let events: ((e: { runId: string; data: string }) => void) | null
let hydra: Record<string, ReturnType<typeof vi.fn>>
const send = vi.fn(async (_id: string, _text: string) => true)

function View() {
  return useSecondReview(agent.id).open ? (
    <SecondReview projectDir="/p" agent={agent} session={undefined} onSendToAgent={send} />
  ) : (
    <OpenReviewButton agentId={agent.id} />
  )
}

const flush = async () => {
  await act(async () => {
    for (let i = 0; i < 20; i++) await Promise.resolve()
  })
}
const click = async (name: string | RegExp) => {
  fireEvent.click(screen.getByRole('button', { name }))
  await flush()
}
const announce = async () => {
  running = false
  act(() => events?.({ runId: 'r1', data: '' }))
  await flush()
}

beforeEach(() => {
  resetSecondReviews()
  result = good
  running = true
  send.mockClear()
  hydra = {
    preflight: vi.fn(async (p: string) => ({ ok: p !== 'opencode' })),
    listProviderModels: vi.fn(async () => []),
    getReviewScope: vi.fn(async () => scope),
    startReview: vi.fn(async () => ({ ...run, status: 'running' })),
    getHeadlessRun: vi.fn(async () => (running ? { ...run, status: 'running' } : run)),
    getReviewResult: vi.fn(async () => result),
    cancelHeadlessRun: vi.fn(async () => true),
    onHeadlessRunEvent: vi.fn((cb) => {
      events = cb
      return () => {}
    }),
    listAgents: vi.fn(async () => [agent]),
    getOverview: vi.fn(async () => ({ sessions: [] }))
  }
  window.hydra = hydra as unknown as typeof window.hydra
})
afterEach(cleanup)

async function start() {
  render(<View />)
  await click('Review with another model')
  await click(/Start review/)
}

describe('second-model review', () => {
  it('suggests another CLI, shows the scope and sends the checked findings after a preview', async () => {
    render(<View />)
    await click('Review with another model')
    expect((screen.getByLabelText('Reviewer') as HTMLSelectElement).value).toBe('codex')
    expect(screen.getByText('The changes are sent to OpenAI.')).toBeTruthy()
    expect(screen.getByText(/3 files were too large to include/)).toBeTruthy()
    await click('Start review')
    expect(hydra.startReview).toHaveBeenCalledWith('/p', expect.objectContaining({ provider: 'codex', instructions: '' }))
    expect(screen.getByRole('button', { name: 'Cancel' })).toBeTruthy()

    await announce()
    expect(screen.getByText('Two problems.')).toBeTruthy()
    expect(getSecondReview('a1').checked).toEqual([0, 1])
    await click('Send 2 to bob')
    const dialog = screen.getByRole('alertdialog')
    expect(dialog.textContent).toContain('Another model (')
    expect(dialog.textContent).not.toContain('three')
    expect(send).not.toHaveBeenCalled()
    fireEvent.click(within(dialog).getByRole('button', { name: 'Send' }))
    await flush()
    expect(send).toHaveBeenCalledWith('a1', expect.stringContaining('1. [high] a.ts:3 - one'))
    expect(send.mock.calls[0][1]).not.toContain('\u001b')
    expect(screen.getByText('Sent to bob')).toBeTruthy()
  })

  it('keeps the review when the view is closed and says when it is outdated', async () => {
    await start()
    await click('Back')
    running = false
    result = { ...good, outdated: true }
    await click('Review with another model')
    expect(screen.getByText(/may be outdated/)).toBeTruthy()
    expect(hydra.startReview).toHaveBeenCalledTimes(1)
  })

  it('sends the plain text when there are no findings to read', async () => {
    result = { ...good, report: null, text: 'Looks risky.' }
    await start()
    await announce()
    await click('Send all to bob')
    expect(screen.getByRole('alertdialog').textContent).toContain('Looks risky.')
  })

  it('shows the error of the CLI and offers to try again', async () => {
    result = { ...good, report: null, error: 'Not logged in' }
    await start()
    await announce()
    expect(screen.getByRole('alert').textContent).toBe('Not logged in')
    await click('Retry')
    expect(hydra.startReview).toHaveBeenCalledTimes(2)
  })

  it('shows why a review could not start', async () => {
    hydra.startReview.mockRejectedValue(new Error('There is nothing to review'))
    await start()
    expect(screen.getByRole('alert').textContent).toBe('There is nothing to review')
  })

  it('keeps titles on one line in the message', () => {
    const text = findingsMessage('Codex, m', [{ ...finding('low', 'a\nb'), line: null }])
    expect(text).toContain('1. [low] a.ts - a b')
  })
})
