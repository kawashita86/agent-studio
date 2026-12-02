import type { ReactNode, Ref } from 'react'
import styles from './OverviewView.module.css'

interface CardProps {
  title: string
  /** Muted, normal-weight text after the title (for example ` · since 14:02`); part of the card's name. */
  titleExtra?: string
  /** Grid area name, see OverviewView.module.css; leave out when the card is not placed by the Inbox grid. */
  area?: 'needs' | 'away' | 'sessions' | 'activity'
  /** Short text on the right of the title. */
  meta?: ReactNode
  /** Controls placed in the header, before the meta text. */
  actions?: ReactNode
  /** Makes the card focusable by code (not by Tab), so a chip can bring the user here. */
  focusRef?: Ref<HTMLElement>
  /** Highlights the card with an amber accent (stripe, pulsing dot, pill count). */
  attention?: boolean
  children: ReactNode
}

export function Card({ title, titleExtra, area, meta, actions, attention, focusRef, children }: CardProps) {
  return (
    <section className={`${styles.card} ${area ? styles[area] : ''} ${attention ? styles.attention : ''}`}
      data-attention={attention ? 'true' : undefined}
      aria-label={titleExtra ? `${title}${titleExtra}` : title}
      ref={focusRef}
      tabIndex={focusRef ? -1 : undefined}
    >
      <header className={styles.cardHeader}>
        <h3 className={styles.cardTitle}>
          {attention && <span className={styles.attentionDot} aria-hidden="true" />}
          {title}
          {titleExtra && <span className={styles.cardTitleExtra}>{titleExtra}</span>}
        </h3>
        {(actions || meta !== undefined) && (
          <div className={styles.cardHeaderEnd}>
            {actions}
            {meta !== undefined && <span className={styles.cardMeta}>{meta}</span>}
          </div>
        )}
      </header>
      <div className={styles.cardBody}>{children}</div>
    </section>
  )
}

export function EmptyState({ children }: { children: ReactNode }) {
  return <p className={styles.empty}>{children}</p>
}
