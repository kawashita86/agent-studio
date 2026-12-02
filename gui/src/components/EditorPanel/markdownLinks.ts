// Pure helpers for the Markdown preview of the Files panel: which files get a preview, and what a link in the
// rendered document points to. A click must never navigate the app's webview, so every href is classified here.

const MARKDOWN_EXTENSIONS = new Set(['md', 'markdown', 'mdown', 'mkd', 'mdx'])

export function isMarkdownPath(path: string | null | undefined): boolean {
  if (!path) return false
  const name = path.split(/[\\/]/).pop() ?? ''
  const dot = name.lastIndexOf('.')
  if (dot <= 0) return false
  return MARKDOWN_EXTENSIONS.has(name.slice(dot + 1).toLowerCase())
}

export type LinkTarget =
  | { kind: 'external'; url: string }
  | { kind: 'anchor'; id: string }
  | { kind: 'file'; path: string; anchor: string | null }
  | { kind: 'none' }

const SCHEME = /^[a-z][a-z0-9+.-]*:/i

/** Whether an image source can be loaded by the webview as is (relative files of the project cannot). */
export function isLoadableImageSrc(src: string | undefined): boolean {
  if (!src) return false
  return /^https?:\/\//i.test(src) || /^data:image\//i.test(src)
}

/**
 * Classifies `href` found in the document at `currentPath` (relative to the project root, `/`-separated, as the
 * editor tabs store it). Relative links resolve against the document's folder; a leading `/` means the project root.
 */
export function resolveLink(href: string | undefined, currentPath: string): LinkTarget {
  const raw = (href ?? '').trim()
  if (!raw) return { kind: 'none' }
  if (raw.startsWith('#')) {
    const id = safeDecode(raw.slice(1))
    return id ? { kind: 'anchor', id } : { kind: 'none' }
  }
  if (SCHEME.test(raw)) {
    return /^(https?|mailto):/i.test(raw) ? { kind: 'external', url: raw } : { kind: 'none' }
  }
  if (raw.startsWith('//')) return { kind: 'none' }

  const hashAt = raw.indexOf('#')
  const anchor = hashAt >= 0 ? safeDecode(raw.slice(hashAt + 1)) || null : null
  const pathPart = hashAt >= 0 ? raw.slice(0, hashAt) : raw
  // Only a query / fragment (`?x`, `#id`): nothing to open, at most an anchor of this document.
  if (!safeDecode(pathPart.split('?')[0]).trim()) return anchor ? { kind: 'anchor', id: anchor } : { kind: 'none' }
  const resolved = resolveProjectPath(pathPart, currentPath)
  return resolved ? { kind: 'file', path: resolved, anchor } : { kind: 'none' }
}

/**
 * Resolves a relative `href` (query and `#fragment` are dropped, percent-escapes decoded) against the folder of
 * the document at `currentPath`; a leading `/` means the project root. `null` when it is empty or would climb out
 * of the project.
 */
export function resolveProjectPath(href: string, currentPath: string): string | null {
  let raw = href.trim()
  const hashAt = raw.indexOf('#')
  if (hashAt >= 0) raw = raw.slice(0, hashAt)
  const queryAt = raw.indexOf('?')
  if (queryAt >= 0) raw = raw.slice(0, queryAt)
  const pathPart = safeDecode(raw)
  if (!pathPart) return null
  const segments = pathPart.startsWith('/') ? [] : currentPath.split(/[\\/]/).slice(0, -1)
  for (const segment of pathPart.split(/[\\/]/)) {
    if (segment === '' || segment === '.') continue
    if (segment === '..') {
      // Never climb out of the project.
      if (segments.length === 0) return null
      segments.pop()
    } else {
      segments.push(segment)
    }
  }
  return segments.length === 0 ? null : segments.join('/')
}

export type ImageSource = { kind: 'direct'; src: string } | { kind: 'project'; path: string } | { kind: 'blocked' }

/** How an image `src` of the document at `currentPath` is loaded: as is, through the daemon, or not at all. */
export function resolveImageSrc(src: string | undefined, currentPath: string): ImageSource {
  const raw = (src ?? '').trim()
  if (!raw) return { kind: 'blocked' }
  if (isLoadableImageSrc(raw)) return { kind: 'direct', src: raw }
  if (SCHEME.test(raw) || raw.startsWith('//')) return { kind: 'blocked' }
  const path = resolveProjectPath(raw, currentPath)
  return path ? { kind: 'project', path } : { kind: 'blocked' }
}

/** GitHub-style heading slug, so `[x](#some-heading)` links inside a README work. */
export function slugify(text: string): string {
  return text
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s_-]/gu, '')
    .replace(/\s/g, '-')
}

function safeDecode(value: string): string {
  try {
    return decodeURIComponent(value)
  } catch {
    return value
  }
}
