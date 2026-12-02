// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { DEFAULT_CONFIG } from '@shared/types'
import { SettingsPanel } from './SettingsPanel'

vi.mock('../../hooks/useRuntimeProviderModels', () => ({
  useRuntimeProviderModels: () => ({ providerModels: {}, getDefaultModel: () => 'sonnet' })
}))
vi.mock('../../hooks/useClaudeProfiles', () => ({ useClaudeProfiles: () => ({ profiles: [], loading: false }) }))

function renderPanel(overviewLayout: 'inbox' | 'cockpit' | 'board' = 'inbox') {
  const onUpdate = vi.fn()
  render(
    <SettingsPanel
      config={{ ...DEFAULT_CONFIG, overviewLayout }}
      keybindings={[]}
      keybindingsPath=""
      onUpdate={onUpdate}
      onClose={() => undefined}
      globalYolo={false}
      onToggleGlobalYolo={() => undefined}
    />
  )
  return onUpdate
}

describe('SettingsPanel Overview layout', () => {
  beforeEach(() => {
    window.hydra = { ...window.hydra, getConfigPath: vi.fn().mockResolvedValue('/tmp/config.json') }
  })
  afterEach(cleanup)

  it('shows three layout cards with the saved one pressed', () => {
    renderPanel('cockpit')
    const group = screen.getByRole('group', { name: 'Overview layout' })
    expect(within(group).getAllByRole('button').map((b) => b.getAttribute('aria-pressed'))).toEqual(['false', 'true', 'false'])
  })

  it('writes the chosen layout to the config', () => {
    const onUpdate = renderPanel()
    fireEvent.click(within(screen.getByRole('group', { name: 'Overview layout' })).getByRole('button', { name: /Board/ }))
    expect(onUpdate).toHaveBeenCalledWith({ overviewLayout: 'board' })
  })
})
