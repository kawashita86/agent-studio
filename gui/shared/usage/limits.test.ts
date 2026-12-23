import { describe, expect, it } from 'vitest'
import { limitSeverity, pickChipWindows } from './limits'
import type { LimitWindow } from './types'

describe('limitSeverity', () => {
  it('uses 50 and 80 as thresholds', () => {
    expect(limitSeverity(0)).toBe('ok')
    expect(limitSeverity(49.9)).toBe('ok')
    expect(limitSeverity(50)).toBe('warn')
    expect(limitSeverity(79.9)).toBe('warn')
    expect(limitSeverity(80)).toBe('high')
    expect(limitSeverity(100)).toBe('high')
  })
})

describe('pickChipWindows', () => {
  const w = (
    provider: 'claude' | 'codex',
    account: string,
    id: string,
    kind: LimitWindow['kind'],
    usedPercent: number
  ): LimitWindow => ({ provider, account, id, kind, label: id, usedPercent, resetsAt: null })

  it('picks the most-used session and all-models weekly across accounts', () => {
    const r = pickChipWindows([
      w('claude', 'a', 'session', 'session', 10),
      w('codex', 'b', 'session', 'session', 60),
      w('claude', 'a', 'weekly', 'weekly', 20),
      w('claude', 'a', 'weekly:opus', 'weekly-model', 95),
      w('codex', 'b', 'weekly', 'weekly', 35)
    ])
    expect(r.session?.account).toBe('b')
    expect(r.weekly?.usedPercent).toBe(35)
  })

  it('returns nulls when nothing matches', () => {
    expect(pickChipWindows([])).toEqual({ session: null, weekly: null })
  })
})
