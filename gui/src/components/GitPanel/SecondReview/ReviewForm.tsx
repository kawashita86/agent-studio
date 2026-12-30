// Who reviews, with what extra wishes, and what gets sent where.
import { useEffect, useState } from 'react'
import { PROVIDER_LABELS, type ProviderId } from '@shared/types'
import type { ReviewScope } from '../../../bridge/generated'
import { useRuntimeProviderModels } from '../../../hooks/useRuntimeProviderModels'
import { startSecondReview } from './run'
import { setSecondReview, useSecondReview } from './store'
import styles from './SecondReview.module.css'

const PROVIDERS: ProviderId[] = ['claude', 'codex', 'opencode']

function vendor(provider: ProviderId, model: string): string {
  if (provider === 'claude') return 'Anthropic'
  if (provider === 'codex') return 'OpenAI'
  const slash = model.indexOf('/')
  return slash > 0 ? `${model.slice(0, slash)} (through OpenCode)` : 'the model provider set up in OpenCode'
}

const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`

function Scope({ scope }: { scope: ReviewScope }) {
  if (scope.files === 0) return <p className={styles.note}>There is nothing to review: no changes since {scope.base}.</p>
  const more = scope.omittedTotal - scope.omitted.length
  return (
    <>
      <p className={styles.note}>
        {count(scope.files, 'file', 'files')} changed since {scope.base} (+{scope.additions} -{scope.deletions}).
      </p>
      {scope.omittedTotal > 0 && (
        <p className={styles.warning}>
          {count(scope.omittedTotal, 'file was', 'files were')} too large to include: {scope.omitted.join(', ')}
          {more > 0 ? ` and ${more} more` : ''}
        </p>
      )}
      {scope.binary > 0 && <p className={styles.note}>{count(scope.binary, 'binary file is', 'binary files are')} not included.</p>}
    </>
  )
}

/** Which CLIs are installed; `null` while that is being checked. */
function useInstalled(): ProviderId[] | null {
  const [installed, setInstalled] = useState<ProviderId[] | null>(null)
  useEffect(() => {
    let live = true
    void Promise.all(PROVIDERS.map((p) => window.hydra.preflight(p).then((r) => (r.ok ? p : null)).catch(() => null))).then((found) => {
      if (live) setInstalled(found.filter((p): p is ProviderId => p !== null))
    })
    return () => {
      live = false
    }
  }, [])
  return installed
}

export function ReviewForm({ agentId, agentProvider, projectDir }: { agentId: string; agentProvider?: ProviderId; projectDir: string }) {
  const state = useSecondReview(agentId)
  const installed = useInstalled()
  const { providerModels, getDefaultModel } = useRuntimeProviderModels()
  const [scope, setScope] = useState<ReviewScope | null>(null)
  const [scopeProblem, setScopeProblem] = useState<string | null>(null)
  const base = state.base

  useEffect(() => {
    let live = true
    setScope(null)
    setScopeProblem(null)
    window.hydra.getReviewScope(projectDir, base).then(
      (found) => live && setScope(found),
      (err) => live && setScopeProblem(err instanceof Error ? err.message : String(err))
    )
    return () => {
      live = false
    }
  }, [projectDir, base])

  const suggested = installed?.find((p) => p !== agentProvider) ?? installed?.[0] ?? null
  const provider = state.provider ?? suggested
  const model = provider ? (state.model ?? getDefaultModel(provider)) : ''

  return (
    <div className={styles.section}>
      {installed && installed.length === 0 && <p className={styles.error}>No CLI that can review was found.</p>}
      <label className={styles.field}>
        Reviewer
        <select
          className={styles.input}
          value={provider ?? ''}
          disabled={!installed}
          onChange={(e) => setSecondReview(agentId, { provider: e.target.value as ProviderId, model: null })}
        >
          {(installed ?? []).map((p) => (
            <option key={p} value={p}>
              {PROVIDER_LABELS[p]}
            </option>
          ))}
        </select>
      </label>
      <label className={styles.field}>
        Model
        <select className={styles.input} value={model} disabled={!provider} onChange={(e) => setSecondReview(agentId, { model: e.target.value })}>
          {(provider ? providerModels[provider] : []).map((m) => (
            <option key={m.id} value={m.id}>
              {m.label}
            </option>
          ))}
        </select>
      </label>
      <label className={styles.field}>
        Instructions (optional)
        <textarea
          className={styles.input}
          rows={2}
          value={state.instructions}
          placeholder="What to look at in particular"
          onChange={(e) => setSecondReview(agentId, { instructions: e.target.value })}
        />
      </label>
      {scope && <Scope scope={scope} />}
      {!scope && !scopeProblem && <p className={styles.note}>Reading the changes...</p>}
      {scopeProblem && (
        <p className={styles.error} role="alert">
          {scopeProblem}
        </p>
      )}
      {provider && <p className={styles.note}>The changes are sent to {vendor(provider, model)}.</p>}
      <button
        type="button"
        className={styles.primary}
        disabled={!provider || !model || !scope || scope.files === 0}
        onClick={() =>
          provider && void startSecondReview(agentId, projectDir, { base, provider, model, instructions: state.instructions })
        }
      >
        {state.failure || state.result?.error ? 'Retry' : state.result ? 'Review again' : 'Start review'}
      </button>
    </div>
  )
}
