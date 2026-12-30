// The "Pull request" tab of the Git panel: the branch checked out in the agent's folder, from push to merge.
import type { OverviewSession } from '@shared/overview/types'
import type { ReviewAgent } from '../comments/ReviewBar'
import { CreateForm } from './CreateForm'
import { PrView } from './PrView'
import { usePullRequest } from './usePullRequest'
import styles from './PullRequest.module.css'

interface PullRequestTabProps {
  projectDir: string
  agent: ReviewAgent
  session: OverviewSession | undefined
  onSendToAgent: (agentId: string, message: string) => Promise<boolean>
  onPushed: () => Promise<void>
}

export function PullRequestTab({ projectDir, agent, session, onSendToAgent, onPushed }: PullRequestTabProps) {
  const { status, repo, range, base, setBase, loading, refresh, error } = usePullRequest(projectDir)
  const branch = status?.branch ?? null
  const pr = status?.pr ?? null
  // A finished pull request makes room for a new one only when there is something new.
  const again = pr !== null && pr.state !== 'OPEN' && (range?.beyondHead ?? range?.total ?? 0) > 0

  const done = async () => {
    await Promise.all([refresh(), onPushed()])
  }

  return (
    <div className={styles.tab}>
      <div className={styles.row}>
        <span className={styles.mono}>{branch}</span>
        <button type="button" className={`${styles.button} ${styles.refresh}`} disabled={loading} onClick={() => void refresh()}>
          {loading ? 'Loading...' : 'Refresh pull request'}
        </button>
      </div>
      {error && (
        <p className={styles.error} role="alert">
          {error}
        </p>
      )}
      {status && !branch && <p className={styles.note}>HEAD is detached. Check out a branch to open a pull request.</p>}
      {branch && pr && (
        <PrView
          key={pr.number}
          projectDir={projectDir}
          branch={branch}
          pr={pr}
          range={range}
          methods={repo?.methods ?? []}
          agent={agent}
          session={session}
          onSendToAgent={onSendToAgent}
          onDone={done}
        />
      )}
      {/* Only after GitHub answered: an error must not look like "no pull request". */}
      {branch && repo && (pr === null || again) && (
        <CreateForm
          key={branch}
          projectDir={projectDir}
          branch={branch}
          base={base}
          defaultBranch={repo.defaultBranch}
          range={range}
          onBaseChange={setBase}
          onDone={done}
        />
      )}
    </div>
  )
}
