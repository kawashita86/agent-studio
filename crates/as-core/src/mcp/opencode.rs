//! OpenCode: the `mcp` object of `opencode.json(c)`, global (`~/.config/opencode/`) and per project
//! (`<project>/opencode.json(c)`, `<project>/.opencode/opencode.json(c)`). Two layouts exist:
//! V1 `mcp.<name>` with `enabled`, V2 `mcp.servers.<name>` with `disabled`; both are read, and writes
//! follow the layout the file already uses (V1 for a new file). Tools are turned off with the V1
//! `tools` map (`"<server>_<tool>": false`) or V2 `permissions` deny rules.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::apply::Writes;
use super::jsonedit::read_value;
use super::*;

const FILE_NAMES: [&str; 2] = ["opencode.jsonc", "opencode.json"];

fn first_existing(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    names.iter().map(|n| dir.join(n)).find(|p| p.is_file())
}

pub(super) fn user_file(opts: &McpScanOptions) -> PathBuf {
    first_existing(
        &opts.opencode_config_dir,
        &["opencode.jsonc", "opencode.json", "config.json"],
    )
    .unwrap_or_else(|| opts.opencode_config_dir.join("opencode.json"))
}

/// The project files that exist (root first), or the root `opencode.json` to create.
fn project_files(project: &Path) -> Vec<PathBuf> {
    [project.to_path_buf(), project.join(".opencode")]
        .iter()
        .filter_map(|d| first_existing(d, &FILE_NAMES))
        .collect()
}

pub(super) fn project_write_file(project: &Path) -> PathBuf {
    project_files(project)
        .into_iter()
        .next()
        .unwrap_or_else(|| project.join("opencode.json"))
}

/// V2 layout: `mcp.servers` is the map of servers (not a V1 server that happens to be named `servers`).
fn is_v2(root: &Value) -> bool {
    root.get("mcp")
        .and_then(|m| m.get("servers"))
        .and_then(Value::as_object)
        .is_some_and(|s| {
            !s.contains_key("type") && !s.contains_key("command") && !s.contains_key("url")
        })
}

fn servers_path(v2: bool) -> Vec<&'static str> {
    if v2 {
        vec!["mcp", "servers"]
    } else {
        vec!["mcp"]
    }
}

pub(super) fn spec_from_value(v: &Value) -> Option<McpServerSpec> {
    let o = v.as_object()?;
    let url = o
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let kind = o.get("type").and_then(Value::as_str).unwrap_or("");
    let (command, args) = match o.get("command") {
        Some(Value::Array(a)) => {
            let parts: Vec<String> = a
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect();
            let mut it = parts.into_iter();
            (it.next().unwrap_or_default(), it.collect())
        }
        Some(Value::String(s)) => (s.clone(), str_list(o.get("args"))),
        _ => (String::new(), Vec::new()),
    };
    if url.is_empty() && command.is_empty() {
        return None;
    }
    let transport = if kind == "remote" || (command.is_empty() && !url.is_empty()) {
        McpTransport::Http
    } else {
        McpTransport::Stdio
    };
    let mut env = str_map(o.get("environment"));
    env.extend(str_map(o.get("env")));
    Some(McpServerSpec {
        transport,
        command,
        args,
        env,
        cwd: o
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        url,
        headers: str_map(o.get("headers")),
        bearer_token_env_var: String::new(),
    })
}

/// `${VAR}` / `$VAR` -> `{env:VAR}` (OpenCode's substitution syntax).
fn to_opencode_refs(v: &str) -> String {
    static VAR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        // Constant pattern: compiling it cannot fail.
        regex::Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}|\$([A-Za-z_][A-Za-z0-9_]*)")
            .expect("valid regex")
    });
    VAR.replace_all(v, |c: &regex::Captures| {
        let name = c.get(1).or_else(|| c.get(2)).map_or("", |m| m.as_str());
        format!("{{env:{name}}}")
    })
    .into_owned()
}

pub(super) fn spec_to_value(spec: &McpServerSpec) -> Value {
    match spec.transport {
        McpTransport::Stdio => {
            let mut command = vec![spec.command.clone()];
            command.extend(spec.args.iter().cloned());
            let mut v = json!({ "type": "local", "command": command });
            if !spec.env.is_empty() {
                let env: BTreeMap<_, _> = spec
                    .env
                    .iter()
                    .map(|(k, v)| (k.clone(), to_opencode_refs(v)))
                    .collect();
                v["environment"] = json!(env);
            }
            if !spec.cwd.is_empty() {
                v["cwd"] = json!(spec.cwd);
            }
            v
        }
        McpTransport::Http | McpTransport::Sse => {
            let mut v = json!({ "type": "remote", "url": spec.url });
            let mut headers: BTreeMap<String, String> = spec
                .headers
                .iter()
                .map(|(k, v)| (k.clone(), to_opencode_refs(v)))
                .collect();
            if !spec.bearer_token_env_var.is_empty() {
                headers
                    .entry("Authorization".into())
                    .or_insert_with(|| format!("Bearer {{env:{}}}", spec.bearer_token_env_var));
            }
            if !headers.is_empty() {
                v["headers"] = json!(headers);
            }
            v
        }
    }
}

use std::collections::BTreeMap;

/// Tool names (`<server>_<tool>`) turned off in a config.
fn denied_tools(root: &Value) -> Vec<String> {
    let mut out: Vec<String> = root
        .get("tools")
        .and_then(Value::as_object)
        .map(|t| {
            t.iter()
                .filter(|(_, v)| v.as_bool() == Some(false))
                .map(|(k, _)| k.clone())
                .collect()
        })
        .unwrap_or_default();
    if let Some(rules) = root.get("permissions").and_then(Value::as_array) {
        out.extend(rules.iter().filter_map(|r| {
            (r.get("effect").and_then(Value::as_str) == Some("deny"))
                .then(|| r.get("action").and_then(Value::as_str).map(str::to_string))
                .flatten()
        }));
    }
    out
}

fn scan_file(path: &Path, scope: McpScope, project_dir: &str, inv: &mut McpInventory) {
    let read = read_value(path);
    inv.sources.push(source(
        path,
        ProviderId::Opencode,
        read.as_ref().err().cloned(),
    ));
    let Some(root) = read.ok().flatten() else {
        return;
    };
    let v2 = is_v2(&root);
    let servers = if v2 {
        root.get("mcp").and_then(|m| m.get("servers"))
    } else {
        root.get("mcp")
    };
    let Some(servers) = servers.and_then(Value::as_object) else {
        return;
    };
    let denied = denied_tools(&root);
    let file_key = path_key(path);
    for (name, def) in servers {
        let Some(spec) = spec_from_value(def) else {
            continue;
        };
        let enabled = if v2 {
            def.get("disabled").and_then(Value::as_bool) != Some(true)
        } else {
            def.get("enabled").and_then(Value::as_bool) != Some(false)
        };
        let prefix = format!("{}_", normalize_name(name));
        inv.entries.push(McpEntry {
            id: entry_id(
                ProviderId::Opencode,
                scope,
                "",
                &file_key,
                project_dir,
                name,
            ),
            name: name.clone(),
            provider: ProviderId::Opencode,
            scope,
            config_dir: String::new(),
            source_path: file_key.clone(),
            project_dir: project_dir.to_string(),
            enabled,
            approval: None,
            read_only: false,
            identity: identity(&spec),
            spec,
            masked: false,
            disabled_tools: denied
                .iter()
                .filter_map(|t| t.strip_prefix(&prefix).map(str::to_string))
                .filter(|t| !t.is_empty() && !t.contains('*'))
                .collect(),
            enabled_tools: None,
        });
    }
}

pub(super) fn scan(opts: &McpScanOptions, project: Option<&Path>, inv: &mut McpInventory) {
    scan_file(&user_file(opts), McpScope::User, "", inv);
    if let Some(p) = project {
        for f in project_files(p) {
            scan_file(&f, McpScope::Project, &path_key(p), inv);
        }
    }
}

// ── writes ──────────────────────────────────────────────────────────────────

fn file_for(opts: &McpScanOptions, scope: McpScope, project: &str) -> Result<PathBuf, McpError> {
    match scope {
        McpScope::User => Ok(user_file(opts)),
        McpScope::Project if project.is_empty() => Err(McpError::NeedsProject),
        McpScope::Project => Ok(project_write_file(Path::new(project))),
        _ => Err(McpError::Invalid(
            "OpenCode has global and project servers only".into(),
        )),
    }
}

pub(super) fn add(
    w: &mut Writes,
    opts: &McpScanOptions,
    target: &McpTarget,
    project: &str,
    draft: &McpDraft,
    overwrite: bool,
) -> Result<(), McpError> {
    if draft.spec.transport == McpTransport::Sse {
        return Err(McpError::Invalid(
            "OpenCode does not support SSE servers".into(),
        ));
    }
    let file = file_for(opts, target.scope, project)?;
    let doc = w.json(&file, ProviderId::Opencode)?;
    if !doc.existed
        && doc
            .find_object(&[])
            .is_some_and(|o| o.get("$schema").is_none())
    {
        doc.set(&[], "$schema", &json!("https://opencode.ai/config.json"));
    }
    let path = servers_path(is_v2(&doc.value()));
    let exists = doc
        .find_object(&path)
        .and_then(|o| o.get(&draft.name))
        .is_some();
    if exists && !overwrite {
        return Err(McpError::Invalid(format!(
            "“{}” already exists in {}",
            draft.name,
            file.display()
        )));
    }
    doc.set(&path, &draft.name, &spec_to_value(&draft.spec));
    let shown = spec_to_value(&mask_spec(&draft.spec));
    w.note(
        &file,
        format!("{} {}", if exists { "replace" } else { "add" }, draft.name),
        format!(
            "\"{}\": {}",
            draft.name,
            serde_json::to_string(&shown).unwrap_or_default()
        ),
    );
    Ok(())
}

fn entry_file(e: &McpEntry) -> PathBuf {
    PathBuf::from(&e.source_path)
}

pub(super) fn remove(w: &mut Writes, e: &McpEntry) -> Result<(), McpError> {
    let file = entry_file(e);
    let doc = w.json(&file, ProviderId::Opencode)?;
    let path = servers_path(is_v2(&doc.value()));
    if !doc.remove(&path, &e.name) {
        return Err(McpError::NotFound(e.name.clone()));
    }
    w.note(
        &file,
        format!("remove {}", e.name),
        format!("- \"{}\"", e.name),
    );
    Ok(())
}

pub(super) fn set_enabled(w: &mut Writes, e: &McpEntry, enabled: bool) -> Result<(), McpError> {
    let file = entry_file(e);
    let doc = w.json(&file, ProviderId::Opencode)?;
    let v2 = is_v2(&doc.value());
    let mut path = servers_path(v2);
    if doc
        .find_object(&path)
        .and_then(|o| o.get(&e.name))
        .is_none()
    {
        return Err(McpError::NotFound(e.name.clone()));
    }
    path.push(&e.name);
    if v2 {
        if enabled {
            doc.remove(&path, "disabled");
        } else {
            doc.set(&path, "disabled", &json!(true));
        }
    } else {
        doc.set(&path, "enabled", &json!(enabled));
    }
    w.note(
        &file,
        format!("turn {} {}", if enabled { "on" } else { "off" }, e.name),
        if v2 {
            format!("\"disabled\": {}", !enabled)
        } else {
            format!("\"enabled\": {enabled}")
        },
    );
    Ok(())
}

pub(super) fn set_tool(
    w: &mut Writes,
    e: &McpEntry,
    tool: &str,
    enabled: bool,
) -> Result<(), McpError> {
    let file = entry_file(e);
    let name = opencode_tool_name(&e.name, tool);
    let doc = w.json(&file, ProviderId::Opencode)?;
    let root = doc.value();
    if is_v2(&root) {
        let mut rules: Vec<Value> = root
            .get("permissions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let is_rule = |r: &Value| {
            r.get("action").and_then(Value::as_str) == Some(name.as_str())
                && r.get("effect").and_then(Value::as_str) == Some("deny")
        };
        let had = rules.iter().any(is_rule);
        if had == !enabled {
            return Ok(());
        }
        if enabled {
            rules.retain(|r| !is_rule(r));
        } else {
            rules.push(json!({ "action": name, "resource": "*", "effect": "deny" }));
        }
        doc.set(&[], "permissions", &Value::Array(rules));
    } else if enabled {
        doc.remove(&["tools"], &name);
    } else {
        doc.set(&["tools"], &name, &json!(false));
    }
    w.note(
        &file,
        format!(
            "{} {tool} ({})",
            if enabled { "allow" } else { "deny" },
            e.name
        ),
        format!("{} \"{name}\"", if enabled { "allow" } else { "deny" }),
    );
    Ok(())
}
