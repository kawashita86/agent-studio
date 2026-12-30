// What the tab knows: the branch and its pull request (GitHub), the commits over the base (local git).
import { useCallback, useEffect, useRef, useState } from 'react'
import type { GitPrRange, GitPrRepo, GitPrStatus } from '../../../bridge/generated'
import { isPending } from './model'

export const POLL_MS = 30_000

export const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err))

export function usePullRequest(projectDir: string) {
  const [status, setStatus] = useState<GitPrStatus | null>(null)
  const [repo, setRepo] = useState<GitPrRepo | null>(null)
  const [range, setRange] = useState<GitPrRange | null>(null)
  const [chosenBase, setBase] = useState<string | null>(null)
  const [statusError, setStatusError] = useState<string | null>(null)
  const [repoError, setRepoError] = useState<string | null>(null)
  const [rangeError, setRangeError] = useState<string | null>(null)
  const [loading, setLoading] = useState(true)
  const [round, setRound] = useState(0)
  const reading = useRef(false)

  const readStatus = useCallback(async () => {
    if (reading.current) return
    reading.current = true
    try {
      setStatus(await window.hydra.getPrStatus(projectDir))
      setStatusError(null)
    } catch (err) {
      setStatusError(errorText(err))
    } finally {
      reading.current = false
    }
  }, [projectDir])

  const refresh = useCallback(async () => {
    setLoading(true)
    await Promise.all([
      readStatus(),
      window.hydra.getPrRepo(projectDir).then(
        (value) => {
          setRepo(value)
          setRepoError(null)
        },
        (err) => setRepoError(errorText(err))
      )
    ])
    setRound((n) => n + 1)
    setLoading(false)
  }, [projectDir, readStatus])

  useEffect(() => {
    void refresh()
  }, [refresh])

  const pr = status?.pr ?? null
  const open = pr?.state === 'OPEN'
  const base = open ? pr.baseRef : (chosenBase ?? repo?.base ?? '')
  const head = pr?.headOid

  useEffect(() => {
    if (!status?.branch) return
    let stale = false
    setRange(null)
    window.hydra.getPrRange(projectDir, base, head).then(
      (value) => {
        if (stale) return
        setRange(value)
        setRangeError(null)
      },
      (err) => {
        if (!stale) setRangeError(errorText(err))
      }
    )
    return () => {
      stale = true
    }
  }, [projectDir, status?.branch, base, head, round])

  const pending = isPending(pr)
  useEffect(() => {
    if (!pending) return
    const id = setInterval(() => {
      if (!document.hidden) void readStatus()
    }, POLL_MS)
    return () => clearInterval(id)
  }, [pending, readStatus])

  return { status, repo, range, base, setBase, loading, refresh, error: statusError ?? repoError ?? rangeError }
}
