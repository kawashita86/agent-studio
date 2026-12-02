import type { HistoryResponse } from '@shared/overview/types'
import { useAway } from './useAway'
import styles from './AwayChip.module.css'

interface AwayChipProps {
  history: HistoryResponse | null
  filter: string
  now: number
  awayFrom: number | null
  open: boolean
  onToggle: () => void
}

/** `Since 14:02 · 3 finished · 1 failed ▾` in the Board header; opens the "since you were away" card. */
export function AwayChip({ history, filter, now, awayFrom, open, onToggle }: AwayChipProps) {
  const { sinceMarker, since, summary } = useAway(history, filter, now, awayFrom)
  return (
    <button type="button" className={styles.chip} aria-expanded={open} onClick={onToggle} title="Since you were away">
      <span className={styles.since}>{sinceMarker ? `Since ${since}` : 'Last hour'}</span>
      <span className={summary.finished.length > 0 ? styles.finished : styles.zero}>{summary.finished.length} finished</span>
      <span className={summary.failed.length > 0 ? styles.failed : styles.zero}>{summary.failed.length} failed</span>
      <span aria-hidden="true">{open ? '▴' : '▾'}</span>
    </button>
  )
}
