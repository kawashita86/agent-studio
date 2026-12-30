import { useState, useEffect, useCallback, useRef } from 'react'
import type {
  AgentState,
  CreateAgentPayload,
  AgentOutputPayload,
  AgentStatusPayload,
  ProjectGroup
} from '@shared/types'
import { basename } from '@/lib/pathUtils'
import { createTraceId, logEvent } from '@/lib/observability'
import { joinOutput, TerminalOutput } from '@/lib/terminalOutput'

interface AgentData {
  state: AgentState
  /** Stable for the agent's lifetime; output is appended to it without touching React state. */
  output: TerminalOutput
}

function bufferToText(chunks: string[]): string {
  return chunks.length > 0 ? chunks.join('') : ''
}

const OUTPUT_FLUSH_INTERVAL_MS = 16

/**
 * A program started this recently may still be waiting for an answer to its first queries (Codex asks for the cursor
 * position), so whoever shows its output first answers them. Older ones have had theirs, or gave up.
 */
const FRESH_AGENT_MS = 15_000

function isOldProcess(state: AgentState): boolean {
  return !(state.startedAt && Date.now() - Date.parse(state.startedAt) < FRESH_AGENT_MS)
}

export function useAgents(initialSelectedAgentId: string | null = null) {
  const [agents, setAgents] = useState<Map<string, AgentData>>(new Map())
  const [selectedAgentId, setSelectedAgentId] = useState<string | null>(initialSelectedAgentId)
  const selectedAgentIdRef = useRef<string | null>(initialSelectedAgentId)
  const agentsRef = useRef<Map<string, AgentData>>(new Map())
  const pendingOutputRef = useRef<Map<string, string>>(new Map())
  const flushTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  // One store per agent, also for an agent we only know from its output yet (bounded like any other).
  const outputsRef = useRef<Map<string, TerminalOutput>>(new Map())

  const outputFor = useCallback((agentId: string): TerminalOutput => {
    let output = outputsRef.current.get(agentId)
    if (!output) {
      output = new TerminalOutput()
      outputsRef.current.set(agentId, output)
    }
    return output
  }, [])

  // Append what is queued for one agent, so that it is not applied again after a snapshot that already contains it.
  const drainPending = useCallback((agentId: string) => {
    const chunk = pendingOutputRef.current.get(agentId)
    if (!chunk) return
    pendingOutputRef.current.delete(agentId)
    outputFor(agentId).append(chunk)
  }, [outputFor])

  // Merge the daemon's buffer with the live text; unrelated texts keep the live one.
  const mergeSnapshot = useCallback((agentId: string, snapshot: string, answered = false) => {
    drainPending(agentId)
    const output = outputFor(agentId)
    const joined = joinOutput(output.text(), snapshot)
    if (joined !== null) output.extendOrReplace(joined, answered)
    else if (answered) output.markAnswered()
  }, [drainPending, outputFor])

  const dropOutput = useCallback((agentId: string) => {
    pendingOutputRef.current.delete(agentId)
    outputsRef.current.delete(agentId)
  }, [])

  useEffect(() => {
    selectedAgentIdRef.current = selectedAgentId
  }, [selectedAgentId])
  useEffect(() => {
    agentsRef.current = agents
  }, [agents])

  const readAgentBufferText = useCallback(async (agentId: string): Promise<string> => {
    try {
      const lines = await window.hydra.getAgentBuffer(agentId)
      return bufferToText(lines)
    } catch {
      // Buffer fetch failed — start with empty output
      return ''
    }
  }, [])

  // Listen for agent output
  useEffect(() => {
    const flushPendingOutput = () => {
      flushTimerRef.current = null
      const now = Date.now()
      const stale: string[] = []
      const isStale = (data: AgentData) => now - Date.parse(data.state.lastActivityAt) > 60_000

      for (const agentId of [...pendingOutputRef.current.keys()]) {
        drainPending(agentId)
        const data = agentsRef.current.get(agentId)
        if (data && isStale(data)) stale.push(agentId)
      }

      // The only state output changes: the activity time used to sort the sidebar.
      if (stale.length === 0) return
      setAgents((prev) => {
        let changed = false
        const next = new Map(prev)
        for (const agentId of stale) {
          const data = next.get(agentId)
          if (!data || !isStale(data)) continue
          next.set(agentId, { ...data, state: { ...data.state, lastActivityAt: new Date(now).toISOString() } })
          changed = true
        }
        return changed ? next : prev
      })
    }

    const scheduleFlush = () => {
      if (flushTimerRef.current) return
      flushTimerRef.current = setTimeout(flushPendingOutput, OUTPUT_FLUSH_INTERVAL_MS)
    }

    const unsub = window.hydra.onAgentOutput((payload: AgentOutputPayload) => {
      if (!payload.data) return
      const pending = pendingOutputRef.current
      pending.set(payload.agentId, (pending.get(payload.agentId) || '') + payload.data)
      scheduleFlush()
    })

    return () => {
      if (flushTimerRef.current) {
        clearTimeout(flushTimerRef.current)
        flushTimerRef.current = null
      }
      pendingOutputRef.current.clear()
      unsub()
    }
  }, [drainPending])

  // A new process replaced an agent's old one (restart by the CLI/TUI/MCP, YOLO or model switch, global YOLO): the daemon cleared its
  // buffer, so drop our copy of the screen too. The event comes before any output of the new process; what is still queued for
  // this agent is the old process's tail. Without this the old session stays on screen under the new one.
  useEffect(() => {
    const onRestarted = window.hydra.onAgentRestarted
    if (!onRestarted) return
    return onRestarted(({ agentId }) => {
      pendingOutputRef.current.delete(agentId)
      outputsRef.current.get(agentId)?.clear()
    })
  }, [])

  // Listen for agent status changes
  useEffect(() => {
    const unsub = window.hydra.onAgentStatus((payload: AgentStatusPayload) => {
      setAgents((prev) => {
        const next = new Map(prev)
        const data = next.get(payload.agentId)
        if (!data) return prev

        const updatedState = {
          ...data.state,
          status: payload.status,
          sessionId: payload.sessionId ?? data.state.sessionId,
          model: payload.model ?? data.state.model
        }
        next.set(payload.agentId, { ...data, state: updatedState })
        return next
      })
    })
    return unsub
  }, [])

  // Load existing agents on mount + fetch output buffers for reconnection
  useEffect(() => {
    window.hydra.listAgents().then(async (agentList) => {
      const map = new Map<string, AgentData>()

      // Fetch output buffers in parallel for all agents (reconnection support)
      const bufferPromises = agentList.map(async (state) => {
        // Merged as soon as it arrives: what is streamed afterwards is then appended behind it.
        const old = isOldProcess(state)
        mergeSnapshot(state.id, await readAgentBufferText(state.id), old)
        return state
      })

      for (const state of await Promise.all(bufferPromises)) {
        map.set(state.id, { state, output: outputFor(state.id) })
      }

      setAgents((prev) => new Map([...prev, ...map]))
      const preferredId = selectedAgentIdRef.current
      if (preferredId && map.has(preferredId)) {
        setSelectedAgentId(preferredId)
      } else if (agentList.length > 0 && !selectedAgentIdRef.current) {
        setSelectedAgentId(agentList[0].id)
      }
    }).catch((error) => {
      logEvent({
        level: 'error',
        event: 'renderer.agents.load-failed',
        traceId: createTraceId('agents-load'),
        message: error instanceof Error ? error.message : String(error)
      })
    })
  }, [initialSelectedAgentId, readAgentBufferText, mergeSnapshot, outputFor])

  // The agent list changed elsewhere (CLI/TUI/MCP created or removed an agent) or the daemon connection was re-established:
  // reload the list, keep what we already have, fetch the buffer of agents we did not know.
  useEffect(() => {
    const onChanged = window.hydra.onAgentsChanged
    if (!onChanged) return
    let cancelled = false
    const unsub = onChanged(() => {
      window.hydra
        .listAgents()
        .then(async (list) => {
          if (cancelled) return
          const ids = new Set(list.map((a) => a.id))
          const fresh = list.filter((a) => !agentsRef.current.has(a.id))
          await Promise.all(
            fresh.map(async (a) => {
              const old = isOldProcess(a)
              mergeSnapshot(a.id, await readAgentBufferText(a.id), old)
            })
          )
          if (cancelled) return
          for (const id of agentsRef.current.keys()) {
            if (!ids.has(id)) dropOutput(id)
          }
          const listed = new Map<string, AgentData>(list.map((state) => [state.id, { state, output: outputFor(state.id) }]))
          setAgents(listed)
          setSelectedAgentId((current) => (current && !ids.has(current) ? null : current))
        })
        .catch(() => {
          // A failed refresh is retried by the next change event.
        })
    })
    return () => {
      cancelled = true
      unsub()
    }
  }, [readAgentBufferText, mergeSnapshot, outputFor, dropOutput])

  const createAgent = useCallback(async (payload: CreateAgentPayload) => {
    const traceId = createTraceId('agent-create')
    logEvent({
      level: 'info',
      event: 'renderer.agent.create',
      traceId,
      projectId: payload.projectDir,
      meta: { model: payload.model, yolo: payload.yolo, sandbox: payload.sandbox === true }
    })
    const state = await window.hydra.createAgent(payload)
    drainPending(state.id)
    const output = outputFor(state.id)
    setAgents((prev) => {
      const next = new Map(prev)
      next.set(state.id, { state, output })
      return next
    })
    setSelectedAgentId(state.id)
    const buffer = await readAgentBufferText(state.id)
    // Not when the agent was removed meanwhile.
    if (outputsRef.current.get(state.id) === output) mergeSnapshot(state.id, buffer)
    return state
  }, [readAgentBufferText, drainPending, mergeSnapshot, outputFor])

  const killAgent = useCallback(async (agentId: string) => {
    logEvent({
      level: 'info',
      event: 'renderer.agent.kill',
      traceId: createTraceId('agent-kill'),
      agentId
    })
    await window.hydra.killAgent(agentId)
  }, [])

  const removeAgent = useCallback(
    async (agentId: string) => {
      await window.hydra.removeAgent(agentId)
      dropOutput(agentId)
      setAgents((prev) => {
        const next = new Map(prev)
        next.delete(agentId)
        return next
      })
      if (selectedAgentId === agentId) {
        setSelectedAgentId((prevSelected) => (prevSelected === agentId ? null : prevSelected))
      }
    },
    [selectedAgentId, dropOutput]
  )

  const restartAgent = useCallback(async (agentId: string) => {
    logEvent({
      level: 'info',
      event: 'renderer.agent.restart',
      traceId: createTraceId('agent-restart'),
      agentId
    })

    // Clear terminal before restarting to avoid carrying stale output into the new session.
    pendingOutputRef.current.delete(agentId)
    outputsRef.current.get(agentId)?.clear()
    setAgents((prev) => {
      const next = new Map(prev)
      const data = next.get(agentId)
      if (!data) return prev
      next.set(agentId, {
        ...data,
        state: { ...data.state, status: 'starting' }
      })
      return next
    })

    const updated = await window.hydra.restartAgent(agentId)
    if (updated) {
      setAgents((prev) => {
        const next = new Map(prev)
        const data = next.get(agentId)
        if (data) {
          next.set(agentId, {
            ...data,
            state: updated
          })
        }
        return next
      })

      // Backfill any startup output that may have arrived before restart resolved.
      const bufferSnapshot = await readAgentBufferText(agentId)
      drainPending(agentId)
      const output = outputsRef.current.get(agentId)
      if (bufferSnapshot && output) {
        const live = output.text()
        const joined = joinOutput(live, bufferSnapshot)
        if (joined !== null) output.extendOrReplace(joined)
        else if (live.length < bufferSnapshot.length) output.replace(bufferSnapshot)
      }
    }
  }, [readAgentBufferText, drainPending])

  const toggleYolo = useCallback(async (agentId: string, yolo: boolean) => {
    const updated = await window.hydra.toggleYolo(agentId, yolo)
    if (updated) {
      setAgents((prev) => {
        const next = new Map(prev)
        const data = next.get(agentId)
        if (data) {
          next.set(agentId, { ...data, state: updated })
        }
        return next
      })
    }
  }, [])

  const renameAgent = useCallback(async (agentId: string, name: string) => {
    const updated = await window.hydra.renameAgent(agentId, name)
    if (updated) {
      setAgents((prev) => {
        const next = new Map(prev)
        const data = next.get(agentId)
        if (data) {
          next.set(agentId, { ...data, state: updated })
        }
        return next
      })
    }
  }, [])

  const setAgentModel = useCallback(async (agentId: string, model: string) => {
    try {
      const updated = await window.hydra.setAgentModel(agentId, model)
      if (updated) {
        setAgents((prev) => {
          const next = new Map(prev)
          const data = next.get(agentId)
          if (data) {
            next.set(agentId, { ...data, state: updated })
          }
          return next
        })
      }
    } catch {
      // Keep the optimistic model locally; the terminal command has already been sent.
    }
  }, [])

  /** Resolves to false when the daemon did not take the text. */
  const sendInput = useCallback((agentId: string, input: string): Promise<boolean> => {
    logEvent({
      level: 'debug',
      event: 'renderer.agent.send-input',
      traceId: createTraceId('agent-send'),
      agentId,
      meta: { inputLength: input.length }
    })
    return Promise.resolve(window.hydra.sendInput(agentId, input)).then(
      (taken) => taken !== false,
      (err) => {
        console.warn('[agents] send input failed', err)
        return false
      }
    )
  }, [])

  const sendTerminalInput = useCallback((agentId: string, data: string) => {
    window.hydra.sendRawInput(agentId, data)
  }, [])

  const resizeTerminal = useCallback((agentId: string, cols: number, rows: number) => {
    window.hydra.resizeAgent(agentId, cols, rows)
  }, [])

  const broadcastInput = useCallback(async (projectDir: string, input: string) => {
    logEvent({
      level: 'info',
      event: 'renderer.agent.broadcast',
      traceId: createTraceId('broadcast'),
      projectId: projectDir,
      meta: { inputLength: input.length }
    })
    return await window.hydra.broadcast(projectDir, input)
  }, [])

  // Derived data
  const agentList = Array.from(agents.values()).map((d) => d.state)

  const projectGroups: ProjectGroup[] = (() => {
    const grouped = new Map<string, AgentState[]>()
    for (const data of agents.values()) {
      const dir = data.state.projectDir
      if (!grouped.has(dir)) grouped.set(dir, [])
      grouped.get(dir)!.push(data.state)
    }
    // Quantize to 1-minute buckets to prevent flickering when multiple
    // agents/projects produce output at the same time.
    const SORT_BUCKET_MS = 60_000
    const bucketize = (ts: string) => Math.floor(Date.parse(ts) / SORT_BUCKET_MS)
    const groups = Array.from(grouped.entries()).map(([dir, agts]) => {
      // Most recently active agent first within each project
      agts.sort((a, b) => bucketize(b.lastActivityAt) - bucketize(a.lastActivityAt))
      return { projectDir: dir, projectName: basename(dir), agents: agts }
    })
    groups.sort((a, b) => {
      const aIsManager = a.agents.some((ag) => ag.isManager)
      const bIsManager = b.agents.some((ag) => ag.isManager)
      if (aIsManager !== bIsManager) return aIsManager ? -1 : 1
      const aTime = bucketize(a.agents[0].lastActivityAt)
      const bTime = bucketize(b.agents[0].lastActivityAt)
      return bTime - aTime
    })
    return groups
  })()

  const selectedAgent = selectedAgentId ? agents.get(selectedAgentId) || null : null

  return {
    agents,
    agentList,
    projectGroups,
    selectedAgentId,
    selectedAgent,
    setSelectedAgentId,
    createAgent,
    killAgent,
    removeAgent,
    restartAgent,
    toggleYolo,
    renameAgent,
    setAgentModel,
    sendInput,
    sendTerminalInput,
    resizeTerminal,
    broadcastInput
  }
}
