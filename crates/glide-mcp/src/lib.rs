//! A small MCP server over streamable HTTP (JSON responses, no SSE), bound to loopback and
//! guarded by a bearer token. Tools live in-process behind [`ToolHandler`], so a tool call
//! is a function call, not another process.

mod protocol;
mod server;
mod tool;

pub use server::{McpServer, ServerInfo};
pub use tool::{Content, ToolDef, ToolHandler, ToolOutput};
