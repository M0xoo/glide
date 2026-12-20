//! stream-json lines → provider-neutral [`AgentEvent`]s.

use crate::AgentEvent;
use serde_json::Value;

pub fn event(v: &Value) -> Vec<AgentEvent> {
    match v["type"].as_str().unwrap_or_default() {
        "system" if v["subtype"] == "init" => vec![AgentEvent::Ready {
            session_id: str_of(&v["session_id"]),
            model: str_of(&v["model"]),
        }],
        "stream_event" => stream_event(&v["event"]).into_iter().collect(),
        "assistant" => assistant_blocks(v),
        "result" => result(v),
        _ => Vec::new(),
    }
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// Text as it's written, and tool calls as they're written (so actions can start before the
/// call is complete).
fn stream_event(e: &Value) -> Option<AgentEvent> {
    let index = e["index"].as_u64().unwrap_or(0);
    match (e["type"].as_str()?, e["delta"]["type"].as_str(), e["content_block"]["type"].as_str()) {
        ("content_block_delta", Some("text_delta"), _) => Some(AgentEvent::TextDelta(str_of(&e["delta"]["text"]))),
        ("content_block_delta", Some("input_json_delta"), _) => Some(AgentEvent::ToolInputDelta { index, json: str_of(&e["delta"]["partial_json"]) }),
        ("content_block_start", _, Some("tool_use")) => {
            Some(AgentEvent::ToolInputStart { index, id: str_of(&e["content_block"]["id"]), name: str_of(&e["content_block"]["name"]) })
        }
        _ => None,
    }
}

fn assistant_blocks(v: &Value) -> Vec<AgentEvent> {
    let blocks = v["message"]["content"].as_array().map(Vec::as_slice).unwrap_or_default();
    blocks
        .iter()
        .filter_map(|c| match c["type"].as_str()? {
            "text" => {
                let t = c["text"].as_str()?.trim();
                (!t.is_empty()).then(|| AgentEvent::Text(t.to_string()))
            }
            "tool_use" => Some(AgentEvent::ToolUse {
                id: str_of(&c["id"]),
                name: str_of(&c["name"]),
                input: c["input"].clone(),
            }),
            _ => None,
        })
        .collect()
}

fn result(v: &Value) -> Vec<AgentEvent> {
    let subtype = v["subtype"].as_str().unwrap_or_default();
    let is_error = v["is_error"].as_bool().unwrap_or(false);
    let text = str_of(&v["result"]);
    let mut out = Vec::new();
    // Sign-in and quota problems arrive as an erroring "success" result with the reason as text.
    if is_error && !text.is_empty() {
        out.push(AgentEvent::Error(text.clone()));
    }
    out.push(AgentEvent::TurnEnd {
        ok: subtype == "success" && !is_error,
        interrupted: subtype == "error_during_execution",
        text,
        duration_ms: v["duration_ms"].as_u64().unwrap_or(0),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn init_reports_session_and_model() {
        let v = json!({"type":"system","subtype":"init","session_id":"s1","model":"claude-sonnet"});
        assert_eq!(event(&v), vec![AgentEvent::Ready { session_id: "s1".into(), model: "claude-sonnet".into() }]);
    }

    #[test]
    fn assistant_text_is_trimmed_and_tool_calls_kept_in_order() {
        let v = json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"  Opening Safari  "},
            {"type":"text","text":"   "},
            {"type":"tool_use","id":"t1","name":"mcp__glide__act","input":{"actions":[]}}]}});
        let ev = event(&v);
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[0], AgentEvent::Text("Opening Safari".into()));
        assert!(matches!(&ev[1], AgentEvent::ToolUse { name, id, .. } if name == "mcp__glide__act" && id == "t1"));
    }

    #[test]
    fn interrupted_turn_is_flagged() {
        let v = json!({"type":"result","subtype":"error_during_execution","result":"","duration_ms":12});
        assert_eq!(
            event(&v),
            vec![AgentEvent::TurnEnd { ok: false, interrupted: true, text: String::new(), duration_ms: 12 }]
        );
    }

    #[test]
    fn sign_in_errors_surface_as_errors() {
        let v = json!({"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"});
        let ev = event(&v);
        assert!(matches!(&ev[0], AgentEvent::Error(t) if t.contains("/login")));
        assert!(matches!(&ev[1], AgentEvent::TurnEnd { ok: false, .. }));
    }

    #[test]
    fn partial_text_streams() {
        let v = json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}}});
        assert_eq!(event(&v), vec![AgentEvent::TextDelta("Hi".into())]);
        let start = json!({"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"mcp__glide__act","input":{}}}});
        assert_eq!(event(&start), vec![AgentEvent::ToolInputStart { index: 1, id: "t1".into(), name: "mcp__glide__act".into() }]);
        let input = json!({"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"actions\":["}}});
        assert_eq!(event(&input), vec![AgentEvent::ToolInputDelta { index: 1, json: "{\"actions\":[".into() }]);
    }
}
