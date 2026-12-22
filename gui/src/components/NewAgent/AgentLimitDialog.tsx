// Shown when a creation is refused by the agent limit: stop an idle agent (the user picks) or raise the limit, then retry.
// Same look and keys as `ConfirmDialog` (Escape or a click outside cancels); nothing is stopped without a pick and a click.
import { useEffect, useRef, useState, type FormEvent } from 'react'
import { useNow } from '../../hooks/useOverview'
import dialog from '../shared/ConfirmDialog.module.css'
import styles from './AgentLimitDialog.module.css'
import { idleText, type IdleCandidate } from './agentLimit'

interface AgentLimitDialogProps {
  running: number
  limit: number
  candidates: IdleCandidate[]
  /** The limit that would make room; null when the hard limit does not allow it. */
  raiseTo: number | null
  busy: boolean
  error: string | null
  onStop: (agentId: string) => void
  onRaise: () => void
  onCancel: () => void
}

export function AgentLimitDialog({ running, limit, candidates, raiseTo, busy, error, onStop, onRaise, onCancel }: AgentLimitDialogProps) {
  const now = useNow()
  const [picked, setPicked] = useState<string | null>(null)
  // An agent that started working again is no longer offered, even if it was picked.
  const selected = candidates.some((c) => c.id === picked) ? picked : null
  const panelRef = useRef<HTMLFormElement>(null)

  useEffect(() => {
    const previous = document.activeElement
    panelRef.current?.querySelector<HTMLElement>('input, button')?.focus()
    return () => {
      if (previous instanceof HTMLElement) previous.focus()
    }
  }, [])

  useEffect(() => {
    // Capture phase, as in `ConfirmDialog`: the app's own shortcuts must not see Escape.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      e.preventDefault()
      e.stopPropagation()
      if (!busy) onCancel()
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [busy, onCancel])

  const submit = (e: FormEvent) => {
    e.preventDefault()
    if (selected && !busy) onStop(selected)
  }

  return (
    <div className={dialog.backdrop} onMouseDown={busy ? undefined : onCancel}>
      <form
        ref={panelRef}
        className={`${dialog.panel} ${styles.panel}`}
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="agent-limit-title"
        onMouseDown={(e) => e.stopPropagation()}
        onSubmit={submit}
      >
        <h2 id="agent-limit-title" className={dialog.title}>
          Agent limit reached
        </h2>
        <div className={dialog.body}>
          <p>
            {running} {running === 1 ? 'agent is' : 'agents are'} running; the limit is {limit}.
          </p>
          {candidates.length > 0 ? (
            <>
              <p>Pick an idle agent to stop. It stays in the list, and starting it again resumes its conversation.</p>
              <ul className={styles.list}>
                {candidates.map((c) => (
                  <li key={c.id}>
                    <label className={styles.row}>
                      <input
                        type="radio"
                        name="agent-to-stop"
                        checked={selected === c.id}
                        onChange={() => setPicked(c.id)}
                        disabled={busy}
                      />
                      <span className={styles.name}>{c.name}</span>
                      <span className={styles.project}>{c.project}</span>
                      <span className={styles.time}>{idleText(c, now)}</span>
                      {c.noSession && (
                        <span className={styles.warning}>No saved conversation yet: starting it again would begin a new one.</span>
                      )}
                    </label>
                  </li>
                ))}
              </ul>
            </>
          ) : (
            <p>No agent is idle right now.</p>
          )}
          {error && (
            <p className={styles.error} role="alert">
              {error}
            </p>
          )}
        </div>
        <div className={dialog.actions}>
          <button type="button" className={dialog.cancel} onClick={onCancel} disabled={busy}>
            Cancel
          </button>
          {raiseTo !== null && (
            <button type="button" className={dialog.cancel} onClick={onRaise} disabled={busy}>
              Raise limit to {raiseTo} and create
            </button>
          )}
          {candidates.length > 0 && (
            <button type="submit" className={dialog.confirm} disabled={busy || !selected}>
              Stop it and create
            </button>
          )}
        </div>
      </form>
    </div>
  )
}
