use std::path::PathBuf;
use std::sync::mpsc::Receiver;

/// Which tools a session may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolProfile {
    /// Foreground: drives the real screen through Glide's MCP tools, plus web lookups.
    Desk,
    /// Background: never touches the screen. Web lookups and Glide's MCP tools for reporting.
    WebOnly,
    /// No tools at all: a quick question and its answer (fewer tokens a turn, a quicker answer).
    Bare,
}

/// An MCP server the session should connect to (Glide's own tool server).
#[derive(Clone, Debug)]
pub struct McpEndpoint {
    /// Server name; tools appear to the model as `mcp__<name>__<tool>`.
    pub name: String,
    pub url: String,
    pub token: String,
}

#[derive(Clone, Debug)]
pub struct SessionSpec {
    pub system_prompt: String,
    pub model: String,
    pub effort: Option<String>,
    pub profile: ToolProfile,
    /// For hard questions (`ask_expert`): the model must think first, where this provider
    /// otherwise keeps a model from it for speed.
    pub hard: bool,
    pub mcp: Option<McpEndpoint>,
    pub cwd: PathBuf,
}

/// What a running session reports, provider-neutral.
#[derive(Clone, Debug, PartialEq)]
pub enum AgentEvent {
    /// The session is up; `model` is what the provider actually resolved.
    Ready { session_id: String, model: String },
    /// Streaming assistant text.
    TextDelta(String),
    /// A complete assistant text block.
    Text(String),
    /// The agent called a tool.
    ToolUse { id: String, name: String, input: serde_json::Value },
    /// The agent started writing a tool call (block `index` of its message), before its input.
    ToolInputStart { index: u64, id: String, name: String },
    /// More of a tool call's input, as JSON text (it parses only once the call is complete).
    ToolInputDelta { index: u64, json: String },
    /// A turn ended and the agent waits for the next message.
    TurnEnd { ok: bool, interrupted: bool, text: String, duration_ms: u64 },
    /// Something the user should see: sign-in, rate limits, crashes.
    Error(String),
    /// Something the user should know that stops nothing (another model answers than the one picked).
    Notice(String),
    /// The provider process ended.
    Exited(Option<i32>),
}

/// A live conversation with an agent.
pub trait Session: Send + Sync {
    /// Send a user message. Safe mid-turn: the provider delivers it between tool calls.
    fn send(&self, text: &str);
    /// Send a user message with a picture after its text (a JPEG, base64). A provider that
    /// can't take pictures sends the text alone.
    fn send_with_image(&self, text: &str, _jpeg_base64: &str) {
        self.send(text);
    }
    /// End the current turn but keep the conversation; send another message to go on.
    fn interrupt(&self);
    fn kill(&self);
    fn is_alive(&self) -> bool;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    /// The provider can run now: its CLI is installed (and, where it can tell, signed in), its
    /// key is set, or its local server answers.
    pub installed: bool,
    pub version: Option<String>,
    /// One sentence for the settings sheet: what it runs on, or what's missing.
    pub detail: String,
}

/// A model a provider offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    /// What goes in [`SessionSpec::model`] and settings.json.
    pub id: String,
    /// What the user sees.
    pub label: String,
    /// A word or two: "fastest", "balanced", "smartest", "local".
    pub note: String,
}

impl ModelInfo {
    pub fn new(id: &str, label: &str, note: &str) -> Self {
        Self { id: id.into(), label: label.into(), note: note.into() }
    }
}

/// How a provider gets access to a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// A CLI the user already signed in to, on a plan they already pay for.
    Subscription,
    /// An API key the user pastes into settings (kept in the Keychain, see [`crate::keys`]).
    ApiKey { get_key_url: &'static str },
    /// A model server on this Mac; nothing to sign in to.
    Local,
}

pub type Started = (Box<dyn Session>, Receiver<AgentEvent>);

/// A provider's own voice input, on the user's sign-in with it (`glide-voice` runs it).
#[derive(Clone)]
pub enum Dictation {
    /// Claude Code's dictation: its CLI, and the PATH to run it with.
    ClaudeCode { binary: String, path: String },
    /// Codex's live voice, through `codex app-server`. `launch` may run the CLI: not for the main
    /// thread.
    CodexLive { binary: String, launch: std::sync::Arc<dyn Fn() -> Result<CliLaunch, String> + Send + Sync> },
}

/// What to run a CLI with.
#[derive(Clone, Debug)]
pub struct CliLaunch {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: std::path::PathBuf,
}

pub trait Provider: Send + Sync {
    /// How this provider hears the user, if it can.
    fn dictation(&self) -> Option<Dictation> {
        None
    }
    fn id(&self) -> &'static str;
    fn label(&self) -> &'static str;
    fn access(&self) -> Access {
        Access::Subscription
    }
    /// Models offered in settings, fastest first. The first one also answers quick visual
    /// checks (watch's eyes), so it must take pictures.
    fn models(&self) -> Vec<ModelInfo>;
    fn default_model(&self) -> String;
    /// Whether a model id that isn't in [`Provider::models`] may still be asked for (a router
    /// with hundreds of models, a local server the user pulls models into): the Model sheet then
    /// offers a field for one.
    fn accepts_any_model(&self) -> bool {
        false
    }
    /// Whether this provider can run `id`. Settings may still name the last provider's model
    /// (Claude's "sonnet" after a switch to Ollama); that must not reach this one.
    fn accepts_model(&self, id: &str) -> bool {
        self.models().iter().any(|m| m.id == id)
    }
    /// Reasoning efforts this provider understands, lowest first (empty: no such setting).
    fn efforts(&self) -> &'static [&'static str] {
        &[]
    }
    /// The effort a new session starts with (Glide's speed wants the lowest that still works).
    fn default_effort(&self) -> Option<&'static str> {
        self.efforts().first().copied()
    }
    /// The model for hard questions (`ask_expert`) when settings name none: the one
    /// [`Provider::models`] calls smartest. `None`: no model stands out, so there's nobody to
    /// ask (see [`resolve_expert`]).
    fn expert_model(&self) -> Option<String> {
        self.models().into_iter().find(|m| m.note == "smartest").map(|m| m.id)
    }
    /// Whether two ids name the same model (an alias and a full name).
    fn same_model(&self, a: &str, b: &str) -> bool {
        a == b
    }
    fn health(&self) -> Health;
    /// What to tell the user when the provider says they're signed out or their key is bad.
    fn sign_in_hint(&self) -> String;
    /// Whether an error from this provider means sign-in (or the key) is the problem.
    fn is_sign_in_problem(&self, error: &str) -> bool {
        let e = error.to_lowercase();
        ["not logged in", "/login", "invalid api key", "incorrect api key", "authentication", "unauthorized", "oauth token"]
            .iter()
            .any(|k| e.contains(k))
    }
    /// A few words for the feed when the agent calls one of the provider's own tools (a web
    /// search); `None` for tools the feed shouldn't mention.
    fn tool_note(&self, _tool: &str) -> Option<&'static str> {
        None
    }
    /// Whether this provider takes `effort`: one of `efforts`, or (overridden) others it knows
    /// but doesn't offer in the Model sheet.
    fn accepts_effort(&self, effort: &str) -> bool {
        self.efforts().contains(&effort)
    }
    fn start(&self, spec: SessionSpec) -> Result<Started, String>;
}

/// The model a session should use, given what settings ask for: the provider's default when
/// settings name nothing, or a model this provider doesn't have (settings still name the last
/// provider's model right after a switch).
pub fn resolve_model(p: &dyn Provider, wanted: &str) -> String {
    let wanted = wanted.trim();
    if wanted.is_empty() || p.accepts_model(wanted) {
        return if wanted.is_empty() { p.default_model() } else { wanted.to_string() };
    }
    let fallback = p.default_model();
    eprintln!("glide: {} has no model {wanted:?}; using {fallback}", p.label());
    fallback
}

/// The effort a session should use: `None` when settings ask for none or the provider has no
/// such setting, the provider's default for one it doesn't know (the last provider's).
pub fn resolve_effort(p: &dyn Provider, wanted: Option<&str>) -> Option<String> {
    match wanted {
        None => None,
        Some(w) if p.accepts_effort(w) => Some(w.to_string()),
        Some(w) => {
            let fallback = p.default_effort().map(String::from);
            if !p.efforts().is_empty() {
                eprintln!("glide: {} has no effort {w:?}; using {}", p.label(), fallback.as_deref().unwrap_or("none"));
            }
            fallback
        }
    }
}

/// Settings' word for no expert at all.
pub const NO_EXPERT: &str = "off";

/// The word an agent ends its turn with when all that's left waits on an expert's answer
/// (Glide's prompt asks for it). Not an answer: nothing to show the user.
pub const WAITING: &str = "Waiting";

/// Whether an agent's closing words are just [`WAITING`] ("Waiting.", "**Waiting**").
pub fn is_waiting(text: &str) -> bool {
    text.trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case(WAITING)
}

/// The model and effort hard questions go to, for an agent running on `model`: `wanted`
/// (settings), else the provider's smartest. `None` when settings turned it off or that is the
/// agent's own model. Asking the same model to think harder isn't worth the wait. Measured:
/// GPT-6-Luna got 1 hard problem of 4 at high, xhigh and max effort alike, in 1 to 4½ minutes.
pub fn resolve_expert(p: &dyn Provider, wanted: Option<&str>, model: &str) -> Option<(String, Option<String>)> {
    let wanted = wanted.map(str::trim).filter(|w| !w.is_empty());
    if wanted == Some(NO_EXPERT) {
        return None;
    }
    let expert = wanted.filter(|w| p.accepts_model(w)).map(String::from).or_else(|| p.expert_model()).filter(|e| !p.same_model(e, model))?;
    // Measured (25 problems with one right answer): Opus at medium got them all, as at high, in
    // less time. Where there's no medium, the most the provider offers.
    let efforts = p.efforts();
    let effort = efforts.iter().find(|e| **e == "medium").or(efforts.last());
    Some((expert, effort.map(|e| e.to_string())))
}

#[cfg(test)]
mod resolve_tests {
    use super::*;

    #[test]
    fn hard_questions_go_to_a_smarter_model_or_nobody() {
        let claude = crate::by_id("claude").unwrap();
        let ask = |wanted: Option<&str>, model: &str| resolve_expert(&*claude, wanted, model);
        let on = |m: &str, e: &str| Some((m.to_string(), Some(e.to_string())));
        assert_eq!(ask(None, "sonnet"), on("opus", "medium"));
        assert_eq!(ask(Some("sonnet"), "haiku"), on("sonnet", "medium"), "the one picked");
        assert_eq!(ask(Some("gpt-6-luna"), "sonnet"), on("opus", "medium"), "another provider's model");
        assert_eq!(ask(Some("off"), "sonnet"), None);
        assert_eq!(ask(None, "opus"), None, "nobody smarter than the agent");
        assert_eq!(ask(None, "claude-opus-5-5"), None, "by its full name too");
        assert_eq!(ask(None, "opus[1m]"), None);
        assert_eq!(ask(Some("sonnet"), "sonnet"), None);
        let gemini = crate::by_id("gemini").unwrap();
        assert_eq!(resolve_expert(&*gemini, None, "flash"), on("pro", "high"), "no medium there");
    }

    #[test]
    fn a_switch_drops_the_last_providers_model_and_effort() {
        let claude = crate::by_id("claude").unwrap();
        assert_eq!(resolve_model(&*claude, "sonnet"), "sonnet");
        assert_eq!(resolve_model(&*claude, "gpt-6-luna"), claude.default_model());
        assert_eq!(resolve_model(&*claude, ""), claude.default_model());
        assert_eq!(resolve_effort(&*claude, Some("high")).as_deref(), Some("high"));
        assert_eq!(resolve_effort(&*claude, Some("xhigh-unknown")).as_deref(), claude.default_effort());
        assert_eq!(resolve_effort(&*claude, None), None);
    }
}
