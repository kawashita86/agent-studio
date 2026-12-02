import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import type { UsageState } from '@shared/usage/types'
import type { HistoryAgent, WaitingNow } from '@shared/overview/types'
import { lastHourWaits } from '@shared/overview/waits'
import type { CountKey } from '@shared/overview/buckets'
import { computeCounts } from '@shared/overview/status'
import type { LaneKey } from '@shared/overview/grouping'
import { useNow, useOverviewSnapshot, type OverviewData } from '@/hooks/useOverview'
import { useOverviewHistory } from '@/hooks/useOverviewHistory'
import { useOverviewWaits } from '@/hooks/useOverviewWaits'
import { AwayChip } from './AwayChip'
import { BoardLayout } from './BoardLayout'
import { CockpitLayout } from './CockpitLayout'
import { InboxLayout } from './InboxLayout'
import { LayoutHint } from './LayoutHint'
import { LayoutSwitch } from './LayoutSwitch'
import { projectName } from './format'
import { lastWaitFrom } from './historyFacts'
import { effectiveLayout, useElementWidth, useLayoutHint, type OverviewLayout } from './layout'
import { LimitsBar } from './LimitsBar'
import type { OverviewModel } from './overviewModel'
import { OwnEvents } from './OwnEvents'
import { SessionDetails } from './SessionDetails'
import { migrateStoredBoardSegment } from './SessionsCard'
import type { StatusFilter } from './StatusStrip'
import { OwnTimeline } from './TimelineBody'
import { useLastSeen } from './useLastSeen'
import styles from './OverviewView.module.css'

const FILTER_STORAGE_KEY = 'agentStudio.overview.projectFilter'
const ALL_PROJECTS = ''
const NO_AGENTS: Record<string, HistoryAgent> = {}

export { projectName }

interface OverviewViewProps {
  /** Selects the agent (and its project) and switches to the Chat view. */
  onJumpToAgent?: (agentId: string) => void
  onOpenNewAgent?: () => void
  /** Snapshot state owned by the parent (shared with the tab badge); subscribes itself when absent. */
  overview?: OverviewData
  /** Usage state owned by `App`; `null` while loading. Leave undefined to hide the limits bar. */
  usage?: UsageState | null
  /** Opens the detailed usage report. */
  onOpenUsageReport?: () => void
  /** The saved layout (`config.overviewLayout`); Inbox when absent. */
  layout?: OverviewLayout
  /** Called with the layout the user picked in the header switch (or by the one-time Sessions migration). */
  onLayoutChange?: (layout: OverviewLayout) => void
  /** Shortcut of "Show Overview", for the switch tooltips, for example `⌘⇧O`. */
  layoutShortcut?: string
}

function readStoredFilter(): string {
  try {
    return localStorage.getItem(FILTER_STORAGE_KEY) ?? ALL_PROJECTS
  } catch {
    return ALL_PROJECTS
  }
}

function writeStoredFilter(value: string): void {
  try {
    if (value === ALL_PROJECTS) localStorage.removeItem(FILTER_STORAGE_KEY)
    else localStorage.setItem(FILTER_STORAGE_KEY, value)
  } catch {
    /* storage unavailable */
  }
}

export function OverviewView({
  onOpenNewAgent,
  onJumpToAgent,
  overview,
  usage,
  onOpenUsageReport,
  layout = 'inbox',
  onLayoutChange,
  layoutShortcut
}: OverviewViewProps) {
  const own = useOverviewSnapshot(overview !== undefined)
  const { snapshot, loading, error } = overview ?? own
  const now = useNow()
  const { history } = useOverviewHistory()
  const { ledger } = useOverviewWaits()
  const lastSeen = useLastSeen()
  const [storedFilter, setStoredFilter] = useState<string>(readStoredFilter)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [chartKey, setChartKey] = useState<CountKey | null>(null)
  const [statusFilter, setStatusFilter] = useState<StatusFilter | null>(null)
  const [root, setRoot] = useState<HTMLDivElement | null>(null)
  const switchRef = useRef<HTMLDivElement>(null)
  /** Bumped by the hint's "Try them" to replay the switch's pulse. */
  const [switchPulse, setSwitchPulse] = useState(0)
  const [laneFilter, setLaneFilter] = useState<LaneKey | null>(null)
  const [awayOpen, setAwayOpen] = useState(false)
  const needsRef = useRef<HTMLElement>(null)
  const chartTriggerRef = useRef<HTMLElement | null>(null)
  const triggerRef = useRef<HTMLElement | null>(null)

  const width = useElementWidth(root)
  const shown = effectiveLayout(layout, width)
  const hint = useLayoutHint(layout)

  // The Sessions card used to have a Board segment. Someone who chose it gets the Board layout once.
  const onLayoutChangeRef = useRef(onLayoutChange)
  onLayoutChangeRef.current = onLayoutChange
  useEffect(() => {
    if (migrateStoredBoardSegment()) onLayoutChangeRef.current?.('board')
  }, [])

  const openDetails = useCallback((agentId: string, trigger: HTMLElement | null) => {
    triggerRef.current = trigger
    setSelectedId(agentId)
  }, [])

  // Esc or the close button: back to the row (or card) that opened the drawer.
  const closeDetails = useCallback(() => {
    const agentId = selectedId
    setSelectedId(null)
    const trigger =
      triggerRef.current?.isConnected === true
        ? triggerRef.current
        : root?.querySelector<HTMLElement>(`[data-session-trigger="${agentId}"]`)
    trigger?.focus()
  }, [selectedId, root])

  const allSessions = useMemo(() => snapshot?.sessions ?? [], [snapshot])

  const projectDirs = useMemo(
    () => Array.from(new Set(allSessions.map((s) => s.projectDir))).sort((a, b) =>
      projectName(a).localeCompare(projectName(b))
    ),
    [allSessions]
  )

  // A stored project that no longer has agents falls back to "All" without forgetting the choice.
  const filter = projectDirs.includes(storedFilter) ? storedFilter : ALL_PROJECTS

  const sessions = useMemo(
    () => (filter === ALL_PROJECTS ? allSessions : allSessions.filter((s) => s.projectDir === filter)),
    [allSessions, filter]
  )
  const counts = useMemo(() => computeCounts(sessions, now), [sessions, now])
  const historyEvents = history?.events
  const lastWait = useMemo(() => {
    if (!historyEvents) return undefined
    const ids = new Set(sessions.map((s) => s.agentId))
    return lastWaitFrom(historyEvents.filter((e) => ids.has(e.agentId)), now)
  }, [historyEvents, sessions, now])

  const historyAgents = history?.agents
  // Same identity until the filter or the known agents change, so the chart math can be memoized.
  const agentFilter = useMemo(
    () =>
      filter === ALL_PROJECTS
        ? undefined
        : (agentId: string) => historyAgents?.[agentId]?.projectDir === filter,
    [filter, historyAgents]
  )
  const waitingNow = useMemo<WaitingNow[]>(
    () =>
      allSessions
        .filter((s) => s.status === 'needs-you')
        .map((s) => ({ agentId: s.agentId, name: s.name, since: s.statusSince })),
    [allSessions]
  )
  // The ledger names the project of every agent that waited, also those that are gone.
  const waitsFilter = useMemo(() => {
    if (filter === ALL_PROJECTS) return undefined
    const dirs = new Map<string, string>()
    for (const t of ledger?.transitions ?? []) dirs.set(t.agentId, t.projectDir)
    for (const s of allSessions) dirs.set(s.agentId, s.projectDir)
    return (agentId: string) => dirs.get(agentId) === filter
  }, [filter, ledger, allSessions])
  const lastStart = ledger?.starts[ledger.starts.length - 1]
  // Once a second: an open wait grows with the clock.
  const waited = useMemo(
    () =>
      ledger
        ? lastHourWaits(ledger.transitions, waitingNow, ledger.spans, now, {
            starts: ledger.starts,
            agentFilter: waitsFilter,
            from: lastStart
          })
        : null,
    [ledger, waitingNow, now, waitsFilter, lastStart]
  )
  const historyPoints = history?.points
  const historyStarts = history?.starts
  const noPoints = useMemo<never[]>(() => [], [])

  const toggleChart = useCallback((key: CountKey, trigger: HTMLElement) => {
    chartTriggerRef.current = trigger
    setChartKey((current) => (current === key ? null : key))
  }, [])

  // Esc or the close button: back to the count that opened the chart.
  const closeChart = useCallback(() => {
    setChartKey(null)
    const trigger = chartTriggerRef.current
    if (trigger?.isConnected) trigger.focus()
  }, [])

  const toggleStatusFilter = useCallback(
    (status: StatusFilter) => setStatusFilter((current) => (current === status ? null : status)),
    []
  )
  const clearStatusFilter = useCallback(() => setStatusFilter(null), [])
  const toggleLane = useCallback((lane: LaneKey) => setLaneFilter((current) => (current === lane ? null : lane)), [])

  const focusNeeds = useCallback(() => {
    const card = needsRef.current
    if (!card) return
    card.scrollIntoView?.({ block: 'nearest', behavior: 'smooth' })
    card.focus({ preventScroll: true })
  }, [])

  const handleFilterChange = (value: string) => {
    setStoredFilter(value)
    writeStoredFilter(value)
  }

  if (loading && !snapshot) {
    return (
      <div className={styles.overview}>
        <div className={styles.centered}>Loading overview…</div>
      </div>
    )
  }

  if (!snapshot) {
    return (
      <div className={styles.overview}>
        <div className={styles.centered} role="alert">
          <p className={styles.errorTitle}>The overview is not available</p>
          <p className={styles.errorText}>
            {error ?? 'No data received.'} If Agent Studio was updated, restart the background service to enable it.
          </p>
        </div>
      </div>
    )
  }

  if (allSessions.length === 0) {
    return (
      <div className={styles.overview}>
        <div className={styles.centered}>
          <p className={styles.emptyTitle}>No agents yet</p>
          <p className={styles.errorText}>Start an agent and its status shows up here.</p>
          {onOpenNewAgent && (
            <button className={styles.primaryBtn} onClick={onOpenNewAgent}>
              New Agent
            </button>
          )}
        </div>
      </div>
    )
  }

  const needsYou = sessions.filter((s) => s.status === 'needs-you')
  const multipleProviders = new Set(allSessions.map((s) => s.provider)).size > 1
  const jump = (agentId: string) => onJumpToAgent?.(agentId)
  const selectedBar = waited?.bars.find((bar) => bar.agentId === selectedId)
  const selectedWaits = selectedBar && waited ? { count: selectedBar.count, ms: selectedBar.ms, from: waited.from } : undefined

  const model: OverviewModel = {
    sessions,
    allSessions,
    counts,
    now,
    showProvider: multipleProviders,
    filter,
    selectedId,
    onOpenDetails: openDetails,
    onJump: jump,
    needsYou,
    needsRef,
    lastWait,
    focusNeeds,
    statusFilter,
    clearStatusFilter,
    toggleStatusFilter,
    laneFilter,
    toggleLane,
    chartKey,
    toggleChart,
    closeChart,
    historyPoints,
    historyStarts,
    agentFilter,
    history,
    lastSeen,
    activity: {
      points: historyPoints,
      starts: historyStarts,
      now,
      agents: historyAgents ?? NO_AGENTS,
      agentFilter,
      ledger,
      waitingNow,
      waitsFilter,
      waited
    },
    usage,
    onOpenUsageReport,
    awayOpen
  }

  return (
    <div className={styles.overview} ref={setRoot} data-layout={shown}>
      <div className={styles.topBar}>
        <h2 className={styles.title}>Overview</h2>
        {shown === 'board' && (
          <AwayChip
            history={history}
            filter={filter}
            now={now}
            awayFrom={lastSeen.visitFrom}
            open={awayOpen}
            onToggle={() => setAwayOpen((v) => !v)}
          />
        )}
        <div className={styles.spacer} />
        {usage !== undefined && shown !== 'cockpit' && (
          <LimitsBar state={usage} projectDir={filter} onOpenReport={onOpenUsageReport} tightestOnly={shown === 'board'} />
        )}
        <label className={styles.filter}>
          <span className={styles.filterLabel}>Project</span>
          <select
            className={styles.select}
            value={filter}
            onChange={(e) => handleFilterChange(e.target.value)}
            aria-label="Project filter"
            title={filter === ALL_PROJECTS ? 'All projects' : filter}
          >
            <option value={ALL_PROJECTS}>All projects</option>
            {projectDirs.map((dir) => (
              <option key={dir} value={dir} title={dir}>
                {projectName(dir)}
              </option>
            ))}
          </select>
        </label>
        <LayoutSwitch
          ref={switchRef}
          layout={layout}
          onChange={(l) => onLayoutChange?.(l)}
          shortcut={layoutShortcut}
          pulse={switchPulse}
        />
      </div>

      {hint.visible && (
        <LayoutHint
          onTry={() => {
            // Shows Cockpit right away (which also retires the hint) and pulses the switch so it is clear
            // where to change layouts again.
            onLayoutChange?.('cockpit')
            setSwitchPulse((n) => n + 1)
          }}
          onDismiss={hint.dismiss}
        />
      )}

      {/* Keyed by the layout shown, so a switch fades the new one in (see .layout). */}
      <div className={styles.layout} key={shown}>
        {shown === 'cockpit' ? (
          <CockpitLayout m={model} />
        ) : shown === 'board' ? (
          <BoardLayout m={model} />
        ) : (
          <InboxLayout m={model} />
        )}
      </div>

      {selectedId && (
        <SessionDetails
          key={selectedId}
          agentId={selectedId}
          session={allSessions.find((x) => x.agentId === selectedId)}
          now={now}
          onClose={closeDetails}
          onJumpToAgent={jump}
          waited={selectedWaits}
          ownEvents={<OwnEvents events={history?.events ?? []} agentId={selectedId} now={now} />}
          timelineRow={
            <OwnTimeline
              points={historyPoints ?? noPoints}
              starts={historyStarts ?? noPoints}
              now={now}
              agentId={selectedId}
            />
          }
        />
      )}
    </div>
  )
}
