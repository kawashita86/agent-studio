// Starting, following and reading a review. Outside the component: a review goes on while its view is closed.
import type { ReviewResult } from '../../../bridge/generated'
import type { NewReview } from '../../../bridge/headlessApi'
import { getSecondReview, setSecondReview } from './store'

const errorText = (err: unknown): string => (err instanceof Error ? err.message : String(err))

export async function startSecondReview(agentId: string, projectDir: string, review: NewReview): Promise<void> {
  if (getSecondReview(agentId).starting) return
  setSecondReview(agentId, { starting: true, runId: null, result: null, failure: null, checked: [], sent: false })
  try {
    const run = await window.hydra.startReview(projectDir, review)
    setSecondReview(agentId, { starting: false, runId: run.id, startedAt: Date.now() })
  } catch (err) {
    setSecondReview(agentId, { starting: false, failure: errorText(err) })
  }
}

/** The findings that are checked at first: everything but the minor ones. */
function preselected(result: ReviewResult): number[] {
  return (result.report?.findings ?? []).flatMap((f, i) => (f.severity === 'low' ? [] : [i]))
}

/** Reads the result when the run has ended; does nothing while it runs or once it was read. */
export async function checkSecondReview(agentId: string): Promise<void> {
  const { runId, result } = getSecondReview(agentId)
  if (!runId || result) return
  const current = () => getSecondReview(agentId).runId === runId && !getSecondReview(agentId).result
  try {
    const run = await window.hydra.getHeadlessRun(runId)
    if (run?.status === 'running') return
    const found = await window.hydra.getReviewResult(runId)
    if (current() && found.run.status !== 'running') {
      setSecondReview(agentId, { result: found, checked: preselected(found) })
    }
  } catch (err) {
    if (current()) setSecondReview(agentId, { runId: null, failure: errorText(err) })
  }
}

/** Asks again whether the reviewed changes are still the current ones. */
export async function refreshOutdated(agentId: string): Promise<void> {
  const { runId, result } = getSecondReview(agentId)
  if (!runId || !result) return
  try {
    const found = await window.hydra.getReviewResult(runId)
    const now = getSecondReview(agentId)
    if (now.runId === runId && now.result) setSecondReview(agentId, { result: { ...now.result, outdated: found.outdated } })
  } catch {
    // The findings stay as they were.
  }
}
