import { describe, expect, it, vi } from 'vitest'
import { joinOutput, TERMINAL_OUTPUT_CAP, TERMINAL_OUTPUT_ENTRY, TerminalOutput } from './terminalOutput'

describe('TerminalOutput', () => {
  it('holds at most the cap and keeps positions absolute across trims', () => {
    const output = new TerminalOutput(100, 10)
    let all = ''
    for (let i = 0; i < 100; i++) {
      const chunk = String(i).padStart(7, '.')
      all += chunk
      output.append(chunk)
      expect(output.text().length).toBeLessThanOrEqual(100)
    }
    expect(output.end).toBe(all.length)
    expect(output.text()).toBe(all.slice(output.start))
    expect(output.text().length).toBeGreaterThan(80)
  })

  it('bounds a single append far over the default cap', () => {
    const output = new TerminalOutput()
    output.append('x'.repeat(3 * TERMINAL_OUTPUT_CAP))
    expect(output.text().length).toBeLessThanOrEqual(TERMINAL_OUTPUT_CAP)
    expect(output.text().length).toBeGreaterThan(TERMINAL_OUTPUT_CAP - TERMINAL_OUTPUT_ENTRY)
  })

  it('coalesces small chunks', () => {
    const output = new TerminalOutput()
    for (let i = 0; i < 10_000; i++) output.append('0123456789')
    expect(output.entryCount).toBe(Math.ceil(100_000 / TERMINAL_OUTPUT_ENTRY))
  })

  it('reads the unseen text, and asks for a reset when the reader fell behind', () => {
    const output = new TerminalOutput(40, 10)
    output.append('abcdef')
    const first = output.readFrom(0, output.epoch)
    expect(first).toEqual({ text: 'abcdef', position: 6, epoch: 0, reset: false })
    output.append('ghijklmnopqrstuvwxyz')
    expect(output.readFrom(first.position, 0)).toMatchObject({ text: 'ghijklmnopqrstuvwxyz', position: 26, reset: false })
    output.append('0123456789012345678901234')
    const behind = output.readFrom(first.position, 0)
    expect(behind.reset).toBe(true)
    expect(behind.text).toBe(output.text())
    expect(behind.position).toBe(output.end)
  })

  it('starts the held text right after a line feed when one is near', () => {
    const output = new TerminalOutput(40, 10)
    for (let i = 0; i < 20; i++) output.append('\x1b[31mab\n')
    expect(output.text().startsWith('\x1b[31mab\n')).toBe(true)
    expect(output.text().length).toBeLessThanOrEqual(40)
  })

  it('never splits a surrogate pair', () => {
    for (const lead of ['', 'a']) {
      const output = new TerminalOutput(40, 10)
      output.append(lead)
      output.append('😀'.repeat(100))
      output.append('b')
      output.append('😀'.repeat(7))
      expect(output.text()).not.toMatch(/[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/)
    }
  })

  it('starts a new epoch on replace and clear, and only when something changes', () => {
    const output = new TerminalOutput()
    const listener = vi.fn()
    const unsubscribe = output.subscribe(listener)
    output.clear()
    expect(output.epoch).toBe(0)
    expect(listener).not.toHaveBeenCalled()

    output.append('one')
    output.replace('one')
    expect(output.epoch).toBe(0)
    output.replace('two')
    expect(output.epoch).toBe(1)
    expect(output.readFrom(3, 0)).toMatchObject({ text: 'two', reset: true })
    output.clear()
    expect(output.epoch).toBe(2)
    expect(output.isEmpty).toBe(true)
    expect(listener).toHaveBeenCalledTimes(3)

    unsubscribe()
    output.append('x')
    expect(listener).toHaveBeenCalledTimes(3)
  })

  it('keeps what was claimed across a replace, and forgets it on clear', () => {
    const output = new TerminalOutput()
    output.append('one')
    output.replace('two')
    expect(output.answeredTo).toBe(0)

    output.claimAnswers(3)
    output.append(' more')
    output.claimAnswers(1)
    expect(output.answeredTo).toBe(3)
    output.replace('something else')
    expect(output.answeredTo).toBe(output.end)
    output.clear()
    output.append('new')
    expect(output.answeredTo).toBe(0)
  })

  it('marks loaded text answered before the listeners read it', () => {
    const output = new TerminalOutput()
    const seen: number[] = []
    output.subscribe(() => seen.push(output.answeredTo))
    output.extendOrReplace('old', true)
    output.extendOrReplace('unrelated', true)
    expect(seen).toEqual([3, 9])
    output.extendOrReplace('unrelated and live')
    expect(output.answeredTo).toBe(9)
  })

  it('stays answered up to the same place when trimmed', () => {
    const output = new TerminalOutput(40, 10)
    output.append('a'.repeat(30))
    output.markAnswered()
    output.append('b'.repeat(30))
    expect(output.answeredTo).toBe(30)
    expect(output.end).toBe(60)
  })

  it('extends without a new epoch', () => {
    const output = new TerminalOutput()
    output.append('one')
    output.extendOrReplace('one two')
    expect([output.text(), output.epoch]).toEqual(['one two', 0])
    output.extendOrReplace('three')
    expect([output.text(), output.epoch]).toEqual(['three', 1])
  })
})

describe('joinOutput', () => {
  const stream = Array.from({ length: 200 }, (_, i) => `line ${i}\n`).join('')

  it('takes the side that contains the other', () => {
    expect(joinOutput('', 'snap')).toBe('snap')
    expect(joinOutput('live', '')).toBe('live')
    expect(joinOutput('cd', 'abcd')).toBe('abcd')
    expect(joinOutput('abcd', 'cd')).toBe('abcd')
    expect(joinOutput(stream.slice(100, 400), stream)).toBe(stream)
    expect(joinOutput(stream, stream.slice(100, 400))).toBe(stream)
  })

  it('stitches texts that overlap because one side lost its beginning or is newer', () => {
    expect(joinOutput(stream.slice(500), stream.slice(0, 900))).toBe(stream)
    expect(joinOutput(stream.slice(0, 900), stream.slice(500))).toBe(stream)
  })

  it('does not relate texts on a chance overlap', () => {
    expect(joinOutput('live codex frame', 'older snapshot')).toBeNull()
    expect(joinOutput('t and more', 'older snapshot')).toBeNull()
  })
})
