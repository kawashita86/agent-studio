/**
 * The text of one terminal, kept outside React state so that output re-renders nothing by itself. Bounded: the oldest
 * text is dropped once more than `cap` characters are held (the daemon caps its own buffer the same way).
 *
 * Positions are absolute within an epoch: `start` characters were dropped so far, `end` were ever appended. A reader
 * remembers (epoch, position); `replace` and `clear` start a new epoch, after which it must reset and replay.
 *
 * Output also holds queries of the program (cursor position, colours, ...) that a terminal answers as it parses them. Up to
 * `answeredTo` they have been answered already: a replay must not send those replies to the program again.
 */

export const TERMINAL_OUTPUT_CAP = 2_000_000
/** Size of one stored entry: small chunks are coalesced up to it, bigger ones split, and trimming drops one at a time. */
export const TERMINAL_OUTPUT_ENTRY = 64 * 1024
/** How far into the oldest entry we look for a line feed to start a replay at. */
const LINE_SEARCH = 4096

export interface TerminalRead {
  /** The text the reader has not seen; everything held when `reset`. */
  text: string
  position: number
  epoch: number
  /** The reader must empty its terminal first: the content was replaced, or it fell behind the trim. */
  reset: boolean
}

const isHighSurrogate = (code: number) => code >= 0xd800 && code <= 0xdbff
const isLowSurrogate = (code: number) => code >= 0xdc00 && code <= 0xdfff

export class TerminalOutput {
  private chunks: string[] = []
  private dropped = 0
  private appended = 0
  private generation = 0
  private answered = 0
  private readonly listeners = new Set<() => void>()

  constructor(
    private readonly cap = TERMINAL_OUTPUT_CAP,
    private readonly entrySize = Math.min(TERMINAL_OUTPUT_ENTRY, Math.max(2, Math.floor(cap / 4)))
  ) {}

  get start(): number {
    return this.dropped
  }

  get end(): number {
    return this.appended
  }

  get epoch(): number {
    return this.generation
  }

  /** Position (current epoch) up to which queries count as answered; 0 when none does. */
  get answeredTo(): number {
    return this.answered
  }

  /** The caller answers the queries up to `position` itself (claimed when the text is handed to its terminal). */
  claimAnswers(position: number): void {
    this.answered = Math.max(this.answered, position)
  }

  /** Everything held is old: nobody should answer it. */
  markAnswered(): void {
    this.claimAnswers(this.appended)
  }

  get isEmpty(): boolean {
    return this.appended === this.dropped
  }

  get entryCount(): number {
    return this.chunks.length
  }

  text(): string {
    return this.chunks.join('')
  }

  append(text: string, answered = false): void {
    if (!text) return
    this.push(text)
    // Before the listeners read it.
    if (answered) this.markAnswered()
    this.notify()
  }

  readFrom(position: number, epoch: number): TerminalRead {
    const reset = epoch !== this.generation || position < this.dropped
    const wanted = this.appended - (reset ? this.dropped : position)
    // Walk back from the newest entry: the usual read is a short tail, and must not flatten the whole output.
    let first = this.chunks.length
    let have = 0
    while (have < wanted && first > 0) have += this.chunks[--first].length
    const joined = this.chunks.slice(first).join('')
    return { text: joined.slice(have - wanted), position: this.appended, epoch: this.generation, reset }
  }

  /** Swap the whole content (new epoch), unless what would be held is what is held already. */
  replace(text: string, answered = false): void {
    const next = new TerminalOutput(this.cap, this.entrySize)
    next.push(text)
    if (next.text() === this.text()) {
      if (answered) this.markAnswered()
      return
    }
    this.chunks = next.chunks
    this.dropped = next.dropped
    this.appended = next.appended
    this.generation += 1
    // The same terminal read again: what was answered before stays answered.
    this.answered = answered || this.answered > 0 ? next.appended : 0
    this.notify()
  }

  /** Make the content `text`, without a reset when it only adds to what is held. */
  extendOrReplace(text: string, answered = false): void {
    const current = this.text()
    if (answered) this.markAnswered()
    if (text.startsWith(current)) this.append(text.slice(current.length), answered)
    else this.replace(text, answered)
  }

  clear(): void {
    // A new process: its queries are unanswered.
    this.answered = 0
    if (this.isEmpty) return
    this.chunks = []
    this.dropped = 0
    this.appended = 0
    this.generation += 1
    this.notify()
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  private notify(): void {
    for (const listener of [...this.listeners]) listener()
  }

  private push(text: string): void {
    this.appended += text.length
    let offset = 0
    while (offset < text.length) {
      const last = this.chunks.length - 1
      const room = last >= 0 ? this.entrySize - this.chunks[last].length : 0
      let size = Math.min(room > 0 ? room : this.entrySize, text.length - offset)
      // Never cut a surrogate pair in two.
      if (offset + size < text.length && isHighSurrogate(text.charCodeAt(offset + size - 1))) size -= 1
      if (size <= 0) {
        // Only the pair's first half fits in the last entry: start a new one.
        this.chunks.push(text.slice(offset, offset + 2))
        offset += 2
        continue
      }
      const piece = text.slice(offset, offset + size)
      if (room > 0) this.chunks[last] += piece
      else this.chunks.push(piece)
      offset += size
    }
    this.trim()
  }

  private trim(): void {
    let removed = ''
    while (this.appended - this.dropped > this.cap && this.chunks.length > 0) {
      removed = this.chunks.shift() as string
      this.dropped += removed.length
    }
    if (!removed || this.chunks.length === 0 || removed.endsWith('\n')) return
    // Start a replay on a fresh line, so it does not begin in the middle of an escape sequence.
    const head = this.chunks[0]
    const feed = head.slice(0, LINE_SEARCH).indexOf('\n')
    const cut = feed >= 0 ? feed + 1 : isLowSurrogate(head.charCodeAt(0)) ? 1 : 0
    if (cut === 0) return
    if (cut === head.length) this.chunks.shift()
    else this.chunks[0] = head.slice(cut)
    this.dropped += cut
  }
}

/** For "no agent": never written to. */
export const EMPTY_TERMINAL_OUTPUT = new TerminalOutput()

/** Below this an overlap between a snapshot and the live text is taken for chance. */
const MIN_OVERLAP = 64

/** Length of the longest suffix of `head` that `tail` starts with, or 0 when shorter than `MIN_OVERLAP`. */
function overlap(head: string, tail: string): number {
  if (tail.length < MIN_OVERLAP) return 0
  const probe = tail.slice(0, MIN_OVERLAP)
  for (let at = head.indexOf(probe); at >= 0; at = head.indexOf(probe, at + 1)) {
    if (tail.startsWith(head.slice(at))) return head.length - at
  }
  return 0
}

/**
 * The daemon's snapshot and the live text of the same terminal as one text, or null when they do not visibly belong
 * together. Either side may have lost its beginning to the cap.
 */
export function joinOutput(live: string, snapshot: string): string | null {
  if (!live) return snapshot
  if (!snapshot) return live
  if (snapshot.endsWith(live) || snapshot.startsWith(live)) return snapshot
  if (live.endsWith(snapshot) || live.startsWith(snapshot)) return live
  if (live.length >= MIN_OVERLAP && snapshot.includes(live)) return snapshot
  if (snapshot.length >= MIN_OVERLAP && live.includes(snapshot)) return live
  const newer = overlap(snapshot, live)
  if (newer > 0) return snapshot + live.slice(newer)
  const older = overlap(live, snapshot)
  if (older > 0) return live + snapshot.slice(older)
  return null
}
