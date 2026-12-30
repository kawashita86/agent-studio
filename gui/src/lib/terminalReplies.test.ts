import { describe, expect, it } from 'vitest'
import { isTerminalReply } from './terminalReplies'

describe('isTerminalReply', () => {
  it.each([
    '\x1b[12;40R',
    '\x1b[?12;40R',
    '\x1b[0n',
    '\x1b[?1;2c',
    '\x1b[?62;4;9;22c',
    '\x1b[>0;276;0c',
    '\x1b[4;600;800t',
    '\x1b[6;17;8t',
    '\x1b[8;24;80t',
    '\x1b[?2004;1$y',
    '\x1b[4;2$y',
    '\x1b[?0u',
    '\x1b[?1;0;256S',
    '\x1b]10;rgb:e8e8/e4e4/e0e0\x1b\\',
    '\x1b]11;rgb:2626/2626/2424\x07',
    '\x1b]4;1;rgb:e5e5/3939/3535\x1b\\',
    '\x1bP1$r0m\x1b\\',
    '\x1bP>|xterm.js(5.5.0)\x1b\\'
  ])('takes %j for a reply', (data) => {
    expect(isTerminalReply(data)).toBe(true)
  })

  it.each([
    'a',
    'C',
    't',
    '\r',
    '\x1b',
    '\x1b[A',
    '\x1b[C',
    '\x1b[1;5C',
    '\x1bOR',
    '\x1b[15~',
    '\x1b[I',
    '\x1b[<0;10;5M',
    '\x1bP',
    '\x1b]',
    '\x1b[200~\x1b[12;40R\x1b[201~',
    'see \x1b[0n',
    '\x1b[12;40Rx'
  ])('lets %j through', (data) => {
    expect(isTerminalReply(data)).toBe(false)
  })
})
