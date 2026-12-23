import { describe, expect, it } from 'vitest'
import { anchorFromRange, diffModel, inHunk, isStale, newLineOfOld, splitLines } from './model'

const lines = (...l: string[]) => l.map((x) => `${x}\n`).join('')
// old line 2 is removed; "d" is changed into "D" and "D2".
const model = diffModel('a.ts', lines('a', 'b', 'c', 'd', 'e'), lines('a', 'c', 'D', 'D2', 'e'))

describe('diff lines', () => {
  it('splits CRLF text and drops the final newline', () => {
    expect(splitLines('a\r\nb\r\n')).toEqual(['a', 'b'])
    expect(splitLines('')).toEqual([])
  })

  it('maps unchanged old lines to the new file and reports removed ones', () => {
    expect([1, 2, 3, 4, 5].map((n) => newLineOfOld(model.diff, n))).toEqual([1, null, 2, null, 5])
  })

  it('anchors added, unchanged and removed lines', () => {
    expect(anchorFromRange(model, { start: 3, end: 4, side: 'additions' })).toMatchObject({
      side: 'additions', start: 3, end: 4, kind: 'new', quoted: ['D', 'D2']
    })
    expect(anchorFromRange(model, { start: 2, end: 2, side: 'deletions' })).toMatchObject({
      side: 'deletions', start: 2, kind: 'removed', quoted: ['b']
    })
    // An unchanged line picked in the old column is a line of the new file.
    expect(anchorFromRange(model, { start: 3, end: 3, side: 'deletions' })).toMatchObject({
      side: 'additions', start: 2, kind: 'new', quoted: ['c']
    })
    expect(anchorFromRange(model, { start: 2, end: 3, side: 'deletions' })).toMatchObject({ side: 'deletions', kind: 'old' })
  })

  it('orders a backwards drag, keeps the end of a drag across sides, rejects missing lines', () => {
    expect(anchorFromRange(model, { start: 4, end: 3 })).toMatchObject({ start: 3, end: 4 })
    expect(anchorFromRange(model, { start: 2, side: 'deletions', end: 3, endSide: 'additions' })).toMatchObject({
      side: 'additions', start: 3, end: 3
    })
    expect(anchorFromRange(model, { start: 9, end: 9 })).toBeNull()
    expect(anchorFromRange(model, { start: 0, end: 1 })).toBeNull()
  })
})

describe('isStale', () => {
  const at = (modified: string, original: string) => diffModel('a.ts', original, modified)
  const original = lines('a', 'b', 'c', 'd', 'e')
  const anchor = anchorFromRange(model, { start: 3, end: 3 })!

  it('keeps a comment while its line is where it was', () => {
    expect(isStale(model, anchor)).toBe(false)
    expect(isStale(at(lines('a', 'c', 'D', 'x', 'e'), original), anchor)).toBe(false)
  })

  it('flags a changed or moved line', () => {
    expect(isStale(at(lines('a', 'c', 'DD', 'D2', 'e'), original), anchor)).toBe(true)
    expect(isStale(at(lines('new', 'a', 'c', 'D'), original), anchor)).toBe(true)
  })

  it('does not take an equal line for the commented one', () => {
    const braces = at(lines('f() {', '}', 'g() {', '}'), '')
    const brace = anchorFromRange(braces, { start: 2, end: 2 })!
    // A line inserted above puts another function's brace at line 2.
    expect(isStale(at(lines('h() {', '}', 'f() {', '}'), ''), brace)).toBe(true)
  })

  it('flags a removed line that is no longer removed', () => {
    const removed = anchorFromRange(model, { start: 2, end: 2, side: 'deletions' })!
    expect(isStale(model, removed)).toBe(false)
    expect(isStale(at(original, original), removed)).toBe(true)
  })

  it('knows which lines are folded', () => {
    const long = Array.from({ length: 40 }, (_, i) => `l${i}`)
    const changed = [...long]
    changed[1] = 'x'
    const m = diffModel('a.ts', lines(...long), lines(...changed))
    expect(inHunk(m.diff, 'additions', 2)).toBe(true)
    expect(inHunk(m.diff, 'additions', 30)).toBe(false)
  })
})
