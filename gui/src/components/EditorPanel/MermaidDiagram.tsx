import { useEffect, useId, useState } from 'react'
import styles from './MarkdownPreview.module.css'

// Mermaid is large: load it only when a document actually contains a diagram.
let mermaidModule: Promise<typeof import('mermaid').default> | null = null
function loadMermaid() {
  mermaidModule ??= import('mermaid').then((mod) => mod.default)
  return mermaidModule
}

/** Mermaid theme for an app theme: only `light` is a light theme, the others are dark. */
export function mermaidThemeFor(appTheme: string): 'default' | 'dark' {
  return appTheme === 'light' ? 'default' : 'dark'
}

type DiagramState = { status: 'loading' } | { status: 'ready'; svg: string } | { status: 'error'; message: string }

interface MermaidDiagramProps {
  code: string
  /** App theme name (`dark`, `light`, …); the diagram is redrawn when it changes. */
  theme: string
  /** A link inside the diagram was clicked (`click A "https://…"`). */
  onLink: (href: string) => void
}

/** A ```mermaid block of the Markdown preview, drawn as SVG; shows the source and the error when it does not parse. */
export function MermaidDiagram({ code, theme, onLink }: MermaidDiagramProps) {
  const id = `mermaid-${useId().replace(/[^a-zA-Z0-9_-]/g, '')}`
  const [state, setState] = useState<DiagramState>({ status: 'loading' })

  useEffect(() => {
    let live = true
    loadMermaid()
      .then(async (mermaid) => {
        // `strict`: no click handlers or scripts from the document, labels are sanitised (the SVG is injected below).
        mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', theme: mermaidThemeFor(theme) })
        const { svg } = await mermaid.render(id, code)
        if (live) setState({ status: 'ready', svg })
      })
      .catch((err: unknown) => {
        if (live) setState({ status: 'error', message: err instanceof Error ? err.message : String(err) })
      })
      .finally(() => {
        // A failed render leaves its scratch element in <body>.
        document.getElementById(`d${id}`)?.remove()
      })
    return () => {
      live = false
    }
  }, [code, theme, id])

  if (state.status === 'ready') {
    // Safe to inject: produced by mermaid with securityLevel 'strict' (DOMPurify-sanitised).
    return (
      <div
        className={styles.mermaid}
        role="img"
        aria-label="Mermaid diagram"
        onClick={(e) => {
          const link = e.target instanceof Element ? e.target.closest('a') : null
          if (!link) return
          // `strict` keeps plain links: never let the webview navigate away from the app.
          e.preventDefault()
          const href = link.getAttribute('href') ?? link.getAttribute('xlink:href')
          if (href) onLink(href)
        }}
        dangerouslySetInnerHTML={{ __html: state.svg }}
      />
    )
  }
  if (state.status === 'error') {
    return (
      <div className={styles.mermaidError}>
        <div className={styles.mermaidErrorTitle}>Mermaid diagram could not be rendered</div>
        <div className={styles.mermaidErrorMessage}>{state.message}</div>
        <pre>
          <code>{code}</code>
        </pre>
      </div>
    )
  }
  return <div className={styles.mermaidLoading}>Rendering diagram…</div>
}
