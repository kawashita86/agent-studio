// The bar under the Changes tab: how many comments there are, and what to do with them.
import { useEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import type { AgentStatus } from '@shared/types'
import type { OverviewSession } from '@shared/overview/types'
import { ConfirmDialog } from '../../shared/ConfirmDialog'
import { CommentCard, CommentEditor } from './CommentCard'
import { formatReviewMessage } from './message'
import { diffModel } from './model'
import { sendBlocker } from './sendGate'
import { discardReview, getReview, recheck, removeSent, useReview } from './store'
import styles from './Comments.module.css'

const SENT_NOTICE_MS = 6000

export interface ReviewAgent {
  id: string
  name: string
  status: AgentStatus
}

interface ReviewBarProps {
  agent: ReviewAgent
  session: OverviewSession | undefined
  projectDir: string
  /** The same function the Chat message box sends with. */
  onSend: (agentId: string, message: string) => Promise<boolean>
  onOpenFile: (file: string) => void
}

const plural = (n: number) => `${n} ${n === 1 ? 'comment' : 'comments'}`

/** `null` when the comments were sent, else why not. */
async function sendReview(agentId: string, projectDir: string, onSend: ReviewBarProps['onSend']): Promise<string | null> {
  // The agent may have edited files since they were shown.
  let newlyStale = 0
  for (const file of new Set(getReview(agentId).comments.map((c) => c.file))) {
    const contents = await window.hydra.gitFileContents(projectDir, file)
    newlyStale += recheck(agentId, file, diffModel(file, contents.original, contents.modified))
  }
  if (newlyStale > 0) return 'The code changed since some comments. Check them, then send again.'

  // Ask again right before typing: a permission dialog may have opened.
  const [agents, overview] = await Promise.all([window.hydra.listAgents(), window.hydra.getOverview().catch(() => null)])
  const blocker = sendBlocker(
    agents.find((a) => a.id === agentId),
    overview?.sessions.find((s) => s.agentId === agentId)
  )
  if (blocker) return blocker

  const comments = getReview(agentId).comments
  if (comments.length === 0) return null
  if (!(await onSend(agentId, formatReviewMessage(comments)))) return 'The comments could not be sent. They are kept here.'
  removeSent(agentId, comments)
  return null
}

export function ReviewBar({ agent, session, projectDir, onSend, onOpenFile }: ReviewBarProps) {
  const { comments, drafts } = useReview(agent.id)
  const [sending, setSending] = useState(false)
  const [confirming, setConfirming] = useState(false)
  const [listed, setListed] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)
  const [sent, setSent] = useState<number | null>(null)
  const inFlight = useRef(false)

  useEffect(() => {
    if (sent === null) return
    const id = setTimeout(() => setSent(null), SENT_NOTICE_MS)
    return () => clearTimeout(id)
  }, [sent])

  const count = comments.length
  const blocker = sendBlocker(agent, session)

  const send = async () => {
    if (inFlight.current) return
    inFlight.current = true
    setSending(true)
    setProblem(null)
    setSent(null)
    const before = getReview(agent.id).comments.length
    try {
      const failure = await sendReview(agent.id, projectDir, onSend)
      if (failure) setProblem(failure)
      else setSent(before)
    } catch (err) {
      setProblem(`The comments were not sent: ${err instanceof Error ? err.message : String(err)}`)
    } finally {
      inFlight.current = false
      setSending(false)
    }
  }

  return (
    <>
      {sent !== null && (
        <div className={styles.sent} role="status">
          Sent {plural(sent)} to {agent.name}
        </div>
      )}
      {count > 0 && (
        <div className={styles.bar} role="region" aria-label="Diff comments">
          {listed && (
            <div className={styles.list}>
              {comments.map((c) => {
                const draft = drafts.find((d) => d.editing === c.id)
                return (
                  <div key={c.id}>
                    <button type="button" className={styles.fileLink} onClick={() => onOpenFile(c.file)}>
                      {c.file}
                    </button>
                    {draft ? <CommentEditor agentId={agent.id} draft={draft} /> : <CommentCard agentId={agent.id} comment={c} />}
                  </div>
                )
              })}
            </div>
          )}
          <div className={styles.barRow}>
            <button type="button" className={styles.count} aria-expanded={listed} onClick={() => setListed((v) => !v)}>
              {plural(count)}
            </button>
            <button type="button" className={`${styles.button} ${styles.primary} ${styles.send}`} disabled={blocker !== null || sending} onClick={() => void send()}>
              {sending ? 'Sending...' : `Send to ${agent.name}`}
            </button>
            <button type="button" className={styles.button} disabled={sending} onClick={() => setConfirming(true)}>
              Discard
            </button>
          </div>
          {(blocker ?? problem) && (
            <div className={styles.error} role="status">
              {blocker ?? problem}
            </div>
          )}
        </div>
      )}
      {confirming &&
        createPortal(
          <ConfirmDialog
            title={`Discard ${plural(count)}?`}
            confirmLabel="Discard"
            danger
            onCancel={() => setConfirming(false)}
            onConfirm={() => {
              setConfirming(false)
              setProblem(null)
              discardReview(agent.id)
            }}
          >
            <p>The comments for {agent.name} have not been sent.</p>
          </ConfirmDialog>,
          document.body
        )}
    </>
  )
}
