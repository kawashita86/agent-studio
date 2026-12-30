import type { AgentChanges, OverviewSession, PrSummary } from '@shared/overview/types'
import { isEnded } from '@shared/overview/status'
import { formatAgo, formatClock, formatDuration } from './format'
import {
  CHECK_MARKS,
  agentLabel,
  aheadTitle,
  branchOf,
  checksText,
  diffText,
  dotKey,
  folderOf,
  isWebUrl,
  limitText,
  prLabel,
  quietText,
  statusLabel
} from './sessionFacts'
import styles from './Sessions.module.css'

export interface SessionItemProps {
  session: OverviewSession
  now: number
  /** True when the snapshot has agents of more than one provider. */
  showProvider: boolean
  /** Opens the details drawer; `trigger` gets the focus back when it closes. */
  onOpenDetails: (agentId: string, trigger: HTMLElement | null) => void
  onJumpToAgent: (agentId: string) => void
  /** True when this item is the one shown in the drawer. */
  selected?: boolean
}

/** Folder (unless it only repeats the repository name) and branch, or the short commit when detached. */
export function Where({ session, hideFolder }: { session: OverviewSession; hideFolder?: boolean }) {
  const branch = branchOf(session)
  const folder = hideFolder ? null : folderOf(session)
  return (
    <span className={styles.where} title={session.projectDir}>
      {folder && <span className={styles.folder}>{folder}</span>}
      {branch ? (
        <span className={styles.branch}>{branch}</span>
      ) : session.commit ? (
        <span className={`${styles.branch} ${styles.mono}`} title="Detached HEAD">
          {session.commit}
        </span>
      ) : null}
    </span>
  )
}

/** `+142 −37 · 6 files` and `↑2` when commits are not pushed; nothing when nothing changed. */
export function DiffStat({ changes }: { changes: AgentChanges | undefined }) {
  const files = diffText(changes)
  const ahead = aheadTitle(changes)
  if (!changes || (!files && !ahead)) return null
  return (
    <span className={styles.changes} data-testid="changes">
      {files && (
        <>
          <span className={styles.added}>+{changes.added}</span>
          <span className={styles.removed}>
            {'\u2212'}
            {changes.removed}
          </span>
          <span className={styles.changesFiles}>
            {'\u00b7'} {files}
          </span>
        </>
      )}
      {ahead && (
        <span className={styles.ahead} title={ahead}>
          {'\u2191'}
          {changes.ahead}
        </span>
      )}
    </span>
  )
}

/** The pull request of the agent's branch; opens its page in the browser. */
export function PrPill({ pr }: { pr: PrSummary | undefined }) {
  if (!pr) return null
  const open = () => {
    if (isWebUrl(pr.url)) window.hydra.openExternal(pr.url).catch(() => {})
  }
  const checks = checksText(pr)
  const label = checks ? `${prLabel(pr)}, ${checks}` : prLabel(pr)
  return (
    <button
      type="button"
      className={`${styles.prPill} ${styles[`pr_${pr.state}`]}`}
      onClick={open}
      title={checks ? `${checks}. Open ${pr.url}` : `Open ${pr.url}`}
      aria-label={`Open ${label} in the browser`}
    >
      {prLabel(pr)}
      {pr.checks && (
        <span className={styles[`checks_${pr.checks}`]} aria-hidden="true">
          {' '}
          {CHECK_MARKS[pr.checks]}
        </span>
      )}
    </button>
  )
}

/** The status dot, before the agent name. The status is its tooltip and its text for screen readers. */
export function StatusDot({ session }: { session: OverviewSession }) {
  const label = statusLabel(session)
  return (
    <span className={`${styles.statusDot} ${styles[dotKey(session)]}`} title={label}>
      <span className="visually-hidden">{label}</span>
    </span>
  )
}

/**
 * Compact status pill: the time in the state while live (`18m`), `exit 1` and when it ended otherwise.
 * `withWord` keeps the status word (`Idle 4m`) for places where the group heading does not say it.
 */
export function StatusPill({ session, now, withWord }: { session: OverviewSession; now: number; withWord?: boolean }) {
  const limit = limitText(session, now)
  // Silence at a limit is expected: the limit says it better.
  const quiet = limit ? null : quietText(session, now)
  const ended = isEnded(session.status)
  const endedAt = session.endedAt ?? session.statusSince
  const word = withWord ? statusLabel(session) : null
  const tone = session.status === 'working' ? 'green' : session.status === 'failed' ? 'red' : 'neutral'
  let text: string
  let ago: string | null = null
  if (ended) {
    const agoText = `${session.status === 'not-running' ? 'last active' : 'ended'} ${formatAgo(endedAt, now)}`
    if (session.status === 'failed' && session.exitCode !== undefined) {
      text = `exit ${session.exitCode}`
      ago = agoText
    } else {
      text = agoText
    }
  } else {
    text = formatDuration(now - session.statusSince, { compact: true })
  }
  return (
    <span className={`${styles.statusCell} ${limit ? styles.withLimit : ''}`.trim()}>
      <span className={`${styles.pill} ${styles[`pill_${tone}`]}`}>{word ? `${word} ${text}` : text}</span>
      {ago && (
        <span className={`${styles.duration} ${styles.endedAgo}`} title={formatClock(endedAt, now)}>
          {ago}
        </span>
      )}
      {limit && (
        <span className={styles.limit} title={limit}>
          {limit}
        </span>
      )}
      {quiet && (
        <span
          className={styles.quiet}
          title={session.lastOutputAt > 0 ? `Last output at ${formatClock(session.lastOutputAt, now)}` : undefined}
        >
          {quiet}
        </span>
      )}
    </span>
  )
}

export function SessionRow({
  session,
  now,
  showProvider,
  onOpenDetails,
  onJumpToAgent,
  selected,
  hideFolder,
  withWord
}: SessionItemProps & { hideFolder?: boolean; withWord?: boolean }) {
  return (
    <li className={`${styles.row} ${selected ? styles.selected : ''}`}>
      <button
        type="button"
        className={styles.rowMain}
        data-session-trigger={session.agentId}
        onClick={(e) => onOpenDetails(session.agentId, e.currentTarget)}
        aria-label={`Details of ${session.name}`}
      >
        <StatusDot session={session} />
        <span className={`${styles.cell} ${styles.colName}`}>
          <span className={styles.name} title={session.name}>
            {session.name}
          </span>
          <span className={styles.colAgent}>{agentLabel(session, showProvider)}</span>
        </span>
        <span className={`${styles.cell} ${styles.colWhere}`}>
          <Where session={session} hideFolder={hideFolder} />
        </span>
        <span className={`${styles.cell} ${styles.colChanges}`}>
          <DiffStat changes={session.changes} />
        </span>
        <span className={`${styles.cell} ${styles.colStatus}`}>
          <StatusPill session={session} now={now} withWord={withWord} />
        </span>
      </button>
      {/* Always present, so the columns of rows with and without a pull request line up. */}
      <span className={styles.prSlot}>
        <PrPill pr={session.changes?.pr} />
      </span>
      <button
        type="button"
        className={styles.jump}
        onClick={() => onJumpToAgent(session.agentId)}
        aria-label={`Jump to ${session.name}`}
      >
        Jump
      </button>
    </li>
  )
}
