// No open pull request: what it would contain, and "Push and create".
import { useEffect, useState } from 'react'
import type { GitPrRange } from '../../../bridge/generated'
import { createBlocker, defaultBody, defaultTitle, uncommittedText } from './model'
import { errorText } from './usePullRequest'
import styles from './PullRequest.module.css'

interface CreateFormProps {
  projectDir: string
  branch: string
  base: string
  defaultBranch: string
  range: GitPrRange | null
  onBaseChange: (base: string) => void
  onDone: () => Promise<void>
}

export function CreateForm({ projectDir, branch, base, defaultBranch, range, onBaseChange, onDone }: CreateFormProps) {
  const [title, setTitle] = useState<string | null>(null)
  const [body, setBody] = useState<string | null>(null)
  const [draft, setDraft] = useState(false)
  const [branches, setBranches] = useState<string[]>([])
  const [creating, setCreating] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)

  useEffect(() => {
    window.hydra.gitListBaseBranches(projectDir).then(
      (all) => setBranches(all.filter((b) => b.isRemote).map((b) => b.name.replace(/^[^/]+\//, ''))),
      () => setBranches([])
    )
  }, [projectDir])

  const commits = range?.commits ?? []
  const titleValue = title ?? defaultTitle(branch, commits)
  const blocker = createBlocker(branch, base, range)
  const options = [...new Set([base, defaultBranch, ...branches].filter(Boolean))]
  const uncommitted = uncommittedText(range?.uncommitted ?? 0)

  const create = async () => {
    setCreating(true)
    setProblem(null)
    try {
      await window.hydra.prCreate(projectDir, { branch, base, title: titleValue.trim(), body: body ?? defaultBody(commits), draft })
    } catch (err) {
      setProblem(errorText(err))
    } finally {
      // Also after a failure: the push may have worked, or the request may only have timed out.
      await onDone()
      setCreating(false)
    }
  }

  return (
    <form
      className={styles.section}
      aria-label="New pull request"
      onSubmit={(e) => {
        e.preventDefault()
        void create()
      }}
    >
      <label className={styles.field}>
        Base
        <select className={styles.input} value={base} onChange={(e) => onBaseChange(e.target.value)}>
          {options.map((name) => (
            <option key={name} value={name}>
              {name}
            </option>
          ))}
        </select>
      </label>
      <label className={styles.field}>
        Title
        <input className={styles.input} value={titleValue} onChange={(e) => setTitle(e.target.value)} />
      </label>
      <label className={styles.field}>
        Description
        <textarea className={styles.input} rows={5} value={body ?? defaultBody(commits)} onChange={(e) => setBody(e.target.value)} />
      </label>
      <label className={styles.check}>
        <input type="checkbox" checked={draft} onChange={(e) => setDraft(e.target.checked)} />
        Draft
      </label>
      {commits.length > 0 && (
        <div>
          <h3 className={styles.heading}>Commits ({range?.total})</h3>
          <ul className={styles.commits}>
            {commits.map((c) => (
              <li key={c.hash}>
                <span className={styles.mono}>{c.shortHash}</span> {c.message}
              </li>
            ))}
            {(range?.total ?? 0) > commits.length && <li>and {(range?.total ?? 0) - commits.length} more</li>}
          </ul>
        </div>
      )}
      {uncommitted && <p className={styles.note}>{uncommitted}</p>}
      <div className={styles.row}>
        <button type="submit" className={styles.primary} disabled={blocker !== null || creating || !titleValue.trim()}>
          {creating ? 'Creating...' : 'Push and create'}
        </button>
        {blocker && <span className={styles.note}>{blocker}</span>}
      </div>
      {problem && (
        <p className={styles.error} role="alert">
          {problem}
        </p>
      )}
    </form>
  )
}
