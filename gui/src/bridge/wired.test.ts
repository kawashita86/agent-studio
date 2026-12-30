import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { WIRED_CHANNELS, WIRED_METHODS } from './daemonApi'
import { MCP_METHODS } from './mcpApi'

describe('bridge README', () => {
  it('lists exactly the methods the daemon layer answers as "wired"', () => {
    const readme = readFileSync(new URL('./README.md', import.meta.url), 'utf8')
    const rows = [...readme.matchAll(/^\| `(\w+)` \| (\w+) \| (G\d) \| (\w+) \|$/gm)]
    expect(rows.length).toBeGreaterThan(100)
    const wired = new Set(rows.filter((r) => r[4] === 'wired').map((r) => r[1]))
    const implemented = new Set<string>([...WIRED_METHODS, ...WIRED_CHANNELS])
    // Agent Studio extensions are documented below the table, not in it.
    implemented.delete('getDaemonStatus')
    implemented.delete('answerPermission')
    implemented.delete('previewHydraImport')
    implemented.delete('applyHydraImport')
    implemented.delete('readImage')
    for (const m of ['gitListBaseBranches', 'getWorktreeSetup', 'setWorktreeSetup']) implemented.delete(m)
    for (const m of ['getPrStatus', 'getPrRepo', 'getPrRange', 'prPush', 'prCreate', 'prMerge', 'getPrCheckLog']) implemented.delete(m)
    for (const m of ['getReviewScope', 'startReview', 'getReviewResult']) implemented.delete(m)
    for (const m of MCP_METHODS) implemented.delete(m)
    expect([...wired].sort()).toEqual([...implemented].sort())
    // After G2b only the deferred remote-control methods (P11) are stubs.
    const stubs = rows.filter((r) => r[4] === 'stub').map((r) => r[1]).sort()
    expect(stubs).toEqual(['disableRemoteControl', 'enableRemoteControl', 'getRemoteControlState', 'onRemoteStateChange'])
  })
})
