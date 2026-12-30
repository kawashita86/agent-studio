//! Review of an agent's changes by a second CLI: the scope, the read-only run and its findings.
//! Git, the version check and the log are blocking work.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use as_core::git::{GitRunner, ReviewDiff};
use as_core::headless::{HeadlessRun, HeadlessRunStatus, StartHeadlessRunPayload};
use as_core::review::{self, NO_ANSWER, ReviewResult};
use as_core::{ModelId, ProviderId};
use as_proto::{Request, Response};

use super::Reply;
use crate::services::Daemon;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("task failed: {e}"))
}

async fn diff(dir: String, base: Option<String>) -> Result<ReviewDiff, String> {
    blocking(move || GitRunner::new().review_diff(Path::new(&dir), base.as_deref()))
        .await?
        .map_err(|e| e.to_string())
}

struct Start {
    dir: String,
    base: Option<String>,
    provider: ProviderId,
    model: ModelId,
    reasoning_effort: Option<String>,
    instructions: String,
}

async fn start(daemon: &Arc<Daemon>, req: Start) -> Result<HeadlessRun, String> {
    let model = req.model.trim().to_string();
    // The program that was checked is the one that runs.
    let mut program = None;
    if daemon.preflight_on_create {
        let check = daemon.manager.preflight(req.provider).await;
        if !check.ok {
            return Err(check.error.unwrap_or_else(|| "Preflight failed".into()));
        }
        program = check.path;
    }
    let found = diff(req.dir, req.base).await?;
    if found.scope.files == 0 {
        return Err(format!(
            "There is nothing to review: no changes since {}.",
            found.scope.base
        ));
    }
    if found.text.is_empty() {
        return Err("There is nothing to review: every changed file is too large.".into());
    }
    let major = match (&program, req.provider) {
        (Some(program), ProviderId::Opencode) => {
            let (daemon, program, root) = (daemon.clone(), program.clone(), found.root.clone());
            blocking(move || daemon.manager.opencode_major_of(&program, &root)).await?
        }
        _ => None,
    };
    let effort = req.reasoning_effort.filter(|e| !e.is_empty());
    let mut invocation = review::invocation(req.provider, &model, effort.as_deref(), major)?;
    invocation.program = program;
    invocation.stdin = review::prompt(&found.text, &found.scope, &req.instructions);
    let payload = StartHeadlessRunPayload {
        prompt: review::label(&found.scope),
        project_dir: found.root.to_string_lossy().into_owned(),
        provider: req.provider,
        model,
        reasoning_effort: effort,
        resume_session_id: None,
    };
    Ok(daemon
        .headless
        .start_review(payload, invocation, found.scope))
}

/// Blocking.
fn result(run: HeadlessRun, log: PathBuf) -> ReviewResult {
    let mut out = ReviewResult {
        report: None,
        text: String::new(),
        error: None,
        outdated: false,
        run: run.clone(),
    };
    let Some(scope) = run.review.as_ref() else {
        out.error = Some("This run is not a review.".into());
        return out;
    };
    match run.status {
        HeadlessRunStatus::Running => return out,
        HeadlessRunStatus::Canceled => out.error = Some("The review was cancelled.".into()),
        status => {
            let answer = review::read_answer(run.provider, &log);
            out.error = if status == HeadlessRunStatus::Errored {
                // What the CLI said, else how it ended.
                answer
                    .error
                    .filter(|e| e != NO_ANSWER)
                    .or_else(|| run.error.clone())
                    .or_else(|| Some(NO_ANSWER.into()))
            } else {
                answer.error
            };
            if out.error.is_none() {
                out.report = review::parse_report(&answer.text);
                out.text = answer.text;
            }
        }
    }
    out.outdated = GitRunner::new()
        .review_outdated(Path::new(&run.project_dir), scope)
        .unwrap_or_else(|err| {
            tracing::debug!(%err, "cannot tell whether the review is outdated");
            false
        });
    out
}

pub(super) async fn handle(daemon: &Arc<Daemon>, req: Request) -> Reply {
    match req {
        Request::GetReviewScope { dir, base } => Ok(Response::ReviewScope(Box::new(
            diff(dir, base).await?.scope,
        ))),
        Request::StartReview {
            dir,
            base,
            provider,
            model,
            reasoning_effort,
            instructions,
        } => {
            let run = start(
                daemon,
                Start {
                    dir,
                    base,
                    provider,
                    model,
                    reasoning_effort,
                    instructions,
                },
            )
            .await?;
            Ok(Response::HeadlessRun(Some(Box::new(run))))
        }
        Request::GetReviewResult { run_id } => {
            let (Some(run), Some(log)) = (
                daemon.headless.get(&run_id),
                daemon.headless.log_file(&run_id),
            ) else {
                return Err("The review is no longer known to the daemon.".into());
            };
            let found = blocking(move || result(run, log)).await?;
            Ok(Response::ReviewResult(Box::new(found)))
        }
        _ => Err("unsupported request".into()),
    }
}
