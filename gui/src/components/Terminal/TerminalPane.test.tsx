// @vitest-environment jsdom

import { act, render } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { ILink, ILinkHandler, ILinkProvider } from '@xterm/xterm'
import { TerminalPane } from './TerminalPane'
import { TerminalOutput } from '../../lib/terminalOutput'

function outputOf(text = '', cap?: number): TerminalOutput {
  const output = new TerminalOutput(cap)
  output.append(text)
  return output
}

const { terminalState } = vi.hoisted(() => ({
  terminalState: {
    /** Build real (never opened) xterms, to test against its parser. */
    real: false,
    instances: [] as Array<{
      options: Record<string, unknown>
      write: ReturnType<typeof vi.fn>
      writeCallbacks: Array<() => void>
      reset: ReturnType<typeof vi.fn>
      dispose: ReturnType<typeof vi.fn>
      loadAddon: ReturnType<typeof vi.fn>
      open: ReturnType<typeof vi.fn>
      focus: ReturnType<typeof vi.fn>
      onDataHandler: ((data: string) => void) | null
      onData: (handler: (data: string) => void) => void
    }>,
    plainLinkHandler: null as ((event: MouseEvent, uri: string) => void) | null
  }
}))

vi.mock('@xterm/xterm', async (importActual) => {
  const actual = await importActual<typeof import('@xterm/xterm')>()
  return {
  Terminal: class MockTerminal {
    cols = 80
    rows = 24
    options: Record<string, unknown>
    writeCallbacks: Array<() => void> = []
    write = vi.fn((_: string, callback?: () => void) => {
      if (callback) this.writeCallbacks.push(callback)
    })
    reset = vi.fn()
    dispose = vi.fn()
    loadAddon = vi.fn()
    open = vi.fn()
    attachCustomKeyEventHandler = vi.fn()
    scrollToBottom = vi.fn()
    focus = vi.fn()
    buffer = { active: { baseY: 0, viewportY: 0, length: 24 } }
    onDataHandler: ((data: string) => void) | null = null

    constructor(options: Record<string, unknown> = {}) {
      this.options = options
      if (terminalState.real) {
        const real = new actual.Terminal(options)
        // jsdom cannot render it, and the mocked addons cannot be loaded into it.
        real.open = () => {}
        real.loadAddon = () => {}
        Object.defineProperty(real, 'unicode', { value: undefined })
        return real as unknown as MockTerminal
      }
      terminalState.instances.push(this)
    }

    onData(handler: (data: string) => void) {
      this.onDataHandler = handler
    }

    onScroll() {
      return { dispose: vi.fn() }
    }
  }
  }
})

vi.mock('@xterm/addon-fit', () => ({
  FitAddon: class MockFitAddon {
    fit = vi.fn()
  }
}))

vi.mock('@xterm/addon-image', () => ({
  ImageAddon: class MockImageAddon {}
}))

vi.mock('@xterm/addon-web-links', () => ({
  WebLinksAddon: class MockWebLinksAddon {
    constructor(handler: (event: MouseEvent, uri: string) => void) {
      terminalState.plainLinkHandler = handler
    }
  }
}))

const RANGE = { start: { x: 1, y: 1 }, end: { x: 4, y: 1 } }

function renderWithLinks() {
  const openExternal = vi.fn().mockResolvedValue(true)
  window.hydra = { ...window.hydra, openExternal }
  const view = render(<TerminalPane output={outputOf()} />)
  const term = terminalState.instances[0]
  const handler = term.options.linkHandler as ILinkHandler
  const host = term.open.mock.calls[0][0] as HTMLElement
  const event = new MouseEvent('mouseup', { cancelable: true })
  return { view, handler, host, event, openExternal }
}

describe('TerminalPane', () => {
  it.each(['https://example.com/x', 'http://example.com', 'mailto:a@example.com'])('opens an OSC 8 link to %s once', (uri) => {
    const { handler, event, openExternal } = renderWithLinks()
    handler.activate(event, uri, RANGE)
    expect(openExternal).toHaveBeenCalledTimes(1)
    expect(openExternal).toHaveBeenCalledWith(uri)
    expect(event.defaultPrevented).toBe(true)
    // xterm only lets mailto: through with this set.
    expect(handler.allowNonHttpProtocols).toBe(true)
  })

  it.each(['file:///etc/passwd', 'javascript:alert(1)', 'vscode://file/x', 'not a url'])('never opens %s, from either link kind', (uri) => {
    const { handler, event, openExternal } = renderWithLinks()
    handler.activate(event, uri, RANGE)
    terminalState.plainLinkHandler?.(event, uri)
    expect(openExternal).not.toHaveBeenCalled()
  })

  it('opens a plain URL through the same path', () => {
    const { event, openExternal } = renderWithLinks()
    terminalState.plainLinkHandler?.(event, 'https://example.com')
    expect(openExternal).toHaveBeenCalledWith('https://example.com')
  })

  it('shows the real target while hovering an OSC 8 link, and removes it on leave and dispose', () => {
    const { view, handler, host, event } = renderWithLinks()
    handler.hover?.(event, 'https://ex\u0430mple.com/a b', RANGE)
    expect(host.title).toBe('https://xn--exmple-4nf.com/a%20b')
    handler.leave?.(event, 'https://ex\u0430mple.com/a b', RANGE)
    expect(host.hasAttribute('title')).toBe(false)

    handler.hover?.(event, 'file:///etc/passwd', RANGE)
    expect(host.title).toBe('file:///etc/passwd')
    view.unmount()
    expect(host.hasAttribute('title')).toBe(false)
  })

  it('handles the OSC 8 links of the real xterm link provider', async () => {
    const { handler, host, event, openExternal } = renderWithLinks()
    const { Terminal } = await vi.importActual<typeof import('@xterm/xterm')>('@xterm/xterm')
    // Not opened: jsdom cannot render xterm, but the buffer and the built-in OSC 8 provider work without it.
    const real = new Terminal({ linkHandler: handler, allowProposedApi: true })
    const osc8 = (uri: string, text: string) => `\x1b]8;;${uri}\x07${text}\x1b]8;;\x07`
    await new Promise<void>((resolve) =>
      real.write(`${osc8('https://example.com/pr/1', 'PR')} ${osc8('mailto:a@example.com', 'mail')} ${osc8('file:///tmp/x', 'file')}`, resolve)
    )
    const core = (real as unknown as { _core: { _linkProviderService: { linkProviders: ILinkProvider[] } } })._core
    const links = await new Promise<ILink[]>((resolve) => core._linkProviderService.linkProviders[0].provideLinks(1, (found) => resolve(found ?? [])))
    expect(links.map((link) => link.text)).toEqual(['https://example.com/pr/1', 'mailto:a@example.com', 'file:///tmp/x'])

    links[0].hover?.(event, links[0].text)
    expect(host.title).toBe('https://example.com/pr/1')
    links[0].leave?.(event, links[0].text)
    expect(host.hasAttribute('title')).toBe(false)

    for (const link of links) link.activate(event, link.text)
    expect(openExternal.mock.calls).toEqual([['https://example.com/pr/1'], ['mailto:a@example.com']])
    real.dispose()
  })

  it('updates theme colors in place without recreating xterm', async () => {
    const view = render(<TerminalPane output={outputOf()} autoFocus={false} />)
    const term = terminalState.instances[0]
    await act(async () => {
      document.documentElement.style.setProperty('--color-terminal-bg', '#10161d')
      document.documentElement.dataset.theme = 'modern-workspace-soft'
    })
    expect((term.options.theme as Record<string, string>).background).toBe('#10161d')
    expect(terminalState.instances).toHaveLength(1)
    expect(term.dispose).not.toHaveBeenCalled()
    view.unmount()
    document.documentElement.style.removeProperty('--color-terminal-bg')
    delete document.documentElement.dataset.theme
  })

  beforeEach(() => {
    terminalState.instances = []
    terminalState.real = false
    vi.clearAllMocks()

    globalThis.ResizeObserver = class {
      observe() {}
      disconnect() {}
      unobserve() {}
    } as unknown as typeof ResizeObserver

    globalThis.requestAnimationFrame = (cb: FrameRequestCallback) => {
      cb(0)
      return 1
    }
    globalThis.cancelAnimationFrame = () => {}
    // jsdom has no layout: give every element a real box so the zero-size guard lets fits through.
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => 800 })
    Object.defineProperty(HTMLElement.prototype, 'clientHeight', { configurable: true, get: () => 600 })
  })

  it('writes only the new text, and resets when the output is cleared or replaced', () => {
    const output = outputOf('hello')
    render(<TerminalPane output={output} />)
    const term = terminalState.instances[0]

    expect(term.write).toHaveBeenCalledWith('hello', expect.any(Function))
    term.writeCallbacks.shift()?.()

    act(() => output.append(' world'))
    expect(term.write).toHaveBeenLastCalledWith(' world', expect.any(Function))
    term.writeCallbacks.shift()?.()
    expect(term.reset).not.toHaveBeenCalled()

    act(() => output.replace('x'))
    expect(term.reset).toHaveBeenCalledTimes(1)
    expect(term.write).toHaveBeenLastCalledWith('x', expect.any(Function))
    term.writeCallbacks.shift()?.()

    act(() => output.clear())
    expect(term.reset).toHaveBeenCalledTimes(2)
    expect(term.write).toHaveBeenCalledTimes(3)
  })

  it('does not reset when old text is trimmed while the terminal is up to date', () => {
    const output = outputOf('aaaaaaaa', 16)
    render(<TerminalPane output={output} />)
    const term = terminalState.instances[0]
    term.writeCallbacks.shift()?.()

    for (const chunk of ['bbbbbbbb', 'cccccccc', 'dddddddd']) {
      act(() => output.append(chunk))
      expect(term.write).toHaveBeenLastCalledWith(chunk, expect.any(Function))
      term.writeCallbacks.shift()?.()
    }
    expect(output.start).toBeGreaterThan(0)
    expect(term.reset).not.toHaveBeenCalled()
  })

  it('resets and replays what is held when it fell behind the trim', () => {
    const output = outputOf('aaaaaaaa', 16)
    render(<TerminalPane output={output} />)
    const term = terminalState.instances[0]

    // The first write is still in flight while far more than the cap arrives.
    act(() => output.append('b'.repeat(8) + 'c'.repeat(8) + 'd'.repeat(8)))
    act(() => term.writeCallbacks.shift()?.())
    expect(term.reset).toHaveBeenCalledTimes(1)
    expect(term.write).toHaveBeenLastCalledWith(output.text(), expect.any(Function))
  })

  it('replays the output into the new xterm when a setting recreates it, ignoring the old one\'s late callback', () => {
    const output = outputOf('hello world')
    const { rerender } = render(<TerminalPane output={output} fontSize={12} />)
    const first = terminalState.instances[0]
    expect(first.write).toHaveBeenCalledWith('hello world', expect.any(Function))

    rerender(<TerminalPane output={output} fontSize={16} />)
    expect(first.dispose).toHaveBeenCalled()
    const second = terminalState.instances[1]
    expect(second).toBeDefined()
    expect(second.options.fontSize).toBe(16)
    expect(second.write).toHaveBeenCalledWith('hello world', expect.any(Function))

    act(() => output.append('!'))
    act(() => first.writeCallbacks.shift()?.())
    expect(first.write).toHaveBeenCalledTimes(1)
    expect(second.write).toHaveBeenCalledTimes(1)
    act(() => second.writeCallbacks.shift()?.())
    expect(second.write).toHaveBeenLastCalledWith('!', expect.any(Function))
  })

  it('stops listening when unmounted', () => {
    const output = outputOf('hello')
    const view = render(<TerminalPane output={output} />)
    const term = terminalState.instances[0]
    term.writeCallbacks.shift()?.()
    view.unmount()
    output.append(' more')
    expect(term.write).toHaveBeenCalledTimes(1)
  })

  it('replays saved output only after the first fit, so it is not laid out at the default 80x24', () => {
    // No box yet (hidden / mid view switch): fits are skipped, so nothing may be written.
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => 0 })
    const output = outputOf('frame')
    const { rerender } = render(<TerminalPane output={output} isVisible={false} />)
    const term = terminalState.instances[0]
    expect(term.write).not.toHaveBeenCalled()

    // The pane gets its real size and becomes visible: the fit runs, then the output is replayed.
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => 800 })
    rerender(<TerminalPane output={output} isVisible />)
    expect(term.write).toHaveBeenCalledWith('frame', expect.any(Function))
  })

  it('queues later output until the active xterm write finishes', () => {
    const output = outputOf('hello')
    render(<TerminalPane output={output} />)
    const term = terminalState.instances[0]

    expect(term.write).toHaveBeenCalledTimes(1)
    act(() => output.append(' world'))
    expect(term.write).toHaveBeenCalledTimes(1)

    act(() => term.writeCallbacks.shift()?.())
    expect(term.write).toHaveBeenCalledTimes(2)
    expect(term.write).toHaveBeenLastCalledWith(' world', expect.any(Function))
  })

  it('forwards terminal keystrokes through onData', () => {
    const onData = vi.fn()
    render(<TerminalPane output={outputOf()} onData={onData} />)
    const term = terminalState.instances[0]

    term.onDataHandler?.('\r')
    term.onDataHandler?.('a')

    expect(onData).toHaveBeenNthCalledWith(1, '\r')
    expect(onData).toHaveBeenNthCalledWith(2, 'a')
  })

  it('writes what was answered first, dropping replies but not keys, then the rest normally', () => {
    const output = outputOf('old')
    output.markAnswered()
    output.append('new')
    const onData = vi.fn()
    render(<TerminalPane output={output} onData={onData} />)
    const term = terminalState.instances[0]

    expect(term.write.mock.calls.map((call) => call[0])).toEqual(['old'])
    term.onDataHandler?.('\x1b[1;1R')
    term.onDataHandler?.('x')
    expect(onData.mock.calls).toEqual([['x']])

    act(() => term.writeCallbacks.shift()?.())
    expect(term.write).toHaveBeenLastCalledWith('new', expect.any(Function))
    term.onDataHandler?.('\x1b[2;2R')
    expect(onData).toHaveBeenLastCalledWith('\x1b[2;2R')
    expect(output.answeredTo).toBe(output.end)
  })

  it('claims nothing in a pane that cannot send input', () => {
    const output = outputOf('query')
    render(<TerminalPane output={output} />)
    expect(output.answeredTo).toBe(0)
  })

  it('answers a query of the real xterm parser once: live yes, replayed no', async () => {
    terminalState.real = true
    const onData = vi.fn()
    const output = outputOf('hi\x1b[6n')
    const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 20)))

    const first = render(<TerminalPane output={output} onData={onData} autoFocus={false} />)
    await settle()
    expect(onData.mock.calls).toEqual([['\x1b[1;3R']])
    first.unmount()

    onData.mockClear()
    render(<TerminalPane output={output} onData={onData} autoFocus={false} />)
    await settle()
    expect(onData).not.toHaveBeenCalled()

    act(() => output.append('\x1b[6n'))
    await settle()
    expect(onData.mock.calls).toEqual([['\x1b[1;3R']])
  })

  it('preserves raw line-ending semantics for TUI apps', () => {
    render(<TerminalPane output={outputOf()} />)
    const term = terminalState.instances[0]

    expect(term.options.convertEol).toBe(false)
  })

  it('notifies terminal size changes through onResize', () => {
    const onResize = vi.fn()
    render(<TerminalPane output={outputOf()} onResize={onResize} />)
    expect(onResize).toHaveBeenCalledWith(80, 24)
  })

  it('re-notifies the PTY size when the pane becomes visible again, even if unchanged (shared PTY may have been resized)', () => {
    const onResize = vi.fn()
    const { rerender } = render(<TerminalPane output={outputOf()} onResize={onResize} isVisible={false} />)
    onResize.mockClear()
    rerender(<TerminalPane output={outputOf()} onResize={onResize} isVisible />)
    expect(onResize).toHaveBeenCalledWith(80, 24)
  })

  it('never notifies the PTY while the container has no box', () => {
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => 0 })
    const onResize = vi.fn()
    render(<TerminalPane output={outputOf()} onResize={onResize} />)
    expect(onResize).not.toHaveBeenCalled()
  })

  it('does not autofocus when disabled', () => {
    render(<TerminalPane output={outputOf()} autoFocus={false} />)
    const term = terminalState.instances[0]

    expect(term.focus).not.toHaveBeenCalled()
  })
})
