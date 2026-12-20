use crate::{SessionSpec, ToolProfile};
use serde_json::json;

/// Built-in Claude Code tools a Glide session may use. Never the shell or file edits:
/// Glide's MCP tools are the only hands on the computer.
const BUILTIN_TOOLS: &str = "WebSearch,WebFetch";

pub fn build(spec: &SessionSpec) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--no-session-persistence",
        "--disable-slash-commands",
        // Skip the user's hooks, CLAUDE.md and plugins: faster start, predictable behaviour.
        "--setting-sources",
        "",
        "--tools",
        if spec.profile == ToolProfile::Bare { "" } else { BUILTIN_TOOLS },
    ]
    .map(String::from)
    .to_vec();
    a.extend(["--model".into(), spec.model.clone()]);
    if let Some(effort) = &spec.effort {
        a.extend(["--effort".into(), effort.clone()]);
    }
    a.extend(["--system-prompt".into(), spec.system_prompt.clone()]);
    a.push("--strict-mcp-config".into());
    let mut allowed = if spec.profile == ToolProfile::Bare { String::new() } else { BUILTIN_TOOLS.to_string() };
    if let Some(m) = &spec.mcp {
        let config = json!({ "mcpServers": { &m.name: {
            "type": "http",
            "url": m.url,
            "headers": { "Authorization": format!("Bearer {}", m.token) },
        }}});
        a.extend(["--mcp-config".into(), config.to_string()]);
        allowed.push_str(&format!(",mcp__{}", m.name));
    }
    a.extend(["--allowedTools".into(), allowed]);
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::McpEndpoint;

    fn spec() -> SessionSpec {
        SessionSpec {
            system_prompt: "be quick".into(),
            model: "sonnet".into(),
            effort: Some("low".into()),
            profile: ToolProfile::Desk,
            hard: false,
            cwd: "/tmp".into(),
            mcp: Some(McpEndpoint { name: "glide".into(), url: "http://127.0.0.1:9/mcp".into(), token: "t0k".into() }),
        }
    }

    fn value_after<'a>(args: &'a [String], flag: &str) -> &'a str {
        let i = args.iter().position(|a| a == flag).unwrap_or_else(|| panic!("{flag} missing"));
        &args[i + 1]
    }

    #[test]
    fn wires_model_effort_and_prompt() {
        let a = build(&spec());
        assert_eq!(value_after(&a, "--model"), "sonnet");
        assert_eq!(value_after(&a, "--effort"), "low");
        assert_eq!(value_after(&a, "--system-prompt"), "be quick");
    }

    #[test]
    fn connects_glide_mcp_with_bearer_token_and_allows_only_its_tools() {
        let a = build(&spec());
        let cfg: serde_json::Value = serde_json::from_str(value_after(&a, "--mcp-config")).unwrap();
        assert_eq!(cfg["mcpServers"]["glide"]["headers"]["Authorization"], "Bearer t0k");
        assert_eq!(value_after(&a, "--allowedTools"), "WebSearch,WebFetch,mcp__glide");
        assert!(a.contains(&"--strict-mcp-config".to_string()));
    }

    #[test]
    fn a_bare_session_has_no_tools() {
        let a = build(&SessionSpec { profile: ToolProfile::Bare, mcp: None, ..spec() });
        assert_eq!(value_after(&a, "--tools"), "");
        assert_eq!(value_after(&a, "--allowedTools"), "");
    }

    #[test]
    fn never_exposes_shell_or_file_tools() {
        let a = build(&spec());
        assert_eq!(value_after(&a, "--tools"), "WebSearch,WebFetch");
        assert!(!a.iter().any(|x| x.contains("Bash") || x.contains("Edit")));
    }
}
