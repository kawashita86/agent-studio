use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use super::account::{claude_json_path, parse_account};
use super::git_bash::{GIT_BASH_ENV, find_git_bash};
use super::reader::{Figure, StatusFile, StatusLimitsReader, merge, parse_status};
use super::settings::*;
use super::*;
use crate::sessions::ClaudeProfile;
use crate::usage::service::ClaudeLimitsLike;
use crate::usage::types::{ClaudeProfileLimits, ProfileStatus};

const NOW: i64 = 1_800_000_000_000;
const H: i64 = 3_600_000;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn status_json(five: Option<(f64, i64)>, seven: Option<(f64, i64)>, api_ms: u64) -> String {
    let window =
        |(used, resets): (f64, i64)| json!({"used_percentage": used, "resets_at": resets / 1000});
    let mut limits = serde_json::Map::new();
    if let Some(w) = five {
        limits.insert("five_hour".into(), window(w));
    }
    if let Some(w) = seven {
        limits.insert("seven_day".into(), window(w));
    }
    let mut root = json!({"session_id": "s", "cost": {"total_api_duration_ms": api_ms}});
    if !limits.is_empty() {
        root["rate_limits"] = Value::Object(limits);
    }
    root.to_string()
}

fn file(five: Option<(f64, i64)>, written_at: i64) -> StatusFile {
    StatusFile {
        figures: [
            five.map(|(used_percent, resets_at)| Figure {
                used_percent,
                resets_at,
            }),
            None,
        ],
        has_rate_limits: five.is_some(),
        responded: true,
        written_at,
    }
}

// ── parsing and merging ─────────────────────────────────────────────────────

#[test]
fn reads_what_claude_code_sends() {
    let text = r#"{"cost":{"total_api_duration_ms":1578},"rate_limits":{
        "five_hour":{"used_percentage":52,"resets_at":1797964200},
        "seven_day":{"used_percentage":34,"resets_at":1798124400},
        "spend_limit":{"used_percentage":1}}}"#;
    let f = parse_status(text, 7).unwrap();
    assert_eq!(
        f.figures[0],
        Some(Figure {
            used_percent: 52.0,
            resets_at: 1_797_964_200_000
        })
    );
    assert_eq!(f.figures[1].unwrap().used_percent, 34.0);
    assert!(f.responded && f.has_rate_limits && f.written_at == 7);
}

#[test]
fn junk_is_skipped_field_by_field() {
    assert_eq!(parse_status("", 0), None);
    assert_eq!(parse_status("[1]", 0), None);
    assert_eq!(parse_status("{\"rate_limits\":", 0), None);
    let f = parse_status(
        r#"{"cost":"x","rate_limits":{"five_hour":{"used_percentage":"1","resets_at":2},
            "seven_day":{"used_percentage":250,"resets_at":1800000000}}}"#,
        0,
    )
    .unwrap();
    assert_eq!(f.figures[0], None);
    assert_eq!(f.figures[1].unwrap().used_percent, 100.0);
    assert!(!f.responded);
    let bom = parse_status("\u{feff}{}", 0).unwrap();
    assert!(!bom.has_rate_limits);
}

#[test]
fn a_stale_rewrite_does_not_lower_the_figure_of_the_same_window() {
    let files = [
        file(Some((60.0, NOW + H)), NOW - 5000),
        // An idle session rewriting old figures, newer file, reset time a little off.
        file(Some((20.0, NOW + H + 60_000)), NOW),
    ];
    let (windows, fetched_at) = merge(&files, "work", NOW);
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].used_percent, 60.0);
    assert_eq!(windows[0].id, "session");
    assert_eq!(windows[0].account, "work");
    assert_eq!(fetched_at, Some(NOW - 5000));
}

#[test]
fn a_new_window_wins_and_expired_ones_are_ignored() {
    let files = [
        file(Some((90.0, NOW + H)), NOW),
        file(Some((3.0, NOW + 5 * H)), NOW - 10),
        file(Some((99.0, NOW - 1)), NOW),
    ];
    let (windows, _) = merge(&files, "a", NOW);
    assert_eq!(windows[0].used_percent, 3.0);
    assert_eq!(windows[0].resets_at, Some(NOW + 5 * H));
    assert_eq!(merge(&files[2..], "a", NOW), (Vec::new(), None));
}

// ── accounts ────────────────────────────────────────────────────────────────

fn claude_json(uuid: &str, org: &str) -> String {
    json!({"oauthAccount": {"accountUuid": uuid, "organizationUuid": org,
        "emailAddress": "someone@example.test", "organizationType": "claude_max",
        "organizationRateLimitTier": "default_claude_max_20x"}})
    .to_string()
}

#[test]
fn the_account_key_hides_the_ids_and_reads_the_plan() {
    let dir = Path::new("/h/.claude-work");
    let a = parse_account(&claude_json("u1", "o1"), dir).unwrap();
    assert_eq!(a.plan.as_deref(), Some("Max 20x"));
    assert!(a.signed_in && a.key.len() == 32 && !a.key.contains("u1"));
    assert_ne!(
        a.key,
        parse_account(&claude_json("u2", "o1"), dir).unwrap().key
    );
    assert_ne!(
        a.key,
        parse_account(&claude_json("u1", "o2"), dir).unwrap().key
    );
    let team = parse_account(
        r#"{"oauthAccount":{"organizationType":"claude_team","userRateLimitTier":"default_raven"}}"#,
        dir,
    )
    .unwrap();
    assert_eq!(team.plan.as_deref(), Some("Team"));
    let none = parse_account("{}", dir).unwrap();
    assert!(!none.signed_in);
    assert_eq!(
        none.key,
        parse_account("{}", Path::new("/h/.claude-work/"))
            .unwrap()
            .key
    );
    assert_eq!(parse_account("{half", dir), None);
}

#[test]
fn the_default_profile_keeps_its_claude_json_in_the_home_folder() {
    let home = Path::new("/h");
    assert_eq!(
        claude_json_path(home, Path::new("/h/.claude")),
        Path::new("/h/.claude.json")
    );
    assert_eq!(
        claude_json_path(home, Path::new("/h/.claude-work")),
        Path::new("/h/.claude-work/.claude.json")
    );
}

// ── settings and commands ───────────────────────────────────────────────────

#[test]
fn the_highest_settings_level_that_sets_a_key_wins() {
    let t = tempfile::tempdir().unwrap();
    let (project, config) = (t.path().join("p"), t.path().join("c"));
    let set = |path: PathBuf, command: &str| {
        write(
            &path,
            &json!({"statusLine": {"type": "command", "command": command, "padding": 2}})
                .to_string(),
        );
    };
    let command = || {
        read_user_settings(Some(&project), &config)
            .status_line
            .map(|v| v["command"].clone())
    };
    assert_eq!(command(), None);
    set(config.join("settings.json"), "profile");
    assert_eq!(command(), Some("profile".into()));
    set(project.join(".claude/settings.json"), "project");
    assert_eq!(command(), Some("project".into()));
    set(project.join(".claude/settings.local.json"), "local");
    assert_eq!(command(), Some("local".into()));
    // A broken file says nothing.
    write(&project.join(".claude/settings.local.json"), "{nope");
    assert_eq!(command(), Some("project".into()));

    write(
        &config.join("settings.json"),
        r#"{"disableAllHooks": true}"#,
    );
    assert!(read_user_settings(Some(&project), &config).hooks_disabled);
    write(
        &project.join(".claude/settings.local.json"),
        r#"{"disableAllHooks": false}"#,
    );
    assert!(!read_user_settings(Some(&project), &config).hooks_disabled);
}

#[test]
fn chooses_how_to_run_on_every_system() {
    let with = |status_line: Option<Value>| UserSettings {
        hooks_disabled: false,
        status_line,
    };
    let none = with(None);
    let own = with(Some(
        json!({"type": "command", "command": "mine", "padding": 1, "future": [1]}),
    ));
    let bash = || Some("C:/Git/bin/bash.exe".to_string());
    let runner = |p: Plan| match p {
        Plan::Inject { runner, .. } => runner,
        Plan::Blocked(r) => panic!("blocked: {r:?}"),
    };

    assert_eq!(
        runner(plan(&none, false, || None)),
        Runner::Sh { user_command: None }
    );
    assert_eq!(
        runner(plan(&own, false, || None)),
        Runner::Sh {
            user_command: Some("mine".into())
        }
    );
    assert_eq!(runner(plan(&none, true, || None)), Runner::PowerShell);
    assert_eq!(runner(plan(&none, true, bash)), Runner::PowerShell);
    assert_eq!(
        runner(plan(&own, true, bash)),
        Runner::GitBash {
            bash: "C:/Git/bin/bash.exe".into(),
            user_command: "mine".into()
        }
    );
    assert_eq!(
        plan(&own, true, || None),
        Plan::Blocked(LimitsReason::OwnStatusLine)
    );
    let Plan::Inject { fields, .. } = plan(&own, false, || None) else {
        panic!("blocked");
    };
    let written: Value =
        serde_json::from_str(&settings_json(fields, "ours".into(), &Map::new())).unwrap();
    assert_eq!(
        written,
        json!({"statusLine": {"type": "command", "command": "ours", "padding": 1, "future": [1]}})
    );

    for odd in [
        json!("x"),
        json!({"type": "static"}),
        json!({"type": "command"}),
        json!({"type": "command", "command": " "}),
    ] {
        assert_eq!(
            plan(&with(Some(odd)), false, || None),
            Plan::Blocked(LimitsReason::OwnStatusLine)
        );
    }
    let off = UserSettings {
        hooks_disabled: true,
        status_line: None,
    };
    assert_eq!(
        plan(&off, false, || None),
        Plan::Blocked(LimitsReason::HooksDisabled)
    );
}

#[test]
fn finds_git_bash_only_in_sure_places() {
    let env = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    };
    let find =
        |env: &HashMap<String, String>, files: &[&str]| find_git_bash(env, |p| files.contains(&p));
    let set = env(&[(GIT_BASH_ENV, r"D:\tools\bash.exe")]);
    assert_eq!(
        find(&set, &["D:/tools/bash.exe"]).as_deref(),
        Some("D:/tools/bash.exe")
    );
    // A broken or WSL setting is not guessed around.
    assert_eq!(find(&set, &[]), None);
    let wsl = env(&[(GIT_BASH_ENV, r"C:\Windows\System32\bash.exe")]);
    assert_eq!(find(&wsl, &["C:/Windows/System32/bash.exe"]), None);

    for dir in [r"C:\G\cmd", r"C:\G\bin", r"C:\G\mingw64\bin"] {
        let path = env(&[("Path", dir)]);
        let git = format!("{}/git.exe", dir.replace('\\', "/"));
        assert_eq!(
            find(&path, &[&git, "C:/G/bin/bash.exe"]).as_deref(),
            Some("C:/G/bin/bash.exe"),
            "{dir}"
        );
    }
    // WSL's bash is never Git Bash.
    let system = env(&[("PATH", r"C:\Windows\System32")]);
    assert_eq!(find(&system, &["C:/Windows/System32/bash.exe"]), None);

    let standard = env(&[
        ("ProgramFiles", r"C:\Program Files"),
        ("LOCALAPPDATA", r"C:\Users\x\AppData\Local"),
    ]);
    let user_install = "C:/Users/x/AppData/Local/Programs/Git/bin/bash.exe";
    assert_eq!(
        find(&standard, &[user_install]).as_deref(),
        Some(user_install)
    );
}

#[test]
fn quotes_paths_and_the_user_command() {
    assert_eq!(
        unix_command("/a b/s.sh", "/a b/o.json", Some("echo 'hi' \"$X\"")),
        r#"sh '/a b/s.sh' '/a b/o.json' 'echo '\''hi'\'' "$X"'"#
    );
    assert_eq!(
        git_bash_command(
            r"C:\Program Files\Git\bin\bash.exe",
            r"C:\a b\s.sh",
            r"C:\a b\o",
            "x"
        ),
        "'C:/Program Files/Git/bin/bash.exe' 'C:/a b/s.sh' 'C:/a b/o' 'x'"
    );
    assert_eq!(
        windows_command(r"C:\a b\s.ps1", r"C:\a b\o.json").unwrap(),
        "powershell -NoProfile -ExecutionPolicy Bypass -File \"C:/a b/s.ps1\" \"C:/a b/o.json\""
    );
    for bad in ["C:\\a$b\\s", "C:\\a`b\\s", "C:\\a\"b\\s"] {
        assert_eq!(windows_command(bad, "o"), None);
    }
}

// ── launching and reading ───────────────────────────────────────────────────

struct Rig {
    _dir: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    status: std::sync::Arc<ClaudeStatusLine>,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("ho me");
    let project = dir.path().join("pro ject");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let status = std::sync::Arc::new(ClaudeStatusLine::new(
        dir.path().join("da ta's/claude-status"),
        home.clone(),
    ));
    status.install().unwrap();
    Rig {
        _dir: dir,
        home,
        project,
        status,
    }
}

impl Rig {
    fn spawn(&self, id: &str, config: &Path) -> Vec<String> {
        self.status.spawn_args(
            id,
            self.project.to_str().unwrap(),
            config,
            &HashMap::new(),
            &Map::new(),
        )
    }

    fn save(&self, config: &Path, name: &str, text: &str) {
        let key = self.status.account(config).key;
        write(&self.status.dir().join(key).join(name), text);
    }

    fn read(&self, profiles: &[(&str, &Path, bool)]) -> Vec<ClaudeProfileLimits> {
        let profiles: Vec<ClaudeProfile> = profiles
            .iter()
            .map(|(label, dir, is_default)| ClaudeProfile {
                config_dir: dir.to_string_lossy().into_owned(),
                label: (*label).to_string(),
                is_default: *is_default,
            })
            .collect();
        StatusLimitsReader::new(
            self.status.clone(),
            Box::new(move || profiles.clone()),
            Box::new(|| NOW),
        )
        .refresh()
    }
}

#[test]
fn a_spawn_writes_only_the_status_line_and_removal_deletes_it() {
    let r = rig();
    let config = r.home.join(".claude");
    let args = r.spawn("agent-1", &config);
    assert_eq!(args[0], "--settings");
    let written: Value = serde_json::from_str(&std::fs::read_to_string(&args[1]).unwrap()).unwrap();
    assert_eq!(written.as_object().unwrap().len(), 1);
    assert_eq!(written["statusLine"]["type"], "command");
    r.status.forget("agent-1");
    assert!(!Path::new(&args[1]).exists());

    // Ids cannot leave the folder.
    let args = r.spawn("../../x", &config);
    assert_eq!(Path::new(&args[1]).parent(), Some(r.status.dir()));
}

#[cfg(unix)]
#[test]
fn what_is_written_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let r = rig();
    let args = r.spawn("a", &r.home.join(".claude"));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(Path::new(&args[1])), 0o600);
    assert_eq!(mode(&r.status.dir().join("status.sh")), 0o600);
    assert_eq!(mode(r.status.dir()), 0o700);
}

#[test]
fn install_removes_old_files_and_leftovers_and_writes_lf_scripts() {
    let r = rig();
    let account = r.status.dir().join("k");
    write(&account.join("old.json"), "{}");
    write(&account.join("new.json"), "{}");
    write(&account.join("new.json.12.tmp"), "{");
    let old = SystemTime::now() - Duration::from_secs(9 * 24 * 3600);
    std::fs::File::options()
        .write(true)
        .open(account.join("old.json"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    r.status.install().unwrap();
    let left: Vec<_> = std::fs::read_dir(&account)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["new.json"]);
    let script = std::fs::read_to_string(r.status.dir().join("status.sh")).unwrap();
    assert!(!script.contains('\r'));
}

#[test]
fn shows_each_profile_with_its_status() {
    let r = rig();
    let default = r.home.join(".claude");
    let work = r.home.join(".claude-work");
    let api = r.home.join(".claude-api");
    let off = r.home.join(".claude-off");
    let out = r.home.join(".claude-out");
    write(&r.home.join(".claude.json"), &claude_json("u1", "o"));
    write(&work.join(".claude.json"), &claude_json("u2", "o"));
    write(&api.join(".claude.json"), &claude_json("u3", "o"));
    write(&off.join(".claude.json"), &claude_json("u4", "o"));
    write(&off.join("settings.json"), r#"{"disableAllHooks": true}"#);
    std::fs::create_dir_all(&out).unwrap();
    r.save(
        &default,
        "a.json",
        &status_json(Some((12.0, NOW + H)), Some((40.0, NOW + 9 * H)), 5),
    );
    r.save(&default, "bad.json", "{");
    r.save(&default, "huge.json", &" ".repeat(300 * 1024));
    r.save(&work, "b.json", &status_json(None, None, 0));
    r.save(&api, "c.json", &status_json(None, None, 900));

    let got = r.read(&[
        ("default", &default, true),
        ("work", &work, false),
        ("api", &api, false),
        ("off", &off, false),
        ("out", &out, false),
    ]);
    let summary: Vec<_> = got.iter().map(|p| (p.status, p.reason)).collect();
    use LimitsReason::*;
    use ProfileStatus::*;
    assert_eq!(
        summary,
        [
            (Ok, None),
            (Unavailable, Some(Waiting)),
            (Unavailable, Some(NoPlanLimits)),
            (Unavailable, Some(HooksDisabled)),
            (NotSignedIn, None),
        ]
    );
    let ids: Vec<_> = got[0].windows.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(ids, ["session", "weekly"]);
    assert_eq!(got[0].plan.as_deref(), Some("Max 20x"));
    assert!(got[0].fetched_at.is_some());
}

#[test]
fn one_account_is_shown_once_and_a_switch_of_account_does_not_mix_figures() {
    let r = rig();
    let default = r.home.join(".claude");
    let work = r.home.join(".claude-work");
    write(&r.home.join(".claude.json"), &claude_json("u1", "o"));
    write(&work.join(".claude.json"), &claude_json("u1", "o"));
    r.save(
        &work,
        "a.json",
        &status_json(Some((12.0, NOW + H)), None, 5),
    );
    let both = [("work", work.as_path(), false), ("default", &default, true)];
    let got = r.read(&both);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].account, "default");
    assert_eq!(got[0].windows[0].used_percent, 12.0);

    // The default profile signs in to another account: its figures are not the old ones.
    write(
        &r.home.join(".claude.json"),
        &claude_json("another-user", "o"),
    );
    let got = r.read(&both);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].windows.len(), 1);
    assert!(got[1].windows.is_empty());
}

#[test]
fn an_own_status_line_that_blocks_a_spawn_is_reported() {
    let r = rig();
    let config = r.home.join(".claude");
    write(&r.home.join(".claude.json"), &claude_json("u1", "o"));
    write(
        &r.project.join(".claude/settings.json"),
        r#"{"statusLine": {"type": "other"}}"#,
    );
    assert!(r.spawn("a", &config).is_empty());
    let got = r.read(&[("default", &config, true)]);
    assert_eq!(got[0].reason, Some(LimitsReason::OwnStatusLine));
}

// ── the real scripts ────────────────────────────────────────────────────────

/// The command Claude Code would run for an agent of this rig.
fn command_of(r: &Rig) -> (String, PathBuf) {
    let config = r.home.join(".claude");
    let args = r.status.spawn_args(
        "a",
        r.project.to_str().unwrap(),
        &config,
        &crate::agents::env::process_env(),
        &Map::new(),
    );
    let settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&args[1]).unwrap()).unwrap();
    let command = settings["statusLine"]["command"].as_str().unwrap();
    let out = r
        .status
        .dir()
        .join(r.status.account(&config).key)
        .join("a.json");
    (command.to_string(), out)
}

fn run(mut command: Command, input: &str, cwd: &Path) -> (Option<i32>, String) {
    use std::io::Write;
    let mut child = command
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

const INPUT: &str = r#"{"session_id":"s","note":"it's \"quoted\" $HOME `x` \\n é","n":1}"#;

fn user_status_line(r: &Rig, command: &str) {
    write(
        &r.home.join(".claude/settings.json"),
        &json!({"statusLine": {"type": "command", "command": command}}).to_string(),
    );
}

#[cfg(unix)]
mod unix {
    use super::*;

    fn sh(command: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", command]);
        c
    }

    #[test]
    fn saves_the_input_and_prints_nothing() {
        let r = rig();
        let (command, out) = command_of(&r);
        assert_eq!(
            run(sh(&command), INPUT, &r.project),
            (Some(0), String::new())
        );
        assert_eq!(std::fs::read_to_string(&out).unwrap(), format!("{INPUT}\n"));
        assert_eq!(std::fs::read_dir(out.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn runs_the_user_command_with_the_same_input_folder_and_exit_code() {
        let r = rig();
        user_status_line(&r, r#"printf '%s|' "it's $((1+1))"; cat; pwd; exit 3"#);
        let (command, out) = command_of(&r);
        let (code, stdout) = run(sh(&command), INPUT, &r.project);
        assert_eq!(code, Some(3));
        let cwd = std::fs::canonicalize(&r.project).unwrap();
        let expected_start = format!("it's 2|{INPUT}\n");
        assert!(stdout.starts_with(&expected_start), "{stdout}");
        let shown = stdout[expected_start.len()..].trim_end();
        assert_eq!(std::fs::canonicalize(shown).unwrap(), cwd);
        assert_eq!(std::fs::read_to_string(&out).unwrap(), format!("{INPUT}\n"));
    }

    #[test]
    fn the_user_command_still_runs_when_saving_fails() {
        let r = rig();
        user_status_line(&r, "cat");
        let (command, out) = command_of(&r);
        // A folder where the file should go: fails for every user, root included.
        std::fs::remove_dir_all(out.parent().unwrap()).unwrap();
        assert_eq!(
            run(sh(&command), INPUT, &r.project),
            (Some(0), format!("{INPUT}\n"))
        );
        assert!(!out.exists());
    }
}

/// These run in CI only.
#[cfg(windows)]
mod windows {
    use super::*;

    #[test]
    fn the_powershell_command_saves_the_input() {
        let r = rig();
        let (command, out) = command_of(&r);
        assert!(command.starts_with("powershell "), "{command}");
        let input = r#"{"note":"é","n":1}"#;
        let mut ps = Command::new("powershell");
        ps.args(["-NoProfile", "-Command", &command]);
        assert_eq!(run(ps, input, &r.project).0, Some(0));
        assert_eq!(std::fs::read(&out).unwrap(), input.as_bytes());

        if let Some(bash) = find_git_bash(&crate::agents::env::process_env(), |p| {
            Path::new(p).is_file()
        }) {
            std::fs::remove_file(&out).unwrap();
            let mut sh = Command::new(bash);
            sh.args(["-c", &command]);
            assert_eq!(run(sh, input, &r.project).0, Some(0));
            assert_eq!(std::fs::read(&out).unwrap(), input.as_bytes());
        }
    }

    #[test]
    fn git_bash_keeps_the_user_status_line() {
        let Some(bash) = find_git_bash(&crate::agents::env::process_env(), |p| {
            Path::new(p).is_file()
        }) else {
            return;
        };
        let r = rig();
        user_status_line(&r, "printf 'mine|'; cat; exit 3");
        let (command, out) = command_of(&r);
        let mut sh = Command::new(bash);
        sh.args(["-c", &command]);
        assert_eq!(
            run(sh, INPUT, &r.project),
            (Some(3), format!("mine|{INPUT}\n"))
        );
        assert_eq!(std::fs::read_to_string(&out).unwrap(), format!("{INPUT}\n"));
    }
}
