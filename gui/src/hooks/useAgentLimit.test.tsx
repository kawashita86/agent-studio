// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { AgentState, AppConfig, CreateAgentPayload } from '@shared/types'
import type { OverviewSession, OverviewSnapshot, OverviewStatus } from '@shared/overview/types'
import { toError } from '../bridge/protocol'
import { NewAgentDialog } from '../components/NewAgent/NewAgentDialog'
import { useAgentLimit } from './useAgentLimit'

const HOUR = 3_600_000
const refusal = () => toError({ message: 'Maximum concurrent agents (3) reached', code: 'max-agents' })

function agent(id: string, over: Partial<AgentState> = {}): AgentState {
  return { id, name: id, provider: 'claude', projectDir: `/work/${id}`, status: 'running', sessionId: `s-${id}`, ...over } as AgentState
}

function session(agentId: string, status: OverviewStatus, ago: number, over: Partial<OverviewSession> = {}): OverviewSession {
  return {
    agentId,
    name: agentId,
    provider: 'claude',
    projectDir: `/work/${agentId}`,
    status,
    statusSince: Date.now() - ago,
    lastOutputAt: Date.now() - ago,
    ...over
  } as OverviewSession
}

let agents: AgentState[]
let sessions: OverviewSession[]
const createAgent = vi.fn<(payload: CreateAgentPayload) => Promise<unknown>>()
const killAgent = vi.fn<(id: string) => Promise<unknown>>()
const updateConfig = vi.fn<(partial: Partial<AppConfig>) => Promise<unknown>>()
const onCreated = vi.fn()

function Harness({ maxAgents = 3 }: { maxAgents?: number }) {
  const limit = useAgentLimit({
    agents,
    snapshot: { sessions } as OverviewSnapshot,
    maxAgents,
    createAgent,
    killAgent,
    updateConfig
  })
  return (
    <>
      <NewAgentDialog
        defaultProvider="claude"
        defaultModel="sonnet"
        defaultProjectDir="/work/new"
        globalYolo={false}
        onSubmit={(payload) => limit.create(payload, onCreated)}
        onClose={() => undefined}
      />
      {limit.dialog}
    </>
  )
}

const nameInput = () => screen.getByPlaceholderText('Optional — auto-generated from prompt') as HTMLInputElement

async function submit(maxAgents?: number) {
  render(<Harness maxAgents={maxAgents} />)
  await act(async () => {})
  fireEvent.change(nameInput(), { target: { value: 'typed name' } })
  await act(async () => {
    fireEvent.submit(nameInput().closest('form')!)
  })
}

describe('agent limit', () => {
  afterEach(cleanup)

  beforeEach(() => {
    agents = [agent('old'), agent('recent'), agent('busy'), agent('asking'), agent('quiet', { provider: 'codex', sessionId: null }), agent('stopped', { status: 'idle' })]
    sessions = [
      session('recent', 'idle', 60_000),
      session('old', 'idle', 2 * HOUR),
      session('busy', 'working', 3 * HOUR),
      session('asking', 'needs-you', 3 * HOUR),
      session('quiet', 'idle', HOUR, { provider: 'codex' }),
      // A stale snapshot: the agent has been stopped meanwhile.
      session('stopped', 'idle', 5 * HOUR)
    ]
    createAgent.mockReset().mockRejectedValueOnce(refusal()).mockResolvedValue({})
    killAgent.mockReset().mockResolvedValue(true)
    updateConfig.mockReset().mockResolvedValue({})
    onCreated.mockReset()
    window.hydra = {
      ...window.hydra,
      listClaudeSessions: vi.fn().mockResolvedValue([]),
      listDirectories: vi.fn().mockResolvedValue([]),
      getMcpServerStatus: vi.fn().mockResolvedValue({ running: false, port: null, error: null, managerWorkspace: null }),
      listProviderModels: vi.fn().mockResolvedValue([]),
      listAgents: vi.fn().mockResolvedValue([])
    }
  })

  it('lists only idle running agents, longest idle first', async () => {
    await submit()
    expect(screen.getByRole('alertdialog').textContent).toContain('5 agents are running; the limit is 3.')
    const rows = screen.getAllByRole('radio').map((r) => r.closest('label')!.textContent)
    expect(rows).toHaveLength(3)
    expect(rows[0]).toContain('old')
    expect(rows[0]).toContain('idle for 2h 00m')
    expect(rows[1]).toContain('no output for 1h 00m')
    expect(rows[1]).toContain('No saved conversation yet')
    expect(rows[2]).toContain('recent')
    expect((screen.getByText('Stop it and create') as HTMLButtonElement).disabled).toBe(true)
    expect(killAgent).not.toHaveBeenCalled()
  })

  it('stops the chosen agent, waits for it, then retries the identical payload', async () => {
    const listAgents = vi.fn().mockResolvedValueOnce([agent('recent')]).mockResolvedValue([agent('recent', { status: 'idle' })])
    window.hydra = { ...window.hydra, listAgents }
    await submit()
    fireEvent.click(screen.getByRole('radio', { name: /recent/ }))
    fireEvent.click(screen.getByText('Stop it and create'))
    await waitFor(() => expect(onCreated).toHaveBeenCalledTimes(1))
    expect(killAgent.mock.calls).toEqual([['recent']])
    expect(listAgents).toHaveBeenCalledTimes(2)
    expect(createAgent).toHaveBeenCalledTimes(2)
    expect(createAgent.mock.calls[1][0]).toBe(createAgent.mock.calls[0][0])
    expect(createAgent.mock.calls[1][0].name).toBe('typed name')
    expect(screen.queryByRole('alertdialog')).toBeNull()
  })

  it('raises the limit above the running agents (5 here, limit 3) and retries', async () => {
    await submit()
    fireEvent.click(screen.getByText('Raise limit to 6 and create'))
    await waitFor(() => expect(onCreated).toHaveBeenCalled())
    expect(updateConfig).toHaveBeenCalledWith({ maxAgents: 6 })
    expect(createAgent.mock.calls[1][0]).toBe(createAgent.mock.calls[0][0])
    expect(killAgent).not.toHaveBeenCalled()
  })

  it('raises by one when no more than the limit are running', async () => {
    await submit(8)
    fireEvent.click(screen.getByText('Raise limit to 9 and create'))
    await waitFor(() => expect(updateConfig).toHaveBeenCalledWith({ maxAgents: 9 }))
  })

  it('shows the error when the retry fails', async () => {
    createAgent.mockReset().mockRejectedValueOnce(refusal()).mockRejectedValue(new Error('could not create the worktree'))
    await submit()
    fireEvent.click(screen.getByText('Raise limit to 6 and create'))
    expect(await screen.findByText('could not create the worktree')).toBeTruthy()
    expect(onCreated).not.toHaveBeenCalled()
  })

  it('offers only raising or cancelling when nothing is idle, and no raise at the hard limit', async () => {
    sessions = [session('busy', 'working', HOUR)]
    await submit(30)
    expect(screen.getByText('No agent is idle right now.')).toBeTruthy()
    expect(screen.queryByText('Stop it and create')).toBeNull()
    expect(screen.queryByText(/Raise limit/)).toBeNull()
  })

  it('cancel (button or Escape) returns to the form with the typed input', async () => {
    await submit()
    fireEvent.click(screen.getByText('Cancel', { selector: '[role="alertdialog"] button' }))
    expect(screen.queryByRole('alertdialog')).toBeNull()
    expect(nameInput().value).toBe('typed name')

    createAgent.mockRejectedValueOnce(refusal())
    await act(async () => {
      fireEvent.submit(nameInput().closest('form')!)
    })
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(screen.queryByRole('alertdialog')).toBeNull()
    expect(onCreated).not.toHaveBeenCalled()
  })

  it('shows an old daemon refusal (no code) as a normal error', async () => {
    createAgent.mockReset().mockRejectedValue(toError('Maximum concurrent agents (8) reached'))
    await submit()
    expect(screen.queryByRole('alertdialog')).toBeNull()
    expect(screen.getByRole('alert').textContent).toBe('Maximum concurrent agents (8) reached')
    expect(nameInput().value).toBe('typed name')
  })
})
