import type { UsageState } from '@shared/usage/types'
import { limitSeverity } from '@shared/usage/limits'
import { useCoarseNow, useUsageSummary, useUsageVisibility } from '@/hooks/useUsage'
import { formatCompactTokens, formatExactTokens, formatResets } from '../Usage/format'
import { buildLimitTiles, type LimitTile } from '../Usage/model'
import { Card } from './Card'
import { projectName } from './format'
import styles from './LimitsBar.module.css'

const MAX_BARS = 4

interface LimitsBarProps {
  /** `null` until the first load: nothing is rendered so the top bar does not jump. */
  state: UsageState | null
  /** The Overview project filter: a project directory, or `''` for all projects. */
  projectDir: string
  /** Opens the detailed report (the Usage dashboard). */
  onOpenReport?: () => void
  /** Only the window closest to its limit, without tokens and report link. */
  tightestOnly?: boolean
}

/** `Claude · session (5h)` -> `Claude 5h`, `Codex · weekly` -> `Codex week`. */
export function shortLimitLabel(label: string): string {
  const [source, ...rest] = label.split(' · ')
  const name = rest.join(' · ').replace('session (5h)', '5h').replace(/^weekly$/, 'week')
  return name ? `${source} ${name}` : source
}

/** `Claude work · weekly` -> `Claude work`: the account (or provider) a tile belongs to. */
function tileSource(tile: LimitTile): string {
  return tile.label.split(' \u00B7 ')[0]
}

/**
 * One tile per account: the window closest to its limit, in the accounts' order. The other windows
 * of that account are kept for the tooltip.
 */
export function tightestPerSource(tiles: LimitTile[]): { tile: LimitTile; others: LimitTile[] }[] {
  const groups = new Map<string, LimitTile[]>()
  for (const t of tiles) {
    const key = tileSource(t)
    groups.set(key, [...(groups.get(key) ?? []), t])
  }
  return [...groups.values()].map((group) => {
    const tile = group.reduce((a, b) => (b.timed!.window.usedPercent > a.timed!.window.usedPercent ? b : a))
    return { tile, others: group.filter((t) => t !== tile) }
  })
}

function describe(tile: LimitTile, now: number): string {
  const w = tile.timed!.window
  return [tile.label, `${Math.round(w.usedPercent)}% used`, formatResets(w.resetsAt, now)].filter(Boolean).join(' \u00B7 ')
}

function LimitBar({ tile, now, others = [] }: { tile: LimitTile; now: number; others?: LimitTile[] }) {
  const w = tile.timed!.window
  const used = Math.round(w.usedPercent)
  return (
    <div
      className={styles.limit}
      data-severity={limitSeverity(w.usedPercent)}
      data-dimmed={tile.dimmed}
      title={[tile, ...others].map((t) => describe(t, now)).join('\n')}
    >
      <span className={styles.limitLabel}>{shortLimitLabel(tile.label)}</span>
      <div className={styles.bar} role="progressbar" aria-label={tile.label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={used}>
        <div className={styles.barFill} style={{ width: `${Math.min(100, used)}%` }} />
      </div>
      <span className={styles.percent}>{used}%</span>
    </div>
  )
}

/** The plan-limit tiles and today's tokens behind the bar and the card; `null` when there is nothing to show. */
function useLimits(state: UsageState | null, projectDir: string) {
  const now = useCoarseNow(30_000)
  // Only mounted while the Overview is shown, so this pings exactly while the limits are visible.
  useUsageVisibility(true)
  // An agent in a git worktree records the worktree path, so its tokens are not counted under the
  // project. Known limitation, same as the Usage dashboard.
  const projectKey = projectDir || undefined
  const { summary } = useUsageSummary('today', state !== null, state?.dataVersion, projectKey)

  if (!state) return null
  const tiles = buildLimitTiles(state)
    .filter((t) => t.timed !== null)
    .slice(0, MAX_BARS)
  const tokens = summary?.totalTokens ?? 0
  if (tiles.length === 0 && tokens <= 0) return null
  return { tiles, tokens, now, projectKey }
}

function TokensToday({ tokens, projectKey }: { tokens: number; projectKey: string | undefined }) {
  return (
    <span className={styles.tokens} title={formatExactTokens(tokens)}>
      <strong>{formatCompactTokens(tokens)}</strong> tokens today{projectKey ? ` \u00B7 ${projectName(projectKey)}` : ''}
    </span>
  )
}

/** One-line usage summary for the Overview top bar: plan limits, today's tokens, report link. */
export function LimitsBar({ state, projectDir, onOpenReport, tightestOnly }: LimitsBarProps) {
  const limits = useLimits(state, projectDir)
  if (!limits) return null
  const { tiles, tokens, now, projectKey } = limits

  if (tightestOnly) {
    // The window closest to its limit, as one bar (Board layout header).
    const tightest = [...tiles].sort((a, b) => b.timed!.window.usedPercent - a.timed!.window.usedPercent)[0]
    if (!tightest) return null
    return (
      <div className={styles.root} role="group" aria-label="Usage and limits">
        <LimitBar tile={tightest} now={now} />
      </div>
    )
  }

  return (
    <div className={styles.root} role="group" aria-label="Usage and limits">
      {/* One bar per account keeps the header on one line; every window is in the tooltip and the report. */}
      {tightestPerSource(tiles).map(({ tile, others }) => (
        <LimitBar key={tile.key} tile={tile} others={others} now={now} />
      ))}
      {tokens > 0 && <TokensToday tokens={tokens} projectKey={projectKey} />}
      {onOpenReport && (
        <button type="button" className={styles.link} onClick={onOpenReport}>
          Usage report
        </button>
      )}
    </div>
  )
}

/** The same numbers as the bar, as a card with full-width bars (Cockpit rail). */
export function LimitsCard({ state, projectDir, onOpenReport }: Omit<LimitsBarProps, 'tightestOnly'>) {
  const limits = useLimits(state, projectDir)
  if (!limits) return null
  const { tiles, tokens, now, projectKey } = limits
  const report = onOpenReport && (
    <button type="button" className={styles.link} onClick={onOpenReport}>
      Usage report <span aria-hidden="true">{'\u2192'}</span>
    </button>
  )
  return (
    <Card title="Limits" actions={report}>
      <div className={styles.cardRoot} role="group" aria-label="Usage and limits">
        {tiles.map((t) => (
          <LimitBar key={t.key} tile={t} now={now} />
        ))}
        {tokens > 0 && <TokensToday tokens={tokens} projectKey={projectKey} />}
      </div>
    </Card>
  )
}
