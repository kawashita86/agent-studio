import { useMemo, useRef, useState, type KeyboardEvent } from 'react'
import type { CountKey } from '@shared/overview/buckets'
import { boardLanes, ENDED_GROUP_LIMIT, type BoardLane, type LaneKey } from '@shared/overview/grouping'
import { BoardCard } from './BoardCard'
import { NeedsYouPanel } from './NeedsYouPanel'
import { ActivityPart, AwayCard, ChartBlock } from './parts'
import { ChartIcon } from './StatusStrip'
import type { OverviewModel } from './overviewModel'
import dotStyles from './Sessions.module.css'
import styles from './BoardLayout.module.css'

/** Lanes whose count has a history chart. */
const LANE_CHART: Partial<Record<LaneKey, CountKey>> = {
  'needs-you': 'needsYou',
  working: 'working',
  idle: 'idle'
}

const LANE_DOT: Record<LaneKey, string> = {
  'needs-you': 'dot_needs_you',
  working: 'dot_working',
  review: 'dot_finished',
  idle: 'dot_idle',
  done: 'dot_not_running'
}

const EMPTY_TEXT: Record<LaneKey, string> = {
  'needs-you': 'Nothing waiting',
  working: 'Nothing running',
  review: 'Nothing to review',
  idle: 'Nothing idle',
  done: 'Nothing finished'
}

/** The element ←/→ puts focus on when entering a lane: the roving Needs you item, a card, or the header. */
function focusLane(lane: HTMLElement): void {
  const target =
    lane.querySelector<HTMLElement>('li[data-agent-item][tabindex="0"]') ??
    lane.querySelector<HTMLElement>('[data-session-trigger]') ??
    lane.querySelector<HTMLElement>('[data-lane-header]')
  target?.focus()
  lane.scrollIntoView?.({ block: 'nearest', inline: 'nearest' })
}

function Lane({
  lane,
  m,
  expanded,
  onToggleExpanded
}: {
  lane: BoardLane
  m: OverviewModel
  expanded: boolean
  onToggleExpanded: () => void
}) {
  const chartKey = LANE_CHART[lane.key]
  const total = lane.sessions.length
  const capped = lane.key !== 'needs-you' && total > ENDED_GROUP_LIMIT
  const shown = capped && !expanded ? lane.sessions.slice(0, ENDED_GROUP_LIMIT) : lane.sessions
  const pressed = m.laneFilter === lane.key
  const attention = lane.key === 'needs-you' && total > 0
  return (
    <section
      className={`${styles.lane} ${attention ? styles.attention : ''}`}
      data-lane={lane.key}
      data-attention={attention ? 'true' : undefined}
      aria-label={lane.label}
    >
      <header className={styles.laneHeader}>
        <button
          type="button"
          className={styles.laneTitle}
          data-lane-header=""
          aria-pressed={pressed}
          title={pressed ? 'Show all lanes' : `Show only ${lane.label}`}
          onClick={() => m.toggleLane(lane.key)}
        >
          <span className={`${dotStyles.dot} ${dotStyles[LANE_DOT[lane.key]]}`} aria-hidden="true" />
          <span className={styles.laneName}>{lane.label}</span>
          <span className={styles.laneCount}>
            {total}
            {lane.stale ? ` · ${lane.stale} stale` : ''}
          </span>
        </button>
        {chartKey && (
          <button
            type="button"
            className={styles.chartBtn}
            aria-label={`${lane.label} history`}
            aria-expanded={m.chartKey === chartKey}
            title={`${lane.label} history`}
            onClick={(e) => m.toggleChart(chartKey, e.currentTarget)}
          >
            <ChartIcon />
          </button>
        )}
      </header>
      {lane.key === 'needs-you' ? (
        <NeedsYouPanel
          compact
          sessions={lane.sessions}
          now={m.now}
          showProvider={m.showProvider}
          onJumpToAgent={m.onJump}
          onOpenDetails={m.onOpenDetails}
          lastWait={m.lastWait}
        />
      ) : total === 0 ? (
        <p className={styles.empty}>{EMPTY_TEXT[lane.key]}</p>
      ) : (
        <>
          <ul className={styles.cards}>
            {shown.map((s) => (
              <BoardCard
                key={s.agentId}
                session={s}
                now={m.now}
                showProvider={m.showProvider}
                selected={s.agentId === m.selectedId}
                onOpenDetails={m.onOpenDetails}
                onJumpToAgent={m.onJump}
              />
            ))}
          </ul>
          {capped && (
            <button type="button" className={styles.more} aria-expanded={expanded} onClick={onToggleExpanded}>
              {expanded ? 'Show less' : `Show ${total - shown.length} more`}
            </button>
          )}
        </>
      )}
    </section>
  )
}

/** C · Board: one lane per state. The lane headers carry the counts, the filter and the count charts. */
export function BoardLayout({ m }: { m: OverviewModel }) {
  const boardRef = useRef<HTMLDivElement>(null)
  const [expanded, setExpanded] = useState<ReadonlySet<LaneKey>>(new Set())
  const lanes = useMemo(() => boardLanes(m.sessions), [m.sessions])
  const visible = m.laneFilter ? lanes.filter((l) => l.key === m.laneFilter) : lanes
  const narrowed = m.laneFilter ? lanes.find((l) => l.key === m.laneFilter) : undefined

  const toggleExpanded = (key: LaneKey) =>
    setExpanded((prev) => {
      const next = new Set(prev)
      if (!next.delete(key)) next.add(key)
      return next
    })

  // ←/→ move between lanes; the keys of the Needs you list (J/K, ↑/↓, Enter, D, S) stay inside it.
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return
    if (e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return
    const target = e.target as HTMLElement
    if (target.closest('input, textarea, select, [contenteditable="true"]')) return
    const current = target.closest<HTMLElement>('[data-lane]')
    const all = Array.from(boardRef.current?.querySelectorAll<HTMLElement>('[data-lane]') ?? [])
    const next = current ? all[all.indexOf(current) + (e.key === 'ArrowRight' ? 1 : -1)] : undefined
    if (!next) return
    e.preventDefault()
    focusLane(next)
  }

  return (
    <>
      {m.awayOpen && (
        <div className={styles.away}>
          <AwayCard m={m} />
        </div>
      )}
      <ChartBlock m={m} />
      {narrowed && (
        <div className={styles.filterRow}>
          <button
            type="button"
            className={styles.filterChip}
            onClick={() => m.toggleLane(narrowed.key)}
            aria-label={`Clear filter: ${narrowed.label}`}
            title="Show all lanes"
          >
            Showing: {narrowed.label} <span aria-hidden="true">{'×'}</span>
          </button>
        </div>
      )}
      <div
        ref={boardRef}
        className={`${styles.board} ${narrowed ? styles.single : ''}`}
        role="group"
        aria-label="Agent lanes"
        onKeyDown={onKeyDown}
      >
        {visible.map((lane) => (
          <Lane
            key={lane.key}
            lane={lane}
            m={m}
            expanded={expanded.has(lane.key)}
            onToggleExpanded={() => toggleExpanded(lane.key)}
          />
        ))}
      </div>
      <div className={styles.activity}>
        <ActivityPart m={m} />
      </div>
    </>
  )
}
