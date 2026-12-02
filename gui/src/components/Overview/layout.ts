import { useCallback, useEffect, useState } from 'react'
import type { OverviewLayout } from '@shared/types'

export type { OverviewLayout }

export const OVERVIEW_LAYOUTS: { id: OverviewLayout; label: string; description: string }[] = [
  { id: 'inbox', label: 'Inbox', description: 'One column, what needs you first' },
  { id: 'cockpit', label: 'Cockpit', description: 'Work on the left, a glance rail on the right' },
  { id: 'board', label: 'Board', description: 'One lane per state' }
]

/** Cockpit needs this much width (px) for its rail; narrower renders Inbox. */
export const COCKPIT_MIN_WIDTH = 1100
/** Board needs this much width (px) for its lanes; narrower renders Inbox. */
export const BOARD_MIN_WIDTH = 820
/** Board lanes scroll sideways below this width (px). */
export const BOARD_SCROLL_WIDTH = 1200

/** Any stored or received value that is not a known layout is `inbox`. */
export function normalizeLayout(value: unknown): OverviewLayout {
  return value === 'cockpit' || value === 'board' ? value : 'inbox'
}

export function layoutLabel(layout: OverviewLayout): string {
  return OVERVIEW_LAYOUTS.find((l) => l.id === layout)?.label ?? 'Inbox'
}

/** inbox -> cockpit -> board -> inbox. */
export function nextLayout(layout: OverviewLayout): OverviewLayout {
  const at = OVERVIEW_LAYOUTS.findIndex((l) => l.id === layout)
  return OVERVIEW_LAYOUTS[(at + 1) % OVERVIEW_LAYOUTS.length].id
}

/**
 * The layout to render for the measured width of the Overview. The saved choice is not touched.
 * `width` is `null` while unmeasured (no fallback then).
 */
export function effectiveLayout(layout: OverviewLayout, width: number | null): OverviewLayout {
  if (width === null) return layout
  if (layout === 'cockpit' && width < COCKPIT_MIN_WIDTH) return 'inbox'
  if (layout === 'board' && width < BOARD_MIN_WIDTH) return 'inbox'
  return layout
}

/** `Ctrl+Shift+O`, or `⌘⇧O` on macOS, from the tokens of `formatKeybinding`. */
export function shortcutTitle(tokens: string[], isMac: boolean): string {
  if (!isMac) return tokens.join('+')
  return tokens.map((t) => (t === 'Shift' ? '⇧' : t)).join('')
}

const HINT_KEY = 'agentStudio.overview.layoutHintDismissed'

function readDismissed(): boolean {
  try {
    return localStorage.getItem(HINT_KEY) === '1'
  } catch {
    return false
  }
}

function writeDismissed(): void {
  try {
    localStorage.setItem(HINT_KEY, '1')
  } catch {
    /* storage unavailable */
  }
}

/**
 * The one-time "New: Cockpit and Board layouts" hint. Shown while the layout is Inbox and the hint was
 * not dismissed; choosing another layout counts as having seen it.
 */
export function useLayoutHint(layout: OverviewLayout): { visible: boolean; dismiss: () => void } {
  const [dismissed, setDismissed] = useState(readDismissed)
  const dismiss = useCallback(() => {
    writeDismissed()
    setDismissed(true)
  }, [])
  useEffect(() => {
    if (layout !== 'inbox' && !dismissed) dismiss()
  }, [layout, dismissed, dismiss])
  return { visible: !dismissed && layout === 'inbox', dismiss }
}

/** Width of an element in px, `null` until measured. Without ResizeObserver it stays `null`. */
export function useElementWidth(element: HTMLElement | null): number | null {
  const [width, setWidth] = useState<number | null>(null)
  useEffect(() => {
    if (!element) return undefined
    const measured = element.getBoundingClientRect().width
    if (measured > 0) setWidth(measured)
    if (typeof ResizeObserver === 'undefined') return undefined
    const observer = new ResizeObserver((entries) => {
      const w = entries[entries.length - 1]?.contentRect.width
      if (w !== undefined && w > 0) setWidth(w)
    })
    observer.observe(element)
    return () => observer.disconnect()
  }, [element])
  return width
}
