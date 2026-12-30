// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, renderHook, screen } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'
import type { AgentState, CreateAgentPayload } from '@shared/types'
import { useSandboxCheck } from './useSandboxCheck'

const payload = (sandbox?: boolean) => ({ sandbox }) as CreateAgentPayload

describe('useSandboxCheck', () => {
  afterEach(cleanup)

  it.each([
    ['an older service ignored the sandbox', true, undefined, true],
    ['the sandbox is on', true, true, false],
    ['no sandbox was asked for', undefined, undefined, false]
  ])('%s', async (_name, asked, got, warns) => {
    const { result } = renderHook(() => useSandboxCheck(async () => ({ sandbox: got }) as AgentState))
    await act(async () => void (await result.current.create(payload(asked))))
    expect(result.current.dialog !== null).toBe(warns)
    if (!warns) return
    render(result.current.dialog!)
    expect(screen.queryByRole('button', { name: 'Cancel' })).toBeNull()
    act(() => void fireEvent.click(screen.getByRole('button', { name: 'OK' })))
    expect(result.current.dialog).toBeNull()
  })
})
