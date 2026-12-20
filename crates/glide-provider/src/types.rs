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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Health {
    pub installed: bool,
    pub version: Option<String>,
    pub detail: String,
}

pub type Started = (Box<dyn Session>, Receiver<AgentEvent>);

pub trait Provider: Send + Sync {
    fn id(&self) -> &'static str;
    fn label(&self) -> &'static str;
    /// Model aliases offered in settings, fastest first.
    fn models(&self) -> &'static [&'static str];
    fn default_model(&self) -> &'static str;
    fn health(&self) -> Health;
    fn start(&self, spec: SessionSpec) -> Result<Started, String>;
}
