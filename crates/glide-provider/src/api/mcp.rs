//! A client for Glide's MCP server (Streamable HTTP, JSON answers): initialize, list the tools,
//! call them.

use super::http::{self, CancelSlot};
use crate::McpEndpoint;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

const PROTOCOL: &str = "2025-06-18";
const CONNECT: Duration = Duration::from_secs(5);
/// Listing tools is quick; calls may wait on the user (a confirmation) as long as it takes.
const LIST_READ: Duration = Duration::from_secs(15);
/// A tool may wait on the user (a confirmation); past this it's stuck, not waiting.
const CALL_READ: Duration = Duration::from_secs(15 * 60);

pub struct Mcp {
    pub name: String,
    url: String,
    auth: String,
    session: Mutex<Option<String>>,
    next_id: AtomicU64,
    pub cancel: CancelSlot,
}

/// A tool as the server lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

/// What a call gave back: its text, and any pictures as (mime, base64).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub text: String,
    pub images: Vec<(String, String)>,
    pub is_error: bool,
}

impl Mcp {
    pub fn new(ep: &McpEndpoint) -> Self {
        Self {
            name: ep.name.clone(),
            url: ep.url.clone(),
            auth: format!("Bearer {}", ep.token),
            session: Mutex::new(None),
            next_id: AtomicU64::new(1),
            cancel: Default::default(),
        }
    }

    fn post(&self, msg: &Value, read: Option<Duration>, should_stop: &dyn Fn() -> bool) -> Result<Option<Value>, String> {
        let body = msg.to_string();
        let sid = self.session.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut headers = vec![
            ("Authorization", self.auth.as_str()),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
            ("MCP-Protocol-Version", PROTOCOL),
        ];
        if let Some(s) = &sid {
            headers.push(("Mcp-Session-Id", s));
        }
        let reply = http::request("POST", &self.url, &headers, Some(body.as_bytes()), CONNECT, read, Some((&self.cancel, should_stop)))?;
        if let Some(s) = reply.header("mcp-session-id") {
            *self.session.lock().unwrap_or_else(|p| p.into_inner()) = Some(s.to_string());
        }
        if reply.status == 202 || reply.body.is_empty() {
            return Ok(None);
        }
        if !(200..300).contains(&reply.status) {
            return Err(format!("Glide's tools answered {}", reply.status));
        }
        let text = String::from_utf8_lossy(&reply.body);
        let is_sse = reply.header("content-type").is_some_and(|c| c.contains("event-stream"));
        let v = if is_sse {
            // The last `data:` line carries the response.
            text.lines().filter_map(|l| l.strip_prefix("data:")).filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok()).next_back()
        } else {
            serde_json::from_str(&text).ok()
        };
        v.map(Some).ok_or_else(|| "Glide's tools sent something unreadable".to_string())
    }

    fn rpc(&self, method: &str, params: Value, read: Option<Duration>, should_stop: &dyn Fn() -> bool) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let reply = self.post(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }), read, should_stop)?.ok_or("Glide's tools didn't answer")?;
        if let Some(e) = reply.get("error") {
            return Err(e["message"].as_str().unwrap_or("tool server error").to_string());
        }
        Ok(reply["result"].clone())
    }

    /// Handshake, then the tool list. Also the server's instructions for the model, if any.
    pub fn connect(&self) -> Result<(String, Vec<Tool>), String> {
        let init = self.rpc(
            "initialize",
            json!({ "protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": { "name": "glide", "version": env!("CARGO_PKG_VERSION") } }),
            Some(LIST_READ),
            &|| false,
        )?;
        self.post(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }), Some(LIST_READ), &|| false)?;
        let list = self.rpc("tools/list", json!({}), Some(LIST_READ), &|| false)?;
        Ok((init["instructions"].as_str().unwrap_or_default().trim().to_string(), parse_tools(&list)))
    }

    /// Run a tool. `should_stop` is asked once the call is out (an interrupt cuts it).
    pub fn call(&self, tool: &str, args: &Value, should_stop: &dyn Fn() -> bool) -> Output {
        let args = if args.is_object() { args.clone() } else { json!({}) };
        match self.rpc("tools/call", json!({ "name": tool, "arguments": args }), Some(CALL_READ), should_stop) {
            Ok(r) => parse_output(&r),
            Err(e) => Output { text: format!("The tool failed: {e}"), images: Vec::new(), is_error: true },
        }
    }
}

pub fn parse_tools(list: &Value) -> Vec<Tool> {
    list["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            Some(Tool {
                name: t["name"].as_str()?.to_string(),
                description: t["description"].as_str().unwrap_or_default().to_string(),
                schema: t["inputSchema"].clone(),
            })
        })
        .collect()
}

pub fn parse_output(r: &Value) -> Output {
    let mut out = Output { is_error: r["isError"].as_bool().unwrap_or(false), ..Default::default() };
    let mut texts = Vec::new();
    for c in r["content"].as_array().into_iter().flatten() {
        match c["type"].as_str() {
            Some("text") => texts.push(c["text"].as_str().unwrap_or_default().to_string()),
            Some("image") => out.images.push((c["mimeType"].as_str().unwrap_or("image/png").to_string(), c["data"].as_str().unwrap_or_default().to_string())),
            _ => {}
        }
    }
    out.text = texts.join("\n");
    if out.text.is_empty() {
        out.text = if out.images.is_empty() { "(no output)".into() } else { "(picture attached below)".into() };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tool_lists_and_results() {
        let tools = parse_tools(&json!({"tools":[{"name":"look","description":"Look","inputSchema":{"type":"object"}},{"description":"nameless"}]}));
        assert_eq!(tools, vec![Tool { name: "look".into(), description: "Look".into(), schema: json!({"type":"object"}) }]);
        let o = parse_output(&json!({"content":[{"type":"text","text":"a"},{"type":"image","mimeType":"image/jpeg","data":"QQ=="},{"type":"text","text":"b"}],"isError":false}));
        assert_eq!(o, Output { text: "a\nb".into(), images: vec![("image/jpeg".into(), "QQ==".into())], is_error: false });
    }
}
