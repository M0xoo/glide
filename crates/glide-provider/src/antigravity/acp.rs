//! Glide's side of `agy acp` (Agent Client Protocol, see [`crate::acp`]), as a state machine
//! with no I/O.
//!
//! The conversation: `initialize`, `session/new` (no MCP servers here: Glide's is in the home's
//! config, see `config.rs`), `session/set_model` with the model and effort as one id
//! (`gemini-helium-low`), then one `session/prompt` per turn. agy steers: a `session/prompt` sent
//! while another runs joins the running turn (the earlier prompt is answered `end_turn` at once
//! and the work goes on under the new one), so a message mid-turn goes out at once, and the turn
//! ends when no prompt is left unanswered.
//!
//! `session/cancel` ends it early. Until the cancelled prompts are answered agy takes no new one:
//! it refuses it, or cancels it with the rest. So what the user says meanwhile waits here.
//!
//! The last line of defence. When agy can't load Glide's agent it falls back, silently, to its
//! own, with a shell and file tools. The two announce different commands right after
//! `session/new`, so no message goes out before agy has announced exactly the locked-down
//! agent's, and anything else, then or later, stops the session. So does any tool outside Glide's
//! list.

use crate::acp::{error_message, not_offered, notification, request, response, str_of, Limits, Overdue, Protocol, Step, Watch};
use crate::AgentEvent;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::time::Instant;

const FAILED: &str = "Antigravity failed";

/// Efforts as agy names them, lowest first (the suffix of a model id).
pub const EFFORTS: [&str; 4] = ["low", "medium", "high", "xhigh"];

/// Tools a Glide session may call besides Glide's own MCP tools: web search, and reading Glide's
/// MCP resources. `manage_task` lists and stops background tasks the agent started; with no
/// command tool it has none, so it can do nothing.
pub const ALLOWED: [&str; 5] = ["search_web", "read_url_content", "list_resources", "read_resource", "manage_task"];

/// The commands agy announces for Glide's agent (its default agent has these and a dozen more).
const LOCKED_DOWN_COMMANDS: [&str; 3] = ["plan", "learn", "usage"];

/// The model Glide asks for when nobody picked one, and when the picked one isn't to be had.
pub const DEFAULT_MODEL: &str = "gemini-helium";

pub const STOPPED: &str = "Antigravity stopped responding. Try again.";

pub const NOT_LOCKED_DOWN: &str = "Antigravity didn't load Glide's locked-down agent, so Glide stopped it rather than run agy's own (this agy version may not work with Glide yet).";

pub struct Machine {
    cwd: String,
    /// The model Glide asks for, without effort (`gemini-helium`), or a full id.
    model: String,
    effort: String,
    /// Glide's MCP tools, by agy's name for each (`mcp_<server>_<tool>`), with Glide's.
    tools: HashMap<String, String>,
    next_id: u64,
    new_id: Option<u64>,
    model_id: Option<u64>,
    session_id: Option<String>,
    /// The model in use: what `session/set_model` picked (or agy's own choice).
    chosen: String,
    /// `chosen` is in use.
    model_set: bool,
    /// agy announced the locked-down agent's commands.
    locked_down: bool,
    ready: bool,
    /// Every `session/prompt` agy hasn't answered yet.
    in_flight: BTreeSet<u64>,
    /// The newest prompt's answer so far (an older one's says nothing: the turn went on).
    answer: Option<(u64, Value)>,
    /// When the turn began.
    began: Instant,
    watch: Watch,
    /// Content blocks of messages waiting for the session to be ready or a cancelled turn to end.
    queue: Vec<Value>,
    /// The assistant text since the last tool call.
    text: String,
    /// The turn's last complete text, for [`AgentEvent::TurnEnd`].
    last_text: String,
    /// The models agy offered, as (id, name), and who else wants to know (the Model sheet).
    offered: Vec<(String, String)>,
    on_offered: fn(&[(String, String)]),
}

impl Machine {
    /// A machine for a session in `cwd`, and the `initialize` request that starts it. `tools` are
    /// Glide's MCP tools (see [`glide_tools`]); `on_offered` hears which models agy has.
    pub fn new(cwd: &str, model: &str, effort: &str, tools: HashMap<String, String>, on_offered: fn(&[(String, String)])) -> (Self, Value) {
        let m = Self {
            cwd: cwd.into(),
            model: model.into(),
            effort: effort.into(),
            tools,
            next_id: 2,
            new_id: None,
            model_id: None,
            session_id: None,
            chosen: String::new(),
            model_set: false,
            locked_down: false,
            ready: false,
            in_flight: BTreeSet::new(),
            answer: None,
            began: Instant::now(),
            watch: Watch::new(Limits::standard()),
            queue: Vec::new(),
            text: String::new(),
            last_text: String::new(),
            offered: Vec::new(),
            on_offered,
        };
        (m, crate::acp::initialize(1))
    }

    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Ready once the model is set and agy has shown it runs Glide's agent: tell Glide, and send
    /// what waited.
    fn ready_if_safe(&mut self, now: Instant) -> Step {
        if self.ready || !self.model_set || !self.locked_down {
            return Step::default();
        }
        self.ready = true;
        self.watch.idle();
        let mut step = self.flush(now);
        step.events.insert(0, AgentEvent::Ready { session_id: self.session_id.clone().unwrap_or_default(), model: self.chosen.clone() });
        step
    }

    /// Send the waiting messages as a prompt: a new turn, or (one running) into it.
    fn flush(&mut self, now: Instant) -> Step {
        let mut step = Step::default();
        let Some(sid) = self.session_id.clone().filter(|_| self.ready) else { return step };
        if self.queue.is_empty() || self.watch.is_cancelling() {
            return step;
        }
        let id = self.id();
        if self.in_flight.is_empty() {
            self.text.clear();
            self.last_text.clear();
            self.answer = None;
            self.began = now;
        }
        self.in_flight.insert(id);
        self.watch.working(now);
        step.out.push(request(id, "session/prompt", json!({ "sessionId": sid, "prompt": std::mem::take(&mut self.queue) })));
        step
    }

    fn cancel(&mut self, now: Instant, stalled: bool) -> Step {
        self.watch.cancelling(now, stalled);
        Step { out: vec![notification("session/cancel", json!({ "sessionId": self.session_id }))], ..Step::default() }
    }

    /// Switch to `model` at Glide's effort, or to Glide's default if it isn't offered; a session
    /// never runs on a model nobody chose. `why` the one asked for first can't be had.
    fn set_model(&mut self, model: &str, why: Option<String>, now: Instant) -> Step {
        let ids: Vec<&str> = self.offered.iter().map(|(i, _)| i.as_str()).collect();
        let Some(id) = pick(&ids, model, &self.effort).map(String::from) else {
            let why = why.unwrap_or_else(|| format!("your account doesn't offer {model}"));
            if model == DEFAULT_MODEL {
                return Step::fatal(&format!("Antigravity can't use the model Glide asked for: {why}. Pick another model in Glide's settings."));
            }
            return self.set_model(DEFAULT_MODEL, Some(why), now);
        };
        let mut step = if id == self.chosen {
            self.model_set = true;
            self.ready_if_safe(now)
        } else {
            let set = self.id();
            self.model_id = Some(set);
            Step { out: vec![request(set, "session/set_model", json!({ "sessionId": self.session_id, "modelId": id }))], ..Step::default() }
        };
        if let Some(why) = why {
            step.events.insert(0, AgentEvent::Notice(format!("Using {id} instead of {}: {why}.", self.model)));
        }
        self.chosen = id;
        step
    }

    /// A prompt was answered: the turn is over when none is left.
    fn answered(&mut self, id: u64, msg: &Value, now: Instant) -> Step {
        self.in_flight.remove(&id);
        if self.answer.as_ref().is_none_or(|(newest, _)| *newest < id) {
            self.answer = Some((id, msg.clone()));
        }
        if !self.in_flight.is_empty() {
            return Step::default();
        }
        let answer = self.answer.take().map(|(_, a)| a).unwrap_or_default();
        let duration_ms = now.saturating_duration_since(self.began).as_millis() as u64;
        let finished = answer["result"]["stopReason"] == "end_turn";
        let (cancelled, stalled) = (self.watch.is_cancelling(), self.watch.is_stalled());
        let mut events = self.end_text().into_iter().collect::<Vec<_>>();
        let text = std::mem::take(&mut self.last_text);
        if stalled && !finished {
            events.push(AgentEvent::Error(STOPPED.into()));
            events.push(AgentEvent::TurnEnd { ok: false, interrupted: false, text: String::new(), duration_ms });
        } else if cancelled && !finished {
            // However agy words the end of a turn the user stopped.
            events.push(AgentEvent::TurnEnd { ok: false, interrupted: true, text, duration_ms });
        } else {
            events.extend(turn_end(&answer, text, duration_ms));
        }
        self.watch.idle();
        let mut step = self.flush(now);
        events.append(&mut step.events);
        step.events = events;
        step
    }

    fn not_allowed(name: &str) -> Step {
        Step::fatal(&format!("Antigravity tried a tool Glide doesn't allow ({name}), so Glide stopped it."))
    }

    fn on_update(&mut self, u: &Value, now: Instant) -> Step {
        match u["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" if u["content"]["type"] == "text" => {
                let t = str_of(&u["content"]["text"]);
                self.text.push_str(&t);
                Step { events: vec![AgentEvent::TextDelta(t)], ..Step::default() }
            }
            "tool_call" => {
                let name = str_of(&u["name"]);
                if !self.allowed(&name) {
                    return Self::not_allowed(&name);
                }
                self.watch.tool(u);
                let mut events: Vec<AgentEvent> = self.end_text().into_iter().collect();
                let name = self.tools.get(&name).cloned().unwrap_or(name);
                events.push(AgentEvent::ToolUse { id: str_of(&u["toolCallId"]), name, input: tool_input(u) });
                Step { events, ..Step::default() }
            }
            "tool_call_update" => {
                // The name repeats the call's; one that doesn't is a tool never announced.
                if let Some(name) = u["name"].as_str().filter(|n| !self.allowed(n)) {
                    return Self::not_allowed(name);
                }
                self.watch.tool(u);
                Step::default()
            }
            "available_commands_update" => {
                let names: Vec<&str> = u["availableCommands"].as_array().into_iter().flatten().map(|c| c["name"].as_str().unwrap_or_default()).collect();
                if names.iter().any(|n| !LOCKED_DOWN_COMMANDS.contains(n)) {
                    return Step::fatal(NOT_LOCKED_DOWN);
                }
                // None at all proves nothing: keep waiting.
                self.locked_down |= !names.is_empty();
                self.ready_if_safe(now)
            }
            _ => Step::default(),
        }
    }

    /// Whether a tool may run in a Glide session: Glide's MCP tools, each by its exact name, and
    /// the few of agy's in [`ALLOWED`].
    fn allowed(&self, name: &str) -> bool {
        ALLOWED.contains(&name) || self.tools.contains_key(name)
    }

    /// The answer to `session/request_permission`: allow once for Glide's tools and web search,
    /// refuse the rest. Nobody is there to ask: Glide's user never sees these prompts.
    fn permission(&self, params: &Value) -> Value {
        let name = params["toolCall"]["name"].as_str().unwrap_or_default();
        let ok = self.tools.contains_key(name) || super::config::BUILTIN_TOOLS.contains(&name);
        let options = params["options"].as_array().map(Vec::as_slice).unwrap_or_default();
        let pick = |kind: &str| options.iter().find(|o| o["kind"] == kind).and_then(|o| o["optionId"].as_str());
        match if ok { pick("allow_once") } else { pick("reject_once") } {
            Some(option) => json!({ "outcome": { "outcome": "selected", "optionId": option } }),
            None => json!({ "outcome": { "outcome": "cancelled" } }),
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

impl Protocol for Machine {
    /// A user message (its content blocks): out now once the session is ready, mid-turn too, but
    /// not while a cancelled turn ends.
    fn send(&mut self, blocks: Vec<Value>) -> Step {
        self.queue.extend(blocks);
        self.flush(Instant::now())
    }

    /// End the running turn, keeping the conversation. Messages not yet delivered are dropped:
    /// the user asked to stop.
    fn interrupt(&mut self) -> Step {
        let dropped = !std::mem::take(&mut self.queue).is_empty();
        if !self.in_flight.is_empty() {
            // The prompts' answers (stopReason "cancelled") end the turn.
            return self.cancel(Instant::now(), false);
        }
        // Nothing ran yet: what was waiting was the turn.
        let events = if dropped { vec![AgentEvent::TurnEnd { ok: false, interrupted: true, text: String::new(), duration_ms: 0 }] } else { Vec::new() };
        Step { events, ..Step::default() }
    }

    fn tick(&mut self, now: Instant) -> Step {
        match self.watch.overdue(now) {
            None => Step::default(),
            // Everything but the agent's commands: nothing says the agent is Glide's.
            Some(Overdue::Start) if self.model_set && !self.locked_down => Step::fatal(NOT_LOCKED_DOWN),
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
                let duration_ms = now.saturating_duration_since(self.began).as_millis() as u64;
                events.push(AgentEvent::TurnEnd { ok: false, interrupted: stopped_by_user, text: String::new(), duration_ms });
                self.in_flight.clear();
                self.queue.clear();
                self.watch.idle();
                Step { events, fatal: true, ..Step::default() }
            }
        }
    }

    fn on_message(&mut self, msg: &Value, now: Instant) -> Step {
        self.watch.heard(now);
        let id = msg.get("id").and_then(Value::as_u64);
        match (msg["method"].as_str(), id) {
            (Some("session/update"), None) => self.on_update(&msg["params"]["update"], now),
            (Some("session/request_permission"), _) if msg.get("id").is_some() => {
                let answer = self.permission(&msg["params"]);
                Step { out: vec![response(&msg["id"], answer)], ..Step::default() }
            }
            // Anything else the agent asks of the client (files, terminals): Glide offers none.
            (Some(_), _) if msg.get("id").is_some() => Step { out: vec![not_offered(&msg["id"])], ..Step::default() },
            (Some(_), _) => Step::default(),
            (None, Some(1)) => {
                if let Some(e) = error_message(msg, FAILED) {
                    return Step::fatal(&e);
                }
                let new_id = self.id();
                self.new_id = Some(new_id);
                Step { out: vec![request(new_id, "session/new", json!({ "cwd": self.cwd, "mcpServers": [] }))], ..Step::default() }
            }
            (None, Some(id)) if Some(id) == self.new_id => {
                if let Some(e) = error_message(msg, FAILED) {
                    return Step::fatal(&e);
                }
                let r = &msg["result"];
                self.session_id = Some(str_of(&r["sessionId"]));
                self.offered = r["models"]["availableModels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| Some((m["modelId"].as_str()?.to_string(), m["name"].as_str().unwrap_or_default().to_string())))
                    .collect();
                (self.on_offered)(&self.offered);
                self.chosen = str_of(&r["models"]["currentModelId"]);
                let model = self.model.clone();
                self.set_model(&model, None, now)
            }
            (None, Some(id)) if Some(id) == self.model_id => {
                self.model_id = None;
                match error_message(msg, FAILED) {
                    None => {
                        self.model_set = true;
                        self.ready_if_safe(now)
                    }
                    // Glide's own default refused: there's nothing left to fall back on.
                    Some(e) if strip_effort(&self.chosen) == DEFAULT_MODEL => Step::fatal(&format!("Antigravity couldn't switch to {}: {e}", self.chosen)),
                    Some(e) => self.set_model(DEFAULT_MODEL, Some(format!("Antigravity couldn't switch to it ({e})")), now),
                }
            }
            (None, Some(id)) if self.in_flight.contains(&id) => self.answered(id, msg, now),
            _ => Step::default(),
        }
    }
}

/// The model id for `model` at `effort` among those agy offers: `<model>-<effort>`, else the
/// nearest effort it has (lower first), else `model` itself if it's a full id.
pub fn pick<'a>(offered: &[&'a str], model: &str, effort: &str) -> Option<&'a str> {
    let base = strip_effort(model);
    let at = |e: &str| offered.iter().find(|id| **id == format!("{base}-{e}")).copied();
    let want = EFFORTS.iter().position(|e| *e == effort).unwrap_or(0);
    let lower = (0..=want).rev();
    let higher = want + 1..EFFORTS.len();
    lower.chain(higher).find_map(|i| at(EFFORTS[i])).or_else(|| offered.iter().find(|id| **id == model).copied())
}

/// `gemini-helium` from `gemini-helium-low`; anything else as it is.
pub fn strip_effort(id: &str) -> &str {
    EFFORTS.iter().find_map(|e| id.strip_suffix(&format!("-{e}"))).unwrap_or(id)
}

/// The tool's arguments, without the progress line agy adds to every call.
fn tool_input(u: &Value) -> Value {
    let mut input = if u["rawInput"].is_object() { u["rawInput"].clone() } else { u["args"].clone() };
    if let Some(o) = input.as_object_mut() {
        o.remove("toolSummary");
        o.remove("toolAction");
    }
    if input.is_null() {
        json!({})
    } else {
        input
    }
}

/// Glide's MCP tools as agy names them (`mcp_<server>_<tool>`), each with the name Glide, like
/// Claude Code, knows it by (`mcp__<server>__<tool>`).
pub fn glide_tools(server: &str, tools: &[String]) -> HashMap<String, String> {
    tools.iter().map(|t| (format!("mcp_{server}_{t}"), format!("mcp__{server}__{t}"))).collect()
}

fn turn_end(msg: &Value, text: String, duration_ms: u64) -> Vec<AgentEvent> {
    if let Some(e) = error_message(msg, FAILED) {
        return vec![AgentEvent::Error(e), AgentEvent::TurnEnd { ok: false, interrupted: false, text: String::new(), duration_ms }];
    }
    let reason = msg["result"]["stopReason"].as_str().unwrap_or_default();
    let text = match reason {
        "end_turn" | "cancelled" => text,
        "max_tokens" => "The answer ran past the model's length limit.".into(),
        "max_turn_requests" => "Antigravity stopped: it hit its turn limit or went in a loop.".into(),
        "refusal" => "The model declined to go on.".into(),
        other => format!("Antigravity stopped ({other})."),
    };
    vec![AgentEvent::TurnEnd { ok: reason == "end_turn", interrupted: reason == "cancelled", text, duration_ms }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::user_blocks;

    const OFFERED: &str = r#"[{"modelId":"gemini-4-neon-high","name":"Gemini Neon (High)"},{"modelId":"gemini-4-neon-low","name":"Gemini Neon (Low)"},{"modelId":"gemini-helium-low","name":"Gemini Helium (Low)"},{"modelId":"gemini-helium-high","name":"Gemini Helium (High)"},{"modelId":"gemini-4-carbon-low","name":"Gemini Carbon (Low)"},{"modelId":"gemini-4-carbon-high","name":"Gemini Carbon (High)"},{"modelId":"claude-sonnet-5-5-medium","name":"Claude Sonnet 5.5 (Medium)"},{"modelId":"gemini-pro-orchestrator","name":"Orchestrator (Carbon)"}]"#;

    /// `session/new` answered as agy 1.6.1 does (trimmed).
    fn new_result(id: &Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"s-1","models":{"availableModels":serde_json::from_str::<Value>(OFFERED).unwrap(),"currentModelId":"gemini-4-neon-high"},"modes":{"currentModeId":"default"},"configOptions":[]}})
    }

    fn glide() -> HashMap<String, String> {
        glide_tools("glide", &["act".into(), "tell_user".into()])
    }

    fn at(s: u64) -> Instant {
        Instant::now() + std::time::Duration::from_secs(s)
    }

    /// agy announcing Glide's agent (`more`: what else it has).
    fn commands(more: &[&str]) -> Value {
        let names: Vec<Value> = LOCKED_DOWN_COMMANDS.iter().chain(more).map(|n| json!({ "name": n })).collect();
        update(json!({"sessionUpdate":"available_commands_update","availableCommands":names}))
    }

    /// A machine whose `session/new` was answered, and what it did then.
    fn opened(model: &str, effort: &str) -> (Machine, Step) {
        let (mut m, init) = Machine::new("/tmp/w", model, effort, glide(), |_| {});
        assert_eq!(init["method"], "initialize");
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":true}}}}), Instant::now());
        let new = &s.out[0];
        assert_eq!(new["method"], "session/new");
        assert_eq!(new["params"], json!({"cwd":"/tmp/w","mcpServers":[]}));
        let s = m.on_message(&new_result(&new["id"]), Instant::now());
        (m, s)
    }

    /// A machine past `initialize`, `session/new`, `session/set_model` and agy's commands.
    fn ready() -> Machine {
        let (mut m, s) = opened("gemini-helium", "low");
        assert!(s.events.is_empty(), "not ready before the model is set");
        let set = &s.out[0];
        assert_eq!(set["method"], "session/set_model");
        assert_eq!(set["params"], json!({"sessionId":"s-1","modelId":"gemini-helium-low"}));
        assert_eq!(m.on_message(&ok(&set["id"]), Instant::now()), Step::default(), "not ready before agy shows its agent");
        let s = m.on_message(&commands(&[]), Instant::now());
        assert_eq!(s.events, vec![AgentEvent::Ready { session_id: "s-1".into(), model: "gemini-helium-low".into() }]);
        m
    }

    fn ok(id: &Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"result":{}})
    }

    fn stopped(id: &Value, reason: &str) -> Value {
        json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":reason}})
    }

    fn refused(id: &Value, message: &str) -> Value {
        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":message}})
    }

    fn update(u: Value) -> Value {
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":u}})
    }

    #[test]
    fn the_model_and_effort_go_in_as_one_id_falling_back_to_the_nearest_effort() {
        let ids: Vec<&str> = vec!["gemini-4-neon-high", "gemini-4-neon-low", "gemini-4-carbon-low", "gemini-4-carbon-high", "claude-sonnet-5-5-medium", "gemini-pro-orchestrator"];
        assert_eq!(pick(&ids, "gemini-4-neon", "low"), Some("gemini-4-neon-low"));
        // No xhigh for Carbon: the nearest below.
        assert_eq!(pick(&ids, "gemini-4-carbon", "xhigh"), Some("gemini-4-carbon-high"));
        assert_eq!(pick(&ids, "gemini-4-carbon", "medium"), Some("gemini-4-carbon-low"));
        // Nothing at or below: the nearest above.
        assert_eq!(pick(&ids, "claude-sonnet-5-5", "low"), Some("claude-sonnet-5-5-medium"));
        // A full id names its model; Glide's effort still applies.
        assert_eq!(pick(&ids, "gemini-4-neon-high", "low"), Some("gemini-4-neon-low"));
        assert_eq!(pick(&ids, "gemini-pro-orchestrator", "low"), Some("gemini-pro-orchestrator"));
        assert_eq!(pick(&ids, "gemini-9", "low"), None);
        assert_eq!(strip_effort("gemini-helium-xhigh"), "gemini-helium");
        assert_eq!(strip_effort("claude-sonnet-5-5"), "claude-sonnet-5-5");
    }

    #[test]
    fn a_session_already_on_the_model_is_ready_without_switching() {
        let (mut m, s) = opened("gemini-4-neon", "high");
        assert_eq!(s, Step::default());
        let s = m.on_message(&commands(&[]), Instant::now());
        assert_eq!(s.events, vec![AgentEvent::Ready { session_id: "s-1".into(), model: "gemini-4-neon-high".into() }]);
        assert_eq!(m.offered.len(), 8);
    }

    #[test]
    fn a_model_that_isnt_offered_becomes_glides_default_and_says_so() {
        let (_, s) = opened("gemini-9", "high");
        assert_eq!(s.out[0]["params"]["modelId"], "gemini-helium-high", "not agy's own choice (Neon)");
        assert!(matches!(&s.events[..], [AgentEvent::Notice(n)] if n.contains("gemini-9") && n.contains("gemini-helium-high")), "{:?}", s.events);
        assert!(!s.fatal);
    }

    #[test]
    fn a_failed_model_switch_falls_back_to_glides_default_without_an_error_event() {
        let (mut m, s) = opened("gemini-4-carbon", "low");
        m.send(user_blocks("hi", None));
        m.on_message(&commands(&[]), Instant::now());
        let s = m.on_message(&refused(&s.out[0]["id"], "model unavailable"), Instant::now());
        assert_eq!(s.out[0]["params"]["modelId"], "gemini-helium-low");
        assert!(matches!(&s.events[..], [AgentEvent::Notice(n)] if n.contains("model unavailable")), "an Error would end a background task: {:?}", s.events);
        let s = m.on_message(&ok(&s.out[0]["id"]), Instant::now());
        assert!(matches!(&s.events[0], AgentEvent::Ready { model, .. } if model == "gemini-helium-low"));
        assert_eq!(s.out[0]["method"], "session/prompt");
    }

    #[test]
    fn without_glides_default_either_the_session_ends_with_an_error() {
        // The default refused.
        let (mut m, s) = opened("gemini-helium", "low");
        m.send(user_blocks("hi", None));
        m.on_message(&commands(&[]), Instant::now());
        let s = m.on_message(&refused(&s.out[0]["id"], "model unavailable"), Instant::now());
        assert!(s.fatal && s.out.is_empty());
        assert!(matches!(&s.events[..], [AgentEvent::Error(e)] if e.contains("model unavailable")));
        // Neither offered.
        let (mut m, _) = Machine::new("/tmp/w", "gemini-9", "low", glide(), |_| {});
        let new = m.on_message(&ok(&json!(1)), Instant::now()).out.remove(0);
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":new["id"],"result":{"sessionId":"s-1","models":{"availableModels":[{"modelId":"gemini-4-neon-high","name":"N"}],"currentModelId":"gemini-4-neon-high"}}}), Instant::now());
        assert!(s.fatal && s.out.is_empty());
        assert!(matches!(&s.events[..], [AgentEvent::Error(e)] if e.contains("gemini-9")));
    }

    #[test]
    fn signed_out_is_a_fatal_error_glide_can_show() {
        let (mut m, _) = Machine::new("/tmp/w", "gemini-helium", "low", HashMap::new(), |_| {});
        let new_id = m.on_message(&json!({"jsonrpc":"2.0","id":1,"result":{}}), Instant::now()).out[0]["id"].clone();
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":new_id,"error":{"code":-32000,"message":"Authentication required"}}), Instant::now());
        assert!(s.fatal);
        assert_eq!(s.events, vec![AgentEvent::Error("Authentication required".into())]);
    }

    #[test]
    fn messages_sent_before_ready_go_out_once_the_model_is_set() {
        let (mut m, _) = Machine::new("/tmp/w", "gemini-helium", "low", HashMap::new(), |_| {});
        assert!(m.send(user_blocks("open Safari", None)).out.is_empty());
        let new_id = m.on_message(&json!({"jsonrpc":"2.0","id":1,"result":{}}), Instant::now()).out[0]["id"].clone();
        let s = m.on_message(&new_result(&new_id), Instant::now());
        assert_eq!(s.out.len(), 1, "set_model first, the prompt after");
        assert!(m.on_message(&ok(&s.out[0]["id"]), Instant::now()).out.is_empty(), "agy hasn't shown its agent yet");
        let s = m.on_message(&commands(&[]), Instant::now());
        assert_eq!(s.out[0]["method"], "session/prompt");
        assert_eq!(s.out[0]["params"]["prompt"][0]["text"], "open Safari");
    }

    #[test]
    fn a_turn_streams_text_reports_tool_calls_and_ends_with_its_last_words() {
        let mut m = ready();
        let p = m.send(user_blocks("open Safari", None)).out.remove(0);
        let t0 = Instant::now();
        let mut ev = Vec::new();
        for u in [
            json!({"sessionUpdate":"available_commands_update","availableCommands":[{"name":"plan"},{"name":"learn"},{"name":"usage"}]}),
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking"}}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Opening "}}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Safari "}}),
            json!({"sessionUpdate":"tool_call","toolCallId":"call_1","name":"mcp_glide_act","args":{"toolSummary":"Open Safari","actions":[{"type":"open","app":"Safari"}]},"status":"in_progress","kind":"other","title":"Run mcp_glide_act","rawInput":{"toolSummary":"Open Safari","actions":[{"type":"open","app":"Safari"}]}}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"call_1","name":"mcp_glide_act","status":"completed","rawOutput":"ok"}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Done."}}),
            json!({"sessionUpdate":"usage_update","used":10,"size":100}),
        ] {
            ev.extend(m.on_message(&update(u), t0).events);
        }
        ev.extend(m.on_message(&json!({"jsonrpc":"2.0","id":p["id"],"result":{"stopReason":"end_turn"}}), t0).events);
        assert!(matches!(ev.pop(), Some(AgentEvent::TurnEnd { ok: true, interrupted: false, text, .. }) if text == "Done."));
        assert_eq!(ev, vec![
            AgentEvent::TextDelta("Opening ".into()),
            AgentEvent::TextDelta("Safari ".into()),
            AgentEvent::Text("Opening Safari".into()),
            AgentEvent::ToolUse { id: "call_1".into(), name: "mcp__glide__act".into(), input: json!({"actions":[{"type":"open","app":"Safari"}]}) },
            AgentEvent::TextDelta("Done.".into()),
            AgentEvent::Text("Done.".into()),
        ]);
    }

    #[test]
    fn a_message_mid_turn_joins_it_and_only_the_newest_prompt_ends_the_turn() {
        let mut m = ready();
        let t0 = Instant::now();
        let first = m.send(user_blocks("search Lyon", None)).out.remove(0);
        m.on_message(&update(json!({"sessionUpdate":"tool_call","toolCallId":"c1","name":"search_web","rawInput":{"query":"Lyon"}})), t0);
        let second = m.send(user_blocks("and end with BANANA", Some("AAAA"))).out.remove(0);
        assert_eq!(second["method"], "session/prompt");
        assert_ne!(second["id"], first["id"]);
        assert_eq!(second["params"]["prompt"][1]["type"], "image");
        // agy answers the first at once: not the end of Glide's turn.
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":first["id"],"result":{"stopReason":"end_turn"}}), t0);
        assert_eq!(s, Step::default());
        m.on_message(&update(json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Lyon: 519k. BANANA"}})), t0);
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":second["id"],"result":{"stopReason":"end_turn"}}), t0);
        assert_eq!(s.events[0], AgentEvent::Text("Lyon: 519k. BANANA".into()));
        assert!(matches!(&s.events[1], AgentEvent::TurnEnd { ok: true, text, .. } if text == "Lyon: 519k. BANANA"));
        // The next message starts a new turn.
        assert_eq!(m.send(user_blocks("next", None)).out[0]["method"], "session/prompt");
    }

    #[test]
    fn interrupt_cancels_the_turn_and_drops_waiting_messages() {
        let mut m = ready();
        let p = m.send(user_blocks("open Safari", None)).out.remove(0);
        let s = m.interrupt();
        assert_eq!(s.out, vec![json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s-1"}})]);
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":p["id"],"result":{"stopReason":"cancelled"}}), Instant::now());
        assert!(matches!(&s.events[0], AgentEvent::TurnEnd { ok: false, interrupted: true, .. }));
        assert_eq!(m.send(user_blocks("continue", None)).out[0]["method"], "session/prompt");
        assert_eq!(ready().interrupt(), Step::default());
        // Before the session is ready, the waiting message was the turn.
        let (mut early, _) = Machine::new("/tmp/w", "gemini-helium", "low", HashMap::new(), |_| {});
        early.send(user_blocks("hi", None));
        assert!(matches!(&early.interrupt().events[0], AgentEvent::TurnEnd { interrupted: true, .. }));
    }

    #[test]
    fn a_failed_prompt_reports_the_error_and_ends_the_turn() {
        let mut m = ready();
        let p = m.send(user_blocks("hi", None)).out.remove(0);
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":p["id"],"error":{"code":429,"message":"Resource exhausted"}}), Instant::now());
        assert_eq!(s.events[0], AgentEvent::Error("Resource exhausted".into()));
        assert!(matches!(&s.events[1], AgentEvent::TurnEnd { ok: false, .. }));
    }

    #[test]
    fn nothing_is_sent_to_an_agent_that_isnt_glides() {
        for (more, why) in [(&["goal", "browser"][..], "the default agent"), (&["something-new"], "an unknown one"), (&[""], "a nameless one")] {
            let (mut m, s) = opened("gemini-helium", "low");
            m.send(user_blocks("hi", None));
            assert!(m.on_message(&ok(&s.out[0]["id"]), Instant::now()).out.is_empty());
            let s = m.on_message(&commands(more), Instant::now());
            assert_eq!(s, Step::fatal(NOT_LOCKED_DOWN), "{why}");
        }
        // Changed under a running session.
        let mut m = ready();
        m.send(user_blocks("hi", None));
        assert_eq!(m.on_message(&commands(&["schedule"]), Instant::now()), Step::fatal(NOT_LOCKED_DOWN));
        assert!(!ready().on_message(&commands(&[]), Instant::now()).fatal, "announced again: fine");
    }

    #[test]
    fn an_agent_that_never_shows_itself_ends_the_session_at_the_start_deadline() {
        let (mut m, s) = opened("gemini-helium", "low");
        m.send(user_blocks("hi", None));
        m.on_message(&ok(&s.out[0]["id"]), Instant::now());
        // No commands at all says nothing about the agent.
        assert_eq!(m.on_message(&update(json!({"sessionUpdate":"available_commands_update","availableCommands":[]})), Instant::now()), Step::default());
        assert_eq!(m.tick(at(5)), Step::default());
        assert_eq!(m.tick(at(60)), Step::fatal(NOT_LOCKED_DOWN), "and the prompt never went out");
        // Stuck earlier: it just doesn't answer.
        let (mut m, _) = Machine::new("/tmp/w", "gemini-helium", "low", glide(), |_| {});
        assert_eq!(m.tick(at(60)), Step::fatal(STOPPED));
    }

    #[test]
    fn tools_outside_the_list_stop_the_session() {
        for name in ["run_command", "read_file", "write_file", "edit_file", "invoke_subagent", "define_subagent", "browser_subagent", "call_mcp_tool", "run_workflow", "swarm", "mcp_github_create_issue", "mcp_glide_", "mcp_glide_x_ping", "mcp_glide_act_now", ""] {
            for kind in ["tool_call", "tool_call_update"] {
                let mut m = ready();
                m.send(user_blocks("hi", None));
                let s = m.on_message(&update(json!({"sessionUpdate":kind,"toolCallId":"c","name":name,"rawInput":{"Path":"/etc/hosts"}})), Instant::now());
                assert!(s.fatal, "{kind} {name}");
                assert!(!s.events.iter().any(|e| matches!(e, AgentEvent::ToolUse { .. })), "{name}");
            }
        }
        for name in ["search_web", "mcp_glide_tell_user", "list_resources", "manage_task"] {
            let mut m = ready();
            m.send(user_blocks("hi", None));
            assert!(!m.on_message(&update(json!({"sessionUpdate":"tool_call","toolCallId":"c","name":name})), Instant::now()).fatal, "{name}");
            assert!(!m.on_message(&update(json!({"sessionUpdate":"tool_call_update","toolCallId":"c","name":name,"status":"completed"})), Instant::now()).fatal, "{name}");
            assert!(!m.on_message(&update(json!({"sessionUpdate":"tool_call_update","toolCallId":"c","status":"completed"})), Instant::now()).fatal, "an update needn't repeat the name");
        }
        // Without Glide's server, its tools aren't Glide's.
        assert!(!Machine::new("/tmp/w", "m", "low", HashMap::new(), |_| {}).0.allowed("mcp_glide_act"));
    }

    #[test]
    fn a_message_right_after_stop_waits_for_the_cancelled_turn_to_end() {
        let mut m = ready();
        let p = m.send(user_blocks("write an essay", None)).out.remove(0);
        assert_eq!(m.interrupt().out[0]["method"], "session/cancel");
        // agy would refuse it now, or cancel it with the rest.
        assert_eq!(m.send(user_blocks("no, open Safari", None)), Step::default());
        assert_eq!(m.send(user_blocks("and Mail", None)), Step::default());
        let s = m.on_message(&stopped(&p["id"], "cancelled"), Instant::now());
        assert!(matches!(&s.events[..], [AgentEvent::TurnEnd { interrupted: true, .. }]), "{:?}", s.events);
        assert_eq!(s.out[0]["method"], "session/prompt");
        let said: Vec<&str> = s.out[0]["params"]["prompt"].as_array().unwrap().iter().filter_map(|b| b["text"].as_str()).collect();
        assert_eq!(said, vec!["no, open Safari", "and Mail"]);
        let s = m.on_message(&stopped(&s.out[0]["id"], "end_turn"), Instant::now());
        assert!(matches!(&s.events[..], [AgentEvent::TurnEnd { ok: true, .. }]));
    }

    #[test]
    fn a_turn_ends_only_when_no_prompt_is_left_and_stop_reaches_the_older_one() {
        let mut m = ready();
        let first = m.send(user_blocks("open Safari", None)).out.remove(0);
        let second = m.send(user_blocks("and Mail", None)).out.remove(0);
        // The newest fails; the older one still works (and calls tools).
        assert_eq!(m.on_message(&refused(&second["id"], "overloaded"), Instant::now()), Step::default());
        let s = m.on_message(&update(json!({"sessionUpdate":"tool_call","toolCallId":"c","name":"mcp_glide_act"})), Instant::now());
        assert!(matches!(&s.events[..], [AgentEvent::ToolUse { .. }]));
        assert_eq!(m.interrupt().out[0]["method"], "session/cancel", "the older prompt can still be stopped");
        let s = m.on_message(&stopped(&first["id"], "cancelled"), Instant::now());
        assert!(matches!(&s.events[..], [AgentEvent::TurnEnd { interrupted: true, .. }]), "{:?}", s.events);
        // Not stopped: the message that failed is reported once the older prompt is done.
        let first = m.send(user_blocks("open Safari", None)).out.remove(0);
        let second = m.send(user_blocks("and Mail", None)).out.remove(0);
        m.on_message(&refused(&second["id"], "overloaded"), Instant::now());
        let s = m.on_message(&stopped(&first["id"], "end_turn"), Instant::now());
        assert!(matches!(&s.events[..], [AgentEvent::Error(e), AgentEvent::TurnEnd { ok: false, .. }] if e == "overloaded"), "{:?}", s.events);
        assert_eq!(m.interrupt(), Step::default(), "nothing runs any more");
    }

    #[test]
    fn a_turn_gone_silent_is_cancelled_and_ends_with_an_error() {
        let mut m = ready();
        let p = m.send(user_blocks("hi", None)).out.remove(0);
        assert_eq!(m.tick(at(120)), Step::default(), "two minutes of silence can be a big tool call");
        // A tool may take as long as it takes.
        m.on_message(&update(json!({"sessionUpdate":"tool_call","toolCallId":"c","name":"mcp_glide_act","status":"in_progress"})), Instant::now());
        assert_eq!(m.tick(at(9999)), Step::default());
        m.on_message(&update(json!({"sessionUpdate":"tool_call_update","toolCallId":"c","name":"mcp_glide_act","status":"completed"})), Instant::now());
        let s = m.tick(at(400));
        assert_eq!(s.out[0]["method"], "session/cancel");
        assert!(!s.fatal && s.events.is_empty());
        m.send(user_blocks("hello?", None));
        let s = m.on_message(&stopped(&p["id"], "cancelled"), at(401));
        assert!(matches!(&s.events[..], [AgentEvent::Error(e), AgentEvent::TurnEnd { ok: false, interrupted: false, .. }] if e == STOPPED), "{:?}", s.events);
        assert_eq!(s.out[0]["method"], "session/prompt", "the conversation, and what was said meanwhile, go on");
    }

    #[test]
    fn a_cancel_nobody_answers_ends_the_session() {
        // The user's stop: the turn ends as they asked, no error.
        let mut m = ready();
        m.send(user_blocks("hi", None));
        m.interrupt();
        assert_eq!(m.tick(at(3)), Step::default());
        let s = m.tick(at(8));
        assert!(s.fatal);
        assert!(matches!(&s.events[..], [AgentEvent::TurnEnd { interrupted: true, .. }]), "{:?}", s.events);
        // They said something since, which is lost with the session: say so.
        let mut m = ready();
        m.send(user_blocks("hi", None));
        m.interrupt();
        m.send(user_blocks("open Safari", None));
        let s = m.tick(at(8));
        assert!(s.fatal && s.out.is_empty());
        assert!(matches!(&s.events[..], [AgentEvent::Error(e), AgentEvent::TurnEnd { ok: false, interrupted: false, .. }] if e == STOPPED), "{:?}", s.events);
        // Glide's own cancel of a silent turn.
        let mut m = ready();
        m.send(user_blocks("hi", None));
        m.tick(at(400));
        let s = m.tick(at(410));
        assert!(s.fatal);
        assert!(matches!(&s.events[..], [AgentEvent::Error(e), AgentEvent::TurnEnd { ok: false, .. }] if e == STOPPED));
    }

    #[test]
    fn permissions_allow_glide_and_web_search_and_refuse_everything_else() {
        let mut m = ready();
        let options = json!([{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"deny","name":"Deny","kind":"reject_once"}]);
        let ask = |id: &str, name: &str| json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{"sessionId":"s-1","options":options,"toolCall":{"toolCallId":"c","name":name,"rawInput":{}}}});
        let s = m.on_message(&ask("1", "mcp_glide_act"), Instant::now());
        assert_eq!(s.out, vec![json!({"jsonrpc":"2.0","id":"1","result":{"outcome":{"outcome":"selected","optionId":"allow"}}})]);
        assert_eq!(m.on_message(&ask("2", "search_web"), Instant::now()).out[0]["result"]["outcome"]["optionId"], "allow");
        for name in ["run_command", "read_file", "write_file", "call_mcp_tool", "mcp_github_x", "mcp_glide_x_ping", "manage_task", "browser_subagent"] {
            assert_eq!(m.on_message(&ask("3", name), Instant::now()).out[0]["result"]["outcome"]["optionId"], "deny", "{name}");
        }
        let s = m.on_message(&json!({"jsonrpc":"2.0","id":9,"method":"session/request_permission","params":{"toolCall":{"name":"run_command"},"options":[]}}), Instant::now());
        assert_eq!(s.out[0]["result"]["outcome"]["outcome"], "cancelled");
    }

    #[test]
    fn client_methods_glide_doesnt_offer_are_refused() {
        let mut m = ready();
        for method in ["fs/read_text_file", "terminal/create"] {
            let s = m.on_message(&json!({"jsonrpc":"2.0","id":5,"method":method,"params":{"path":"/etc/passwd"}}), Instant::now());
            assert_eq!(s.out[0]["error"]["code"], -32601);
        }
    }
}
