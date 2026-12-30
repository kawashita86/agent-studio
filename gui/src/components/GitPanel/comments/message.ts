// The one message that carries all comments to the agent. Plain text, pure.
import { lineLabel } from './model'
import type { DiffComment } from './store'

const MAX_QUOTED_LINES = 6
const MAX_LINE_LENGTH = 160

export const STALE_NOTE = 'The code changed since this comment'

/** Escape sequences and other control characters would act on the agent's terminal. Tabs would ask it to complete. */
export function clean(text: string): string {
  return text
    .replace(/\r\n?/g, '\n')
    .replace(/\t/g, '    ')
    .replace(/[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/g, '')
}

function quote(lines: string[]): string {
  const out = lines.slice(0, MAX_QUOTED_LINES).map((raw) => {
    const line = clean(raw)
    return `> ${line.length > MAX_LINE_LENGTH ? `${line.slice(0, MAX_LINE_LENGTH)}...` : line}`
  })
  const rest = lines.length - MAX_QUOTED_LINES
  if (rest > 0) out.push(`> (${rest} more ${rest === 1 ? 'line' : 'lines'})`)
  return out.join('\n')
}

function note(comment: DiffComment): string {
  const many = comment.start !== comment.end
  const notes: string[] = []
  if (comment.kind === 'removed') notes.push(many ? 'removed lines' : 'removed line')
  if (comment.kind === 'old') notes.push('old line numbers, partly removed')
  if (comment.stale) notes.push('the code changed since this comment; line numbers and quote are from before')
  return notes.map((n) => ` (${n})`).join('')
}

export function formatReviewMessage(comments: DiffComment[]): string {
  const files = [...new Set(comments.map((c) => c.file))]
  const blocks = files.flatMap((file) =>
    comments
      .filter((c) => c.file === file)
      .sort((a, b) => a.start - b.start)
      .map((c) => `${clean(file)}:${lineLabel(c)}${note(c)}\n${quote(c.quoted)}\n\nComment: ${clean(c.text).trim()}`)
  )
  return ['Here are my review comments on your changes. Please address each one.', ...blocks].join('\n\n')
}
