import styles from './NewAgentDialog.module.css'
import type { WorktreeOptionsState } from './useWorktreeOptions'

export function WorktreeOptions({ options }: { options: WorktreeOptionsState }) {
  const { info, branches, base, setBase, command, setCommand } = options
  if (!info) return null
  return (
    <>
      <div className={styles.field}>
        <label className={styles.label} htmlFor="new-agent-worktree-base">Base branch</label>
        <select
          id="new-agent-worktree-base"
          className={styles.select}
          value={base}
          onChange={(e) => setBase(e.target.value)}
        >
          <option value="">{info.branch ? `Current branch (${info.branch})` : 'Current branch'}</option>
          {branches.map((b) => (
            <option key={`${b.isRemote}:${b.name}`} value={b.name}>{b.name}</option>
          ))}
        </select>
      </div>
      <div className={styles.field}>
        <label className={styles.label} htmlFor="new-agent-worktree-setup">Setup command</label>
        <input
          id="new-agent-worktree-setup"
          className={styles.input}
          type="text"
          value={command}
          onChange={(e) => setCommand(e.target.value)}
          placeholder="Optional, for example: npm ci"
          spellCheck={false}
          autoComplete="off"
        />
        <span className={styles.hint}>
          Runs in the new worktree before the agent starts. Remembered for this project.
        </span>
        <span className={styles.hint}>
          Ignored files listed in .worktreeinclude are copied; AGENT_STUDIO_PORT is the first of 10 ports kept for this agent.
        </span>
      </div>
    </>
  )
}
