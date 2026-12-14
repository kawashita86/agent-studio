// State of the MCP view: the inventory for the chosen project, the health report (checked when the view opens, cached by the daemon for a
// few minutes), single-server tests, and changes (applied with backups; the last one can be undone).
import { useCallback, useEffect, useRef, useState } from 'react'
import type { McpApplied, McpEntry, McpHealth, McpInventory, McpOp } from '../../bridge/generated'
import type { HealthMap } from './mcpModel'

export interface McpManager {
  inventory: McpInventory | null
  health: HealthMap
  discovered: McpEntry[]
  checkedAt: number | null
  loading: boolean
  checking: boolean
  /** Entry ids being tested or signed in right now. */
  busy: Set<string>
  error: string | null
  lastChange: McpApplied | null
  reload: () => Promise<void>
  checkHealth: (force: boolean) => Promise<void>
  test: (entryId: string) => Promise<McpHealth | null>
  apply: (op: McpOp) => Promise<McpApplied | null>
  undo: () => Promise<void>
  login: (entryId: string) => Promise<{ ok: boolean; command: string; output: string } | null>
  dismissChange: () => void
  clearError: () => void
}

function message(err: unknown): string {
  return err instanceof Error ? err.message : String(err)
}

export function useMcpManager(projectDir: string | null): McpManager {
  const [inventory, setInventory] = useState<McpInventory | null>(null)
  const [health, setHealth] = useState<HealthMap>({})
  const [discovered, setDiscovered] = useState<McpEntry[]>([])
  const [checkedAt, setCheckedAt] = useState<number | null>(null)
  const [loading, setLoading] = useState(true)
  const [checking, setChecking] = useState(false)
  const [busy, setBusy] = useState<Set<string>>(new Set())
  const [error, setError] = useState<string | null>(null)
  const [lastChange, setLastChange] = useState<McpApplied | null>(null)
  const project = projectDir ?? undefined
  // Answers for another project than the current one are dropped.
  const current = useRef(project)
  current.current = project

  const reload = useCallback(async () => {
    try {
      const inv = await window.hydra.mcpInventory(project)
      if (current.current === project) setInventory(inv)
    } catch (err) {
      setError(message(err))
    } finally {
      setLoading(false)
    }
  }, [project])

  const checkHealth = useCallback(
    async (force: boolean) => {
      setChecking(true)
      try {
        const report = await window.hydra.mcpCheckHealth(project, force)
        if (current.current !== project) return
        setHealth(Object.fromEntries(report.results.map((h) => [h.entryId, h])))
        setDiscovered(report.discovered)
        setCheckedAt(report.checkedAt)
      } catch (err) {
        setError(message(err))
      } finally {
        setChecking(false)
      }
    },
    [project]
  )

  useEffect(() => {
    setLoading(true)
    setHealth({})
    setDiscovered([])
    setCheckedAt(null)
    void reload().then(() => checkHealth(false))
  }, [reload, checkHealth])

  const withBusy = useCallback(async <T,>(id: string, run: () => Promise<T>): Promise<T> => {
    setBusy((prev) => new Set(prev).add(id))
    try {
      return await run()
    } finally {
      setBusy((prev) => {
        const next = new Set(prev)
        next.delete(id)
        return next
      })
    }
  }, [])

  const test = useCallback(
    (entryId: string) =>
      withBusy(entryId, async () => {
        try {
          const h = await window.hydra.mcpTestServer({ entryId, projectDir: project })
          setHealth((prev) => ({ ...prev, [entryId]: { ...h, entryId } }))
          return h
        } catch (err) {
          setError(message(err))
          return null
        }
      }),
    [project, withBusy]
  )

  const apply = useCallback(
    async (op: McpOp) => {
      try {
        const applied = await window.hydra.mcpApply(op)
        setLastChange(applied)
        await reload()
        void checkHealth(false)
        return applied
      } catch (err) {
        setError(message(err))
        return null
      }
    },
    [reload, checkHealth]
  )

  const undo = useCallback(async () => {
    if (!lastChange) return
    try {
      await window.hydra.mcpUndo(lastChange.changeId)
      setLastChange(null)
      await reload()
      void checkHealth(false)
    } catch (err) {
      setError(message(err))
    }
  }, [lastChange, reload, checkHealth])

  const login = useCallback(
    (entryId: string) =>
      withBusy(entryId, async () => {
        try {
          const result = await window.hydra.mcpLogin(entryId, project)
          if (result.ok) await test(entryId)
          return result
        } catch (err) {
          setError(message(err))
          return null
        }
      }),
    [project, test, withBusy]
  )

  return {
    inventory,
    health,
    discovered,
    checkedAt,
    loading,
    checking,
    busy,
    error,
    lastChange,
    reload,
    checkHealth,
    test,
    apply,
    undo,
    login,
    dismissChange: () => setLastChange(null),
    clearError: () => setError(null)
  }
}
