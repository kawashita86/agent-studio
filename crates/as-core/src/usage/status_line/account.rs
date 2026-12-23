//! Which account a profile is signed in to, from the profile's `.claude.json`. That file holds no
//! credential; its layout is undocumented, so everything here is tolerant. The e-mail, the names
//! and the raw ids are never kept: only a hash and a plan label leave this module.

use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

/// `.claude.json` holds the project history of every folder and grows large.
const MAX_CLAUDE_JSON_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// Folder name under `claude-status/`.
    pub key: String,
    /// `Max 20x`, `Pro`, `Team`; `None` when unknown.
    pub plan: Option<String>,
    /// `false` when the profile clearly has no signed-in account.
    pub signed_in: bool,
}

/// `$HOME/.claude.json` for the default profile, `<config dir>/.claude.json` for the others.
pub fn claude_json_path(home: &Path, config_dir: &Path) -> PathBuf {
    if config_dir == home.join(".claude") {
        home.join(".claude.json")
    } else {
        config_dir.join(".claude.json")
    }
}

fn key_of(kind: &str, parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    hash.update(kind.as_bytes());
    for part in parts {
        hash.update([0]);
        hash.update(part.as_bytes());
    }
    hash.finalize()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The account of a profile whose `.claude.json` says nothing.
pub fn unknown_account(config_dir: &Path, signed_in: bool) -> Account {
    // Components, so that a trailing separator does not change the key.
    let dir: PathBuf = config_dir.components().collect();
    Account {
        key: key_of("dir", &[&dir.to_string_lossy()]),
        plan: None,
        signed_in,
    }
}

fn plan_label(oauth: &serde_json::Map<String, Value>) -> Option<String> {
    let text = |name: &str| oauth.get(name).and_then(Value::as_str);
    let name = match text("organizationType")? {
        "claude_max" => "Max",
        "claude_pro" => "Pro",
        "claude_team" => "Team",
        "claude_enterprise" => "Enterprise",
        _ => return None,
    };
    // e.g. `default_claude_max_20x`
    let multiplier = ["userRateLimitTier", "organizationRateLimitTier"]
        .into_iter()
        .filter_map(text)
        .find_map(|tier| {
            let number = tier.rsplit('_').next()?.strip_suffix('x')?;
            (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then_some(number)
        });
    Some(match multiplier {
        Some(m) => format!("{name} {m}x"),
        None => name.to_string(),
    })
}

/// `None` when the text is not a JSON object (e.g. caught half written).
pub fn parse_account(text: &str, config_dir: &Path) -> Option<Account> {
    let data: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let data = data.as_object()?;
    let Some(oauth) = data.get("oauthAccount").and_then(Value::as_object) else {
        return Some(unknown_account(config_dir, false));
    };
    let id = |name: &str| {
        oauth
            .get(name)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
    };
    let mut account = match id("accountUuid") {
        Some(uuid) => Account {
            key: key_of("account", &[uuid, id("organizationUuid").unwrap_or("")]),
            plan: None,
            signed_in: true,
        },
        None => unknown_account(config_dir, true),
    };
    account.plan = plan_label(oauth);
    Some(account)
}

/// Text of an ordinary file (links are followed: dot files are often linked) of at most `max` bytes.
pub(super) fn read_capped(path: &Path, max: u64) -> std::io::Result<String> {
    use std::io::Read;
    // Checked before opening: opening a pipe would block.
    if !std::fs::metadata(path)?.is_file() {
        return Err(std::io::Error::other("not an ordinary file"));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(max + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(std::io::Error::other("file too large"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) fn read_claude_json(path: &Path) -> std::io::Result<String> {
    read_capped(path, MAX_CLAUDE_JSON_BYTES)
}
