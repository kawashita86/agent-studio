// The keyboard way to start a comment: the "+" of the diff only appears under the pointer.
import { useState } from 'react'
import { anchorFromRange, type Anchor, type DiffModel } from './model'
import styles from './Comments.module.css'

export function LineForm({ model, onAnchor, onCancel }: { model: DiffModel; onAnchor: (anchor: Anchor) => void; onCancel: () => void }) {
  const [value, setValue] = useState('')
  const [removed, setRemoved] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const submit = (e: React.FormEvent) => {
    e.preventDefault()
    const match = /^\s*(\d+)(?:\s*-\s*(\d+))?\s*$/.exec(value)
    const start = Number(match?.[1])
    const anchor = match
      ? anchorFromRange(model, { start, end: Number(match[2] ?? start), side: removed ? 'deletions' : 'additions' })
      : null
    if (anchor) onAnchor(anchor)
    else setError(removed ? 'No such line in the old file.' : 'No such line in the file.')
  }

  return (
    <form
      className={styles.lineForm}
      onSubmit={submit}
      onKeyDown={(e) => {
        if (e.key !== 'Escape') return
        e.preventDefault()
        e.stopPropagation()
        onCancel()
      }}
    >
      <label className={styles.lineLabel}>
        Line or range
        <input
          autoFocus
          className={styles.lineInput}
          placeholder="12 or 10-14"
          value={value}
          onChange={(e) => {
            setValue(e.target.value)
            setError(null)
          }}
        />
      </label>
      <label className={styles.lineLabel}>
        <input type="checkbox" checked={removed} onChange={(e) => setRemoved(e.target.checked)} />
        Old file (removed lines)
      </label>
      <button type="submit" className={`${styles.button} ${styles.primary}`}>
        Comment
      </button>
      <button type="button" className={styles.button} onClick={onCancel}>
        Cancel
      </button>
      {error && (
        <span role="alert" className={styles.error}>
          {error}
        </span>
      )}
    </form>
  )
}
