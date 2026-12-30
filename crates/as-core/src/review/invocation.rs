//! How each CLI is started so that it cannot change anything.

use crate::agents::env::EnvOverrides;
use crate::agents::shell::{Os, ShellConfig, SpawnSpec, wrap_with_shell};
use crate::types::ProviderId;

/// Claude: only the tools that read exist, and nothing asks. (Plan mode is not read-only.)
const CLAUDE_TOOLS: &str = "Read,Glob,Grep";

/// OpenCode has no sandbox, so its permissions are all there is. `*` comes first: the last rule
/// that matches wins. The same rules are set for the agent `run` uses, because an agent's own
/// rules (a project's `opencode.json` may have some) win over the global ones.
macro_rules! permission {
    () => {
        r#"{"*":"deny","read":{"*":"allow","*.env":"deny","*.env.*":"deny","*.env.example":"allow"},"grep":"allow","glob":"allow","list":"allow","edit":"deny","write":"deny","patch":"deny","bash":"deny","shell":"deny","task":"deny","webfetch":"deny","websearch":"deny"}"#
    };
}
const OPENCODE_CONFIG: &str = concat!(
    r#"{"permission":"#,
    permission!(),
    r#","default_agent":"build","agent":{"build":{"permission":"#,
    permission!(),
    "}}}"
);

const CONFIG_ENV: &str = "OPENCODE_CONFIG_CONTENT";
/// Merged over the permissions of the config, so the user's own must not reach a review.
const PERMISSION_ENV: &str = "OPENCODE_PERMISSION";

/// One reviewer process: what follows the program, its environment and its standard input.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Invocation {
    /// The program that was checked; the provider's command name when `None`.
    pub program: Option<String>,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub unset: Vec<String>,
    /// The prompt: too long for a command line.
    pub stdin: String,
}

/// A model name or effort goes on a command line (on Windows possibly through `cmd.exe`).
fn plain(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:/@-[]".contains(c))
}

/// Arguments and environment of a read-only reviewer (`program` and `stdin` are left empty).
/// `opencode_major` matters for OpenCode only; without it there is no review.
pub fn invocation(
    provider: ProviderId,
    model: &str,
    reasoning_effort: Option<&str>,
    opencode_major: Option<u32>,
) -> Result<Invocation, String> {
    if !plain(model) {
        return Err(format!("invalid model name: {model:?}"));
    }
    let effort = reasoning_effort.filter(|e| !e.is_empty());
    if let Some(e) = effort.filter(|e| !plain(e)) {
        return Err(format!("invalid reasoning effort: {e:?}"));
    }
    let strings = |a: &[&str]| a.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    let mut out = Invocation::default();
    match provider {
        ProviderId::Claude => {
            out.args = strings(&[
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--model",
                model,
                "--tools",
                CLAUDE_TOOLS,
                "--permission-mode",
                "dontAsk",
                "--strict-mcp-config",
                // The reviewed agent could have put a hook into the project's settings.
                "--setting-sources",
                "user",
            ]);
        }
        ProviderId::Codex => {
            out.args = strings(&[
                "exec",
                "--sandbox",
                "read-only",
                "--skip-git-repo-check",
                "--json",
                "--model",
                model,
            ]);
            if let Some(effort) = effort {
                out.args
                    .extend(["-c".into(), format!("model_reasoning_effort=\"{effort}\"")]);
            }
            out.args.push("-".into());
        }
        ProviderId::Opencode => {
            let Some(major) = opencode_major else {
                return Err(
                    "The OpenCode version could not be read, so it cannot be kept from changing files. Pick another reviewer."
                        .into(),
                );
            };
            out.args = strings(&["run", "--model", model]);
            if major >= 2 {
                // Else a shared background service, without this environment, answers.
                out.args.push("--standalone".into());
            }
            out.env = vec![(CONFIG_ENV.into(), OPENCODE_CONFIG.into())];
            out.unset = vec![PERMISSION_ENV.into()];
        }
    }
    Ok(out)
}

impl Invocation {
    pub fn env_overrides(&self) -> EnvOverrides {
        let mut out: EnvOverrides = self.unset.iter().map(|k| (k.clone(), None)).collect();
        out.extend(self.env.iter().map(|(k, v)| (k.clone(), Some(v.clone()))));
        out
    }

    /// The process to start. A login shell runs the user's profile, which could set the
    /// environment again: `env` sets it after that. Windows' PowerShell skips the profile, but
    /// a custom shell might not, so there the program is started directly.
    pub fn spawn_spec(&self, command: &str, shell: &ShellConfig, os: Os) -> SpawnSpec {
        let mut spec = SpawnSpec {
            cmd: self.program.clone().unwrap_or_else(|| command.to_string()),
            args: self.args.clone(),
        };
        let has_env = !self.env.is_empty() || !self.unset.is_empty();
        if has_env {
            if os == Os::Windows {
                return spec;
            }
            let mut args = Vec::new();
            for name in &self.unset {
                args.extend(["-u".to_string(), name.clone()]);
            }
            args.extend(self.env.iter().map(|(k, v)| format!("{k}={v}")));
            args.push(spec.cmd);
            args.append(&mut spec.args);
            spec = SpawnSpec {
                cmd: "env".into(),
                args,
            };
        }
        wrap_with_shell(&spec, shell, os, &crate::agents::env::process_env())
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    const RULES: &str = r#"{"*":"deny","read":{"*":"allow","*.env":"deny","*.env.*":"deny","*.env.example":"allow"},"grep":"allow","glob":"allow","list":"allow","edit":"deny","write":"deny","patch":"deny","bash":"deny","shell":"deny","task":"deny","webfetch":"deny","websearch":"deny"}"#;

    fn build(provider: ProviderId, effort: Option<&str>, major: Option<u32>) -> Invocation {
        invocation(provider, "m", effort, major).unwrap()
    }

    #[test]
    fn claude_gets_only_reading_tools() {
        let i = build(ProviderId::Claude, Some("high"), None);
        assert_eq!(
            i.args,
            [
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--model",
                "m",
                "--tools",
                "Read,Glob,Grep",
                "--permission-mode",
                "dontAsk",
                "--strict-mcp-config",
                "--setting-sources",
                "user"
            ]
        );
        assert!(i.env.is_empty() && i.unset.is_empty());
    }

    #[test]
    fn codex_runs_in_the_read_only_sandbox_and_reads_the_prompt_from_stdin() {
        let i = build(ProviderId::Codex, Some("low"), None);
        assert_eq!(
            i.args,
            [
                "exec",
                "--sandbox",
                "read-only",
                "--skip-git-repo-check",
                "--json",
                "--model",
                "m",
                "-c",
                "model_reasoning_effort=\"low\"",
                "-"
            ]
        );
        assert!(i.env.is_empty() && i.unset.is_empty());
    }

    #[test]
    fn opencode_is_denied_everything_but_reading() {
        let config = format!(
            r#"{{"permission":{RULES},"default_agent":"build","agent":{{"build":{{"permission":{RULES}}}}}}}"#
        );
        serde_json::from_str::<serde_json::Value>(&config).unwrap();
        for (major, args) in [
            (1, vec!["run", "--model", "m"]),
            (2, vec!["run", "--model", "m", "--standalone"]),
        ] {
            let i = build(ProviderId::Opencode, None, Some(major));
            assert_eq!(i.args, args);
            assert_eq!(
                i.env,
                [("OPENCODE_CONFIG_CONTENT".to_string(), config.clone())]
            );
            assert_eq!(i.unset, ["OPENCODE_PERMISSION"]);
        }
        assert!(invocation(ProviderId::Opencode, "m", None, None).is_err());
    }

    #[test]
    fn options_cannot_be_smuggled_in() {
        for model in ["", "--yolo", "a b", "a&calc", "a\"b"] {
            assert!(invocation(ProviderId::Codex, model, None, None).is_err());
        }
        assert!(invocation(ProviderId::Codex, "m", Some("low\" x"), None).is_err());
        assert!(invocation(ProviderId::Opencode, "a/b-1.2:x", None, Some(1)).is_ok());
    }

    #[test]
    fn the_environment_is_set_after_the_login_shell() {
        let mut i = build(ProviderId::Opencode, None, Some(1));
        i.program = Some("/bin/opencode".into());
        let spec = i.spawn_spec("opencode", &ShellConfig::direct(), Os::Linux);
        assert_eq!(spec.cmd, "env");
        assert_eq!(spec.args[..2], ["-u", "OPENCODE_PERMISSION"]);
        assert!(spec.args[2].starts_with("OPENCODE_CONFIG_CONTENT={"));
        assert_eq!(spec.args[3..], ["/bin/opencode", "run", "--model", "m"]);
        let windows = i.spawn_spec("opencode", &ShellConfig::default(), Os::Windows);
        assert_eq!(windows.cmd, "/bin/opencode");
        assert_eq!(
            i.env_overrides().get("OPENCODE_PERMISSION"),
            Some(&None::<String>)
        );
    }
}
