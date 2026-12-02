import styles from './LayoutHint.module.css'

interface LayoutHintProps {
  /** Opens the Cockpit layout and points at the switch. */
  onTry: () => void
  onDismiss: () => void
}

/** One-time line under the Overview header that points at the layout switch. */
export function LayoutHint({ onTry, onDismiss }: LayoutHintProps) {
  return (
    <div className={styles.hint} role="note">
      <span>
        <strong>New:</strong> Cockpit and Board layouts.{' '}
        <button type="button" className={styles.try} onClick={onTry}>
          Try them <span aria-hidden="true">{'→'}</span>
        </button>
      </span>
      <button type="button" className={styles.dismiss} onClick={onDismiss} aria-label="Dismiss the layouts hint">
        <span aria-hidden="true">{'×'}</span>
      </button>
    </div>
  )
}
