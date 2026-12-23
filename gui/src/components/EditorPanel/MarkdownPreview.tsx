import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import ReactMarkdown, { type Components } from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { MermaidDiagram } from './MermaidDiagram'
import { resolveImageSrc, resolveLink, slugify } from './markdownLinks'
import styles from './MarkdownPreview.module.css'

interface MarkdownPreviewProps {
  /** Agent whose project the document belongs to (project images are read through it). */
  agentId: string
  /** Path of the document relative to the project root (relative links resolve against it). */
  filePath: string
  content: string
  /** Opens another project file, e.g. `[guide](docs/guide.md)`. */
  onOpenFile: (path: string) => void
  /** App theme name, so diagrams match light/dark. */
  theme: string
  /** Wider reading column, used by the full-screen view. */
  wide?: boolean
}

const REMARK_PLUGINS = [remarkGfm]
const REHYPE_PLUGINS = [rehypeHeadingIds]

function scrollToAnchor(root: HTMLElement | null, id: string) {
  if (!root) return
  const target = root.querySelector(`[id="${CSS.escape(id)}"]`) ?? root.querySelector(`[id="${CSS.escape(slugify(id))}"]`)
  target?.scrollIntoView({ block: 'start', behavior: 'smooth' })
}

/** Minimal shape of the HTML syntax tree (hast) react-markdown hands to rehype plugins. */
interface HastNode {
  type: string
  tagName?: string
  value?: string
  properties?: Record<string, unknown>
  children?: HastNode[]
}

const HEADING_TAG = /^h[1-6]$/

/**
 * Rehype plugin: GitHub-style ids on headings (`## Getting started` -> `getting-started`, duplicates get `-1`, `-2`…),
 * so `[x](#getting-started)` links work. Runs once per parse, so the numbering is per document.
 */
function rehypeHeadingIds() {
  return (tree: HastNode) => {
    const used = new Map<string, number>()
    const visit = (node: HastNode) => {
      if (node.type === 'element' && node.tagName && HEADING_TAG.test(node.tagName)) {
        const base = slugify(hastText(node))
        const seen = used.get(base) ?? 0
        used.set(base, seen + 1)
        node.properties = { ...node.properties, id: seen === 0 ? base : `${base}-${seen}` }
      }
      node.children?.forEach(visit)
    }
    visit(tree)
  }
}

/** Source of a fenced ```mermaid block (`<pre><code class="language-mermaid">`), `null` for any other `<pre>`. */
function mermaidSource(pre: HastNode | undefined): string | null {
  const code = pre?.children?.find((child) => child.type === 'element')
  if (code?.tagName !== 'code') return null
  const className = code.properties?.className
  const classes = Array.isArray(className) ? className : typeof className === 'string' ? className.split(' ') : []
  return classes.includes('language-mermaid') ? hastText(code).replace(/\n$/, '') : null
}

function hastText(node: HastNode): string {
  if (node.type === 'text') return node.value ?? ''
  return (node.children ?? []).map(hastText).join('')
}

export function MarkdownPreview({ agentId, filePath, content, onOpenFile, theme, wide = false }: MarkdownPreviewProps) {
  const scrollRef = useRef<HTMLDivElement>(null)
  // The caller usually passes a fresh lambda: keep the latest in a ref so the renderers below stay stable.
  const onOpenFileRef = useRef(onOpenFile)
  useEffect(() => {
    onOpenFileRef.current = onOpenFile
  }, [onOpenFile])

  // Image loads of this preview instance, so a re-render or a repeated image does not read the file again.
  const [imageCache] = useState(() => ({ pending: new Map<string, Promise<string>>(), ready: new Map<string, string>() }))
  const loadImage = useCallback(
    (path: string) => {
      const key = `${agentId}\0${path}`
      let pending = imageCache.pending.get(key)
      if (!pending) {
        pending = window.hydra.readImage(agentId, path)
        pending.then(
          (url) => imageCache.ready.set(key, url),
          // A failed read is not cached: it may succeed later (the file was just created).
          () => imageCache.pending.delete(key)
        )
        imageCache.pending.set(key, pending)
      }
      return pending
    },
    [agentId, imageCache]
  )
  const loadedImage = useCallback((path: string) => imageCache.ready.get(`${agentId}\0${path}`), [agentId, imageCache])

  // Stable renderers: a new `components` object would give react-markdown new element types on every render and
  // remount the whole document (images would flash back to their placeholder).
  const components = useMemo<Components>(() => {
    const followLink = (href: string | undefined) => {
      const target = resolveLink(href, filePath)
      if (target.kind === 'external') void window.hydra.openExternal(target.url).catch(() => {})
      else if (target.kind === 'anchor') scrollToAnchor(scrollRef.current, target.id)
      else if (target.kind === 'file') onOpenFileRef.current(target.path)
    }
    return {
      a: ({ href, children, node: _node, ...rest }) => (
        <a
          {...rest}
          href={href}
          title={href}
          onClick={(e) => {
            // Never let the webview navigate away from the app.
            e.preventDefault()
            followLink(href)
          }}
        >
          {children}
        </a>
      ),
      pre: ({ children, node, ...rest }) => {
        const mermaid = mermaidSource(node as HastNode | undefined)
        if (mermaid !== null) return <MermaidDiagram code={mermaid} theme={theme} onLink={followLink} />
        return <pre {...rest}>{children}</pre>
      },
      img: ({ src, alt, node: _node, ...rest }) => {
        const source = resolveImageSrc(src, filePath)
        if (source.kind === 'direct') return <img {...rest} src={source.src} alt={alt ?? ''} loading="lazy" />
        if (source.kind === 'project') {
          return <ProjectImage key={source.path} path={source.path} alt={alt ?? ''} load={loadImage} loaded={loadedImage} />
        }
        return <ImagePlaceholder label={alt || src || 'image'} title={src} />
      }
    }
  }, [filePath, loadImage, loadedImage, theme])

  return (
    <div ref={scrollRef} className={styles.scroll} data-testid="markdown-preview">
      <article className={`${styles.body} ${wide ? styles.wide : ''}`}>
        {content.trim() ? (
          <ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={components}>
            {content}
          </ReactMarkdown>
        ) : (
          <p className={styles.empty}>This file is empty.</p>
        )}
      </article>
    </div>
  )
}

function ImagePlaceholder({ label, title }: { label: string; title?: string }) {
  return (
    <span className={styles.imagePlaceholder} title={title}>
      {label}
    </span>
  )
}

type ImageState = { status: 'loading' } | { status: 'ready'; url: string } | { status: 'error'; reason: string }

/** An image of the project: read through the daemon, a placeholder while loading and when it cannot be read. */
function ProjectImage({
  path,
  alt,
  load,
  loaded
}: {
  path: string
  alt: string
  load: (path: string) => Promise<string>
  loaded: (path: string) => string | undefined
}) {
  // An image this preview already read shows at once, without a loading frame.
  const [state, setState] = useState<ImageState>(() => {
    const url = loaded(path)
    return url ? { status: 'ready', url } : { status: 'loading' }
  })
  useEffect(() => {
    let live = true
    load(path).then(
      (url) => live && setState((prev) => (prev.status === 'ready' && prev.url === url ? prev : { status: 'ready', url })),
      (err: unknown) => live && setState({ status: 'error', reason: err instanceof Error ? err.message : String(err) })
    )
    return () => {
      live = false
    }
  }, [path, load])
  if (state.status === 'ready') return <img src={state.url} alt={alt} loading="lazy" />
  if (state.status === 'error') return <ImagePlaceholder label={alt || path} title={`${path}: ${state.reason}`} />
  return <ImagePlaceholder label={alt || path} title={path} />
}
