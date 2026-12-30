// A background service older than the app ignores the `sandbox` field: say so instead of letting the user believe the new
// agent is sandboxed.
import { useCallback, useState } from 'react'
import type { AgentState, CreateAgentPayload } from '@shared/types'
import { ConfirmDialog } from '../shared/ConfirmDialog'

export function useSandboxCheck(createAgent: (payload: CreateAgentPayload) => Promise<AgentState>) {
  const [ignored, setIgnored] = useState(false)

  const create = useCallback(
    async (payload: CreateAgentPayload) => {
      const agent = await createAgent(payload)
      if (payload.sandbox && !agent.sandbox) setIgnored(true)
      return agent
    },
    [createAgent]
  )

  const close = useCallback(() => setIgnored(false), [])
  const dialog = ignored ? (
    <ConfirmDialog title="The sandbox is not on" confirmLabel="OK" cancelLabel={null} onConfirm={close} onCancel={close}>
      The background service is older than the app and does not know the sandbox, so the new agent runs in Ask mode. Quit the
      app, stopping all agents, and open it again to update the service.
    </ConfirmDialog>
  ) : null

  return { create, dialog }
}
