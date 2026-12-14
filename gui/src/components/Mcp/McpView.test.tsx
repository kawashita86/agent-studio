// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createMcpMock } from '../../bridge/mcpMock'
import { McpView } from './McpView'
import { draftFromForm, parsePairs, splitArgs } from './AddMcpServerDialog'

const PROJECT = '/home/you/code/agent-studio'

describe('McpView', () => {
  let mock: ReturnType<typeof createMcpMock>

  beforeEach(() => {
    mock = createMcpMock()
    window.hydra = {
      ...window.hydra,
      ...mock,
      mcpInventory: vi.fn(async (dir?: string) => mock.mcpInventory(dir)),
      mcpCheckHealth: vi.fn(async (dir?: string) => mock.mcpCheckHealth(dir)),
      mcpTestServer: vi.fn(async (req) => mock.mcpTestServer(req)),
      mcpParseSnippet: vi.fn(async (text: string) => mock.mcpParseSnippet(text)),
      mcpPlan: vi.fn(async (op) => mock.mcpPlan(op)),
      mcpApply: vi.fn(async (op) => mock.mcpApply(op)),
      mcpUndo: vi.fn(async () => mock.mcpUndo()),
      mcpLogin: vi.fn(async (id: string) => mock.mcpLogin(id)),
      getMcpServerStatus: vi.fn().mockResolvedValue({ running: true, port: 47213, error: null, managerWorkspace: null })
    } as typeof window.hydra
  })

  afterEach(() => cleanup())

  const renderView = () => render(<McpView projects={[{ dir: PROJECT, name: 'agent-studio' }]} initialProject={PROJECT} />)

  it('lists servers per CLI with health, checked when the view opens', async () => {
    renderView()
    await waitFor(() => expect(screen.getAllByText('Failed').length).toBeGreaterThan(0))
    expect(window.hydra.mcpCheckHealth).toHaveBeenCalledWith(PROJECT, false)
    expect(screen.getByText('This project · agent-studio')).toBeTruthy()
    expect(screen.getByRole('button', { name: /^tokensave/ })).toBeTruthy()
    expect(screen.getByText('Needs sign-in')).toBeTruthy()
    expect(screen.getByText(/servers exist only in Claude Code/)).toBeTruthy()
    expect(screen.getByText(/127\.0\.0\.1:47213/)).toBeTruthy()
  })

  it('filters by status and text', async () => {
    renderView()
    await screen.findByRole('button', { name: /^headroom/ })
    fireEvent.click(screen.getByRole('button', { name: /^Failed/ }))
    expect(screen.queryByRole('button', { name: /^tokensave/ })).toBeNull()
    expect(screen.getByRole('button', { name: /^headroom/ })).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: /^All/ }))
    fireEvent.change(screen.getByLabelText('Search servers'), { target: { value: 'merge_pull' } })
    await waitFor(() => expect(screen.queryByRole('button', { name: /^headroom/ })).toBeNull())
    expect(screen.getByRole('button', { name: /^github/ })).toBeTruthy()
  })

  it('turns a server off from the drawer and offers undo', async () => {
    renderView()
    fireEvent.click(await screen.findByRole('button', { name: /^headroom/ }))
    const drawer = await screen.findByRole('dialog', { name: 'MCP server headroom' })
    fireEvent.click(within(drawer).getByRole('button', { name: 'Turn off' }))
    await waitFor(() => expect(window.hydra.mcpApply).toHaveBeenCalled())
    expect(vi.mocked(window.hydra.mcpApply).mock.calls[0][0]).toMatchObject({ kind: 'set_enabled', enabled: false })
    fireEvent.click(await screen.findByRole('button', { name: 'Undo' }))
    await waitFor(() => expect(window.hydra.mcpUndo).toHaveBeenCalledWith('mock-change'))
  })

  it('removes only after a confirmation', async () => {
    renderView()
    fireEvent.click(await screen.findByRole('button', { name: /^headroom/ }))
    const drawer = await screen.findByRole('dialog', { name: 'MCP server headroom' })
    fireEvent.click(within(drawer).getByRole('button', { name: 'Remove' }))
    expect(window.hydra.mcpApply).not.toHaveBeenCalled()
    fireEvent.click(within(drawer).getAllByRole('button', { name: 'Remove' })[0])
    await waitFor(() => expect(vi.mocked(window.hydra.mcpApply).mock.calls[0][0]).toMatchObject({ kind: 'remove' }))
  })

  it('adds a pasted server after showing what will change', async () => {
    renderView()
    fireEvent.click(await screen.findByRole('button', { name: '+ Add server' }))
    const dialog = await screen.findByRole('dialog', { name: 'Add MCP server' })
    fireEvent.change(within(dialog).getByPlaceholderText(/claude mcp add/), {
      target: { value: 'claude mcp add --transport http sentry https://mcp.sentry.dev/mcp' }
    })
    await within(dialog).findByText(/Recognised an HTTP server “sentry”/)
    await waitFor(() => expect(window.hydra.mcpPlan).toHaveBeenCalled())
    const add = await within(dialog).findByRole('button', { name: /^Add to/ })
    await waitFor(() => expect((add as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(add)
    await waitFor(() => expect(window.hydra.mcpApply).toHaveBeenCalled())
    const op = vi.mocked(window.hydra.mcpApply).mock.calls[0][0]
    expect(op).toMatchObject({ kind: 'add', draft: { name: 'sentry', spec: { transport: 'http', url: 'https://mcp.sentry.dev/mcp' } } })
  })

  it('copies a server to a CLI that does not have it', async () => {
    renderView()
    await screen.findByRole('button', { name: /^headroom/ })
    fireEvent.click(screen.getByRole('button', { name: 'Add headroom to Codex' }))
    const dialog = await screen.findByRole('dialog', { name: 'Copy headroom' })
    const copy = await within(dialog).findByRole('button', { name: 'Copy to 1 CLI' })
    await waitFor(() => expect((copy as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(copy)
    await waitFor(() => expect(window.hydra.mcpApply).toHaveBeenCalled())
    expect(vi.mocked(window.hydra.mcpApply).mock.calls[0][0]).toMatchObject({
      kind: 'copy_to',
      targets: [{ provider: 'codex', scope: 'user', configDir: '' }]
    })
  })
})

describe('add dialog form parsing', () => {
  it('splits arguments with quotes and reads key/value lines', () => {
    expect(splitArgs('-y "@scope/pkg name" --flag=1')).toEqual(['-y', '@scope/pkg name', '--flag=1'])
    expect(parsePairs('A=1\nnot a pair\nB = two=2', '=')).toEqual({ A: '1', B: 'two=2' })
    expect(parsePairs('Authorization: Bearer ${T}', ':')).toEqual({ Authorization: 'Bearer ${T}' })
  })

  it('builds a draft for the chosen transport only', () => {
    const d = draftFromForm({ name: ' gh ', transport: 'http', command: 'x', args: 'a', env: 'A=1', cwd: '', url: 'https://x/mcp', headers: 'X-A: b', bearer: 'TOKEN' })
    expect(d).toEqual({
      name: 'gh',
      spec: { transport: 'http', command: '', args: [], env: {}, cwd: '', url: 'https://x/mcp', headers: { 'X-A': 'b' }, bearerTokenEnvVar: 'TOKEN' }
    })
  })
})
