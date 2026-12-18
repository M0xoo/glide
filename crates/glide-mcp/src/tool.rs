use serde_json::{json, Value};

/// A tool as advertised in `tools/list`.
#[derive(Clone, Debug)]
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    /// JSON Schema of the arguments.
    pub input_schema: Value,
    /// Hint for clients: the tool only reads.
    pub read_only: bool,
}

impl ToolDef {
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema,
            "annotations": { "readOnlyHint": self.read_only },
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    /// Base64 image data.
    Image { mime: &'static str, data: String },
}

impl Content {
    fn to_json(&self) -> Value {
        match self {
            Self::Text(t) => json!({ "type": "text", "text": t }),
            Self::Image { mime, data } => json!({ "type": "image", "mimeType": mime, "data": data }),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolOutput {
    pub content: Vec<Content>,
    pub is_error: bool,
}

impl ToolOutput {
    pub fn text(t: impl Into<String>) -> Self {
        Self { content: vec![Content::Text(t.into())], is_error: false }
    }

    pub fn error(t: impl Into<String>) -> Self {
        Self { content: vec![Content::Text(t.into())], is_error: true }
    }

    pub fn with(mut self, c: Content) -> Self {
        self.content.push(c);
        self
    }

    /// Put a line in front of the result (used to deliver notices along with any tool).
    pub fn prepend_text(mut self, t: impl Into<String>) -> Self {
        self.content.insert(0, Content::Text(t.into()));
        self
    }

    pub fn first_text(&self) -> &str {
        self.content
            .iter()
            .find_map(|c| match c {
                Content::Text(t) => Some(t.as_str()),
                Content::Image { .. } => None,
            })
            .unwrap_or_default()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "content": self.content.iter().map(Content::to_json).collect::<Vec<_>>(),
            "isError": self.is_error,
        })
    }
}

/// Implemented by whoever owns the tools. Calls may block (a tool can wait for the user)
/// and arrive on any thread.
pub trait ToolHandler: Send + Sync + 'static {
    fn tools(&self) -> Vec<ToolDef>;
    fn call(&self, name: &str, args: &Value) -> ToolOutput;
}
