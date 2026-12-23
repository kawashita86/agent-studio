import { beforeEach, describe, expect, it } from 'vitest'
import { anchorFromRange, diffModel } from './model'
import { discardReview, editComment, getReview, openDraft, recheck, removeSent, resetReviews, saveDraft, setDraftText } from './store'

const model = diffModel('a', '', 'one\ntwo\n')
const anchor = anchorFromRange(model, { start: 2, end: 2 })!
const add = (agent: string, text: string, file = 'a') => {
  openDraft(agent, file, anchor)
  setDraftText(agent, `new:${file}`, text)
  saveDraft(agent, `new:${file}`)
}

describe('review store', () => {
  beforeEach(resetReviews)

  it('keeps comments per agent and does not save an empty one', () => {
    add('1', 'x')
    add('2', '  ')
    expect(getReview('1').comments).toHaveLength(1)
    expect(getReview('2').comments).toHaveLength(0)
    discardReview('1')
    expect(getReview('1')).toEqual({ comments: [], drafts: [] })
  })

  it('keeps the text of an open box when it moves to another line', () => {
    openDraft('1', 'a', anchor)
    setDraftText('1', 'new:a', 'half')
    openDraft('1', 'a', anchorFromRange(model, { start: 1, end: 1 })!)
    expect(getReview('1').drafts).toMatchObject([{ start: 1, text: 'half' }])
  })

  it('removes only what was sent', () => {
    add('1', 'first')
    add('1', 'second', 'b')
    const sent = getReview('1').comments
    editComment('1', sent[1].id)
    setDraftText('1', sent[1].id, 'second, rewritten')
    saveDraft('1', sent[1].id)
    add('1', 'third', 'c')
    removeSent('1', sent)
    expect(getReview('1').comments.map((c) => c.text)).toEqual(['second, rewritten', 'third'])
  })

  it('marks comments stale when the file changed, and counts them once', () => {
    add('1', 'x')
    const changed = diffModel('a', '', 'one\nTWO\n')
    expect(recheck('1', 'a', changed)).toBe(1)
    expect(getReview('1').comments[0].stale).toBe(true)
    expect(recheck('1', 'a', changed)).toBe(0)
    recheck('1', 'a', model)
    expect(getReview('1').comments[0].stale).toBe(false)
  })
})
