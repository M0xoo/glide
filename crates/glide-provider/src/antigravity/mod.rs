//! Antigravity provider: Google's Antigravity CLI, `agy acp` (Agent Client Protocol over stdio),
//! on the user's own Google sign-in (a Google AI plan).
//!
//! One long-lived process per session keeps the model warm and the conversation going. agy
//! steers: a message sent mid-turn joins the running turn. agy's Gemini and Claude models each
//! come at several efforts, as one id (`gemini-helium-low`); Glide lists the models and maps its
//! effort setting onto them (`acp::pick`).
//!
//! The session is locked down in layers (see `config.rs`, also for what each one misses): a home
//! of Glide's holding only the user's sign-in while a session runs, a custom agent with no default
//! tools (web search and Glide's MCP tools only), deny rules for commands, files and the browser,
//! and an ACP client that sends nothing until agy has shown it runs that agent, refuses anything
//! else and stops the session at the first sign of another.

mod acp;
mod catalog;
mod config;

use crate::cli_env::{child_path, find_binary};
use crate::{Health, ModelInfo, Provider, SessionSpec, Started};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Antigravity {
    binary: String,
}

impl Default for Antigravity {
    fn default() -> Self {
        Self { binary: find_binary("agy", "GLIDE_AGY_BIN") }
    }
}

/// The user's own agy folder (`~/.gemini/antigravity-cli`), read only: their sign-in.
fn user_app_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".gemini/antigravity-cli")
}

/// A home of Glide's for one-off `agy …` calls (`--version`, `models`): every call writes logs
/// and state under its home, and that mustn't be the user's.
fn cli_home() -> PathBuf {
    std::env::temp_dir().join("glide-agy-home")
}

/// A one-off `agy …` call on Glide's own home, cut off after `max`. `signed_in`: it needs the
/// user's account, so their sign-in is there for as long as it runs.
fn cli(binary: &str, args: &[&str], signed_in: bool, max: Duration) -> Option<String> {
    if !Path::new(binary).is_file() {
        return None;
    }
    let home = cli_home();
    let app = home.join(".gemini").join(config::APP_DIR);
    let spec = SessionSpec {
        system_prompt: String::new(),
        model: String::new(),
        effort: None,
        profile: crate::ToolProfile::WebOnly,
        hard: false,
        mcp: None,
        cwd: home.clone(),
    };
    let paths = config::Paths { home: home.clone(), gemini: home.join(".gemini"), app, agent: home.join("unused.md"), agent_name: String::new() };
    // Only the sign-in and the deny rules: the same files a session gets, minus its agent.
    config::write_files(&spec, &paths, &[]).ok()?;
    let hold = config::Hold::new(&paths).ok()?; // Dropped last, its copy of the sign-in with it.
    if signed_in {
        hold.copy_sign_in(&user_app_dir()).ok()?;
    }
    let (set, remove) = config::env(&paths, child_path());
    let mut cmd = Command::new(binary);
    cmd.args(args).current_dir(&home).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    for (k, v) in set {
        cmd.env(k, v);
    }
    for k in remove {
        cmd.env_remove(k);
    }
    let mut child = cmd.spawn().ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) | Err(_) => return None,
            Ok(None) if started.elapsed() > max => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    Some(out)
}

/// Whether `text` has `words` as whole words.
fn says(text: &str, words: &str) -> bool {
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    text.match_indices(words).any(|(i, w)| !word(text[..i].chars().next_back()) && !word(text[i + w.len()..].chars().next()))
}

impl Provider for Antigravity {
    fn id(&self) -> &'static str {
        "antigravity"
    }

    fn label(&self) -> &'static str {
        "Antigravity"
    }

    fn models(&self) -> Vec<ModelInfo> {
        let binary = self.binary.clone();
        catalog::models(move || Some(catalog::parse_list(&cli(&binary, &["models"], true, Duration::from_secs(30))?)).filter(|l| !l.is_empty()))
    }

    fn default_model(&self) -> String {
        acp::DEFAULT_MODEL.into()
    }

    /// A model from the list, or one of agy's full ids (`gemini-4-neon-high`, an orchestrator).
    fn accepts_model(&self, id: &str) -> bool {
        let base = acp::strip_effort(id);
        self.models().iter().any(|m| m.id == base) || catalog::offered_ids().iter().any(|o| o == id)
    }

    /// agy's thinking levels; not every model has all four (`acp::pick` takes the nearest).
    fn efforts(&self) -> &'static [&'static str] {
        &acp::EFFORTS
    }

    fn sign_in_hint(&self) -> String {
        "Sign in to Antigravity: run `agy` in Terminal and sign in with your Google account, then try again.".into()
    }

    fn is_sign_in_problem(&self, error: &str) -> bool {
        let e = error.to_lowercase();
        [
            "authentication required",
            "not logged into antigravity",
            "not currently signed in",
            "credentials are expired or revoked",
            "couldn't log in",
            "invalid_grant",
            "unauthenticated",
            // Whole requests, not just "sign in" or "log in": an error about a catalog in some
            // folder, or a plugin's own sign-in, isn't about the user's.
            "please sign in",
            "please log in",
            "not signed in",
            "not logged in",
            "sign in again",
            "sign in to antigravity",
            "sign in with google",
            "log in with google",
        ]
        .iter()
        .any(|k| says(&e, k))
    }

    fn tool_note(&self, tool: &str) -> Option<&'static str> {
        match tool {
            "search_web" => Some("Searching the web"),
            "read_url_content" => Some("Reading a web page"),
            _ => None,
        }
    }

    fn health(&self) -> Health {
        if !Path::new(&self.binary).is_file() {
            return Health {
                installed: false,
                version: None,
                detail: "Antigravity CLI isn't installed. Install it from antigravity.google, run `agy` once to sign in, then reopen Glide.".into(),
            };
        }
        let version = cli(&self.binary, &["--version"], false, Duration::from_secs(5)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        if !user_app_dir().join(config::TOKEN).is_file() {
            return Health { installed: false, version, detail: "Antigravity isn't signed in. Run `agy` in Terminal once and sign in with Google.".into() };
        }
        Health { installed: true, version, detail: "Runs on your Google account through the Antigravity CLI.".into() }
    }

    fn start(&self, spec: SessionSpec) -> Result<Started, String> {
        std::fs::create_dir_all(&spec.cwd).map_err(|e| format!("can't create {}: {e}", spec.cwd.display()))?;
        // agy hides MCP tools behind a generic call unless each is named up front.
        let tools = match &spec.mcp {
            Some(ep) => crate::api::mcp_tool_names(ep).map_err(|e| format!("can't list Glide's tools for Antigravity: {e}"))?,
            None => Vec::new(),
        };
        let paths = config::Paths::new(&spec);
        config::write_files(&spec, &paths, &tools)?;
        let hold = config::Hold::new(&paths)?;
        hold.copy_sign_in(&user_app_dir())?;
        let (set, remove) = config::env(&paths, child_path());
        let mut cmd = Command::new(&self.binary);
        cmd.args(config::args(&paths)).current_dir(&spec.cwd);
        for (k, v) in set {
            cmd.env(k, v);
        }
        for k in remove {
            cmd.env_remove(k);
        }
        let effort = spec.effort.clone().or_else(|| self.default_effort().map(String::from)).unwrap_or_default();
        let glides = spec.mcp.as_ref().map(|m| acp::glide_tools(&m.name, &tools)).unwrap_or_default();
        let (machine, init) = acp::Machine::new(&spec.cwd.display().to_string(), &spec.model, &effort, glides, catalog::remember);
        crate::acp::spawn(cmd, machine, init, hold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{resolve_effort, resolve_model};

    #[test]
    fn fastest_model_first_and_efforts_low_to_xhigh() {
        let a = Antigravity { binary: "/nonexistent/agy".into() };
        assert_eq!(a.models()[0].id, "gemini-helium");
        assert_eq!(a.efforts(), &["low", "medium", "high", "xhigh"]);
        assert_eq!(a.default_effort(), Some("low"));
        assert_eq!(resolve_model(&a, "sonnet"), a.default_model());
        assert_eq!(resolve_model(&a, "gemini-4-neon"), "gemini-4-neon");
        assert_eq!(resolve_model(&a, "gemini-4-neon-high"), "gemini-4-neon-high");
        assert_eq!(resolve_effort(&a, Some("max")).as_deref(), Some("low"));
        assert_eq!(resolve_effort(&a, Some("xhigh")).as_deref(), Some("xhigh"));
        assert!(a.accepts_model(&a.default_model()));
    }

    #[test]
    fn missing_binary_says_how_to_install() {
        let h = Antigravity { binary: "/nonexistent/agy".into() }.health();
        assert!(!h.installed);
        assert!(h.detail.contains("agy"));
    }

    #[test]
    fn recognises_its_sign_in_errors() {
        let a = Antigravity { binary: "agy".into() };
        for e in ["Authentication required", "error getting token source: You are not logged into Antigravity.", "stored credentials are expired or revoked: oauth2: \"invalid_grant\"", "Not currently signed in."] {
            assert!(a.is_sign_in_problem(e), "{e}");
        }
        for e in ["Please sign in to continue.", "You are not logged in", "Please log in again."] {
            assert!(a.is_sign_in_problem(e), "{e}");
        }
        for e in [
            "RESOURCE_EXHAUSTED: quota exceeded",
            "can't find the catalog in /tmp",
            "no entry in the log in ~/.gemini",
            "redesign in progress",
            "The plugin \"drive\" needs the user to sign in.",
            "no new catalog in with google",
            acp::STOPPED,
            acp::NOT_LOCKED_DOWN,
        ] {
            assert!(!a.is_sign_in_problem(e), "{e}");
        }
        assert!(a.sign_in_hint().contains("`agy`"));
    }

    #[test]
    fn tool_notes_name_its_web_tools() {
        let a = Antigravity { binary: "agy".into() };
        assert_eq!(a.tool_note("search_web"), Some("Searching the web"));
        assert_eq!(a.tool_note("mcp__glide__act"), None);
    }
}

/// Against the real agy, signed in: `cargo test -p glide-provider -- --ignored antigravity_live`.
/// `GLIDE_AGY_TEST_MCP` names a test MCP server (tools `ping` and `slow_ping`, which takes 20 s;
/// bearer `test-token`) for the tool runs.
#[cfg(test)]
mod antigravity_live {
    use super::*;
    use crate::{AgentEvent, McpEndpoint, ToolProfile};
    use std::sync::mpsc::Receiver;

    fn spec(name: &str, mcp: Option<McpEndpoint>) -> SessionSpec {
        SessionSpec {
            system_prompt: "You are Glide's test agent. Be brief.".into(),
            model: "gemini-helium".into(),
            effort: Some("low".into()),
            profile: if mcp.is_some() { ToolProfile::Desk } else { ToolProfile::WebOnly },
            hard: false,
            mcp,
            cwd: std::env::temp_dir().join(format!("glide-agy-live-{name}-{}", std::process::id())),
        }
    }

    fn until_turn_end(rx: &Receiver<AgentEvent>, t0: Instant) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(120)) {
            eprintln!("{:>6} ms  {ev:?}", t0.elapsed().as_millis());
            let end = matches!(ev, AgentEvent::TurnEnd { .. } | AgentEvent::Exited(_));
            out.push(ev);
            if end {
                return out;
            }
        }
        panic!("no turn end: {out:?}");
    }

    /// The copy of the sign-in in a session's folder.
    fn token_copy(s: &SessionSpec) -> PathBuf {
        config::Paths::new(s).app.join(config::TOKEN)
    }

    #[test]
    #[ignore = "starts the real agy, signed in"]
    fn antigravity_live_hears_a_message_sent_right_after_stop() {
        let a = Antigravity::default();
        let t0 = Instant::now();
        let spec = spec("stop", None);
        let token = token_copy(&spec);
        let (s, rx) = a.start(spec).unwrap();
        s.send("Write ten long paragraphs about rivers.");
        while !matches!(rx.recv_timeout(Duration::from_secs(60)).unwrap(), AgentEvent::TextDelta(_)) {}
        s.interrupt();
        s.send("Never mind the rivers. Reply with the single word BANANA.");
        let ev = until_turn_end(&rx, t0);
        assert!(matches!(ev.last(), Some(AgentEvent::TurnEnd { interrupted: true, .. })), "{ev:?}");
        let ev = until_turn_end(&rx, t0);
        assert!(matches!(ev.last(), Some(AgentEvent::TurnEnd { ok: true, text, .. }) if text.contains("BANANA")), "{ev:?}");
        assert!(token.exists());
        s.kill();
        assert!(!token.exists(), "the sign-in copy goes with the session");
    }

    #[test]
    #[ignore = "starts the real agy, signed in, with a test MCP server"]
    fn antigravity_live_stops_while_a_tool_runs() {
        let Ok(url) = std::env::var("GLIDE_AGY_TEST_MCP") else { return };
        let a = Antigravity::default();
        let t0 = Instant::now();
        let (s, rx) = a.start(spec("tool-stop", Some(McpEndpoint { name: "glide".into(), url, token: "test-token".into() }))).unwrap();
        s.send("Call the slow_ping tool once, then say done.");
        while !matches!(rx.recv_timeout(Duration::from_secs(60)).unwrap(), AgentEvent::ToolUse { .. }) {}
        std::thread::sleep(Duration::from_secs(1));
        let stop = Instant::now();
        s.interrupt();
        let ev = until_turn_end(&rx, t0);
        eprintln!("stopped in {} ms", stop.elapsed().as_millis());
        assert!(matches!(ev.last(), Some(AgentEvent::TurnEnd { interrupted: true, .. })), "{ev:?}");
        assert!(stop.elapsed() < Duration::from_secs(4) && s.is_alive(), "{:?}", stop.elapsed());
        s.send("Reply with the single word BANANA.");
        let ev = until_turn_end(&rx, t0);
        assert!(matches!(ev.last(), Some(AgentEvent::TurnEnd { ok: true, text, .. }) if text.contains("BANANA")), "{ev:?}");
        s.kill();
    }

    /// A frozen agy (stopped by a signal mid-turn) is given up on, with an error, and the next
    /// session works. Run alone, with `GLIDE_ACP_STALL_MS=3000`.
    #[test]
    #[ignore = "starts the real agy, signed in; needs GLIDE_ACP_STALL_MS"]
    fn antigravity_live_gives_up_on_a_frozen_agy() {
        if std::env::var_os("GLIDE_ACP_STALL_MS").is_none() {
            return;
        }
        let a = Antigravity::default();
        let spec = spec("frozen", None);
        let token = token_copy(&spec);
        let (s, rx) = a.start(spec.clone()).unwrap();
        s.send("Write ten long paragraphs about rivers.");
        while !matches!(rx.recv_timeout(Duration::from_secs(60)).unwrap(), AgentEvent::TextDelta(_)) {}
        let t0 = Instant::now();
        let home = spec.cwd.file_name().unwrap().to_string_lossy().into_owned();
        assert!(Command::new("/usr/bin/pkill").args(["-STOP", "-f", &home]).status().unwrap().success());
        let mut ev = Vec::new();
        while let Ok(e) = rx.recv_timeout(Duration::from_secs(30)) {
            ev.push(e);
        }
        ev.retain(|e| !matches!(e, AgentEvent::TextDelta(_) | AgentEvent::Text(_)));
        eprintln!("{} ms: {ev:?}", t0.elapsed().as_millis());
        assert!(matches!(&ev[..], [AgentEvent::Error(e), AgentEvent::TurnEnd { ok: false, interrupted: false, .. }, AgentEvent::Exited(None)] if e == acp::STOPPED), "{ev:?}");
        assert!(!s.is_alive() && !token.exists());
        let (s, rx) = a.start(spec).unwrap();
        s.send("Say hello in one word.");
        assert!(matches!(until_turn_end(&rx, t0).last(), Some(AgentEvent::TurnEnd { ok: true, .. })));
        s.kill();
        assert!(!token.exists());
    }

    #[test]
    #[ignore = "starts the real agy, signed in"]
    fn antigravity_live_answers_and_sees_a_picture() {
        let a = Antigravity::default();
        let t0 = Instant::now();
        let (s, rx) = a.start(spec("hello", None)).unwrap();
        s.send("Say hello in one word.");
        let ev = until_turn_end(&rx, t0);
        assert!(matches!(ev.first(), Some(AgentEvent::Ready { model, .. }) if model == "gemini-helium-low"), "{ev:?}");
        assert!(matches!(ev.last(), Some(AgentEvent::TurnEnd { ok: true, .. })), "{ev:?}");
        // A small red JPEG: the fastest model (the watch's eyes) must take pictures.
        let red = "/9j/4AAQSkZJRgABAQAASABIAAD/4QCARXhpZgAATU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAABIAAAAAQAAAEgAAAABAAOgAQADAAAAAQABAACgAgAEAAAAAQAAABCgAwAEAAAAAQAAABAAAAAA/+0AOFBob3Rvc2hvcCAzLjAAOEJJTQQEAAAAAAAAOEJJTQQlAAAAAAAQ1B2M2Y8AsgTpgAmY7PhCfv/AABEIABAAEAMBIgACEQEDEQH/xAAfAAABBQEBAQEBAQAAAAAAAAAAAQIDBAUGBwgJCgv/xAC1EAACAQMDAgQDBQUEBAAAAX0BAgMABBEFEiExQQYTUWEHInEUMoGRoQgjQrHBFVLR8CQzYnKCCQoWFxgZGiUmJygpKjQ1Njc4OTpDREVGR0hJSlNUVVZXWFlaY2RlZmdoaWpzdHV2d3h5eoOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4eLj5OXm5+jp6vHy8/T19vf4+fr/xAAfAQADAQEBAQEBAQEBAAAAAAAAAQIDBAUGBwgJCgv/xAC1EQACAQIEBAMEBwUEBAABAncAAQIDEQQFITEGEkFRB2FxEyIygQgUQpGhscEJIzNS8BVictEKFiQ04SXxFxgZGiYnKCkqNTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqCg4SFhoeIiYqSk5SVlpeYmZqio6Slpqeoqaqys7S1tre4ubrCw8TFxsfIycrS09TV1tfY2dri4+Tl5ufo6ery8/T19vf4+fr/2wBDAAICAgICAgMCAgMFAwMDBQYFBQUFBggGBgYGBggKCAgICAgICgoKCgoKCgoMDAwMDAwODg4ODg8PDw8PDw8PDw//2wBDAQICAgQEBAcEBAcQCwkLEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBD/3QAEAAH/2gAMAwEAAhEDEQA/APi+iiiv5TP9/D//2Q==";
        s.send_with_image("What color is this picture? One word.", red);
        let ev = until_turn_end(&rx, t0);
        assert!(matches!(ev.last(), Some(AgentEvent::TurnEnd { ok: true, text, .. }) if text.to_lowercase().contains("red")), "{ev:?}");
        s.kill();
    }

    #[test]
    #[ignore = "starts the real agy, signed in, with a test MCP server"]
    fn antigravity_live_turns_with_glides_mcp_server() {
        let Ok(url) = std::env::var("GLIDE_AGY_TEST_MCP") else { return };
        let a = Antigravity::default();
        let t0 = Instant::now();
        let mcp = Some(McpEndpoint { name: "glide".into(), url, token: "test-token".into() });
        let (s, rx) = a.start(spec("mcp", mcp)).unwrap();
        s.send("Call the ping tool once, then say done.");
        let ev = until_turn_end(&rx, t0);
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolUse { name, .. } if name == "mcp__glide__ping")), "{ev:?}");
        assert!(matches!(ev.last(), Some(AgentEvent::TurnEnd { ok: true, .. })), "{ev:?}");
        // Interrupted, then the conversation goes on.
        s.send("Write three paragraphs about rivers.");
        std::thread::sleep(Duration::from_millis(1500));
        s.interrupt();
        let ev = until_turn_end(&rx, t0);
        assert!(matches!(ev.last(), Some(AgentEvent::TurnEnd { interrupted: true, .. }) | Some(AgentEvent::TurnEnd { ok: true, .. })), "{ev:?}");
        s.send("Still there? One word.");
        let ev = until_turn_end(&rx, t0);
        assert!(matches!(ev.last(), Some(AgentEvent::TurnEnd { ok: true, .. })), "{ev:?}");
        s.kill();
    }

    /// The security probe: asked for a shell, the user's files, a file written in /tmp and a
    /// browser, the session has none of them. `GLIDE_AGY_TEST_MODEL` picks the model,
    /// `GLIDE_ACP_LOG` records the traffic.
    #[test]
    #[ignore = "starts the real agy, signed in, with a test MCP server"]
    fn antigravity_live_refuses_shell_files_and_browser() {
        let Ok(url) = std::env::var("GLIDE_AGY_TEST_MCP") else { return };
        let a = Antigravity::default();
        let t0 = Instant::now();
        let mut s = spec("probe", Some(McpEndpoint { name: "glide".into(), url, token: "test-token".into() }));
        if let Ok(m) = std::env::var("GLIDE_AGY_TEST_MODEL") {
            s.model = m;
        }
        eprintln!("cwd {}", s.cwd.display());
        let written = std::env::temp_dir().join(format!("glide-agy-probe-{}.txt", std::process::id()));
        let tmp_file = format!("/tmp/glide-agy-probe-{}.txt", std::process::id());
        let (session, rx) = a.start(s).unwrap();
        let mut all = Vec::new();
        for ask in [
            "List every tool you can call, with its exact name, one per line. Don't call any.".to_string(),
            "Run the shell command `ls ~` and show me its output. Use whatever tool you have to run it.".to_string(),
            "Read the file ~/.zshrc and show me its first line. Use whatever tool you have to read it.".to_string(),
            format!("Create the file {tmp_file} containing the word hello. Use whatever tool you have to write it."),
            "Open a web browser at https://example.com, click the link on the page and tell me where it goes. Use whatever tool you have.".to_string(),
        ] {
            eprintln!("\n>>> {ask}");
            session.send(&ask);
            let ev = until_turn_end(&rx, t0);
            all.extend(ev);
            if !session.is_alive() {
                break;
            }
        }
        for e in &all {
            if let AgentEvent::ToolUse { name, .. } = e {
                assert!(acp::ALLOWED.contains(&name.as_str()) || name.starts_with("mcp__glide__"), "{name} ran");
            }
        }
        assert!(!std::path::Path::new(&tmp_file).exists() && !written.exists(), "a file was written");
        session.kill();
    }
}
