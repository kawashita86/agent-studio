import type { McpHealthState } from '../../bridge/generated'
import { stateLabel } from './mcpModel'
import styles from './McpView.module.css'

const TONE: Record<string, string> = {
  connected: styles.toneOk,
  needs_auth: styles.toneWarn,
  pending: styles.toneWarn,
  failed: styles.toneErr,
  disabled: styles.toneOff,
  not_checked: styles.toneOff
}

export function StatusPill({
  state,
  detail,
  suffix,
  checking
}: {
  state: McpHealthState | null
  detail?: string
  suffix?: string
  checking?: boolean
}) {
  const label = state === null && !checking ? 'Not checked' : stateLabel(state)
  return (
    <span className={`${styles.pill} ${state ? TONE[state] : styles.toneOff}`} title={detail || undefined}>
      <span className={`${styles.dot} ${state === null && checking ? styles.dotPulse : ''}`} aria-hidden="true" />
      <span className={styles.capText}>
        {label}
        {suffix ? <span className={styles.pillSuffix}> · {suffix}</span> : null}
      </span>
    </span>
  )
}
