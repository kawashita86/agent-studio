import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { toError, type DaemonStatus, type ProtoEvent } from './protocol'
import type { RawTransport, ShellBridge } from './transport'

/** True inside a Tauri webview (the runtime injects `__TAURI_INTERNALS__`). */
export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

function subscribe<T>(name: string, cb: (payload: T) => void): () => void {
  let unlisten: (() => void) | null = null
  let cancelled = false
  void listen<T>(name, (event) => cb(event.payload)).then((fn) => {
    if (cancelled) fn()
    else unlisten = fn
  })
  return () => {
    cancelled = true
    unlisten?.()
  }
}

/** One item of a `next_events` batch (Rust `Outbound`). */
type Pushed = { event: ProtoEvent } | { status: DaemonStatus }

const RETRY_MIN_MS = 100
const RETRY_MAX_MS = 5000

// One pull loop per page load, whatever the number of transports and subscribers: a second loop would take over the queue.
const eventListeners = new Set<(e: ProtoEvent) => void>()
const statusListeners = new Set<(s: DaemonStatus) => void>()
let pulling = false

function notify<T>(listeners: Set<(value: T) => void>, value: T): void {
  for (const cb of [...listeners]) {
    try {
      cb(value)
    } catch (err) {
      console.error('[bridge] a daemon event listener failed', err)
    }
  }
}

/**
 * Daemon events and status changes are pulled, not pushed with `emit`: Tauri delivers an emit by evaluating a script that
 * holds the payload, and WebKitGTK keeps those scripts (memory grows with the terminal output). See `as_gui::event_queue`.
 */
async function pullEvents(): Promise<never> {
  const session = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`
  let delay = RETRY_MIN_MS
  for (;;) {
    try {
      const batch = await invoke<Pushed[]>('next_events', { session })
      for (const item of batch) {
        if ('event' in item) notify(eventListeners, item.event)
        else notify(statusListeners, item.status)
      }
      delay = RETRY_MIN_MS
    } catch (err) {
      console.warn('[bridge] reading daemon events failed', err)
      await new Promise((resolve) => setTimeout(resolve, delay))
      delay = Math.min(delay * 2, RETRY_MAX_MS)
    }
  }
}

/** Register before the loop starts: the first batch must find the listener. */
function follow<T>(listeners: Set<(value: T) => void>, cb: (value: T) => void): () => void {
  listeners.add(cb)
  if (!pulling) {
    pulling = true
    void pullEvents()
  }
  return () => {
    listeners.delete(cb)
  }
}

/** The Tauri commands of the shell besides `daemon_request` (see `crates/as-gui/src/shell.rs`). */
export const SHELL_COMMANDS = ['log_event', 'open_in', 'list_open_targets', 'quit_app'] as const

function createShell(): ShellBridge {
  return {
    supports: (command) => (SHELL_COMMANDS as readonly string[]).includes(command),
    async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
      try {
        return await invoke<T>(command, args)
      } catch (err) {
        throw toError(err)
      }
    },
    on: (event, callback) => subscribe<unknown>(event, callback)
  }
}

/**
 * Transport backed by the Rust shell (`crates/as-gui`).
 * - `{ kind: 'app_info' }` -> `app_info` command (no daemon needed).
 * - anything else -> `daemon_request` (JSON of `as_proto::Request` in, JSON of the `Response` out; errors reject with the daemon's message).
 * - `next_events` (a long poll, see `pullEvents`) carries `as_proto::Event` JSON and `{ connected, error? }` status changes in order;
 *   `daemon_status` answers the initial state.
 */
export function createTauriTransport(): RawTransport {
  return {
    shell: createShell(),
    async request(req) {
      try {
        if (typeof req === 'object' && req !== null && (req as { kind?: unknown }).kind === 'app_info') {
          return await invoke('app_info')
        }
        return await invoke('daemon_request', { request: req })
      } catch (err) {
        throw toError(err)
      }
    },
    onEvent: (cb) => follow(eventListeners, cb),
    onStatus: (cb) => follow(statusListeners, cb),
    async status() {
      try {
        return await invoke<DaemonStatus>('daemon_status')
      } catch (err) {
        return { connected: false, error: toError(err).message }
      }
    }
  }
}
