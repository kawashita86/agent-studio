/**
 * Free terminals carry no start time, so this window remembers the shells it started itself: the first pane to show one
 * may answer the shell's queries. Any other terminal was found when attaching, and its queries are old.
 */
const unshown = new Set<string>()

export function noteSpawnedTerminal(terminalId: string): void {
  unshown.add(terminalId)
}

/** True once for a terminal this window started. */
export function takeSpawnedTerminal(terminalId: string): boolean {
  return unshown.delete(terminalId)
}
