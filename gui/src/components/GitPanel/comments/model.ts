// Where a comment sits in a diff, and whether the code it was written on is still there. Pure logic.
import { parseDiffFromFile, type FileDiffMetadata, type SelectedLineRange } from '@pierre/diffs'

/** `additions` counts lines of the new file (added and unchanged ones), `deletions` lines of the old one. */
export type Side = 'additions' | 'deletions'

export interface Anchor {
  side: Side
  /** 1-based, inclusive. */
  start: number
  end: number
  /** `removed`: every line was removed. `old`: old line numbers, only some of the lines were removed. */
  kind: 'new' | 'removed' | 'old'
  /** The commented lines as they were when the comment was started. */
  quoted: string[]
  /** The lines around them, to tell equal lines apart. */
  before?: string
  after?: string
}

export interface DiffModel {
  oldLines: string[]
  newLines: string[]
  diff: FileDiffMetadata
}

export function splitLines(text: string): string[] {
  const lines = text.split(/\r?\n/)
  if (lines[lines.length - 1] === '') lines.pop()
  return lines
}

export function diffModel(path: string, original: string, modified: string): DiffModel {
  return {
    oldLines: splitLines(original),
    newLines: splitLines(modified),
    diff: parseDiffFromFile({ name: path, contents: original }, { name: path, contents: modified })
  }
}

/** The new line number of an old line that is unchanged, or `null` when it was removed. */
export function newLineOfOld(diff: FileDiffMetadata, oldLine: number): number | null {
  const index = oldLine - 1
  let offset = 0
  for (const hunk of diff.hunks) {
    for (const block of hunk.hunkContent) {
      if (block.type !== 'change') continue
      if (index < block.deletionLineIndex) return oldLine + offset
      if (index < block.deletionLineIndex + block.deletions) return null
      offset = block.additionLineIndex + block.additions - (block.deletionLineIndex + block.deletions)
    }
  }
  return oldLine + offset
}

const numbers = (start: number, end: number): number[] => Array.from({ length: end - start + 1 }, (_, i) => start + i)

/** The anchor for a range picked in the diff, or `null` when the file has no such lines. */
export function anchorFromRange(model: DiffModel, range: SelectedLineRange): Anchor | null {
  let side: Side = range.endSide ?? range.side ?? 'additions'
  // A drag from one side to the other has two numberings: keep the line where it ended.
  const first = (range.side ?? side) === side ? range.start : range.end
  let start = Math.min(first, range.end)
  let end = Math.max(first, range.end)
  let kind: Anchor['kind'] = 'new'
  const inside = (lines: string[]) => Number.isInteger(start) && Number.isInteger(end) && start >= 1 && end <= lines.length
  if (!inside(side === 'deletions' ? model.oldLines : model.newLines)) return null

  if (side === 'deletions') {
    const mapped = numbers(start, end).map((n) => newLineOfOld(model.diff, n))
    const removed = mapped.filter((n) => n === null).length
    if (removed === 0) {
      // Unchanged lines picked in the old column: they are lines of the new file.
      side = 'additions'
      start = mapped[0] as number
      end = mapped[mapped.length - 1] as number
    } else {
      kind = removed === mapped.length ? 'removed' : 'old'
    }
  }

  const lines = side === 'deletions' ? model.oldLines : model.newLines
  return { side, start, end, kind, quoted: lines.slice(start - 1, end), before: lines[start - 2], after: lines[end] }
}

function occurrences(lines: string[], block: string[]): number {
  let count = 0
  for (let i = 0; i + block.length <= lines.length; i++) {
    if (block.every((line, j) => lines[i + j] === line)) count++
  }
  return count
}

/** True when the commented code is no longer at its place: the comment must not be shown under those lines. */
export function isStale(model: DiffModel, anchor: Anchor): boolean {
  const lines = anchor.side === 'deletions' ? model.oldLines : model.newLines
  const now = lines.slice(anchor.start - 1, anchor.end)
  if (now.length !== anchor.quoted.length || now.some((line, i) => line !== anchor.quoted[i])) return true
  if (anchor.side === 'deletions') {
    const removed = numbers(anchor.start, anchor.end).filter((n) => newLineOfOld(model.diff, n) === null).length
    const total = anchor.end - anchor.start + 1
    if (anchor.kind === 'removed' ? removed !== total : removed === 0) return true
  }
  // Equal lines elsewhere in the file (a lone brace): the neighbours must match too.
  if (occurrences(lines, anchor.quoted) > 1 && (lines[anchor.start - 2] !== anchor.before || lines[anchor.end] !== anchor.after)) {
    return true
  }
  return false
}

/** Whether the line is inside a hunk; other lines are folded away unless the whole file is shown. */
export function inHunk(diff: FileDiffMetadata, side: Side, line: number): boolean {
  return diff.hunks.some((h) => {
    const start = side === 'deletions' ? h.deletionStart : h.additionStart
    const count = side === 'deletions' ? h.deletionCount : h.additionCount
    return line >= start && line < start + count
  })
}

export function lineLabel(anchor: Pick<Anchor, 'start' | 'end'>): string {
  return anchor.start === anchor.end ? `${anchor.start}` : `${anchor.start}-${anchor.end}`
}
