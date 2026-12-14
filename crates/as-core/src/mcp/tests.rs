use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use serde_json::{Value, json};

use super::jsonedit::{parse_value, read_value};
use super::*;

fn write(p: &Path, s: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, s).unwrap();
}

struct Fx {
    _d: tempfile::TempDir,
    opts: McpScanOptions,
    project: PathBuf,
    backups: PathBuf,
}

fn fixture() -> Fx {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    let project = d.path().join("proj");
    let opts = McpScanOptions::under(&home);
    let p = project.to_string_lossy().into_owned();
    write(
        &home.join(".claude.json"),
        &serde_json::to_string_pretty(&json!({
            "numStartups": 3,
            "mcpServers": {
                "tokensave": { "command": "/usr/bin/tokensave", "args": ["serve"] },
                "github": { "type": "http", "url": "https://api.githubcopilot.com/mcp/", "headers": { "Authorization": "Bearer ghp_secret" } }
            },
            "projects": {
                p.clone(): {
                    "allowedTools": [],
                    "mcpServers": { "playwright": { "type": "stdio", "command": "npx", "args": ["@playwright/mcp@latest"] } },
                    "disabledMcpServers": ["github"],
                    "enabledMcpjsonServers": ["postgres"]
                }
            }
        }))
        .unwrap(),
    );
    write(
        &home.join(".claude").join("settings.json"),
        r#"{ "permissions": { "allow": ["Bash(ls)"], "deny": ["mcp__tokensave__delete", "Bash(rm)"] }, "enabledPlugins": { "lsp@market": true, "off@market": false } }"#,
    );
    let plugin = d.path().join("plugin-install");
    write(
        &plugin.join(".mcp.json"),
        r#"{ "mcpServers": { "ra": { "command": "ra-mcp" } } }"#,
    );
    write(
        &home
            .join(".claude")
            .join("plugins")
            .join("installed_plugins.json"),
        &format!(
            r#"{{ "plugins": {{ "lsp@market": [{{ "installPath": {} }}], "off@market": [{{ "installPath": "/nowhere" }}] }} }}"#,
            serde_json::to_string(&plugin).unwrap()
        ),
    );
    write(
        &project.join(".mcp.json"),
        r#"{ "mcpServers": { "postgres": { "command": "npx", "args": ["-y", "@modelcontextprotocol/server-postgres"], "env": { "PGPASSWORD": "hunter2" } }, "redis": { "command": "redis-mcp" } } }"#,
    );
    write(
        &home.join(".codex").join("config.toml"),
        "model = \"gpt-5\"\n\n# my servers\n[mcp_servers.tokensave]\ncommand = \"tokensave\"\nargs = [\"serve\"]\n\n[mcp_servers.github]\nurl = \"https://api.githubcopilot.com/mcp/\"\nbearer_token_env_var = \"GITHUB_PAT\"\ndisabled_tools = [\"merge_pull_request\"]\n\n[mcp_servers.context7]\nurl = \"https://mcp.context7.com/mcp\"\nenabled = false\n",
    );
    write(
        &home.join(".config").join("opencode").join("opencode.jsonc"),
        "{\n  // OpenCode config\n  \"$schema\": \"https://opencode.ai/config.json\",\n  \"mcp\": {\n    \"github\": { \"type\": \"remote\", \"url\": \"https://api.githubcopilot.com/mcp/\", \"headers\": { \"Authorization\": \"Bearer {env:GITHUB_TOKEN}\" } },\n    \"old\": { \"type\": \"local\", \"command\": [\"old-mcp\", \"--x\"], \"enabled\": false },\n  },\n  \"tools\": { \"github_delete_file\": false },\n}\n",
    );
    let backups = d.path().join("backups");
    Fx {
        _d: d,
        opts,
        project,
        backups,
    }
}

fn names(inv: &McpInventory, provider: ProviderId) -> Vec<(String, McpScope, bool)> {
    let mut v: Vec<_> = inv
        .entries
        .iter()
        .filter(|e| e.provider == provider)
        .map(|e| (e.name.clone(), e.scope, e.enabled))
        .collect();
    v.sort();
    v
}

fn by_name<'a>(inv: &'a McpInventory, provider: ProviderId, name: &str) -> &'a McpEntry {
    inv.entries
        .iter()
        .find(|e| e.provider == provider && e.name == name)
        .unwrap()
}

#[test]
fn scans_every_cli_and_scope() {
    let fx = fixture();
    let inv = scan(&fx.opts, Some(&fx.project));
    assert_eq!(
        names(&inv, ProviderId::Claude),
        [
            ("github".into(), McpScope::User, false),
            ("playwright".into(), McpScope::Local, true),
            ("plugin:lsp:ra".into(), McpScope::Plugin, true),
            ("postgres".into(), McpScope::Project, true),
            ("redis".into(), McpScope::Project, false),
            ("tokensave".into(), McpScope::User, true),
        ]
    );
    let redis = by_name(&inv, ProviderId::Claude, "redis");
    assert_eq!(redis.approval, Some(McpApproval::Pending));
    assert_eq!(
        by_name(&inv, ProviderId::Claude, "postgres").approval,
        Some(McpApproval::Approved)
    );
    assert!(by_name(&inv, ProviderId::Claude, "plugin:lsp:ra").read_only);
    assert_eq!(
        by_name(&inv, ProviderId::Claude, "tokensave").disabled_tools,
        ["delete"]
    );
    assert_eq!(
        names(&inv, ProviderId::Codex),
        [
            ("context7".into(), McpScope::User, false),
            ("github".into(), McpScope::User, true),
            ("tokensave".into(), McpScope::User, true),
        ]
    );
    let gh = by_name(&inv, ProviderId::Codex, "github");
    assert_eq!(
        (gh.spec.transport, gh.spec.bearer_token_env_var.as_str()),
        (McpTransport::Http, "GITHUB_PAT")
    );
    assert_eq!(gh.disabled_tools, ["merge_pull_request"]);
    assert_eq!(
        names(&inv, ProviderId::Opencode),
        [
            ("github".into(), McpScope::User, true),
            ("old".into(), McpScope::User, false)
        ]
    );
    let old = by_name(&inv, ProviderId::Opencode, "old");
    assert_eq!(
        (old.spec.command.as_str(), old.spec.args.as_slice()),
        ("old-mcp", ["--x".to_string()].as_slice())
    );
    assert_eq!(
        by_name(&inv, ProviderId::Opencode, "github").disabled_tools,
        ["delete_file"]
    );
    // The same server in two CLIs has the same identity, wherever the binary lives.
    assert_eq!(
        by_name(&inv, ProviderId::Claude, "tokensave").identity,
        by_name(&inv, ProviderId::Codex, "tokensave").identity
    );
    assert_eq!(
        by_name(&inv, ProviderId::Claude, "github").identity,
        by_name(&inv, ProviderId::Opencode, "github").identity
    );
    // Without a project only user/plugin scopes remain.
    let global = scan(&fx.opts, None);
    assert!(
        global
            .entries
            .iter()
            .all(|e| matches!(e.scope, McpScope::User | McpScope::Plugin))
    );
    assert!(
        global
            .entries
            .iter()
            .filter(|e| e.provider == ProviderId::Claude)
            .all(|e| e.enabled)
    );
}

#[test]
fn masks_secrets_for_the_gui() {
    let fx = fixture();
    let inv = scan(&fx.opts, Some(&fx.project)).masked();
    let gh = by_name(&inv, ProviderId::Claude, "github");
    assert_eq!(gh.spec.headers["Authorization"], "Bearer ••••••");
    assert!(gh.masked);
    assert_eq!(
        by_name(&inv, ProviderId::Claude, "postgres").spec.env["PGPASSWORD"],
        "••••••"
    );
    // References stay readable.
    assert_eq!(
        by_name(&inv, ProviderId::Opencode, "github").spec.headers["Authorization"],
        "Bearer {env:GITHUB_TOKEN}"
    );
    assert_eq!(
        mask_url("https://x.dev/mcp?api_key=abc&mode=1"),
        "https://x.dev/mcp?api_key=••••••&mode=1"
    );
    let s = mask_spec(&McpServerSpec {
        args: vec![
            "--api-key".into(),
            "k".into(),
            "--token=t".into(),
            "--port".into(),
            "3".into(),
        ],
        ..Default::default()
    });
    assert_eq!(
        s.args,
        ["--api-key", "••••••", "--token=••••••", "--port", "3"]
    );
}

fn op_add(name: &str, spec: McpServerSpec, targets: Vec<McpTarget>, project: &Path) -> McpOp {
    McpOp::Add {
        draft: McpDraft {
            name: name.into(),
            spec,
        },
        targets,
        project_dir: project.to_string_lossy().into_owned(),
        overwrite: false,
    }
}

fn target(provider: ProviderId, scope: McpScope) -> McpTarget {
    McpTarget {
        provider,
        scope,
        config_dir: String::new(),
    }
}

#[test]
fn adds_to_every_cli_keeping_the_rest_of_the_files() {
    let fx = fixture();
    let spec = McpServerSpec {
        transport: McpTransport::Http,
        url: "https://mcp.sentry.dev/mcp".into(),
        bearer_token_env_var: "SENTRY_TOKEN".into(),
        ..Default::default()
    };
    let op = op_add(
        "sentry",
        spec,
        vec![
            target(ProviderId::Claude, McpScope::User),
            target(ProviderId::Codex, McpScope::User),
            target(ProviderId::Opencode, McpScope::User),
            target(ProviderId::Codex, McpScope::Project),
        ],
        &fx.project,
    );
    let planned = plan(&fx.opts, &op).unwrap();
    assert_eq!(planned.changes.len(), 4);
    assert!(
        planned
            .changes
            .iter()
            .any(|c| c.created && c.path.ends_with("config.toml"))
    );
    // Planning writes nothing.
    assert!(!fx.project.join(".codex").exists());

    let applied = apply(&fx.opts, &fx.backups, &op).unwrap();
    assert!(!applied.change_id.is_empty());
    let home = &fx.opts.home;
    let claude: Value = read_value(&home.join(".claude.json")).unwrap().unwrap();
    assert_eq!(
        claude["mcpServers"]["sentry"]["headers"]["Authorization"],
        "Bearer ${SENTRY_TOKEN}"
    );
    assert_eq!(claude["numStartups"], 3);
    let codex = std::fs::read_to_string(home.join(".codex").join("config.toml")).unwrap();
    assert!(codex.contains("# my servers"));
    assert!(codex.contains("model = \"gpt-5\""));
    assert!(codex.contains("[mcp_servers.sentry]\nurl = \"https://mcp.sentry.dev/mcp\"\nbearer_token_env_var = \"SENTRY_TOKEN\""));
    let oc = std::fs::read_to_string(home.join(".config/opencode/opencode.jsonc")).unwrap();
    assert!(oc.contains("// OpenCode config"));
    assert_eq!(
        parse_value(&oc).unwrap()["mcp"]["sentry"]["headers"]["Authorization"],
        "Bearer {env:SENTRY_TOKEN}"
    );
    assert!(fx.project.join(".codex").join("config.toml").exists());

    // The same name again is refused per target, unless overwriting.
    let again = apply(&fx.opts, &fx.backups, &op);
    assert!(matches!(again, Err(McpError::Invalid(_))));

    // Undo puts everything back and removes the created file.
    undo(&fx.backups, &applied.change_id).unwrap();
    assert!(
        read_value(&home.join(".claude.json")).unwrap().unwrap()["mcpServers"]
            .get("sentry")
            .is_none()
    );
    assert!(
        !std::fs::read_to_string(home.join(".codex").join("config.toml"))
            .unwrap()
            .contains("sentry")
    );
    assert!(!fx.project.join(".codex").join("config.toml").exists());
    assert!(undo(&fx.backups, &applied.change_id).is_err());
    assert!(undo(&fx.backups, "../etc").is_err());
}

#[test]
fn copy_toggle_and_remove() {
    let fx = fixture();
    let p = fx.project.to_string_lossy().into_owned();
    let inv = scan(&fx.opts, Some(&fx.project));
    let pw = by_name(&inv, ProviderId::Claude, "playwright").id.clone();

    // Copy a Claude local server to OpenCode's project config (new file) with its real values.
    let postgres = by_name(&inv, ProviderId::Claude, "postgres").id.clone();
    apply(
        &fx.opts,
        &fx.backups,
        &McpOp::CopyTo {
            entry_id: postgres,
            targets: vec![target(ProviderId::Opencode, McpScope::Project)],
            project_dir: p.clone(),
            overwrite: false,
        },
    )
    .unwrap();
    let oc = read_value(&fx.project.join("opencode.json"))
        .unwrap()
        .unwrap();
    assert_eq!(
        oc["mcp"]["postgres"]["command"],
        json!(["npx", "-y", "@modelcontextprotocol/server-postgres"])
    );
    assert_eq!(
        oc["mcp"]["postgres"]["environment"]["PGPASSWORD"],
        "hunter2"
    );
    assert_eq!(oc["$schema"], "https://opencode.ai/config.json");

    // Claude: turning a server off is per project.
    apply(
        &fx.opts,
        &fx.backups,
        &McpOp::SetEnabled {
            entry_id: pw.clone(),
            enabled: false,
            project_dir: p.clone(),
        },
    )
    .unwrap();
    let inv = scan(&fx.opts, Some(&fx.project));
    assert!(!by_name(&inv, ProviderId::Claude, "playwright").enabled);
    assert!(
        by_name(&inv, ProviderId::Claude, "github")
            .spec
            .url
            .contains("github")
    );
    // Approving a project server.
    let redis = by_name(&inv, ProviderId::Claude, "redis").id.clone();
    apply(
        &fx.opts,
        &fx.backups,
        &McpOp::SetEnabled {
            entry_id: redis,
            enabled: true,
            project_dir: p.clone(),
        },
    )
    .unwrap();
    let inv = scan(&fx.opts, Some(&fx.project));
    assert_eq!(
        by_name(&inv, ProviderId::Claude, "redis").approval,
        Some(McpApproval::Approved)
    );
    // A user server needs a project to be turned off in Claude.
    let ts = by_name(&inv, ProviderId::Claude, "tokensave").id.clone();
    assert!(matches!(
        plan(
            &fx.opts,
            &McpOp::SetEnabled {
                entry_id: ts.clone(),
                enabled: false,
                project_dir: String::new()
            }
        ),
        Err(McpError::NeedsProject)
    ));

    // Codex and OpenCode have a real switch.
    let cx = by_name(&inv, ProviderId::Codex, "context7").id.clone();
    apply(
        &fx.opts,
        &fx.backups,
        &McpOp::SetEnabled {
            entry_id: cx,
            enabled: true,
            project_dir: p.clone(),
        },
    )
    .unwrap();
    let old = by_name(&inv, ProviderId::Opencode, "old").id.clone();
    apply(
        &fx.opts,
        &fx.backups,
        &McpOp::SetEnabled {
            entry_id: old,
            enabled: true,
            project_dir: p.clone(),
        },
    )
    .unwrap();
    let inv = scan(&fx.opts, Some(&fx.project));
    assert!(by_name(&inv, ProviderId::Codex, "context7").enabled);
    assert!(by_name(&inv, ProviderId::Opencode, "old").enabled);

    // Tools, per CLI.
    apply(
        &fx.opts,
        &fx.backups,
        &McpOp::SetToolEnabled {
            entry_id: ts.clone(),
            tool: "delete".into(),
            enabled: true,
            project_dir: p.clone(),
        },
    )
    .unwrap();
    apply(
        &fx.opts,
        &fx.backups,
        &McpOp::SetToolEnabled {
            entry_id: ts,
            tool: "wipe".into(),
            enabled: false,
            project_dir: p.clone(),
        },
    )
    .unwrap();
    let gh_cx = by_name(&inv, ProviderId::Codex, "github").id.clone();
    apply(
        &fx.opts,
        &fx.backups,
        &McpOp::SetToolEnabled {
            entry_id: gh_cx,
            tool: "merge_pull_request".into(),
            enabled: true,
            project_dir: p.clone(),
        },
    )
    .unwrap();
    let gh_oc = by_name(&inv, ProviderId::Opencode, "github").id.clone();
    apply(
        &fx.opts,
        &fx.backups,
        &McpOp::SetToolEnabled {
            entry_id: gh_oc,
            tool: "create_issue".into(),
            enabled: false,
            project_dir: p.clone(),
        },
    )
    .unwrap();
    let inv = scan(&fx.opts, Some(&fx.project));
    assert_eq!(
        by_name(&inv, ProviderId::Claude, "tokensave").disabled_tools,
        ["wipe"]
    );
    assert!(
        by_name(&inv, ProviderId::Codex, "github")
            .disabled_tools
            .is_empty()
    );
    let mut oc_denied = by_name(&inv, ProviderId::Opencode, "github")
        .disabled_tools
        .clone();
    oc_denied.sort();
    assert_eq!(oc_denied, ["create_issue", "delete_file"]);
    let settings = read_value(&fx.opts.home.join(".claude/settings.json"))
        .unwrap()
        .unwrap();
    assert_eq!(
        settings["permissions"]["deny"],
        json!(["Bash(rm)", "mcp__tokensave__wipe"])
    );
    assert_eq!(settings["permissions"]["allow"], json!(["Bash(ls)"]));

    // Remove from several CLIs at once; plugins are read only.
    let ids: Vec<String> = inv
        .entries
        .iter()
        .filter(|e| e.name == "github" && e.provider != ProviderId::Claude)
        .map(|e| e.id.clone())
        .collect();
    apply(
        &fx.opts,
        &fx.backups,
        &McpOp::Remove {
            entry_ids: ids,
            project_dir: p.clone(),
        },
    )
    .unwrap();
    let inv = scan(&fx.opts, Some(&fx.project));
    assert_eq!(inv.entries.iter().filter(|e| e.name == "github").count(), 1);
    let plugin = by_name(&inv, ProviderId::Claude, "plugin:lsp:ra")
        .id
        .clone();
    assert!(matches!(
        plan(
            &fx.opts,
            &McpOp::Remove {
                entry_ids: vec![plugin],
                project_dir: p
            }
        ),
        Err(McpError::ReadOnly(_))
    ));
}

#[test]
fn opencode_v2_layout_is_respected() {
    let d = tempfile::tempdir().unwrap();
    let opts = McpScanOptions::under(d.path());
    let file = d.path().join(".config/opencode/opencode.json");
    write(
        &file,
        r#"{ "mcp": { "servers": { "a": { "type": "local", "command": ["a-mcp"], "disabled": true } } } }"#,
    );
    let inv = scan(&opts, None);
    let a = by_name(&inv, ProviderId::Opencode, "a");
    assert!(!a.enabled);
    let backups = d.path().join("b");
    apply(
        &opts,
        &backups,
        &McpOp::SetEnabled {
            entry_id: a.id.clone(),
            enabled: true,
            project_dir: String::new(),
        },
    )
    .unwrap();
    apply(
        &opts,
        &backups,
        &McpOp::SetToolEnabled {
            entry_id: a.id.clone(),
            tool: "t".into(),
            enabled: false,
            project_dir: String::new(),
        },
    )
    .unwrap();
    let op = op_add(
        "b",
        McpServerSpec {
            command: "b-mcp".into(),
            ..Default::default()
        },
        vec![target(ProviderId::Opencode, McpScope::User)],
        Path::new(""),
    );
    apply(&opts, &backups, &op).unwrap();
    let v = read_value(&file).unwrap().unwrap();
    assert!(v["mcp"]["servers"]["a"].get("disabled").is_none());
    assert_eq!(v["mcp"]["servers"]["b"]["command"], json!(["b-mcp"]));
    assert_eq!(
        v["permissions"],
        json!([{ "action": "a_t", "resource": "*", "effect": "deny" }])
    );
    assert_eq!(
        by_name(&scan(&opts, None), ProviderId::Opencode, "a").disabled_tools,
        ["t"]
    );
}

#[test]
fn validation_and_unsupported_targets() {
    let fx = fixture();
    let bad = op_add(
        "bad name!",
        McpServerSpec {
            command: "x".into(),
            ..Default::default()
        },
        vec![target(ProviderId::Claude, McpScope::User)],
        &fx.project,
    );
    assert!(matches!(plan(&fx.opts, &bad), Err(McpError::Invalid(_))));
    let no_url = op_add(
        "x",
        McpServerSpec {
            transport: McpTransport::Http,
            url: "ftp://x".into(),
            ..Default::default()
        },
        vec![target(ProviderId::Claude, McpScope::User)],
        &fx.project,
    );
    assert!(plan(&fx.opts, &no_url).is_err());
    // SSE: Claude yes, Codex no (a warning, the rest is written).
    let sse = op_add(
        "events",
        McpServerSpec {
            transport: McpTransport::Sse,
            url: "https://x.dev/sse".into(),
            ..Default::default()
        },
        vec![
            target(ProviderId::Claude, McpScope::User),
            target(ProviderId::Codex, McpScope::User),
        ],
        &fx.project,
    );
    let p = plan(&fx.opts, &sse).unwrap();
    assert_eq!(p.changes.len(), 1);
    assert_eq!(p.warnings.len(), 1);
    // An unknown Claude profile is refused.
    let other = op_add(
        "x",
        McpServerSpec {
            command: "x".into(),
            ..Default::default()
        },
        vec![McpTarget {
            provider: ProviderId::Claude,
            scope: McpScope::User,
            config_dir: "/elsewhere".into(),
        }],
        &fx.project,
    );
    assert!(plan(&fx.opts, &other).is_err());
}

#[test]
fn backups_are_pruned() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..5 {
        std::fs::create_dir_all(d.path().join(format!("2026010100000{i}-aaaa"))).unwrap();
    }
    prune_backups(d.path(), 2);
    let mut left: Vec<_> = std::fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["20260101000003-aaaa", "20260101000004-aaaa"]);
}
