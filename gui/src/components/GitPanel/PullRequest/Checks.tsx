// The checks of the pull request; a failed one can be handed to the agent, after a preview.
import { useState } from 'react'
import { createPortal } from 'react-dom'
import type { OverviewSession } from '@shared/overview/types'
import type { GitBranchPr, GitPrCheck } from '../../../bridge/generated'
import { ConfirmDialog } from '../../shared/ConfirmDialog'
import type { ReviewAgent } from '../comments/ReviewBar'
import { OpenReviewButton } from '../SecondReview/OpenReviewButton'
import { currentSendBlocker, sendBlocker } from '../comments/sendGate'
import { BUCKET_LABELS, checkMessage, checkName } from './model'
import { errorText } from './usePullRequest'
import styles from './PullRequest.module.css'

const MARKS: Record<GitPrCheck['bucket'], string> = { pass: '\u2713', fail: '\u2717', pending: '\u2026', skipping: '\u2013', cancel: '\u2298' }

interface ChecksProps {
  projectDir: string
  pr: GitBranchPr
  agent: ReviewAgent
  session: OverviewSession | undefined
  onSendToAgent: (agentId: string, message: string) => Promise<boolean>
}

interface Preview {
  message: string
  /** Why the message has no log. */
  noLog: string | null
}

export function Checks({ projectDir, pr, agent, session, onSendToAgent }: ChecksProps) {
  const [reading, setReading] = useState<GitPrCheck | null>(null)
  const [preview, setPreview] = useState<Preview | null>(null)
  const [problem, setProblem] = useState<string | null>(null)
  const [sent, setSent] = useState(false)
  const blocker = sendBlocker(agent, session)
  const failed = pr.checks.some((c) => c.bucket === 'fail')

  const open = async (check: GitPrCheck) => {
    setReading(check)
    setProblem(null)
    setSent(false)
    let log: string | null = null
    let noLog: string | null = 'This check has no log that can be read from here.'
    if (check.link) {
      try {
        const answer = await window.hydra.getPrCheckLog(projectDir, check.link)
        log = answer.text
        noLog = answer.unavailable
      } catch (err) {
        noLog = errorText(err)
      }
    }
    setReading(null)
    setPreview({ message: checkMessage(pr, check, log), noLog })
  }

  const send = async (message: string) => {
    setPreview(null)
    try {
      const why = await currentSendBlocker(agent.id)
      if (why) setProblem(why)
      else if (await onSendToAgent(agent.id, message)) setSent(true)
      else setProblem('The message could not be sent.')
    } catch (err) {
      setProblem(`The message was not sent: ${errorText(err)}`)
    }
  }

  return (
    <div className={styles.section}>
      <div className={styles.row}>
        <h3 className={styles.heading}>Checks</h3>
        <span className={styles.refresh}>
          <OpenReviewButton agentId={agent.id} base={pr.baseRef} />
        </span>
      </div>
      {pr.checks.length === 0 && <p className={styles.note}>No checks.</p>}
      <ul className={styles.checks}>
        {pr.checks.map((check) => (
          <li key={checkName(check)} className={styles.checkRow}>
            <span className={`${styles.bucket} ${styles[`bucket_${check.bucket}`]}`}>
              <span aria-hidden="true">{MARKS[check.bucket]}</span> {BUCKET_LABELS[check.bucket]}
            </span>
            {check.link && /^https?:\/\//i.test(check.link) ? (
              <button type="button" className={styles.link} onClick={() => void window.hydra.openExternal(check.link as string).catch(() => {})}>
                {checkName(check)}
              </button>
            ) : (
              <span className={styles.name}>{checkName(check)}</span>
            )}
            {check.bucket === 'fail' && (
              <button
                type="button"
                className={styles.button}
                disabled={blocker !== null || reading !== null}
                onClick={() => void open(check)}
                aria-label={`Send ${checkName(check)} to ${agent.name}`}
              >
                {reading === check ? 'Reading the log...' : 'Send to agent'}
              </button>
            )}
          </li>
        ))}
      </ul>
      {failed && (blocker ?? problem) && (
        <p className={styles.error} role="status">
          {blocker ?? problem}
        </p>
      )}
      {sent && (
        <p className={styles.sent} role="status">
          Sent to {agent.name}
        </p>
      )}
      {preview &&
        createPortal(
          <ConfirmDialog
            title={`Send this to ${agent.name}?`}
            confirmLabel="Send"
            confirmDisabled={blocker !== null}
            onCancel={() => setPreview(null)}
            onConfirm={() => void send(preview.message)}
          >
            {preview.noLog && <p>{preview.noLog}</p>}
            {blocker && <p role="status">{blocker}</p>}
            <pre className={styles.preview}>{preview.message}</pre>
          </ConfirmDialog>,
          document.body
        )}
    </div>
  )
}
