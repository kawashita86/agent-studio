import { useState, useCallback, useRef, useEffect } from 'react'
import { createPortal } from 'react-dom'
import { FileTree } from './FileTree'
import { PierreFileTree } from './PierreFileTree'
import { FileTreeFilterResults } from './FileTreeFilterResults'
import { useFeatureFlag } from '../../lib/featureFlags'
import { TabBar } from './TabBar'
import { CodeEditor } from './CodeEditor'
import { MarkdownPreview } from './MarkdownPreview'
import { isMarkdownPath } from './markdownLinks'
import type { EditorTab } from './TabBar'
import type { FsSearchResult } from '@shared/types'
import styles from './EditorPanel.module.css'

import '../../lib/monacoSetup'

interface EditorPanelProps {
  agentId: string
  projectDir: string
  theme: string
  tabs: EditorTab[]
  activeTabPath: string | null
  fileContents: Map<string, string>
  onOpenFile: (path: string) => void
  onCloseTab: (path: string) => void
  onSelectTab: (path: string) => void
  onContentChange: (path: string, content: string) => void
  onSaveFile: (path: string) => void
}

const FILE_TREE_MIN = 140
const FILE_TREE_MAX = 400

export function EditorPanel({
  agentId,
  projectDir,
  theme,
  tabs,
  activeTabPath,
  fileContents,
  onOpenFile,
  onCloseTab,
  onSelectTab,
  onContentChange,
  onSaveFile
}: EditorPanelProps) {
  const [treeWidth, setTreeWidth] = useState(220)
  const [isDraggingTree, setIsDraggingTree] = useState(false)
  const startXRef = useRef(0)
  const startWidthRef = useRef(0)

  const useExperimentalViews = useFeatureFlag('experimentalViews')
  const [filterQuery, setFilterQuery] = useState('')
  const [filterResults, setFilterResults] = useState<FsSearchResult[]>([])
  const debounceRef = useRef<ReturnType<typeof setTimeout> | null>(null)

  useEffect(() => {
    if (!filterQuery.trim()) {
      setFilterResults([])
      return
    }

    if (debounceRef.current) clearTimeout(debounceRef.current)

    debounceRef.current = setTimeout(() => {
      window.hydra
        .searchFiles(agentId, filterQuery, 100)
        .then((results) => {
          setFilterResults(results)
        })
        .catch(() => {
          setFilterResults([])
        })
    }, 200)

    return () => {
      if (debounceRef.current) clearTimeout(debounceRef.current)
    }
  }, [agentId, filterQuery])

  const handleTreeResizeDown = useCallback(
    (e: React.PointerEvent) => {
      e.preventDefault()
      startXRef.current = e.clientX
      startWidthRef.current = treeWidth
      setIsDraggingTree(true)

      const target = e.currentTarget as HTMLElement
      target.setPointerCapture(e.pointerId)

      const onPointerMove = (ev: PointerEvent) => {
        const delta = ev.clientX - startXRef.current
        const newWidth = Math.min(FILE_TREE_MAX, Math.max(FILE_TREE_MIN, startWidthRef.current + delta))
        setTreeWidth(newWidth)
      }

      const onPointerUp = () => {
        setIsDraggingTree(false)
        target.releasePointerCapture(e.pointerId)
        target.removeEventListener('pointermove', onPointerMove)
        target.removeEventListener('pointerup', onPointerUp)
      }

      target.addEventListener('pointermove', onPointerMove)
      target.addEventListener('pointerup', onPointerUp)
    },
    [treeWidth]
  )

  const activeContent = activeTabPath ? fileContents.get(activeTabPath) ?? '' : ''
  const isMarkdown = isMarkdownPath(activeTabPath)

  // Markdown files open rendered; the choice sticks for the session so switching between .md tabs keeps it.
  const [markdownView, setMarkdownView] = useState<'preview' | 'raw'>('preview')
  const [previewFullscreen, setPreviewFullscreen] = useState(false)
  const showPreview = isMarkdown && markdownView === 'preview'
  const fullscreenOpen = showPreview && previewFullscreen

  useEffect(() => {
    if (!fullscreenOpen) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      // Capture phase + stop: Escape leaves full screen only, it must not also close the editor overlay.
      e.preventDefault()
      e.stopPropagation()
      setPreviewFullscreen(false)
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [fullscreenOpen])

  const showFilterResults = filterQuery.trim().length > 0

  return (
    <div className={styles.panel}>
      <div className={styles.fileTreeSide} style={{ width: treeWidth }}>
        <div className={styles.fileTreeHeader}>
          <span className={styles.fileTreeTitle}>FILES</span>
        </div>
        <input
          className={styles.filterInput}
          type="text"
          placeholder="Filter files..."
          value={filterQuery}
          onChange={(e) => setFilterQuery(e.target.value)}
        />
        {showFilterResults ? (
          <FileTreeFilterResults
            results={filterResults}
            activeFilePath={activeTabPath}
            rootPath={projectDir}
            onOpenFile={onOpenFile}
          />
        ) : useExperimentalViews ? (
          <PierreFileTree
            agentId={agentId}
            rootPath={projectDir}
            activeFilePath={activeTabPath}
            onOpenFile={onOpenFile}
          />
        ) : (
          <FileTree
            agentId={agentId}
            rootPath={projectDir}
            activeFilePath={activeTabPath}
            onOpenFile={onOpenFile}
          />
        )}
        <div
          className={`${styles.treeResizeHandle} ${isDraggingTree ? styles.treeResizeActive : ''}`}
          onPointerDown={handleTreeResizeDown}
        />
      </div>

      <div className={styles.editorSide}>
        <TabBar
          tabs={tabs}
          activeTabPath={activeTabPath}
          projectDir={projectDir}
          onSelectTab={onSelectTab}
          onCloseTab={onCloseTab}
        />
        {isMarkdown && activeTabPath && (
          <div className={styles.markdownBar}>
            <div className={styles.segmented} role="group" aria-label="Markdown view">
              <button
                type="button"
                className={`${styles.segment} ${markdownView === 'preview' ? styles.segmentActive : ''}`}
                aria-pressed={markdownView === 'preview'}
                onClick={() => setMarkdownView('preview')}
              >
                Preview
              </button>
              <button
                type="button"
                className={`${styles.segment} ${markdownView === 'raw' ? styles.segmentActive : ''}`}
                aria-pressed={markdownView === 'raw'}
                onClick={() => setMarkdownView('raw')}
              >
                Raw
              </button>
            </div>
            {showPreview && (
              <button
                type="button"
                className={styles.barButton}
                onClick={() => setPreviewFullscreen(true)}
                title="Full screen preview (Esc to exit)"
              >
                <ExpandIcon />
                Full screen
              </button>
            )}
          </div>
        )}
        {showPreview && activeTabPath ? (
          <MarkdownPreview agentId={agentId} theme={theme} filePath={activeTabPath} content={activeContent} onOpenFile={onOpenFile} />
        ) : (
        <CodeEditor
          filePath={activeTabPath}
          content={activeContent}
          theme={theme}
          onChange={(value) => {
            if (activeTabPath) onContentChange(activeTabPath, value)
          }}
          onSave={() => {
            if (activeTabPath) onSaveFile(activeTabPath)
          }}
        />
        )}
      </div>

      {fullscreenOpen &&
        activeTabPath &&
        createPortal(
          <div className={styles.fullscreen} role="dialog" aria-modal="true" aria-label="Markdown preview">
            <div className={styles.fullscreenHeader}>
              <span className={styles.fullscreenTitle} title={activeTabPath}>
                {activeTabPath}
              </span>
              <button
                type="button"
                className={styles.barButton}
                onClick={() => setPreviewFullscreen(false)}
                title="Exit full screen (Esc)"
                autoFocus
              >
                <CollapseIcon />
                Exit full screen
              </button>
            </div>
            <MarkdownPreview agentId={agentId} theme={theme} filePath={activeTabPath} content={activeContent} onOpenFile={onOpenFile} wide />
          </div>,
          document.body
        )}
    </div>
  )
}

function ExpandIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden>
      <path d="M1.5 4.5v-3h3M10.5 4.5v-3h-3M1.5 7.5v3h3M10.5 7.5v3h-3" />
    </svg>
  )
}

function CollapseIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden>
      <path d="M4.5 1.5v3h-3M7.5 1.5v3h3M4.5 10.5v-3h-3M7.5 10.5v-3h3" />
    </svg>
  )
}
