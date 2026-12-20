//! Gemini CLI provider: `gemini --acp` (Agent Client Protocol over stdio), on the user's own
//! Google sign-in or Gemini API key.
//!
//! One long-lived process per session keeps the model warm and the conversation going; a turn
//! can be cancelled without losing it. Gemini CLI can't take a message into a running turn
//! (a second prompt aborts the first), so a message sent mid-turn goes out as the next turn
//! the moment this one ends. Tools are locked down by settings Glide writes for each session,
//! and Gemini runs in a home of Glide's that holds only the user's sign-in (see `config.rs`):
//! Gemini's web search and fetch and Glide's MCP server, nothing else; none of the user's
//! GEMINI.md, extensions, skills or MCP servers.

mod acp;
mod config;
mod session;

use crate::cli_env::{child_path, find_binary};
use crate::{Health, ModelInfo, Provider, SessionSpec, Started};
use std::path::{Path, PathBuf};

const INSTALL: &str = "npm install -g @google/gemini-cli";

pub struct GeminiCli {
    binary: String,
}

impl Default for GeminiCli {
    fn default() -> Self {
        Self { binary: locate() }
    }
}

/// The `gemini` binary: `GLIDE_GEMINI_BIN`, the usual install folders, then npm's global
/// folders (nvm, volta, a custom npm prefix), which a GUI app's PATH never includes.
fn locate() -> String {
    let found = find_binary("gemini", "GLIDE_GEMINI_BIN");
    if found != "gemini" {
        return found;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let mut candidates: Vec<PathBuf> = [".npm-global/bin", ".volta/bin", ".bun/bin", "Library/pnpm", ".local/share/pnpm"]
        .iter()
        .map(|d| Path::new(&home).join(d).join("gemini"))
        .collect();
    // nvm: the newest Node first.
    if let Ok(dirs) = std::fs::read_dir(Path::new(&home).join(".nvm/versions/node")) {
        let mut nodes: Vec<PathBuf> = dirs.filter_map(Result::ok).map(|d| d.path().join("bin/gemini")).collect();
        nodes.sort_by_key(|p| std::cmp::Reverse(node_version(p)));
        candidates.extend(nodes);
    }
    candidates.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|d| d.join("gemini")));
    candidates.into_iter().find(|p| p.exists()).map_or(found, |p| p.display().to_string())
}

/// `[22, 3, 0]` from `…/node/v22.3.0/bin/gemini`, for sorting.
fn node_version(bin: &Path) -> Vec<u64> {
    let v = bin.ancestors().nth(2).and_then(Path::file_name).and_then(|n| n.to_str()).unwrap_or_default();
    v.trim_start_matches('v').split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

/// PATH for the child: the binary's own folder first, since an npm-installed `gemini` is a
/// `#!/usr/bin/env node` script and its Node lives next to it (nvm, volta).
fn path_for(binary: &str) -> String {
    match Path::new(binary).parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => format!("{}:{}", dir.display(), child_path()),
        None => child_path(),
    }
}

/// The CLI's version from its package.json, without starting Node (a second or so).
fn version(binary: &str) -> Option<String> {
    let real = std::fs::canonicalize(binary).ok()?;
    let pkg = real.ancestors().skip(1).take(3).map(|d| d.join("package.json")).find(|p| p.exists())?;
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(pkg).ok()?).ok()?;
    (v["name"] == "@google/gemini-cli").then(|| v["version"].as_str().map(String::from)).flatten()
}

/// The user's own Gemini CLI folder: `~/.gemini`, or under `GEMINI_CLI_HOME` if they set one.
fn user_gemini_dir(home: &Path, env: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    env("GEMINI_CLI_HOME").filter(|h| !h.trim().is_empty()).map_or_else(|| home.to_path_buf(), PathBuf::from).join(".gemini")
}

fn real_home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

/// Whether the user looks signed in: Google sign-in credentials, an API key Gemini CLI will
/// read (the environment or its .env files), or an auth method chosen in its settings.
fn signed_in(home: &Path, env: &dyn Fn(&str) -> Option<String>) -> bool {
    let gemini = user_gemini_dir(home, env);
    let has_env = ["GEMINI_API_KEY", "GOOGLE_API_KEY", "GOOGLE_GENAI_USE_VERTEXAI", "GOOGLE_GENAI_USE_GCA", "GOOGLE_GEMINI_BASE_URL"]
        .iter()
        .any(|k| env(k).is_some_and(|v| !v.trim().is_empty()));
    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let google_creds = gemini.join("oauth_creds.json").exists();
    // "Sign in with Google" chosen but its credentials gone would have Gemini open a browser to
    // sign in again when the session starts: that's signed out.
    let chosen = config::string_value(&read(gemini.join("settings.json")), "selectedType").is_some_and(|t| t != "oauth-personal");
    has_env || google_creds || chosen || [gemini.join(".env"), home.join(".env")].into_iter().any(|p| read(p).contains("GEMINI_API_KEY="))
}

impl Provider for GeminiCli {
    fn id(&self) -> &'static str {
        "gemini"
    }

    fn label(&self) -> &'static str {
        "Gemini"
    }

    /// The CLI's own aliases: each resolves to the newest model of its kind the account can use
    /// (a Gemini 3 preview where the account has it, else the current GA model).
    fn models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo::new("flash-lite", "Flash-Lite", "fastest"), ModelInfo::new("flash", "Flash", "balanced"), ModelInfo::new("pro", "Pro", "smartest")]
    }

    fn default_model(&self) -> String {
        "flash".into()
    }

    /// How hard the model thinks before it answers (see `config::effort_overrides`).
    fn efforts(&self) -> &'static [&'static str] {
        &["low", "high"]
    }

    fn sign_in_hint(&self) -> String {
        "Sign in to Gemini CLI: run `gemini` in Terminal and pick “Sign in with Google” (or set GEMINI_API_KEY), then try again.".into()
    }

    fn is_sign_in_problem(&self, error: &str) -> bool {
        let e = error.to_lowercase();
        [
            "api key",
            "authentication",
            "auth method",
            "unauthenticated",
            "unauthorized",
            "credentials",
            "manual authorization",
            "not logged in",
            "log in",
            "login required",
            "sign in",
            "oauth",
        ]
        .iter()
        .any(|k| e.contains(k))
    }

    fn tool_note(&self, tool: &str) -> Option<&'static str> {
        match tool {
            "google_web_search" => Some("Searching the web"),
            "web_fetch" => Some("Reading a web page"),
            _ => None,
        }
    }

    fn health(&self) -> Health {
        let installed = Path::new(&self.binary).is_file();
        if !installed {
            return Health { installed: false, version: None, detail: format!("Gemini CLI isn't installed. Install it with `{INSTALL}`, run `gemini` once to sign in, then reopen Glide.") };
        }
        let version = version(&self.binary);
        if !signed_in(&real_home(), &|k| std::env::var(k).ok()) {
            return Health { installed: false, version, detail: "Gemini CLI isn't signed in. Run `gemini` in Terminal once to sign in with Google (or set GEMINI_API_KEY).".into() };
        }
        Health { installed: true, version, detail: "Runs on your Google account through the Gemini CLI.".into() }
    }

    fn start(&self, spec: SessionSpec) -> Result<Started, String> {
        let user_gemini = user_gemini_dir(&real_home(), &|k| std::env::var(k).ok());
        session::spawn(&self.binary, path_for(&self.binary), &spec, &user_gemini)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{resolve_effort, resolve_model};

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("glide-gemini-home-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(".gemini")).unwrap();
        d
    }

    #[test]
    fn fastest_model_first_and_flash_by_default() {
        let g = GeminiCli { binary: "gemini".into() };
        assert_eq!(g.models()[0].id, "flash-lite");
        assert_eq!(resolve_model(&g, "sonnet"), "flash");
        assert_eq!(resolve_model(&g, "pro"), "pro");
        assert_eq!(resolve_effort(&g, Some("max")).as_deref(), Some("low"));
        assert_eq!(resolve_effort(&g, Some("medium")).as_deref(), Some("low"));
    }

    #[test]
    fn sign_in_evidence() {
        let none = |_: &str| None;
        let h = home("empty");
        assert!(!signed_in(&h, &none));
        assert!(signed_in(&h, &|k| (k == "GEMINI_API_KEY").then(|| "k".into())));
        assert!(!signed_in(&h, &|k| (k == "GEMINI_API_KEY").then(|| " ".into())));
        std::fs::write(h.join(".gemini/settings.json"), r#"{ "security": { "auth": { "selectedType": "gemini-api-key" } } }"#).unwrap();
        assert!(signed_in(&h, &none));
        // Google sign-in chosen, its credentials gone: signed out.
        std::fs::write(h.join(".gemini/settings.json"), r#"{ "security": { "auth": { "selectedType": "oauth-personal" } } }"#).unwrap();
        assert!(!signed_in(&h, &none));
        let h = home("oauth");
        std::fs::write(h.join(".gemini/oauth_creds.json"), "{}").unwrap();
        assert!(signed_in(&h, &none));
        let h = home("dotenv");
        std::fs::write(h.join(".gemini/.env"), "GEMINI_API_KEY=abc\n").unwrap();
        assert!(signed_in(&h, &none));
    }

    #[test]
    fn missing_binary_says_how_to_install() {
        let h = GeminiCli { binary: "/nonexistent/gemini".into() }.health();
        assert!(!h.installed);
        assert!(h.detail.contains(INSTALL));
    }

    #[test]
    fn recognises_its_sign_in_errors() {
        let g = GeminiCli { binary: "gemini".into() };
        for e in [
            "Gemini API key is missing or not configured.",
            "Authentication required.",
            "API key not valid. Please pass a valid API key.",
            "Manual authorization is required but the current session is non-interactive.",
            "Please set an Auth method in your settings",
        ] {
            assert!(g.is_sign_in_problem(e), "{e}");
        }
        assert!(!g.is_sign_in_problem("Rate limit exceeded. Try again later."));
    }

    #[test]
    fn tool_notes_name_its_web_tools() {
        let g = GeminiCli { binary: "gemini".into() };
        assert_eq!(g.tool_note("google_web_search"), Some("Searching the web"));
        assert_eq!(g.tool_note("web_fetch"), Some("Reading a web page"));
        assert_eq!(g.tool_note("mcp__glide__act"), None);
    }

    /// Starts the real CLI (`GLIDE_GEMINI_BIN=… cargo test -p glide-provider -- --ignored live_`).
    /// Signed in, a turn runs to its end; signed out, the session reports a sign-in problem
    /// Glide recognises and stops.
    #[test]
    #[ignore = "starts the real Gemini CLI"]
    fn live_session_answers_or_reports_sign_in() {
        use crate::{AgentEvent, ToolProfile};
        use std::time::{Duration, Instant};
        let g = GeminiCli::default();
        let cwd = std::env::temp_dir().join(format!("glide-gemini-live-{}", std::process::id()));
        let spec = SessionSpec { system_prompt: "Answer in one word.".into(), model: "flash".into(), effort: Some("low".into()), profile: ToolProfile::WebOnly, hard: false, mcp: None, cwd };
        let t0 = Instant::now();
        let (s, rx) = g.start(spec).unwrap();
        s.send("Say hello.");
        let mut events = Vec::new();
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(90)) {
            eprintln!("{:>6} ms  {ev:?}", t0.elapsed().as_millis());
            let end = matches!(ev, AgentEvent::TurnEnd { .. } | AgentEvent::Exited(_));
            events.push(ev);
            if end {
                break;
            }
        }
        match events.iter().find(|e| matches!(e, AgentEvent::Ready { .. } | AgentEvent::Error(_))) {
            Some(AgentEvent::Error(e)) => {
                assert!(g.is_sign_in_problem(e), "not seen as a sign-in problem: {e}");
                assert!(matches!(events.last(), Some(AgentEvent::Exited(_))));
                assert!(!s.is_alive());
            }
            Some(AgentEvent::Ready { .. }) => assert!(matches!(events.last(), Some(AgentEvent::TurnEnd { ok: true, .. })), "{events:?}"),
            _ => panic!("neither ready nor an error: {events:?}"),
        }
        s.kill();
    }

    /// A signed-in run against an MCP server at `GLIDE_GEMINI_TEST_MCP` offering a `ping` tool:
    /// the call goes through Glide's server (approved without asking), a message sent mid-turn
    /// becomes the next turn, and an interrupt ends a turn but not the conversation.
    #[test]
    #[ignore = "starts the real Gemini CLI, signed in, with a test MCP server"]
    fn live_turns_with_glides_mcp_server() {
        use crate::{AgentEvent, McpEndpoint, ToolProfile};
        use std::sync::mpsc::Receiver;
        use std::time::{Duration, Instant};
        let Ok(url) = std::env::var("GLIDE_GEMINI_TEST_MCP") else { return };
        let g = GeminiCli::default();
        let cwd = std::env::temp_dir().join(format!("glide-gemini-live-mcp-{}", std::process::id()));
        let mcp = Some(McpEndpoint { name: "glide".into(), url, token: "test-token".into() });
        let spec = SessionSpec { system_prompt: "You are Glide's test agent.".into(), model: "flash".into(), effort: Some("low".into()), profile: ToolProfile::Desk, hard: false, mcp, cwd };
        let t0 = Instant::now();
        let (s, rx) = g.start(spec).unwrap();
        let until_turn_end = |rx: &Receiver<AgentEvent>, out: &mut Vec<AgentEvent>| {
            while let Ok(ev) = rx.recv_timeout(Duration::from_secs(90)) {
                eprintln!("{:>6} ms  {ev:?}", t0.elapsed().as_millis());
                let end = matches!(ev, AgentEvent::TurnEnd { .. } | AgentEvent::Exited(_));
                out.push(ev);
                if end {
                    return;
                }
            }
            panic!("no turn end");
        };
        let mut ev = Vec::new();
        s.send("Call the glide tool named ping once, then say done.");
        // Wait for the tool call, then speak mid-turn.
        while let Ok(e) = rx.recv_timeout(Duration::from_secs(90)) {
            eprintln!("{:>6} ms  {e:?}", t0.elapsed().as_millis());
            let tool = matches!(&e, AgentEvent::ToolUse { .. });
            ev.push(e);
            if tool {
                break;
            }
        }
        s.send("Thanks, that's all.");
        until_turn_end(&rx, &mut ev);
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Ready { .. })), "{ev:?}");
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolUse { name, .. } if name == "mcp__glide__ping")), "{ev:?}");
        assert!(matches!(ev.last(), Some(AgentEvent::TurnEnd { ok: true, .. })), "{ev:?}");
        // The mid-turn message is the next turn.
        let mut second = Vec::new();
        until_turn_end(&rx, &mut second);
        assert!(matches!(second.last(), Some(AgentEvent::TurnEnd { ok: true, .. })), "{second:?}");
        // A long turn, interrupted, then the conversation goes on.
        s.send("Take it slow: count to thirty.");
        std::thread::sleep(Duration::from_millis(2500));
        s.interrupt();
        let mut third = Vec::new();
        until_turn_end(&rx, &mut third);
        assert!(matches!(third.last(), Some(AgentEvent::TurnEnd { interrupted: true, .. })), "{third:?}");
        s.send("Still there?");
        let mut fourth = Vec::new();
        until_turn_end(&rx, &mut fourth);
        assert!(matches!(fourth.last(), Some(AgentEvent::TurnEnd { ok: true, .. })), "{fourth:?}");
        s.kill();
    }

    #[test]
    fn child_path_starts_with_the_binarys_folder() {
        assert!(path_for("/Users/x/.nvm/versions/node/v22.1.0/bin/gemini").starts_with("/Users/x/.nvm/versions/node/v22.1.0/bin:"));
        assert_eq!(path_for("gemini"), child_path());
        assert_eq!(node_version(Path::new("/h/.nvm/versions/node/v22.10.1/bin/gemini")), vec![22, 10, 1]);
    }
}
