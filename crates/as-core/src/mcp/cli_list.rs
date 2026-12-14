//! Parse the output of `claude mcp list`: one line per server, `<name>: <command or URL> - <status>`.
//! It is Claude's own view, so it covers what Agent Studio cannot check itself: OAuth tokens Claude
//! holds, `.mcp.json` approvals and claude.ai connectors.

use super::McpHealthState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliServerStatus {
    pub name: String,
    pub target: String,
    pub state: McpHealthState,
    /// The status text as printed ("Needs authentication", "Failed to connect", ...).
    pub status: String,
}

/// Map Claude's status text to a state.
pub fn state_of(status: &str) -> McpHealthState {
    let s = status.to_ascii_lowercase();
    if s.contains("connected") && !s.contains("not connected") && !s.contains("disconnected") {
        McpHealthState::Connected
    } else if s.contains("auth") || s.contains("sign in") || s.contains("login") {
        McpHealthState::NeedsAuth
    } else if s.contains("pending") || s.contains("approval") {
        McpHealthState::Pending
    } else if s.contains("disabled") {
        McpHealthState::Disabled
    } else if s.contains("fail")
        || s.contains("error")
        || s.contains("timed out")
        || s.contains("timeout")
    {
        McpHealthState::Failed
    } else {
        McpHealthState::NotChecked
    }
}

/// Status markers Claude prints before the text.
const MARKS: &[char] = &['✔', '✓', '✗', '✘', '!', '⏸', '○', '⚠', '?', '·', '-', ' '];

/// Every `name: target - status` line (other lines, like "Checking MCP server health…", are skipped).
/// The name ends at the first `": "` (plugin names contain `:` but no `": "`); the status starts after
/// the last `" - "` (URLs and arguments may contain `" - "` too, the status never does).
pub fn parse(output: &str) -> Vec<CliServerStatus> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim_end();
            let (name, rest) = line.split_once(": ")?;
            let (target, status) = rest.rsplit_once(" - ")?;
            let name = name.trim();
            if name.is_empty() || name.contains("  ") {
                return None;
            }
            let status = status.trim().trim_start_matches(MARKS).trim().to_string();
            if status.is_empty() {
                return None;
            }
            Some(CliServerStatus {
                name: name.to_string(),
                target: target.trim().to_string(),
                state: state_of(&status),
                status,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_mcp_list() {
        let out = "Checking MCP server health…\n\n\
            claude.ai Google Drive: https://drivemcp.googleapis.com/mcp/v1 - ✔ Connected\n\
            claude.ai n8n: https://n8n.example.com/mcp - ! Needs authentication\n\
            tokensave: /usr/bin/tokensave serve - ✔ Connected\n\
            headroom: npx -y headroom-mcp --mode - fast - ✗ Failed to connect\n\
            postgres: npx pg - ⏸ Pending approval\n\
            plugin:rust-analyzer-lsp:ra: /bin/ra-mcp - ✔ Connected\n\
            off: cmd - ○ Disabled\n";
        let list = parse(out);
        let got: Vec<_> = list.iter().map(|s| (s.name.as_str(), s.state)).collect();
        assert_eq!(
            got,
            [
                ("claude.ai Google Drive", McpHealthState::Connected),
                ("claude.ai n8n", McpHealthState::NeedsAuth),
                ("tokensave", McpHealthState::Connected),
                ("headroom", McpHealthState::Failed),
                ("postgres", McpHealthState::Pending),
                ("plugin:rust-analyzer-lsp:ra", McpHealthState::Connected),
                ("off", McpHealthState::Disabled),
            ]
        );
        assert_eq!(list[3].target, "npx -y headroom-mcp --mode - fast");
        assert_eq!(list[1].status, "Needs authentication");
    }

    #[test]
    fn ignores_noise() {
        assert!(
            parse("No MCP servers configured. Use `claude mcp add` to add a server.").is_empty()
        );
        assert!(parse("").is_empty());
        assert_eq!(state_of("Not checked"), McpHealthState::NotChecked);
        assert_eq!(state_of("Disconnected"), McpHealthState::NotChecked);
    }
}
