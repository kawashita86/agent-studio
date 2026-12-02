import { useId, useMemo, useState } from 'react'
import type { HistoryResponse } from '@shared/overview/types'
import { Card, EmptyState } from './Card'
import { EventRow } from './EventRow'
import rowStyles from './EventRow.module.css'
import { EventsLog } from './EventsLog'
import { eventsForProject } from './sinceAway'
import styles from './LatestCard.module.css'

export const LATEST_COUNT = 5

interface LatestCardProps {
  history: HistoryResponse | null
  /** Project directory to show, `''` for all. */
  filter: string
  now: number
  /** The log's "New since" marker, see `useLastSeen`. */
  lastSeen: number | null
  onClearMarker: () => void
  onOpenAgent: (agentId: string, trigger: HTMLElement) => void
}

/** The last few events (Cockpit rail). "All events" swaps them for the full log inside the same card. */
export function LatestCard({ history, filter, now, lastSeen, onClearMarker, onOpenAgent }: LatestCardProps) {
  const [showAll, setShowAll] = useState(false)
  const logId = useId()
  const latest = useMemo(
    () => eventsForProject(history, filter).sort((a, b) => b.at - a.at).slice(0, LATEST_COUNT),
    [history, filter]
  )

  const toggle = (
    <button type="button" className={styles.toggle} aria-expanded={showAll} aria-controls={logId} onClick={() => setShowAll((v) => !v)}>
      {showAll ? (
        <>
          <span aria-hidden="true">{'←'}</span> Latest only
        </>
      ) : (
        <>
          All events <span aria-hidden="true">{'→'}</span>
        </>
      )}
    </button>
  )

  return (
    <Card title="Latest" actions={toggle}>
      <div id={logId}>
        {showAll ? (
          <EventsLog
            history={history}
            filter={filter}
            now={now}
            lastSeen={lastSeen}
            onClearMarker={onClearMarker}
            onOpenAgent={onOpenAgent}
          />
        ) : latest.length === 0 ? (
          <EmptyState>No events yet</EmptyState>
        ) : (
          <ul className={rowStyles.list} aria-label="Latest events">
            {latest.map((e) => (
              <EventRow key={e.id} event={e} now={now} onOpenAgent={onOpenAgent} />
            ))}
          </ul>
        )}
      </div>
    </Card>
  )
}
