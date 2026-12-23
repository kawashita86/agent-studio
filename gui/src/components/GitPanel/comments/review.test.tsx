// @vitest-environment jsdom
// The Changes tab from a comment to the sent message. The diff library draws in a shadow root jsdom cannot use: it is
// replaced by a stand-in that renders the annotations and can report a picked line.
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import type { DiffLineAnnotation, SelectedLineRange } from '@pierre/diffs'
import type { ReactNode } from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ChangesTab } from '../ChangesTab'
import { resetReviews } from './store'

vi.mock('@pierre/diffs/react', () => ({
  MultiFileDiff: (props: {
    lineAnnotations?: DiffLineAnnotation[]
    renderAnnotation?: (a: DiffLineAnnotation) => ReactNode
    options: { onGutterUtilityClick?: (range: SelectedLineRange) => void }
  }) => (
    <div>
      <button onClick={() => props.options.onGutterUtilityClick?.({ start: 2, end: 2, side: 'additions' })}>plus on line 2</button>
      {props.lineAnnotations?.map((a) => (
        <div key={`${a.side}${a.lineNumber}`} data-testid={`${a.side}-${a.lineNumber}`}>
          {props.renderAnnotation?.(a)}
        </div>
      ))}
    </div>
  )
}))

let modified = 'one\ntwo\n'
let waiting = false
const agent = { id: 'a1', name: 'bob', status: 'running' as const }
const status = { branch: 'main', ahead: 0, behind: 0, modified: ['a.ts'], staged: [], untracked: [] }
const commits: never[] = []
const noop = () => {}
const refresh = async () => {}

function mount(onSend: (id: string, text: string) => Promise<boolean>, current = agent) {
  return render(
    <ChangesTab
      projectDir="/p"
      theme="dark"
      status={status}
      commits={commits}
      onRefresh={refresh}
      onExpandedChange={noop}
      agent={current}
      session={undefined}
      onSendToAgent={onSend}
      commitMsg=""
      onCommitMsgChange={noop}
    />
  )
}

async function openFile() {
  fireEvent.click(screen.getByRole('button', { name: /a\.ts/ }))
  await screen.findByText('plus on line 2')
}

async function comment(text: string) {
  fireEvent.click(screen.getByText('plus on line 2'))
  const box = screen.getByRole('textbox', { name: 'Comment on a.ts, line 2' })
  await waitFor(() => expect(document.activeElement).toBe(box))
  fireEvent.change(box, { target: { value: text } })
  fireEvent.keyDown(box, { key: 'Enter', ctrlKey: true })
}

beforeEach(() => {
  resetReviews()
  modified = 'one\ntwo\n'
  waiting = false
  window.hydra = {
    gitFileContents: vi.fn(async () => ({ original: 'one\n', modified, language: 'typescript' })),
    listAgents: vi.fn(async () => [agent]),
    getOverview: vi.fn(async () => ({
      sessions: waiting ? [{ agentId: 'a1', status: 'needs-you', waitingReason: 'permission' }] : []
    }))
  } as unknown as typeof window.hydra
})
afterEach(cleanup)

describe('diff comments', () => {
  it('sends the comments and clears them', async () => {
    const onSend = vi.fn(async () => true)
    mount(onSend)
    await openFile()
    await comment('Rename it')
    expect(within(screen.getByTestId('additions-2')).getByText('Rename it')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Send to bob' }))
    await screen.findByText('Sent 1 comment to bob')
    expect(onSend).toHaveBeenCalledWith('a1', expect.stringContaining('a.ts:2\n> two\n\nComment: Rename it'))
    expect(screen.queryByText('Rename it')).toBeNull()
  })

  it('keeps them when the send fails or a permission dialog opened meanwhile', async () => {
    const onSend = vi.fn(async () => false)
    mount(onSend)
    await openFile()
    await comment('Keep me')
    fireEvent.click(screen.getByRole('button', { name: 'Send to bob' }))
    await screen.findByText(/could not be sent/)
    waiting = true
    fireEvent.click(screen.getByRole('button', { name: 'Send to bob' }))
    await screen.findByText(/permission question/)
    expect(onSend).toHaveBeenCalledTimes(1)
    expect(screen.getByText('Keep me')).toBeTruthy()
  })

  it('does not send to a stopped agent', async () => {
    mount(vi.fn(async () => true), { ...agent, status: 'idle' as never })
    await openFile()
    await comment('x')
    expect((screen.getByRole('button', { name: 'Send to bob' }) as HTMLButtonElement).disabled).toBe(true)
    expect(screen.getByText(/bob is not running/)).toBeTruthy()
  })

  it('marks a comment whose code changed, stops once, then sends it as outdated', async () => {
    const onSend = vi.fn(async () => true)
    mount(onSend)
    await openFile()
    await comment('About two')
    modified = 'one\nTWO\n'
    fireEvent.click(screen.getByRole('button', { name: 'Send to bob' }))
    await screen.findByText(/Check them, then send again/)
    expect(onSend).not.toHaveBeenCalled()
    expect(screen.getByText('The code changed since this comment')).toBeTruthy()
    expect(screen.queryByTestId('additions-2')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Send to bob' }))
    await screen.findByText('Sent 1 comment to bob')
    expect(onSend).toHaveBeenCalledWith('a1', expect.stringContaining('(the code changed since this comment'))
  })

  it('keeps drafts across a remount, adds by line number, and Esc cancels', async () => {
    const first = mount(vi.fn(async () => true))
    await openFile()
    fireEvent.click(screen.getByRole('button', { name: 'Add comment' }))
    fireEvent.change(screen.getByRole('textbox', { name: 'Line or range' }), { target: { value: '1-2' } })
    fireEvent.click(screen.getByRole('button', { name: 'Comment' }))
    fireEvent.change(screen.getByRole('textbox', { name: 'Comment on a.ts, lines 1-2' }), { target: { value: 'half' } })
    first.unmount()

    mount(vi.fn(async () => true))
    await openFile()
    const box = screen.getByRole('textbox', { name: 'Comment on a.ts, lines 1-2' }) as HTMLTextAreaElement
    expect(box.value).toBe('half')
    const outside = vi.fn()
    window.addEventListener('keydown', outside)
    fireEvent.keyDown(box, { key: 'Escape' })
    window.removeEventListener('keydown', outside)
    expect(outside).not.toHaveBeenCalled()
    expect(screen.queryByRole('textbox', { name: 'Comment on a.ts, lines 1-2' })).toBeNull()
  })

  it('asks before discarding', async () => {
    mount(vi.fn(async () => true))
    await openFile()
    await comment('x')
    fireEvent.click(screen.getByRole('button', { name: 'Discard' }))
    const dialog = screen.getByRole('alertdialog')
    fireEvent.click(within(dialog).getByRole('button', { name: 'Discard' }))
    expect(screen.queryByRole('button', { name: 'Send to bob' })).toBeNull()
  })
})
