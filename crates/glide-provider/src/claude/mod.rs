//! Claude Code CLI provider: `claude -p` in stream-json mode, on the user's own login.
//!
//! One long-lived process per session keeps the model warm, takes messages mid-turn and
//! can be interrupted without losing the conversation.

mod args;
mod parse;
mod session;

use crate::cli_env::{child_path, find_binary};
use crate::{Dictation, Health, ModelInfo, Provider, SessionSpec, Started};
use std::process::Command;

pub struct ClaudeCli {
    binary: String,
}

impl Default for ClaudeCli {
    fn default() -> Self {
        Self { binary: find_binary("claude", "GLIDE_CLAUDE_BIN") }
    }
}

impl Provider for ClaudeCli {
    fn id(&self) -> &'static str {
        "claude"
    }

    /// Claude Code has voice dictation.
    fn dictation(&self) -> Option<Dictation> {
        Some(Dictation::ClaudeCode { binary: self.binary.clone(), path: child_path() })
    }

    fn label(&self) -> &'static str {
        "Claude"
    }

    fn models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo::new("haiku", "Haiku", "fastest"), ModelInfo::new("sonnet", "Sonnet", "balanced"), ModelInfo::new("opus", "Opus", "smartest")]
    }

    fn default_model(&self) -> String {
        "sonnet".into()
    }

    fn efforts(&self) -> &'static [&'static str] {
        &["low", "medium", "high"]
    }

    /// Full model names (`claude-opus-5-5`) and the long-context form (`opus[1m]`) go to Claude
    /// Code as written, as before there was a list.
    fn accepts_model(&self, id: &str) -> bool {
        let base = id.strip_suffix("[1m]").unwrap_or(id);
        base.starts_with("claude-") || self.models().iter().any(|m| m.id == base)
    }

    /// `opus`, `opus[1m]` and `claude-opus-5-5` are one model to ask (different versions of a
    /// family too: neither is the other's expert).
    fn same_model(&self, a: &str, b: &str) -> bool {
        let family = |id: &str| self.models().into_iter().find(|m| id.contains(&m.id)).map(|m| m.id);
        a == b || (family(a).is_some() && family(a) == family(b))
    }

    /// Claude Code also takes these; the sheet doesn't offer them (slower for desk tasks).
    fn accepts_effort(&self, effort: &str) -> bool {
        matches!(effort, "low" | "medium" | "high" | "xhigh" | "max")
    }

    fn sign_in_hint(&self) -> String {
        "Sign in to Claude Code: run `claude` in Terminal, log in, then try again.".into()
    }

    fn is_sign_in_problem(&self, error: &str) -> bool {
        let e = error.to_lowercase();
        ["not logged in", "/login", "invalid api key", "authentication", "oauth token"].iter().any(|k| e.contains(k))
    }

    fn tool_note(&self, tool: &str) -> Option<&'static str> {
        match tool {
            "WebSearch" => Some("Searching the web"),
            "WebFetch" => Some("Reading a web page"),
            _ => None,
        }
    }

    fn health(&self) -> Health {
        match Command::new(&self.binary).arg("--version").env("PATH", child_path()).output() {
            Ok(o) if o.status.success() => Health {
                installed: true,
                version: Some(String::from_utf8_lossy(&o.stdout).trim().to_string()),
                detail: "Runs on your Claude subscription through Claude Code, which also hears what you say: while you talk, the sound goes to Anthropic to be written down.".into(),
            },
            Ok(o) => Health {
                installed: false,
                version: None,
                detail: String::from_utf8_lossy(&o.stderr).trim().to_string(),
            },
            Err(_) => Health {
                installed: false,
                version: None,
                detail: "Claude Code isn't installed. Install it, run `claude` once to sign in, then reopen Glide.".into(),
            },
        }
    }

    fn start(&self, spec: SessionSpec) -> Result<Started, String> {
        session::spawn(&self.binary, &args::build(&spec), &spec.cwd)
    }
}

#[cfg(test)]
mod choice_tests {
    use super::ClaudeCli;
    use crate::{resolve_effort, resolve_model};

    #[test]
    fn full_names_long_context_and_high_efforts_go_through() {
        let p = ClaudeCli::default();
        assert_eq!(resolve_model(&p, "claude-opus-5-5"), "claude-opus-5-5");
        assert_eq!(resolve_model(&p, "opus[1m]"), "opus[1m]");
        assert_eq!(resolve_model(&p, "gpt-6-luna"), "sonnet");
        assert_eq!(resolve_effort(&p, Some("max")).as_deref(), Some("max"));
        assert_eq!(resolve_effort(&p, Some("minimal")).as_deref(), Some("low"));
    }
}
