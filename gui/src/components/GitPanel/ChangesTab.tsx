import { useState, useCallback, useEffect, useMemo, useRef } from 'react'
import type { GitStatus, GitCommit, GitFileContents } from '@shared/types'
import type { OverviewSession } from '@shared/overview/types'
import { MonacoDiffViewer } from './MonacoDiffViewer'
import { FileDiffView } from './comments/FileDiffView'
import { LineForm } from './comments/LineForm'
import { ReviewBar, type ReviewAgent } from './comments/ReviewBar'
import { diffModel } from './comments/model'
import { openDraft, recheck } from './comments/store'
import { OpenReviewButton } from './SecondReview/OpenReviewButton'
import { useFeatureFlag } from '../../lib/featureFlags'
import styles from './ChangesTab.module.css'

interface ChangesTabProps {
  projectDir: string
  theme: string
  status: GitStatus | null
  commits: GitCommit[]
  onRefresh: () => Promise<void>
  onExpandedChange: (expanded: boolean) => void
  /** The agent whose changes are reviewed: comments are kept and sent per agent. */
  agent: ReviewAgent
  session: OverviewSession | undefined
  onSendToAgent: (agentId: string, message: string) => Promise<boolean>
  /** Kept by the panel: this tab starts afresh for every agent, a half-typed message must not be lost. */
  commitMsg: string
  onCommitMsgChange: (message: string) => void
}

function ExpandIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
      <path d="M2 5V2h3M10 5V2H7M2 7v3h3M10 7v3H7" />
    </svg>
  )
}

function CollapseIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
      <path d="M5 2v3H2M7 2v3h3M5 10V7H2M7 10V7h3" />
    </svg>
  )
}

function relativeDate(iso: string): string {
  const diff = Date.now() - new Date(iso).getTime()
  if (diff < 0) return 'now'
  const mins = Math.floor(diff / 60_000)
  if (mins < 1) return 'now'
  if (mins < 60) return `${mins}m ago`
  const hrs = Math.floor(mins / 60)
  if (hrs < 24) return `${hrs}h ago`
  const days = Math.floor(hrs / 24)
  return `${days}d ago`
}

export function ChangesTab({
  projectDir,
  theme,
  status,
  commits,
  onRefresh,
  onExpandedChange,
  agent,
  session,
  onSendToAgent,
  commitMsg,
  onCommitMsgChange
}: ChangesTabProps) {
  const useExperimentalViews = useFeatureFlag('experimentalViews')
  const [selectedFile, setSelectedFile] = useState<string | null>(null)
  const [fileListWidth, setFileListWidth] = useState(240)
  const [isResizing, setIsResizing] = useState(false)
  const [diffFullscreen, setDiffFullscreen] = useState(false)
  const resizeStartRef = useRef({ x: 0, w: 0 })

  const handleResizeDown = useCallback(
    (e: React.PointerEvent) => {
      e.preventDefault()
      resizeStartRef.current = { x: e.clientX, w: fileListWidth }
      setIsResizing(true)
      const target = e.currentTarget as HTMLElement
      target.setPointerCapture(e.pointerId)

      const onMove = (ev: PointerEvent) => {
        const delta = ev.clientX - resizeStartRef.current.x
        const next = Math.min(480, Math.max(180, resizeStartRef.current.w + delta))
        setFileListWidth(next)
      }
      const onUp = () => {
        setIsResizing(false)
        target.releasePointerCapture(e.pointerId)
        target.removeEventListener('pointermove', onMove)
        target.removeEventListener('pointerup', onUp)
      }
      target.addEventListener('pointermove', onMove)
      target.addEventListener('pointerup', onUp)
    },
    [fileListWidth]
  )
  const [loaded, setLoaded] = useState<{ file: string; contents: GitFileContents } | null>(null)
  const [lineFormOpen, setLineFormOpen] = useState(false)
  const addCommentRef = useRef<HTMLButtonElement>(null)
  // Only the newest load may land: an older one would show a file under another file's name.
  const loadRef = useRef(0)
  const [loadingDiff, setLoadingDiff] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  const loadFile = useCallback(
    async (file: string) => {
      const load = ++loadRef.current
      try {
        const contents = await window.hydra.gitFileContents(projectDir, file)
        if (load === loadRef.current) setLoaded({ file, contents })
      } catch {
        if (load === loadRef.current) setLoaded(null)
      } finally {
        if (load === loadRef.current) setLoadingDiff(false)
      }
    },
    [projectDir]
  )

  const closeDiff = useCallback(() => {
    loadRef.current++
    setSelectedFile(null)
    setLoaded(null)
    setLoadingDiff(false)
    setLineFormOpen(false)
    setDiffFullscreen(false)
    onExpandedChange(false)
  }, [onExpandedChange])

  const openFile = useCallback(
    (file: string) => {
      setSelectedFile(file)
      setLineFormOpen(false)
      setLoadingDiff(true)
      onExpandedChange(true)
      void loadFile(file)
    },
    [loadFile, onExpandedChange]
  )

  const handleSelectFile = useCallback(
    (file: string) => (selectedFile === file ? closeDiff() : openFile(file)),
    [selectedFile, closeDiff, openFile]
  )

  // A refresh of the status also reloads the open diff, without the loading placeholder.
  const selectedRef = useRef(selectedFile)
  selectedRef.current = selectedFile
  useEffect(() => {
    if (selectedRef.current) void loadFile(selectedRef.current)
  }, [status, loadFile])

  const fileContents = loaded && loaded.file === selectedFile ? loaded.contents : null
  const model = useMemo(
    () => (loaded ? diffModel(loaded.file, loaded.contents.original, loaded.contents.modified) : null),
    [loaded]
  )
  useEffect(() => {
    if (loaded && model) recheck(agent.id, loaded.file, model)
  }, [agent.id, loaded, model])

  const focusAddComment = useCallback(() => addCommentRef.current?.focus(), [])

  const handleCommit = useCallback(
    async (push: boolean) => {
      if (!commitMsg.trim()) return
      setBusy(true)
      setError(null)
      try {
        await window.hydra.gitCommit(projectDir, commitMsg.trim())
        if (push) {
          await window.hydra.gitPush(projectDir)
        }
        onCommitMsgChange('')
        closeDiff()
        await onRefresh()
      } catch (err) {
        setError(err instanceof Error ? err.message : 'Commit failed')
      } finally {
        setBusy(false)
      }
    },
    [projectDir, commitMsg, onCommitMsgChange, onRefresh, closeDiff]
  )

  const allFiles = status
    ? [
        ...status.staged.map((f) => ({ file: f, type: 'staged' as const })),
        ...status.modified
          .filter((f) => !status.staged.includes(f))
          .map((f) => ({ file: f, type: 'modified' as const })),
        ...status.untracked.map((f) => ({ file: f, type: 'untracked' as const }))
      ]
    : []

  const hasDiff = selectedFile && (fileContents || loadingDiff)

  return (
    <div className={styles.tab}>
      <div className={hasDiff ? styles.splitLayout : styles.normalLayout}>
        <div
          className={`${hasDiff ? styles.fileListSide : ''} ${diffFullscreen ? styles.fileListHidden : ''}`.trim() || undefined}
          style={hasDiff && !diffFullscreen ? { width: fileListWidth } : undefined}
        >
          {error && <div className={styles.error}>{error}</div>}

          <OpenReviewButton agentId={agent.id} />

          {/* File status */}
          {status && (
            <div className={styles.section}>
              <span className={styles.sectionLabel}>Changes ({allFiles.length})</span>
              {allFiles.length === 0 ? (
                <div className={styles.empty}>Working tree clean</div>
              ) : (
                <div className={styles.fileList}>
                  {allFiles.map(({ file, type }) => (
                    <button
                      key={`${type}-${file}`}
                      className={`${styles.fileItem} ${selectedFile === file ? styles.fileItemActive : ''}`}
                      onClick={() => handleSelectFile(file)}
                    >
                      <span
                        className={`${styles.fileStatus} ${
                          type === 'staged'
                            ? styles.statusStaged
                            : type === 'modified'
                              ? styles.statusModified
                              : styles.statusUntracked
                        }`}
                      >
                        {type === 'staged' ? 'S' : type === 'modified' ? 'M' : '?'}
                      </span>
                      <span className={styles.fileName}>{file}</span>
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}

          {/* Commit */}
          {status && allFiles.length > 0 && (
            <div className={styles.commitSection}>
              <span className={styles.sectionLabel}>Commit</span>
              <textarea
                className={styles.commitInput}
                value={commitMsg}
                onChange={(e) => onCommitMsgChange(e.target.value)}
                placeholder="Commit message..."
                rows={2}
              />
              <div className={styles.commitActions}>
                <button
                  className={styles.commitBtn}
                  disabled={!commitMsg.trim() || busy}
                  onClick={() => void handleCommit(false)}
                >
                  Commit
                </button>
                <button
                  className={`${styles.commitBtn} ${styles.commitBtnPrimary}`}
                  disabled={!commitMsg.trim() || busy}
                  onClick={() => void handleCommit(true)}
                >
                  Commit & Push
                </button>
              </div>
            </div>
          )}

          {/* Recent commits */}
          {commits.length > 0 && (
            <div className={styles.section}>
              <span className={styles.sectionLabel}>Recent Commits</span>
              <div className={styles.commitLog}>
                {commits.map((c) => (
                  <div key={c.hash} className={styles.logEntry}>
                    <span className={styles.logHash}>{c.hash}</span>
                    <span className={styles.logMessage}>{c.message}</span>
                    <span className={styles.logDate}>{relativeDate(c.date)}</span>
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>

        {/* Resize handle */}
        {hasDiff && !diffFullscreen && (
          <div
            className={`${styles.resizeHandle} ${isResizing ? styles.resizeActive : ''}`}
            onPointerDown={handleResizeDown}
          />
        )}

        {/* Diff viewer */}
        {hasDiff && (
          <div className={styles.diffSide}>
            <div className={styles.diffHeader}>
              <span className={styles.sectionLabel}>Diff: {selectedFile}</span>
              <div className={styles.diffHeaderActions}>
                {useExperimentalViews && fileContents && (
                  <button
                    ref={addCommentRef}
                    className={styles.iconBtn}
                    aria-expanded={lineFormOpen}
                    onClick={() => setLineFormOpen((v) => !v)}
                    title="Comment on a line (or point at a line and press +)"
                  >
                    Add comment
                  </button>
                )}
                <button
                  className={styles.iconBtn}
                  onClick={() => setDiffFullscreen((v) => !v)}
                  title={diffFullscreen ? 'Exit full screen' : 'Full screen'}
                >
                  {diffFullscreen ? <CollapseIcon /> : <ExpandIcon />}
                </button>
                <button
                  className={styles.iconBtn}
                  onClick={closeDiff}
                  title="Close diff"
                >
                  ✕
                </button>
              </div>
            </div>
            {lineFormOpen && model && (
              <LineForm
                model={model}
                onCancel={() => {
                  setLineFormOpen(false)
                  focusAddComment()
                }}
                onAnchor={(anchor) => {
                  setLineFormOpen(false)
                  openDraft(agent.id, selectedFile!, anchor)
                }}
              />
            )}
            {!useExperimentalViews && (
              <div className={styles.empty}>Comments on lines are only available in the other diff view.</div>
            )}
            {loadingDiff ? (
              <div className={styles.loading}>Loading diff...</div>
            ) : fileContents && model ? (
              useExperimentalViews ? (
                <FileDiffView
                  key={selectedFile}
                  agentId={agent.id}
                  file={selectedFile!}
                  model={model}
                  original={fileContents.original}
                  modified={fileContents.modified}
                  language={fileContents.language}
                  theme={theme}
                  onClosed={focusAddComment}
                />
              ) : (
                <MonacoDiffViewer
                  original={fileContents.original}
                  modified={fileContents.modified}
                  language={fileContents.language}
                  theme={theme}
                  filePath={selectedFile!}
                />
              )
            ) : (
              <div className={styles.empty}>(unable to load diff)</div>
            )}
          </div>
        )}
      </div>
      <ReviewBar
        agent={agent}
        session={session}
        projectDir={projectDir}
        onSend={onSendToAgent}
        onOpenFile={(file) => {
          if (file !== selectedFile) openFile(file)
        }}
      />
    </div>
  )
}
