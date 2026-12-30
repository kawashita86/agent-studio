// Browser mock of the second-model review: a finished review appears right after it starts.
import type { HeadlessRun, ReviewResult, ReviewScope } from './generated'

const SCOPE: ReviewScope = {
  base: 'main',
  baseOid: '0123456789012345678901234567890123456789',
  files: 4,
  additions: 86,
  deletions: 12,
  omitted: ['src/assets/countries.json'],
  omittedTotal: 1,
  binary: 0,
  fingerprint: 'mock'
}

export function createReviewMock(): Record<string, unknown> {
  let run: HeadlessRun | null = null
  const finished = (): HeadlessRun | null => (run && run.status === 'running' ? { ...run, status: 'completed' } : run)
  return {
    getReviewScope: () => ({ ...SCOPE }),
    startReview: (_dir: string, review: { provider: HeadlessRun['provider']; model: string }) => {
      run = {
        id: 'review01',
        prompt: 'Review of the changes since main (4 files)',
        projectDir: _dir,
        provider: review.provider,
        model: review.model,
        resumeSessionId: null,
        reasoningEffort: null,
        status: 'running',
        startedAt: new Date().toISOString(),
        endedAt: null,
        sessionId: null,
        error: null,
        review: { ...SCOPE }
      }
      return run
    },
    getHeadlessRun: finished,
    cancelHeadlessRun: () => {
      if (run) run = { ...run, status: 'canceled' }
      return run !== null
    },
    getReviewResult: (): ReviewResult => {
      const done = finished() as HeadlessRun
      const canceled = done.status === 'canceled'
      return {
        run: done,
        text: '',
        error: canceled ? 'The review was cancelled.' : null,
        outdated: false,
        report: canceled
          ? null
          : {
              summary: 'The login form works, but a failed request leaves it disabled and the session cookie is readable by scripts.',
              findings: [
                {
                  file: 'src/auth/session.ts',
                  line: 42,
                  severity: 'high',
                  title: 'Session cookie without HttpOnly',
                  comment: 'Any script on the page can read the session. Set HttpOnly and Secure when the cookie is written.'
                },
                {
                  file: 'src/pages/Login.tsx',
                  line: 67,
                  severity: 'medium',
                  title: 'The button stays disabled after a network error',
                  comment: 'setSubmitting(false) only runs on success. Move it into a finally block.'
                },
                {
                  file: 'src/pages/Login.tsx',
                  line: null,
                  severity: 'low',
                  title: 'Error text is not announced',
                  comment: 'Give the error paragraph role="alert".'
                }
              ]
            }
      }
    }
  }
}
