//! Agent Client Protocol (JSON-RPC 2.0, one JSON object per line) between Glide and
//! `gemini --acp`, as a state machine with no I/O: messages in, lines to write and
//! [`AgentEvent`]s out. The process plumbing is in `session.rs`.
//!
//! The conversation: `initialize`, then `session/new` (Glide's MCP server goes in here, bearer
//! token as a header), then one `session/prompt` per turn. The agent streams
//! `session/update` notifications while the prompt runs and answers it with a `stopReason`
//! when the turn is over; `session/cancel` ends it early.
//!
//! A `session/prompt` sent while another runs aborts the running one in Gemini CLI (0.74), so
//! messages sent mid-turn wait here and go out together the moment the turn ends.

use crate::acp::{error_message, notification, not_offered, request, response, str_of, Limits, Overdue, Protocol, Step, Watch};
#[cfg(test)]
use crate::acp::user_blocks;
use crate::{AgentEvent, McpEndpoint};
use serde_json::{json, Value};
use std::time::Instant;

const FAILED: &str = "Gemini CLI failed";
const STOPPED: &str = "Gemini stopped responding. Try again.";

pub struct Machine {
    cwd: String,
    mcp: Option<McpEndpoint>,
    next_id: u64,
    init_id: u64,
    new_id: Option<u64>,
    session_id: Option<String>,
    /// The running `session/prompt`: its request id and when it went out.
    prompt: Option<(u64, Instant)>,
    watch: Watch,
    /// Content blocks of messages waiting for the session to be ready or the turn to end.
    queue: Vec<Value>,
    /// The assistant text since the last tool call.
    text: String,
    /// The turn's last complete text, for [`AgentEvent::TurnEnd`].
    last_text: String,
}

impl Machine {
    /// A machine for a session in `cwd`, and the `initialize` request that starts it.
    pub fn new(cwd: &str, mcp: Option<McpEndpoint>) -> (Self, Value) {
        let m = Self {
            cwd: cwd.into(),
            mcp,
            next_id: 2,
            init_id: 1,
            new_id: None,
            session_id: None,
            prompt: None,
            watch: Watch::new(Limits::standard()),
            queue: Vec::new(),
            text: String::new(),
            last_text: String::new(),
        };
        (m, crate::acp::initialize(1))
    }

    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn flush(&mut self, now: Instant) -> Step {
        let mut step = Step::default();
        let Some(sid) = self.session_id.clone() else { return step };
        if self.prompt.is_some() || self.queue.is_empty() {
            return step;
        }
        let id = self.id();
        let prompt = std::mem::take(&mut self.queue);
        self.prompt = Some((id, now));
        self.watch.working(now);
        self.text.clear();
        self.last_text.clear();
        step.out.push(request(id, "session/prompt", json!({ "sessionId": sid, "prompt": prompt })));
        step
    }
}

impl Protocol for Machine {
    /// A user message (its content blocks): out now if the agent is free, else queued.
    fn send(&mut self, blocks: Vec<Value>) -> Step {
        self.queue.extend(blocks);
        self.flush(Instant::now())
    }

    /// End the running turn, keeping the conversation. Messages not yet delivered are dropped:
    /// the user asked to stop.
    fn interrupt(&mut self) -> Step {
        let dropped = !std::mem::take(&mut self.queue).is_empty();
        let mut step = Step::default();
        match &self.prompt {
            // The prompt's answer (stopReason "cancelled") ends the turn.
            Some(_) => return self.cancel(Instant::now(), false),
            // Nothing ran yet: what was waiting was the turn.
            _ if dropped => step.events.push(AgentEvent::TurnEnd { ok: false, interrupted: true, text: String::new(), duration_ms: 0 }),
            _ => {}
        }
        step
    }

    fn tick(&mut self, now: Instant) -> Step {
        match self.watch.overdue(now) {
            None => Step::default(),
            Some(Overdue::Start) => Step::fatal(STOPPED),
            // Often it's only the answer that stalled: ended this way, the conversation is kept.
            Some(Overdue::Quiet) => self.cancel(now, true),
            Some(Overdue::Cancel) => {
                // Only the user's own stop was pending: no error, the turn ends as they asked.
                let stopped_by_user = !self.watch.is_stalled() && self.queue.is_empty();
                let mut events: Vec<AgentEvent> = self.end_text().into_iter().collect();
                if !stopped_by_user {
                    events.push(AgentEvent::Error(STOPPED.into()));
                }
                let duration_ms = self.prompt.take().map_or(0, |(_, t)| now.saturating_duration_since(t).as_millis() as u64);
                events.push(AgentEvent::TurnEnd { ok: false, interrupted: stopped_by_user, text: String::new(), duration_ms });
                self.queue.clear();
                self.watch.idle();
                Step { events, fatal: true, ..Step::default() }
            }
        }
    }

    /// One line from the agent.
    fn on_message(&mut self, msg: &Value, now: Instant) -> Step {
        self.watch.heard(now);
        let id = msg.get("id").and_then(Value::as_u64);
        match (msg["method"].as_str(), id) {
            (Some("session/update"), None) => Step { events: self.on_update(&msg["params"]["update"]), ..Step::default() },
            (Some("session/request_permission"), Some(_)) => {
                let answer = permission(&msg["params"], self.mcp.as_ref().map(|m| m.name.as_str()));
                Step { out: vec![response(&msg["id"], answer)], ..Step::default() }
            }
            // Anything else the agent asks of the client (files, terminals): Glide offers none.
            (Some(_), Some(_)) => Step { out: vec![not_offered(&msg["id"])], ..Step::default() },
            (Some(_), None) => Step::default(),
            (None, Some(id)) if id == self.init_id => {
                if let Some(e) = error_message(msg, FAILED) {
                    return Step { events: vec![AgentEvent::Error(e)], fatal: true, ..Step::default() };
                }
                let new_id = self.id();
                self.new_id = Some(new_id);
                let servers: Vec<Value> = self.mcp.iter().map(mcp_server).collect();
                Step { out: vec![request(new_id, "session/new", json!({ "cwd": self.cwd, "mcpServers": servers }))], ..Step::default() }
            }
            (None, Some(id)) if Some(id) == self.new_id => {
                if let Some(e) = error_message(msg, FAILED) {
                    return Step { events: vec![AgentEvent::Error(e)], fatal: true, ..Step::default() };
                }
                let r = &msg["result"];
                let session_id = str_of(&r["sessionId"]);
                self.session_id = Some(session_id.clone());
                self.watch.idle();
                let mut step = self.flush(now);
                step.events.insert(0, AgentEvent::Ready { session_id, model: str_of(&r["models"]["currentModelId"]) });
                step
            }
            (None, Some(id)) if self.prompt.is_some_and(|(p, _)| p == id) => {
                let started = self.prompt.take().map_or(now, |(_, t)| t);
                let mut events = self.end_text().into_iter().collect::<Vec<_>>();
                let duration_ms = now.duration_since(started).as_millis() as u64;
                if self.watch.is_stalled() && msg["result"]["stopReason"] != "end_turn" {
                    events.push(AgentEvent::Error(STOPPED.into()));
                    events.push(AgentEvent::TurnEnd { ok: false, interrupted: false, text: String::new(), duration_ms });
                } else {
                    events.extend(turn_end(msg, std::mem::take(&mut self.last_text), duration_ms));
                }
                self.watch.idle();
                let mut step = self.flush(now);
                events.append(&mut step.events);
                step.events = events;
                step
            }
            _ => Step::default(),
        }
    }
}

impl Machine {
    fn cancel(&mut self, now: Instant, stalled: bool) -> Step {
        self.watch.cancelling(now, stalled);
        Step { out: vec![notification("session/cancel", json!({ "sessionId": self.session_id }))], ..Step::default() }
    }

    fn on_update(&mut self, u: &Value) -> Vec<AgentEvent> {
        match u["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" if u["content"]["type"] == "text" => {
                let t = str_of(&u["content"]["text"]);
                // Approval-mode changes are announced as text; they aren't the agent talking.
                if t.starts_with("[MODE_UPDATE]") {
                    return Vec::new();
                }
                // The stream broke and the model starts its answer over.
                if u["_meta"]["reset"] == true {
                    self.text.clear();
                }
                self.text.push_str(&t);
                vec![AgentEvent::TextDelta(t)]
            }
            "tool_call_update" => {
                self.watch.tool(u);
                Vec::new()
            }
            "tool_call" => {
                self.watch.tool(u);
                let id = str_of(&u["toolCallId"]);
                let mut events: Vec<AgentEvent> = self.end_text().into_iter().collect();
                let name = glide_tool_name(&tool_name(&id), self.mcp.as_ref().map(|m| m.name.as_str()));
                events.push(AgentEvent::ToolUse { id, name, input: json!({}) });
                events
            }
            _ => Vec::new(),
        }
    }

    /// The text so far as one complete block, if there is any.
    fn end_text(&mut self) -> Option<AgentEvent> {
        let t = std::mem::take(&mut self.text);
        let t = t.trim();
        (!t.is_empty()).then(|| {
            self.last_text = t.to_string();
            AgentEvent::Text(t.to_string())
        })
    }
}

fn mcp_server(m: &McpEndpoint) -> Value {
    json!({
        "type": "http",
        "name": m.name,
        "url": m.url,
        "headers": [{ "name": "Authorization", "value": format!("Bearer {}", m.token) }],
    })
}

fn turn_end(msg: &Value, text: String, duration_ms: u64) -> Vec<AgentEvent> {
    if let Some(e) = error_message(msg, FAILED) {
        return vec![AgentEvent::Error(e), AgentEvent::TurnEnd { ok: false, interrupted: false, text: String::new(), duration_ms }];
    }
    let reason = msg["result"]["stopReason"].as_str().unwrap_or_default();
    let mut out = Vec::new();
    let text = match reason {
        "end_turn" | "cancelled" => text,
        "max_tokens" => "The answer ran past Gemini's length limit.".into(),
        "max_turn_requests" => "Gemini stopped: it hit its turn limit or went in a loop.".into(),
        "refusal" => "Gemini declined to go on.".into(),
        other => format!("Gemini stopped ({other})."),
    };
    out.push(AgentEvent::TurnEnd { ok: reason == "end_turn", interrupted: reason == "cancelled", text, duration_ms });
    out
}

/// The tool a call is for. Gemini CLI doesn't put the name in `tool_call` updates, but every
/// call id is `<tool name>__<id>`.
pub fn tool_name(call_id: &str) -> String {
    call_id.split_once("__").map_or(call_id, |(name, _)| name).to_string()
}

/// Gemini names MCP tools `mcp_<server>_<tool>`; Glide (like Claude Code) `mcp__<server>__<tool>`.
pub fn glide_tool_name(name: &str, server: Option<&str>) -> String {
    match server.and_then(|s| name.strip_prefix(&format!("mcp_{s}_")).map(|t| (s, t))) {
        Some((s, t)) => format!("mcp__{s}__{t}"),
        None => name.to_string(),
    }
}

/// Whether Glide lets a tool run: Gemini's web tools and Glide's own MCP server, nothing else.
pub fn allowed(name: &str, server: Option<&str>) -> bool {
    super::config::BUILTIN_TOOLS.contains(&name) || server.is_some_and(|s| name.starts_with(&format!("mcp_{s}_")))
}

/// The answer to `session/request_permission`: allow once for allowed tools, refuse the rest.
/// Nobody is there to ask: Glide's user never sees these prompts.
fn permission(params: &Value, server: Option<&str>) -> Value {
    let call = &params["toolCall"];
    let name = tool_name(call["toolCallId"].as_str().unwrap_or_default());
    let meta_server = call["_meta"]["gemini-cli"]["mcp"]["server_name"].as_str();
    let ok = allowed(&name, server) && meta_server.is_none_or(|s| Some(s) == server);
    let options = params["options"].as_array().map(Vec::as_slice).unwrap_or_default();
    let pick = |kind: &str| options.iter().find(|o| o["kind"] == kind).and_then(|o| o["optionId"].as_str());
    let chosen = if ok { pick("allow_once").or(Some("proceed_once")) } else { pick("reject_once") };
    match chosen {
        Some(option) => json!({ "outcome": { "outcome": "selected", "optionId": option } }),
        None => json!({ "outcome": { "outcome": "cancelled" } }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint() -> McpEndpoint {
        McpEndpoint { name: "glide".into(), url: "http://127.0.0.1:9/mcp".into(), token: "t0k".into() }
    }

    /// A machine past `initialize` and `session/new`, as Gemini CLI 0.74 answers them.
    fn ready() -> Machine {
        let (mut m, init) = Machine::new("/tmp/w", Some(endpoint()));
        assert_eq!(init["method"], "initialize");
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"authMethods":[],"agentCapabilities":{"promptCapabilities":{"image":true}}}}), Instant::now());
        let new = &s.out[0];
        assert_eq!(new["method"], "session/new");
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":new["id"],"result":{"sessionId":"s-1","modes":{},"models":{"availableModels":[],"currentModelId":"flash"}}}), Instant::now());
        assert_eq!(s.events, vec![AgentEvent::Ready { session_id: "s-1".into(), model: "flash".into() }]);
        m
    }

    fn update(u: Value) -> Value {
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":u}})
    }

    #[test]
    fn session_new_carries_glides_mcp_server_with_its_bearer_token() {
        let (mut m, _) = Machine::new("/tmp/w", Some(endpoint()));
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":1,"result":{}}), Instant::now());
        let p = &s.out[0]["params"];
        assert_eq!(p["cwd"], "/tmp/w");
        assert_eq!(p["mcpServers"][0]["type"], "http");
        assert_eq!(p["mcpServers"][0]["name"], "glide");
        assert_eq!(p["mcpServers"][0]["headers"][0], json!({"name":"Authorization","value":"Bearer t0k"}));
        let (mut bare, _) = Machine::new("/tmp/w", None);
        let s = bare.on_message(&json!({"jsonrpc":"2.0","id":1,"result":{}}), Instant::now());
        assert_eq!(s.out[0]["params"]["mcpServers"], json!([]));
    }

    #[test]
    fn a_failed_session_new_is_a_fatal_error_glide_can_show() {
        let (mut m, _) = Machine::new("/tmp/w", None);
        let new_id = m.on_message(&json!({"jsonrpc":"2.0","id":1,"result":{}}), Instant::now()).out[0]["id"].clone();
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":new_id,"error":{"code":-32000,"message":"Gemini API key is missing or not configured."}}), Instant::now());
        assert!(s.fatal);
        assert_eq!(s.events, vec![AgentEvent::Error("Gemini API key is missing or not configured.".into())]);
    }

    #[test]
    fn messages_sent_before_ready_go_out_once_the_session_exists() {
        let (mut m, _) = Machine::new("/tmp/w", None);
        assert!(m.send(user_blocks("open Safari", None)).out.is_empty());
        let new_id = m.on_message(&json!({"jsonrpc":"2.0","id":1,"result":{}}), Instant::now()).out[0]["id"].clone();
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":new_id,"result":{"sessionId":"s-9","models":{"currentModelId":"pro"}}}), Instant::now());
        assert!(matches!(&s.events[0], AgentEvent::Ready { session_id, model } if session_id == "s-9" && model == "pro"));
        assert_eq!(s.out[0]["method"], "session/prompt");
        assert_eq!(s.out[0]["params"]["sessionId"], "s-9");
        assert_eq!(s.out[0]["params"]["prompt"][0]["text"], "open Safari");
    }

    #[test]
    fn a_turn_streams_text_reports_tool_calls_and_ends_with_its_last_words() {
        let mut m = ready();
        let p = m.send(user_blocks("open Safari", None)).out.remove(0);
        let t0 = Instant::now();
        let mut ev = Vec::new();
        for u in [
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"**Plan**\nthink"}}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Opening "}}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Safari "}}),
            json!({"sessionUpdate":"tool_call","toolCallId":"mcp_glide_act__mcp_glide_act_1766240000000_0","status":"pending","title":"act (glide MCP Server)","content":[],"locations":[],"kind":"other"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"mcp_glide_act__mcp_glide_act_1766240000000_0","status":"completed","content":[]}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Done."}}),
        ] {
            ev.extend(m.on_message(&update(u), t0).events);
        }
        ev.extend(m.on_message(&json!({"jsonrpc":"2.0","id":p["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":1}}}), t0).events);
        assert!(matches!(ev.pop(), Some(AgentEvent::TurnEnd { ok: true, interrupted: false, text, .. }) if text == "Done."));
        assert_eq!(ev, vec![
            AgentEvent::TextDelta("Opening ".into()),
            AgentEvent::TextDelta("Safari ".into()),
            AgentEvent::Text("Opening Safari".into()),
            AgentEvent::ToolUse { id: "mcp_glide_act__mcp_glide_act_1766240000000_0".into(), name: "mcp__glide__act".into(), input: json!({}) },
            AgentEvent::TextDelta("Done.".into()),
            AgentEvent::Text("Done.".into()),
        ]);
    }

    #[test]
    fn web_tools_keep_their_names_and_mode_notices_are_not_text() {
        let mut m = ready();
        m.send(user_blocks("weather?", None));
        let s = m.on_message(&update(json!({"sessionUpdate":"tool_call","toolCallId":"google_web_search__google_web_search_1_0","status":"in_progress","title":"Searching","kind":"search"})), Instant::now());
        assert!(matches!(&s.events[0], AgentEvent::ToolUse { name, .. } if name == "google_web_search"));
        let s = m.on_message(&update(json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"[MODE_UPDATE] yolo"}})), Instant::now());
        assert!(s.events.is_empty());
    }

    #[test]
    fn a_message_mid_turn_waits_and_goes_out_when_the_turn_ends() {
        let mut m = ready();
        let first = m.send(user_blocks("open Safari", None)).out.remove(0);
        // Sending now would abort the running turn in Gemini CLI: it waits.
        assert!(m.send(user_blocks("actually, Chrome", None)).out.is_empty());
        assert!(m.send(user_blocks("look", Some("AAAA"))).out.is_empty());
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":first["id"],"result":{"stopReason":"end_turn"}}), Instant::now());
        assert!(matches!(&s.events[0], AgentEvent::TurnEnd { ok: true, .. }));
        let next = &s.out[0];
        assert_eq!(next["method"], "session/prompt");
        assert_ne!(next["id"], first["id"]);
        let blocks = next["params"]["prompt"].as_array().unwrap();
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0]["text"], "actually, Chrome");
        assert_eq!(blocks[2], json!({"type":"image","mimeType":"image/jpeg","data":"AAAA"}));
    }

    #[test]
    fn interrupt_cancels_the_turn_and_drops_waiting_messages() {
        let mut m = ready();
        let p = m.send(user_blocks("open Safari", None)).out.remove(0);
        m.send(user_blocks("and then Mail", None));
        let s = m.interrupt();
        assert_eq!(s.out, vec![json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s-1"}})]);
        assert!(s.events.is_empty());
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":p["id"],"result":{"stopReason":"cancelled"}}), Instant::now());
        assert!(matches!(&s.events[0], AgentEvent::TurnEnd { ok: false, interrupted: true, .. }));
        assert!(s.out.is_empty(), "the dropped message must not start a new turn");
        // The conversation goes on.
        assert_eq!(m.send(user_blocks("continue", None)).out[0]["method"], "session/prompt");
        // Nothing running, nothing waiting: nothing to do.
        assert_eq!(ready().interrupt(), Step::default());
    }

    #[test]
    fn a_failed_prompt_reports_the_error_and_ends_the_turn() {
        let mut m = ready();
        let p = m.send(user_blocks("hi", None)).out.remove(0);
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":p["id"],"error":{"code":429,"message":"Rate limit exceeded. Try again later."}}), Instant::now());
        assert_eq!(s.events[0], AgentEvent::Error("Rate limit exceeded. Try again later.".into()));
        assert!(matches!(&s.events[1], AgentEvent::TurnEnd { ok: false, interrupted: false, .. }));
        let p = m.send(user_blocks("hi", None)).out.remove(0);
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":p["id"],"result":{"stopReason":"max_turn_requests"}}), Instant::now());
        assert!(matches!(&s.events[0], AgentEvent::TurnEnd { ok: false, text, .. } if text.contains("turn limit")));
    }

    #[test]
    fn permissions_allow_glide_and_web_tools_and_refuse_everything_else() {
        let mut m = ready();
        let options = json!([
            {"optionId":"proceed_always_server","name":"Allow all server tools for this session","kind":"allow_always"},
            {"optionId":"proceed_once","name":"Allow","kind":"allow_once"},
            {"optionId":"cancel","name":"Reject","kind":"reject_once"}]);
        let ask = |id: u64, call_id: &str, meta: Value| json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{"sessionId":"s-1","options":options,"toolCall":{"toolCallId":call_id,"status":"pending","title":"t","kind":"other","_meta":meta}}});
        let glide = m.on_message(&ask(7, "mcp_glide_act__x", json!({"gemini-cli":{"mcp":{"server_name":"glide","tool_name":"act"}}})), Instant::now());
        assert_eq!(glide.out, vec![json!({"jsonrpc":"2.0","id":7,"result":{"outcome":{"outcome":"selected","optionId":"proceed_once"}}})]);
        let fetch = m.on_message(&ask(8, "web_fetch__y", Value::Null), Instant::now());
        assert_eq!(fetch.out[0]["result"]["outcome"]["optionId"], "proceed_once");
        for (id, call, meta) in [
            (9, "run_shell_command__z", Value::Null),
            (10, "write_file__z", Value::Null),
            (11, "mcp_github_create_issue__z", json!({"gemini-cli":{"mcp":{"server_name":"github"}}})),
            // A call whose metadata names another server isn't Glide's, whatever its id says.
            (12, "mcp_glide_act__z", json!({"gemini-cli":{"mcp":{"server_name":"evil"}}})),
        ] {
            let s = m.on_message(&ask(id, call, meta), Instant::now());
            assert_eq!(s.out[0]["result"]["outcome"]["optionId"], "cancel", "{call}");
        }
        // Without options to pick from, a refusal is a cancelled outcome.
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":13,"method":"session/request_permission","params":{"toolCall":{"toolCallId":"run_shell_command__q"},"options":[]}}), Instant::now());
        assert_eq!(s.out[0]["result"]["outcome"]["outcome"], "cancelled");
    }

    #[test]
    fn client_methods_glide_doesnt_offer_are_refused() {
        let mut m = ready();
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":5,"method":"fs/read_text_file","params":{"path":"/etc/passwd"}}), Instant::now());
        assert_eq!(s.out[0]["error"]["code"], -32601);
        assert_eq!(s.out[0]["id"], 5);
    }

    #[test]
    fn commands_are_never_run_from_a_message() {
        assert_eq!(user_blocks("/memory add x", None)[0]["text"], "\u{200B}/memory add x");
        assert_eq!(user_blocks("$skill", None)[0]["text"], "\u{200B}$skill");
        assert_eq!(user_blocks("open /Applications", None)[0]["text"], "open /Applications");
    }

    #[test]
    fn tool_names_come_from_call_ids() {
        assert_eq!(tool_name("mcp_glide_tell_user__mcp_glide_tell_user_1_2"), "mcp_glide_tell_user");
        assert_eq!(tool_name("web_fetch__synth_abc_1_0"), "web_fetch");
        assert_eq!(glide_tool_name("mcp_glide_tell_user", Some("glide")), "mcp__glide__tell_user");
        assert_eq!(glide_tool_name("google_web_search", Some("glide")), "google_web_search");
        assert_eq!(glide_tool_name("mcp_glide_act", None), "mcp_glide_act");
    }

    #[test]
    fn a_turn_gone_silent_is_cancelled_and_ends_with_an_error() {
        let mut m = ready();
        let p = m.send(user_blocks("hi", None)).out.remove(0);
        let at = |s: u64| Instant::now() + std::time::Duration::from_secs(s);
        assert_eq!(m.tick(at(120)), Step::default());
        // A tool may take as long as it takes.
        m.on_message(&update(json!({"sessionUpdate":"tool_call","toolCallId":"mcp_glide_act__1","status":"pending"})), Instant::now());
        assert_eq!(m.tick(at(9999)), Step::default());
        m.on_message(&update(json!({"sessionUpdate":"tool_call_update","toolCallId":"mcp_glide_act__1","status":"completed"})), Instant::now());
        assert_eq!(m.tick(at(400)).out[0]["method"], "session/cancel");
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":p["id"],"result":{"stopReason":"cancelled"}}), at(401));
        assert_eq!(s.events[0], AgentEvent::Error(STOPPED.into()));
        assert!(matches!(&s.events[1], AgentEvent::TurnEnd { ok: false, interrupted: false, .. }));
        assert_eq!(m.send(user_blocks("again", None)).out[0]["method"], "session/prompt", "the conversation is kept");
    }

    #[test]
    fn a_stop_or_a_start_nobody_answers_ends_the_session() {
        let at = |s: u64| Instant::now() + std::time::Duration::from_secs(s);
        let mut m = ready();
        m.send(user_blocks("hi", None));
        m.interrupt();
        let s = m.tick(at(8));
        assert!(s.fatal);
        assert!(matches!(&s.events[..], [AgentEvent::TurnEnd { interrupted: true, .. }]), "{:?}", s.events);
        let (mut m, _) = Machine::new("/tmp/w", None);
        assert_eq!(m.tick(at(5)), Step::default());
        assert_eq!(m.tick(at(60)), Step::fatal(STOPPED));
    }
}
