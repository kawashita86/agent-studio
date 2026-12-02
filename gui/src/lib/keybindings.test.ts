import { describe, expect, it } from 'vitest'
import {
  DEFAULT_KEYBINDINGS,
  isHydraCommandId,
  KEYBINDING_COMMANDS,
  mergeKeybindingsWithDefaults,
  matchKeybindingEvent
} from '@shared/keybindings'

describe('keybindings', () => {
  it('merges partial overrides onto defaults', () => {
    const merged = mergeKeybindingsWithDefaults([
      { command: 'new-agent', keys: 'mod+shift+n' }
    ])

    expect(merged.find((binding) => binding.command === 'new-agent')?.keys).toBe('mod+shift+n')
    expect(merged.find((binding) => binding.command === 'toggle-view')?.keys).toBe('mod+\\')
  })

  it('matches ranged shortcuts and returns the pressed digit', () => {
    const match = matchKeybindingEvent(
      {
        key: '3',
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        shiftKey: false
      },
      DEFAULT_KEYBINDINGS,
      true
    )

    expect(match).toEqual({ command: 'switch-agent-by-index', argument: '3' })
  })

  it('knows the Overview layout commands: palette only, no default keys', () => {
    const ids = ['overview-layout-inbox', 'overview-layout-cockpit', 'overview-layout-board', 'overview-layout-next']
    for (const id of ids) {
      expect(isHydraCommandId(id)).toBe(true)
      const command = KEYBINDING_COMMANDS.find((c) => c.id === id)
      expect(command?.category).toBe('Navigation')
      expect(command?.showInPalette).toBe(true)
      expect(command?.showInShortcuts).toBe(false)
      expect(DEFAULT_KEYBINDINGS.some((b) => b.command === id)).toBe(false)
    }
    expect(KEYBINDING_COMMANDS.find((c) => c.id === 'overview-layout-next')?.label).toBe('Overview: Next layout')
    // A keybindings file that mentions one of them is accepted and does not break the merge.
    expect(mergeKeybindingsWithDefaults([{ command: 'overview-layout-next', keys: 'mod+l' }])).toHaveLength(
      DEFAULT_KEYBINDINGS.length
    )
  })
})
