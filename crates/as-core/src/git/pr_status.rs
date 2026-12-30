//! The pull request of the branch in a folder: wire types and tolerant parsing of `gh` JSON.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::error::{GitError, GitResult};
use super::types::GitCommit;

/// Result of one check, in the buckets `gh pr checks` uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
pub enum GitCheckBucket {
    Pass,
    Fail,
    Pending,
    Skipping,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPrCheck {
    pub name: String,
    pub workflow: Option<String>,
    pub description: Option<String>,
    pub bucket: GitCheckBucket,
    pub link: Option<String>,
}

/// The pull request as `gh pr view` reports it. The upper-case words are GitHub's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchPr {
    pub number: u32,
    pub title: String,
    /// `OPEN` | `MERGED` | `CLOSED`.
    pub state: String,
    pub is_draft: bool,
    pub url: String,
    pub base_ref: String,
    pub head_ref: String,
    pub head_oid: String,
    /// `MERGEABLE` | `CONFLICTING` | `UNKNOWN`.
    pub mergeable: String,
    /// `CLEAN`, `HAS_HOOKS`, `BLOCKED`, `BEHIND`, ...
    pub merge_state_status: String,
    pub review_decision: String,
    pub checks: Vec<GitPrCheck>,
}

/// The checked-out branch and its pull request.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPrStatus {
    /// `None` when HEAD is detached.
    pub branch: Option<String>,
    pub pr: Option<GitBranchPr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
pub enum GitMergeMethod {
    Squash,
    Merge,
    Rebase,
}

/// What the repository on GitHub allows, and the base to suggest for the current branch.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPrRepo {
    pub default_branch: String,
    /// The branch the current one was created from, else the default branch.
    pub base: String,
    pub methods: Vec<GitMergeMethod>,
}

/// Local facts about what a pull request over `base` would contain.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPrRange {
    /// `false` when `base` exists neither as `origin/<base>` nor locally.
    pub base_found: bool,
    /// Newest first, at most [`MAX_RANGE_COMMITS`].
    pub commits: Vec<GitCommit>,
    pub total: u32,
    /// Changed and untracked files.
    pub uncommitted: u32,
    /// Commits not on `origin/<branch>`; `None` when the branch was never pushed.
    pub unpushed: Option<u32>,
    /// Commits after the given pull request head; `None` when that commit is not known here.
    pub beyond_head: Option<u32>,
}

pub const MAX_RANGE_COMMITS: u32 = 100;

/// The end of a failed check's log, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckLog {
    pub text: Option<String>,
    pub unavailable: Option<String>,
}

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn optional(v: &Value, key: &str) -> Option<String> {
    Some(text(v, key)).filter(|s| !s.is_empty())
}

fn bucket(state: &str) -> GitCheckBucket {
    match state.to_ascii_uppercase().as_str() {
        "SUCCESS" | "NEUTRAL" => GitCheckBucket::Pass,
        "ERROR" | "FAILURE" | "TIMED_OUT" | "ACTION_REQUIRED" => GitCheckBucket::Fail,
        "CANCELLED" => GitCheckBucket::Cancel,
        "SKIPPED" => GitCheckBucket::Skipping,
        _ => GitCheckBucket::Pending,
    }
}

/// `statusCheckRollup` (array or null). Of several runs of one check only the newest stays.
pub fn parse_rollup(rollup: Option<&Value>) -> Vec<GitPrCheck> {
    let Some(items) = rollup.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut found: Vec<((String, String), String, GitPrCheck)> = Vec::new();
    for item in items {
        let is_status = item.get("__typename").and_then(Value::as_str) == Some("StatusContext")
            || item.get("context").is_some();
        let (name, workflow, state, link) = if is_status {
            (
                text(item, "context"),
                None,
                text(item, "state"),
                optional(item, "targetUrl"),
            )
        } else {
            let done = text(item, "status").eq_ignore_ascii_case("COMPLETED");
            (
                text(item, "name"),
                optional(item, "workflowName"),
                if done {
                    text(item, "conclusion")
                } else {
                    String::new()
                },
                optional(item, "detailsUrl"),
            )
        };
        if name.is_empty() {
            continue;
        }
        let bucket = bucket(&state);
        let mut started = text(item, "startedAt");
        // A queued run has no start yet but is newer than the finished ones.
        if bucket == GitCheckBucket::Pending && (started.is_empty() || started.starts_with("0001"))
        {
            started = "9999".into();
        }
        let key = (workflow.clone().unwrap_or_default(), name.clone());
        let check = GitPrCheck {
            name,
            workflow,
            description: optional(item, "description"),
            bucket,
            link,
        };
        match found.iter_mut().find(|(k, _, _)| *k == key) {
            Some(slot) if slot.1 <= started => *slot = (key, started, check),
            Some(_) => {}
            None => found.push((key, started, check)),
        }
    }
    found.into_iter().map(|(_, _, c)| c).collect()
}

/// `gh pr view --json number,title,state,...`.
pub fn parse_branch_pr(json: &str) -> GitResult<GitBranchPr> {
    let v: Value = serde_json::from_str(json).map_err(|e| GitError::Parse(e.to_string()))?;
    let number = v
        .get("number")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| GitError::Parse("gh answered without a pull request number".into()))?;
    Ok(GitBranchPr {
        number,
        title: text(&v, "title"),
        state: text(&v, "state"),
        is_draft: v.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
        url: text(&v, "url"),
        base_ref: text(&v, "baseRefName"),
        head_ref: text(&v, "headRefName"),
        head_oid: text(&v, "headRefOid"),
        mergeable: text(&v, "mergeable"),
        merge_state_status: text(&v, "mergeStateStatus"),
        review_decision: text(&v, "reviewDecision"),
        checks: parse_rollup(v.get("statusCheckRollup")),
    })
}

/// `gh repo view --json ...`: the default branch and the allowed methods (all when gh says none).
pub fn parse_repo(json: &str) -> GitResult<(String, Vec<GitMergeMethod>)> {
    let v: Value = serde_json::from_str(json).map_err(|e| GitError::Parse(e.to_string()))?;
    let default_branch = v
        .get("defaultBranchRef")
        .map(|r| text(r, "name"))
        .unwrap_or_default();
    let allowed = |key: &str| v.get(key).and_then(Value::as_bool).unwrap_or(false);
    let mut methods: Vec<GitMergeMethod> = [
        ("squashMergeAllowed", GitMergeMethod::Squash),
        ("mergeCommitAllowed", GitMergeMethod::Merge),
        ("rebaseMergeAllowed", GitMergeMethod::Rebase),
    ]
    .into_iter()
    .filter_map(|(key, m)| allowed(key).then_some(m))
    .collect();
    if methods.is_empty() {
        methods = vec![
            GitMergeMethod::Squash,
            GitMergeMethod::Merge,
            GitMergeMethod::Rebase,
        ];
    }
    Ok((default_branch, methods))
}

/// Whether `gh pr view` failed only because the branch has no pull request. Deliberately narrow:
/// anything else read as "no PR" would invite a duplicate.
pub(crate) fn is_no_pr(e: &GitError) -> bool {
    matches!(e, GitError::Failed { stderr, .. }
        if stderr.lines().any(|l| l.trim_start().starts_with("no pull requests found for branch")))
}

/// A `gh` failure as the user should read it.
pub(crate) fn gh_error(e: GitError) -> GitError {
    match e {
        GitError::GhMissing => GitError::Gh(
            "The GitHub CLI (gh) is not installed or not on PATH. Install it, then run `gh auth login`."
                .into(),
        ),
        GitError::Failed { code, stderr }
            if !stderr.contains("known GitHub host")
                && (code == Some(4)
                    || stderr.contains("gh auth login")
                    || stderr.contains("HTTP 401")) =>
        {
            GitError::Gh(format!(
                "gh is not signed in to GitHub. Run `gh auth login` in a terminal, then refresh.\n{stderr}"
            ))
        }
        other => other,
    }
}
