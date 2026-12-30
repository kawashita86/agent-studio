import { useEffect, useState } from 'react'
import type { GitBranch, WorktreeSetupInfo } from '@shared/types'

export interface WorktreeOptionsState {
  /** `null` while unknown, for a folder that is no git repository, and with an older daemon. */
  info: WorktreeSetupInfo | null
  branches: GitBranch[]
  /** `''` = the current branch. */
  base: string
  setBase: (base: string) => void
  command: string
  setCommand: (command: string) => void
  saving: boolean
  /** Saves the setup command when it was changed; `null` when there is nothing to save. */
  save: () => Promise<void> | null
}

/** The extra fields of "New Worktree" for the project folder `dir`. What was typed belongs to that folder. */
export function useWorktreeOptions(dir: string, active: boolean): WorktreeOptionsState {
  const [found, setFound] = useState<{ dir: string; info: WorktreeSetupInfo | null; branches: GitBranch[] } | null>(null)
  const [typed, setTyped] = useState<{ dir: string; base?: string; command?: string }>({ dir })
  const [saving, setSaving] = useState(false)

  useEffect(() => {
    if (!active || !dir) return
    let cancelled = false
    const timer = setTimeout(() => {
      // Older daemons and bridges reject or lack these: the fields then stay hidden.
      const info = Promise.resolve()
        .then(() => window.hydra.getWorktreeSetup(dir))
        .catch(() => null)
      const branches = Promise.resolve()
        .then(() => window.hydra.gitListBaseBranches(dir))
        .catch(() => [])
      void Promise.all([info, branches]).then(([i, b]) => {
        if (!cancelled) setFound({ dir, info: i ?? null, branches: Array.isArray(b) ? b : [] })
      })
    }, 150)
    return () => {
      cancelled = true
      clearTimeout(timer)
    }
  }, [dir, active])

  const current = active && found?.dir === dir ? found : null
  const info = current?.info ?? null
  const mine = typed.dir === dir ? typed : { dir }
  const command = mine.command ?? info?.command ?? ''

  return {
    info,
    branches: current?.branches ?? [],
    base: info ? (mine.base ?? '') : '',
    setBase: (base) => setTyped({ ...mine, base }),
    command,
    setCommand: (value) => setTyped({ ...mine, command: value }),
    saving,
    save: () => {
      if (!info || command.trim() === info.command) return null
      setSaving(true)
      return window.hydra.setWorktreeSetup(dir, command.trim()).then(
        () => {
          setFound((f) => (f?.dir === dir ? { ...f, info: { ...info, command: command.trim() } } : f))
          setSaving(false)
        },
        (err: unknown) => {
          setSaving(false)
          throw err
        }
      )
    }
  }
}
