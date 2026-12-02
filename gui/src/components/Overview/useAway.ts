import { useMemo } from 'react'
import type { HistoryResponse } from '@shared/overview/types'
import { formatMinute } from './format'
import { awayWindow, eventsForProject, summarizeAway, type AwaySummary } from './sinceAway'

export interface Away {
  /** Start of the digest window. */
  windowStart: number
  /** True when the window starts at the last-seen marker, false for the last-hour fallback. */
  sinceMarker: boolean
  /** `14:02`, or the date and time when it is not today. */
  since: string
  summary: AwaySummary
}

/** The "since you were away" figures of a project, shared by the digest card and the Board header chip. */
export function useAway(history: HistoryResponse | null, filter: string, now: number, awayFrom: number | null): Away {
  const { from, sinceMarker } = awayWindow(awayFrom, now)
  // The fallback start follows the clock; rounding to the minute keeps the sums from being redone every second.
  const windowStart = sinceMarker ? from : Math.floor(from / 60_000) * 60_000
  const events = useMemo(() => eventsForProject(history, filter), [history, filter])
  const summary = useMemo(() => summarizeAway(events, windowStart), [events, windowStart])
  return { windowStart, sinceMarker, since: formatMinute(windowStart, now), summary }
}
