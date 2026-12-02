import { Where, StatusDot, StatusPill, DiffStat, PrPill, type SessionItemProps } from './SessionRow'
import { agentLabel } from './sessionFacts'
import styles from './Sessions.module.css'

/** A session as a card (Board layout): name, where, diff, status, PR and Jump. */
export function BoardCard({
  session,
  now,
  showProvider,
  onOpenDetails,
  onJumpToAgent,
  selected
}: SessionItemProps) {
  return (
    <li className={`${styles.boardCard} ${selected ? styles.selected : ''}`}>
      <button
        type="button"
        className={styles.boardCardMain}
        data-session-trigger={session.agentId}
        onClick={(e) => onOpenDetails(session.agentId, e.currentTarget)}
        aria-label={`Details of ${session.name}`}
      >
        <span className={styles.boardTitle}>
          <StatusDot session={session} />
          <span className={styles.boardName} title={session.name}>
            {session.name}
          </span>
        </span>
        <Where session={session} />
        <DiffStat changes={session.changes} />
        <StatusPill session={session} now={now} />
        <span className={styles.boardAgent}>{agentLabel(session, showProvider)}</span>
      </button>
      <PrPill pr={session.changes?.pr} />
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
