// Agent creation with a way out of the `maxAgents` refusal: every creation of the UI goes through `create`, and `dialog`
// (render it once) offers to stop an idle agent or raise the limit, then retries the same payload.
import { useCallback, useRef, useState } from 'react'
import { MAX_CONCURRENT_AGENTS_HARD_LIMIT, type AgentState, type AppConfig, type CreateAgentPayload } from '@shared/types'
import type { OverviewSnapshot } from '@shared/overview/types'
import { ERROR_MAX_AGENTS, errorCode } from '../bridge/protocol'
import { AgentLimitDialog } from '../components/NewAgent/AgentLimitDialog'
import { idleCandidates, isRunning } from '../components/NewAgent/agentLimit'

/** The daemon kills a process 5 s after asking it to stop. */
const STOP_TIMEOUT_MS = 10_000
const STOP_POLL_MS = 100

async function waitUntilStopped(agentId: string): Promise<void> {
  const deadline = Date.now() + STOP_TIMEOUT_MS
  for (;;) {
    const agent = (await window.hydra.listAgents()).find((a) => a.id === agentId)
    if (!agent || !isRunning(agent)) return
    if (Date.now() >= deadline) throw new Error('The agent did not stop in time')
    await new Promise((resolve) => setTimeout(resolve, STOP_POLL_MS))
  }
}

interface AgentLimitDeps {
  agents: AgentState[]
  snapshot: OverviewSnapshot | null
  maxAgents: number
  createAgent: (payload: CreateAgentPayload) => Promise<unknown>
  killAgent: (agentId: string) => Promise<unknown>
  updateConfig: (partial: Partial<AppConfig>) => Promise<unknown>
}

interface Refused {
  payload: CreateAgentPayload
  onCreated: () => void
}

export function useAgentLimit({ agents, snapshot, maxAgents, createAgent, killAgent, updateConfig }: AgentLimitDeps) {
  const [refused, setRefused] = useState<Refused | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const inFlight = useRef(false)

  /** Creates the agent, or opens the dialog when the limit refuses it. Other errors are thrown. */
  const create = useCallback(
    async (payload: CreateAgentPayload, onCreated: () => void) => {
      try {
        await createAgent(payload)
      } catch (err) {
        if (errorCode(err) !== ERROR_MAX_AGENTS) throw err
        setError(null)
        setRefused({ payload, onCreated })
        return
      }
      onCreated()
    },
    [createAgent]
  )

  const retryAfter = async (makeRoom: () => Promise<void>) => {
    if (!refused || inFlight.current) return
    inFlight.current = true
    setBusy(true)
    setError(null)
    try {
      await makeRoom()
      await createAgent(refused.payload)
      setRefused(null)
      refused.onCreated()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      inFlight.current = false
      setBusy(false)
    }
  }

  const cancel = useCallback(() => setRefused(null), [])
  const limit = Math.min(maxAgents, MAX_CONCURRENT_AGENTS_HARD_LIMIT)
  const running = agents.filter(isRunning).length
  // More can run than the limit allows (it was lowered, or idle agents were started again): one above what runs is what makes room.
  const raiseTo = Math.max(limit, running) + 1

  const dialog = refused ? (
    <AgentLimitDialog
      running={running}
      limit={limit}
      candidates={idleCandidates(snapshot, agents)}
      raiseTo={raiseTo <= MAX_CONCURRENT_AGENTS_HARD_LIMIT ? raiseTo : null}
      busy={busy}
      error={error}
      onStop={(agentId) =>
        void retryAfter(async () => {
          await killAgent(agentId)
          await waitUntilStopped(agentId)
        })
      }
      onRaise={() => void retryAfter(async () => void (await updateConfig({ maxAgents: raiseTo })))}
      onCancel={cancel}
    />
  ) : null

  return { create, dialog }
}
