//! Claude Code CLI provider: `claude -p` in stream-json mode, on the user's own login.
//!
//! One long-lived process per session keeps the model warm, takes messages mid-turn and
//! can be interrupted without losing the conversation.

mod args;
mod parse;
mod session;

use crate::cli_env::{child_path, find_binary};
use crate::{Health, ModelInfo, Provider, SessionSpec, Started};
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

    fn sign_in_hint(&self) -> String {
        "Sign in to Claude Code: run `claude` in Terminal, log in, then try again.".into()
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
                detail: "Runs on your Claude subscription through Claude Code.".into(),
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
