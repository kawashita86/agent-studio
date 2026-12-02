// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from 'vitest'
import type { OverviewSession, OverviewSnapshot } from '@shared/overview/types'
import { computeCounts } from '@shared/overview/status'
import { summaryOf, usageState } from '../Usage/fixtures'
import { OverviewView } from './OverviewView'
import type { OverviewLayout } from './layout'

const HINT_KEY = 'agentStudio.overview.layoutHintDismissed'

function session(id: string, status: OverviewSession['status'] = 'working', extra: Partial<OverviewSession> = {}): OverviewSession {
  return {
    agentId: id,
    name: `agent-${id}`,
    provider: 'claude',
    model: 'sonnet',
    projectDir: '/work/alpha',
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

function mockSnapshot(sessions: OverviewSession[]) {
  const snapshot: OverviewSnapshot = { at: Date.now(), sessions, counts: computeCounts(sessions, Date.now()) }
  window.hydra = {
    ...window.hydra,
    getOverview: vi.fn().mockResolvedValue(snapshot),
    onOverviewSnapshot: vi.fn().mockReturnValue(() => undefined),
    getUsageSummary: vi.fn(async (period: Parameters<typeof summaryOf>[0]) => summaryOf(period)),
    setUsageVisible: vi.fn(async () => {})
  }
}

const SESSIONS = [
  session('w1', 'working'),
  session('w2', 'working'),
  session('n1', 'needs-you'),
  session('i1', 'idle'),
  session('f1', 'finished'),
  session('r1', 'idle', { changes: { added: 3, removed: 1, files: 2, untracked: 0 } })
]

let widthSpy: MockInstance | undefined

function setWidth(width: number) {
  widthSpy?.mockRestore()
  widthSpy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
    width,
    height: 800,
    top: 0,
    left: 0,
    right: width,
    bottom: 800,
    x: 0,
    y: 0,
    toJSON: () => ({})
  })
}

async function renderOverview(layout: OverviewLayout, props: Partial<Parameters<typeof OverviewView>[0]> = {}) {
  const view = render(<OverviewView layout={layout} {...props} />)
  await screen.findByLabelText('Project filter')
  return view
}

const root = () => document.querySelector<HTMLElement>('[data-layout]')!

describe('Overview layouts', () => {
  beforeEach(() => {
    window.localStorage.clear()
    mockSnapshot(SESSIONS)
    setWidth(1400)
  })
  afterEach(() => {
    cleanup()
    widthSpy?.mockRestore()
    widthSpy = undefined
  })

  describe('Inbox', () => {
    it('is the default: status strip, Needs you, Sessions, Activity in one column', async () => {
      await renderOverview('inbox')
      expect(root().dataset.layout).toBe('inbox')
      expect(screen.getByRole('group', { name: 'Agent status' })).toBeTruthy()
      expect(screen.getByRole('region', { name: 'Needs you' })).toBeTruthy()
      expect(screen.getByRole('region', { name: 'Sessions' })).toBeTruthy()
      expect(screen.getByRole('region', { name: 'Activity' })).toBeTruthy()
      expect(screen.queryByRole('complementary', { name: 'At a glance' })).toBeNull()
      expect(screen.queryByRole('group', { name: 'Agent lanes' })).toBeNull()
    })

    it('treats an unknown layout like Inbox', async () => {
      await renderOverview('kanban' as OverviewLayout)
      expect(screen.getByRole('group', { name: 'Agent status' })).toBeTruthy()
    })
  })

  describe('Cockpit', () => {
    it('has Needs you and Sessions on the left and the glance rail on the right', async () => {
      await renderOverview('cockpit')
      expect(root().dataset.layout).toBe('cockpit')
      const rail = screen.getByRole('complementary', { name: 'At a glance' })
      expect(within(rail).getByRole('region', { name: /Last hour of events|Since you were away/ })).toBeTruthy()
      expect(within(rail).getByRole('region', { name: 'Activity' })).toBeTruthy()
      expect(within(rail).getByRole('region', { name: 'Latest' })).toBeTruthy()
      expect(within(rail).queryByRole('region', { name: 'Needs you' })).toBeNull()
      expect(screen.getByRole('region', { name: 'Needs you' })).toBeTruthy()
      expect(screen.getByRole('group', { name: 'Agent status' })).toBeTruthy()
    })

    it('has only the Status and Repos segments in Sessions', async () => {
      await renderOverview('cockpit')
      const group = screen.getByRole('group', { name: 'Sessions layout' })
      expect(within(group).getAllByRole('button').map((b) => b.textContent)).toEqual(['Status', 'Repos'])
    })

    it('moves the limits into a rail card with a Usage report link', async () => {
      const onOpenUsageReport = vi.fn()
      await renderOverview('cockpit', { usage: usageState(), onOpenUsageReport })
      const limits = await screen.findByRole('region', { name: 'Limits' })
      expect(within(limits).getAllByRole('progressbar').length).toBeGreaterThan(1)
      fireEvent.click(within(limits).getByRole('button', { name: /Usage report/ }))
      expect(onOpenUsageReport).toHaveBeenCalledTimes(1)
      // Not repeated in the header.
      expect(screen.getAllByRole('group', { name: 'Usage and limits' })).toHaveLength(1)
    })

    it('shows the latest events and opens the full log from "All events"', async () => {
      await renderOverview('cockpit')
      const latest = screen.getByRole('region', { name: 'Latest' })
      const toggle = within(latest).getByRole('button', { name: /All events/ })
      expect(toggle.getAttribute('aria-expanded')).toBe('false')
      fireEvent.click(toggle)
      expect(within(latest).getByRole('button', { name: /Latest only/ }).getAttribute('aria-expanded')).toBe('true')
      fireEvent.click(within(latest).getByRole('button', { name: /Latest only/ }))
      expect(within(latest).getByRole('button', { name: /All events/ })).toBeTruthy()
    })

    it('renders Inbox below 1100px without changing the saved choice', async () => {
      setWidth(1099)
      const onLayoutChange = vi.fn()
      await renderOverview('cockpit', { onLayoutChange })
      expect(root().dataset.layout).toBe('inbox')
      expect(screen.queryByRole('complementary', { name: 'At a glance' })).toBeNull()
      expect(screen.getByRole('group', { name: 'Overview layout' })).toBeTruthy()
      // The switch still shows the saved choice.
      expect(screen.getByRole('button', { name: 'Cockpit layout' }).getAttribute('aria-pressed')).toBe('true')
      expect(onLayoutChange).not.toHaveBeenCalled()
    })

    it('follows the width when the window is resized', async () => {
      let notify: ((entries: unknown[]) => void) | undefined
      class FakeObserver {
        constructor(cb: (entries: unknown[]) => void) {
          notify = cb
        }
        observe() {}
        disconnect() {}
      }
      vi.stubGlobal('ResizeObserver', FakeObserver)
      try {
        await renderOverview('cockpit')
        expect(root().dataset.layout).toBe('cockpit')
        act(() => notify?.([{ contentRect: { width: 900 } }]))
        expect(root().dataset.layout).toBe('inbox')
        act(() => notify?.([{ contentRect: { width: 1300 } }]))
        expect(root().dataset.layout).toBe('cockpit')
      } finally {
        vi.unstubAllGlobals()
      }
    })
  })

  describe('Board', () => {
    const lane = (name: string) => screen.getByRole('region', { name })

    it('has the five lanes with counts instead of the status strip', async () => {
      await renderOverview('board')
      expect(root().dataset.layout).toBe('board')
      expect(screen.queryByRole('group', { name: 'Agent status' })).toBeNull()
      const board = screen.getByRole('group', { name: 'Agent lanes' })
      expect(within(board).getAllByRole('region').map((r) => r.getAttribute('aria-label'))).toEqual([
        'Needs you',
        'Working',
        'Ready for review',
        'Idle',
        'Done / failed'
      ])
      expect(within(lane('Working')).getByRole('button', { name: /Working\s*2/ })).toBeTruthy()
      expect(within(lane('Needs you')).getByText('agent-n1')).toBeTruthy()
      expect(within(lane('Ready for review')).getByText('agent-r1')).toBeTruthy()
      expect(within(lane('Idle')).getByText('agent-i1')).toBeTruthy()
      expect(within(lane('Idle')).queryByText('agent-r1')).toBeNull()
      expect(within(lane('Done / failed')).getByText('agent-f1')).toBeTruthy()
      expect(screen.getByRole('region', { name: 'Activity' })).toBeTruthy()
    })

    it('keeps Jump on the Needs you lane and on the cards', async () => {
      const onJumpToAgent = vi.fn()
      await renderOverview('board', { onJumpToAgent })
      fireEvent.click(within(lane('Needs you')).getByRole('button', { name: 'Jump to agent-n1' }))
      fireEvent.click(within(lane('Working')).getByRole('button', { name: 'Jump to agent-w1' }))
      expect(onJumpToAgent.mock.calls).toEqual([['n1'], ['w1']])
    })

    it('narrows the board to a lane from its header and shows all lanes again', async () => {
      await renderOverview('board')
      const header = within(lane('Working')).getByRole('button', { name: /Working\s*2/ })
      expect(header.getAttribute('aria-pressed')).toBe('false')
      fireEvent.click(header)
      const board = screen.getByRole('group', { name: 'Agent lanes' })
      expect(within(board).getAllByRole('region').map((r) => r.getAttribute('aria-label'))).toEqual(['Working'])
      fireEvent.click(screen.getByRole('button', { name: 'Clear filter: Working' }))
      expect(within(board).getAllByRole('region')).toHaveLength(5)
    })

    it('puts the count chart button on the lanes that have a history', async () => {
      await renderOverview('board')
      expect(within(lane('Needs you')).getByRole('button', { name: 'Needs you history' })).toBeTruthy()
      expect(within(lane('Idle')).getByRole('button', { name: 'Idle history' })).toBeTruthy()
      expect(within(lane('Ready for review')).queryByRole('button', { name: /history/ })).toBeNull()
      const trigger = within(lane('Working')).getByRole('button', { name: 'Working history' })
      fireEvent.click(trigger)
      expect(screen.getByRole('region', { name: 'Working history' })).toBeTruthy()
      expect(trigger.getAttribute('aria-expanded')).toBe('true')
    })

    it('moves focus between lanes with the arrow keys', async () => {
      await renderOverview('board')
      const workingHeader = within(lane('Working')).getByRole('button', { name: /Working\s*2/ })
      workingHeader.focus()
      fireEvent.keyDown(workingHeader, { key: 'ArrowLeft' })
      // Needs you: the roving item gets the focus.
      expect((document.activeElement as HTMLElement).dataset.agentItem).toBe('n1')
      fireEvent.keyDown(document.activeElement!, { key: 'ArrowRight' })
      expect(within(lane('Working')).getByRole('button', { name: 'Details of agent-w1' })).toBe(document.activeElement)
      fireEvent.keyDown(document.activeElement!, { key: 'ArrowRight' })
      expect(within(lane('Ready for review')).getByRole('button', { name: 'Details of agent-r1' })).toBe(document.activeElement)
      // Nothing beyond the last lane.
      const done = within(lane('Done / failed')).getByRole('button', { name: 'Details of agent-f1' })
      done.focus()
      fireEvent.keyDown(done, { key: 'ArrowRight' })
      expect(document.activeElement).toBe(done)
    })

    it('keeps J/K and D of the Needs you list', async () => {
      mockSnapshot([session('n1', 'needs-you', { statusSince: 1 }), session('n2', 'needs-you', { statusSince: 2 })])
      await renderOverview('board')
      const items = within(lane('Needs you')).getAllByRole('listitem')
      items[0].focus()
      fireEvent.keyDown(items[0], { key: 'j' })
      expect((document.activeElement as HTMLElement).dataset.agentItem).toBe('n2')
      fireEvent.keyDown(document.activeElement!, { key: 'd' })
      expect(await screen.findByRole('dialog', { name: /agent-n2/ })).toBeTruthy()
    })

    it('shows the tightest limit only and the digest as a chip that opens the card', async () => {
      await renderOverview('board', { usage: usageState() })
      expect(await screen.findAllByRole('progressbar')).toHaveLength(1)
      expect(screen.queryByText(/tokens today/)).toBeNull()
      expect(screen.queryByRole('region', { name: /Last hour of events|Since you were away/ })).toBeNull()
      const chip = screen.getByRole('button', { name: /(Since|Last hour).*finished.*failed/ })
      expect(chip.getAttribute('aria-expanded')).toBe('false')
      fireEvent.click(chip)
      expect(chip.getAttribute('aria-expanded')).toBe('true')
      expect(screen.getByRole('region', { name: /Last hour of events|Since you were away/ })).toBeTruthy()
      fireEvent.click(chip)
      expect(screen.queryByRole('region', { name: /Last hour of events|Since you were away/ })).toBeNull()
    })

    it('renders Inbox below 820px and scrolls the lanes sideways in between (columns have a minimum width)', async () => {
      setWidth(819)
      const onLayoutChange = vi.fn()
      await renderOverview('board', { onLayoutChange })
      expect(root().dataset.layout).toBe('inbox')
      expect(screen.queryByRole('group', { name: 'Agent lanes' })).toBeNull()
      expect(onLayoutChange).not.toHaveBeenCalled()
      cleanup()
      setWidth(900)
      await renderOverview('board')
      expect(root().dataset.layout).toBe('board')
    })
  })

  describe('switching', () => {
    it('reports the layout chosen in the header switch', async () => {
      const onLayoutChange = vi.fn()
      await renderOverview('inbox', { onLayoutChange, layoutShortcut: 'Ctrl+Shift+O' })
      const board = screen.getByRole('button', { name: 'Board layout' })
      expect(board.getAttribute('title')).toBe('Board layout · Ctrl+Shift+O')
      fireEvent.click(board)
      expect(onLayoutChange).toHaveBeenCalledWith('board')
    })

    it('keeps the project filter, status filter and details drawer across layouts', async () => {
      const { rerender } = await renderOverview('inbox')
      fireEvent.click(screen.getByRole('button', { name: /^\d+\s*Working/ }))
      fireEvent.click(screen.getAllByRole('button', { name: 'Details of agent-w1' })[0])
      expect(await screen.findByRole('dialog', { name: /agent-w1/ })).toBeTruthy()
      rerender(<OverviewView layout="cockpit" />)
      expect(screen.getByRole('dialog', { name: /agent-w1/ })).toBeTruthy()
      expect(screen.getByText(/Filtered: Working/)).toBeTruthy()
    })

    it('migrates a stored Board segment of the Sessions card once', async () => {
      window.localStorage.setItem('agentStudio.overview.sessionsLayout', 'board')
      const onLayoutChange = vi.fn()
      const { rerender } = await renderOverview('inbox', { onLayoutChange })
      expect(onLayoutChange).toHaveBeenCalledTimes(1)
      expect(onLayoutChange).toHaveBeenCalledWith('board')
      expect(window.localStorage.getItem('agentStudio.overview.sessionsLayout')).toBe('list')
      expect(screen.getByRole('button', { name: 'Status' }).getAttribute('aria-pressed')).toBe('true')
      rerender(<OverviewView layout="board" onLayoutChange={onLayoutChange} />)
      cleanup()
      await renderOverview('board', { onLayoutChange })
      expect(onLayoutChange).toHaveBeenCalledTimes(1)
    })
  })

  describe('hint', () => {
    it('"Try them" switches to Cockpit and pulses the switch', async () => {
      const onLayoutChange = vi.fn()
      await renderOverview('inbox', { onLayoutChange })
      fireEvent.click(within(screen.getByRole('note')).getByRole('button', { name: /Try them/ }))
      expect(onLayoutChange).toHaveBeenCalledWith('cockpit')
      expect(screen.getByRole('group', { name: 'Overview layout' }).className).toMatch(/pulse/)
    })

    it('shows once under the header and stays dismissed', async () => {
      await renderOverview('inbox')
      const hint = screen.getByRole('note')
      expect(hint.textContent).toContain('New: Cockpit and Board layouts.')
      fireEvent.click(screen.getByRole('button', { name: 'Dismiss the layouts hint' }))
      expect(screen.queryByRole('note')).toBeNull()
      expect(window.localStorage.getItem(HINT_KEY)).toBe('1')
      cleanup()
      await renderOverview('inbox')
      expect(screen.queryByRole('note')).toBeNull()
    })

    it('is not shown to someone who already uses another layout, and not later either', async () => {
      const { rerender } = await renderOverview('cockpit')
      expect(screen.queryByRole('note')).toBeNull()
      expect(window.localStorage.getItem(HINT_KEY)).toBe('1')
      rerender(<OverviewView layout="inbox" />)
      expect(screen.queryByRole('note')).toBeNull()
    })

    it('still renders when storage throws', async () => {
      const get = vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
        throw new Error('blocked')
      })
      const set = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
        throw new Error('blocked')
      })
      try {
        await renderOverview('inbox')
        fireEvent.click(screen.getByRole('button', { name: 'Dismiss the layouts hint' }))
        expect(screen.queryByRole('note')).toBeNull()
      } finally {
        get.mockRestore()
        set.mockRestore()
      }
    })
  })
})
