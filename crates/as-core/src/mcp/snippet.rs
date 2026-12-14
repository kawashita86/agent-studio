//! "Paste anything": turn what a README shows into server drafts. Understands
//! `claude mcp add …` / `claude mcp add-json …` / `codex mcp add …` / `opencode mcp add …`,
//! JSON (`mcpServers`, VS Code `servers`, OpenCode `mcp`, one bare server, or a `"name": {…}` fragment),
//! Codex TOML (`[mcp_servers.x]`), a bare URL and a plain command line (`npx -y @scope/server-x`).

use serde_json::Value;

use super::jsonedit::parse_value;
use super::{McpDraft, McpServerSpec, McpTransport, claude, codex, opencode};

/// Split a command line like a POSIX shell (quotes, backslash escapes); `\`/`^`/`` ` `` line continuations join lines.
pub fn shell_words(text: &str) -> Vec<String> {
    let text = text
        .replace("\\\r\n", " ")
        .replace("\\\n", " ")
        .replace("^\r\n", " ")
        .replace("^\n", " ")
        .replace("`\r\n", " ")
        .replace("`\n", " ");
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                has = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                has = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => {
                            if let Some(n) = chars.next() {
                                cur.push(n);
                            }
                        }
                        _ => cur.push(c),
                    }
                }
            }
            '\\' => {
                has = true;
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                has = true;
                cur.push(c);
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

fn is_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

fn url_transport(url: &str) -> McpTransport {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .trim_end_matches('/');
    if path.ends_with("/sse") {
        McpTransport::Sse
    } else {
        McpTransport::Http
    }
}

/// Lower case, `[a-z0-9._-]` only, no leading/trailing `-`.
pub fn sanitize_name(raw: &str) -> String {
    let mut s: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    while s.contains("--") {
        s = s.replace("--", "-");
    }
    s.trim_matches(['-', '.']).to_string()
}

fn strip_affixes(name: &str) -> String {
    let mut n = name.to_string();
    for p in ["mcp-server-", "server-", "mcp-", "mcp_"] {
        if let Some(r) = n.strip_prefix(p).filter(|r| !r.is_empty()) {
            n = r.to_string();
            break;
        }
    }
    for s in [
        "-mcp-server",
        "-server-mcp",
        "-mcp",
        "_mcp",
        "-server",
        ".mcp",
    ] {
        if let Some(r) = n.strip_suffix(s).filter(|r| !r.is_empty()) {
            n = r.to_string();
            break;
        }
    }
    n
}

/// A name for a server reached at `url`: `https://mcp.sentry.dev/mcp` -> `sentry`.
pub fn name_from_url(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = host.split(':').next().unwrap_or(host);
    let local = host == "localhost" || host.chars().all(|c| c.is_ascii_digit() || c == '.');
    if local {
        let seg = rest
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .split('/')
            .skip(1)
            .find(|s| !s.is_empty() && *s != "mcp" && *s != "sse");
        return sanitize_name(seg.unwrap_or("local"));
    }
    let labels: Vec<&str> = host
        .split('.')
        .filter(|l| !matches!(*l, "mcp" | "api" | "www" | "app" | "server"))
        .collect();
    // `sentry.dev` -> `sentry`; `githubcopilot.com` -> `githubcopilot`; a single label is kept.
    let pick = if labels.len() >= 2 {
        labels[labels.len() - 2]
    } else {
        labels.first().copied().unwrap_or("server")
    };
    sanitize_name(&strip_affixes(pick))
}

/// A name for a server started by `command args`: `npx -y @modelcontextprotocol/server-postgres` -> `postgres`.
pub fn name_from_command(command: &str, args: &[String]) -> String {
    let base = std::path::Path::new(command)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| command.to_string());
    let base = base
        .trim_end_matches(".exe")
        .trim_end_matches(".cmd")
        .to_lowercase();
    let runners = [
        "npx", "bunx", "pnpx", "uvx", "pipx", "pnpm", "yarn", "bun", "npm", "uv", "deno", "docker",
        "podman", "node", "python", "python3",
    ];
    let package = if runners.contains(&base.as_str()) {
        let mut skip_value = false;
        args.iter()
            .filter(|a| {
                if skip_value {
                    skip_value = false;
                    return false;
                }
                // Flags that take a value.
                if matches!(
                    a.as_str(),
                    "-p" | "--package" | "--from" | "-e" | "--env" | "--name" | "-v" | "--volume"
                ) {
                    skip_value = true;
                    return false;
                }
                !a.starts_with('-')
                    && !matches!(a.as_str(), "dlx" | "x" | "exec" | "run" | "tool" | "-y")
            })
            .find(|a| !a.contains('=') || a.contains('/'))
            .cloned()
    } else {
        None
    };
    let raw = package.unwrap_or(base);
    // `@scope/name@1.2` -> `name`; `mcp/server:tag` (docker) -> `server`; `./dist/index.js` -> `index`.
    let mut n = raw.as_str();
    if let Some(at) = n[1.min(n.len())..].find('@') {
        n = &n[..at + 1.min(n.len())];
    }
    let full = n;
    let n = n.rsplit('/').next().unwrap_or(n);
    let n = n.split(':').next().unwrap_or(n);
    let n = n
        .trim_end_matches(".js")
        .trim_end_matches(".py")
        .trim_end_matches(".ts");
    let mut name = sanitize_name(&strip_affixes(n));
    // `@playwright/mcp` -> `playwright`: a generic package name takes its scope.
    if matches!(name.as_str(), "mcp" | "server" | "mcp-server")
        && let Some(scope) = full.strip_prefix('@').and_then(|s| s.split('/').next())
    {
        name = sanitize_name(scope);
    }
    if name.is_empty() {
        "server".into()
    } else {
        name
    }
}

fn draft(name: Option<String>, spec: McpServerSpec) -> McpDraft {
    let name = name
        .filter(|n| !n.trim().is_empty())
        .map(|n| n.trim().to_string())
        .unwrap_or_else(|| {
            if spec.transport == McpTransport::Stdio {
                name_from_command(&spec.command, &spec.args)
            } else {
                name_from_url(&spec.url)
            }
        });
    McpDraft { name, spec }
}

/// One server object in any of the JSON dialects.
fn spec_any(v: &Value) -> Option<McpServerSpec> {
    let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
    let opencode_style =
        matches!(kind, "local" | "remote") || v.get("command").is_some_and(Value::is_array);
    let spec = if opencode_style {
        opencode::spec_from_value(v)
    } else {
        claude::spec_from_value(v)
    }?;
    Some(spec)
}

fn looks_like_server(v: &Value) -> bool {
    v.get("command").is_some() || v.get("url").is_some() || v.get("serverUrl").is_some()
}

fn from_map(v: &Value) -> Vec<McpDraft> {
    v.as_object()
        .map(|o| {
            o.iter()
                .filter_map(|(name, def)| {
                    let mut def = def.clone();
                    // Windsurf/Cline style `serverUrl`.
                    if def.get("url").is_none()
                        && let Some(u) = def.get("serverUrl").cloned()
                    {
                        def["url"] = u;
                    }
                    let mut spec = spec_any(&def)?;
                    if spec.transport != McpTransport::Stdio && def.get("type").is_none() {
                        spec.transport = url_transport(&spec.url);
                    }
                    Some(draft(Some(name.clone()), spec))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn from_json(v: &Value) -> Vec<McpDraft> {
    for key in ["mcpServers", "servers", "mcp_servers", "context_servers"] {
        if let Some(m) = v
            .get(key)
            .filter(|m| m.is_object() && !looks_like_server(m))
        {
            return from_map(m);
        }
    }
    if let Some(m) = v.get("mcp") {
        let inner = m
            .get("servers")
            .filter(|s| s.is_object() && !looks_like_server(s))
            .unwrap_or(m);
        return from_map(inner);
    }
    if looks_like_server(v) {
        let name = v.get("name").and_then(Value::as_str).map(str::to_string);
        return spec_any(v)
            .map(|s| vec![draft(name, s)])
            .unwrap_or_default();
    }
    from_map(v)
}

fn from_toml(text: &str) -> Vec<McpDraft> {
    let Ok(doc) = text.parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    let Some(servers) = doc
        .get("mcp_servers")
        .and_then(toml_edit::Item::as_table_like)
    else {
        return Vec::new();
    };
    servers
        .iter()
        .filter_map(|(name, item)| {
            let spec = codex::spec_from_table(item.as_table_like()?)?;
            Some(draft(Some(name.to_string()), spec))
        })
        .collect()
}

fn kv(s: &str, sep: char) -> Option<(String, String)> {
    let (k, v) = s.split_once(sep)?;
    let k = k.trim();
    (!k.is_empty() && !k.contains(' ')).then(|| (k.to_string(), v.trim().to_string()))
}

fn is_env_assignment(s: &str) -> bool {
    kv(s, '=').is_some_and(|(k, _)| {
        k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !k.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// `claude mcp add [options] <name> <commandOrUrl> [args...]`.
fn from_claude_add(words: &[String]) -> Option<McpDraft> {
    let mut spec = McpServerSpec::default();
    let mut transport: Option<McpTransport> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = &words[i];
        if w == "--" {
            positional.extend(words[i + 1..].iter().cloned());
            break;
        }
        let (flag, inline) = match w.split_once('=') {
            Some((f, v)) if w.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (w.clone(), None),
        };
        match flag.as_str() {
            "-t" | "--transport" => {
                let v = inline
                    .or_else(|| {
                        i += 1;
                        words.get(i).cloned()
                    })
                    .unwrap_or_default();
                transport = match v.as_str() {
                    "sse" => Some(McpTransport::Sse),
                    "http" | "streamable-http" => Some(McpTransport::Http),
                    "stdio" => Some(McpTransport::Stdio),
                    _ => None,
                };
            }
            "-s" | "--scope" | "--client-id" | "--callback-port" => {
                if inline.is_none() {
                    i += 1;
                }
            }
            "-e" | "--env" => {
                if let Some((k, v)) = inline.as_deref().and_then(|s| kv(s, '=')) {
                    spec.env.insert(k, v);
                }
                while words.get(i + 1).is_some_and(|n| is_env_assignment(n)) {
                    i += 1;
                    if let Some((k, v)) = kv(&words[i], '=') {
                        spec.env.insert(k, v);
                    }
                }
            }
            "-H" | "--header" => {
                if let Some((k, v)) = inline.as_deref().and_then(|s| kv(s, ':')) {
                    spec.headers.insert(k, v);
                }
                while words
                    .get(i + 1)
                    .is_some_and(|n| !n.starts_with('-') && n.contains(':') && !n.contains("://"))
                {
                    i += 1;
                    if let Some((k, v)) = kv(&words[i], ':') {
                        spec.headers.insert(k, v);
                    }
                }
            }
            // Unknown flags: Claude's own before the target, the command's after it.
            f if f.starts_with('-') && positional.len() < 2 => {}
            _ => positional.push(w.clone()),
        }
        i += 1;
    }
    let mut it = positional.into_iter();
    let name = it.next()?;
    let target = it.next()?;
    let transport = transport.unwrap_or(if is_url(&target) {
        url_transport(&target)
    } else {
        McpTransport::Stdio
    });
    spec.transport = transport;
    if transport == McpTransport::Stdio {
        spec.command = target;
        spec.args = it.collect();
    } else {
        spec.url = target;
    }
    Some(draft(Some(name), spec))
}

/// `codex mcp add <name> [--env K=V] [--url U] [--bearer-token-env-var V] [-- cmd args]` and
/// `opencode mcp add <name> [--url U] [--header K=V] [--env K=V] [--global] [-- cmd args]`.
fn from_codex_or_opencode_add(words: &[String]) -> Option<McpDraft> {
    let mut spec = McpServerSpec::default();
    let mut name: Option<String> = None;
    let mut command: Vec<String> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = &words[i];
        let (flag, inline) = match w.split_once('=') {
            Some((f, v)) if w.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (w.clone(), None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| {
                    i += 1;
                    words.get(i).cloned()
                })
                .unwrap_or_default()
        };
        match flag.as_str() {
            "--" => {
                command.extend(words[i + 1..].iter().cloned());
                break;
            }
            "--url" => spec.url = value(),
            "--bearer-token-env-var" => spec.bearer_token_env_var = value(),
            "--env" | "-e" => {
                if let Some((k, v)) = kv(&value(), '=') {
                    spec.env.insert(k, v);
                }
            }
            "--header" | "-H" => {
                let h = value();
                if let Some((k, v)) = kv(&h, ':').or_else(|| kv(&h, '=')) {
                    spec.headers.insert(k, v);
                }
            }
            "--oauth-client-id" | "--oauth-client-secret" | "--scopes" => {
                value();
            }
            f if f.starts_with('-') => {}
            _ if name.is_none() => name = Some(w.clone()),
            _ => command.push(w.clone()),
        }
        i += 1;
    }
    if !spec.url.is_empty() {
        spec.transport = url_transport(&spec.url);
    } else {
        let mut it = command.into_iter();
        spec.command = it.next()?;
        spec.args = it.collect();
    }
    Some(draft(name, spec))
}

fn from_command_line(words: &[String]) -> Option<McpDraft> {
    let mut spec = McpServerSpec::default();
    let mut i = 0;
    // `API_KEY=x npx …`
    while words.get(i).is_some_and(|w| is_env_assignment(w)) {
        if let Some((k, v)) = kv(&words[i], '=') {
            spec.env.insert(k, v);
        }
        i += 1;
    }
    let first = words.get(i)?;
    if is_url(first) {
        spec.transport = url_transport(first);
        spec.url = first.clone();
        return Some(draft(None, spec));
    }
    spec.command = first.clone();
    spec.args = words[i + 1..].to_vec();
    Some(draft(None, spec))
}

/// Strip a shell prompt and surrounding code fences.
fn clean(text: &str) -> String {
    let lines: Vec<&str> = text
        .trim()
        .lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .collect();
    let joined = lines.join("\n");
    let t = joined.trim();
    t.strip_prefix("$ ")
        .or_else(|| t.strip_prefix("> "))
        .or_else(|| t.strip_prefix("PS> "))
        .unwrap_or(t)
        .trim()
        .to_string()
}

/// Every server found in `text` (empty when nothing was recognised).
pub fn parse(text: &str) -> Vec<McpDraft> {
    let text = clean(text);
    if text.is_empty() {
        return Vec::new();
    }
    if text.starts_with('{') || text.starts_with('"') {
        if let Ok(v) = parse_value(&text) {
            return from_json(&v);
        }
        if let Ok(v) = parse_value(&format!("{{{}}}", text.trim_end_matches(','))) {
            return from_json(&v);
        }
        return Vec::new();
    }
    if text.contains("[mcp_servers") {
        return from_toml(&text);
    }
    let words = shell_words(&text);
    let lower: Vec<String> = words.iter().take(3).map(|w| w.to_lowercase()).collect();
    let cli = lower.first().map(|w| {
        std::path::Path::new(w)
            .file_name()
            .map(|n| n.to_string_lossy().trim_end_matches(".exe").to_string())
            .unwrap_or_default()
    });
    let sub: Vec<&str> = lower.iter().skip(1).map(String::as_str).collect();
    match (cli.as_deref(), sub.as_slice()) {
        (Some("claude"), ["mcp", "add-json"]) => {
            let name = words.get(3).cloned();
            let json = words.get(4).and_then(|j| parse_value(j).ok());
            json.as_ref()
                .and_then(spec_any)
                .map(|s| vec![draft(name, s)])
                .unwrap_or_default()
        }
        (Some("claude"), ["mcp", "add"]) => from_claude_add(&words[3..]).into_iter().collect(),
        (Some("codex" | "opencode"), ["mcp", "add"]) => from_codex_or_opencode_add(&words[3..])
            .into_iter()
            .collect(),
        _ => from_command_line(&words).into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> McpDraft {
        let mut v = parse(text);
        assert_eq!(v.len(), 1, "{text}: {v:?}");
        v.remove(0)
    }

    #[test]
    fn shell_words_handle_quotes_and_continuations() {
        assert_eq!(
            shell_words("a 'b c' \"d \\\"e\\\"\" f\\ g \\\n h"),
            ["a", "b c", "d \"e\"", "f g", "h"]
        );
        assert_eq!(shell_words("x ''"), ["x", ""]);
    }

    #[test]
    fn claude_add_commands() {
        let d = one("claude mcp add --transport http sentry https://mcp.sentry.dev/mcp");
        assert_eq!(
            (d.name.as_str(), d.spec.transport, d.spec.url.as_str()),
            ("sentry", McpTransport::Http, "https://mcp.sentry.dev/mcp")
        );

        let d =
            one("claude mcp add my-server -e API_KEY=xxx OTHER=1 -- node ./my-server.js --port 3");
        assert_eq!(d.name, "my-server");
        assert_eq!(d.spec.command, "node");
        assert_eq!(d.spec.args, ["./my-server.js", "--port", "3"]);
        assert_eq!(d.spec.env.get("API_KEY").map(String::as_str), Some("xxx"));
        assert_eq!(d.spec.env.len(), 2);

        let d = one(
            "$ claude mcp add --transport http corridor https://app.corridor.dev/api/mcp --header \"Authorization: Bearer abc\"",
        );
        assert_eq!(
            d.spec.headers.get("Authorization").map(String::as_str),
            Some("Bearer abc")
        );

        let d = one("claude mcp add -s user -t sse linear https://mcp.linear.app/sse");
        assert_eq!(d.spec.transport, McpTransport::Sse);

        let d = one(
            "claude mcp add-json weather '{\"type\":\"stdio\",\"command\":\"/path/weather\",\"args\":[\"--x\"]}'",
        );
        assert_eq!(
            (d.name.as_str(), d.spec.command.as_str()),
            ("weather", "/path/weather")
        );

        let d =
            one("claude mcp add airtable --env AIRTABLE_API_KEY=K -- npx -y airtable-mcp-server");
        assert_eq!(d.spec.args, ["-y", "airtable-mcp-server"]);
    }

    #[test]
    fn codex_and_opencode_add_commands() {
        let d = one("codex mcp add context7 --env K=V -- npx -y @upstash/context7-mcp");
        assert_eq!(
            (d.name.as_str(), d.spec.command.as_str()),
            ("context7", "npx")
        );
        assert_eq!(d.spec.env.get("K").map(String::as_str), Some("V"));
        let d = one(
            "codex mcp add figma --url https://mcp.figma.com/mcp --bearer-token-env-var FIGMA_TOKEN",
        );
        assert_eq!(d.spec.bearer_token_env_var, "FIGMA_TOKEN");
        assert_eq!(d.spec.transport, McpTransport::Http);
        let d = one(
            "opencode mcp add sentry --url https://mcp.sentry.dev/mcp --header 'X-Key=abc' --global",
        );
        assert_eq!(d.spec.headers.get("X-Key").map(String::as_str), Some("abc"));
    }

    #[test]
    fn json_dialects() {
        let v = parse(
            r#"{ "mcpServers": { "fs": { "command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"] }, "gh": { "type": "http", "url": "https://api.githubcopilot.com/mcp/" } } }"#,
        );
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "fs");
        assert_eq!(v[1].spec.transport, McpTransport::Http);

        // VS Code
        let d = one(
            r#"{"servers": {"playwright": {"type": "stdio", "command": "npx", "args": ["@playwright/mcp@latest"]}}}"#,
        );
        assert_eq!(d.name, "playwright");
        // OpenCode, V1 and V2, with comments
        let d = one(
            "{\n // c\n \"mcp\": { \"jira\": { \"type\": \"remote\", \"url\": \"https://jira.example.com/mcp\", \"enabled\": true } } }",
        );
        assert_eq!(
            (d.name.as_str(), d.spec.transport),
            ("jira", McpTransport::Http)
        );
        let d = one(
            r#"{"mcp": {"servers": {"x": {"type": "local", "command": ["bun", "x.ts"], "environment": {"A": "1"}}}}}"#,
        );
        assert_eq!(
            (d.spec.command.as_str(), d.spec.args.len(), d.spec.env.len()),
            ("bun", 1, 1)
        );
        // A fragment and a bare server
        let d = one(r#""context7": { "url": "https://mcp.context7.com/mcp" },"#);
        assert_eq!(d.name, "context7");
        let d = one(r#"{ "command": "uvx", "args": ["mcp-server-fetch"] }"#);
        assert_eq!(d.name, "fetch");
        // Windsurf `serverUrl`
        let d = one(r#"{"mcpServers": {"w": {"serverUrl": "https://x.example.com/sse"}}}"#);
        assert_eq!(d.spec.transport, McpTransport::Sse);
    }

    #[test]
    fn toml_and_plain_lines() {
        let v = parse(
            "[mcp_servers.docs]\ncommand = \"docs-server\"\nargs = [\"--port\", \"4000\"]\n\n[mcp_servers.figma]\nurl = \"https://mcp.figma.com/mcp\"\nbearer_token_env_var = \"FIGMA\"\n",
        );
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].spec.args, ["--port", "4000"]);
        assert_eq!(v[1].spec.bearer_token_env_var, "FIGMA");

        let d = one("npx -y @modelcontextprotocol/server-postgres postgresql://localhost/db");
        assert_eq!(d.name, "postgres");
        let d = one("GITHUB_TOKEN=abc docker run -i --rm ghcr.io/github/github-mcp-server");
        assert_eq!((d.name.as_str(), d.spec.env.len()), ("github", 1));
        let d = one("https://mcp.sentry.dev/mcp");
        assert_eq!(
            (d.name.as_str(), d.spec.transport),
            ("sentry", McpTransport::Http)
        );
        let d = one("```bash\nuvx mcp-server-git --repository .\n```");
        assert_eq!(d.name, "git");
        assert!(parse("   ").is_empty());
        assert!(parse("{ not json").is_empty());
    }

    #[test]
    fn names() {
        assert_eq!(name_from_url("http://localhost:64342/stream"), "stream");
        assert_eq!(
            name_from_url("https://api.githubcopilot.com/mcp/"),
            "githubcopilot"
        );
        assert_eq!(name_from_url("https://mcp.context7.com/mcp"), "context7");
        assert_eq!(
            name_from_command("/usr/local/bin/tokensave", &["serve".into()]),
            "tokensave"
        );
        assert_eq!(
            name_from_command("npx", &["-y".into(), "@playwright/mcp@latest".into()]),
            "playwright"
        );
        assert_eq!(
            name_from_command("pnpm", &["dlx".into(), "tavily-mcp@0.1".into()]),
            "tavily"
        );
        assert_eq!(sanitize_name(" My Server! "), "my-server");
    }
}
