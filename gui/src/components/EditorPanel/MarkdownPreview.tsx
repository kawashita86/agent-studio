import { Children, isValidElement, useRef, type ReactNode } from 'react'
import ReactMarkdown, { type Components } from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { isLoadableImageSrc, resolveLink, slugify } from './markdownLinks'
import styles from './MarkdownPreview.module.css'

interface MarkdownPreviewProps {
  /** Path of the document relative to the project root (relative links resolve against it). */
  filePath: string
  content: string
  /** Opens another project file, e.g. `[guide](docs/guide.md)`. */
  onOpenFile: (path: string) => void
  /** Wider reading column, used by the full-screen view. */
  wide?: boolean
}

const HEADINGS = ['h1', 'h2', 'h3', 'h4', 'h5', 'h6'] as const

export function MarkdownPreview({ filePath, content, onOpenFile, wide = false }: MarkdownPreviewProps) {
  const scrollRef = useRef<HTMLDivElement>(null)

  const scrollToAnchor = (id: string) => {
    const root = scrollRef.current
    if (!root) return
    const target = root.querySelector(`[id="${CSS.escape(id)}"]`) ?? root.querySelector(`[id="${CSS.escape(slugify(id))}"]`)
    target?.scrollIntoView({ block: 'start', behavior: 'smooth' })
  }

  // Duplicate headings get `-1`, `-2`… like GitHub; rebuilt on every render so ids stay stable for one document.
  const usedSlugs = new Map<string, number>()
  const headingId = (children: ReactNode) => {
    const base = slugify(textOf(children))
    const seen = usedSlugs.get(base) ?? 0
    usedSlugs.set(base, seen + 1)
    return seen === 0 ? base : `${base}-${seen}`
  }

  const components: Components = {
    a: ({ href, children, node: _node, ...rest }) => (
      <a
        {...rest}
        href={href}
        title={href}
        onClick={(e) => {
          // Never let the webview navigate away from the app.
          e.preventDefault()
          const target = resolveLink(href, filePath)
          if (target.kind === 'external') void window.hydra.openExternal(target.url).catch(() => {})
          else if (target.kind === 'anchor') scrollToAnchor(target.id)
          else if (target.kind === 'file') onOpenFile(target.path)
        }}
      >
        {children}
      </a>
    ),
    img: ({ src, alt, node: _node, ...rest }) =>
      isLoadableImageSrc(src) ? (
        <img {...rest} src={src} alt={alt ?? ''} loading="lazy" />
      ) : (
        <span className={styles.imagePlaceholder} title={src}>
          {alt || src || 'image'}
        </span>
      )
  }
  for (const Tag of HEADINGS) {
    components[Tag] = ({ children, node: _node, ...rest }) => (
      <Tag {...rest} id={headingId(children)}>
        {children}
      </Tag>
    )
  }

  return (
    <div ref={scrollRef} className={styles.scroll} data-testid="markdown-preview">
      <article className={`${styles.body} ${wide ? styles.wide : ''}`}>
        {content.trim() ? (
          <ReactMarkdown remarkPlugins={[remarkGfm]} components={components}>
            {content}
          </ReactMarkdown>
        ) : (
          <p className={styles.empty}>This file is empty.</p>
        )}
      </article>
    </div>
  )
}

function textOf(node: ReactNode): string {
  if (node == null || typeof node === 'boolean') return ''
  if (typeof node === 'string' || typeof node === 'number') return String(node)
  if (Array.isArray(node)) return node.map(textOf).join('')
  if (isValidElement<{ children?: ReactNode }>(node)) return textOf(node.props.children)
  return Children.toArray(node).map(textOf).join('')
}
