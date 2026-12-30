import { openSecondReview } from './store'
import styles from './SecondReview.module.css'

export function OpenReviewButton({ agentId, base }: { agentId: string; base?: string }) {
  return (
    <button type="button" className={styles.button} onClick={() => openSecondReview(agentId, base)}>
      Review with another model
    </button>
  )
}
