//! JSON-RPC handling for the MCP methods we serve. Pure: request in, response out.

use crate::{ServerInfo, ToolHandler};
use serde_json::{json, Value};

const DEFAULT_PROTOCOL: &str = "2025-06-18";

/// `None` for notifications (no `id`), which get no response body.
pub fn handle(handler: &dyn ToolHandler, info: &ServerInfo, req: &Value) -> Option<Value> {
    let id = req.get("id").cloned()?;
    let method = req["method"].as_str().unwrap_or_default();
    let params = &req["params"];
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or(DEFAULT_PROTOCOL),
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": info.name, "version": info.version },
            "instructions": info.instructions,
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": handler.tools().iter().map(|t| t.to_json()).collect::<Vec<_>>() })),
        "tools/call" => match params["name"].as_str() {
            Some(name) => Ok(handler.call(name, &params["arguments"]).to_json()),
            None => Err((-32602, "missing tool name".to_string())),
        },
        other => Err((-32601, format!("method not found: {other}"))),
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((code, message)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    })
}

/// A POST body may be one message or a batch.
pub fn handle_body(handler: &dyn ToolHandler, info: &ServerInfo, body: &Value) -> Option<Value> {
    match body {
        Value::Array(batch) => {
            let out: Vec<Value> = batch.iter().filter_map(|r| handle(handler, info, r)).collect();
            (!out.is_empty()).then_some(Value::Array(out))
        }
        single => handle(handler, info, single),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ToolDef, ToolOutput};

    struct Echo;
    impl ToolHandler for Echo {
        fn tools(&self) -> Vec<ToolDef> {
            vec![ToolDef { name: "echo", description: "echo", input_schema: json!({"type":"object"}), read_only: true }]
        }
        fn call(&self, name: &str, args: &Value) -> ToolOutput {
            ToolOutput::text(format!("{name}:{}", args["x"]))
        }
    }

    fn info() -> ServerInfo {
        ServerInfo { name: "glide".into(), version: "0".into(), instructions: "hi".into() }
    }

    #[test]
    fn initialize_echoes_protocol_version() {
        let r = handle(&Echo, &info(), &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2099-01-01"}})).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2099-01-01");
        assert_eq!(r["result"]["serverInfo"]["name"], "glide");
    }

    #[test]
    fn lists_and_calls_tools() {
        let l = handle(&Echo, &info(), &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
        assert_eq!(l["result"]["tools"][0]["name"], "echo");
        assert_eq!(l["result"]["tools"][0]["annotations"]["readOnlyHint"], true);
        let c = handle(&Echo, &info(), &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{"x":5}}})).unwrap();
        assert_eq!(c["result"]["content"][0]["text"], "echo:5");
        assert_eq!(c["result"]["isError"], false);
    }

    #[test]
    fn notifications_get_no_reply_and_unknown_methods_error() {
        assert!(handle(&Echo, &info(), &json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        let e = handle(&Echo, &info(), &json!({"jsonrpc":"2.0","id":9,"method":"nope"})).unwrap();
        assert_eq!(e["error"]["code"], -32601);
    }

    #[test]
    fn batches() {
        let b = json!([{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/x"}]);
        assert_eq!(handle_body(&Echo, &info(), &b).unwrap().as_array().unwrap().len(), 1);
    }
}
