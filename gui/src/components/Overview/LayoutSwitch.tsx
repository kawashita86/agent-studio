import { forwardRef } from 'react'
import { OVERVIEW_LAYOUTS, type OverviewLayout } from './layout'
import styles from './LayoutSwitch.module.css'

interface LayoutSwitchProps {
  layout: OverviewLayout
  onChange: (layout: OverviewLayout) => void
  /** Shown after the layout name in the tooltip, for example `⌘⇧O`. */
  shortcut?: string
  /** Bump to make the switch pulse (0 = never pulsed). */
  pulse?: number
}

/** Rows (Inbox), split (Cockpit) and columns (Board) as 16px shapes. */
export function LayoutIcon({ layout }: { layout: OverviewLayout }) {
  const common = { width: 16, height: 16, viewBox: '0 0 16 16', fill: 'currentColor', 'aria-hidden': true as const }
  if (layout === 'inbox')
    return (
      <svg {...common}>
        <rect x="2" y="2.5" width="12" height="3" rx="1" />
        <rect x="2" y="6.5" width="12" height="3" rx="1" />
        <rect x="2" y="10.5" width="12" height="3" rx="1" />
      </svg>
    )
  if (layout === 'cockpit')
    return (
      <svg {...common}>
        <rect x="2" y="2.5" width="7.5" height="11" rx="1" />
        <rect x="10.5" y="2.5" width="3.5" height="5" rx="1" />
        <rect x="10.5" y="8.5" width="3.5" height="5" rx="1" />
      </svg>
    )
  return (
    <svg {...common}>
      <rect x="2" y="2.5" width="2.6" height="11" rx="0.8" />
      <rect x="5.7" y="2.5" width="2.6" height="11" rx="0.8" />
      <rect x="9.4" y="2.5" width="2.6" height="11" rx="0.8" />
      <rect x="13" y="2.5" width="1.2" height="11" rx="0.6" />
    </svg>
  )
}

/** Three icon buttons in the Overview header; the pressed one is the active layout. */
export const LayoutSwitch = forwardRef<HTMLDivElement, LayoutSwitchProps>(function LayoutSwitch(
  { layout, onChange, shortcut, pulse = 0 },
  ref
) {
  return (
    // A new key replays the pulse animation each time it is bumped.
    <div
      key={pulse}
      ref={ref}
      className={`${styles.switch} ${pulse > 0 ? styles.pulse : ''}`}
      role="group"
      aria-label="Overview layout"
    >
      {OVERVIEW_LAYOUTS.map((l) => (
        <button
          key={l.id}
          type="button"
          className={`${styles.button} ${layout === l.id ? styles.active : ''}`}
          aria-pressed={layout === l.id}
          aria-label={`${l.label} layout`}
          title={shortcut ? `${l.label} layout · ${shortcut}` : `${l.label} layout`}
          onClick={() => onChange(l.id)}
        >
          <LayoutIcon layout={l.id} />
        </button>
      ))}
    </div>
  )
})
