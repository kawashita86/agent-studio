// The diff of one file with its comments: under their line while the code is the same, above the diff when it changed.
import { useCallback, useMemo } from 'react'
import type { DiffLineAnnotation, SelectedLineRange } from '@pierre/diffs'
import { PierreDiffViewer } from '../PierreDiffViewer'
import { CommentCard, CommentEditor } from './CommentCard'
import { anchorFromRange, inHunk, type DiffModel, type Side } from './model'
import { draftKey, openDraft, useReview, type DiffComment, type Draft } from './store'
import styles from './Comments.module.css'

interface FileDiffViewProps {
  agentId: string
  file: string
  model: DiffModel
  original: string
  modified: string
  language: string
  theme: string
  onClosed: () => void
}

type Item = { comment: DiffComment } | { draft: Draft }
const itemOf = (item: Item) => ('draft' in item ? item.draft : item.comment)

/** The commented lines as one string, "additions:4 deletions:2". */
function positionsOf(items: Item[]): string {
  return [...new Set(items.map((i) => `${itemOf(i).side}:${itemOf(i).end}`))].sort().join(' ')
}

function toAnnotations(positions: string): DiffLineAnnotation[] {
  return positions
    .split(' ')
    .filter(Boolean)
    .map((position) => {
      const [side, line] = position.split(':')
      return { side: side as Side, lineNumber: Number(line) }
    })
}

/** A saved comment being edited is shown as its text box. */
function itemsFor(file: string, comments: DiffComment[], drafts: Draft[]): Item[] {
  const own = drafts.filter((d) => d.file === file)
  return [
    ...comments.filter((c) => c.file === file && !own.some((d) => d.editing === c.id)).map((comment) => ({ comment })),
    ...own.map((draft) => ({ draft }))
  ]
}

export function FileDiffView({ agentId, file, model, original, modified, language, theme, onClosed }: FileDiffViewProps) {
  const { comments, drafts } = useReview(agentId)
  const items = itemsFor(file, comments, drafts)
  const placed = items.filter((i) => !itemOf(i).stale)
  const outdated = items.filter((i) => itemOf(i).stale)

  // A new array makes the library render again, so it changes only when the set of commented lines does.
  const positions = `${positionsOf(placed)}`
  const annotations = useMemo(() => toAnnotations(positions), [positions])

  const render = useCallback(
    (item: Item) =>
      'draft' in item ? (
        <CommentEditor key={draftKey(item.draft)} agentId={agentId} draft={item.draft} onClosed={onClosed} />
      ) : (
        <CommentCard key={item.comment.id} agentId={agentId} comment={item.comment} />
      ),
    [agentId, onClosed]
  )

  const onRange = useCallback(
    (range: SelectedLineRange) => {
      const anchor = anchorFromRange(model, range)
      if (anchor) openDraft(agentId, file, anchor)
    },
    [agentId, file, model]
  )

  // Folded unchanged lines would hide their comments.
  const folded = placed.some((i) => !inHunk(model.diff, itemOf(i).side, itemOf(i).end))

  return (
    <>
      {outdated.length > 0 && <div className={styles.outdated}>{outdated.map(render)}</div>}
      <PierreDiffViewer
        original={original}
        modified={modified}
        language={language}
        theme={theme}
        filePath={file}
        lineAnnotations={annotations}
        renderAnnotation={(a) => <>{placed.filter((i) => itemOf(i).side === a.side && itemOf(i).end === a.lineNumber).map(render)}</>}
        onCommentLines={onRange}
        expandUnchanged={folded}
      />
    </>
  )
}
