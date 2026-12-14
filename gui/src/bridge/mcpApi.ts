// MCP manager (an Agent Studio extension, not in Hydra's preload): the MCP servers of Claude Code, Codex and OpenCode, read from their
// config files by the daemon, checked live, and changed with backups. Every method is one daemon request; errors reject with the
// daemon's message (the MCP view shows it).
import type {
  McpApplied,
  McpDraft,
  McpHealth,
  McpHealthReport,
  McpInventory,
  McpLoginResult,
  McpOp,
  McpPlan
} from './generated'
import type { BridgeContext, MethodGroup } from './context'

export const MCP_METHODS = [
  'mcpInventory',
  'mcpCheckHealth',
  'mcpTestServer',
  'mcpParseSnippet',
  'mcpPlan',
  'mcpApply',
  'mcpUndo',
  'mcpLogin'
] as const

export interface McpTestRequest {
  entryId?: string
  draft?: McpDraft
  projectDir?: string
}

const dir = (projectDir?: string | null): string | null => (projectDir ? projectDir : null)

export function createMcpMethods(ctx: BridgeContext): MethodGroup {
  return {
    methods: {
      mcpInventory: ((projectDir?: string) =>
        ctx.call<McpInventory>('mcp_inventory', { project_dir: dir(projectDir) }, 'mcp_inventory')) as never,
      mcpCheckHealth: ((projectDir?: string, force?: boolean) =>
        ctx.call<McpHealthReport>('mcp_check_health', { project_dir: dir(projectDir), force: force === true }, 'mcp_health')) as never,
      mcpTestServer: ((req: McpTestRequest) =>
        ctx.call<McpHealth>(
          'mcp_test_server',
          { entry_id: req.entryId ?? null, draft: req.draft ?? null, project_dir: dir(req.projectDir) },
          'mcp_server_health'
        )) as never,
      mcpParseSnippet: ((text: string) => ctx.call<McpDraft[]>('mcp_parse_snippet', { text }, 'mcp_drafts')) as never,
      mcpPlan: ((op: McpOp) => ctx.call<McpPlan>('mcp_plan', op, 'mcp_plan')) as never,
      mcpApply: ((op: McpOp) => ctx.call<McpApplied>('mcp_apply', op, 'mcp_applied')) as never,
      mcpUndo: (async (changeId: string) => {
        await ctx.call('mcp_undo', { change_id: changeId }, 'ok')
      }) as never,
      mcpLogin: ((entryId: string, projectDir?: string) =>
        ctx.call<McpLoginResult>('mcp_login', { entry_id: entryId, project_dir: dir(projectDir) }, 'mcp_login')) as never
    }
  }
}
