// Adapted from Tokdash (MIT, © JingbiaoMei): src/tokdash/sources/quota/claude.py
//! Severity, header chip and alert levels of plan-limit windows (Hydra `shared/usage/limits.ts`).

use super::types::{LimitWindow, LimitWindowKind};
use crate::usage_settings::UsageSettings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitSeverity {
    Ok,
    Warn,
    High,
}

pub fn limit_severity(used_percent: f64) -> LimitSeverity {
    if used_percent < 50.0 {
        LimitSeverity::Ok
    } else if used_percent < 80.0 {
        LimitSeverity::Warn
    } else {
        LimitSeverity::High
    }
}

/// The windows the header chip shows: the most-used session and the most-used all-models weekly.
pub fn pick_chip_windows<'a>(
    windows: impl IntoIterator<Item = &'a LimitWindow>,
) -> (Option<&'a LimitWindow>, Option<&'a LimitWindow>) {
    let (mut session, mut weekly): (Option<&LimitWindow>, Option<&LimitWindow>) = (None, None);
    for w in windows {
        match w.kind {
            LimitWindowKind::Session if session.is_none_or(|s| w.used_percent > s.used_percent) => {
                session = Some(w);
            }
            LimitWindowKind::Weekly if weekly.is_none_or(|s| w.used_percent > s.used_percent) => {
                weekly = Some(w);
            }
            _ => {}
        }
    }
    (session, weekly)
}

/// Percent at which a window counts as "near its limit" when no settings are given.
pub const DEFAULT_LIMIT_ALERT_OTHER: u32 = 85;

/// Alert level of a window; per-model weekly windows use the weekly level.
pub fn limit_alert_level(kind: LimitWindowKind, settings: &UsageSettings) -> u32 {
    match kind {
        LimitWindowKind::Session => settings.session_alert_percent,
        LimitWindowKind::Weekly | LimitWindowKind::WeeklyModel => settings.weekly_alert_percent,
        LimitWindowKind::Other => DEFAULT_LIMIT_ALERT_OTHER,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::types::UsageProvider;

    #[test]
    fn severity_thresholds_are_50_and_80() {
        assert_eq!(limit_severity(0.0), LimitSeverity::Ok);
        assert_eq!(limit_severity(49.9), LimitSeverity::Ok);
        assert_eq!(limit_severity(50.0), LimitSeverity::Warn);
        assert_eq!(limit_severity(79.9), LimitSeverity::Warn);
        assert_eq!(limit_severity(80.0), LimitSeverity::High);
        assert_eq!(limit_severity(100.0), LimitSeverity::High);
    }

    fn w(
        provider: UsageProvider,
        account: &str,
        id: &str,
        kind: LimitWindowKind,
        used: f64,
    ) -> LimitWindow {
        LimitWindow {
            provider,
            account: account.into(),
            id: id.into(),
            kind,
            label: id.into(),
            used_percent: used,
            resets_at: None,
        }
    }

    #[test]
    fn picks_the_most_used_session_and_all_models_weekly_across_accounts() {
        use LimitWindowKind::*;
        use UsageProvider::*;
        let all = [
            w(Claude, "a", "session", Session, 10.0),
            w(Codex, "b", "session", Session, 60.0),
            w(Claude, "a", "weekly", Weekly, 20.0),
            w(Claude, "a", "weekly:opus", WeeklyModel, 95.0),
            w(Codex, "b", "weekly", Weekly, 35.0),
        ];
        let (session, weekly) = pick_chip_windows(&all);
        assert_eq!(session.unwrap().account, "b");
        assert_eq!(weekly.unwrap().used_percent, 35.0);
        assert_eq!(pick_chip_windows(&[]), (None, None));
    }

    #[test]
    fn alert_levels() {
        let s = UsageSettings::default();
        assert_eq!(limit_alert_level(LimitWindowKind::Session, &s), 80);
        assert_eq!(limit_alert_level(LimitWindowKind::WeeklyModel, &s), 90);
        assert_eq!(limit_alert_level(LimitWindowKind::Other, &s), 85);
    }
}
