//! Operations on the CLIs' config files: plan (what would change, for the preview), apply (back up
//! every file first, then write them atomically) and undo (put the backups back).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use toml_edit::DocumentMut;

use super::jsonedit::{JsonDoc, write_atomic};
use super::*;

enum Doc {
    Json(JsonDoc),
    Toml { doc: DocumentMut, existed: bool },
}

impl Doc {
    fn existed(&self) -> bool {
        match self {
            Doc::Json(d) => d.existed,
            Doc::Toml { existed, .. } => *existed,
        }
    }

    fn text(&self) -> String {
        match self {
            Doc::Json(d) => d.text(),
            Doc::Toml { doc, .. } => doc.to_string(),
        }
    }
}

struct FileEdit {
    provider: ProviderId,
    doc: Doc,
    summaries: Vec<String>,
    previews: Vec<String>,
}

/// The files an operation edits, each loaded once.
#[derive(Default)]
pub struct Writes {
    files: BTreeMap<PathBuf, FileEdit>,
    warnings: Vec<String>,
}

impl Writes {
    pub(super) fn json(
        &mut self,
        path: &Path,
        provider: ProviderId,
    ) -> Result<&mut JsonDoc, McpError> {
        if !self.files.contains_key(path) {
            let doc = JsonDoc::load(path).map_err(|msg| McpError::Parse {
                path: path.display().to_string(),
                msg,
            })?;
            self.files.insert(
                path.to_path_buf(),
                FileEdit {
                    provider,
                    doc: Doc::Json(doc),
                    summaries: Vec::new(),
                    previews: Vec::new(),
                },
            );
        }
        match self.files.get_mut(path).map(|f| &mut f.doc) {
            Some(Doc::Json(d)) => Ok(d),
            _ => Err(McpError::Invalid(format!(
                "{} is not a JSON file",
                path.display()
            ))),
        }
    }

    pub(super) fn toml(&mut self, path: &Path) -> Result<&mut DocumentMut, McpError> {
        if !self.files.contains_key(path) {
            let (doc, existed) = match std::fs::read_to_string(path) {
                Ok(text) => (
                    text.parse::<DocumentMut>().map_err(|e| McpError::Parse {
                        path: path.display().to_string(),
                        msg: e.to_string(),
                    })?,
                    true,
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (DocumentMut::new(), false),
                Err(e) => return Err(McpError::Io(e.to_string())),
            };
            self.files.insert(
                path.to_path_buf(),
                FileEdit {
                    provider: ProviderId::Codex,
                    doc: Doc::Toml { doc, existed },
                    summaries: Vec::new(),
                    previews: Vec::new(),
                },
            );
        }
        match self.files.get_mut(path).map(|f| &mut f.doc) {
            Some(Doc::Toml { doc, .. }) => Ok(doc),
            _ => Err(McpError::Invalid(format!(
                "{} is not a TOML file",
                path.display()
            ))),
        }
    }

    pub(super) fn note(&mut self, path: &Path, summary: String, preview: String) {
        if let Some(f) = self.files.get_mut(path) {
            f.summaries.push(summary);
            if !preview.is_empty() {
                f.previews.push(preview);
            }
        }
    }

    /// Files with at least one change.
    fn changes(&self) -> Vec<McpFileChange> {
        self.files
            .iter()
            .filter(|(_, f)| !f.summaries.is_empty())
            .map(|(path, f)| McpFileChange {
                path: path.to_string_lossy().into_owned(),
                provider: f.provider,
                created: !f.doc.existed(),
                summary: f.summaries.join("; "),
                preview: f.previews.join("\n"),
            })
            .collect()
    }
}

fn target_label(t: &McpTarget) -> String {
    let p = match t.provider {
        ProviderId::Claude => "Claude Code",
        ProviderId::Codex => "Codex",
        ProviderId::Opencode => "OpenCode",
    };
    if t.provider == ProviderId::Claude && !t.config_dir.is_empty() {
        format!("{p} ({})", crate::paths::tildify(Path::new(&t.config_dir)))
    } else {
        p.to_string()
    }
}

fn validate(draft: &McpDraft) -> Result<(), McpError> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err(McpError::Invalid("the server needs a name".into()));
    }
    if name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(McpError::Invalid(
            "use letters, digits, “-”, “_” or “.” in the name (at most 64)".into(),
        ));
    }
    match draft.spec.transport {
        McpTransport::Stdio if draft.spec.command.trim().is_empty() => {
            Err(McpError::Invalid("a stdio server needs a command".into()))
        }
        McpTransport::Http | McpTransport::Sse
            if !(draft.spec.url.starts_with("http://")
                || draft.spec.url.starts_with("https://")) =>
        {
            Err(McpError::Invalid(
                "the URL must start with http:// or https://".into(),
            ))
        }
        _ => Ok(()),
    }
}

fn add_one(
    w: &mut Writes,
    opts: &McpScanOptions,
    t: &McpTarget,
    project: &str,
    draft: &McpDraft,
    overwrite: bool,
) -> Result<(), McpError> {
    match t.provider {
        ProviderId::Claude => claude::add(w, opts, t, project, draft, overwrite),
        ProviderId::Codex => codex::add(w, opts, t, project, draft, overwrite),
        ProviderId::Opencode => opencode::add(w, opts, t, project, draft, overwrite),
    }
}

fn project_of(project_dir: &str) -> Option<&Path> {
    (!project_dir.is_empty()).then(|| Path::new(project_dir))
}

fn find(opts: &McpScanOptions, project_dir: &str, id: &str) -> Result<McpEntry, McpError> {
    scan(opts, project_of(project_dir))
        .find(id)
        .cloned()
        .ok_or_else(|| McpError::NotFound(id.rsplit('|').next().unwrap_or(id).to_string()))
}

fn editable(e: &McpEntry) -> Result<(), McpError> {
    match e.scope {
        McpScope::Plugin => Err(McpError::ReadOnly("Plugin")),
        McpScope::Connector => Err(McpError::ReadOnly("claude.ai connector")),
        _ => Ok(()),
    }
}

fn build(opts: &McpScanOptions, op: &McpOp) -> Result<Writes, McpError> {
    let mut w = Writes::default();
    match op {
        McpOp::Add {
            draft,
            targets,
            project_dir,
            overwrite,
        } => {
            let draft = McpDraft {
                name: draft.name.trim().to_string(),
                spec: draft.spec.clone(),
            };
            validate(&draft)?;
            for t in targets {
                if let Err(e) = add_one(&mut w, opts, t, project_dir, &draft, *overwrite) {
                    w.warnings.push(format!("{}: {e}", target_label(t)));
                }
            }
        }
        McpOp::CopyTo {
            entry_id,
            targets,
            project_dir,
            overwrite,
        } => {
            let e = find(opts, project_dir, entry_id)?;
            // A plugin server copies under its own name.
            let name = e.name.rsplit(':').next().unwrap_or(&e.name).to_string();
            let draft = McpDraft {
                name,
                spec: e.spec.clone(),
            };
            validate(&draft)?;
            for t in targets {
                if let Err(err) = add_one(&mut w, opts, t, project_dir, &draft, *overwrite) {
                    w.warnings.push(format!("{}: {err}", target_label(t)));
                }
            }
        }
        McpOp::Remove {
            entry_ids,
            project_dir,
        } => {
            let inv = scan(opts, project_of(project_dir));
            for id in entry_ids {
                let e = inv.find(id).ok_or_else(|| McpError::NotFound(id.clone()))?;
                editable(e)?;
                match e.provider {
                    ProviderId::Claude => claude::remove(&mut w, opts, e)?,
                    ProviderId::Codex => codex::remove(&mut w, opts, e)?,
                    ProviderId::Opencode => opencode::remove(&mut w, e)?,
                }
            }
        }
        McpOp::SetEnabled {
            entry_id,
            enabled,
            project_dir,
        } => {
            let e = find(opts, project_dir, entry_id)?;
            match e.provider {
                // Claude turns plugin and connector servers off per project too.
                ProviderId::Claude => claude::set_enabled(&mut w, opts, &e, *enabled, project_dir)?,
                ProviderId::Codex => codex::set_enabled(&mut w, opts, &e, *enabled)?,
                ProviderId::Opencode => opencode::set_enabled(&mut w, &e, *enabled)?,
            }
        }
        McpOp::SetToolEnabled {
            entry_id,
            tool,
            enabled,
            project_dir,
        } => {
            let e = find(opts, project_dir, entry_id)?;
            if tool.trim().is_empty() {
                return Err(McpError::Invalid("no tool given".into()));
            }
            match e.provider {
                ProviderId::Claude => claude::set_tool(&mut w, opts, &e, tool, *enabled)?,
                ProviderId::Codex => codex::set_tool(&mut w, opts, &e, tool, *enabled)?,
                ProviderId::Opencode => opencode::set_tool(&mut w, &e, tool, *enabled)?,
            }
        }
    }
    if w.changes().is_empty() && !w.warnings.is_empty() {
        return Err(McpError::Invalid(w.warnings.join("\n")));
    }
    Ok(w)
}

/// What `op` would write, without writing it.
pub fn plan(opts: &McpScanOptions, op: &McpOp) -> Result<McpPlan, McpError> {
    let w = build(opts, op)?;
    Ok(McpPlan {
        changes: w.changes(),
        warnings: w.warnings,
    })
}

#[derive(Debug, Serialize, Deserialize)]
struct ManifestItem {
    path: PathBuf,
    /// File name of the copy inside the change folder; `None` = the file did not exist.
    backup: Option<String>,
}

const MANIFEST: &str = "manifest.json";
const KEEP_BACKUPS: usize = 30;

fn change_dir(backups: &Path, change_id: &str) -> Result<PathBuf, McpError> {
    let ok = !change_id.is_empty()
        && change_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !ok {
        return Err(McpError::Invalid("invalid change id".into()));
    }
    Ok(backups.join(change_id))
}

/// Write the files of `op`; each is copied to `backups/<change id>/` first.
pub fn apply(opts: &McpScanOptions, backups: &Path, op: &McpOp) -> Result<McpApplied, McpError> {
    let w = build(opts, op)?;
    let changes = w.changes();
    if changes.is_empty() {
        return Ok(McpApplied {
            change_id: String::new(),
            changes,
            warnings: w.warnings,
        });
    }
    let io = |e: std::io::Error| McpError::Io(e.to_string());
    let change_id = format!(
        "{}-{}",
        chrono::Utc::now().format("%Y%m%d%H%M%S%3f"),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let dir = change_dir(backups, &change_id)?;
    std::fs::create_dir_all(&dir).map_err(io)?;
    let mut manifest = Vec::new();
    for (i, (path, f)) in w
        .files
        .iter()
        .filter(|(_, f)| !f.summaries.is_empty())
        .enumerate()
    {
        let backup = if f.doc.existed() && path.exists() {
            let name = format!("{i}.bak");
            std::fs::copy(path, dir.join(&name)).map_err(io)?;
            Some(name)
        } else {
            None
        };
        manifest.push(ManifestItem {
            path: path.clone(),
            backup,
        });
    }
    let text = serde_json::to_string_pretty(&manifest).map_err(|e| McpError::Io(e.to_string()))?;
    std::fs::write(dir.join(MANIFEST), text).map_err(io)?;
    for (path, f) in w.files.iter().filter(|(_, f)| !f.summaries.is_empty()) {
        if let Err(e) = write_atomic(path, &f.doc.text()) {
            // Leave nothing half-done.
            let _ = undo(backups, &change_id);
            return Err(McpError::Io(format!("{}: {e}", path.display())));
        }
    }
    prune_backups(backups, KEEP_BACKUPS);
    Ok(McpApplied {
        change_id,
        changes,
        warnings: w.warnings,
    })
}

/// Put back the files of a change (a file the change created is deleted).
pub fn undo(backups: &Path, change_id: &str) -> Result<(), McpError> {
    let dir = change_dir(backups, change_id)?;
    let text = std::fs::read_to_string(dir.join(MANIFEST))
        .map_err(|_| McpError::NotFound(format!("change {change_id}")))?;
    let manifest: Vec<ManifestItem> =
        serde_json::from_str(&text).map_err(|e| McpError::Io(e.to_string()))?;
    for item in manifest {
        match item.backup {
            Some(name) => {
                let saved = std::fs::read_to_string(dir.join(&name))
                    .map_err(|e| McpError::Io(e.to_string()))?;
                write_atomic(&item.path, &saved).map_err(|e| McpError::Io(e.to_string()))?;
            }
            None => {
                let _ = std::fs::remove_file(&item.path);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// Keep the newest `keep` change folders.
pub fn prune_backups(backups: &Path, keep: usize) {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(backups)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    // Ids start with a timestamp: name order is age order.
    dirs.sort();
    let excess = dirs.len().saturating_sub(keep);
    for d in dirs.into_iter().take(excess) {
        let _ = std::fs::remove_dir_all(d);
    }
}
