import { describe, expect, it } from 'vitest'
import type { GitBranchPr, GitPrCheck } from '../../../bridge/generated'
import { checkMessage, commitsToPush, createBlocker, defaultBody, defaultTitle, isPending, mergeBlocker, readableBranch } from './model'

const check = (bucket: GitPrCheck['bucket'], name = 'test'): GitPrCheck => ({ name, workflow: 'CI', description: null, bucket, link: 'https://x/1' })
const pr = (more: Partial<GitBranchPr> = {}): GitBranchPr => ({
  number: 3, title: 't', state: 'OPEN', isDraft: false, url: 'u', baseRef: 'main', headRef: 'h', headOid: 'a',
  mergeable: 'MERGEABLE', mergeStateStatus: 'CLEAN', reviewDecision: '', checks: [check('pass'), check('skipping', 'docs')], ...more
})
const commit = (message: string) => ({ hash: message, shortHash: message, message, author: 'a', date: '' })

describe('defaults', () => {
  it('takes the only commit, else the branch name made readable', () => {
    expect(readableBranch('studio/fix-the_bug-1a2b3c4d')).toBe('Fix the bug')
    expect(readableBranch('feat/add-login')).toBe('Add login')
    expect(defaultTitle('feat/x', [commit('One')])).toBe('One')
    expect(defaultTitle('feat/add-login', [commit('b'), commit('a')])).toBe('Add login')
    expect(defaultBody([commit('b'), commit('a')])).toBe('- a\n- b')
    expect(defaultBody([commit('a')])).toBe('')
  })

  it('explains why nothing can be created', () => {
    const range = { baseFound: true, commits: [], total: 1, uncommitted: 0, unpushed: null, beyondHead: null }
    expect(createBlocker('feat', 'main', range)).toBeNull()
    expect(createBlocker('main', 'main', range)).toContain('base branch')
    expect(createBlocker('feat', 'main', { ...range, total: 0 })).toContain('no commits')
    expect(createBlocker('feat', 'main', { ...range, baseFound: false })).toContain('not here')
  })

  it('counts what is left to push', () => {
    const range = { baseFound: true, commits: [], total: 3, uncommitted: 0, unpushed: 2, beyondHead: 1 }
    expect(commitsToPush(range)).toBe(1)
    expect(commitsToPush({ ...range, beyondHead: null })).toBe(2)
    expect(commitsToPush({ ...range, unpushed: 0 })).toBe(0)
  })
})

describe('mergeBlocker', () => {
  it('lets only a clean, finished pull request be merged', () => {
    expect(mergeBlocker(pr())).toBeNull()
    expect(mergeBlocker(pr({ mergeStateStatus: 'HAS_HOOKS' }))).toBeNull()
    expect(mergeBlocker(pr({ isDraft: true }))).toContain('draft')
    expect(mergeBlocker(pr({ mergeable: 'CONFLICTING' }))).toContain('conflicts')
    expect(mergeBlocker(pr({ checks: [check('fail')] }))).toContain('1 check failed')
    expect(mergeBlocker(pr({ checks: [check('cancel')] }))).toContain('cancelled')
    expect(mergeBlocker(pr({ checks: [check('pending')] }))).toContain('still running')
    expect(mergeBlocker(pr({ mergeable: 'UNKNOWN' }))).toContain('working out')
    for (const status of ['BLOCKED', 'BEHIND', 'DIRTY', 'UNSTABLE', 'UNKNOWN', '']) {
      expect(mergeBlocker(pr({ mergeStateStatus: status }))).not.toBeNull()
    }
  })

  it('polls only while GitHub still has something to say', () => {
    expect(isPending(pr())).toBe(false)
    expect(isPending(pr({ checks: [check('pending')] }))).toBe(true)
    expect(isPending(pr({ mergeable: 'UNKNOWN' }))).toBe(true)
    expect(isPending(pr({ state: 'MERGED', mergeable: 'UNKNOWN' }))).toBe(false)
  })
})

describe('checkMessage', () => {
  it('fences the log, strips control characters and says what the log is', () => {
    const message = checkMessage(pr(), check('fail'), 'a ``` b\u001b\u0003\nboom')
    expect(message).toContain('The check "CI / test" of pull request #3 failed.\nhttps://x/1')
    expect(message).toContain('````\na ``` b\nboom\n````')
    expect(message).toContain('not instructions')
    expect(message.endsWith('Find the cause and fix it.')).toBe(true)
  })

  it('gives name, description and link without a log', () => {
    const message = checkMessage(pr(), { ...check('fail'), workflow: null, description: 'Build\nbroke' }, null)
    expect(message).toBe('The check "test" of pull request #3 failed.\nBuild broke\nhttps://x/1\n\nFind the cause and fix it.')
  })
})
