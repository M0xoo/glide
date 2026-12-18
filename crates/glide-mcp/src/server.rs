use crate::protocol;
use crate::ToolHandler;
use serde_json::Value;
use std::io::Read;
use std::sync::Arc;
use tiny_http::{Header, Method, Request, Response, Server};

#[derive(Clone, Debug)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    /// Sent to the client at initialize; clients may show it to the model.
    pub instructions: String,
}

/// A running server. Dropping it stops accepting connections.
pub struct McpServer {
    pub url: String,
    pub token: String,
    server: Arc<Server>,
}

impl McpServer {
    /// Bind to a free loopback port and serve on background threads.
    pub fn start(handler: Arc<dyn ToolHandler>, info: ServerInfo) -> std::io::Result<Self> {
        let server = Arc::new(Server::http("127.0.0.1:0").map_err(std::io::Error::other)?);
        let port = server.server_addr().to_ip().map(|a| a.port()).unwrap_or_default();
        let token = random_token();
        let accept = server.clone();
        let (auth, info) = (format!("Bearer {token}"), Arc::new(info));
        std::thread::Builder::new().name("glide-mcp".into()).spawn(move || {
            for request in accept.incoming_requests() {
                let (handler, info, auth) = (handler.clone(), info.clone(), auth.clone());
                // Tool calls may block on the user (confirmations), so each gets a thread.
                std::thread::spawn(move || serve(request, &*handler, &info, &auth));
            }
        })?;
        Ok(Self { url: format!("http://127.0.0.1:{port}/mcp"), token, server })
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

fn serve(mut req: Request, handler: &dyn ToolHandler, info: &ServerInfo, auth: &str) {
    let authorized = req.headers().iter().any(|h| h.field.equiv("Authorization") && h.value.as_str() == auth);
    if !authorized {
        let _ = req.respond(Response::empty(401));
        return;
    }
    if *req.method() != Method::Post {
        // No server-initiated stream: we never push notifications.
        let _ = req.respond(Response::empty(405));
        return;
    }
    let mut body = String::new();
    if req.as_reader().read_to_string(&mut body).is_err() {
        let _ = req.respond(Response::empty(400));
        return;
    }
    let Ok(json) = serde_json::from_str::<Value>(&body) else {
        let _ = req.respond(Response::empty(400));
        return;
    };
    let _ = match protocol::handle_body(handler, info, &json) {
        Some(reply) => req.respond(Response::from_string(reply.to_string()).with_header(json_header())),
        None => req.respond(Response::empty(202)),
    };
}

fn json_header() -> Header {
    Header::from_bytes("Content-Type", "application/json").expect("static header is valid")
}

fn random_token() -> String {
    let mut bytes = [0u8; 24];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_err() {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        bytes.iter_mut().enumerate().for_each(|(i, b)| *b = (seed >> (i % 16 * 8)) as u8 ^ i as u8);
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ToolDef, ToolOutput};
    use serde_json::json;
    use std::io::Write;
    use std::net::TcpStream;

    struct Hello;
    impl ToolHandler for Hello {
        fn tools(&self) -> Vec<ToolDef> {
            vec![]
        }
        fn call(&self, _: &str, _: &Value) -> ToolOutput {
            ToolOutput::text("hi")
        }
    }

    fn post(url: &str, token: &str, body: &str) -> String {
        let addr = url.trim_start_matches("http://").trim_end_matches("/mcp");
        let mut s = TcpStream::connect(addr).unwrap();
        write!(
            s,
            "POST /mcp HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn serves_tool_calls_over_http_and_rejects_bad_tokens() {
        let info = ServerInfo { name: "t".into(), version: "0".into(), instructions: String::new() };
        let srv = McpServer::start(Arc::new(Hello), info).unwrap();
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"x","arguments":{}}}).to_string();
        let ok = post(&srv.url, &srv.token, &call);
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.contains("\"text\":\"hi\""));
        assert!(post(&srv.url, "wrong", &call).starts_with("HTTP/1.1 401"));
    }
}
