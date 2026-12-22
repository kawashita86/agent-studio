// @vitest-environment jsdom

import { render, screen, fireEvent, waitFor, cleanup } from '@testing-library/react'
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

// Mock Monaco editor (heavy dependency)
vi.mock('@monaco-editor/react', () => ({
  Editor: (props: { value: string; onChange: (v: string) => void }) => (
    <textarea
      data-testid="mock-editor"
      value={props.value}
      onChange={(e) => props.onChange(e.target.value)}
    />
  ),
  loader: { config: vi.fn() }
}))

vi.mock('../../lib/monacoSetup', () => ({}))

const mermaidMock = vi.hoisted(() => ({
  initialize: vi.fn(),
  render: vi.fn(async (_id: string, code: string) => {
    if (code.includes('broken')) throw new Error('Parse error on line 1')
    return { svg: `<svg data-testid="mermaid-svg"><text>${code.length}</text></svg>` }
  })
}))
vi.mock('mermaid', () => ({ default: mermaidMock }))
vi.mock('../../lib/monacoThemes', () => ({
  THEME_MAP: {
    dark: { name: 'hydra-dark', data: {} },
    light: { name: 'hydra-light', data: {} }
  }
}))

import { TabBar, type EditorTab } from './TabBar'
import { FileTree } from './FileTree'
import { EditorPanel } from './EditorPanel'

describe('TabBar', () => {
  const baseTabs: EditorTab[] = [
    { path: 'src/index.ts', dirty: false },
    { path: 'src/app.tsx', dirty: true }
  ]

  it('renders tabs with file names', () => {
    render(
      <TabBar
        tabs={baseTabs}
        activeTabPath="src/index.ts"
        onSelectTab={vi.fn()}
        onCloseTab={vi.fn()}
      />
    )
    expect(screen.getByText('index.ts')).toBeTruthy()
    expect(screen.getByText('app.tsx')).toBeTruthy()
  })

  it('shows dirty indicator for modified files', () => {
    const { container } = render(
      <TabBar
        tabs={baseTabs}
        activeTabPath="src/index.ts"
        onSelectTab={vi.fn()}
        onCloseTab={vi.fn()}
      />
    )
    // The dirty dot should exist (in the app.tsx tab)
    const dots = container.querySelectorAll('[class*="dirtyDot"]')
    expect(dots.length).toBe(1)
  })

  it('calls onSelectTab when tab is clicked', () => {
    const onSelect = vi.fn()
    const { container } = render(
      <TabBar
        tabs={baseTabs}
        activeTabPath="src/index.ts"
        onSelectTab={onSelect}
        onCloseTab={vi.fn()}
      />
    )
    // Each tab div has title={tab.path}
    const tab = container.querySelector('[title="src/app.tsx"]')
    expect(tab).toBeTruthy()
    fireEvent.click(tab!)
    expect(onSelect).toHaveBeenCalledWith('src/app.tsx')
  })

  it('calls onCloseTab when close button is clicked', () => {
    const onClose = vi.fn()
    const { container } = render(
      <TabBar
        tabs={baseTabs}
        activeTabPath="src/index.ts"
        onSelectTab={vi.fn()}
        onCloseTab={onClose}
      />
    )
    const closeButtons = container.querySelectorAll('[class*="closeBtn"]')
    fireEvent.click(closeButtons[0])
    expect(onClose).toHaveBeenCalledWith('src/index.ts')
  })

  it('returns null when no tabs', () => {
    const { container } = render(
      <TabBar
        tabs={[]}
        activeTabPath={null}
        onSelectTab={vi.fn()}
        onCloseTab={vi.fn()}
      />
    )
    expect(container.innerHTML).toBe('')
  })
})

describe('FileTree', () => {
  beforeEach(() => {
    window.hydra = {
      ...window.hydra,
      readDir: vi.fn().mockResolvedValue([
        { name: 'src', isDirectory: true },
        { name: 'README.md', isDirectory: false }
      ]),
      readFile: vi.fn().mockResolvedValue({ content: '', path: '' }),
      writeFile: vi.fn().mockResolvedValue(true),
      searchFiles: vi.fn().mockResolvedValue([]),
      watchDir: vi.fn(),
      unwatchDir: vi.fn(),
      onFsWatchEvent: vi.fn().mockReturnValue(() => undefined),
      renameAgent: vi.fn().mockResolvedValue(null),
      enableRemoteControl: vi.fn().mockResolvedValue({ enabled: false, status: 'creating', sessionId: null, qrPayload: null, connectedAt: null, expiresAt: null, mobileConnected: false, error: null }),
      disableRemoteControl: vi.fn().mockResolvedValue({ enabled: false, status: 'creating', sessionId: null, qrPayload: null, connectedAt: null, expiresAt: null, mobileConnected: false, error: null }),
      getRemoteControlState: vi.fn().mockResolvedValue({ enabled: false, status: 'creating', sessionId: null, qrPayload: null, connectedAt: null, expiresAt: null, mobileConnected: false, error: null }),
      onRemoteStateChange: vi.fn().mockReturnValue(() => undefined)
    }
  })

  it('renders directory entries after loading', async () => {
    render(
      <FileTree
        agentId="agent-1"
        rootPath="/project"
        activeFilePath={null}
        onOpenFile={vi.fn()}
      />
    )
    await waitFor(() => {
      expect(screen.getByText('src')).toBeTruthy()
      expect(screen.getByText('README.md')).toBeTruthy()
    })
  })

  it('calls onOpenFile when a file is clicked', async () => {
    const onOpenFile = vi.fn()
    const { container } = render(
      <FileTree
        agentId="agent-1"
        rootPath="/project"
        activeFilePath={null}
        onOpenFile={onOpenFile}
      />
    )
    await waitFor(() => {
      expect(container.querySelector('[title="README.md"]')).toBeTruthy()
    })
    fireEvent.click(container.querySelector('[title="README.md"]')!)
    expect(onOpenFile).toHaveBeenCalledWith('README.md')
  })

  it('expands directory on click', async () => {
    const childEntries = [{ name: 'index.ts', isDirectory: false }]
    ;(window.hydra.readDir as ReturnType<typeof vi.fn>)
      .mockResolvedValueOnce([
        { name: 'src', isDirectory: true },
        { name: 'README.md', isDirectory: false }
      ])
      .mockResolvedValueOnce(childEntries)

    const { container } = render(
      <FileTree
        agentId="agent-1"
        rootPath="/project"
        activeFilePath={null}
        onOpenFile={vi.fn()}
      />
    )
    await waitFor(() => {
      expect(container.querySelector('[title="src"]')).toBeTruthy()
    })
    fireEvent.click(container.querySelector('[title="src"]')!)
    await waitFor(() => {
      expect(container.querySelector('[title="src/index.ts"]')).toBeTruthy()
    })
  })
})

describe('EditorPanel filter', () => {
  beforeEach(() => {
    window.hydra = {
      ...window.hydra,
      readDir: vi.fn().mockResolvedValue([
        { name: 'src', isDirectory: true },
        { name: 'README.md', isDirectory: false }
      ]),
      readFile: vi.fn().mockResolvedValue({ content: '', path: '' }),
      writeFile: vi.fn().mockResolvedValue(true),
      searchFiles: vi.fn().mockResolvedValue([
        { path: 'src/utils.ts', name: 'utils.ts', isDirectory: false }
      ]),
      watchDir: vi.fn(),
      unwatchDir: vi.fn(),
      onFsWatchEvent: vi.fn().mockReturnValue(() => undefined),
      renameAgent: vi.fn().mockResolvedValue(null),
      enableRemoteControl: vi.fn().mockResolvedValue({ enabled: false, status: 'creating', sessionId: null, qrPayload: null, connectedAt: null, expiresAt: null, mobileConnected: false, error: null }),
      disableRemoteControl: vi.fn().mockResolvedValue({ enabled: false, status: 'creating', sessionId: null, qrPayload: null, connectedAt: null, expiresAt: null, mobileConnected: false, error: null }),
      getRemoteControlState: vi.fn().mockResolvedValue({ enabled: false, status: 'creating', sessionId: null, qrPayload: null, connectedAt: null, expiresAt: null, mobileConnected: false, error: null }),
      onRemoteStateChange: vi.fn().mockReturnValue(() => undefined)
    }
  })

  it('shows filter results when query is entered', async () => {
    render(
      <EditorPanel
        agentId="agent-1"
        projectDir="/project"
        theme="dark"
        tabs={[]}
        activeTabPath={null}
        fileContents={new Map()}
        onOpenFile={vi.fn()}
        onCloseTab={vi.fn()}
        onSelectTab={vi.fn()}
        onContentChange={vi.fn()}
        onSaveFile={vi.fn()}
      />
    )

    const filterInput = screen.getByPlaceholderText('Filter files...')
    fireEvent.change(filterInput, { target: { value: 'utils' } })

    await waitFor(() => {
      expect(window.hydra.searchFiles).toHaveBeenCalledWith('agent-1', 'utils', 100)
      expect(screen.getByText('utils.ts')).toBeTruthy()
    })
  })
})

describe('EditorPanel markdown preview', () => {
  afterEach(cleanup)

  beforeEach(() => {
    window.hydra = {
      ...window.hydra,
      readDir: vi.fn().mockResolvedValue([]),
      searchFiles: vi.fn().mockResolvedValue([]),
      watchDir: vi.fn(),
      unwatchDir: vi.fn(),
      onFsWatchEvent: vi.fn().mockReturnValue(() => undefined),
      openExternal: vi.fn().mockResolvedValue(true),
      readImage: vi.fn()
    }
  })

  const renderPanel = (path: string, content: string, onOpenFile = vi.fn()) =>
    render(
      <EditorPanel
        agentId="agent-1"
        projectDir="/project"
        theme="dark"
        tabs={[{ path, dirty: false }]}
        activeTabPath={path}
        fileContents={new Map([[path, content]])}
        onOpenFile={onOpenFile}
        onCloseTab={vi.fn()}
        onSelectTab={vi.fn()}
        onContentChange={vi.fn()}
        onSaveFile={vi.fn()}
      />
    )

  const DOC = '# Title\n\nSee [guide](guide.md), [site](https://example.com) and [below](#details).\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n## Details\n'

  it('renders a .md file as a preview by default, with GFM tables', () => {
    renderPanel('docs/README.md', DOC)
    expect(screen.getByRole('heading', { level: 1, name: 'Title' })).toBeTruthy()
    expect(screen.getByRole('table')).toBeTruthy()
    expect(screen.queryByTestId('mock-editor')).toBeNull()
  })

  it('switches between preview and raw', async () => {
    renderPanel('docs/README.md', DOC)
    fireEvent.click(screen.getByRole('button', { name: 'Raw' }))
    expect(await screen.findByTestId('mock-editor')).toBeTruthy()
    expect(screen.queryByTestId('markdown-preview')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Preview' }))
    expect(screen.getByTestId('markdown-preview')).toBeTruthy()
  })

  it('routes links: project files open in the editor, web links go to the browser', () => {
    const onOpenFile = vi.fn()
    renderPanel('docs/README.md', DOC, onOpenFile)
    fireEvent.click(screen.getByRole('link', { name: 'guide' }))
    expect(onOpenFile).toHaveBeenCalledWith('docs/guide.md')
    fireEvent.click(screen.getByRole('link', { name: 'site' }))
    expect(window.hydra.openExternal).toHaveBeenCalledWith('https://example.com')
  })

  it('loads a project-relative image through the daemon, resolved against the document folder', async () => {
    ;(window.hydra.readImage as ReturnType<typeof vi.fn>).mockResolvedValue('data:image/png;base64,QUJD')
    renderPanel('docs/README.md', '![shot](img/a.png)')
    const img = await screen.findByRole('img', { name: 'shot' })
    expect(img.getAttribute('src')).toBe('data:image/png;base64,QUJD')
    expect(window.hydra.readImage).toHaveBeenCalledWith('agent-1', 'docs/img/a.png')
  })

  it('shows a placeholder when the image cannot be read', async () => {
    ;(window.hydra.readImage as ReturnType<typeof vi.fn>).mockRejectedValue(new Error('too big'))
    renderPanel('docs/README.md', '![shot](img/a.png)')
    const placeholder = await screen.findByTitle('docs/img/a.png: too big')
    expect(placeholder.textContent).toBe('shot')
    expect(screen.queryByRole('img')).toBeNull()
  })

  it('keeps a loaded image mounted across re-renders (no reload, no placeholder flash)', async () => {
    ;(window.hydra.readImage as ReturnType<typeof vi.fn>).mockResolvedValue('data:image/png;base64,QUJD')
    const panel = (onOpenFile: () => void) => (
      <EditorPanel
        agentId="agent-1"
        projectDir="/project"
        theme="dark"
        tabs={[{ path: 'README.md', dirty: false }]}
        activeTabPath="README.md"
        fileContents={new Map([['README.md', '![shot](a.png)']])}
        onOpenFile={onOpenFile}
        onCloseTab={vi.fn()}
        onSelectTab={vi.fn()}
        onContentChange={vi.fn()}
        onSaveFile={vi.fn()}
      />
    )
    const { rerender } = render(panel(vi.fn()))
    const img = await screen.findByRole('img', { name: 'shot' })
    // The parent passes a fresh callback on every render, as App does.
    rerender(panel(vi.fn()))
    expect(screen.getByRole('img', { name: 'shot' })).toBe(img)
    expect(window.hydra.readImage).toHaveBeenCalledTimes(1)
  })

  it('gives headings GitHub-style ids, numbering duplicates', () => {
    renderPanel('README.md', '# Getting Started\n\n## Notes\n\n## Notes\n')
    expect(screen.getByRole('heading', { level: 1 }).id).toBe('getting-started')
    expect(screen.getAllByRole('heading', { level: 2 }).map((h) => h.id)).toEqual(['notes', 'notes-1'])
  })

  it('does not ask the daemon for remote images', () => {
    renderPanel('docs/README.md', '![logo](https://example.com/a.png)')
    expect(screen.getByRole('img', { name: 'logo' }).getAttribute('src')).toBe('https://example.com/a.png')
    expect(window.hydra.readImage).not.toHaveBeenCalled()
  })

  it('draws ```mermaid blocks as diagrams with the theme of the app', async () => {
    renderPanel('README.md', '# Flow\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\n```js\nconst a = 1\n```\n')
    expect(await screen.findByTestId('mermaid-svg')).toBeTruthy()
    expect(mermaidMock.render).toHaveBeenCalledWith(expect.stringMatching(/^mermaid-/), 'flowchart LR\n  A --> B')
    expect(mermaidMock.initialize).toHaveBeenCalledWith(expect.objectContaining({ securityLevel: 'strict', theme: 'dark' }))
    // Other fenced blocks stay code.
    expect(screen.getByText('const a = 1')).toBeTruthy()
  })

  it('opens links inside a diagram in the browser instead of navigating the window', async () => {
    mermaidMock.render.mockResolvedValueOnce({
      svg: '<svg data-testid="mermaid-svg"><a xlink:href="https://example.org/a"><text>Docs</text></a><text>Plain</text></svg>'
    })
    renderPanel('README.md', '```mermaid\nflowchart LR\n  A[Docs]\n```\n')
    await screen.findByTestId('mermaid-svg')
    // `fireEvent` returns false when the default action (following the link) was prevented.
    expect(fireEvent.click(screen.getByText('Docs'))).toBe(false)
    expect(window.hydra.openExternal).toHaveBeenCalledWith('https://example.org/a')
    expect(fireEvent.click(screen.getByText('Plain'))).toBe(true)
    expect(window.hydra.openExternal).toHaveBeenCalledTimes(1)
  })

  it('shows the source and the error when a mermaid block does not parse', async () => {
    renderPanel('README.md', '```mermaid\nbroken\n```\n')
    expect(await screen.findByText('Mermaid diagram could not be rendered')).toBeTruthy()
    expect(screen.getByText('Parse error on line 1')).toBeTruthy()
    expect(screen.getByText('broken')).toBeTruthy()
  })

  it('opens and closes the full-screen preview (Escape closes it)', () => {
    renderPanel('docs/README.md', DOC)
    fireEvent.click(screen.getByRole('button', { name: /Full screen/ }))
    expect(screen.getByRole('dialog', { name: 'Markdown preview' })).toBeTruthy()
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(screen.queryByRole('dialog')).toBeNull()
  })

  it('keeps the plain editor for other files', async () => {
    renderPanel('src/app.ts', 'const a = 1')
    expect(screen.queryByRole('button', { name: 'Raw' })).toBeNull()
    expect(await screen.findByTestId('mock-editor')).toBeTruthy()
  })
})
