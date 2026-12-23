import { useMemo, useRef, type ReactNode } from 'react'
import { MultiFileDiff } from '@pierre/diffs/react'
import type { DiffLineAnnotation, DiffsThemeNames, SelectedLineRange } from '@pierre/diffs'
import styles from './PierreDiffViewer.module.css'

interface PierreDiffViewerProps {
  original: string
  modified: string
  language: string
  theme: string
  filePath: string
  lineAnnotations?: DiffLineAnnotation[]
  renderAnnotation?: (annotation: DiffLineAnnotation) => ReactNode
  /** Given, a "+" appears in the gutter of the hovered line; dragging it picks a range. */
  onCommentLines?: (range: SelectedLineRange) => void
  /** Show the whole file instead of folding unchanged lines. */
  expandUnchanged?: boolean
}

function mapTheme(theme: string): DiffsThemeNames {
  switch (theme) {
    case 'light':
      return 'github-light'
    case 'midnight':
      return 'github-dark-default'
    case 'dark':
    case 'modern-workspace-soft':
    default:
      return 'github-dark-dimmed'
  }
}

export function PierreDiffViewer({
  original,
  modified,
  theme,
  filePath,
  lineAnnotations,
  renderAnnotation,
  onCommentLines,
  expandUnchanged = false
}: PierreDiffViewerProps) {
  // The library keeps the callback it was given; a ref keeps it current without rendering the diff again.
  const commentRef = useRef(onCommentLines)
  commentRef.current = onCommentLines
  const commentable = onCommentLines !== undefined

  const oldFile = useMemo(
    () => ({ name: filePath, contents: original }),
    [filePath, original]
  )
  const newFile = useMemo(
    () => ({ name: filePath, contents: modified }),
    [filePath, modified]
  )

  const options = useMemo(
    () => ({
      theme: mapTheme(theme),
      expandUnchanged,
      ...(commentable
        ? {
            enableGutterUtility: true,
            lineHoverHighlight: 'number' as const,
            onGutterUtilityClick: (range: SelectedLineRange) => commentRef.current?.(range)
          }
        : {})
    }),
    [theme, expandUnchanged, commentable]
  )

  return (
    <div className={styles.wrapper}>
      <MultiFileDiff
        oldFile={oldFile}
        newFile={newFile}
        options={options}
        lineAnnotations={lineAnnotations}
        renderAnnotation={renderAnnotation}
        className={styles.diff}
      />
    </div>
  )
}
