import { isEnded } from './status'
import type { OverviewSession } from './types'

export interface SessionGroup {
  key: string
  label: string
  sessions: OverviewSession[]
  /** Rows shown before "Show more"; no limit when unset. */
  limit?: number
}

export const NO_REPOSITORY = 'No repository'

/** Rows shown in the Finished / Failed and Not running groups before "Show more". */
export const ENDED_GROUP_LIMIT = 10

/** Order within the list: Working, Idle, Idle (stale), Failed, Finished, Not running, Starting. */
function rank(s: OverviewSession): number {
  switch (s.status) {
    case 'needs-you':
      return 0
    case 'working':
      return 1
    case 'idle':
      return s.stale ? 3 : 2
    case 'failed':
      return 4
    case 'finished':
      return 5
    case 'not-running':
      return 6
    default:
      return 7
  }
}

/**
 * Sorts by status group, then longest in that status first (ended sessions:
 * most recently ended first), then name.
 */
function sortByStatus(sessions: readonly OverviewSession[]): OverviewSession[] {
  const since = (s: OverviewSession) => (isEnded(s.status) ? -s.statusSince : s.statusSince)
  return [...sessions].sort(
    (a, b) => rank(a) - rank(b) || since(a) - since(b) || a.name.localeCompare(b.name)
  )
}

/**
 * Idle (stale or not) or finished agents with something to review: changed or untracked files,
 * commits not pushed, or an open or draft pull request. Working, failed, needs-you and
 * not-running sessions are never ready for review.
 */
export function isReadyForReview(s: OverviewSession): boolean {
  if (s.status !== 'idle' && s.status !== 'finished') return false
  const c = s.changes
  if (!c) return false
  return c.files > 0 || c.untracked > 0 || (c.ahead ?? 0) > 0 || c.pr?.state === 'open' || c.pr?.state === 'draft'
}

/**
 * Groups for the List layout: Ready for review (idle or finished agents with changes to look at),
 * Working, Idle (non-stale then stale), Finished /
 * Failed (failed first), Starting. Sessions that need the user are left out:
 * they are in the Needs you panel. Empty groups are dropped.
 */
export function groupByStatus(sessions: readonly OverviewSession[]): SessionGroup[] {
  const kept = sessions.filter((s) => s.status !== 'needs-you')
  const review = sortByStatus(kept.filter(isReadyForReview))
  const sorted = sortByStatus(kept.filter((s) => !isReadyForReview(s)))
  const defs: { key: string; label: string; ranks: number[]; limit?: number }[] = [
    { key: 'working', label: 'Working', ranks: [1] },
    { key: 'idle', label: 'Idle', ranks: [2, 3] },
    { key: 'ended', label: 'Finished / Failed', ranks: [4, 5], limit: ENDED_GROUP_LIMIT },
    { key: 'not-running', label: 'Not running', ranks: [6], limit: ENDED_GROUP_LIMIT },
    { key: 'starting', label: 'Starting', ranks: [7] }
  ]
  const groups = defs
    .map((d) => ({
      key: d.key,
      label: d.label,
      sessions: sorted.filter((s) => d.ranks.includes(rank(s))),
      ...(d.limit !== undefined ? { limit: d.limit } : {})
    }))
    .filter((g) => g.sessions.length > 0)
  return review.length > 0 ? [{ key: 'review', label: 'Ready for review', sessions: review }, ...groups] : groups
}

/**
 * Groups for the Repos layout: by repository name (sorted), "No repository"
 * last. Rows keep the status order; needs-you sessions stay (the repo view
 * shows every session).
 */
export function groupByRepo(
  sessions: readonly OverviewSession[],
  repoOf: (session: OverviewSession) => string | null | undefined
): SessionGroup[] {
  const byRepo = new Map<string, OverviewSession[]>()
  for (const s of sortByStatus(sessions)) {
    const repo = repoOf(s) || NO_REPOSITORY
    const list = byRepo.get(repo)
    if (list) list.push(s)
    else byRepo.set(repo, [s])
  }
  return [...byRepo.entries()]
    .sort(([a], [b]) => {
      if (a === NO_REPOSITORY) return b === NO_REPOSITORY ? 0 : 1
      if (b === NO_REPOSITORY) return -1
      return a.localeCompare(b)
    })
    .map(([label, list]) => ({ key: label, label, sessions: list }))
}

export type LaneKey = 'needs-you' | 'working' | 'review' | 'idle' | 'done'

export interface BoardLane {
  key: LaneKey
  label: string
  /** Every session of the lane, in list order. */
  sessions: OverviewSession[]
  /** Idle lane only: how many of the sessions are stale (they come last). */
  stale?: number
}

/**
 * The five lanes of the Board layout: Needs you, Working (starting included), Ready for review,
 * Idle, Done / failed (not-running sessions included). A session is in exactly one lane; ready-for-review
 * ones leave the Idle and Done lanes. Lanes are always returned, also when empty.
 */
export function boardLanes(sessions: readonly OverviewSession[]): BoardLane[] {
  const sorted = sortByStatus(sessions)
  const review = sorted.filter(isReadyForReview)
  const rest = sorted.filter((s) => !isReadyForReview(s))
  const lane = (key: LaneKey, label: string, list: OverviewSession[]): BoardLane => ({ key, label, sessions: list })
  const idle = lane('idle', 'Idle', rest.filter((s) => s.status === 'idle'))
  idle.stale = idle.sessions.filter((s) => s.stale).length
  return [
    lane('needs-you', 'Needs you', sorted.filter((s) => s.status === 'needs-you')),
    lane('working', 'Working', rest.filter((s) => s.status === 'working' || s.status === 'starting')),
    lane('review', 'Ready for review', review),
    idle,
    lane('done', 'Done / failed', rest.filter((s) => s.status === 'finished' || s.status === 'failed' || s.status === 'not-running'))
  ]
}
