// Agent Studio status reporter for OpenCode. Loaded through OPENCODE_CONFIG_CONTENT; it writes one
// small JSON file per agent. Nothing here may disturb OpenCode: everything is wrapped.
import fs from "node:fs"

const FILE = process.env.AGENT_STUDIO_OPENCODE_STATUS_FILE
const TOKEN = process.env.AGENT_STUDIO_OPENCODE_STATUS_TOKEN
// An `opencode` run by this agent must not report into our file.
delete process.env.AGENT_STUDIO_OPENCODE_STATUS_FILE
delete process.env.AGENT_STUDIO_OPENCODE_STATUS_TOKEN

const sessions = new Map() // sessionID -> session.status payload ({type: busy|retry, ...})
const pending = new Map() // request id -> {sessionID, reason, text}
let turns = 0
let active = false
let last = ""

const cut = (s) => String(s).slice(0, 1000)

function permissionText(p) {
  const command = p.metadata && p.metadata.command
  if (typeof command === "string" && command) return cut("Run: " + command)
  const patterns = Array.isArray(p.patterns) ? p.patterns.join(", ") : ""
  return cut(patterns ? p.permission + ": " + patterns : String(p.permission))
}

function aggregate() {
  const asked = [...pending.values()].pop()
  if (asked) return { state: "needs-you", reason: asked.reason, text: asked.text }
  const all = [...sessions.values()]
  if (all.some((s) => s.type === "busy")) return { state: "working" }
  const retry = all.find((s) => s.type === "retry")
  if (retry) return { state: "retry", retry: { message: cut(retry.message || ""), next: retry.next } }
  return { state: "idle" }
}

function write() {
  const now = aggregate()
  if (now.state !== "idle") active = true
  else if (active) {
    active = false
    turns += 1
  }
  const body = JSON.stringify({ ...now, turns, pid: process.pid, token: TOKEN })
  if (body === last) return
  const tmp = FILE + "." + process.pid + ".tmp"
  fs.writeFileSync(tmp, body)
  try {
    fs.renameSync(tmp, FILE)
  } catch {
    // Windows refuses to replace a file that is being read.
    fs.writeFileSync(FILE, body)
    fs.rmSync(tmp, { force: true })
  }
  last = body
}

function drop(sessionID) {
  for (const [id, p] of pending) if (p.sessionID === sessionID) pending.delete(id)
}

function handle(event) {
  const p = event.properties || {}
  switch (event.type) {
    case "session.status":
      if (p.status && (p.status.type === "busy" || p.status.type === "retry")) sessions.set(p.sessionID, p.status)
      else {
        sessions.delete(p.sessionID)
        // An idle session cannot be waiting for an answer. A new "busy" proves nothing: keep those.
        drop(p.sessionID)
      }
      break
    case "session.idle":
      sessions.delete(p.sessionID)
      drop(p.sessionID)
      break
    case "session.deleted": {
      const id = p.sessionID || (p.info && p.info.id)
      sessions.delete(id)
      drop(id)
      break
    }
    case "permission.asked":
      pending.set(p.id, { sessionID: p.sessionID, reason: "permission", text: permissionText(p) })
      break
    case "question.asked": {
      const q = Array.isArray(p.questions) && p.questions[0]
      pending.set(p.id, { sessionID: p.sessionID, reason: "question", text: cut((q && (q.question || q.header)) || "") })
      break
    }
    case "permission.replied":
    case "question.replied":
    case "question.rejected":
      pending.delete(p.requestID)
      break
    default:
      return
  }
  write()
}

export const AgentStudioStatus = async () => ({
  event: async ({ event }) => {
    try {
      if (FILE) handle(event)
    } catch {
      // never disturb OpenCode
    }
  },
})
