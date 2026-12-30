// "Review with another model": another CLI reads the agent's changes and may not touch anything.
import { useEffect, useState } from 'react'
import type { OverviewSession } from '@shared/overview/types'
import type { ReviewAgent } from '../comments/ReviewBar'
import { Findings } from './Findings'
import { ReviewForm } from './ReviewForm'
import { checkSecondReview } from './run'
import { closeSecondReview, useSecondReview } from './store'
import styles from './SecondReview.module.css'

/** Events announce the end; this is for one that was missed (a reconnect). */
const CHECK_EVERY_SECONDS = 5

const elapsed = (seconds: number) => `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`

function Running({ agentId, runId, startedAt }: { agentId: string; runId: string; startedAt: number }) {
  const [now, setNow] = useState(Date.now)
  const seconds = Math.max(0, Math.floor((now - startedAt) / 1000))

  useEffect(() => {
    void checkSecondReview(agentId)
    let ticks = 0
    const timer = setInterval(() => {
      setNow(Date.now())
      if (++ticks % CHECK_EVERY_SECONDS === 0) void checkSecondReview(agentId)
    }, 1000)
    const off = window.hydra.onHeadlessRunEvent((event) => {
      if (event.runId === runId && !event.data) void checkSecondReview(agentId)
    })
    return () => {
      clearInterval(timer)
      off()
    }
  }, [agentId, runId])

  return (
    <div className={styles.row}>
      <span role="status">Reviewing... {elapsed(seconds)}</span>
      <button type="button" className={styles.button} onClick={() => void window.hydra.cancelHeadlessRun(runId).then(() => checkSecondReview(agentId))}>
        Cancel
      </button>
    </div>
  )
}

interface SecondReviewProps {
  projectDir: string
  agent: ReviewAgent
  session: OverviewSession | undefined
  onSendToAgent: (agentId: string, message: string) => Promise<boolean>
}

export function SecondReview({ projectDir, agent, session, onSendToAgent }: SecondReviewProps) {
  const { starting, runId, startedAt, result, failure } = useSecondReview(agent.id)
  const running = runId !== null && result === null

  return (
    <div className={styles.view}>
      <div className={styles.row}>
        <h3 className={styles.heading}>Review with another model</h3>
        <button type="button" className={`${styles.button} ${styles.back}`} onClick={() => closeSecondReview(agent.id)}>
          Back
        </button>
      </div>
      {starting && <p className={styles.note}>Starting the review...</p>}
      {running && <Running agentId={agent.id} runId={runId} startedAt={startedAt} />}
      {(failure ?? result?.error) && (
        <p className={styles.error} role="alert">
          {failure ?? result?.error}
        </p>
      )}
      {result && !result.error && <Findings agent={agent} session={session} result={result} onSendToAgent={onSendToAgent} />}
      {!starting && !running && <ReviewForm agentId={agent.id} agentProvider={agent.provider} projectDir={projectDir} />}
    </div>
  )
}
