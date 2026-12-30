// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { GitBranchPr, GitPrCheck, GitPrRange } from '../../../bridge/generated'
import { PullRequestTab } from './PullRequestTab'
import { POLL_MS } from './usePullRequest'

const agent = { id: 'a1', name: 'bob', status: 'running' as const }
const commit = (message: string) => ({ hash: `${message}hash`, shortHash: 'abc12345', message, author: 'a', date: '' })
const check = (bucket: GitPrCheck['bucket'], name = 'test'): GitPrCheck => ({
  name, workflow: 'CI', description: null, bucket, link: 'https://github.com/o/r/actions/runs/1/job/2'
})
const HEAD = '0123456789012345678901234567890123456789'
const openPr = (more: Partial<GitBranchPr> = {}): GitBranchPr => ({
  number: 7, title: 'Add login', state: 'OPEN', isDraft: false, url: 'https://github.com/o/r/pull/7', baseRef: 'main',
  headRef: 'feat/login', headOid: HEAD, mergeable: 'MERGEABLE', mergeStateStatus: 'CLEAN', reviewDecision: 'APPROVED',
  checks: [check('pass')], ...more
})

let pr: GitBranchPr | null
let range: GitPrRange
let waiting: boolean
let hydra: Record<string, ReturnType<typeof vi.fn>>
const send = vi.fn(async (_id: string, _text: string) => true)

beforeEach(() => {
  pr = null
  waiting = false
  range = { baseFound: true, commits: [commit('Add the form'), commit('Add the route')], total: 2, uncommitted: 3, unpushed: null, beyondHead: null }
  send.mockClear()
  hydra = {
    getPrStatus: vi.fn(async () => ({ branch: 'feat/login', pr })),
    getPrRepo: vi.fn(async () => ({ defaultBranch: 'main', base: 'main', methods: ['squash', 'merge'] })),
    getPrRange: vi.fn(async () => range),
    gitListBaseBranches: vi.fn(async () => [{ name: 'origin/develop', isRemote: true }]),
    prCreate: vi.fn(async () => 'url'),
    prPush: vi.fn(async () => {}),
    prMerge: vi.fn(async () => {}),
    getPrCheckLog: vi.fn(async () => ({ text: '##[error]boom', unavailable: null })),
    openExternal: vi.fn(async () => true),
    listAgents: vi.fn(async () => [agent]),
    getOverview: vi.fn(async () => ({ sessions: waiting ? [{ agentId: 'a1', status: 'needs-you', waitingReason: 'permission' }] : [] }))
  }
  window.hydra = hydra as unknown as typeof window.hydra
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

async function mount(current: typeof agent | { id: string; name: string; status: 'idle' } = agent) {
  render(<PullRequestTab projectDir="/p" agent={current} session={undefined} onSendToAgent={send} onPushed={async () => {}} />)
  await act(async () => {
    for (let i = 0; i < 10; i++) await Promise.resolve()
  })
}
const click = async (element: HTMLElement) => {
  await act(async () => {
    fireEvent.click(element)
    for (let i = 0; i < 10; i++) await Promise.resolve()
  })
}
const button = (name: string | RegExp) => screen.getByRole('button', { name }) as HTMLButtonElement

describe('no pull request', () => {
  it('prefills the form, warns about uncommitted files and pushes and creates', async () => {
    await mount()
    expect((screen.getByLabelText('Title') as HTMLInputElement).value).toBe('Login')
    expect((screen.getByLabelText('Description') as HTMLTextAreaElement).value).toBe('- Add the route\n- Add the form')
    expect(screen.getByText('3 uncommitted files are not part of it.')).toBeTruthy()
    fireEvent.click(screen.getByLabelText('Draft'))
    await click(button('Push and create'))
    expect(hydra.prCreate).toHaveBeenCalledWith('/p', {
      branch: 'feat/login', base: 'main', title: 'Login', body: '- Add the route\n- Add the form', draft: true
    })
  })

  it('is disabled without commits and keeps the error of a failed creation', async () => {
    range = { ...range, commits: [], total: 0 }
    await mount()
    expect(button('Push and create').disabled).toBe(true)
    expect(screen.getByText('There are no commits over main yet.')).toBeTruthy()
    cleanup()

    range = { ...range, commits: [commit('One')], total: 1 }
    hydra.prCreate.mockRejectedValue(new Error('The branch was pushed to origin, but the pull request was not created: nope'))
    await mount()
    await click(button('Push and create'))
    expect(screen.getByRole('alert').textContent).toContain('was pushed to origin')
    expect(button('Push and create').disabled).toBe(false)
  })

  it('shows no form when GitHub could not be asked', async () => {
    hydra.getPrStatus.mockRejectedValue(new Error('gh is not signed in to GitHub. Run `gh auth login`'))
    await mount()
    expect(screen.getByRole('alert').textContent).toContain('gh auth login')
    expect(screen.queryByRole('button', { name: 'Push and create' })).toBeNull()
  })
})

describe('with a pull request', () => {
  it('shows the facts and checks, pushes and merges the commit that was shown', async () => {
    pr = openPr()
    range = { ...range, unpushed: 2, beyondHead: 2 }
    await mount()
    expect(screen.getByText('#7 Add login')).toBeTruthy()
    expect(screen.getByText('Approved')).toBeTruthy()
    expect(screen.getByText('CI / test')).toBeTruthy()
    await click(button('Push 2 commits'))
    expect(hydra.prPush).toHaveBeenCalledWith('/p', 'feat/login')

    expect((screen.getByLabelText('Merge method') as HTMLSelectElement).value).toBe('squash')
    await click(button('Merge'))
    const dialog = screen.getByRole('alertdialog')
    expect(dialog.textContent).toContain('Squash and merge')
    expect(dialog.textContent).toContain('2 local commits are not pushed')
    expect(hydra.prMerge).not.toHaveBeenCalled()
    await click(within(dialog).getByRole('button', { name: 'Merge' }))
    expect(hydra.prMerge).toHaveBeenCalledWith('/p', 7, 'squash', HEAD)
  })

  it('says why Merge is off', async () => {
    pr = openPr({ mergeStateStatus: 'BLOCKED' })
    await mount()
    expect(button('Merge').disabled).toBe(true)
    expect(screen.getByText(/Branch protection blocks it/)).toBeTruthy()
  })

  it('previews the message of a failed check and sends it only on Send', async () => {
    pr = openPr({ checks: [check('fail')] })
    await mount()
    await click(button('Send CI / test to bob'))
    expect(hydra.getPrCheckLog).toHaveBeenCalledWith('/p', 'https://github.com/o/r/actions/runs/1/job/2')
    const dialog = screen.getByRole('alertdialog')
    expect(dialog.textContent).toContain('##[error]boom')
    expect(send).not.toHaveBeenCalled()
    await click(within(dialog).getByRole('button', { name: 'Send' }))
    expect(send).toHaveBeenCalledWith('a1', expect.stringContaining('Find the cause and fix it.'))
    expect(screen.getByText('Sent to bob')).toBeTruthy()
  })

  it('does not type into an agent that is not ready', async () => {
    pr = openPr({ checks: [check('fail')] })
    await mount({ ...agent, status: 'idle' })
    expect(button('Send CI / test to bob').disabled).toBe(true)
    expect(screen.getByText(/bob is not running/)).toBeTruthy()
    cleanup()

    // A permission question that opened after the preview.
    await mount()
    await click(button('Send CI / test to bob'))
    waiting = true
    await click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Send' }))
    expect(send).not.toHaveBeenCalled()
    expect(screen.getByText(/waiting on a permission question/)).toBeTruthy()
  })

  it('offers a new one after a merge only when there are new commits', async () => {
    pr = openPr({ state: 'MERGED' })
    range = { ...range, beyondHead: 0 }
    await mount()
    expect(screen.getByText('Merged')).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Push and create' })).toBeNull()
    expect(screen.queryByRole('button', { name: 'Merge' })).toBeNull()
    cleanup()
    range = { ...range, beyondHead: 1 }
    await mount()
    expect(button('Push and create')).toBeTruthy()
  })
})

describe('polling', () => {
  const tick = async (ms: number) => {
    await act(async () => {
      await vi.advanceTimersByTimeAsync(ms)
    })
  }

  it('runs while checks are pending, pauses when hidden and stops when they finish', async () => {
    vi.useFakeTimers()
    const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(false)
    pr = openPr({ checks: [check('pending')] })
    await mount()
    expect(hydra.getPrStatus).toHaveBeenCalledTimes(1)
    await tick(POLL_MS)
    expect(hydra.getPrStatus).toHaveBeenCalledTimes(2)

    hidden.mockReturnValue(true)
    await tick(POLL_MS)
    expect(hydra.getPrStatus).toHaveBeenCalledTimes(2)

    hidden.mockReturnValue(false)
    pr = openPr()
    await tick(POLL_MS)
    expect(hydra.getPrStatus).toHaveBeenCalledTimes(3)
    await tick(POLL_MS * 3)
    expect(hydra.getPrStatus).toHaveBeenCalledTimes(3)
    expect(hydra.getPrRepo).toHaveBeenCalledTimes(1)
    hidden.mockRestore()
  })

  it('stops when the tab is closed', async () => {
    vi.useFakeTimers()
    pr = openPr({ mergeable: 'UNKNOWN' })
    await mount()
    cleanup()
    await tick(POLL_MS * 2)
    expect(hydra.getPrStatus).toHaveBeenCalledTimes(1)
  })
})
