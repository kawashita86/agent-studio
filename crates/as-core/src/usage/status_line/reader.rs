//! Plan limits of every Claude profile from the files the status line saved. Cheap local reads,
//! so the usage service calls it on every tick.

use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use parking_lot::Mutex;
use serde_json::Value;

use super::ClaudeStatusLine;
use super::account::{Account, read_capped};
use super::settings::{Plan, plan, read_user_settings};
use crate::sessions::ClaudeProfile;
use crate::usage::service::ClaudeLimitsLike;
use crate::usage::types::{
    ClaudeProfileLimits, LimitWindow, LimitWindowKind, LimitsReason, ProfileStatus, UsageProvider,
};

/// The JSON of one status line run is a few kilobytes.
const MAX_STATUS_BYTES: u64 = 256 * 1024;
const MAX_STATUS_FILES: usize = 1000;
/// Reset times closer than this belong to the same window.
const SAME_WINDOW_MS: i64 = 5 * 60_000;

const WINDOWS: [(&str, &str, LimitWindowKind, &str); 2] = [
    (
        "five_hour",
        "session",
        LimitWindowKind::Session,
        "Current session (5h)",
    ),
    (
        "seven_day",
        "weekly",
        LimitWindowKind::Weekly,
        "Weekly \u{b7} all models",
    ),
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Figure {
    pub used_percent: f64,
    /// Epoch ms.
    pub resets_at: i64,
}

/// One saved status line input.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatusFile {
    /// Five hour and seven day window, in the order of `WINDOWS`.
    pub figures: [Option<Figure>; 2],
    /// It has a `rate_limits` object at all.
    pub has_rate_limits: bool,
    /// The session got at least one response from the API.
    pub responded: bool,
    /// When it was written, epoch ms.
    pub written_at: i64,
}

fn figure(raw: &Value) -> Option<Figure> {
    let used = raw.get("used_percentage")?.as_f64()?;
    // Epoch seconds.
    let resets = raw.get("resets_at")?.as_f64()?;
    if !used.is_finite() || !resets.is_finite() || resets <= 0.0 {
        return None;
    }
    Some(Figure {
        used_percent: used.clamp(0.0, 100.0),
        resets_at: (resets * 1000.0) as i64,
    })
}

/// `None` when the text is not a JSON object.
pub fn parse_status(text: &str, written_at: i64) -> Option<StatusFile> {
    let data: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let data = data.as_object()?;
    let limits = data.get("rate_limits").and_then(Value::as_object);
    Some(StatusFile {
        figures: WINDOWS.map(|(key, ..)| limits.and_then(|l| l.get(key)).and_then(figure)),
        has_rate_limits: limits.is_some(),
        responded: data
            .get("cost")
            .and_then(|c| c.get("total_api_duration_ms"))
            .and_then(Value::as_f64)
            .is_some_and(|ms| ms > 0.0),
        written_at,
    })
}

/// Per window: the latest reset time wins, and within that window the highest figure, because an
/// idle session can rewrite old figures and usage only rises inside a window. Also the time of the
/// oldest file a figure came from.
pub fn merge(files: &[StatusFile], account: &str, now: i64) -> (Vec<LimitWindow>, Option<i64>) {
    let mut windows = Vec::new();
    let mut fetched_at: Option<i64> = None;
    for (index, (_, id, kind, label)) in WINDOWS.into_iter().enumerate() {
        let live = || {
            files.iter().filter_map(move |f| {
                f.figures[index]
                    .filter(|w| w.resets_at > now)
                    .map(|w| (w, f.written_at))
            })
        };
        let Some(latest) = live().map(|(w, _)| w.resets_at).max() else {
            continue;
        };
        let Some((best, written_at)) = live()
            .filter(|(w, _)| latest - w.resets_at <= SAME_WINDOW_MS)
            .max_by(|a, b| {
                a.0.used_percent
                    .total_cmp(&b.0.used_percent)
                    .then(a.1.cmp(&b.1))
            })
        else {
            continue;
        };
        fetched_at = Some(fetched_at.map_or(written_at, |t| t.min(written_at)));
        windows.push(LimitWindow {
            provider: UsageProvider::Claude,
            account: account.to_string(),
            id: id.to_string(),
            kind,
            label: label.to_string(),
            used_percent: best.used_percent,
            resets_at: Some(best.resets_at),
        });
    }
    (windows, fetched_at)
}

/// The `*.json` files of one account; anything unreadable or odd is skipped.
fn read_account_files(dir: &Path) -> Vec<StatusFile> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .take(MAX_STATUS_FILES)
        .filter_map(|path| {
            let meta = std::fs::symlink_metadata(&path).ok()?;
            if !meta.is_file() {
                return None;
            }
            let written_at = meta
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_millis() as i64;
            parse_status(&read_capped(&path, MAX_STATUS_BYTES).ok()?, written_at)
        })
        .collect()
}

pub struct StatusLimitsReader {
    status: Arc<ClaudeStatusLine>,
    profiles: Box<dyn Fn() -> Vec<ClaudeProfile> + Send + Sync>,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
    current: Mutex<Vec<ClaudeProfileLimits>>,
}

impl StatusLimitsReader {
    pub fn new(
        status: Arc<ClaudeStatusLine>,
        profiles: Box<dyn Fn() -> Vec<ClaudeProfile> + Send + Sync>,
        now: Box<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            status,
            profiles,
            now,
            current: Mutex::default(),
        }
    }

    fn limits_of(&self, profile: ClaudeProfile, account: Account) -> ClaudeProfileLimits {
        let files = read_account_files(&self.status.dir().join(&account.key));
        let (windows, fetched_at) = merge(&files, &profile.label, (self.now)());
        let blocked = || {
            self.status.blocked(&account.key).or_else(|| {
                let settings = read_user_settings(None, Path::new(&profile.config_dir));
                let git_bash = || ClaudeStatusLine::git_bash(&crate::agents::env::process_env());
                match plan(&settings, cfg!(windows), git_bash) {
                    Plan::Blocked(reason) => Some(reason),
                    Plan::Inject { .. } => None,
                }
            })
        };
        let (status, reason) = if !windows.is_empty() {
            (ProfileStatus::Ok, None)
        } else if let Some(reason) = blocked() {
            (ProfileStatus::Unavailable, Some(reason))
        } else if files.iter().any(|f| f.responded) && !files.iter().any(|f| f.has_rate_limits) {
            (ProfileStatus::Unavailable, Some(LimitsReason::NoPlanLimits))
        } else if !account.signed_in {
            (ProfileStatus::NotSignedIn, None)
        } else {
            (ProfileStatus::Unavailable, Some(LimitsReason::Waiting))
        };
        ClaudeProfileLimits {
            account: profile.label,
            config_dir: profile.config_dir,
            plan: account.plan,
            status,
            reason,
            windows,
            fetched_at,
            // Nothing is asked of anyone, so there is no separate "last attempt".
            checked_at: fetched_at.unwrap_or(0),
        }
    }
}

impl ClaudeLimitsLike for StatusLimitsReader {
    fn refresh(&self) -> Vec<ClaudeProfileLimits> {
        let accounts: Vec<(ClaudeProfile, Account)> = (self.profiles)()
            .into_iter()
            .map(|p| {
                let account = self.status.account(Path::new(&p.config_dir));
                (p, account)
            })
            .collect();
        // Two profiles on one account are shown once: the default wins, else the first.
        let winner = |key: &str| {
            let mut same = accounts.iter().filter(|(_, a)| a.key == key);
            let first = same.clone().next();
            same.find(|(p, _)| p.is_default)
                .or(first)
                .map(|(p, _)| p.config_dir.clone())
        };
        let shown: Vec<(ClaudeProfile, Account)> = accounts
            .iter()
            .filter(|(p, a)| winner(&a.key).as_deref() == Some(p.config_dir.as_str()))
            .cloned()
            .collect();
        let limits: Vec<ClaudeProfileLimits> = shown
            .into_iter()
            .map(|(p, a)| self.limits_of(p, a))
            .collect();
        self.current.lock().clone_from(&limits);
        limits
    }

    fn current(&self) -> Vec<ClaudeProfileLimits> {
        self.current.lock().clone()
    }
}
