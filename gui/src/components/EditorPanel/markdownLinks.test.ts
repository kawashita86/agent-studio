import { describe, it, expect } from 'vitest'
import { isLoadableImageSrc, isMarkdownPath, resolveLink, slugify } from './markdownLinks'

describe('isMarkdownPath', () => {
  it('recognises markdown extensions case-insensitively', () => {
    expect(isMarkdownPath('README.md')).toBe(true)
    expect(isMarkdownPath('docs/Guide.MARKDOWN')).toBe(true)
    expect(isMarkdownPath('docs\\notes.mdx')).toBe(true)
  })

  it('rejects other files and dotfiles without extension', () => {
    expect(isMarkdownPath('src/app.tsx')).toBe(false)
    expect(isMarkdownPath('.md')).toBe(false)
    expect(isMarkdownPath('md')).toBe(false)
    expect(isMarkdownPath(null)).toBe(false)
  })
})

describe('resolveLink', () => {
  it('classifies web and mail links as external', () => {
    expect(resolveLink('https://example.com/x', 'README.md')).toEqual({ kind: 'external', url: 'https://example.com/x' })
    expect(resolveLink('mailto:a@b.c', 'README.md')).toEqual({ kind: 'external', url: 'mailto:a@b.c' })
  })

  it('ignores other schemes and protocol-relative links', () => {
    expect(resolveLink('javascript:alert(1)', 'README.md')).toEqual({ kind: 'none' })
    expect(resolveLink('file:///etc/passwd', 'README.md')).toEqual({ kind: 'none' })
    expect(resolveLink('//evil.example', 'README.md')).toEqual({ kind: 'none' })
    expect(resolveLink(undefined, 'README.md')).toEqual({ kind: 'none' })
  })

  it('handles in-document anchors', () => {
    expect(resolveLink('#getting-started', 'README.md')).toEqual({ kind: 'anchor', id: 'getting-started' })
    expect(resolveLink('#', 'README.md')).toEqual({ kind: 'none' })
  })

  it('resolves relative files against the document folder', () => {
    expect(resolveLink('guide.md', 'docs/README.md')).toEqual({ kind: 'file', path: 'docs/guide.md', anchor: null })
    expect(resolveLink('./plans/a.md#step-2', 'docs/README.md')).toEqual({
      kind: 'file',
      path: 'docs/plans/a.md',
      anchor: 'step-2'
    })
    expect(resolveLink('../CONTRIBUTING.md', 'docs/README.md')).toEqual({ kind: 'file', path: 'CONTRIBUTING.md', anchor: null })
    expect(resolveLink('my%20notes.md?raw=1', 'README.md')).toEqual({ kind: 'file', path: 'my notes.md', anchor: null })
  })

  it('treats a leading slash as the project root and never escapes it', () => {
    expect(resolveLink('/docs/architecture.md', 'a/b/c.md')).toEqual({ kind: 'file', path: 'docs/architecture.md', anchor: null })
    expect(resolveLink('../../x.md', 'docs/README.md')).toEqual({ kind: 'none' })
  })
})

describe('slugify', () => {
  it('builds GitHub-style heading ids', () => {
    expect(slugify('Getting Started')).toBe('getting-started')
    expect(slugify('What’s new in v0.2?')).toBe('whats-new-in-v02')
    expect(slugify('  Read first: docs/ ')).toBe('read-first-docs')
  })
})

describe('isLoadableImageSrc', () => {
  it('only lets remote and data images through', () => {
    expect(isLoadableImageSrc('https://x.dev/a.png')).toBe(true)
    expect(isLoadableImageSrc('data:image/png;base64,AAAA')).toBe(true)
    expect(isLoadableImageSrc('docs/screenshot.png')).toBe(false)
    expect(isLoadableImageSrc(undefined)).toBe(false)
  })
})
