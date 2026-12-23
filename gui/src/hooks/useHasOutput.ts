import { useSyncExternalStore } from 'react'
import type { TerminalOutput } from '@/lib/terminalOutput'

/** Whether a terminal holds any text. Re-renders when that changes, not for every chunk. */
export function useHasOutput(output: TerminalOutput): boolean {
  return useSyncExternalStore(output.subscribe, () => !output.isEmpty)
}
