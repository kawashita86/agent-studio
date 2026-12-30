// Method, Merge button (or the reason it is off) and the confirmation.
import { useState } from 'react'
import { createPortal } from 'react-dom'
import type { GitBranchPr, GitMergeMethod } from '../../../bridge/generated'
import { ConfirmDialog } from '../../shared/ConfirmDialog'
import { METHOD_LABELS, mergeBlocker } from './model'
import { errorText } from './usePullRequest'
import styles from './PullRequest.module.css'

interface MergeControlsProps {
  projectDir: string
  pr: GitBranchPr
  /** Allowed by the repository; empty while unknown. */
  methods: GitMergeMethod[]
  /** `null` until counted: the confirmation must be able to warn. */
  unpushed: number | null
  onDone: () => Promise<void>
}

export function MergeControls({ projectDir, pr, methods, unpushed, onDone }: MergeControlsProps) {
  const [chosen, setMethod] = useState<GitMergeMethod | null>(null)
  // What the confirmation showed; a later refresh must not change what gets merged.
  const [asked, setAsked] = useState<{ number: number; base: string; head: string; method: GitMergeMethod } | null>(null)
  const [merging, setMerging] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)

  const method = chosen && methods.includes(chosen) ? chosen : methods.includes('squash') ? 'squash' : methods[0]
  const blocker =
    mergeBlocker(pr) ??
    (!method ? 'The merge methods of the repository are not known yet.' : unpushed === null ? 'Looking for commits that are not pushed...' : null)

  const merge = async (ask: NonNullable<typeof asked>) => {
    setAsked(null)
    setMerging(true)
    setProblem(null)
    try {
      await window.hydra.prMerge(projectDir, ask.number, ask.method, ask.head)
    } catch (err) {
      setProblem(errorText(err))
    } finally {
      await onDone()
      setMerging(false)
    }
  }

  return (
    <div className={styles.section}>
      <div className={styles.row}>
        <select className={styles.input} aria-label="Merge method" value={method ?? ''} onChange={(e) => setMethod(e.target.value as GitMergeMethod)}>
          {methods.map((m) => (
            <option key={m} value={m}>
              {METHOD_LABELS[m]}
            </option>
          ))}
        </select>
        <button
          type="button"
          className={styles.primary}
          disabled={blocker !== null || merging}
          onClick={() => method && setAsked({ number: pr.number, base: pr.baseRef, head: pr.headOid, method })}
        >
          {merging ? 'Merging...' : 'Merge'}
        </button>
        {blocker && <span className={styles.note}>{blocker}</span>}
      </div>
      {problem && (
        <p className={styles.error} role="alert">
          {problem}
        </p>
      )}
      {asked &&
        createPortal(
          <ConfirmDialog title={`Merge PR #${asked.number}?`} confirmLabel="Merge" onCancel={() => setAsked(null)} onConfirm={() => void merge(asked)}>
            <p>
              PR #{asked.number} goes into <strong>{asked.base}</strong> with <strong>{METHOD_LABELS[asked.method]}</strong>, at commit{' '}
              {asked.head.slice(0, 8)}.
            </p>
            {(unpushed ?? 0) > 0 && (
              <p>
                {unpushed === 1 ? '1 local commit is not pushed and will not be merged.' : `${unpushed} local commits are not pushed and will not be merged.`}
              </p>
            )}
          </ConfirmDialog>,
          document.body
        )}
    </div>
  )
}
