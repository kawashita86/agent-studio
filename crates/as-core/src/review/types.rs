//! Wire types of a second-model review.

use serde::{Deserialize, Serialize};

use crate::headless::HeadlessRun;

/// What a review looks at.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewScope {
    /// What the changes are compared with, as words for the user.
    pub base: String,
    /// The commit behind `base`.
    pub base_oid: String,
    /// Changed text files, the left-out ones included.
    pub files: u32,
    pub additions: u32,
    pub deletions: u32,
    /// Files that were too large to include (the first 100).
    pub omitted: Vec<String>,
    pub omitted_total: u32,
    /// Binary files, which are never included.
    pub binary: u32,
    /// Changes when anything in the reviewed changes does.
    pub fingerprint: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
pub enum ReviewSeverity {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFinding {
    pub file: String,
    pub line: Option<u32>,
    pub severity: ReviewSeverity,
    pub title: String,
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewReport {
    pub summary: String,
    pub findings: Vec<ReviewFinding>,
}

/// How a review run ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewResult {
    pub run: HeadlessRun,
    /// The findings, when the answer ended in the JSON that was asked for.
    pub report: Option<ReviewReport>,
    /// The reviewer's whole answer.
    pub text: String,
    /// Why there is no answer.
    pub error: Option<String>,
    /// The changes are no longer the ones that were reviewed.
    pub outdated: bool,
}
