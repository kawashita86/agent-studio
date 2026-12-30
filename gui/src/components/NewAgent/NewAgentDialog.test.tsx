// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { ClaudeSessionSummary } from '@shared/types'
import { NewAgentDialog } from './NewAgentDialog'

describe('NewAgentDialog', () => {
  afterEach(() => {
    cleanup()
  })

  beforeEach(() => {
    const sessions: ClaudeSessionSummary[] = [
      {
        sessionId: 'abc12345',
        projectPath: '/Users/jp/projects/ep_inventory',
        firstPrompt: 'Fix grid scaling',
        messageCount: 12,
        createdAt: '2026-01-01T10:00:00.000Z',
        modifiedAt: '2026-01-03T08:30:00.000Z',
        gitBranch: 'main',
        isSidechain: false,
        sourcePath: '/tmp/abc12345.jsonl'
      }
    ]

    window.hydra = {
      ...window.hydra,
      listClaudeSessions: vi.fn().mockResolvedValue(sessions),
      selectDirectory: vi.fn().mockResolvedValue(null),
      listDirectories: vi.fn().mockResolvedValue([]),
      getMcpServerStatus: vi.fn().mockResolvedValue({
        running: false,
        port: null,
        error: null,
        managerWorkspace: null
      }),
      listProviderModels: vi.fn().mockResolvedValue([]),
      readDir: vi.fn().mockResolvedValue([]),
      readFile: vi.fn().mockResolvedValue({ content: '', path: '' }),
      writeFile: vi.fn().mockResolvedValue(true),
      watchDir: vi.fn(),
      unwatchDir: vi.fn(),
      onFsWatchEvent: vi.fn().mockReturnValue(() => undefined),
      renameAgent: vi.fn().mockResolvedValue(null),
      searchFiles: vi.fn().mockResolvedValue([]),
      enableRemoteControl: vi.fn().mockResolvedValue({ enabled: false, status: 'creating', sessionId: null, qrPayload: null, connectedAt: null, expiresAt: null, mobileConnected: false, error: null }),
      disableRemoteControl: vi.fn().mockResolvedValue({ enabled: false, status: 'creating', sessionId: null, qrPayload: null, connectedAt: null, expiresAt: null, mobileConnected: false, error: null }),
      getRemoteControlState: vi.fn().mockResolvedValue({ enabled: false, status: 'creating', sessionId: null, qrPayload: null, connectedAt: null, expiresAt: null, mobileConnected: false, error: null }),
      onRemoteStateChange: vi.fn().mockReturnValue(() => undefined)
    }
  })

  it('loads existing sessions and submits resume payload', async () => {
    const onSubmit = vi.fn()

    render(
      <NewAgentDialog
        defaultProvider="claude"
        defaultModel="sonnet"
        defaultProjectDir=""
        globalYolo={false}
        onSubmit={onSubmit}
        onClose={() => undefined}
      />
    )

    const nameInput = screen.getByPlaceholderText('Optional — auto-generated from prompt')
    fireEvent.change(nameInput, { target: { value: 'EP inventory' } })

    const resumeCheckbox = screen.getByRole('checkbox', { name: /resume existing claude session/i })
    fireEvent.click(resumeCheckbox)

    await waitFor(
      () => {
        expect(window.hydra.listClaudeSessions).toHaveBeenCalledWith({
          provider: 'claude',
          includeHidden: true,
          limit: 2000
        })
      },
      { timeout: 10000 }
    )

    const projectInput = screen.getByPlaceholderText(/path\/to\/project/) as HTMLInputElement
    await waitFor(
      () => {
        expect(projectInput.value).toBe('/Users/jp/projects/ep_inventory')
      },
      { timeout: 10000 }
    )

    fireEvent.click(screen.getByRole('button', { name: 'Create Agent' }))

    expect(onSubmit).toHaveBeenCalledWith(
      expect.objectContaining({
        name: 'EP inventory',
        projectDir: '/Users/jp/projects/ep_inventory',
        provider: 'claude',
        model: 'sonnet',
        resumeSessionId: 'abc12345'
      })
    )
  }, 15000)

  it('loads Codex sessions and submits a Codex resume payload', async () => {
    const onSubmit = vi.fn()

    render(
      <NewAgentDialog
        defaultProvider="codex"
        defaultModel="gpt-5.3-codex"
        defaultProjectDir=""
        globalYolo={false}
        onSubmit={onSubmit}
        onClose={() => undefined}
      />
    )

    const resumeCheckbox = await screen.findByRole('checkbox', { name: /resume existing codex session/i })
    fireEvent.click(resumeCheckbox)

    await waitFor(() => {
      expect(window.hydra.listClaudeSessions).toHaveBeenCalledWith({
        provider: 'codex',
        includeHidden: true,
        limit: 2000
      })
    })

    fireEvent.click(screen.getByRole('button', { name: 'Create Agent' }))

    expect(onSubmit).toHaveBeenCalledWith(
      expect.objectContaining({
        provider: 'codex',
        model: 'gpt-5.3-codex',
        resumeSessionId: 'abc12345'
      })
    )
  })
  describe('Claude profile picker', () => {
    const DEFAULT = { configDir: '/home/me/.claude', label: 'default', isDefault: true }
    const WORK = { configDir: '/home/me/.claude-work', label: 'work', isDefault: false }

    const renderDialog = (props: Partial<React.ComponentProps<typeof NewAgentDialog>> = {}) => {
      const onSubmit = vi.fn()
      render(
        <NewAgentDialog
          defaultProvider="claude"
          defaultModel="sonnet"
          defaultProjectDir="/work/api"
          globalYolo={false}
          onSubmit={onSubmit}
          onClose={() => undefined}
          {...props}
        />
      )
      return onSubmit
    }

    it('is hidden with a single profile and sends no override', async () => {
      window.hydra.listClaudeProfiles = vi.fn().mockResolvedValue([DEFAULT])
      const onSubmit = renderDialog()
      await waitFor(() => expect(window.hydra.listClaudeProfiles).toHaveBeenCalled())
      expect(screen.queryByLabelText('Claude profile')).toBeNull()
      fireEvent.click(screen.getByRole('button', { name: 'Create Agent' }))
      expect(onSubmit.mock.calls[0][0].claudeConfigDir).toBeUndefined()
    })

    it('shows with two profiles, preselects the project mapping and sends the choice', async () => {
      window.hydra.listClaudeProfiles = vi.fn().mockResolvedValue([DEFAULT, WORK])
      const onSubmit = renderDialog({ claudeProfileByProject: { '/work': WORK.configDir } })
      const select = (await screen.findByLabelText('Claude profile')) as HTMLSelectElement
      expect(select.value).toBe(WORK.configDir)
      fireEvent.click(screen.getByRole('button', { name: 'Create Agent' }))
      expect(onSubmit.mock.calls[0][0].claudeConfigDir).toBe(WORK.configDir)

      fireEvent.change(select, { target: { value: '' } })
      fireEvent.click(screen.getByRole('button', { name: 'Create Agent' }))
      expect(onSubmit.mock.calls[1][0].claudeConfigDir).toBe('')
    })

    it('falls back to the default profile, follows the project dir until picked manually, and hides for Codex', async () => {
      window.hydra.listClaudeProfiles = vi.fn().mockResolvedValue([DEFAULT, WORK])
      renderDialog({ claudeProfileByProject: { '/work': WORK.configDir }, defaultProjectDir: '/other' })
      const select = (await screen.findByLabelText('Claude profile')) as HTMLSelectElement
      expect(select.value).toBe('')
      const dir = screen.getByPlaceholderText(/path\/to\/project/)
      fireEvent.change(dir, { target: { value: '/work/web' } })
      expect(select.value).toBe(WORK.configDir)
      fireEvent.change(select, { target: { value: '' } })
      fireEvent.change(dir, { target: { value: '/work/api' } })
      expect(select.value).toBe('')
      fireEvent.click(screen.getByRole('button', { name: /codex/i }))
      expect(screen.queryByLabelText('Claude profile')).toBeNull()
    })
  })

  describe('New Worktree options', () => {
    const branch = (name: string, isRemote = false) => ({
      name, isRemote, isCurrent: name === 'main', upstream: null, aheadOfUpstream: 0, behindUpstream: 0
    })

    beforeEach(() => {
      window.hydra.getWorktreeSetup = vi.fn().mockResolvedValue({ command: 'npm ci', branch: 'main' })
      window.hydra.gitListBaseBranches = vi.fn().mockResolvedValue([branch('main'), branch('origin/dev', true)])
      window.hydra.setWorktreeSetup = vi.fn().mockResolvedValue(undefined)
    })

    const open = () => {
      const onSubmit = vi.fn()
      render(
        <NewAgentDialog
          defaultProvider="claude"
          defaultModel="sonnet"
          defaultProjectDir="/work/api"
          globalYolo={false}
          onSubmit={onSubmit}
          onClose={() => undefined}
        />
      )
      return onSubmit
    }
    const newWorktree = () => fireEvent.click(screen.getByRole('button', { name: 'New Worktree' }))
    const create = () => fireEvent.click(screen.getByRole('button', { name: 'Create Agent' }))

    it('appear only for a new worktree, prefilled, and send no base or save unless changed', async () => {
      const onSubmit = open()
      expect(screen.queryByLabelText('Setup command')).toBeNull()
      newWorktree()
      const setup = (await screen.findByLabelText('Setup command')) as HTMLInputElement
      expect(setup.value).toBe('npm ci')
      expect(screen.getByRole('option', { name: 'Current branch (main)' })).toBeTruthy()
      create()
      expect(window.hydra.setWorktreeSetup).not.toHaveBeenCalled()
      expect(onSubmit.mock.calls[0][0]).toMatchObject({ workMode: 'worktree' })
      expect(onSubmit.mock.calls[0][0].worktreeBase).toBeUndefined()
    })

    it('save a changed command before creating from the chosen base', async () => {
      const onSubmit = open()
      newWorktree()
      fireEvent.change(await screen.findByLabelText('Setup command'), { target: { value: ' make deps ' } })
      fireEvent.change(screen.getByLabelText('Base branch'), { target: { value: 'origin/dev' } })
      create()
      await waitFor(() => expect(onSubmit).toHaveBeenCalled())
      expect(window.hydra.setWorktreeSetup).toHaveBeenCalledWith('/work/api', 'make deps')
      expect(onSubmit.mock.calls[0][0].worktreeBase).toBe('origin/dev')
    })

    it('show a failed save and do not create', async () => {
      window.hydra.setWorktreeSetup = vi.fn().mockRejectedValue(new Error('disk full'))
      const onSubmit = open()
      newWorktree()
      fireEvent.change(await screen.findByLabelText('Setup command'), { target: { value: '' } })
      create()
      expect((await screen.findByRole('alert')).textContent).toBe('disk full')
      expect(onSubmit).not.toHaveBeenCalled()
    })

    it('keep the current branch when the branches cannot be listed', async () => {
      window.hydra.gitListBaseBranches = vi.fn().mockRejectedValue(new Error('nope'))
      open()
      newWorktree()
      const base = (await screen.findByLabelText('Base branch')) as HTMLSelectElement
      expect(base.options).toHaveLength(1)
    })

    it('stay away outside git and with an older daemon', async () => {
      window.hydra.getWorktreeSetup = vi.fn().mockRejectedValue(new Error('unknown request'))
      const onSubmit = open()
      newWorktree()
      await waitFor(() => expect(window.hydra.getWorktreeSetup).toHaveBeenCalled())
      expect(screen.queryByLabelText('Setup command')).toBeNull()
      create()
      expect(onSubmit).toHaveBeenCalled()
    })
  })

  describe('permissions', () => {
    const open = (onSubmit = vi.fn(), globalYolo = false, defaultProvider: 'claude' | 'codex' | 'opencode' = 'claude') => {
      render(
        <NewAgentDialog
          defaultProvider={defaultProvider}
          defaultModel="sonnet"
          defaultProjectDir="/p"
          globalYolo={globalYolo}
          onSubmit={onSubmit}
          onClose={() => undefined}
        />
      )
      return onSubmit
    }
    const choice = (name: string) => screen.queryByRole('button', { name })
    const pick = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }))
    const submit = () => fireEvent.click(screen.getByRole('button', { name: /create|start/i }))

    it('asks by default and sends the sandbox when picked', () => {
      const onSubmit = open()
      expect(choice('Ask')?.getAttribute('aria-pressed')).toBe('true')
      pick('Sandbox')
      expect(screen.getByText(/File tools, hooks and MCP servers are not sandboxed/)).toBeTruthy()
      submit()
      expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({ yolo: false, sandbox: true }))
    })

    it('starts on YOLO with global YOLO, without the sandbox', () => {
      const onSubmit = open(vi.fn(), true)
      expect(choice('YOLO')?.getAttribute('aria-pressed')).toBe('true')
      submit()
      expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({ yolo: true, sandbox: undefined }))
    })

    it('leaves no sandbox choice behind when the provider changes', () => {
      const onSubmit = open()
      pick('Sandbox')
      pick(/Codex/)
      expect(choice('Sandbox')).toBeNull()
      expect(choice('Ask')?.getAttribute('aria-pressed')).toBe('true')
      expect(screen.getByText(/Codex already works in its own sandbox/)).toBeTruthy()
      submit()
      expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({ yolo: false, sandbox: undefined }))
    })

    it('says that YOLO does nothing for OpenCode', () => {
      open(vi.fn(), true, 'opencode')
      expect(screen.getByText(/YOLO changes nothing for OpenCode/)).toBeTruthy()
    })

    it('has no sandbox on Windows', () => {
      const platform = vi.spyOn(navigator, 'platform', 'get').mockReturnValue('Win32')
      open()
      expect(choice('Sandbox')).toBeNull()
      expect(screen.getByText(/Claude has no sandbox on Windows/)).toBeTruthy()
      platform.mockRestore()
    })
  })
})
