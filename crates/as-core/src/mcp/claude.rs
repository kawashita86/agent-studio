//! Claude Code: `mcpServers` of `.claude.json` (user scope, and `projects[dir].mcpServers` for the local
//! scope), the project's `.mcp.json` (approved per profile through `enabledMcpjsonServers` /
//! `disabledMcpjsonServers`), servers of enabled plugins, per-project `disabledMcpServers` and per-tool
//! `permissions.deny` rules (`mcp__<server>__<tool>`) in the profile's `settings.json`.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::apply::Writes;
use super::jsonedit::read_value;
use super::*;

/// `.claude.json` of a profile: `~/.claude.json` for the default `~/.claude`, `<dir>/.claude.json` otherwise.
pub(super) fn claude_json(opts: &McpScanOptions, config_dir: &Path) -> PathBuf {
    if config_dir == opts.home.join(".claude") {
        let legacy = opts.home.join(".claude.json");
        let inside = config_dir.join(".claude.json");
        if !legacy.exists() && inside.exists() {
            return inside;
        }
        return legacy;
    }
    config_dir.join(".claude.json")
}

fn settings_json(config_dir: &Path) -> PathBuf {
    config_dir.join("settings.json")
}

pub(super) fn mcp_json(project: &Path) -> PathBuf {
    project.join(".mcp.json")
}

/// A server definition of Claude's config.
pub(super) fn spec_from_value(v: &Value) -> Option<McpServerSpec> {
    let o = v.as_object()?;
    let kind = o.get("type").and_then(Value::as_str).unwrap_or("");
    let url = o
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let command = o
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let transport = match kind.to_ascii_lowercase().as_str() {
        "sse" => McpTransport::Sse,
        "http" | "streamable-http" | "streamablehttp" | "streamable_http" => McpTransport::Http,
        "stdio" => McpTransport::Stdio,
        _ if command.is_empty() && !url.is_empty() => McpTransport::Http,
        _ => McpTransport::Stdio,
    };
    if command.is_empty() && url.is_empty() {
        return None;
    }
    Some(McpServerSpec {
        transport,
        command,
        args: str_list(o.get("args")),
        env: str_map(o.get("env")),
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

/// Claude's JSON for a spec.
pub(super) fn spec_to_value(spec: &McpServerSpec) -> Value {
    match spec.transport {
        McpTransport::Stdio => {
            let mut v = json!({ "type": "stdio", "command": spec.command, "args": spec.args });
            if !spec.env.is_empty() {
                v["env"] = json!(spec.env);
            }
            v
        }
        McpTransport::Http | McpTransport::Sse => {
            let kind = if spec.transport == McpTransport::Sse {
                "sse"
            } else {
                "http"
            };
            let mut v = json!({ "type": kind, "url": spec.url });
            let mut headers = spec.headers.clone();
            if !spec.bearer_token_env_var.is_empty() {
                headers
                    .entry("Authorization".into())
                    .or_insert_with(|| format!("Bearer ${{{}}}", spec.bearer_token_env_var));
            }
            if !headers.is_empty() {
                v["headers"] = json!(headers);
            }
            v
        }
    }
}

fn servers_of(v: Option<&Value>) -> Vec<(String, McpServerSpec)> {
    v.and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(name, def)| spec_from_value(def).map(|s| (name.clone(), s)))
                .collect()
        })
        .unwrap_or_default()
}

/// MCP servers shipped by a plugin: `<install>/.mcp.json` and `mcpServers` of `.claude-plugin/plugin.json`
/// (inline, or a path to a JSON file).
fn plugin_servers(install: &Path) -> Vec<(String, McpServerSpec)> {
    let mut out = Vec::new();
    if let Ok(Some(v)) = read_value(&install.join(".mcp.json")) {
        let map = v.get("mcpServers").unwrap_or(&v);
        out.extend(servers_of(Some(map)));
    }
    if let Ok(Some(manifest)) = read_value(&install.join(".claude-plugin").join("plugin.json")) {
        match manifest.get("mcpServers") {
            Some(Value::String(rel)) => {
                if let Ok(Some(v)) = read_value(&install.join(rel.trim_start_matches("./"))) {
                    let map = v.get("mcpServers").unwrap_or(&v);
                    out.extend(servers_of(Some(map)));
                }
            }
            other => out.extend(servers_of(other)),
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

/// Plugin key -> install path, for the plugins enabled in `settings.json`.
fn enabled_plugins(config_dir: &Path, settings: &Value) -> Vec<(String, PathBuf)> {
    let installed = read_value(&config_dir.join("plugins").join("installed_plugins.json"))
        .ok()
        .flatten()
        .unwrap_or(Value::Null);
    let Some(plugins) = installed.get("plugins").and_then(Value::as_object) else {
        return Vec::new();
    };
    let enabled = settings.get("enabledPlugins").and_then(Value::as_object);
    plugins
        .iter()
        .filter(|(key, _)| enabled.and_then(|e| e.get(*key)).and_then(Value::as_bool) == Some(true))
        .filter_map(|(key, installs)| {
            let install = match installs {
                Value::Array(a) => a.last(),
                other => Some(other),
            }?;
            let path = install.get("installPath").and_then(Value::as_str)?;
            Some((key.clone(), PathBuf::from(path)))
        })
        .collect()
}

/// Names in `projects[dir].<key>` plus the same key of the settings files that apply to the project.
fn project_list(project: Option<&Value>, settings: &[&Value], key: &str) -> Vec<String> {
    let mut out = str_list(project.and_then(|p| p.get(key)));
    for s in settings {
        out.extend(str_list(s.get(key)));
    }
    out
}

fn deny_rules(settings: &Value) -> Vec<String> {
    str_list(settings.get("permissions").and_then(|p| p.get("deny")))
}

pub(super) fn scan(opts: &McpScanOptions, project: Option<&Path>, inv: &mut McpInventory) {
    // Project settings (`.claude/settings.json`, `.claude/settings.local.json`) can approve `.mcp.json` servers too.
    let project_settings: Vec<Value> = project
        .map(|p| {
            ["settings.json", "settings.local.json"]
                .iter()
                .filter_map(|f| read_value(&p.join(".claude").join(f)).ok().flatten())
                .collect()
        })
        .unwrap_or_default();
    let project_mcp = project.map(|p| {
        let path = mcp_json(p);
        let read = read_value(&path);
        inv.sources.push(source(
            &path,
            ProviderId::Claude,
            read.as_ref().err().cloned(),
        ));
        let servers = read
            .ok()
            .flatten()
            .map(|v| servers_of(v.get("mcpServers")))
            .unwrap_or_default();
        (path, servers)
    });

    for dir in &opts.claude_config_dirs {
        let config_dir = path_key(dir);
        let file = claude_json(opts, dir);
        let read = read_value(&file);
        inv.sources.push(source(
            &file,
            ProviderId::Claude,
            read.as_ref().err().cloned(),
        ));
        let root = read.ok().flatten().unwrap_or(Value::Null);
        let settings = read_value(&settings_json(dir))
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        let deny = deny_rules(&settings);
        let project_key = project.map(path_key).unwrap_or_default();
        let project_entry =
            project.and_then(|_| root.get("projects").and_then(|p| p.get(&project_key)));
        let mut all_settings: Vec<&Value> = vec![&settings];
        all_settings.extend(project_settings.iter());
        let disabled = project_list(project_entry, &all_settings, "disabledMcpServers");
        let file_key = path_key(&file);

        let mut push = |name: &str,
                        scope: McpScope,
                        source_path: &str,
                        project_dir: &str,
                        spec: McpServerSpec,
                        approval: Option<McpApproval>| {
            let prefix = format!("mcp__{}__", normalize_name(name));
            let disabled_tools = deny
                .iter()
                .filter_map(|r| r.strip_prefix(&prefix).map(str::to_string))
                .filter(|t| !t.is_empty())
                .collect();
            inv.entries.push(McpEntry {
                id: entry_id(
                    ProviderId::Claude,
                    scope,
                    &config_dir,
                    source_path,
                    project_dir,
                    name,
                ),
                name: name.to_string(),
                provider: ProviderId::Claude,
                scope,
                config_dir: config_dir.clone(),
                source_path: source_path.to_string(),
                project_dir: project_dir.to_string(),
                enabled: !disabled.iter().any(|d| d == name)
                    && approval.is_none_or(|a| a == McpApproval::Approved),
                approval,
                read_only: matches!(scope, McpScope::Plugin | McpScope::Connector),
                identity: identity(&spec),
                spec,
                masked: false,
                disabled_tools,
                enabled_tools: None,
            });
        };

        for (name, spec) in servers_of(root.get("mcpServers")) {
            push(&name, McpScope::User, &file_key, "", spec, None);
        }
        if let Some(entry) = project_entry {
            for (name, spec) in servers_of(entry.get("mcpServers")) {
                push(&name, McpScope::Local, &file_key, &project_key, spec, None);
            }
        }
        if let Some((path, servers)) = &project_mcp {
            let enabled = project_list(project_entry, &all_settings, "enabledMcpjsonServers");
            let rejected = project_list(project_entry, &all_settings, "disabledMcpjsonServers");
            let all = [project_entry, Some(&settings)]
                .into_iter()
                .chain(project_settings.iter().map(Some))
                .flatten()
                .any(|v| {
                    v.get("enableAllProjectMcpServers").and_then(Value::as_bool) == Some(true)
                });
            for (name, spec) in servers {
                let approval = if rejected.contains(name) {
                    McpApproval::Rejected
                } else if all || enabled.contains(name) {
                    McpApproval::Approved
                } else {
                    McpApproval::Pending
                };
                push(
                    name,
                    McpScope::Project,
                    &path_key(path),
                    &project_key,
                    spec.clone(),
                    Some(approval),
                );
            }
        }
        for (key, install) in enabled_plugins(dir, &settings) {
            let plugin = key.split('@').next().unwrap_or(&key).to_string();
            for (server, spec) in plugin_servers(&install) {
                let name = format!("plugin:{plugin}:{server}");
                push(&name, McpScope::Plugin, &path_key(&install), "", spec, None);
            }
        }
    }
}

// ── writes ──────────────────────────────────────────────────────────────────

fn file_and_path(
    opts: &McpScanOptions,
    scope: McpScope,
    config_dir: &Path,
    project: &str,
) -> Result<(PathBuf, Vec<String>), McpError> {
    match scope {
        McpScope::User => Ok((claude_json(opts, config_dir), vec!["mcpServers".into()])),
        McpScope::Local => {
            if project.is_empty() {
                return Err(McpError::NeedsProject);
            }
            Ok((
                claude_json(opts, config_dir),
                vec!["projects".into(), project.into(), "mcpServers".into()],
            ))
        }
        McpScope::Project => {
            if project.is_empty() {
                return Err(McpError::NeedsProject);
            }
            Ok((mcp_json(Path::new(project)), vec!["mcpServers".into()]))
        }
        McpScope::Plugin => Err(McpError::ReadOnly("Plugin")),
        McpScope::Connector => Err(McpError::ReadOnly("claude.ai connector")),
    }
}

fn known_profile(opts: &McpScanOptions, config_dir: &str) -> Result<PathBuf, McpError> {
    let dir = PathBuf::from(config_dir);
    if config_dir.is_empty() {
        return opts
            .claude_config_dirs
            .first()
            .cloned()
            .ok_or_else(|| McpError::Invalid("no Claude profile found".into()));
    }
    if opts.claude_config_dirs.iter().any(|d| d == &dir) {
        Ok(dir)
    } else {
        Err(McpError::Invalid(format!(
            "unknown Claude profile: {config_dir}"
        )))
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
    let dir = known_profile(opts, &target.config_dir)?;
    let (file, path) = file_and_path(opts, target.scope, &dir, project)?;
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    let value = spec_to_value(&draft.spec);
    let doc = w.json(&file, ProviderId::Claude)?;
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
    doc.set(&path, &draft.name, &value);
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

pub(super) fn remove(w: &mut Writes, opts: &McpScanOptions, e: &McpEntry) -> Result<(), McpError> {
    let dir = known_profile(opts, &e.config_dir)?;
    let (file, path) = file_and_path(opts, e.scope, &dir, &e.project_dir)?;
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    let doc = w.json(&file, ProviderId::Claude)?;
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

/// Add or remove `name` in the string array `key` of the object at `path`.
fn toggle_in_list(
    doc: &super::jsonedit::JsonDoc,
    path: &[&str],
    key: &str,
    name: &str,
    present: bool,
) -> bool {
    let current = doc
        .find_object(path)
        .and_then(|o| o.get(key))
        .and_then(|p| p.value())
        .and_then(|v| v.to_serde_value());
    let mut list = str_list(current.as_ref());
    let had = list.iter().any(|n| n == name);
    if had == present {
        return false;
    }
    if present {
        list.push(name.to_string());
    } else {
        list.retain(|n| n != name);
    }
    doc.set(path, key, &json!(list));
    true
}

pub(super) fn set_enabled(
    w: &mut Writes,
    opts: &McpScanOptions,
    e: &McpEntry,
    enabled: bool,
    project: &str,
) -> Result<(), McpError> {
    if e.scope == McpScope::Connector && project.is_empty() {
        return Err(McpError::NeedsProject);
    }
    let project = if project.is_empty() {
        e.project_dir.as_str()
    } else {
        project
    };
    if project.is_empty() {
        return Err(McpError::NeedsProject);
    }
    let dir = known_profile(opts, &e.config_dir)?;
    let file = claude_json(opts, &dir);
    let doc = w.json(&file, ProviderId::Claude)?;
    let path = ["projects", project];
    let changed = if e.scope == McpScope::Project {
        let a = toggle_in_list(doc, &path, "enabledMcpjsonServers", &e.name, enabled);
        let b = toggle_in_list(doc, &path, "disabledMcpjsonServers", &e.name, !enabled);
        a || b
    } else {
        toggle_in_list(doc, &path, "disabledMcpServers", &e.name, !enabled)
    };
    if changed {
        let what = match (e.scope == McpScope::Project, enabled) {
            (true, true) => "approve",
            (true, false) => "reject",
            (false, true) => "turn on",
            (false, false) => "turn off",
        };
        w.note(
            &file,
            format!("{what} {} in this project", e.name),
            String::new(),
        );
    }
    Ok(())
}

pub(super) fn set_tool(
    w: &mut Writes,
    opts: &McpScanOptions,
    e: &McpEntry,
    tool: &str,
    enabled: bool,
) -> Result<(), McpError> {
    let dir = known_profile(opts, &e.config_dir)?;
    let file = settings_json(&dir);
    let rule = claude_tool_rule(&e.name, tool);
    let doc = w.json(&file, ProviderId::Claude)?;
    if toggle_in_list(doc, &["permissions"], "deny", &rule, !enabled) {
        w.note(
            &file,
            format!(
                "{} {tool} ({})",
                if enabled { "allow" } else { "deny" },
                e.name
            ),
            format!(
                "permissions.deny {} \"{rule}\"",
                if enabled { "-" } else { "+" }
            ),
        );
    }
    Ok(())
}
