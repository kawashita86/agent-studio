import { ActivityPart, AwayCard, NeedsYouCard, SessionsPart, StatusBlock } from './parts'
import type { OverviewModel } from './overviewModel'
import styles from './OverviewView.module.css'

/** A · Inbox: one column, what needs you first. */
export function InboxLayout({ m }: { m: OverviewModel }) {
  return (
    <>
      <StatusBlock m={m} />
      <div className={styles.grid}>
        <NeedsYouCard m={m} />
        <AwayCard m={m} />
        <SessionsPart m={m} />
        <ActivityPart m={m} />
      </div>
    </>
  )
}
