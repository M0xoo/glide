//! How a Glide session launches `codex app-server`: the command line that locks Codex down to
//! web search and Glide's MCP server, and the model catalog that keeps its own tools away.
//!
//! Three layers, so one Codex update that renames a switch doesn't hand the agent a shell:
//! 1. A patched model catalog (`model_catalog_json`): no shell, no apply_patch, no sub-agents,
//!    tools called directly instead of through Codex's JavaScript `exec` wrapper.
//! 2. Feature flags off (`--disable`), for the ones this Codex knows.
//! 3. Config overrides (`-c`): only Glide's MCP server, no project docs, no hooks or notify
//!    commands, no ask-the-user tool; plus a read-only sandbox and no approvals per thread.
//!
//! Under all three, Codex runs on a home of Glide's own (see [`super::home`]), so nothing in
//! the user's `~/.codex` (config, MCP servers, AGENTS.md, skills) reaches the session.

use crate::SessionSpec;
use serde_json::{json, Value};
use std::path::Path;

/// Env var the child reads Glide's MCP bearer token from (never on the command line).
pub const TOKEN_ENV: &str = "GLIDE_CODEX_MCP_TOKEN";

/// Codex hides MCP tools behind `tool_search`, and the model can only call what a search
/// returned. Measured (calculator sim, 20 runs): every run whose one search missed `tell_user`
/// failed (it typed the answer into the app, then gave up), every run that loaded it passed. So
/// the ways to answer are always there, from a second connection to the same server whose tools
/// are never deferred. The rest stays deferred: with every tool up front the model clicked digit
/// buttons instead of typing the sum, and got 1 to 2 runs in 10 right.
/// `act` too was tried again (Dec 2026, 3 rounds of calculator/textedit/finder): its first
/// action came ~2 s sooner (3.2 s against 4.6 to 6.4 s), but Calculator failed 3 in 3, clicking
/// guessed button ids instead of typing the sum; deferred, it passed 4 in 4.
pub const ALWAYS_LOADED: &[&str] = &["tell_user", "finish_task"];

/// That second connection's server name, for Glide server `name`.
pub fn always_loaded_server(name: &str) -> String {
    format!("{name}_reply")
}

/// Codex features a Glide session never wants: the shell, file edits, sub-agents, apps,
/// plugins, hooks, browser and computer use, images it generates, asking the user.
pub const DISABLED_FEATURES: &[&str] = &[
    "shell_tool",
    "unified_exec",
    "shell_snapshot",
    "apps",
    "plugins",
    "hooks",
    "multi_agent",
    "multi_agent_v2",
    "browser_use",
    "browser_use_external",
    "computer_use",
    "in_app_browser",
    "image_generation",
    "view_image",
    "goals",
    "memories",
    "sleep_tool",
    "tool_suggest",
    "default_mode_request_user_input",
    "skill_mcp_dependency_install",
];

/// A TOML value for `-c key=value` (JSON string escapes are valid TOML basic strings).
fn toml_str(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

/// `codex app-server` arguments. `known_features`: what `codex features list` names (`None`:
/// couldn't tell, pass every flag).
pub fn build(spec: &SessionSpec, catalog: Option<&Path>, known_features: Option<&[String]>) -> Vec<String> {
    let mut a: Vec<String> = vec!["app-server".into()];
    for f in DISABLED_FEATURES {
        if known_features.is_none_or(|k| k.iter().any(|x| x == f)) {
            a.extend(["--disable".into(), (*f).into()]);
        }
    }
    let mut c = |kv: String| a.extend(["-c".into(), kv]);
    if let Some(path) = catalog {
        c(format!("model_catalog_json={}", toml_str(&path.to_string_lossy())));
    }
    if !spec.model.is_empty() {
        c(format!("model={}", toml_str(&spec.model)));
    }
    // The effort for the whole thread. Per turn only, Codex keeps its own default on every
    // request and sends Glide's as a mid-conversation update.
    if let Some(e) = &spec.effort {
        c(format!("model_reasoning_effort={}", toml_str(e)));
    }
    c("web_search=\"live\"".into());
    c("approval_policy=\"never\"".into());
    c("sandbox_mode=\"read-only\"".into());
    // No AGENTS.md / project docs, no skills list, no shell or sandbox talk in the prompt.
    c("project_doc_max_bytes=0".into());
    c("skills.include_instructions=false".into());
    c("include_permissions_instructions=false".into());
    c("include_environment_context=false".into());
    c("include_apps_instructions=false".into());
    c("tools.experimental_request_user_input.enabled=false".into());
    // Never run the user's notify command when a Glide turn ends.
    c("notify=[]".into());
    c("check_for_update_on_startup=false".into());
    c("model_reasoning_summary=\"none\"".into());
    if let Some(m) = &spec.mcp {
        let key = format!("mcp_servers.{}", toml_key(&m.name));
        c(format!("{key}.url={}", toml_str(&m.url)));
        c(format!("{key}.bearer_token_env_var={}", toml_str(TOKEN_ENV)));
        c(format!("{key}.default_tools_approval_mode=\"approve\""));
        c(format!("{key}.enabled=true"));
        let tools = format!("[{}]", ALWAYS_LOADED.iter().map(|t| toml_str(t)).collect::<Vec<_>>().join(","));
        c(format!("{key}.disabled_tools={tools}"));
        let key = format!("mcp_servers.{}", toml_key(&always_loaded_server(&m.name)));
        c(format!("{key}.url={}", toml_str(&m.url)));
        c(format!("{key}.bearer_token_env_var={}", toml_str(TOKEN_ENV)));
        c(format!("{key}.default_tools_approval_mode=\"approve\""));
        c(format!("{key}.enabled=true"));
        c(format!("{key}.enabled_tools={tools}"));
        c(format!("{key}.omit_tools_from=[\"deferred\"]"));
    }
    a
}

/// A TOML key part: bare when it can be, quoted otherwise.
fn toml_key(k: &str) -> String {
    if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        k.to_string()
    } else {
        toml_str(k)
    }
}

/// The user's Codex model catalog with Codex's own tools taken out. `None` if it doesn't look
/// like a catalog.
pub fn patch_catalog(raw: &str) -> Option<String> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let models = v["models"].as_array()?;
    let patched: Vec<Value> = models
        .iter()
        .map(|m| {
            let mut m = m.clone();
            if let Some(o) = m.as_object_mut() {
                o.insert("shell_type".into(), json!("disabled"));
                o.insert("apply_patch_tool_type".into(), Value::Null);
                o.insert("tool_mode".into(), json!("direct"));
                o.insert("multi_agent_version".into(), Value::Null);
                o.insert("experimental_supported_tools".into(), json!([]));
                // `supports_search_tool` stays as Codex has it: Glide's tools come deferred, so
                // the first call of a session is a `tool_search` for `act` (one extra round
                // trip, ~1 s). Offered up front, gpt-6-luna got Calculator wrong 6 runs in 8
                // (opened the app, then clicked digit ids it had guessed wrong); after the
                // search, which puts `act`'s description right before its first call, it typed
                // the sum in one go and got it right every time.
            }
            m
        })
        .collect();
    Some(json!({ "models": patched }).to_string())
}

/// The `thread/start` request: Glide's prompt replaces Codex's own instructions.
pub fn thread_start(spec: &SessionSpec, id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "thread/start",
        "params": {
            "model": (!spec.model.is_empty()).then_some(&spec.model),
            "cwd": spec.cwd.to_string_lossy(),
            "baseInstructions": spec.system_prompt,
            "approvalPolicy": "never",
            "sandbox": "read-only",
            "ephemeral": true,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{McpEndpoint, ToolProfile};

    fn spec() -> SessionSpec {
        SessionSpec {
            system_prompt: "be quick".into(),
            model: "gpt-6-luna".into(),
            effort: Some("low".into()),
            profile: ToolProfile::Desk,
            hard: false,
            cwd: "/tmp/glide".into(),
            mcp: Some(McpEndpoint { name: "glide".into(), url: "http://127.0.0.1:9/mcp".into(), token: "t0k".into() }),
        }
    }

    fn configs(a: &[String]) -> Vec<&str> {
        a.windows(2).filter(|w| w[0] == "-c").map(|w| w[1].as_str()).collect()
    }

    fn disabled(a: &[String]) -> Vec<&str> {
        a.windows(2).filter(|w| w[0] == "--disable").map(|w| w[1].as_str()).collect()
    }

    #[test]
    fn never_exposes_shell_or_file_tools() {
        let a = build(&spec(), Some(Path::new("/tmp/cat.json")), None);
        let d = disabled(&a);
        for f in ["shell_tool", "unified_exec", "multi_agent", "apps", "plugins", "hooks", "computer_use", "browser_use", "default_mode_request_user_input"] {
            assert!(d.contains(&f), "{f} not disabled");
        }
        let c = configs(&a);
        assert!(c.contains(&"sandbox_mode=\"read-only\""));
        assert!(c.contains(&"approval_policy=\"never\""));
        assert!(c.contains(&"project_doc_max_bytes=0"));
        assert!(c.contains(&"notify=[]"));
        assert!(c.contains(&"model_catalog_json=\"/tmp/cat.json\""));
        // The catalog is what takes the shell and file edits away from the model.
        let cat: Value = serde_json::from_str(&patch_catalog(r#"{"models":[{"slug":"m","shell_type":"unified_exec","apply_patch_tool_type":"freeform","tool_mode":"code_mode_only","multi_agent_version":"v2","experimental_supported_tools":["clock"]}]}"#).unwrap()).unwrap();
        let m = &cat["models"][0];
        assert_eq!(m["slug"], "m");
        assert_eq!(m["shell_type"], "disabled");
        assert!(m["apply_patch_tool_type"].is_null());
        assert_eq!(m["tool_mode"], "direct");
        assert!(m["multi_agent_version"].is_null());
        assert_eq!(m["experimental_supported_tools"], json!([]));
    }

    #[test]
    fn connects_glide_mcp_with_token_from_env_not_argv() {
        let a = build(&spec(), None, None);
        let c = configs(&a);
        assert!(c.contains(&"mcp_servers.glide.url=\"http://127.0.0.1:9/mcp\""));
        assert!(c.contains(&"mcp_servers.glide.bearer_token_env_var=\"GLIDE_CODEX_MCP_TOKEN\""));
        assert!(c.contains(&"mcp_servers.glide.default_tools_approval_mode=\"approve\""));
        assert!(!a.iter().any(|x| x.contains("t0k")), "the token leaked into argv");
        assert!(c.contains(&"web_search=\"live\""));
        assert!(c.contains(&"model=\"gpt-6-luna\""));
        assert!(c.contains(&"model_reasoning_effort=\"low\""));
    }

    #[test]
    fn the_ways_to_answer_are_never_behind_tool_search() {
        let a = build(&spec(), None, None);
        let c = configs(&a);
        assert!(c.contains(&"mcp_servers.glide.disabled_tools=[\"tell_user\",\"finish_task\"]"));
        assert!(c.contains(&"mcp_servers.glide_reply.url=\"http://127.0.0.1:9/mcp\""));
        assert!(c.contains(&"mcp_servers.glide_reply.bearer_token_env_var=\"GLIDE_CODEX_MCP_TOKEN\""));
        assert!(c.contains(&"mcp_servers.glide_reply.enabled_tools=[\"tell_user\",\"finish_task\"]"));
        assert!(c.contains(&"mcp_servers.glide_reply.omit_tools_from=[\"deferred\"]"));
    }

    #[test]
    fn web_only_without_mcp_has_no_mcp_server() {
        let mut s = spec();
        s.profile = ToolProfile::WebOnly;
        s.mcp = None;
        let a = build(&s, None, None);
        assert!(!configs(&a).iter().any(|c| c.contains("mcp_servers")));
    }

    #[test]
    fn skips_feature_flags_this_codex_does_not_know() {
        // An unknown --disable is a hard error in Codex, so only known ones go on the line.
        let known: Vec<String> = ["shell_tool", "apps"].map(String::from).to_vec();
        let a = build(&spec(), None, Some(&known));
        assert_eq!(disabled(&a), vec!["shell_tool", "apps"]);
    }

    #[test]
    fn thread_start_replaces_codex_instructions_and_persists_nothing() {
        let v = thread_start(&spec(), 3);
        assert_eq!(v["method"], "thread/start");
        assert_eq!(v["params"]["baseInstructions"], "be quick");
        assert_eq!(v["params"]["ephemeral"], true);
        assert_eq!(v["params"]["sandbox"], "read-only");
        assert_eq!(v["params"]["approvalPolicy"], "never");
        assert_eq!(v["params"]["cwd"], "/tmp/glide");
    }
}
