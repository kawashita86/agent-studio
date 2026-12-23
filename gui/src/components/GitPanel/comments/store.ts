// Draft comments per agent, in memory only: they survive switching tab, file or agent, not a restart of the app.
import { useSyncExternalStore } from 'react'
import { isStale, type Anchor, type DiffModel } from './model'

export interface DiffComment extends Anchor {
  id: string
  file: string
  text: string
  stale: boolean
}

/** A text box that is open: a new comment, or (`editing`) a change to a saved one. At most one new one per file. */
export interface Draft extends Anchor {
  file: string
  text: string
  stale: boolean
  editing?: string
  /** The box takes the focus once, when it was just opened. */
  focus: boolean
}

export interface AgentReview {
  comments: DiffComment[]
  drafts: Draft[]
}

const EMPTY: AgentReview = { comments: [], drafts: [] }
const reviews = new Map<string, AgentReview>()
const listeners = new Set<() => void>()
let lastId = 0

export function getReview(agentId: string): AgentReview {
  return reviews.get(agentId) ?? EMPTY
}

function update(agentId: string, change: (review: AgentReview) => AgentReview): void {
  const before = getReview(agentId)
  const after = change(before)
  if (after === before) return
  reviews.set(agentId, after)
  for (const listener of listeners) listener()
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

export function useReview(agentId: string): AgentReview {
  return useSyncExternalStore(subscribe, () => getReview(agentId))
}

export const draftKey = (draft: Pick<Draft, 'file' | 'editing'>): string => draft.editing ?? `new:${draft.file}`

/** Opens a box for a new comment. A box already open for the file moves there and keeps its text. */
export function openDraft(agentId: string, file: string, anchor: Anchor): void {
  update(agentId, (r) => {
    const open = r.drafts.find((d) => !d.editing && d.file === file)
    const draft: Draft = { ...anchor, file, text: open?.text ?? '', stale: false, focus: true }
    return { ...r, drafts: [...r.drafts.filter((d) => d !== open), draft] }
  })
}

export function editComment(agentId: string, id: string): void {
  update(agentId, (r) => {
    const comment = r.comments.find((c) => c.id === id)
    if (!comment || r.drafts.some((d) => d.editing === id)) return r
    const { id: editing, ...rest } = comment
    return { ...r, drafts: [...r.drafts, { ...rest, editing, focus: true }] }
  })
}

function changeDraft(agentId: string, key: string, change: (draft: Draft) => Draft): void {
  update(agentId, (r) => ({ ...r, drafts: r.drafts.map((d) => (draftKey(d) === key ? change(d) : d)) }))
}

export const setDraftText = (agentId: string, key: string, text: string): void =>
  changeDraft(agentId, key, (d) => ({ ...d, text }))

export const draftFocused = (agentId: string, key: string): void => changeDraft(agentId, key, (d) => ({ ...d, focus: false }))

export function cancelDraft(agentId: string, key: string): void {
  update(agentId, (r) => ({ ...r, drafts: r.drafts.filter((d) => draftKey(d) !== key) }))
}

export function saveDraft(agentId: string, key: string): void {
  update(agentId, (r) => {
    const draft = r.drafts.find((d) => draftKey(d) === key)
    const text = draft?.text.trim()
    if (!draft || !text) return r
    const { editing, ...rest }: Partial<Draft> & Omit<Draft, 'focus'> = draft
    delete rest.focus
    const comments = editing
      ? r.comments.map((c) => (c.id === editing ? { ...c, text } : c))
      : [...r.comments, { ...rest, text, id: `comment-${++lastId}` }]
    return { comments, drafts: r.drafts.filter((d) => d !== draft) }
  })
}

export function removeComment(agentId: string, id: string): void {
  update(agentId, (r) => ({
    comments: r.comments.filter((c) => c.id !== id),
    drafts: r.drafts.filter((d) => d.editing !== id)
  }))
}

export function discardReview(agentId: string): void {
  update(agentId, () => EMPTY)
}

/** After a successful send: only what was sent goes; a comment added or edited meanwhile stays. */
export function removeSent(agentId: string, sent: DiffComment[]): void {
  update(agentId, (r) => {
    const comments = r.comments.filter((c) => !sent.some((s) => s.id === c.id && s.text === c.text))
    return { comments, drafts: r.drafts.filter((d) => !d.editing || comments.some((c) => c.id === d.editing)) }
  })
}

/** Marks what no longer matches the file as loaded now. Returns how many saved comments became stale just now. */
export function recheck(agentId: string, file: string, model: DiffModel): number {
  let newlyStale = 0
  update(agentId, (r) => {
    let changed = false
    const check = <T extends Anchor & { file: string; stale: boolean }>(item: T, count: boolean): T => {
      if (item.file !== file) return item
      const stale = isStale(model, item)
      if (stale === item.stale) return item
      changed = true
      if (stale && count) newlyStale++
      return { ...item, stale }
    }
    const comments = r.comments.map((c) => check(c, true))
    const drafts = r.drafts.map((d) => check(d, false))
    return changed ? { comments, drafts } : r
  })
  return newlyStale
}

export function resetReviews(): void {
  reviews.clear()
  for (const listener of listeners) listener()
}
