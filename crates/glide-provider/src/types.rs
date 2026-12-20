use std::path::PathBuf;
use std::sync::mpsc::Receiver;

/// Which tools a session may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolProfile {
    /// Foreground: drives the real screen through Glide's MCP tools, plus web lookups.
    Desk,
    /// Background: never touches the screen. Web lookups and Glide's MCP tools for reporting.
    WebOnly,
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

pub trait Provider: Send + Sync {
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
    /// with hundreds of models, a local server the user pulls models into).
    fn accepts_any_model(&self) -> bool {
        false
    }
    /// Reasoning efforts this provider understands, lowest first (empty: no such setting).
    fn efforts(&self) -> &'static [&'static str] {
        &[]
    }
    /// The effort a new session starts with (Glide's speed wants the lowest that still works).
    fn default_effort(&self) -> Option<&'static str> {
        self.efforts().first().copied()
    }
    fn health(&self) -> Health;
    /// What to tell the user when the provider says they're signed out or their key is bad.
    fn sign_in_hint(&self) -> String;
    /// Whether an error from this provider means sign-in (or the key) is the problem.
    fn is_sign_in_problem(&self, error: &str) -> bool {
        let e = error.to_lowercase();
        ["not logged in", "/login", "invalid api key", "incorrect api key", "authentication", "unauthorized", "oauth token", "sign in", "log in"]
            .iter()
            .any(|k| e.contains(k))
    }
    /// A few words for the feed when the agent calls one of the provider's own tools (a web
    /// search); `None` for tools the feed shouldn't mention.
    fn tool_note(&self, _tool: &str) -> Option<&'static str> {
        None
    }
    fn start(&self, spec: SessionSpec) -> Result<Started, String>;
}

/// The model a session should use, given what settings ask for: the provider's default when
/// settings name nothing, or a model this provider doesn't have (settings still name the last
/// provider's model right after a switch).
pub fn resolve_model(p: &dyn Provider, wanted: &str) -> String {
    let wanted = wanted.trim();
    if !wanted.is_empty() && (p.accepts_any_model() || p.models().iter().any(|m| m.id == wanted)) {
        wanted.to_string()
    } else {
        p.default_model()
    }
}

/// The effort a session should use: `None` for providers without one, the provider's default
/// for one it doesn't know.
pub fn resolve_effort(p: &dyn Provider, wanted: Option<&str>) -> Option<String> {
    match wanted {
        Some(w) if p.efforts().contains(&w) => Some(w.to_string()),
        _ => p.default_effort().map(String::from),
    }
}
