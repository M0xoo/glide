//! The agent loop Glide runs itself for API models: stream an answer, run the tools it calls
//! (Glide's MCP tools, web search and fetch), send the results back, until it answers in text.
//! One thread per session; the caller is never blocked.

use super::chat::{self, Answer, Ask, Wire};
use super::curl::{self, ChildSlot, Failure};
use super::http::{self, CancelSlot};
use super::mcp::{Mcp, Output};
use super::web;
use crate::{AgentEvent, Session, SessionSpec, Started};
use serde_json::{Map, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Model calls in one turn before Glide gives up on it (a model stuck calling tools).
const MAX_STEPS: usize = 150;
/// The same call (tool and arguments) with the same result this many times in a turn: the
/// model is told it isn't working. A scroll, a key in a game or a fresh look at a screen that
/// changed has another result each time and doesn't count. Measured with qwen3-vl:8b on the
/// TextEdit sim: it pressed cmd+space, typed and pressed Return ten times over two minutes, and
/// never said a word.
const REPEATS_NUDGE: usize = 3;
/// …and this many: the turn ends, saying so. Well past the nudge, so a model that checks on
/// something slow (a download, a page that loads) isn't cut off.
const REPEATS_STOP: usize = 8;
const REPEATS_HINT: &str = "(Glide: you've made this same call several times and nothing changed. Do something different, or tell the user what's stopping you with tell_user.)";
/// Tries for a request the server turned away for now (rate limit, overload).
const RETRIES: u32 = 2;
/// In an error: the model wrote a tool call the server couldn't parse (small local models).
pub const BAD_TOOL_CALL: &str = "wrote a tool call that isn't valid JSON";
const BAD_TOOL_CALL_HINT: &str = "(Glide: your last tool call couldn't be read: its arguments weren't valid JSON. Make the call again with valid JSON arguments.)";
/// Times a model that wrote a tool call as text is asked to make it.
const WRITTEN_CALL_TRIES: usize = 2;
const WRITTEN_CALL_HINT: &str = "(Glide: you wrote a tool call as text, so nothing ran. Make it as a real tool call.)";
/// In an error: the conversation no longer fits the model's context.
const CONTEXT_FULL: &str = "too long for the model";
/// In an error: the stream stopped without saying it was finished.
const CUT_OFF: &str = "the answer was cut off";
/// Long tool results kept whole: once more than `.1`, only the last `.0` stay whole.
const TOOL_RESULTS: (usize, usize) = (10, 30);

/// How to reach one provider's model.
pub struct Endpoint {
    pub label: &'static str,
    /// The full chat URL.
    pub url: String,
    pub wire: Wire,
    pub headers: Vec<(String, String)>,
    /// Fields merged into every request body (reasoning effort, context size).
    pub extra: Map<String, Value>,
    /// Pictures kept in the conversation: once more than `.1`, only the last `.0` stay.
    pub images: (usize, usize),
    /// A failed request, in words for the user, and whether to try it again.
    pub explain: fn(&Failure, &str) -> (String, bool),
    /// Ollama: at start, load the model and read the system prompt and tools into its cache
    /// (a fire-and-forget request here), so the first ask only reads the user's message.
    pub warm: Option<String>,
}

enum Item {
    Message(Value),
    Interrupt,
}

struct Shared {
    queue: Mutex<VecDeque<Item>>,
    wake: Condvar,
    curl: ChildSlot,
    mcp: CancelSlot,
    alive: AtomicBool,
}

impl Shared {
    /// Whatever is running should stop: the session was killed or the turn interrupted.
    fn should_stop(&self) -> bool {
        !self.alive.load(Ordering::Acquire) || self.interrupt_pending()
    }

    /// Wait `d`, unless an interrupt or kill comes first (then `false`).
    fn pause(&self, d: Duration) -> bool {
        let end = Instant::now() + d;
        let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if !self.alive.load(Ordering::Acquire) || q.iter().any(|i| matches!(i, Item::Interrupt)) {
                return false;
            }
            let Some(left) = end.checked_duration_since(Instant::now()).filter(|l| !l.is_zero()) else { return true };
            q = self.wake.wait_timeout(q, left).unwrap_or_else(|p| p.into_inner()).0;
        }
    }

    fn interrupt_pending(&self) -> bool {
        self.queue.lock().unwrap_or_else(|p| p.into_inner()).iter().any(|i| matches!(i, Item::Interrupt))
    }

    fn message_pending(&self) -> bool {
        self.queue.lock().unwrap_or_else(|p| p.into_inner()).iter().any(|i| matches!(i, Item::Message(_)))
    }

    /// Messages up to the next interrupt (which is used up), and whether there was one.
    fn take(&self) -> (Vec<Value>, bool) {
        let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::new();
        while let Some(item) = q.pop_front() {
            match item {
                Item::Message(m) => out.push(m),
                Item::Interrupt => return (out, true),
            }
        }
        (out, false)
    }

    /// Wait until there's a message (an interrupt with no turn running means nothing).
    fn wait_for_message(&self) -> bool {
        let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            while matches!(q.front(), Some(Item::Interrupt)) {
                q.pop_front();
            }
            if !self.alive.load(Ordering::Acquire) {
                return false;
            }
            if !q.is_empty() {
                return true;
            }
            q = self.wake.wait(q).unwrap_or_else(|p| p.into_inner());
        }
    }

    fn push(&self, item: Item) {
        self.queue.lock().unwrap_or_else(|p| p.into_inner()).push_back(item);
        self.wake.notify_all();
    }

    fn stop_io(&self) {
        curl::stop(&self.curl);
        http::cancel(&self.mcp);
    }
}

pub struct ApiSession {
    shared: Arc<Shared>,
}

impl Session for ApiSession {
    fn send(&self, text: &str) {
        self.shared.push(Item::Message(chat::user(text, None)));
    }

    fn send_with_image(&self, text: &str, jpeg_base64: &str) {
        self.shared.push(Item::Message(chat::user(text, Some(jpeg_base64))));
    }

    fn interrupt(&self) {
        self.shared.push(Item::Interrupt);
        self.shared.stop_io();
    }

    fn kill(&self) {
        self.shared.alive.store(false, Ordering::Release);
        self.shared.wake.notify_all();
        self.shared.stop_io();
    }

    fn is_alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }
}

impl Drop for ApiSession {
    fn drop(&mut self) {
        self.kill();
    }
}

pub fn start(ep: Endpoint, spec: SessionSpec) -> Result<Started, String> {
    let mcp = spec.mcp.as_ref().map(Mcp::new);
    let shared = Arc::new(Shared {
        queue: Mutex::new(VecDeque::new()),
        wake: Condvar::new(),
        curl: ChildSlot::default(),
        mcp: mcp.as_ref().map(|m| m.cancel.clone()).unwrap_or_default(),
        alive: AtomicBool::new(true),
    });
    let (tx, rx) = channel();
    let worker = Worker { ep, model: spec.model.clone(), shared: shared.clone(), tx, mcp, // Claude, when it thinks, wants its thinking back with a tool's result, which the
        // messages here don't carry: such a session answers from what it was given.
        tools: if spec.hard && spec.model.starts_with("anthropic/") { vec![] } else { web::tools() },
        history: vec![chat::system(&spec.system_prompt)], calls: Default::default(), looks: Default::default(), told: false };
    std::thread::Builder::new()
        .name(format!("glide-api-{}", worker.ep.label.to_lowercase()))
        .spawn(move || worker.run())
        .map_err(|e| format!("can't start the session: {e}"))?;
    Ok((Box::new(ApiSession { shared }), rx))
}

struct Worker {
    ep: Endpoint,
    model: String,
    shared: Arc<Shared>,
    tx: Sender<AgentEvent>,
    mcp: Option<Mcp>,
    tools: Vec<Value>,
    history: Vec<Value>,
    /// Since the user last spoke: how often each call came back with the same result (a hash of
    /// name, arguments, result and pictures).
    calls: HashMap<u64, usize>,
    /// Since the user last spoke: the looks at the screen so far (same hash).
    looks: HashSet<u64>,
    /// Since the user last spoke: `tell_user` showed them something.
    told: bool,
}

/// What a call did, to tell a step that gets nowhere from one that moves things along.
fn fingerprint(name: &str, input: &Value, out: &Output) -> u64 {
    let mut h = DefaultHasher::new();
    (name, input.to_string(), &out.text, &out.images).hash(&mut h);
    h.finish()
}

enum Step {
    /// Go on: call the model again.
    More,
    /// The turn is over (its end already reported).
    Done,
}

impl Worker {
    fn emit(&self, ev: AgentEvent) -> bool {
        self.tx.send(ev).is_ok()
    }

    fn alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }

    /// The session's life, guarded: if anything in it panics, the session ends and says so
    /// (it doesn't hang with nobody answering).
    fn run(self) {
        let (shared, tx, label) = (self.shared.clone(), self.tx.clone(), self.ep.label);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || self.serve()));
        shared.alive.store(false, Ordering::Release);
        shared.stop_io();
        if let Err(p) = outcome {
            let why = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
            let _ = tx.send(AgentEvent::Error(format!("The {label} session stopped unexpectedly: {why}")));
        }
        let _ = tx.send(AgentEvent::Exited(None));
    }

    fn serve(mut self) {
        #[cfg(test)]
        if self.history[0]["content"] == "glide-test: panic" {
            panic!("test panic");
        }
        if let Some(m) = &self.mcp {
            // Glide's server is on this Mac: a failure is worth one quick second try.
            let connected = m.connect().or_else(|_| {
                std::thread::sleep(Duration::from_millis(300));
                m.connect()
            });
            match connected {
                Ok((instructions, list)) => {
                    // As Claude Code does: the server's instructions follow the system prompt.
                    if !instructions.is_empty() {
                        let sys = self.history[0]["content"].as_str().unwrap_or_default();
                        self.history[0] = chat::system(&format!("{sys}\n\n# MCP Server Instructions\n\n## {}\n{instructions}", m.name));
                    }
                    let prefix = format!("mcp__{}__", m.name);
                    self.tools.extend(list.iter().map(|t| chat::function_tool(&format!("{prefix}{}", t.name), &t.description, &t.schema)));
                }
                Err(e) => {
                    // A session without its hands can't do the job: end it, so it's started again.
                    self.emit(AgentEvent::Error(format!("Couldn't reach Glide's tools: {e}")));
                    return;
                }
            }
        }
        if let Some(url) = self.ep.warm.take() {
            warm(url, self.warm_body());
        }
        let session_id = format!("{}-{}-{}", self.ep.label.to_lowercase(), std::process::id(), now_ms());
        let mut listening = self.emit(AgentEvent::Ready { session_id, model: self.model.clone() });
        while listening && self.shared.wait_for_message() {
            listening = self.turn();
        }
    }

    /// One turn, until the model answers without tools, fails, or is interrupted. `false` once
    /// nobody listens any more.
    fn turn(&mut self) -> bool {
        let started = Instant::now();
        let mut last_text = String::new();
        let end = |w: &Worker, ok: bool, interrupted: bool, text: String| {
            w.emit(AgentEvent::TurnEnd { ok, interrupted, text, duration_ms: started.elapsed().as_millis() as u64 })
        };
        self.calls.clear();
        self.looks.clear();
        self.told = false;
        for _ in 0..MAX_STEPS {
            let (messages, interrupted) = self.shared.take();
            if !messages.is_empty() {
                // A new instruction: its own answer, and its own count of repeats.
                self.calls.clear();
                self.looks.clear();
                self.told = false;
                last_text.clear();
            }
            self.history.extend(messages);
            if !self.alive() {
                return false;
            }
            if interrupted {
                return end(self, false, true, String::new());
            }
            let step = self.step(&mut last_text);
            if !self.alive() {
                return false;
            }
            match step {
                Ok(Step::More) => {}
                Ok(Step::Done) => {
                    self.say_if_silent();
                    return end(self, true, false, last_text);
                }
                Err(None) => {} // Interrupted: reported at the top of the loop.
                Err(Some(e)) => {
                    self.emit(AgentEvent::Error(e.clone()));
                    return end(self, false, false, e);
                }
            }
        }
        let e = format!("Stopped after {MAX_STEPS} steps without an answer.");
        self.emit(AgentEvent::Error(e.clone()));
        end(self, false, false, e)
    }

    /// One model call and the tools it asks for. `Err(None)`: interrupted.
    fn step(&mut self, last_text: &mut String) -> Result<Step, Option<String>> {
        chat::prune_images(&mut self.history, self.ep.images.0, self.ep.images.1);
        chat::prune_tool_results(&mut self.history, TOOL_RESULTS.0, TOOL_RESULTS.1);
        let mut answer = match self.ask() {
            // Tried again already; once more, telling the model what went wrong.
            Err(Some(e)) if e.contains(BAD_TOOL_CALL) => {
                self.history.push(chat::user(BAD_TOOL_CALL_HINT, None));
                self.ask()?
            }
            // Once more with the older half of the conversation gone.
            Err(Some(e)) if e.contains(CONTEXT_FULL) && chat::drop_oldest(&mut self.history) => self.ask()?,
            other => other?,
        };
        for _ in 0..WRITTEN_CALL_TRIES {
            if !answer.calls.is_empty() || self.shared.interrupt_pending() || !chat::written_call(&answer.text, &self.tools) {
                break;
            }
            // Wrote the call out instead of making it: again, saying so.
            self.history.push(chat::assistant(&answer.text, &[], &[]));
            self.history.push(chat::user(WRITTEN_CALL_HINT, None));
            answer = self.ask()?;
        }
        match answer.finish.as_deref() {
            Some("content_filter") => return Err(Some(format!("{}'s content filter stopped the answer.", self.ep.label))),
            Some("length") => {
                // Out of room mid-answer: a call cut short can't be run.
                answer.calls.retain(|c| serde_json::from_str::<Value>(if c.arguments.trim().is_empty() { "{}" } else { &c.arguments }).is_ok());
                self.emit(AgentEvent::Error(format!("{} stopped mid-answer: the model hit its output limit.", self.ep.label)));
            }
            _ => {}
        }
        let text = answer.text.trim();
        if !text.is_empty() {
            *last_text = text.to_string();
            self.emit(AgentEvent::Text(text.to_string()));
        }
        if self.shared.interrupt_pending() {
            // Keep what was said; calls not made yet are dropped with it.
            if !text.is_empty() {
                self.history.push(chat::assistant(&answer.text, &[], &[]));
            }
            return Err(None);
        }
        self.history.push(chat::assistant(&answer.text, &answer.calls, &answer.reasoning_details));
        if answer.calls.is_empty() {
            // A message that came in while it answered starts the next round of the same turn.
            return Ok(if self.shared.message_pending() { Step::More } else { Step::Done });
        }
        let mut images = Vec::new();
        let mut stopped = false;
        let mut repeated = 0;
        for call in &answer.calls {
            if stopped || self.shared.interrupt_pending() || !self.alive() {
                stopped = true;
                self.history.push(chat::tool_result(&call.id, "Not run: the user interrupted."));
                continue;
            }
            let input = call.input();
            self.emit(AgentEvent::ToolUse { id: call.id.clone(), name: call.name.clone(), input: input.clone() });
            let out = self.run_tool(&call.name, &input);
            if self.shared.should_stop() {
                stopped = true;
            }
            if !out.is_error && self.is_tell_user(&call.name) {
                self.told = true;
            }
            let did = fingerprint(&call.name, &input, &out);
            // The screen looks new: the same key or scroll is getting somewhere, even where only
            // the picture shows it (a game on a canvas, a PDF).
            let looked = !out.images.is_empty() || call.name.ends_with("__observe");
            if looked && !out.is_error && self.looks.insert(did) {
                self.calls.clear();
                repeated = 0;
            }
            let seen = self.calls.entry(did).or_insert(0);
            *seen += 1;
            repeated = repeated.max(*seen);
            let text = if out.is_error { format!("Error: {}", out.text) } else { out.text };
            self.history.push(chat::tool_result(&call.id, &text));
            images.extend(out.images.into_iter().map(|(mime, data)| (call.name.clone(), mime, data)));
        }
        if !images.is_empty() {
            self.history.push(chat::tool_images(&images));
        }
        if repeated >= REPEATS_STOP {
            return Err(Some(format!("Stopped: {} kept repeating the same step. Try a stronger model, or say it another way.", self.model)));
        }
        if repeated == REPEATS_NUDGE {
            self.history.push(chat::user(REPEATS_HINT, None));
        }
        Ok(Step::More)
    }

    fn is_tell_user(&self, tool: &str) -> bool {
        self.mcp.as_ref().is_some_and(|m| tool == format!("mcp__{}__tell_user", m.name))
    }

    /// A model that answered in plain words without showing them (small local models often
    /// do): the user would see nothing at all, so its words go to them as `tell_user`. Only its
    /// closing words: what it said on the way ("Let me open Safari first") isn't the answer, nor
    /// is a tool call it wrote out as text, nor "Waiting" for an expert.
    fn say_if_silent(&mut self) {
        let Some(m) = &self.mcp else { return };
        // The turn just ended without calls: the last message is the closing answer.
        let text = self.history.last().and_then(|h| h["content"].as_str()).unwrap_or_default().trim().to_string();
        if self.told || text.is_empty() || crate::is_waiting(&text) || self.shared.should_stop() || chat::written_call(&text, &self.tools) {
            return;
        }
        let input = serde_json::json!({ "text": text });
        let id = format!("glide-said-{}", self.history.len());
        self.emit(AgentEvent::ToolUse { id, name: format!("mcp__{}__tell_user", m.name), input: input.clone() });
        let _ = m.call("tell_user", &input, &|| self.shared.should_stop());
    }

    fn run_tool(&self, name: &str, input: &Value) -> Output {
        if let Some(m) = &self.mcp {
            if let Some(tool) = name.strip_prefix(&format!("mcp__{}__", m.name)) {
                return m.call(tool, input, &|| self.shared.should_stop());
            }
        }
        match web::run(name, input, &self.shared.curl, &|| self.shared.should_stop()) {
            Some(Ok(text)) => Output { text, ..Default::default() },
            Some(Err(e)) => Output { text: e, is_error: true, ..Default::default() },
            None => Output { text: format!("There's no tool called {name}."), is_error: true, ..Default::default() },
        }
    }

    /// Stream one answer. `Err(None)`: interrupted.
    fn ask(&self) -> Result<Answer, Option<String>> {
        let ask = Ask { wire: self.ep.wire, model: &self.model, tools: &self.tools, extra: &self.ep.extra };
        let body = chat::body(&ask, &self.history).to_string();
        log_request(&body);
        let headers: Vec<(&str, &str)> = self.ep.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let mut tries = 0;
        loop {
            let mut answer = Answer::default();
            let shared = &self.shared;
            let tx = &self.tx;
            let wire = self.ep.wire;
            let stop = || shared.should_stop();
            let result = curl::post_lines(&self.ep.url, &headers, body.as_bytes(), &shared.curl, &stop, |line| {
                for ev in answer.feed(wire, line) {
                    let _ = tx.send(ev);
                }
                !answer.done && answer.error.is_none() && !shared.should_stop()
            });
            if !self.alive() {
                return Err(None);
            }
            if self.shared.interrupt_pending() {
                answer.calls.clear();
                return if answer.text.is_empty() { Err(None) } else { Ok(answer) };
            }
            let failure = match (result, answer.error.take()) {
                (Ok(()), None) if answer.complete(wire) => {
                    answer.finish_calls();
                    return Ok(answer);
                }
                // The stream just stopped: not an answer to act on.
                (Ok(()), None) => Failure::Transport(CUT_OFF.into()),
                (_, Some(e)) => Failure::Status(0, serde_json::json!({ "error": { "message": e } }).to_string()),
                (Err(f), None) => f,
            };
            if context_full(&failure) {
                return Err(Some(format!("The conversation is {CONTEXT_FULL} ({}).", (self.ep.explain)(&failure, &self.model).0)));
            }
            let (msg, retry) = (self.ep.explain)(&failure, &self.model);
            let cut_off = failure == Failure::Transport(CUT_OFF.into());
            let msg = if cut_off { format!("{}: {CUT_OFF} before it finished.", self.ep.label) } else { msg };
            if (retry || cut_off) && tries < RETRIES && answer.text.is_empty() && answer.calls.is_empty() {
                tries += 1;
                // A busy server needs a moment; a model that miswrote a call just needs another go.
                if !msg.contains(BAD_TOOL_CALL) && !cut_off && !self.shared.pause(Duration::from_millis(800 * u64::from(tries * tries))) {
                    return Err(None);
                }
                continue;
            }
            return Err(Some(msg));
        }
    }
}

/// `GLIDE_API_LOG=<file>`: append each request's body (never its headers, so never a key) to
/// see exactly what the model was sent.
fn log_request(body: &str) {
    let Some(path) = std::env::var_os("GLIDE_API_LOG") else { return };
    use std::os::unix::fs::OpenOptionsExt;
    // Bodies hold what's on the user's screen: for their eyes only.
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path) {
        let _ = std::io::Write::write_all(&mut f, format!("{body}\n").as_bytes());
    }
}

/// The request didn't fit the model's context (each API words it its own way).
fn context_full(f: &Failure) -> bool {
    let body = match f {
        Failure::Status(_, b) => b.to_lowercase(),
        Failure::Transport(_) => return false,
    };
    ["context_length_exceeded", "maximum context length", "context length", "context window", "prompt is too long", "too many tokens", "reduce the length"]
        .iter()
        .any(|k| body.contains(k))
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

impl Worker {
    /// The real requests' start (system prompt, tools) and a one-token answer.
    fn warm_body(&self) -> Value {
        let mut extra = self.ep.extra.clone();
        let mut options = extra.get("options").cloned().unwrap_or_else(|| serde_json::json!({}));
        options["num_predict"] = serde_json::json!(1);
        extra.insert("options".into(), options);
        extra.insert("stream".into(), Value::Bool(false));
        let ask = Ask { wire: self.ep.wire, model: &self.model, tools: &self.tools, extra: &extra };
        chat::body(&ask, &[self.history[0].clone(), chat::user("Hi", None)])
    }
}

/// Fire and forget: load the model and fill its cache while Glide gets ready.
fn warm(url: String, body: Value) {
    std::thread::spawn(move || {
        let _ = http::request("POST", &url, &[("Content-Type", "application/json")], Some(body.to_string().as_bytes()), Duration::from_millis(500), Some(Duration::from_secs(300)), None);
    });
}
