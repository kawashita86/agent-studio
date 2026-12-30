// What the reviewer found, and handing the chosen points to the agent after a preview.
import { useState } from 'react'
import { createPortal } from 'react-dom'
import { PROVIDER_LABELS } from '@shared/types'
import type { OverviewSession } from '@shared/overview/types'
import type { ReviewResult } from '../../../bridge/generated'
import { ConfirmDialog } from '../../shared/ConfirmDialog'
import type { ReviewAgent } from '../comments/ReviewBar'
import { currentSendBlocker, sendBlocker } from '../comments/sendGate'
import { findingsMessage, place, textMessage } from './message'
import { refreshOutdated } from './run'
import { setSecondReview, useSecondReview } from './store'
import styles from './SecondReview.module.css'

const SEVERITY = { high: 'High', medium: 'Medium', low: 'Low' } as const

interface FindingsProps {
  agent: ReviewAgent
  session: OverviewSession | undefined
  result: ReviewResult
  onSendToAgent: (agentId: string, message: string) => Promise<boolean>
}

export function Findings({ agent, session, result, onSendToAgent }: FindingsProps) {
  const { checked, sent } = useSecondReview(agent.id)
  const [preview, setPreview] = useState<string | null>(null)
  const [problem, setProblem] = useState<string | null>(null)
  const blocker = sendBlocker(agent, session)
  const { report, run } = result
  const reviewer = `${PROVIDER_LABELS[run.provider]}, ${run.model}`
  const chosen = report?.findings.filter((_, i) => checked.includes(i)) ?? []

  const open = async () => {
    setProblem(null)
    setSecondReview(agent.id, { sent: false })
    await refreshOutdated(agent.id)
    setPreview(report ? findingsMessage(reviewer, chosen) : textMessage(reviewer, result.text))
  }

  const send = async (message: string) => {
    setPreview(null)
    try {
      const why = await currentSendBlocker(agent.id)
      if (why) setProblem(why)
      else if (await onSendToAgent(agent.id, message)) setSecondReview(agent.id, { sent: true })
      else setProblem('The message could not be sent.')
    } catch (err) {
      setProblem(`The message was not sent: ${err instanceof Error ? err.message : String(err)}`)
    }
  }

  const outdated = result.outdated && (
    <p className={styles.warning} role="status">
      The files changed after the review started: it may be outdated.
    </p>
  )
  const canSend = report ? chosen.length > 0 : true

  return (
    <div className={styles.section}>
      <h3 className={styles.heading}>Review by {reviewer}</h3>
      {outdated}
      {report ? (
        <>
          {report.summary && <p className={styles.summary}>{report.summary}</p>}
          {report.findings.length === 0 && <p className={styles.note}>No problems found.</p>}
          <ul className={styles.findings}>
            {report.findings.map((f, i) => (
              <li key={i} className={styles.finding}>
                <label className={styles.findingHead}>
                  <input
                    type="checkbox"
                    checked={checked.includes(i)}
                    onChange={(e) =>
                      setSecondReview(agent.id, { checked: e.target.checked ? [...checked, i] : checked.filter((n) => n !== i) })
                    }
                  />
                  <span className={styles[`severity_${f.severity}`]}>{SEVERITY[f.severity]}</span>
                  <span className={styles.title}>{f.title}</span>
                </label>
                <span className={styles.place}>{place(f)}</span>
                <p className={styles.comment}>{f.comment}</p>
              </li>
            ))}
          </ul>
        </>
      ) : (
        <pre className={styles.preview}>{result.text}</pre>
      )}
      {(!report || report.findings.length > 0) && (
        <button type="button" className={styles.primary} disabled={!canSend || blocker !== null} onClick={() => void open()}>
          {report ? `Send ${chosen.length} to ${agent.name}` : `Send all to ${agent.name}`}
        </button>
      )}
      {(blocker ?? problem) && (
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
            onConfirm={() => void send(preview)}
          >
            {outdated}
            {blocker && <p role="status">{blocker}</p>}
            <pre className={styles.preview}>{preview}</pre>
          </ConfirmDialog>,
          document.body
        )}
    </div>
  )
}
