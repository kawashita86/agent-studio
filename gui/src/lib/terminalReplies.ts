/**
 * What xterm (and its image addon) sends back by itself when the output asks: one whole reply per `onData` call. Keys,
 * pastes and mouse reports do not match, except Shift/Ctrl+F3, which looks like a cursor position report.
 */
const REPLY = new RegExp(
  '^(?:' +
    [
      '\\x1b\\[\\??\\d+;\\d+R', // cursor position
      '\\x1b\\[0n', // device status
      '\\x1b\\[[?>][\\d;]*c', // device attributes
      '\\x1b\\[[468];\\d+;\\d+t', // window and cell size
      '\\x1b\\[\\??\\d+;\\d+\\$y', // mode report
      '\\x1b\\[\\?\\d*u', // kitty keyboard flags
      '\\x1b\\[\\?[\\d;]+S', // graphics attributes (image addon)
      '\\x1b\\](?:4;\\d+|1[012]);[^\\x07\\x1b]*(?:\\x07|\\x1b\\\\)', // colours
      '\\x1bP[^\\x1b]*\\x1b\\\\' // DCS (settings, version)
    ].join('|') +
    ')$'
)

export function isTerminalReply(data: string): boolean {
  return REPLY.test(data)
}
