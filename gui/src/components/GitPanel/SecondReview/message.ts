// The message that hands the reviewer's findings to the agent. Plain text, pure.
import type { ReviewFinding } from '../../../bridge/generated'
import { clean } from '../comments/message'

const line = (text: string): string => clean(text).replace(/\n+/g, ' ').trim()

const header = (reviewer: string): string =>
  `Another model (${line(reviewer)}) reviewed your changes. It can be wrong: check each point against the code before you change anything, and say which points you disagree with.`

export const place = (finding: Pick<ReviewFinding, 'file' | 'line'>): string =>
  finding.line === null ? finding.file : `${finding.file}:${finding.line}`

export function findingsMessage(reviewer: string, findings: ReviewFinding[]): string {
  const blocks = findings.map(
    (f, i) => `${i + 1}. [${f.severity}] ${line(place(f))} - ${line(f.title)}\n${clean(f.comment).trim()}`
  )
  return [header(reviewer), ...blocks].join('\n\n')
}

export function textMessage(reviewer: string, text: string): string {
  return [header(reviewer), clean(text).trim()].join('\n\n')
}
