import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const invoke = vi.fn()
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invoke(...args) }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }))

const event = (n: number) => ({ event: { type: 'e', payload: n } })

/** `next_events` answers these one after the other, then waits for ever like an idle long poll. */
function answers(...list: (unknown[] | Error)[]): void {
  invoke.mockImplementation(() => {
    const next = list.shift()
    if (next === undefined) return new Promise(() => undefined)
    return next instanceof Error ? Promise.reject(next) : Promise.resolve(next)
  })
}

/** A fresh module, i.e. a fresh page load (the pull loop is per page). */
async function transport() {
  const { createTauriTransport } = await import('./tauriTransport')
  return createTauriTransport()
}

describe('tauri transport event pull', () => {
  beforeEach(() => {
    vi.resetModules()
    invoke.mockReset()
    vi.spyOn(console, 'error').mockImplementation(() => undefined)
    vi.spyOn(console, 'warn').mockImplementation(() => undefined)
  })
  afterEach(() => {
    vi.useRealTimers()
    vi.restoreAllMocks()
  })

  it('does not pull before someone subscribes', async () => {
    answers()
    await transport()
    expect(invoke).not.toHaveBeenCalled()
  })

  it('dispatches events and status changes in order, batch after batch', async () => {
    answers([{ status: { connected: true } }, event(1)], [], [event(2), { status: { connected: false, error: 'gone' } }])
    const raw = await transport()
    const seen: unknown[] = []
    raw.onStatus((s) => seen.push(s.connected))
    raw.onEvent((e) => seen.push(e.payload))
    await vi.waitFor(() => expect(seen).toEqual([true, 1, 2, false]))
    expect(invoke).toHaveBeenCalledTimes(4)
  })

  it('goes on after a listener throws', async () => {
    answers([event(1), event(2)], [event(3)])
    const raw = await transport()
    const seen: unknown[] = []
    raw.onEvent(() => {
      throw new Error('boom')
    })
    raw.onEvent((e) => seen.push(e.payload))
    await vi.waitFor(() => expect(seen).toEqual([1, 2, 3]))
  })

  it('retries a failed call with a growing delay', async () => {
    vi.useFakeTimers()
    answers(new Error('nope'), new Error('nope'), [event(1)])
    const raw = await transport()
    const seen: unknown[] = []
    raw.onEvent((e) => seen.push(e.payload))
    await vi.advanceTimersByTimeAsync(100)
    expect(invoke).toHaveBeenCalledTimes(2)
    await vi.advanceTimersByTimeAsync(199)
    expect(invoke).toHaveBeenCalledTimes(2)
    await vi.advanceTimersByTimeAsync(1)
    expect(seen).toEqual([1])
  })

  it('runs a single loop with one session for several subscribers and transports', async () => {
    answers([], [])
    const raw = await transport()
    const off = raw.onEvent(() => undefined)
    raw.onStatus(() => undefined)
    off()
    raw.onEvent(() => undefined)
    ;(await transport()).onEvent(() => undefined)
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(3))
    const sessions = new Set(invoke.mock.calls.map(([command, args]) => `${command} ${(args as { session: string }).session}`))
    expect(sessions.size).toBe(1)
  })
})
