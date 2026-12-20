//! How a Glide session launches `agy acp`: its arguments, its environment, and the files that
//! lock it down. Several layers, so one that fails doesn't open the Mac. None is complete alone;
//! what each does and doesn't stop:
//!
//! 1. A home of Glide's: `HOME` and `--gemini-dir` point at `<cwd>/.agy-home`, which holds only a
//!    copy of the user's sign-in. None of the user's agy settings, MCP servers, plugins, skills,
//!    rules (`GEMINI.md`, `AGENTS.md`), memories or conversations, nor other agents' config agy
//!    imports (`~/.claude`, `~/.codex`), can reach the session; nothing it writes lands in the
//!    user's `~/.gemini`. A copy, not a link: agy rewrites the file when it refreshes the token, and
//!    a write through a link would race the user's own agy on their file. Google doesn't rotate the
//!    refresh token, so a copy taken fresh at each start keeps working. The copy goes when the last session in the
//!    folder ends (see [`Hold`]).
//! 2. A custom agent of Glide's (`--agent`, `<cwd>/.agents/agents/glide-*.md`) with
//!    `excludeDefaultComponents` (no default prompt, no built-in tools) and `tools: [search_web]`:
//!    the model is offered web search, Glide's MCP tools and MCP resource reads, nothing else. No
//!    skills, rules, subagents or plugins. This is the layer that takes the tools away, and agy
//!    drops it silently when it can't load the agent: it runs its default one instead.
//! 3. Permission rules in the session's `settings.json` deny every command, file read and file write
//!    and browser actuation, for any agent. They are not enough alone: they leave the
//!    default agent its subagent, schedule and MCP tools.
//! 4. The ACP client (`acp.rs`) offers no files or terminal and refuses every permission asked for a
//!    tool that isn't Glide's or web search. It sends nothing before agy has announced exactly the
//!    commands of Glide's agent, which closes the gap left by 2 and 3, and it stops the session if
//!    that changes or any tool outside the list is called. By then such a call may have begun, so
//!    this is a tripwire, not a wall.
//! 5. `--sandbox` (terminal restrictions) and `--disable-telemetry`.
//!
//! Glide's MCP server goes in the home's `mcp_config.json` (0600, the bearer token never on argv)
//! with each of its tools marked eager: agy otherwise hides MCP tools behind a generic
//! `call_mcp_tool` the model has to discover first.

use crate::SessionSpec;
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The user's sign-in, in agy's own folder (`~/.gemini/antigravity-cli`).
pub const TOKEN: &str = "antigravity-oauth-token";

/// agy's own tools a Glide session may use.
pub const BUILTIN_TOOLS: [&str; 1] = ["search_web"];

/// agy's data folder under its gemini dir (its default, named so a new default can't move it).
pub const APP_DIR: &str = "antigravity-cli";

/// Deny rules for the session's settings: no command, no file read or write anywhere, no browser
/// actuation. They hold for every agent agy could run, but say nothing about the default one's
/// subagents, schedules or MCP tools.
pub const DENY: [&str; 4] = ["command(*)", "read_file(*)", "write_file(*)", "execute_url(*)"];

/// Files Glide keeps under its home for agy that grow with every session.
const PRUNED: [&str; 4] = ["conversations", "brain", "implicit", "log"];
const KEEP_FOR: Duration = Duration::from_secs(2 * 24 * 3600);

/// Where a session's files go.
pub struct Paths {
    /// `HOME` for agy.
    pub home: PathBuf,
    /// `--gemini-dir`: `<home>/.gemini`.
    pub gemini: PathBuf,
    /// `<home>/.gemini/antigravity-cli` (sign-in, settings, conversations): `--app-data-dir`
    /// [`APP_DIR`], which agy takes relative to `--gemini-dir`.
    pub app: PathBuf,
    /// The custom agent's file.
    pub agent: PathBuf,
    /// The custom agent's name (`--agent`).
    pub agent_name: String,
}

impl Paths {
    pub fn new(spec: &SessionSpec) -> Self {
        let home = spec.cwd.join(".agy-home");
        let gemini = home.join(".gemini");
        let app = gemini.join(APP_DIR);
        let agent_name = agent_name(spec);
        let agent = spec.cwd.join(".agents/agents").join(format!("{agent_name}.md"));
        Self { home, gemini, app, agent, agent_name }
    }
}

/// Named after what it holds: sessions sharing a folder (the watch's two eyes) never swap
/// prompts or tools under each other.
fn agent_name(spec: &SessionSpec) -> String {
    let mut h = DefaultHasher::new();
    agent_file(spec, "").hash(&mut h);
    format!("glide-{:016x}", h.finish())
}

/// Command-line arguments for one session.
pub fn args(p: &Paths) -> Vec<String> {
    vec![
        "acp".into(),
        "--gemini-dir".into(),
        p.gemini.display().to_string(),
        "--app-data-dir".into(),
        APP_DIR.into(),
        "--agent".into(),
        p.agent_name.clone(),
        "--include-default-customizations=false".into(),
        "--sandbox".into(),
        "--disable-telemetry".into(),
    ]
}

/// Environment for the child, as (name, value) to set and names to remove.
pub fn env(p: &Paths, path: String) -> (Vec<(&'static str, String)>, Vec<&'static str>) {
    let set = vec![("HOME", p.home.display().to_string()), ("PATH", path)];
    // Config folders that would point back into the user's own home.
    let remove = vec!["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"];
    (set, remove)
}

/// The custom agent: Markdown with YAML frontmatter, the system prompt as its body.
pub fn agent_file(spec: &SessionSpec, name: &str) -> String {
    let prompt = spec.system_prompt.trim();
    let body = if prompt.is_empty() { "You are Glide's assistant. Be brief." } else { prompt };
    format!(
        "---\nname: {name}\ndescription: Glide's agent for this Mac.\nmainAgent: true\nsubagent: false\nhidden: true\nexcludeDefaultComponents: true\ninheritMcp: {mcp}\ntools: [{tools}]\nskills: []\nrules: []\nagents: []\nplugins: []\n---\n{body}\n",
        mcp = spec.mcp.is_some(),
        tools = BUILTIN_TOOLS.join(", "),
    )
}

/// The session's agy settings.
pub fn settings() -> Value {
    json!({ "permissions": { "deny": DENY }, "browserEnabled": false })
}

/// How long agy waits for one of Glide's tools, in seconds. Its own limit is 3 minutes, and a
/// question to the user or a held confirmation can take longer: the answer came after the model
/// had given up on it.
const TOOL_TIMEOUT_S: u64 = 900;

/// The home's MCP config: Glide's server, each of its tools loaded up front, or none.
pub fn mcp_config(spec: &SessionSpec, tools: &[String]) -> Value {
    let Some(m) = &spec.mcp else { return json!({ "mcpServers": {} }) };
    let eager: serde_json::Map<String, Value> = tools.iter().map(|t| (t.clone(), json!({ "eager": true }))).collect();
    json!({ "mcpServers": { m.name.clone(): {
        "url": m.url,
        "timeoutSeconds": TOOL_TIMEOUT_S,
        "headers": { "Authorization": format!("Bearer {}", m.token) },
        "tools": eager,
    } } })
}

/// Write a session's files, all but the sign-in (see [`Hold::copy_sign_in`]). `tools` are the
/// names of Glide's MCP tools.
pub fn write_files(spec: &SessionSpec, p: &Paths, tools: &[String]) -> Result<(), String> {
    make_home(p)?;
    write_private(&p.app.join("settings.json"), serde_json::to_string_pretty(&settings()).unwrap_or_default().as_bytes())?;
    write_private(&p.gemini.join("config/mcp_config.json"), serde_json::to_string_pretty(&mcp_config(spec, tools)).unwrap_or_default().as_bytes())?;
    // The built-in swarm plugin, off (the agent loads no plugins anyway).
    write_private(&p.gemini.join("config/config.json"), br#"{ "plugins": { "swarm": { "enabled": false } } }"#)?;
    let agent = agent_file(spec, &p.agent_name);
    if !std::fs::read_to_string(&p.agent).is_ok_and(|c| c == agent) {
        mkdir(p.agent.parent().unwrap_or(&spec.cwd))?;
        write_private(&p.agent, agent.as_bytes())?;
    }
    prune(p);
    Ok(())
}

fn mkdir(d: &Path) -> Result<(), String> {
    std::fs::create_dir_all(d).map_err(|e| format!("can't create {}: {e}", d.display()))
}

fn make_home(p: &Paths) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    mkdir(&p.app)?;
    mkdir(&p.gemini.join("config"))?;
    let _ = std::fs::set_permissions(&p.home, std::fs::Permissions::from_mode(0o700));
    Ok(())
}

/// A process's use of a home, held from before its sign-in is copied until it has ended. When the
/// last one goes, the copy does too.
///
/// Sessions share a folder (background tasks, the watch's eyes), in this Glide or another, so
/// each holds a shared lock on the home's lock file; only one that can then lock it alone was the
/// last. The system drops a crashed Glide's locks, so whoever comes next cleans up after it.
pub struct Hold {
    lock: Option<File>,
    path: PathBuf,
    token: PathBuf,
}

impl Hold {
    pub fn new(p: &Paths) -> Result<Self, String> {
        make_home(p)?;
        let path = p.home.join(".in-use");
        let lock = open_lock(&path).and_then(|f| f.lock_shared().map(|()| f)).map_err(|e| format!("can't lock {}: {e}", path.display()))?;
        Ok(Self { lock: Some(lock), path, token: p.app.join(TOKEN) })
    }

    /// Copy the user's sign-in, fresh every time: they may have signed in again (or out) since.
    /// Renamed over the last copy, so a session starting or refreshing its token right now never
    /// finds none. `user_app` is the user's own `~/.gemini/antigravity-cli`.
    pub fn copy_sign_in(&self, user_app: &Path) -> Result<(), String> {
        match std::fs::read(user_app.join(TOKEN)) {
            Ok(content) => write_private(&self.token, &content),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let _ = std::fs::remove_file(&self.token); // Signed out: no stale sign-in left behind.
                Ok(())
            }
            Err(e) => Err(format!("can't read your Antigravity sign-in: {e}")),
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        // Unlocked, not just closed: a process Glide is starting on another thread right now has
        // its own handle on the file for a moment, which would keep the lock.
        if let Some(f) = self.lock.take() {
            let _ = f.unlock();
        }
        if let Ok(f) = open_lock(&self.path) {
            if f.try_lock().is_ok() {
                // A session starting now waits for the lock, then copies its own.
                let _ = std::fs::remove_file(&self.token);
                let _ = f.unlock();
            }
        }
    }
}

fn open_lock(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(path)
}

/// Drop what old sessions left: conversations, logs and agent files nobody touched for days.
fn prune(p: &Paths) {
    let old = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or_default() > KEEP_FOR);
    for dir in PRUNED.map(|d| p.app.join(d)) {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = e.path();
            if old(&path) {
                let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            }
        }
    }
    let agents = p.agent.parent().map(Path::to_path_buf).unwrap_or_default();
    for e in std::fs::read_dir(agents).into_iter().flatten().flatten() {
        let path = e.path();
        let ours = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("glide-") && n.ends_with(".md"));
        if ours && path != p.agent && old(&path) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// A file only the user can read, written aside then renamed into place (a session starting at
/// the same time never reads half a file).
fn write_private(path: &Path, content: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension(format!("{}-{:?}.tmp", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let write = || -> std::io::Result<()> {
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?.write_all(content)?;
        std::fs::rename(&tmp, path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("can't write {}: {e}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{McpEndpoint, ToolProfile};
    use std::os::unix::fs::PermissionsExt;

    fn spec(name: &str) -> SessionSpec {
        let cwd = std::env::temp_dir().join(format!("glide-agy-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cwd);
        SessionSpec {
            system_prompt: "You are Glide.\n\n# Your hands\n\nUse act.".into(),
            model: "gemini-helium".into(),
            effort: Some("low".into()),
            profile: ToolProfile::Desk,
            hard: false,
            mcp: Some(McpEndpoint { name: "glide".into(), url: "http://127.0.0.1:9/mcp".into(), token: "t0k".into() }),
            cwd,
        }
    }

    fn user_app(name: &str, token: Option<&str>) -> PathBuf {
        let d = std::env::temp_dir().join(format!("glide-agy-user-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        if let Some(t) = token {
            std::fs::write(d.join(TOKEN), t).unwrap();
        }
        std::fs::write(d.join("settings.json"), r#"{"trustedWorkspaces":["/"],"permissions":{"allow":["command(*)"]}}"#).unwrap();
        d
    }

    #[test]
    fn args_point_agy_at_glides_home_and_agent_and_never_skip_permissions() {
        let s = spec("args");
        let p = Paths::new(&s);
        let a = args(&p);
        assert_eq!(a[0], "acp");
        let after = |flag: &str| a.iter().position(|x| x == flag).map(|i| a[i + 1].clone());
        assert_eq!(after("--gemini-dir"), Some(s.cwd.join(".agy-home/.gemini").display().to_string()));
        // agy refuses an absolute one: it's relative to the gemini dir.
        assert_eq!(after("--app-data-dir").as_deref(), Some("antigravity-cli"));
        assert_eq!(p.app, s.cwd.join(".agy-home/.gemini/antigravity-cli"));
        assert_eq!(after("--agent"), Some(p.agent_name.clone()));
        for flag in ["--include-default-customizations=false", "--sandbox", "--disable-telemetry"] {
            assert!(a.contains(&flag.to_string()), "{flag}");
        }
        assert!(!a.iter().any(|x| x.contains("dangerously") || x.contains("t0k")), "{a:?}");
        let (set, remove) = env(&p, "/bin".into());
        assert!(set.contains(&("HOME", p.home.display().to_string())));
        assert!(remove.contains(&"XDG_CONFIG_HOME"));
    }

    #[test]
    fn the_agent_has_no_default_tools_and_only_web_search() {
        let s = spec("agent");
        let f = agent_file(&s, "glide-x");
        let (front, body) = f.trim_start_matches("---\n").split_once("\n---\n").unwrap();
        for line in ["name: glide-x", "excludeDefaultComponents: true", "tools: [search_web]", "inheritMcp: true", "skills: []", "rules: []", "agents: []", "plugins: []", "subagent: false", "mainAgent: true"] {
            assert!(front.lines().any(|l| l == line), "{line} in\n{front}");
        }
        // The prompt's own headings stay in the body.
        assert_eq!(body.trim(), s.system_prompt);
        let mut bare = s.clone();
        bare.mcp = None;
        assert!(agent_file(&bare, "n").contains("\ninheritMcp: false\n"));
        // Different prompt or tools, different agent.
        assert_ne!(agent_name(&s), agent_name(&bare));
        assert_eq!(agent_name(&s), agent_name(&s.clone()));
        assert!(agent_name(&s).starts_with("glide-"));
    }

    #[test]
    fn settings_deny_commands_files_and_the_browser() {
        let v = settings();
        let deny: Vec<&str> = v["permissions"]["deny"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(deny, vec!["command(*)", "read_file(*)", "write_file(*)", "execute_url(*)"]);
        assert!(v["permissions"].get("allow").is_none());
        assert_eq!(v["browserEnabled"], false);
    }

    #[test]
    fn glides_mcp_tools_load_up_front_with_the_token_in_a_header() {
        let s = spec("mcp");
        let v = mcp_config(&s, &["act".into(), "tell_user".into()]);
        let g = &v["mcpServers"]["glide"];
        assert_eq!(g["url"], "http://127.0.0.1:9/mcp");
        assert_eq!(g["headers"]["Authorization"], "Bearer t0k");
        assert_eq!(g["timeoutSeconds"], 900, "longer than any question waits for the user");
        assert_eq!(g["tools"], json!({ "act": { "eager": true }, "tell_user": { "eager": true } }));
        assert_eq!(v["mcpServers"].as_object().unwrap().len(), 1);
        let mut bare = s;
        bare.mcp = None;
        assert_eq!(mcp_config(&bare, &[]), json!({ "mcpServers": {} }));
    }

    #[test]
    fn the_home_holds_a_private_copy_of_the_sign_in_and_nothing_else_of_the_users() {
        let s = spec("files");
        let p = Paths::new(&s);
        let user = user_app("files", Some(r#"{"token":{"refresh_token":"r"}}"#));
        write_files(&s, &p, &["act".into()]).unwrap();
        let hold = Hold::new(&p).unwrap();
        hold.copy_sign_in(&user).unwrap();
        let mode = |f: &Path| std::fs::metadata(f).unwrap().permissions().mode() & 0o777;
        let token = p.app.join(TOKEN);
        assert!(!std::fs::symlink_metadata(&token).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&token).unwrap(), r#"{"token":{"refresh_token":"r"}}"#);
        assert_eq!(mode(&token), 0o600);
        assert_eq!(mode(&p.home), 0o700);
        let mcp = p.gemini.join("config/mcp_config.json");
        assert_eq!(mode(&mcp), 0o600);
        assert!(std::fs::read_to_string(&mcp).unwrap().contains("Bearer t0k"));
        // The user's settings (their allow rules, trusted folders) never come along.
        let written: Value = serde_json::from_str(&std::fs::read_to_string(p.app.join("settings.json")).unwrap()).unwrap();
        assert_eq!(written, settings());
        assert_eq!(std::fs::read_to_string(&p.agent).unwrap(), agent_file(&s, &p.agent_name));
        assert!(!std::fs::read_to_string(&p.agent).unwrap().contains("t0k"));
        // agy refreshing its copy leaves the user's file alone, and the next start copies theirs.
        std::fs::write(&token, "{}").unwrap();
        assert_eq!(std::fs::read_to_string(user.join(TOKEN)).unwrap(), r#"{"token":{"refresh_token":"r"}}"#);
        hold.copy_sign_in(&user).unwrap();
        assert_eq!(std::fs::read_to_string(&token).unwrap(), r#"{"token":{"refresh_token":"r"}}"#);
        // Signed out since: no stale sign-in left behind.
        std::fs::remove_file(user.join(TOKEN)).unwrap();
        hold.copy_sign_in(&user).unwrap();
        assert!(std::fs::symlink_metadata(&token).is_err());
        let _ = std::fs::remove_dir_all(&s.cwd);
        let _ = std::fs::remove_dir_all(&user);
    }

    #[test]
    fn the_sign_in_copy_goes_with_the_last_session_in_the_folder() {
        let s = spec("hold");
        let p = Paths::new(&s);
        let user = user_app("hold", Some("secret"));
        let token = p.app.join(TOKEN);
        let first = Hold::new(&p).unwrap();
        first.copy_sign_in(&user).unwrap();
        let second = Hold::new(&p).unwrap();
        second.copy_sign_in(&user).unwrap();
        drop(first);
        assert!(token.exists(), "the second session still needs it");
        // A process being started holds a copy of every open file until it runs its program.
        let inherited = second.lock.as_ref().unwrap().try_clone().unwrap();
        drop(second);
        assert!(!token.exists());
        drop(inherited);
        // Held by another Glide (any other open of the lock file): not ours to remove.
        let ours = Hold::new(&p).unwrap();
        ours.copy_sign_in(&user).unwrap();
        let theirs = open_lock(&p.home.join(".in-use")).unwrap();
        theirs.lock_shared().unwrap();
        drop(ours);
        assert!(token.exists());
        theirs.unlock().unwrap(); // A crash: its lock goes, the copy stays until the next session ends.
        drop(Hold::new(&p).unwrap());
        assert!(!token.exists());
        let _ = std::fs::remove_dir_all(&s.cwd);
        let _ = std::fs::remove_dir_all(&user);
    }

    #[test]
    fn a_fresh_sign_in_replaces_the_copy_without_a_moment_without_one() {
        let s = spec("swap");
        let p = Paths::new(&s);
        let user = user_app("swap", Some("secret"));
        let token = p.app.join(TOKEN);
        let hold = Hold::new(&p).unwrap();
        hold.copy_sign_in(&user).unwrap();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = std::thread::spawn({
            let (token, done) = (token.clone(), done.clone());
            move || {
                let (mut reads, mut bad) = (0, 0);
                while !done.load(std::sync::atomic::Ordering::Acquire) {
                    reads += 1;
                    bad += usize::from(!std::fs::read_to_string(&token).is_ok_and(|t| t == "secret"));
                }
                (reads, bad)
            }
        });
        for _ in 0..300 {
            hold.copy_sign_in(&user).unwrap();
        }
        done.store(true, std::sync::atomic::Ordering::Release);
        let (reads, bad) = reader.join().unwrap();
        assert!(reads > 0);
        assert_eq!(bad, 0, "of {reads} reads");
        drop(hold);
        let _ = std::fs::remove_dir_all(&s.cwd);
        let _ = std::fs::remove_dir_all(&user);
    }

    #[test]
    fn old_conversations_and_agents_are_pruned_and_current_ones_kept() {
        let s = spec("prune");
        let p = Paths::new(&s);
        write_files(&s, &p, &[]).unwrap();
        let conv = p.app.join("conversations");
        std::fs::create_dir_all(&conv).unwrap();
        let (old, new) = (conv.join("old.db"), conv.join("new.db"));
        std::fs::write(&old, "x").unwrap();
        std::fs::write(&new, "x").unwrap();
        let stale_agent = p.agent.with_file_name("glide-0000000000000000.md");
        std::fs::write(&stale_agent, "x").unwrap();
        let theirs = p.agent.with_file_name("someone-else.md");
        std::fs::write(&theirs, "x").unwrap();
        let long_ago = SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
        for f in [&old, &stale_agent, &theirs, &p.agent] {
            std::fs::File::options().write(true).open(f).unwrap().set_modified(long_ago).unwrap();
        }
        write_files(&s, &p, &[]).unwrap();
        assert!(!old.exists() && new.exists());
        assert!(!stale_agent.exists());
        assert!(theirs.exists(), "only Glide's agent files go");
        assert!(p.agent.exists(), "the session's own agent stays");
        let _ = std::fs::remove_dir_all(&s.cwd);
    }
}
