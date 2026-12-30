// The pull request of the branch: facts, push, checks, merge.
import { useState } from 'react'
import type { OverviewSession } from '@shared/overview/types'
import type { GitBranchPr, GitMergeMethod, GitPrRange } from '../../../bridge/generated'
import type { ReviewAgent } from '../comments/ReviewBar'
import { Checks } from './Checks'
import { MergeControls } from './MergeControls'
import { commitsToPush, reviewLabel, stateLabel, uncommittedText } from './model'
import { errorText } from './usePullRequest'
import styles from './PullRequest.module.css'

interface PrViewProps {
  projectDir: string
  branch: string
  pr: GitBranchPr
  range: GitPrRange | null
  methods: GitMergeMethod[]
  agent: ReviewAgent
  session: OverviewSession | undefined
  onSendToAgent: (agentId: string, message: string) => Promise<boolean>
  onDone: () => Promise<void>
}

export function PrView({ projectDir, branch, pr, range, methods, agent, session, onSendToAgent, onDone }: PrViewProps) {
  const [pushing, setPushing] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)
  const open = pr.state === 'OPEN'
  const ahead = open ? commitsToPush(range) : 0
  const uncommitted = open ? uncommittedText(range?.uncommitted ?? 0) : null

  const push = async () => {
    setPushing(true)
    setProblem(null)
    try {
      await window.hydra.prPush(projectDir, branch)
    } catch (err) {
      setProblem(errorText(err))
    } finally {
      await onDone()
      setPushing(false)
    }
  }

  return (
    <>
      <div className={styles.section}>
        <h3 className={styles.title}>
          #{pr.number} {pr.title}
        </h3>
        <button
          type="button"
          className={styles.link}
          onClick={() => {
            if (/^https?:\/\//i.test(pr.url)) void window.hydra.openExternal(pr.url).catch(() => {})
          }}
        >
          Open on GitHub
        </button>
        <dl className={styles.facts}>
          <dt>State</dt>
          <dd>{stateLabel(pr)}</dd>
          <dt>Base</dt>
          <dd className={styles.mono}>{pr.baseRef}</dd>
          <dt>Review</dt>
          <dd>{reviewLabel(pr.reviewDecision)}</dd>
          {open && (
            <>
              <dt>Conflicts</dt>
              <dd>{pr.mergeable === 'CONFLICTING' ? 'Yes' : pr.mergeable === 'MERGEABLE' ? 'None' : 'Not known yet'}</dd>
            </>
          )}
        </dl>
        {ahead > 0 && (
          <div className={styles.row}>
            <button type="button" className={styles.button} disabled={pushing} onClick={() => void push()}>
              {pushing ? 'Pushing...' : `Push ${ahead} ${ahead === 1 ? 'commit' : 'commits'}`}
            </button>
          </div>
        )}
        {uncommitted && <p className={styles.note}>{uncommitted}</p>}
        {problem && (
          <p className={styles.error} role="alert">
            {problem}
          </p>
        )}
      </div>
      <Checks projectDir={projectDir} pr={pr} agent={agent} session={session} onSendToAgent={onSendToAgent} />
      {open && <MergeControls projectDir={projectDir} pr={pr} methods={methods} unpushed={range ? ahead : null} onDone={onDone} />}
    </>
  )
}
