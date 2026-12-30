// The second-model review of each agent, in memory only: it survives switching tab or agent, not a restart of the app.
import { useSyncExternalStore } from 'react'
import type { ProviderId } from '@shared/types'
import type { ReviewResult } from '../../../bridge/generated'

export interface SecondReviewState {
  open: boolean
  /** Compare with this branch (the pull request's base); the daemon finds one when unset. */
  base?: string
  /** `null` until chosen: the view then suggests one. */
  provider: ProviderId | null
  model: string | null
  instructions: string
  starting: boolean
  runId: string | null
  startedAt: number
  result: ReviewResult | null
  /** Why the review could not be started or read. */
  failure: string | null
  /** Indexes of the findings to send. */
  checked: number[]
  sent: boolean
}

const EMPTY: SecondReviewState = {
  open: false,
  provider: null,
  model: null,
  instructions: '',
  starting: false,
  runId: null,
  startedAt: 0,
  result: null,
  failure: null,
  checked: [],
  sent: false
}

const states = new Map<string, SecondReviewState>()
const listeners = new Set<() => void>()

export function getSecondReview(agentId: string): SecondReviewState {
  return states.get(agentId) ?? EMPTY
}

export function setSecondReview(agentId: string, change: Partial<SecondReviewState>): void {
  states.set(agentId, { ...getSecondReview(agentId), ...change })
  for (const listener of listeners) listener()
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

export function useSecondReview(agentId: string): SecondReviewState {
  return useSyncExternalStore(subscribe, () => getSecondReview(agentId))
}

export const openSecondReview = (agentId: string, base?: string): void => setSecondReview(agentId, { open: true, base })

export function closeSecondReview(agentId: string): void {
  if (getSecondReview(agentId).open) setSecondReview(agentId, { open: false })
}

export function resetSecondReviews(): void {
  states.clear()
  for (const listener of listeners) listener()
}
