// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { LayoutSwitch } from './LayoutSwitch'

describe('LayoutSwitch', () => {
  afterEach(cleanup)

  it('has three buttons with the shortcut in the tooltip and the active one pressed', () => {
    render(<LayoutSwitch layout="cockpit" onChange={() => undefined} shortcut="Ctrl+Shift+O" />)
    const group = screen.getByRole('group', { name: 'Overview layout' })
    expect(group.querySelectorAll('button')).toHaveLength(3)
    expect(screen.getByRole('button', { name: 'Inbox layout' }).getAttribute('title')).toBe('Inbox layout · Ctrl+Shift+O')
    expect(screen.getByRole('button', { name: 'Cockpit layout' }).getAttribute('aria-pressed')).toBe('true')
    expect(screen.getByRole('button', { name: 'Board layout' }).getAttribute('aria-pressed')).toBe('false')
  })

  it('reports the clicked layout', () => {
    const onChange = vi.fn()
    render(<LayoutSwitch layout="inbox" onChange={onChange} />)
    fireEvent.click(screen.getByRole('button', { name: 'Board layout' }))
    expect(onChange).toHaveBeenCalledWith('board')
    expect(screen.getByRole('button', { name: 'Board layout' }).getAttribute('title')).toBe('Board layout')
  })
})
