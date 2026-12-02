import { Card } from './Card'
import { CountHistory } from './CountHistory'
import { ActivityCard } from './ActivityCard'
import { KeyboardHint, NeedsYouPanel } from './NeedsYouPanel'
import { SessionsCard } from './SessionsCard'
import { SinceAwayCard } from './SinceAwayCard'
import { StatusStrip } from './StatusStrip'
import type { OverviewModel } from './overviewModel'
import styles from './OverviewView.module.css'

const NO_POINTS: never[] = []

/** The count history chart opened from a chip or a lane header. */
export function ChartBlock({ m }: { m: OverviewModel }) {
  if (!m.chartKey) return null
  return (
    <CountHistory
      key={m.chartKey}
      metric={m.chartKey}
      points={m.historyPoints ?? NO_POINTS}
      starts={m.historyStarts ?? NO_POINTS}
      now={m.now}
      agentFilter={m.agentFilter}
      onClose={m.closeChart}
    />
  )
}

/** Status chips and the chart they open (Inbox and Cockpit). */
export function StatusBlock({ m }: { m: OverviewModel }) {
  return (
    <section className={styles.summaryBlock} aria-label="Agent statistics">
      <StatusStrip
        counts={m.counts}
        filter={m.statusFilter}
        onToggleFilter={m.toggleStatusFilter}
        onFocusNeeds={m.focusNeeds}
        onOpenChart={m.toggleChart}
        openChart={m.chartKey}
      />
      <ChartBlock m={m} />
    </section>
  )
}

export function NeedsYouCard({ m }: { m: OverviewModel }) {
  return (
    <Card
      title="Needs you"
      area="needs"
      attention={m.counts.needsYou > 0}
      meta={m.counts.needsYou > 0 ? m.counts.needsYou : undefined}
      focusRef={m.needsRef}
      actions={m.needsYou.length > 0 ? <KeyboardHint /> : undefined}
    >
      <NeedsYouPanel
        sessions={m.needsYou}
        now={m.now}
        showProvider={m.showProvider}
        onJumpToAgent={m.onJump}
        onOpenDetails={m.onOpenDetails}
        lastWait={m.lastWait}
      />
    </Card>
  )
}

export function AwayCard({ m, compact }: { m: OverviewModel; compact?: boolean }) {
  return (
    <SinceAwayCard
      history={m.history}
      filter={m.filter}
      now={m.now}
      lastSeen={m.lastSeen.marker}
      awayFrom={m.lastSeen.visitFrom}
      onClearMarker={m.lastSeen.clearMarker}
      onOpenAgent={m.onOpenDetails}
      sessions={m.allSessions}
      compact={compact}
    />
  )
}

export function SessionsPart({ m }: { m: OverviewModel }) {
  return (
    <SessionsCard
      sessions={m.sessions}
      now={m.now}
      showProvider={m.showProvider}
      selectedId={m.selectedId}
      onOpenDetails={m.onOpenDetails}
      onJumpToAgent={m.onJump}
      statusFilter={m.statusFilter}
      onClearFilter={m.clearStatusFilter}
    />
  )
}

export function ActivityPart({ m }: { m: OverviewModel }) {
  return <ActivityCard {...m.activity} />
}
