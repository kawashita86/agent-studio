// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { OverviewSession } from '@shared/overview/types'
import { LAYOUT_STORAGE_KEY, migrateStoredBoardSegment, SessionsCard } from './SessionsCard'

const NOW = 100_000_000

function s(id: string, status: OverviewSession['status'], extra: Partial<OverviewSession> = {}): OverviewSession {
  return {
    agentId: id,
    name: `agent-${id}`,
    provider: 'claude',
    model: 'sonnet',
    projectDir: `/work/${id}`,
    worktreeBranch: null,
    status,
    statusSince: NOW - 60_000,
    stale: false,
    pid: null,
    startedAt: 0,
    lastOutputAt: 0,
    ...extra
  } as OverviewSession
}

function renderCard(sessions: OverviewSession[], props: { onOpen?: () => void; onJump?: () => void } = {}) {
  return render(
    <SessionsCard
      sessions={sessions}
      now={NOW}
      showProvider={false}
      selectedId={null}
      onOpenDetails={props.onOpen ?? vi.fn()}
      onJumpToAgent={props.onJump ?? vi.fn()}
    />
  )
}

describe('changes in the rows', () => {
  const openExternal = vi.fn().mockResolvedValue(true)
  beforeEach(() => {
    window.localStorage.clear()
    openExternal.mockClear()
    window.hydra = { ...window.hydra, openExternal }
  })
  afterEach(cleanup)

  const changes = { added: 142, removed: 37, files: 6, untracked: 1, ahead: 2 }

  it('shows the diff, unpushed commits and a PR pill, in a Ready for review group', () => {
    renderCard([
      s('a', 'idle', {
        changes: { ...changes, pr: { number: 31, state: 'open', url: 'https://github.com/o/r/pull/31' } }
      }),
      s('b', 'working')
    ])
    expect(screen.getAllByRole('heading', { level: 4 }).map((h) => h.textContent)).toEqual([
      'Ready for review1',
      'Working1'
    ])
    const group = screen.getByRole('region', { name: 'Ready for review' })
    expect(within(group).getByText('+142')).toBeTruthy()
    expect(within(group).getByText('\u221237')).toBeTruthy()
    expect(within(group).getByText(/6 files/)).toBeTruthy()
    expect(within(group).getByTitle('2 commits not pushed').textContent).toBe('\u21912')
    fireEvent.click(within(group).getByRole('button', { name: 'Open PR #31 open in the browser' }))
    expect(openExternal).toHaveBeenCalledWith('https://github.com/o/r/pull/31')
  })

  it('says the checks of the pull request in words, not only by colour', () => {
    renderCard([s('a', 'idle', { changes: { ...changes, pr: { number: 31, state: 'open', url: 'https://x/31', checks: 'failed' } } })])
    const pill = screen.getByRole('button', { name: 'Open PR #31 open, checks failed in the browser' })
    expect(pill.textContent).toBe('PR #31 open \u2717')
    expect(pill.title).toContain('checks failed')
  })

  it('shows nothing when changes are absent or all zero, and singular wording for one', () => {
    const { container } = renderCard([
      s('a', 'working'),
      s('b', 'working', { changes: { added: 0, removed: 0, files: 0, untracked: 0, ahead: 0 } })
    ])
    expect(container.querySelector('[data-testid="changes"]')).toBeNull()
    expect(screen.queryByRole('button', { name: /Open PR/ })).toBeNull()
    cleanup()
    renderCard([s('c', 'working', { changes: { added: 1, removed: 0, files: 1, untracked: 0, ahead: 1 } })])
    expect(screen.getByText(/1 file$/)).toBeTruthy()
    expect(screen.getByTitle('1 commit not pushed')).toBeTruthy()
  })

  it('does not open a PR link that is not a web URL', () => {
    const pr = { number: 2, state: 'draft' as const, url: 'file:///etc/passwd' }
    renderCard([s('a', 'working', { changes: { ...changes, pr } })])
    fireEvent.click(screen.getByRole('button', { name: 'Open PR #2 draft in the browser' }))
    expect(openExternal).not.toHaveBeenCalled()
  })

  it('shows the diff and the PR pill on a row', () => {
    const pr = { number: 9, state: 'merged' as const, url: 'https://x/9' }
    renderCard([s('a', 'idle', { changes: { ...changes, pr } })])
    expect(screen.getByText('+142')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Open PR #9 merged in the browser' })).toBeTruthy()
  })
})

describe('SessionsCard', () => {
  beforeEach(() => window.localStorage.clear())
  afterEach(cleanup)

  it('lists groups in order without the needs-you sessions and counts all in the title', () => {
    renderCard([s('a', 'finished'), s('b', 'working'), s('c', 'needs-you'), s('d', 'idle', { stale: true })])
    expect(screen.getByRole('region', { name: 'Sessions' }).textContent).toContain('4')
    const headings = screen.getAllByRole('heading', { level: 4 }).map((h) => h.textContent)
    expect(headings).toEqual(['Working1', 'Idle1', 'Finished / Failed1'])
    expect(screen.queryByText('agent-c')).toBeNull()
    expect(screen.getByText('Idle (stale)')).toBeTruthy()
  })

  it('shows folder, branch, the commit when detached, and quiet for', () => {
    renderCard([
      s('a', 'working', { branch: 'feat/x', quietForMs: 700_000, lastOutputAt: NOW - 720_000 }),
      s('b', 'idle', { commit: 'abc1234' })
    ])
    expect(screen.getByText('feat/x')).toBeTruthy()
    expect(screen.getByText('abc1234')).toBeTruthy()
    expect(screen.getByText('quiet for 12m')).toBeTruthy()
  })

  it('switches layout and remembers it', () => {
    renderCard([s('a', 'working', { repoName: 'shop' }), s('b', 'idle', { repoName: 'shop' }), s('c', 'idle')])
    fireEvent.click(screen.getByRole('button', { name: 'Repos' }))
    const headings = screen.getAllByRole('heading', { level: 4 }).map((h) => h.textContent)
    expect(headings).toEqual(['shop2', 'No repository1'])
    expect(window.localStorage.getItem(LAYOUT_STORAGE_KEY)).toBe('repos')

    cleanup()
    renderCard([s('a', 'working')])
    expect(screen.getByRole('button', { name: 'Repos' }).getAttribute('aria-pressed')).toBe('true')
  })

  it('has only the Status and Repos segments (the Board layout of the Overview replaced the Board one)', () => {
    renderCard([s('a', 'working')])
    const group = screen.getByRole('group', { name: 'Sessions layout' })
    expect(within(group).getAllByRole('button').map((b) => b.textContent)).toEqual(['Status', 'Repos'])
  })

  it('falls back to Status for a stored board choice and migrates it once', () => {
    window.localStorage.setItem(LAYOUT_STORAGE_KEY, 'board')
    renderCard([s('a', 'working')])
    expect(screen.getByRole('button', { name: 'Status' }).getAttribute('aria-pressed')).toBe('true')
    expect(migrateStoredBoardSegment()).toBe(true)
    expect(window.localStorage.getItem(LAYOUT_STORAGE_KEY)).toBe('list')
    expect(migrateStoredBoardSegment()).toBe(false)
  })

  it('names the worktree folder in Repos only when it differs from the repository', () => {
    window.localStorage.setItem(LAYOUT_STORAGE_KEY, 'repos')
    renderCard([
      s('a', 'working', { repoName: 'a', projectDir: '/work/a' }),
      s('b', 'working', { repoName: 'a', projectDir: '/work/a-wt' })
    ])
    expect(screen.getAllByText('a-wt')).toHaveLength(1)
    // Only the group heading says "a": the folder of the main checkout is not repeated.
    expect(screen.getAllByText('a')).toHaveLength(1)
  })

  it('shows 10 finished rows, then "Show 2 more" expands and "Show less" collapses', () => {
    const many = Array.from({ length: 12 }, (_, i) => s(`f${i}`, 'finished', { statusSince: NOW - i * 1000 }))
    renderCard(many)
    const group = screen.getByRole('region', { name: 'Finished / Failed' })
    expect(within(group).getAllByRole('listitem')).toHaveLength(10)
    expect(within(group).getByRole('heading', { level: 4 }).textContent).toBe('Finished / Failed12')
    const more = within(group).getByRole('button', { name: 'Show 2 more' })
    expect(more.getAttribute('aria-expanded')).toBe('false')
    fireEvent.click(more)
    expect(within(group).getAllByRole('listitem')).toHaveLength(12)
    const less = within(group).getByRole('button', { name: 'Show less' })
    expect(less.getAttribute('aria-expanded')).toBe('true')
    fireEvent.click(less)
    expect(within(group).getAllByRole('listitem')).toHaveLength(10)
  })

  it('does not cap the Repos layout', () => {
    window.localStorage.setItem(LAYOUT_STORAGE_KEY, 'repos')
    renderCard(Array.from({ length: 12 }, (_, i) => s(`f${i}`, 'finished', { projectDir: '/work/same' })))
    expect(screen.queryByRole('button', { name: /Show/ })).toBeNull()
  })

  it('shows when ended rows ended instead of a running timer, and the exit code', () => {
    renderCard([
      s('a', 'failed', { endedAt: NOW - 3 * 3_600_000, statusSince: NOW - 3 * 3_600_000, exitCode: 1 }),
      s('b', 'not-running', { endedAt: NOW - 20 * 60_000, statusSince: NOW - 20 * 60_000 })
    ])
    expect(screen.getByText('ended 3h ago')).toBeTruthy()
    expect(screen.getByText('exit 1')).toBeTruthy()
    expect(screen.getByText('last active 20m ago')).toBeTruthy()
  })

  it('opens details on a row click but not when Jump is clicked', () => {
    const onOpen = vi.fn()
    const onJump = vi.fn()
    renderCard([s('a', 'working')], { onOpen, onJump })
    fireEvent.click(screen.getByRole('button', { name: 'Jump to agent-a' }))
    expect(onJump).toHaveBeenCalledWith('a')
    expect(onOpen).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole('button', { name: 'Details of agent-a' }))
    expect(onOpen).toHaveBeenCalledWith('a', expect.any(HTMLElement))
  })
})

describe('a usage limit in the rows', () => {
  beforeEach(() => window.localStorage.clear())
  afterEach(cleanup)

  it('says whether the CLI goes on by itself and when', () => {
    const at = (resetsAt: number | null, continuesByItself: boolean) => ({
      usageLimit: { resetsAt, continuesByItself }
    })
    renderCard([
      s('a', 'idle', at(NOW + 3_600_000, true)),
      s('b', 'idle', at(NOW + 3_600_000, false)),
      s('c', 'idle', at(null, false))
    ])
    expect(screen.getByText(/^At limit · continues /)).toBeTruthy()
    expect(screen.getByText(/^At limit · resets /)).toBeTruthy()
    expect(screen.getByText('At usage limit')).toBeTruthy()
  })
})
