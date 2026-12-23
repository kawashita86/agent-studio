import { useEffect, useRef } from 'react'
import { STALE_NOTE } from './message'
import { lineLabel } from './model'
import { cancelDraft, draftFocused, draftKey, editComment, removeComment, saveDraft, setDraftText, type DiffComment, type Draft } from './store'
import styles from './Comments.module.css'

const FOCUS_ATTEMPTS = 30

/** "line 4", "removed lines 2-3". */
function where(item: DiffComment | Draft): string {
  const noun = item.start === item.end ? 'line' : 'lines'
  const prefix = item.kind === 'new' ? '' : item.kind === 'removed' ? 'removed ' : 'old '
  return `${prefix}${noun} ${lineLabel(item)}`
}

function Outdated({ item }: { item: DiffComment | Draft }) {
  return (
    <>
      <div className={styles.staleNote}>{STALE_NOTE}</div>
      <pre className={styles.quote}>{item.quoted.join('\n')}</pre>
    </>
  )
}

export function CommentCard({ agentId, comment, showFile }: { agentId: string; comment: DiffComment; showFile?: boolean }) {
  const label = `${comment.file}, ${where(comment)}`
  return (
    <div className={styles.card} role="group" aria-label={`Comment on ${label}`}>
      <div className={styles.meta}>{showFile ? label : where(comment)}</div>
      {comment.stale && <Outdated item={comment} />}
      <div className={styles.text}>{comment.text}</div>
      <div className={styles.actions}>
        <button type="button" className={styles.button} aria-label={`Edit comment on ${label}`} onClick={() => editComment(agentId, comment.id)}>
          Edit
        </button>
        <button type="button" className={styles.button} aria-label={`Remove comment on ${label}`} onClick={() => removeComment(agentId, comment.id)}>
          Remove
        </button>
      </div>
    </div>
  )
}

export function CommentEditor({ agentId, draft, onClosed }: { agentId: string; draft: Draft; onClosed?: () => void }) {
  const ref = useRef<HTMLTextAreaElement>(null)
  const key = draftKey(draft)

  // The diff library places the box after React rendered it, so focusing may need a few frames.
  useEffect(() => {
    if (!draft.focus) return
    let frame = 0
    let attempts = 0
    const focus = () => {
      const box = ref.current
      if (!box) return
      box.focus()
      if (document.activeElement === box || ++attempts >= FOCUS_ATTEMPTS) draftFocused(agentId, key)
      else frame = requestAnimationFrame(focus)
    }
    focus()
    return () => cancelAnimationFrame(frame)
  }, [agentId, key, draft.focus, draft.start, draft.end])

  const close = (action: (agentId: string, key: string) => void) => {
    action(agentId, key)
    onClosed?.()
  }

  return (
    <div className={styles.card}>
      <div className={styles.meta}>{where(draft)}</div>
      {draft.stale && <Outdated item={draft} />}
      <textarea
        ref={ref}
        className={styles.input}
        aria-label={`Comment on ${draft.file}, ${where(draft)}`}
        placeholder="Comment for the agent..."
        rows={3}
        value={draft.text}
        onChange={(e) => setDraftText(agentId, key, e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            // Not the app's "close panels" shortcut.
            e.preventDefault()
            e.stopPropagation()
            close(cancelDraft)
          } else if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
            e.preventDefault()
            e.stopPropagation()
            if (draft.text.trim()) close(saveDraft)
          }
        }}
      />
      <div className={styles.actions}>
        <button type="button" className={`${styles.button} ${styles.primary}`} disabled={!draft.text.trim()} onClick={() => close(saveDraft)}>
          Save
        </button>
        <button type="button" className={styles.button} onClick={() => close(cancelDraft)}>
          Cancel
        </button>
        <span className={styles.hint}>Ctrl/Cmd+Enter saves, Esc cancels</span>
      </div>
    </div>
  )
}
