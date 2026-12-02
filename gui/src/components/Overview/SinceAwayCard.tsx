import { useId, useState } from 'react'
import type { HistoryResponse, OverviewSession } from '@shared/overview/types'
import { Card, EmptyState } from './Card'
import { EventsLog } from './EventsLog'
import { formatDuration, formatTimeOfDay } from './format'
import { type AwayEntry, type AwayKey } from './sinceAway'
import { useAway } from './useAway'
import styles from './SinceAwayCard.module.css'

interface SinceAwayCardProps {
  history: HistoryResponse | null
  /** Project directory to show, `''` for all. */
  filter: string
  now: number
  /** The log's "New since" marker (see `useLastSeen`), `null` on a first visit or once cleared. */
  lastSeen: number | null
  /** Start of the digest window: when the user last saw the Overview, fixed for this visit. */
  awayFrom: number | null
  onClearMarker: () => void
  onOpenAgent: (agentId: string, trigger: HTMLElement) => void
  /** Current agents, used to show the exit code of a failed one. */
  sessions?: OverviewSession[]
  /** Four small tiles without agent names and without the "All events" toggle (Cockpit rail). */
  compact?: boolean
}

interface Figure {
  key: AwayKey
  label: string
  /** One word for the compact tiles. */
  short: string
  count: number
  /** Muted line under the count, for example the agent names or the total wait. */
  sub: string
  entries: AwayEntry[]
}

/** `a, b, +1`: up to two names and how many more. */
function namesLine(entries: AwayEntry[]): string {
  if (entries.length === 0) return 'none'
  const names = entries.slice(0, 2).map((e) => e.name)
  const more = entries.length - names.length
  return more > 0 ? `${names.join(', ')}, +${more}` : names.join(', ')
}

/**
 * What happened since the user last looked: finished, failed, answered waits and new agents,
 * each opening the agents behind it. "All events" shows the full log in the same card.
 */
export function SinceAwayCard({ history, filter, now, lastSeen, awayFrom, onClearMarker, onOpenAgent, sessions, compact }: SinceAwayCardProps) {
  const [open, setOpen] = useState<AwayKey | null>(null)
  const [showAll, setShowAll] = useState(false)
  const listId = useId()
  const logId = useId()

  const { sinceMarker, since, summary } = useAway(history, filter, now, awayFrom)

  const title = sinceMarker ? 'Since you were away' : 'Last hour of events'
  const titleExtra = sinceMarker ? ` · since ${since}` : ' · last 60 min'

  const latestFailed = summary.failed[0]
  const exitCode = latestFailed ? sessions?.find((x) => x.agentId === latestFailed.agentId)?.exitCode : undefined
  const failedLine = latestFailed ? `${latestFailed.name}${exitCode !== undefined ? ` · exit ${exitCode}` : ''}` : 'none'

  const figures: Figure[] = [
    { key: 'finished', label: 'finished', short: 'finished', count: summary.finished.length, sub: namesLine(summary.finished), entries: summary.finished },
    { key: 'failed', label: 'failed', short: 'failed', count: summary.failed.length, sub: failedLine, entries: summary.failed },
    {
      key: 'answered',
      label: summary.answered.length === 1 ? 'wait answered' : 'waits answered',
      short: 'answered',
      count: summary.answered.length,
      sub: summary.answered.length > 0 ? `${formatDuration(summary.waitedMs, { compact: true })} total` : 'none',
      entries: summary.answered
    },
    { key: 'started', label: 'started', short: 'started', count: summary.started.length, sub: namesLine(summary.started), entries: summary.started }
  ]
  const expanded = figures.find((f) => f.key === open && f.count > 0)

  const toggleAll = (
    <button
      type="button"
      className={styles.allToggle}
      aria-expanded={showAll}
      aria-controls={logId}
      onClick={() => setShowAll((v) => !v)}
    >
      All events
      <span className={styles.chevron} aria-hidden="true">
        {showAll ? '↓' : '→'}
      </span>
    </button>
  )

  let body
  if (!history) body = <EmptyState>No events yet</EmptyState>
  else if (summary.total === 0)
    body = (
      <p className={styles.quiet}>{sinceMarker ? `Nothing happened since ${since}` : 'Nothing happened in the last hour'}</p>
    )
  else
    body = (
      <>
        <ul className={`${styles.figures} ${compact ? styles.compact : ''}`} aria-label="Summary">
          {figures.map((f) => (
            <li key={f.key} className={styles.figureItem}>
              <button
                type="button"
                className={`${styles.figure} ${styles[`figure_${f.key}`]}`}
                aria-label={compact ? `${f.count} ${f.label}` : undefined}
                title={compact ? `${f.count} ${f.label}: ${f.sub}` : undefined}
                data-zero={f.count === 0 ? 'true' : undefined}
                disabled={f.count === 0}
                aria-expanded={open === f.key}
                aria-controls={listId}
                onClick={() => setOpen((cur) => (cur === f.key ? null : f.key))}
              >
                {compact ? (
                  <>
                    <strong className={styles.count}>{f.count}</strong>
                    <span className={styles.detail}>{f.short}</span>
                  </>
                ) : (
                  <>
                    <strong className={styles.count}>
                      {f.count} {f.label}
                    </strong>
                    <span className={styles.detail}>{f.sub}</span>
                  </>
                )}
              </button>
            </li>
          ))}
        </ul>
        {expanded && (
          <ul id={listId} className={styles.agents} aria-label={`${expanded.count} ${expanded.label}`}>
            {expanded.entries.map((e) => (
              <li key={e.id} className={styles.agent}>
                <button type="button" className={styles.agentName} onClick={(ev) => onOpenAgent(e.agentId, ev.currentTarget)}>
                  {e.name}
                </button>
                {e.waitedMs !== undefined && expanded.key === 'answered' && (
                  <span className={styles.agentDetail}>waited {formatDuration(e.waitedMs)}</span>
                )}
                <time className={styles.agentTime} dateTime={new Date(e.at).toISOString()}>
                  {formatTimeOfDay(e.at)}
                </time>
              </li>
            ))}
          </ul>
        )}
      </>
    )

  return (
    <Card title={title} titleExtra={titleExtra} area="away" actions={compact ? undefined : toggleAll}>
      {body}
      {showAll && !compact && (
        <div id={logId} className={styles.log}>
          <EventsLog
            history={history}
            filter={filter}
            now={now}
            lastSeen={lastSeen}
            onClearMarker={onClearMarker}
            onOpenAgent={onOpenAgent}
          />
        </div>
      )}
    </Card>
  )
}
