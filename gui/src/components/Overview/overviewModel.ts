import type { RefObject } from 'react'
import type { UsageState } from '@shared/usage/types'
import type { CountKey } from '@shared/overview/buckets'
import type { AgentFilter } from '@shared/overview/buckets'
import type { HistoryPoint, HistoryResponse, OverviewCounts, OverviewSession } from '@shared/overview/types'
import type { LaneKey } from '@shared/overview/grouping'
import type { ActivityCardProps } from './ActivityCard'
import type { LastWait } from './NeedsYouPanel'
import type { StatusFilter } from './StatusStrip'
import type { LastSeen } from './useLastSeen'

/**
 * Everything the three layouts show, computed once by `OverviewView`. A layout only arranges the cards,
 * so selection, filters, chart and drawer state survive a switch.
 */
export interface OverviewModel {
  /** Sessions of the project filter. */
  sessions: OverviewSession[]
  /** Sessions of all projects. */
  allSessions: OverviewSession[]
  counts: OverviewCounts
  now: number
  showProvider: boolean
  /** Project directory, `''` for all. */
  filter: string
  selectedId: string | null
  onOpenDetails: (agentId: string, trigger: HTMLElement | null) => void
  onJump: (agentId: string) => void
  needsYou: OverviewSession[]
  needsRef: RefObject<HTMLElement>
  lastWait: LastWait | undefined
  focusNeeds: () => void
  statusFilter: StatusFilter | null
  clearStatusFilter: () => void
  toggleStatusFilter: (status: StatusFilter) => void
  /** The Board lane the board is narrowed to. */
  laneFilter: LaneKey | null
  toggleLane: (lane: LaneKey) => void
  chartKey: CountKey | null
  toggleChart: (key: CountKey, trigger: HTMLElement) => void
  closeChart: () => void
  historyPoints: HistoryPoint[] | undefined
  historyStarts: HistoryPoint['at'][] | undefined
  agentFilter: AgentFilter | undefined
  history: HistoryResponse | null
  lastSeen: LastSeen
  activity: ActivityCardProps
  /** `undefined` hides the limits, `null` while loading. */
  usage: UsageState | null | undefined
  onOpenUsageReport?: () => void
  /** Board: the "since you were away" card opened from the header chip. */
  awayOpen: boolean
}
