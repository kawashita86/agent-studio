// Agent Studio status reporter for OpenCode 2.x (same status file as the 1.x `opencode.js`). Loaded
// as a plugin folder through OPENCODE_CONFIG_CONTENT. Nothing here may disturb OpenCode.
import fs from "node:fs"

// OpenCode runs setup once per project and may load the module again: one shared state, one loop.
const G = (globalThis.__agentStudioStatus ??= {
  sessions: new Map(), // sessionID -> {type: busy|retry, ...}
  pending: new Map(), // request/form id -> {sessionID, reason, text}
  contexts: [],
  owner: undefined, // the running event loop
  limit: undefined, // why the last execution failed
  turns: 0,
  active: false,
  last: "",
})
if (process.env.AGENT_STUDIO_OPENCODE_STATUS_FILE) {
  G.file = process.env.AGENT_STUDIO_OPENCODE_STATUS_FILE
  G.token = process.env.AGENT_STUDIO_OPENCODE_STATUS_TOKEN
}
// An `opencode` run by this agent must not report into our file.
delete process.env.AGENT_STUDIO_OPENCODE_STATUS_FILE
delete process.env.AGENT_STUDIO_OPENCODE_STATUS_TOKEN

const cut = (s) => String(s).slice(0, 1000)

function permissionText(p) {
  const resources = Array.isArray(p.resources) ? p.resources.join(", ") : ""
  if (!resources) return cut(p.message || p.action)
  return cut((p.action === "shell" || p.action === "bash" ? "Run" : p.action) + ": " + resources)
}

function aggregate() {
  const asked = [...G.pending.values()].pop()
  if (asked) return { state: "needs-you", reason: asked.reason, text: asked.text }
  const all = [...G.sessions.values()]
  if (all.some((s) => s.type === "busy")) return { state: "working" }
  const retry = all.find((s) => s.type === "retry")
  if (retry) return { state: "retry", retry: { message: retry.message, type: retry.kind, next: retry.next } }
  return { state: "idle", limit: G.limit }
}

function write() {
  const now = aggregate()
  if (now.state !== "idle") G.active = true
  else if (G.active) {
    G.active = false
    G.turns += 1
  }
  const body = JSON.stringify({ ...now, turns: G.turns, pid: process.pid, token: G.token })
  if (body === G.last) return
  const tmp = G.file + "." + process.pid + ".tmp"
  fs.writeFileSync(tmp, body)
  try {
    fs.renameSync(tmp, G.file)
  } catch {
    // Windows refuses to replace a file that is being read.
    fs.writeFileSync(G.file, body)
    fs.rmSync(tmp, { force: true })
  }
  G.last = body
}

function end(sessionID) {
  G.sessions.delete(sessionID)
  // A finished execution cannot be waiting for an answer.
  for (const [id, p] of G.pending) if (p.sessionID === sessionID) G.pending.delete(id)
}

function handle(event) {
  const d = event.data || {}
  switch (event.type) {
    case "session.execution.started":
      G.limit = undefined
      G.sessions.set(d.sessionID, { type: "busy" })
      break
    case "session.step.started":
      G.sessions.set(d.sessionID, { type: "busy" })
      break
    case "session.step.ended":
      // Late ones must not revive a finished execution.
      if (!G.sessions.has(d.sessionID)) return
      G.sessions.set(d.sessionID, { type: "busy" })
      break
    case "session.retry.scheduled":
      G.sessions.set(d.sessionID, {
        type: "retry",
        message: cut((d.error && d.error.message) || ""),
        kind: d.error && d.error.type,
        next: d.at,
      })
      break
    case "session.execution.failed": {
      const e = d.error || {}
      const wait = e.retryAfterMs
      const at = new Date(event.created ?? Date.now()).getTime()
      G.limit = {
        message: cut(e.message || ""),
        type: e.type,
        next: typeof wait === "number" ? at + wait : undefined,
      }
      end(d.sessionID)
      break
    }
    case "session.execution.succeeded":
    case "session.execution.interrupted":
    case "session.deleted":
      end(d.sessionID)
      break
    case "permission.asked":
      G.pending.set(d.id, { sessionID: d.sessionID, reason: "permission", text: permissionText(d) })
      break
    case "form.created": {
      const form = d.form || {}
      const field = (Array.isArray(form.fields) && form.fields[0]) || {}
      G.pending.set(form.id, {
        sessionID: form.sessionID,
        reason: form.metadata && form.metadata.kind === "question" ? "question" : "other",
        text: cut(field.description || field.title || form.title || ""),
      })
      break
    }
    case "permission.replied":
      G.pending.delete(d.requestID)
      break
    case "form.replied":
    case "form.cancelled":
      G.pending.delete(d.id)
      break
    default:
      return
  }
  write()
}

async function run(ctx) {
  const me = { ctx }
  G.owner = me
  try {
    for await (const event of ctx.event.subscribe()) {
      if (G.owner !== me) break
      try {
        handle(event)
      } catch {
        // never disturb OpenCode
      }
    }
  } catch {
    // never disturb OpenCode
  } finally {
    // The stream ended under us: let another project's context take over.
    if (G.owner === me) release(ctx)
  }
}

// Events are server-wide, so one loop is enough for every context.
function start() {
  if (!G.owner && G.contexts.length) void run(G.contexts[0])
}

function release(ctx) {
  G.contexts = G.contexts.filter((c) => c !== ctx)
  if (G.owner && G.owner.ctx === ctx) G.owner = undefined
  start()
}

export default {
  id: "agent-studio-status",
  // Must not block: the loop is not awaited.
  setup: async (ctx) => {
    if (!G.file) return
    G.contexts.push(ctx)
    start()
    return () => release(ctx)
  },
}
