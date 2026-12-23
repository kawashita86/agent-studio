import { describe, expect, it } from 'vitest'
import { formatReviewMessage } from './message'
import type { DiffComment } from './store'

const comment = (over: Partial<DiffComment>): DiffComment => ({
  id: 'c', file: 'src/a.ts', side: 'additions', start: 3, end: 3, kind: 'new', quoted: ['const x = 1'],
  text: 'Use y', stale: false, ...over
})

describe('formatReviewMessage', () => {
  it('lists the comments per file in line order', () => {
    expect(
      formatReviewMessage([
        comment({ start: 10, end: 11, kind: 'removed', side: 'deletions', quoted: ['a', 'b'], text: 'Why gone?\nRestore it.' }),
        comment({ file: 'b.rs', quoted: ['fn main() {}'], text: 'Rename' }),
        comment({})
      ])
    ).toBe(
      [
        'Here are my review comments on your changes. Please address each one.',
        'src/a.ts:3\n> const x = 1\n\nComment: Use y',
        'src/a.ts:10-11 (removed lines)\n> a\n> b\n\nComment: Why gone?\nRestore it.',
        'b.rs:3\n> fn main() {}\n\nComment: Rename'
      ].join('\n\n')
    )
  })

  it('says when the code changed, cuts long quotes and drops control characters', () => {
    const message = formatReviewMessage([
      comment({
        stale: true,
        end: 10,
        quoted: ['\tif x {\u001b[31m', 'y'.repeat(300), '3', '4', '5', '6', '7', '8'],
        text: 'a\r\nb\u0003'
      })
    ])
    expect(message).toContain('src/a.ts:3-10 (the code changed since this comment')
    expect(message).toContain('>     if x {[31m')
    expect(message).toContain(`> ${'y'.repeat(160)}...\n`)
    expect(message).toContain('> (2 more lines)')
    expect(message).toContain('Comment: a\nb')
    // eslint-disable-next-line no-control-regex
    expect(message).not.toMatch(/[\u0000-\u0009\u000b-\u001f]/)
  })
})
