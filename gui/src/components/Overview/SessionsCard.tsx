// Adapted from agent-lookout (MIT, © 2026 Idris Olubisi): src/dashboard/components/sessions/SessionsCard.tsx

import { useMemo, useState } from 'react'
import type { OverviewSession } from '@shared/overview/types'
import { groupByRepo, groupByStatus, type SessionGroup } from '@shared/overview/grouping'
import { Card, EmptyState } from './Card'
import { SessionRow, type SessionItemProps } from './SessionRow'
import { STATUS_FILTER_LABELS, type StatusFilter } from './StatusStrip'
import { folderOf, repoOf } from './sessionFacts'
import styles from './Sessions.module.css'

export type SessionsLayout = 'list' | 'repos'

export const LAYOUT_STORAGE_KEY = 'agentStudio.overview.sessionsLayout'

const LAYOUTS: { id: SessionsLayout; label: string }[] = [
  { id: 'list', label: 'Status' },
  { id: 'repos', label: 'Repos' }
]

function readLayout(): SessionsLayout {
  try {
    const stored = localStorage.getItem(LAYOUT_STORAGE_KEY)
    return LAYOUTS.some((l) => l.id === stored) ? (stored as SessionsLayout) : 'list'
  } catch {
    return 'list'
  }
}

/**
 * The Sessions card used to have a Board segment; the Board layout of the Overview replaced it.
 * A stored `board` choice becomes `list`. Returns true when it did, so the caller can move the user to the Board layout.
 */
export function migrateStoredBoardSegment(): boolean {
  try {
    if (localStorage.getItem(LAYOUT_STORAGE_KEY) !== 'board') return false
    localStorage.setItem(LAYOUT_STORAGE_KEY, 'list')
    return true
  } catch {
    return false
  }
}

function writeLayout(layout: SessionsLayout): void {
  try {
    localStorage.setItem(LAYOUT_STORAGE_KEY, layout)
  } catch {
    /* storage unavailable */
  }
}

interface SessionsCardProps {
  sessions: OverviewSession[]
  now: number
  showProvider: boolean
  selectedId: string | null
  onOpenDetails: SessionItemProps['onOpenDetails']
  onJumpToAgent: SessionItemProps['onJumpToAgent']
  /** Shows only sessions with this status; set from the status strip. */
  statusFilter?: StatusFilter | null
  onClearFilter?: () => void
}

function Groups({
  groups,
  repos,
  selectedId,
  ...rest
}: {
  groups: SessionGroup[]
  repos: boolean
  selectedId: string | null
} & Omit<SessionsCardProps, 'sessions' | 'selectedId' | 'statusFilter' | 'onClearFilter'>) {
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set())
  const toggle = (key: string) =>
    setExpanded((prev) => {
      const next = new Set(prev)
      if (!next.delete(key)) next.add(key)
      return next
    })

  return (
    <div className={styles.listWrap}>
      {groups.map((group) => {
        const capped = group.limit !== undefined && group.sessions.length > group.limit
        const open = expanded.has(group.key)
        const shown = capped && !open ? group.sessions.slice(0, group.limit) : group.sessions
        return (
          <section key={group.key} className={styles.group} aria-label={group.label}>
            <h4 className={styles.groupHeading}>
              <span>{group.label}</span>
              <span className={styles.groupCount}>{group.sessions.length}</span>
            </h4>
            <ul className={styles.rows}>
              {shown.map((s) => (
                <SessionRow
                  key={s.agentId}
                  session={s}
                  selected={s.agentId === selectedId}
                  hideFolder={repos && folderOf(s) === group.label}
                  withWord={repos || group.key === 'review'}
                  {...rest}
                />
              ))}
            </ul>
            {capped && (
              <button
                type="button"
                className={styles.showMore}
                aria-expanded={open}
                onClick={() => toggle(group.key)}
              >
                {open ? 'Show less' : `Show ${group.sessions.length - shown.length} more`}
              </button>
            )}
          </section>
        )
      })}
    </div>
  )
}

export function SessionsCard({ sessions: all, selectedId, statusFilter, onClearFilter, ...rest }: SessionsCardProps) {
  const [layout, setLayout] = useState<SessionsLayout>(readLayout)

  const choose = (next: SessionsLayout) => {
    setLayout(next)
    writeLayout(next)
  }

  const sessions = useMemo(
    () => (statusFilter ? all.filter((s) => s.status === statusFilter) : all),
    [all, statusFilter]
  )
  const statusGroups = useMemo(() => groupByStatus(sessions), [sessions])
  const repoGroups = useMemo(() => groupByRepo(sessions, repoOf), [sessions])

  const control = (
    <>
      {statusFilter && (
        <button
          type="button"
          className={styles.filterChip}
          onClick={onClearFilter}
          aria-label={`Clear filter: ${STATUS_FILTER_LABELS[statusFilter]}`}
          title="Show all statuses"
        >
          Filtered: {STATUS_FILTER_LABELS[statusFilter]} <span aria-hidden="true">×</span>
        </button>
      )}
      <div className={styles.segmented} role="group" aria-label="Sessions layout">
        {LAYOUTS.map((l) => (
          <button
            key={l.id}
            type="button"
            className={`${styles.segment} ${layout === l.id ? styles.segmentActive : ''}`}
            aria-pressed={layout === l.id}
            onClick={() => choose(l.id)}
          >
            {l.label}
          </button>
        ))}
      </div>
    </>
  )

  let body
  if (sessions.length === 0) {
    body = (
      <EmptyState>
        {statusFilter ? `No ${STATUS_FILTER_LABELS[statusFilter].toLowerCase()} agents` : 'No agents in this project'}
      </EmptyState>
    )
  } else if (layout === 'repos') {
    body = <Groups groups={repoGroups} repos selectedId={selectedId} {...rest} />
  } else if (statusGroups.length === 0) {
    body = <EmptyState>Everything needs you. See the panel above.</EmptyState>
  } else {
    body = <Groups groups={statusGroups} repos={false} selectedId={selectedId} {...rest} />
  }

  return (
    <Card title="Sessions" area="sessions" meta={sessions.length} actions={control}>
      {body}
    </Card>
  )
}
