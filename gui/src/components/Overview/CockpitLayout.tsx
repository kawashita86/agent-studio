import { LimitsCard } from './LimitsBar'
import { LatestCard } from './LatestCard'
import { ActivityPart, AwayCard, NeedsYouCard, SessionsPart, StatusBlock } from './parts'
import type { OverviewModel } from './overviewModel'
import styles from './CockpitLayout.module.css'

/** B · Cockpit: what you act on on the left, what you glance at in a rail on the right. */
export function CockpitLayout({ m }: { m: OverviewModel }) {
  return (
    <>
      <StatusBlock m={m} />
      <div className={styles.cockpit}>
        <div className={styles.main}>
          <NeedsYouCard m={m} />
          <SessionsPart m={m} />
        </div>
        <aside className={styles.rail} aria-label="At a glance">
          {m.usage !== undefined && (
            <LimitsCard state={m.usage} projectDir={m.filter} onOpenReport={m.onOpenUsageReport} />
          )}
          <AwayCard m={m} compact />
          <ActivityPart m={m} />
          <LatestCard
            history={m.history}
            filter={m.filter}
            now={m.now}
            lastSeen={m.lastSeen.marker}
            onClearMarker={m.lastSeen.clearMarker}
            onOpenAgent={m.onOpenDetails}
          />
        </aside>
      </div>
    </>
  )
}
