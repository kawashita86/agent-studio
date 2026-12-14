//! Codex: `[mcp_servers.<name>]` tables of `$CODEX_HOME/config.toml` (user) and `<project>/.codex/config.toml`
//! (project, trusted projects only). Edited with `toml_edit`, so comments and other tables are kept.

use std::path::{Path, PathBuf};

use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value as TomlValue};

use super::apply::Writes;
use super::*;

pub(super) fn user_file(opts: &McpScanOptions) -> PathBuf {
    opts.codex_home.join("config.toml")
}

pub(super) fn project_file(project: &Path) -> PathBuf {
    project.join(".codex").join("config.toml")
}

fn str_of(t: &dyn toml_edit::TableLike, key: &str) -> String {
    t.get(key).and_then(Item::as_str).unwrap_or("").to_string()
}

fn list_of(t: &dyn toml_edit::TableLike, key: &str) -> Option<Vec<String>> {
    t.get(key).and_then(Item::as_array).map(|a| {
        a.iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    })
}

fn map_of(t: &dyn toml_edit::TableLike, key: &str) -> BTreeMap<String, String> {
    t.get(key)
        .and_then(Item::as_table_like)
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.to_string(), s.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

use std::collections::BTreeMap;

pub(super) fn spec_from_table(t: &dyn toml_edit::TableLike) -> Option<McpServerSpec> {
    let url = str_of(t, "url");
    let command = str_of(t, "command");
    if url.is_empty() && command.is_empty() {
        return None;
    }
    let mut headers = map_of(t, "http_headers");
    // Header values read from the environment: show them as references.
    for (h, var) in map_of(t, "env_http_headers") {
        headers.entry(h).or_insert(format!("${{{var}}}"));
    }
    Some(McpServerSpec {
        transport: if url.is_empty() {
            McpTransport::Stdio
        } else {
            McpTransport::Http
        },
        command,
        args: list_of(t, "args").unwrap_or_default(),
        env: map_of(t, "env"),
        cwd: str_of(t, "cwd"),
        url,
        headers,
        bearer_token_env_var: str_of(t, "bearer_token_env_var"),
    })
}

fn string_array(items: &[String]) -> Array {
    let mut a = Array::new();
    for i in items {
        a.push(i.as_str());
    }
    a
}

fn inline_map(m: &BTreeMap<String, String>) -> InlineTable {
    let mut t = InlineTable::new();
    for (k, v) in m {
        t.insert(k, TomlValue::from(v.as_str()));
    }
    t
}

/// The `[mcp_servers.<name>]` table for a spec.
pub(super) fn spec_to_table(spec: &McpServerSpec) -> Table {
    let mut t = Table::new();
    match spec.transport {
        McpTransport::Stdio => {
            t["command"] = toml_edit::value(spec.command.as_str());
            if !spec.args.is_empty() {
                t["args"] = toml_edit::value(string_array(&spec.args));
            }
            if !spec.env.is_empty() {
                t["env"] = toml_edit::value(inline_map(&spec.env));
            }
            if !spec.cwd.is_empty() {
                t["cwd"] = toml_edit::value(spec.cwd.as_str());
            }
        }
        McpTransport::Http | McpTransport::Sse => {
            t["url"] = toml_edit::value(spec.url.as_str());
            if !spec.bearer_token_env_var.is_empty() {
                t["bearer_token_env_var"] = toml_edit::value(spec.bearer_token_env_var.as_str());
            }
            // Headers that only reference a variable go to `env_http_headers`.
            let mut literal = BTreeMap::new();
            let mut from_env = BTreeMap::new();
            for (k, v) in &spec.headers {
                match env_reference(v) {
                    Some(var) => {
                        from_env.insert(k.clone(), var);
                    }
                    None => {
                        literal.insert(k.clone(), v.clone());
                    }
                }
            }
            if !literal.is_empty() {
                t["http_headers"] = toml_edit::value(inline_map(&literal));
            }
            if !from_env.is_empty() {
                t["env_http_headers"] = toml_edit::value(inline_map(&from_env));
            }
        }
    }
    t
}

/// `${VAR}`, `$VAR` or `{env:VAR}` alone -> `VAR`.
fn env_reference(v: &str) -> Option<String> {
    let v = v.trim();
    let inner = v
        .strip_prefix("${")
        .and_then(|r| r.strip_suffix('}'))
        .or_else(|| v.strip_prefix("{env:").and_then(|r| r.strip_suffix('}')))
        .or_else(|| v.strip_prefix('$'))?;
    let ok = !inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    ok.then(|| inner.to_string())
}

fn scan_file(path: &Path, scope: McpScope, project_dir: &str, inv: &mut McpInventory) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            let error = (e.kind() != std::io::ErrorKind::NotFound).then(|| e.to_string());
            inv.sources.push(source(path, ProviderId::Codex, error));
            return;
        }
    };
    let doc = match text.parse::<DocumentMut>() {
        Ok(d) => d,
        Err(e) => {
            inv.sources
                .push(source(path, ProviderId::Codex, Some(e.to_string())));
            return;
        }
    };
    inv.sources.push(source(path, ProviderId::Codex, None));
    let file_key = path_key(path);
    let Some(servers) = doc.get("mcp_servers").and_then(Item::as_table_like) else {
        return;
    };
    for (name, item) in servers.iter() {
        let Some(t) = item.as_table_like() else {
            continue;
        };
        let Some(spec) = spec_from_table(t) else {
            continue;
        };
        let enabled = t.get("enabled").and_then(Item::as_bool).unwrap_or(true);
        inv.entries.push(McpEntry {
            id: entry_id(ProviderId::Codex, scope, "", &file_key, project_dir, name),
            name: name.to_string(),
            provider: ProviderId::Codex,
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
            disabled_tools: list_of(t, "disabled_tools").unwrap_or_default(),
            enabled_tools: list_of(t, "enabled_tools"),
        });
    }
}

pub(super) fn scan(opts: &McpScanOptions, project: Option<&Path>, inv: &mut McpInventory) {
    scan_file(&user_file(opts), McpScope::User, "", inv);
    if let Some(p) = project {
        scan_file(&project_file(p), McpScope::Project, &path_key(p), inv);
    }
}

// ── writes ──────────────────────────────────────────────────────────────────

fn file_for(opts: &McpScanOptions, scope: McpScope, project: &str) -> Result<PathBuf, McpError> {
    match scope {
        McpScope::User => Ok(user_file(opts)),
        McpScope::Project if project.is_empty() => Err(McpError::NeedsProject),
        McpScope::Project => Ok(project_file(Path::new(project))),
        _ => Err(McpError::Invalid(
            "Codex has user and project servers only".into(),
        )),
    }
}

fn servers_table(doc: &mut DocumentMut) -> &mut Table {
    if doc.get("mcp_servers").and_then(Item::as_table).is_none() {
        let mut t = Table::new();
        t.set_implicit(true);
        doc["mcp_servers"] = Item::Table(t);
    }
    // Just made sure it is a table (invariant).
    doc["mcp_servers"]
        .as_table_mut()
        .expect("mcp_servers is a table")
}

fn server_table<'a>(
    doc: &'a mut DocumentMut,
    name: &str,
) -> Option<&'a mut dyn toml_edit::TableLike> {
    doc.get_mut("mcp_servers")?
        .as_table_like_mut()?
        .get_mut(name)?
        .as_table_like_mut()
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
            "Codex does not support SSE servers (only stdio and streamable HTTP)".into(),
        ));
    }
    let file = file_for(opts, target.scope, project)?;
    let doc = w.toml(&file)?;
    let exists = server_table(doc, &draft.name).is_some();
    if exists && !overwrite {
        return Err(McpError::Invalid(format!(
            "“{}” already exists in {}",
            draft.name,
            file.display()
        )));
    }
    servers_table(doc).insert(&draft.name, Item::Table(spec_to_table(&draft.spec)));
    let mut shown = DocumentMut::new();
    servers_table(&mut shown).insert(
        &draft.name,
        Item::Table(spec_to_table(&mask_spec(&draft.spec))),
    );
    w.note(
        &file,
        format!("{} {}", if exists { "replace" } else { "add" }, draft.name),
        shown.to_string().trim().to_string(),
    );
    Ok(())
}

pub(super) fn remove(w: &mut Writes, opts: &McpScanOptions, e: &McpEntry) -> Result<(), McpError> {
    let file = file_for(opts, e.scope, &e.project_dir)?;
    let doc = w.toml(&file)?;
    let removed = doc
        .get_mut("mcp_servers")
        .and_then(Item::as_table_like_mut)
        .and_then(|t| t.remove(&e.name))
        .is_some();
    if !removed {
        return Err(McpError::NotFound(e.name.clone()));
    }
    w.note(
        &file,
        format!("remove {}", e.name),
        format!("- [mcp_servers.{}]", e.name),
    );
    Ok(())
}

pub(super) fn set_enabled(
    w: &mut Writes,
    opts: &McpScanOptions,
    e: &McpEntry,
    enabled: bool,
) -> Result<(), McpError> {
    let file = file_for(opts, e.scope, &e.project_dir)?;
    let doc = w.toml(&file)?;
    let t = server_table(doc, &e.name).ok_or_else(|| McpError::NotFound(e.name.clone()))?;
    if enabled {
        t.remove("enabled");
    } else {
        t.insert("enabled", toml_edit::value(false));
    }
    w.note(
        &file,
        format!("turn {} {}", if enabled { "on" } else { "off" }, e.name),
        if enabled {
            "- enabled = false".into()
        } else {
            "enabled = false".into()
        },
    );
    Ok(())
}

pub(super) fn set_tool(
    w: &mut Writes,
    opts: &McpScanOptions,
    e: &McpEntry,
    tool: &str,
    enabled: bool,
) -> Result<(), McpError> {
    let file = file_for(opts, e.scope, &e.project_dir)?;
    let doc = w.toml(&file)?;
    let t = server_table(doc, &e.name).ok_or_else(|| McpError::NotFound(e.name.clone()))?;
    let mut list = list_of(t, "disabled_tools").unwrap_or_default();
    let had = list.iter().any(|x| x == tool);
    if had == !enabled {
        return Ok(());
    }
    if enabled {
        list.retain(|x| x != tool);
    } else {
        list.push(tool.to_string());
    }
    if list.is_empty() {
        t.remove("disabled_tools");
    } else {
        t.insert("disabled_tools", toml_edit::value(string_array(&list)));
    }
    w.note(
        &file,
        format!(
            "{} {tool} ({})",
            if enabled { "allow" } else { "deny" },
            e.name
        ),
        format!(
            "disabled_tools {} \"{tool}\"",
            if enabled { "-" } else { "+" }
        ),
    );
    Ok(())
}
