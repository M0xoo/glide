//! The Codex app-server conversation (JSON-RPC 2.0, one JSON object per line), without any IO:
//! what to write for each thing Glide asks, and which [`AgentEvent`]s each line Codex writes
//! turns into. One thread per session; one turn at a time on it.
//!
//! Messages mid-turn go in with `turn/steer` (Codex appends them to the running turn and the
//! model reads them at its next step). While a turn is starting or stopping they wait, and go in
//! as soon as the turn has an id (steer) or has ended (a new `turn/start`).

use crate::AgentEvent;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub const NOT_SIGNED_IN: &str = "Not logged in to Codex. Run `codex login` in Terminal, sign in, then try again.";

/// Where the thread's current turn is.
#[derive(Clone, Debug, PartialEq)]
enum Turn {
    Idle,
    /// `turn/start` is out; Codex hasn't said the turn's id yet.
    Starting,
    Active(String),
    /// Interrupted; waiting for Codex to end the turn (its id, once known).
    Stopping(Option<String>),
}

/// What a request we sent was, to read its response.
#[derive(Clone, Debug)]
enum Pending {
    Initialize,
    Account,
    ThreadStart,
    TurnStart,
    Steer(Vec<Value>),
    Other,
}

pub struct Conn {
    next_id: u64,
    thread: Option<String>,
    turn: Turn,
    /// Input that waits for the thread, or for the turn to start or stop.
    queue: Vec<Value>,
    pending: HashMap<u64, Pending>,
    effort: Option<String>,
    /// Glide's MCP server name, to report when Codex can't reach it.
    mcp: Option<String>,
    /// The last complete agent message of this turn.
    turn_text: String,
    /// The last error already reported this turn (Codex repeats it in `turn/completed`).
    turn_error: Option<String>,
    /// The session can't go on (no handshake or no thread): the caller ends the process.
    pub fatal: bool,
    /// When Codex last said anything.
    heard: Instant,
    /// Tools running now (by item id): a long `act` or web search is quiet, not stalled.
    running: HashSet<String>,
    /// The running turn was stopped because its stream stalled: when it ends, carry on in a
    /// new one instead of ending Glide's turn.
    resuming: bool,
    /// Stalled turns carried on since Glide's turn began.
    resumes: u32,
    /// Reasoning items open now: the model thinks without a word on the wire (Glide turns
    /// reasoning summaries off), so a long quiet spell there isn't a stall yet.
    reasoning: HashSet<String>,
}

/// How much longer a quiet spell may last while the model reasons (high effort can think for
/// minutes) than [`STALL`].
const REASONING_STALL_FACTOR: u32 = 6;

/// Stalls carried on in one of Glide's turns before it ends with an error instead.
const MAX_RESUMES: u32 = 2;

/// How long a turn may go without a word from Codex (and no tool running) before it counts as
/// stalled. Codex waits out its own stream timeout (10 minutes) before retrying a response
/// stream that stopped: measured in the TextEdit sim, one run sat 10 minutes on "thinking".
pub const STALL: Duration = Duration::from_secs(45);

/// Sent after a stalled turn was stopped; the thread has the request already.
pub const STALL_RESUME: &str = "(Your last response stalled and was cut off. Carry on with the request from where it was.)";

pub type Out = (Vec<AgentEvent>, Vec<Value>);

impl Conn {
    pub fn new(effort: Option<String>, mcp: Option<String>) -> Self {
        Self { next_id: 1, thread: None, turn: Turn::Idle, queue: Vec::new(), pending: HashMap::new(), effort, mcp, turn_text: String::new(), turn_error: None, fatal: false, heard: Instant::now(), running: HashSet::new(), resuming: false, resumes: 0, reasoning: HashSet::new() }
    }

    fn request(&mut self, method: &str, params: Value, kind: Pending) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, kind);
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    /// The opening lines: handshake, account check and the thread (built by the caller).
    pub fn open(&mut self, thread_start: impl FnOnce(u64) -> Value) -> Vec<Value> {
        let init = self.request("initialize", json!({ "clientInfo": { "name": "glide", "title": "Glide", "version": env!("CARGO_PKG_VERSION") } }), Pending::Initialize);
        let account = self.request("account/read", json!({}), Pending::Account);
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, Pending::ThreadStart);
        vec![init, json!({ "jsonrpc": "2.0", "method": "initialized" }), account, thread_start(id)]
    }

    fn turn_start(&mut self, input: Vec<Value>) -> Value {
        self.turn = Turn::Starting;
        self.turn_text.clear();
        self.turn_error = None;
        let mut params = json!({ "threadId": self.thread, "input": input });
        if let Some(e) = &self.effort {
            params["effort"] = json!(e);
        }
        self.request("turn/start", params, Pending::TurnStart)
    }

    fn steer(&mut self, turn_id: &str, input: Vec<Value>) -> Value {
        let params = json!({ "threadId": self.thread, "expectedTurnId": turn_id, "input": input.clone() });
        self.request("turn/steer", params, Pending::Steer(input))
    }

    /// A user message (its input items). Safe at any time.
    pub fn send(&mut self, input: Vec<Value>) -> Vec<Value> {
        if self.thread.is_none() {
            self.queue.extend(input);
            return Vec::new();
        }
        match self.turn.clone() {
            Turn::Idle => {
                self.resumes = 0; // A new request: its own carry-ons.
                vec![self.turn_start(input)]
            }
            Turn::Active(id) => vec![self.steer(&id, input)],
            Turn::Starting | Turn::Stopping(_) => {
                self.queue.extend(input);
                Vec::new()
            }
        }
    }

    /// End the running turn; the thread stays. Messages that waited for it are dropped.
    pub fn interrupt(&mut self) -> Out {
        self.resuming = false; // The user's stop wins over carrying on after a stall.
        let dropped = !std::mem::take(&mut self.queue).is_empty();
        if self.thread.is_none() {
            // Still starting up: what waited for the thread was the turn, and it ends here.
            let ended = AgentEvent::TurnEnd { ok: false, interrupted: true, text: String::new(), duration_ms: 0 };
            return (if dropped { vec![ended] } else { Vec::new() }, Vec::new());
        }
        match self.turn.clone() {
            Turn::Active(id) => {
                self.turn = Turn::Stopping(Some(id.clone()));
                (Vec::new(), vec![self.request("turn/interrupt", json!({ "threadId": self.thread, "turnId": id }), Pending::Other)])
            }
            Turn::Starting => {
                self.turn = Turn::Stopping(None);
                (Vec::new(), Vec::new())
            }
            Turn::Idle | Turn::Stopping(_) => (Vec::new(), Vec::new()),
        }
    }

    /// Codex said the running turn's id (a `turn/start` response or `turn/started`).
    fn turn_known(&mut self, id: &str) -> Vec<Value> {
        match self.turn.clone() {
            Turn::Starting => {
                self.turn = Turn::Active(id.to_string());
                if self.queue.is_empty() {
                    Vec::new()
                } else {
                    let input = std::mem::take(&mut self.queue);
                    vec![self.steer(id, input)]
                }
            }
            Turn::Stopping(None) => {
                self.turn = Turn::Stopping(Some(id.to_string()));
                vec![self.request("turn/interrupt", json!({ "threadId": self.thread, "turnId": id }), Pending::Other)]
            }
            _ => Vec::new(),
        }
    }

    /// Start a turn with whatever waited, if anything did and nothing runs.
    fn flush(&mut self) -> Vec<Value> {
        if self.thread.is_some() && self.turn == Turn::Idle && !self.queue.is_empty() {
            let input = std::mem::take(&mut self.queue);
            vec![self.turn_start(input)]
        } else {
            Vec::new()
        }
    }

    /// Whether the running turn has gone quiet for `after` (longer while the model reasons)
    /// with no tool running, or a stop for an earlier stall got no answer in that time.
    pub fn stalled(&self, after: Duration) -> bool {
        let after = if self.reasoning.is_empty() { after } else { after * REASONING_STALL_FACTOR };
        let quiet = self.heard.elapsed() >= after;
        match self.turn {
            Turn::Active(_) => !self.resuming && self.running.is_empty() && quiet,
            Turn::Stopping(_) => self.resuming && quiet,
            _ => false,
        }
    }

    /// Stop a stalled turn; when it has ended, a new one carries on (see [`STALL_RESUME`]). If
    /// Codex didn't answer the stop either, the turn ends here with an error.
    pub fn restart_stalled(&mut self) -> Out {
        match self.turn.clone() {
            Turn::Active(id) => {
                self.resuming = true;
                self.heard = Instant::now();
                self.turn = Turn::Stopping(Some(id.clone()));
                (Vec::new(), vec![self.request("turn/interrupt", json!({ "threadId": self.thread, "turnId": id }), Pending::Other)])
            }
            Turn::Stopping(_) if self.resuming => {
                // Whatever Codex says about that turn later is about a turn Glide has ended.
                self.resuming = false;
                self.resumes = 0;
                self.running.clear();
                self.reasoning.clear();
                self.turn = Turn::Idle;
                let e = "Codex stopped responding. Try again in a moment.".to_string();
                let events = vec![AgentEvent::Error(e.clone()), AgentEvent::TurnEnd { ok: false, interrupted: false, text: e, duration_ms: 0 }];
                (events, self.flush())
            }
            _ => (Vec::new(), Vec::new()),
        }
    }

    /// One line from Codex.
    pub fn on_message(&mut self, v: &Value) -> Out {
        self.heard = Instant::now();
        match (v.get("id"), v.get("method")) {
            (Some(id), Some(method)) => (Vec::new(), vec![answer_server_request(id, method.as_str().unwrap_or_default())]),
            (Some(id), None) => self.on_response(id.as_u64().unwrap_or(0), v),
            (None, Some(method)) => self.on_notification(method.as_str().unwrap_or_default(), &v["params"]),
            (None, None) => (Vec::new(), Vec::new()),
        }
    }

    fn on_response(&mut self, id: u64, v: &Value) -> Out {
        let Some(kind) = self.pending.remove(&id) else { return (Vec::new(), Vec::new()) };
        let error = v.get("error").map(|e| e["message"].as_str().unwrap_or("Codex refused a request").to_string());
        let r = &v["result"];
        let mut events = Vec::new();
        let mut out = Vec::new();
        match (kind, error) {
            (Pending::Account, None) => {
                if r["account"].is_null() && r["requiresOpenaiAuth"].as_bool().unwrap_or(false) {
                    events.push(AgentEvent::Error(NOT_SIGNED_IN.into()));
                }
            }
            (Pending::ThreadStart, None) => {
                let tid = str_of(&r["thread"]["id"]);
                self.thread = Some(tid.clone());
                events.push(AgentEvent::Ready { session_id: tid, model: str_of(&r["model"]) });
                out.extend(self.flush());
            }
            (Pending::TurnStart, None) => {
                if let Some(tid) = r["turn"]["id"].as_str() {
                    out.extend(self.turn_known(tid));
                }
            }
            (Pending::TurnStart, Some(e)) => {
                // The turn never began: end it for Glide, then try whatever waited.
                self.turn = Turn::Idle;
                events.push(AgentEvent::Error(e.clone()));
                events.push(AgentEvent::TurnEnd { ok: false, interrupted: false, text: e, duration_ms: 0 });
                out.extend(self.flush());
            }
            (Pending::Steer(input), Some(_)) => {
                // The turn ended before the message got in: it starts the next one.
                if self.turn == Turn::Idle {
                    out.push(self.turn_start(input));
                } else {
                    let mut input = input;
                    input.append(&mut self.queue);
                    self.queue = input;
                }
            }
            (Pending::Initialize | Pending::ThreadStart, Some(e)) => {
                // No thread, no session: say why, end what waited, and let the process go.
                self.fatal = true;
                events.push(AgentEvent::Error(e.clone()));
                if !std::mem::take(&mut self.queue).is_empty() {
                    events.push(AgentEvent::TurnEnd { ok: false, interrupted: false, text: e, duration_ms: 0 });
                }
            }
            _ => {}
        }
        (events, out)
    }

    fn on_notification(&mut self, method: &str, p: &Value) -> Out {
        let mut events = Vec::new();
        let mut out = Vec::new();
        match method {
            "item/agentMessage/delta" => {
                let d = str_of(&p["delta"]);
                if !d.is_empty() {
                    events.push(AgentEvent::TextDelta(d));
                }
            }
            "item/started" => {
                if p["item"]["type"] == "reasoning" {
                    self.reasoning.insert(str_of(&p["item"]["id"]));
                } else if !matches!(p["item"]["type"].as_str(), Some("agentMessage" | "userMessage") | None) {
                    self.running.insert(str_of(&p["item"]["id"]));
                }
                events.extend(tool_use(&p["item"]))
            }
            "item/completed" => {
                let item = &p["item"];
                self.running.remove(item["id"].as_str().unwrap_or_default());
                self.reasoning.remove(item["id"].as_str().unwrap_or_default());
                if item["type"] == "agentMessage" {
                    let t = clean_text(item["text"].as_str().unwrap_or_default());
                    if !t.is_empty() {
                        self.turn_text = t.clone();
                        events.push(AgentEvent::Text(t));
                    }
                }
            }
            "turn/started" => {
                if let Some(id) = p["turn"]["id"].as_str() {
                    out.extend(self.turn_known(id));
                }
            }
            "error" => {
                // Codex retries dropped streams itself; only the final word matters.
                if !p["willRetry"].as_bool().unwrap_or(false) {
                    let e = error_text(&p["error"]);
                    self.turn_error = Some(e.clone());
                    events.push(AgentEvent::Error(e));
                }
            }
            "mcpServer/startupStatus/updated" => {
                if p["status"] == "failed" && self.mcp.as_deref().is_some_and(|m| p["name"] == m) {
                    events.push(AgentEvent::Error("Codex couldn't connect to Glide's tools.".into()));
                }
            }
            "turn/completed" => {
                let turn = &p["turn"];
                let status = turn["status"].as_str().unwrap_or_default();
                let mut text = std::mem::take(&mut self.turn_text);
                if status == "failed" {
                    let e = if turn["error"].is_object() { error_text(&turn["error"]) } else { "The Codex turn failed.".into() };
                    if self.turn_error.as_deref() != Some(e.as_str()) {
                        events.push(AgentEvent::Error(e.clone()));
                    }
                    if text.is_empty() {
                        text = e;
                    }
                }
                self.turn_error = None;
                self.turn = Turn::Idle;
                self.running.clear();
                self.reasoning.clear();
                let resume = std::mem::take(&mut self.resuming) && status == "interrupted";
                if resume && self.resumes >= MAX_RESUMES {
                    let e = "Codex stopped responding. Try again in a moment.".to_string();
                    events.push(AgentEvent::Error(e.clone()));
                    self.resumes = 0;
                    events.push(AgentEvent::TurnEnd { ok: false, interrupted: false, text: e, duration_ms: 0 });
                    out.extend(self.flush());
                    return (events, out);
                }
                if resume {
                    self.resumes += 1;
                    // Stopped by Glide for a stall, not by the user: the task goes on, with
                    // anything the user said meanwhile.
                    let mut input = vec![self::text(STALL_RESUME)];
                    input.append(&mut self.queue);
                    out.push(self.turn_start(input));
                    return (events, out);
                }
                self.resumes = 0;
                events.push(AgentEvent::TurnEnd {
                    ok: status == "completed",
                    interrupted: status == "interrupted",
                    text,
                    duration_ms: turn["durationMs"].as_u64().unwrap_or(0),
                });
                out.extend(self.flush());
            }
            _ => {}
        }
        (events, out)
    }
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn error_text(e: &Value) -> String {
    str_of(&e["message"])
}

/// A tool call, as Glide names tools (`mcp__<server>__<tool>`, like Claude Code).
fn tool_use(item: &Value) -> Option<AgentEvent> {
    let id = str_of(&item["id"]);
    let (name, input) = match item["type"].as_str()? {
        "mcpToolCall" => {
            // The always-loaded connection (see `args::ALWAYS_LOADED`) is the same Glide server.
            let server = str_of(&item["server"]);
            let server = server.strip_suffix("_reply").unwrap_or(&server);
            (format!("mcp__{server}__{}", str_of(&item["tool"])), item["arguments"].clone())
        }
        "webSearch" => ("web_search".to_string(), json!({ "query": item["query"], "action": item["action"] })),
        "dynamicToolCall" => (str_of(&item["tool"]), item["arguments"].clone()),
        // Locked out, but if a future Codex slips one in, Glide should see it.
        "commandExecution" => ("shell".to_string(), json!({ "command": item["command"] })),
        "fileChange" => ("apply_patch".to_string(), json!({ "changes": item["changes"] })),
        "collabAgentToolCall" => (str_of(&item["tool"]), json!({ "prompt": item["prompt"] })),
        "imageGeneration" => ("image_generation".to_string(), Value::Null),
        "imageView" => ("view_image".to_string(), json!({ "path": item["path"] })),
        _ => return None,
    };
    Some(AgentEvent::ToolUse { id, name, input })
}

/// Agent text without Codex's private-use citation markers (`\u{e200}cite\u{e202}…\u{e201}`).
pub fn clean_text(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut depth = 0u32;
    for c in t.chars() {
        match c {
            '\u{e200}' => depth += 1,
            '\u{e201}' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            _ => out.push(c),
        }
    }
    out.trim().to_string()
}

/// Codex asked Glide something. Approvals can't happen (approval policy is never, the
/// sandbox read-only); anything else is declined so the turn never hangs on an answer.
fn answer_server_request(id: &Value, method: &str) -> Value {
    let result = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => json!({ "decision": "decline" }),
        "applyPatchApproval" | "execCommandApproval" => json!({ "decision": "denied" }),
        "mcpServer/elicitation/request" => json!({ "action": "decline", "content": null }),
        _ => return json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("Glide doesn't handle {method}") } }),
    };
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// A text input item.
pub fn text(t: &str) -> Value {
    json!({ "type": "text", "text": t })
}

/// A JPEG input item.
pub fn jpeg(base64: &str) -> Value {
    json!({ "type": "image", "url": format!("data:image/jpeg;base64,{base64}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened() -> Conn {
        let mut c = Conn::new(Some("low".into()), Some("glide".into()));
        let lines = c.open(|id| json!({ "jsonrpc": "2.0", "id": id, "method": "thread/start", "params": {} }));
        let methods: Vec<&str> = lines.iter().map(|l| l["method"].as_str().unwrap()).collect();
        assert_eq!(methods, vec!["initialize", "initialized", "account/read", "thread/start"]);
        c
    }

    fn feed(c: &mut Conn, v: Value) -> Out {
        c.on_message(&v)
    }

    fn with_thread() -> Conn {
        let mut c = opened();
        let (ev, _) = feed(&mut c, json!({ "id": 3, "result": { "thread": { "id": "th" }, "model": "gpt-6-luna" } }));
        assert_eq!(ev, vec![AgentEvent::Ready { session_id: "th".into(), model: "gpt-6-luna".into() }]);
        c
    }

    fn lines(path: &str) -> Vec<Value> {
        let text = std::fs::read_to_string(format!("{}/src/codex/testdata/{path}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    /// Replays a real `codex app-server` session (recorded from the live test): answer, web
    /// search with a message steered into the running turn, interrupt, then go on.
    #[test]
    fn replays_a_recorded_chat_with_steer_and_interrupt() {
        let mut c = opened();
        let mut events = Vec::new();
        let mut writes: Vec<Value> = Vec::new();
        let mut turns_ended = 0;
        let mut steered = false;
        let mut interrupted = false;
        for v in lines("chat.jsonl") {
            let (ev, out) = c.on_message(&v);
            writes.extend(out);
            for e in &ev {
                match e {
                    AgentEvent::Ready { .. } => writes.extend(c.send(vec![text("What is 2+2? Reply with the digit only.")])),
                    AgentEvent::TurnEnd { .. } => {
                        turns_ended += 1;
                        match turns_ended {
                            1 => writes.extend(c.send(vec![text("Search the web: what year did the Eiffel Tower open?")])),
                            2 => writes.extend(c.send(vec![text("Write a 500-word story about a lighthouse keeper named Ada.")])),
                            3 => writes.extend(c.send(vec![text("What was the keeper's name? One word.")])),
                            _ => {}
                        }
                    }
                    AgentEvent::TextDelta(_) if turns_ended == 2 && !interrupted => {
                        interrupted = true;
                        writes.extend(c.interrupt().1);
                    }
                    _ => {}
                }
            }
            if turns_ended == 1 && !steered && v["method"] == "turn/started" {
                steered = true;
                writes.extend(c.send(vec![text("Also say the word BANANA in your answer.")]));
            }
            events.extend(ev);
        }
        let methods: Vec<&str> = writes.iter().map(|w| w["method"].as_str().unwrap_or_default()).collect();
        assert_eq!(methods, vec!["turn/start", "turn/start", "turn/steer", "turn/start", "turn/interrupt", "turn/start"]);
        // Ids line up with what the live session sent, so every response found its request.
        let ids: Vec<u64> = writes.iter().map(|w| w["id"].as_u64().unwrap()).collect();
        assert_eq!(ids, vec![4, 5, 6, 7, 8, 9]);
        assert_eq!(writes[0]["params"]["effort"], "low");
        assert_eq!(writes[2]["params"]["expectedTurnId"], "01a293ca-6539-7a63-b61b-0daaabaf46e7");

        assert!(matches!(&events[0], AgentEvent::Ready { model, .. } if model == "gpt-6-luna"));
        let ends: Vec<&AgentEvent> = events.iter().filter(|e| matches!(e, AgentEvent::TurnEnd { .. })).collect();
        assert_eq!(ends.len(), 4);
        assert!(matches!(ends[0], AgentEvent::TurnEnd { ok: true, interrupted: false, text, .. } if text == "4"));
        assert!(matches!(ends[1], AgentEvent::TurnEnd { ok: true, text, .. } if text.contains("1889") && text.contains("BANANA")));
        assert!(matches!(ends[2], AgentEvent::TurnEnd { ok: false, interrupted: true, .. }));
        assert!(matches!(ends[3], AgentEvent::TurnEnd { ok: true, text, .. } if text.contains("Ada")));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::ToolUse { name, .. } if name == "web_search")));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::TextDelta(_))));
        assert!(!events.iter().any(|e| matches!(e, AgentEvent::Error(_))), "{events:?}");
    }

    /// A real Glide desk task (the sim's Finder case): Glide's MCP tools come out named the way
    /// Claude Code names them.
    #[test]
    fn replays_a_recorded_desk_task_with_glide_tools() {
        let mut c = opened();
        let mut events = Vec::new();
        for v in lines("desk_finder.jsonl") {
            let (ev, _) = c.on_message(&v);
            if ev.iter().any(|e| matches!(e, AgentEvent::Ready { .. })) {
                let out = c.send(vec![text("make the folder")]);
                assert_eq!(out[0]["id"], 4);
            }
            events.extend(ev);
        }
        let tools: Vec<&str> = events.iter().filter_map(|e| if let AgentEvent::ToolUse { name, .. } = e { Some(name.as_str()) } else { None }).collect();
        assert!(tools.contains(&"mcp__glide__act"), "{tools:?}");
        assert_eq!(tools.last(), Some(&"mcp__glide__tell_user"));
        let act = events.iter().find_map(|e| if let AgentEvent::ToolUse { name, input, .. } = e { (name == "mcp__glide__act").then_some(input) } else { None }).unwrap();
        assert!(act.is_object(), "act's arguments: {act}");
        assert!(matches!(events.last(), Some(AgentEvent::TurnEnd { ok: true, .. })));
    }

    #[test]
    fn messages_before_the_thread_wait_then_start_one_turn() {
        let mut c = opened();
        assert!(c.send(vec![text("a")]).is_empty());
        assert!(c.send(vec![text("b")]).is_empty());
        let (_, out) = feed(&mut c, json!({ "id": 3, "result": { "thread": { "id": "th" }, "model": "m" } }));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["method"], "turn/start");
        assert_eq!(out[0]["params"]["input"], json!([text("a"), text("b")]));
        assert_eq!(out[0]["params"]["threadId"], "th");
    }

    #[test]
    fn a_message_while_the_turn_starts_is_steered_in_once_it_has_an_id() {
        let mut c = with_thread();
        let start = c.send(vec![text("go")]);
        assert_eq!(start[0]["method"], "turn/start");
        assert!(c.send(vec![text("also this")]).is_empty());
        let (_, out) = feed(&mut c, json!({ "id": start[0]["id"], "result": { "turn": { "id": "t1", "status": "inProgress" } } }));
        assert_eq!(out[0]["method"], "turn/steer");
        assert_eq!(out[0]["params"]["expectedTurnId"], "t1");
        // turn/started repeats the id; nothing is sent twice.
        assert!(feed(&mut c, json!({ "method": "turn/started", "params": { "turn": { "id": "t1" } } })).1.is_empty());
    }

    #[test]
    fn a_steer_that_misses_the_turn_starts_the_next_one() {
        let mut c = with_thread();
        c.send(vec![text("go")]);
        feed(&mut c, json!({ "method": "turn/started", "params": { "turn": { "id": "t1" } } }));
        let steer = c.send(vec![text("late")]);
        assert_eq!(steer[0]["method"], "turn/steer");
        let (ev, out) = feed(&mut c, json!({ "method": "turn/completed", "params": { "turn": { "id": "t1", "status": "completed", "durationMs": 5 } } }));
        assert!(matches!(&ev[0], AgentEvent::TurnEnd { ok: true, duration_ms: 5, .. }));
        assert!(out.is_empty());
        let (_, out) = feed(&mut c, json!({ "id": steer[0]["id"], "error": { "code": -32600, "message": "no active turn to steer" } }));
        assert_eq!(out[0]["method"], "turn/start");
        assert_eq!(out[0]["params"]["input"], json!([text("late")]));
    }

    #[test]
    fn interrupt_while_starting_waits_for_the_id_and_later_messages_start_a_new_turn() {
        let mut c = with_thread();
        let start = c.send(vec![text("go")]);
        assert_eq!(c.interrupt(), (Vec::new(), Vec::new()));
        assert!(c.send(vec![text("instead")]).is_empty());
        let (_, out) = feed(&mut c, json!({ "id": start[0]["id"], "result": { "turn": { "id": "t1" } } }));
        assert_eq!(out[0]["method"], "turn/interrupt");
        assert_eq!(out[0]["params"]["turnId"], "t1");
        let (ev, out) = feed(&mut c, json!({ "method": "turn/completed", "params": { "turn": { "id": "t1", "status": "interrupted" } } }));
        assert!(matches!(&ev[0], AgentEvent::TurnEnd { ok: false, interrupted: true, .. }));
        assert_eq!(out[0]["method"], "turn/start");
        assert_eq!(out[0]["params"]["input"], json!([text("instead")]));
    }

    #[test]
    fn signed_out_says_so_at_once() {
        let mut c = opened();
        let (ev, _) = feed(&mut c, json!({ "id": 2, "result": { "account": null, "requiresOpenaiAuth": true } }));
        assert_eq!(ev, vec![AgentEvent::Error(NOT_SIGNED_IN.into())]);
        let (ev, _) = feed(&mut c, json!({ "id": 2, "result": { "account": { "type": "chatgpt" }, "requiresOpenaiAuth": true } }));
        assert!(ev.is_empty());
    }

    /// From a real signed-out run: retries stay quiet, the final error shows once, the turn ends.
    #[test]
    fn a_failed_turn_reports_its_error_once() {
        let mut c = with_thread();
        let start = c.send(vec![text("hi")]);
        feed(&mut c, json!({ "id": start[0]["id"], "result": { "turn": { "id": "t1" } } }));
        let retry = json!({"method":"error","params":{"error":{"message":"Reconnecting... 3/5","codexErrorInfo":{"responseStreamDisconnected":{"httpStatusCode":401}}},"willRetry":true,"threadId":"th","turnId":"t1"}});
        assert!(feed(&mut c, retry).0.is_empty());
        let msg = "unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: https://api.openai.com/v1/responses";
        let (ev, _) = feed(&mut c, json!({"method":"error","params":{"error":{"message":msg,"codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":401}}},"willRetry":false,"threadId":"th","turnId":"t1"}}));
        assert_eq!(ev, vec![AgentEvent::Error(msg.into())]);
        let (ev, _) = feed(&mut c, json!({"method":"turn/completed","params":{"turn":{"id":"t1","status":"failed","error":{"message":msg},"durationMs":15652}}}));
        assert_eq!(ev, vec![AgentEvent::TurnEnd { ok: false, interrupted: false, text: msg.into(), duration_ms: 15652 }]);
    }

    #[test]
    fn a_turn_codex_refuses_still_ends() {
        let mut c = with_thread();
        let start = c.send(vec![text("hi")]);
        let (ev, _) = feed(&mut c, json!({ "id": start[0]["id"], "error": { "code": -32600, "message": "bad effort" } }));
        assert!(matches!(&ev[0], AgentEvent::Error(e) if e == "bad effort"));
        assert!(matches!(&ev[1], AgentEvent::TurnEnd { ok: false, .. }));
        assert_eq!(c.send(vec![text("again")])[0]["method"], "turn/start");
    }

    #[test]
    fn glide_tools_unreachable_is_reported_other_servers_are_not() {
        let mut c = with_thread();
        let failed = |name: &str| json!({"method":"mcpServer/startupStatus/updated","params":{"name":name,"status":"failed","error":"MCP startup failed"}});
        assert!(matches!(&feed(&mut c, failed("glide")).0[..], [AgentEvent::Error(_)]));
        assert!(feed(&mut c, failed("other")).0.is_empty());
    }

    #[test]
    fn codex_questions_are_declined_never_left_hanging() {
        let mut c = with_thread();
        let (_, out) = feed(&mut c, json!({"id": 90, "method": "item/commandExecution/requestApproval", "params": {}}));
        assert_eq!(out[0], json!({"jsonrpc":"2.0","id":90,"result":{"decision":"decline"}}));
        let (_, out) = feed(&mut c, json!({"id": "x", "method": "item/tool/requestUserInput", "params": {}}));
        assert_eq!(out[0]["id"], "x");
        assert_eq!(out[0]["error"]["code"], -32601);
        let (_, out) = feed(&mut c, json!({"id": 91, "method": "mcpServer/elicitation/request", "params": {}}));
        assert_eq!(out[0]["result"]["action"], "decline");
    }

    #[test]
    fn citation_markers_are_cut_from_text() {
        assert_eq!(clean_text("Argentina won. \u{e200}cite\u{e202}turn0search12\u{e201}"), "Argentina won.");
        assert_eq!(clean_text("  plain  "), "plain");
    }

    #[test]
    fn a_picture_goes_after_the_words_as_a_data_url() {
        let mut c = with_thread();
        let out = c.send(vec![text("what's this?"), jpeg("AAAA")]);
        let input = &out[0]["params"]["input"];
        assert_eq!(input[0], json!({"type":"text","text":"what's this?"}));
        assert_eq!(input[1], json!({"type":"image","url":"data:image/jpeg;base64,AAAA"}));
    }

    #[test]
    fn stop_before_the_thread_exists_ends_the_waiting_turn() {
        let mut c = opened();
        c.send(vec![text("open Safari")]);
        let (ev, out) = c.interrupt();
        assert_eq!(ev, vec![AgentEvent::TurnEnd { ok: false, interrupted: true, text: String::new(), duration_ms: 0 }]);
        assert!(out.is_empty());
        // The thread arrives later: the dropped message doesn't start a turn.
        let (_, out) = feed(&mut c, json!({ "id": 3, "result": { "thread": { "id": "th" }, "model": "m" } }));
        assert!(out.is_empty());
        // Nothing waiting, nothing to end.
        assert_eq!(opened().interrupt(), (Vec::new(), Vec::new()));
    }

    #[test]
    fn a_failed_thread_start_is_fatal_and_ends_what_waited() {
        let mut c = opened();
        c.send(vec![text("hi")]);
        let (ev, _) = feed(&mut c, json!({ "id": 3, "error": { "code": -32600, "message": "unknown model" } }));
        assert!(c.fatal);
        assert_eq!(ev[0], AgentEvent::Error("unknown model".into()));
        assert!(matches!(&ev[1], AgentEvent::TurnEnd { ok: false, interrupted: false, .. }));
        let mut c = opened();
        let (ev, _) = feed(&mut c, json!({ "id": 1, "error": { "code": -32600, "message": "bad handshake" } }));
        assert!(c.fatal);
        assert_eq!(ev, vec![AgentEvent::Error("bad handshake".into())]);
    }

    #[test]
    fn tools_from_the_always_loaded_connection_keep_glides_name() {
        let item = json!({ "type": "mcpToolCall", "id": "c1", "server": "glide_reply", "tool": "tell_user", "arguments": { "text": "69,104" } });
        let Some(AgentEvent::ToolUse { name, .. }) = tool_use(&item) else { panic!() };
        assert_eq!(name, "mcp__glide__tell_user");
    }

    #[test]
    fn a_stalled_turn_is_stopped_and_carried_on_without_ending_glides_turn() {
        let mut c = Conn::new(None, None);
        c.thread = Some("t".into());
        c.turn = Turn::Active("u1".into());
        assert!(c.stalled(Duration::ZERO));
        let (_, out) = c.restart_stalled();
        assert_eq!(out[0]["method"], "turn/interrupt");
        assert!(!c.stalled(Duration::from_secs(45)), "one stop at a time: the stop gets its own wait");
        let (ev, out) = c.on_message(&json!({ "method": "turn/completed", "params": { "turn": { "id": "u1", "status": "interrupted" } } }));
        assert!(ev.iter().all(|e| !matches!(e, AgentEvent::TurnEnd { .. })), "{ev:?}");
        assert_eq!(out[0]["method"], "turn/start");
        assert!(out[0]["params"]["input"][0]["text"].as_str().unwrap().contains("stalled"));
    }

    #[test]
    fn a_running_tool_or_the_users_stop_is_not_a_stall() {
        let mut c = Conn::new(None, None);
        c.thread = Some("t".into());
        c.turn = Turn::Active("u1".into());
        c.on_message(&json!({ "method": "item/started", "params": { "item": { "id": "i1", "type": "mcpToolCall", "server": "glide", "tool": "act" } } }));
        assert!(!c.stalled(Duration::ZERO));
        c.on_message(&json!({ "method": "item/completed", "params": { "item": { "id": "i1", "type": "mcpToolCall" } } }));
        assert!(c.stalled(Duration::ZERO));
        c.restart_stalled();
        c.interrupt();
        let (ev, _) = c.on_message(&json!({ "method": "turn/completed", "params": { "turn": { "id": "u1", "status": "interrupted" } } }));
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::TurnEnd { interrupted: true, .. })), "{ev:?}");
    }

    #[test]
    fn a_turn_that_keeps_stalling_ends_with_an_error() {
        let mut c = Conn::new(None, None);
        c.thread = Some("t".into());
        let done = json!({ "method": "turn/completed", "params": { "turn": { "id": "u", "status": "interrupted" } } });
        for _ in 0..MAX_RESUMES {
            c.turn = Turn::Active("u".into());
            c.restart_stalled();
            let (ev, out) = c.on_message(&done);
            assert!(ev.is_empty() && out[0]["method"] == "turn/start");
        }
        c.turn = Turn::Active("u".into());
        c.restart_stalled();
        let (ev, _) = c.on_message(&done);
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::TurnEnd { ok: false, interrupted: false, .. })), "{ev:?}");
    }

    #[test]
    fn a_model_that_reasons_quietly_gets_longer() {
        let mut c = Conn::new(None, None);
        c.thread = Some("t".into());
        c.turn = Turn::Active("u".into());
        c.on_message(&json!({ "method": "item/started", "params": { "item": { "id": "r1", "type": "reasoning" } } }));
        c.heard = Instant::now() - Duration::from_secs(60);
        assert!(!c.stalled(Duration::from_secs(45)), "reasoning: up to 6 × 45 s");
        c.on_message(&json!({ "method": "item/completed", "params": { "item": { "id": "r1", "type": "reasoning" } } }));
        c.heard = Instant::now() - Duration::from_secs(60);
        assert!(c.stalled(Duration::from_secs(45)));
    }

    #[test]
    fn a_stop_codex_never_answers_ends_the_turn() {
        let mut c = Conn::new(None, None);
        c.thread = Some("t".into());
        c.turn = Turn::Active("u".into());
        c.restart_stalled();
        assert!(c.stalled(Duration::ZERO), "no answer to the stop");
        let (ev, _) = c.restart_stalled();
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::TurnEnd { ok: false, .. })), "{ev:?}");
        assert_eq!(c.turn, Turn::Idle);
    }
}
