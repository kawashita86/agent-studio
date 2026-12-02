import { describe, expect, it } from 'vitest'
import { effectiveLayout, nextLayout, normalizeLayout, shortcutTitle } from './layout'

describe('overview layout helpers', () => {
  it('treats anything unknown as inbox', () => {
    expect(normalizeLayout('cockpit')).toBe('cockpit')
    expect(normalizeLayout('board')).toBe('board')
    expect(normalizeLayout('inbox')).toBe('inbox')
    expect(normalizeLayout('kanban')).toBe('inbox')
    expect(normalizeLayout(undefined)).toBe('inbox')
    expect(normalizeLayout(3)).toBe('inbox')
  })

  it('cycles inbox, cockpit, board, inbox', () => {
    expect(nextLayout('inbox')).toBe('cockpit')
    expect(nextLayout('cockpit')).toBe('board')
    expect(nextLayout('board')).toBe('inbox')
  })

  it('falls back to inbox below the minimum width of a layout and keeps the choice when unmeasured', () => {
    expect(effectiveLayout('cockpit', 1100)).toBe('cockpit')
    expect(effectiveLayout('cockpit', 1099)).toBe('inbox')
    expect(effectiveLayout('board', 820)).toBe('board')
    expect(effectiveLayout('board', 819)).toBe('inbox')
    expect(effectiveLayout('board', 900)).toBe('board')
    expect(effectiveLayout('inbox', 300)).toBe('inbox')
    expect(effectiveLayout('cockpit', null)).toBe('cockpit')
  })

  it('writes the shortcut for the platform', () => {
    expect(shortcutTitle(['Ctrl', 'Shift', 'O'], false)).toBe('Ctrl+Shift+O')
    expect(shortcutTitle(['⌘', 'Shift', 'O'], true)).toBe('⌘⇧O')
  })
})
