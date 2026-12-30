import type { ProviderId } from '@shared/types'
import styles from './NewAgentDialog.module.css'

export type Permissions = 'ask' | 'sandbox' | 'yolo'

const LABELS: Record<Permissions, string> = { ask: 'Ask', sandbox: 'Sandbox', yolo: 'YOLO' }

/** What the daemon can give: only Claude has a sandbox, and not on native Windows. */
export function permissionChoices(provider: ProviderId, windows: boolean): Permissions[] {
  return provider === 'claude' && !windows ? ['ask', 'sandbox', 'yolo'] : ['ask', 'yolo']
}

function hint(provider: ProviderId, choice: Permissions, windows: boolean): string {
  if (provider === 'codex') {
    return choice === 'yolo'
      ? "YOLO keeps Codex's own sandbox: it writes in the project, has no network and asks for the rest."
      : 'Codex already works in its own sandbox in a trusted git folder and asks for the rest.'
  }
  if (provider === 'opencode') {
    return choice === 'yolo'
      ? 'YOLO changes nothing for OpenCode: it follows its own permission settings.'
      : 'OpenCode follows its own permission settings.'
  }
  if (choice === 'sandbox') {
    return 'Edits in the project and sandboxed commands run without asking. Other commands and new websites still ask. File tools, hooks and MCP servers are not sandboxed.'
  }
  const text = choice === 'yolo' ? 'Skip all permission prompts.' : 'Claude asks for permission as your Claude settings say.'
  return windows ? `${text} Claude has no sandbox on Windows.` : text
}

interface PermissionsFieldProps {
  provider: ProviderId
  windows: boolean
  value: Permissions
  onChange: (value: Permissions) => void
}

export function PermissionsField({ provider, windows, value, onChange }: PermissionsFieldProps) {
  return (
    <div className={styles.field}>
      <span className={styles.label}>Permissions</span>
      <div className={styles.segmented} role="group" aria-label="Permissions">
        {permissionChoices(provider, windows).map((choice) => (
          <button
            key={choice}
            type="button"
            aria-pressed={value === choice}
            className={`${styles.segment} ${value === choice ? styles.active : ''} ${value === choice && choice === 'yolo' ? styles.yoloText : ''}`}
            onClick={() => onChange(choice)}
          >
            {LABELS[choice]}
          </button>
        ))}
      </div>
      <span className={styles.hint}>{hint(provider, value, windows)}</span>
    </div>
  )
}
