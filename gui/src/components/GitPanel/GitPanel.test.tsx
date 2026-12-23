// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { GitPanel } from './GitPanel'

vi.mock('./PierreDiffViewer', () => ({ PierreDiffViewer: () => null }))
vi.mock('./MonacoDiffViewer', () => ({ MonacoDiffViewer: () => null }))

afterEach(cleanup)

const panel = (id: string) => (
  <GitPanel
    projectDir="/p"
    theme="dark"
    defaultProvider="claude"
    defaultModel="sonnet"
    onClose={() => {}}
    agent={{ id, name: id, status: 'running' }}
    session={undefined}
    onSendToAgent={async () => true}
  />
)

it('keeps a half-typed commit message when another agent is selected', async () => {
  window.hydra = {
    getGitStatus: async () => ({ branch: 'main', ahead: 0, behind: 0, modified: ['a.ts'], staged: [], untracked: [] }),
    getGitLog: async () => []
  } as never
  const view = render(panel('a1'))
  fireEvent.change(await screen.findByPlaceholderText('Commit message...'), { target: { value: 'fix: half' } })
  view.rerender(panel('a2'))
  expect((screen.getByPlaceholderText('Commit message...') as HTMLTextAreaElement).value).toBe('fix: half')
})
