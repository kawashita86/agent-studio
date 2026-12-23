// Adapted from Tokdash (MIT, © JingbiaoMei): src/tokdash/sources/quota/claude.py
import { DEFAULT_USAGE_SETTINGS, type UsageSettings } from './settings'
import type { LimitWindow } from './types'

export type LimitSeverity = 'ok' | 'warn' | 'high'

export function limitSeverity(usedPercent: number): LimitSeverity {
  if (usedPercent < 50) return 'ok'
  if (usedPercent < 80) return 'warn'
  return 'high'
}

/** The windows the header chip shows: the most-used session and the most-used all-models weekly. */
export function pickChipWindows(windows: LimitWindow[]): { session: LimitWindow | null; weekly: LimitWindow | null } {
  let session: LimitWindow | null = null
  let weekly: LimitWindow | null = null
  for (const w of windows) {
    if (w.kind === 'session' && (!session || w.usedPercent > session.usedPercent)) session = w
    else if (w.kind === 'weekly' && (!weekly || w.usedPercent > weekly.usedPercent)) weekly = w
  }
  return { session, weekly }
}

/** Percent at which a window counts as "near its limit" when no settings are given. */
export const DEFAULT_LIMIT_ALERTS = {
  session: DEFAULT_USAGE_SETTINGS.sessionAlertPercent,
  weekly: DEFAULT_USAGE_SETTINGS.weeklyAlertPercent,
  other: 85
} as const

/** Alert level of a window; per-model weekly windows use the weekly level. Defaults apply without settings. */
export function limitAlertLevel(
  w: Pick<LimitWindow, 'kind'>,
  settings?: Pick<UsageSettings, 'sessionAlertPercent' | 'weeklyAlertPercent'>
): number {
  if (w.kind === 'session') return settings?.sessionAlertPercent ?? DEFAULT_LIMIT_ALERTS.session
  if (w.kind === 'weekly' || w.kind === 'weekly-model') return settings?.weeklyAlertPercent ?? DEFAULT_LIMIT_ALERTS.weekly
  return DEFAULT_LIMIT_ALERTS.other
}
