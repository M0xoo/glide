//! The conversation in Chat Completions form, request bodies, and the streamed answer put back
//! together. History is kept the OpenAI way; Ollama's native `/api/chat` (which, unlike its
//! `/v1` endpoint, takes a context size) gets a translation at request time.

use crate::AgentEvent;
use serde_json::{json, Map, Value};

/// How a server wants to be talked to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wire {
    /// `POST /chat/completions`, answers streamed as server-sent events.
    OpenAi,
    /// Ollama's `POST /api/chat`, answers streamed as JSON lines.
    Ollama,
}

pub fn data_uri(jpeg_base64: &str) -> String {
    format!("data:image/jpeg;base64,{jpeg_base64}")
}

pub fn system(text: &str) -> Value {
    json!({ "role": "system", "content": text })
}

pub fn user(text: &str, jpeg_base64: Option<&str>) -> Value {
    match jpeg_base64 {
        None => json!({ "role": "user", "content": text }),
        Some(b64) => json!({ "role": "user", "content": [
            { "type": "text", "text": text },
            { "type": "image_url", "image_url": { "url": data_uri(b64) } },
        ] }),
    }
}

/// Pictures a tool returned. Tool messages take text only, so they follow as a user message.
pub fn tool_images(images: &[(String, String, String)]) -> Value {
    let mut parts = Vec::new();
    for (tool, mime, data) in images {
        parts.push(json!({ "type": "text", "text": format!("[image returned by {tool}]") }));
        parts.push(json!({ "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{data}") } }));
    }
    json!({ "role": "user", "content": parts })
}

pub fn tool_result(call_id: &str, text: &str) -> Value {
    json!({ "role": "tool", "tool_call_id": call_id, "content": text })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

impl Call {
    /// Named, with arguments that already parse: nothing more can belong to it.
    fn is_whole(&self) -> bool {
        !self.name.is_empty() && serde_json::from_str::<Value>(&self.arguments).is_ok()
    }

    /// The arguments as JSON; models sometimes send nothing for a tool without parameters.
    pub fn input(&self) -> Value {
        let a = self.arguments.trim();
        if a.is_empty() {
            return json!({});
        }
        serde_json::from_str(a).unwrap_or_else(|_| json!({ "_unparsed": a }))
    }
}

pub fn assistant(text: &str, calls: &[Call], reasoning_details: &[Value]) -> Value {
    let mut m = json!({ "role": "assistant", "content": if text.is_empty() && !calls.is_empty() { Value::Null } else { json!(text) } });
    if !calls.is_empty() {
        m["tool_calls"] = calls
            .iter()
            .map(|c| json!({ "id": c.id, "type": "function", "function": { "name": c.name, "arguments": if c.arguments.trim().is_empty() { "{}" } else { &c.arguments } } }))
            .collect();
    }
    if !reasoning_details.is_empty() {
        // OpenRouter: some models (Gemini, Claude) need their reasoning back to go on after a tool call.
        m["reasoning_details"] = json!(reasoning_details);
    }
    m
}

pub fn function_tool(name: &str, description: &str, parameters: &Value) -> Value {
    let mut params = if parameters.is_object() { parameters.clone() } else { json!({}) };
    if params.get("type").is_none() {
        params["type"] = json!("object");
    }
    if params.get("properties").is_none() {
        params["properties"] = json!({});
    }
    json!({ "type": "function", "function": { "name": name, "description": description, "parameters": params } })
}

/// Pictures are the bulk of a long conversation: once more than `max` are kept, all but the
/// last `keep` become a line of text. (Doing it in steps, not every turn, keeps the start of
/// the conversation unchanged most turns, so servers that cache a prompt's start still can.)
pub fn prune_images(history: &mut [Value], keep: usize, max: usize) {
    let is_image = |p: &Value| p["type"] == "image_url";
    let total: usize = history.iter().filter_map(|m| m["content"].as_array()).map(|a| a.iter().filter(|p| is_image(p)).count()).sum();
    if total <= max {
        return;
    }
    let mut drop = total - keep;
    for m in history.iter_mut() {
        if drop == 0 {
            break;
        }
        let Some(parts) = m["content"].as_array_mut() else { continue };
        for p in parts.iter_mut() {
            if drop > 0 && is_image(p) {
                *p = json!({ "type": "text", "text": "[an earlier picture, no longer shown]" });
                drop -= 1;
            }
        }
    }
}

/// Tool results are the other bulk: once more than `max` long ones are kept, all but the last
/// `keep` are cut to their start (in steps, like pictures).
pub fn prune_tool_results(history: &mut [Value], keep: usize, max: usize) {
    const LONG: usize = 800;
    const KEEP_CHARS: usize = 300;
    let long = |m: &Value| m["role"] == "tool" && m["content"].as_str().is_some_and(|t| t.len() > LONG);
    let total = history.iter().filter(|m| long(m)).count();
    if total <= max {
        return;
    }
    let mut cut = total - keep;
    for m in history.iter_mut() {
        if cut == 0 {
            break;
        }
        if long(m) {
            let start: String = m["content"].as_str().unwrap_or_default().chars().take(KEEP_CHARS).collect();
            m["content"] = json!(format!("{start}\n[… an older result, shortened]"));
            cut -= 1;
        }
    }
}

/// A short answer that's a tool call written out as text (`open_app "Calculator"`) instead of
/// made, which small local models do now and then: it starts with a tool's name, or a snake_case
/// word from the tools (an `act` action).
pub fn written_call(text: &str, tools: &[Value]) -> bool {
    let t = text.trim().trim_start_matches(['`', '"', '\'', '*']);
    let word: String = t.chars().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_').collect();
    let next = t[word.len()..].chars().next();
    if word.is_empty() || !matches!(next, None | Some(' ' | '(' | '{' | '"' | ':' | '`' | '\n')) {
        return false;
    }
    // A full tool name right before its arguments (`mcp__glide__tell_user{text: …}`, as Ollama
    // leaks a Gemma-style call it couldn't parse) at any length; anything else only when short.
    let full = matches!(next, Some('{' | '(')) && tools.iter().any(|tool| tool["function"]["name"] == word.as_str());
    if !full && t.len() > 300 {
        return false;
    }
    tools.iter().any(|tool| {
        let name = tool["function"]["name"].as_str().unwrap_or_default();
        name == word || name.rsplit("__").next() == Some(word.as_str()) || (word.contains('_') && tool.to_string().contains(&word))
    })
}

const DROPPED: &str = "(Glide: the start of this conversation was dropped to fit the model's context.)";

/// After a context-length error: drop the older half of the conversation, cutting only where a
/// message starts an exchange (never between a tool call and its result), and keep the system
/// prompt and the request the current work is for. `false` if there's nothing to drop.
pub fn drop_oldest(history: &mut Vec<Value>) -> bool {
    if history.len() < 4 {
        return false;
    }
    let target = 1 + (history.len() - 1) / 2;
    let starts_exchange = |i: usize| history[i]["role"] == "assistant" || (history[i]["role"] == "user" && history[i - 1]["role"] != "tool");
    let Some(cut) = (target.max(2)..history.len()).find(|&i| starts_exchange(i)) else { return false };
    let is_request = |m: &Value| m["role"] == "user" && m["content"].is_string() && m["content"] != DROPPED;
    // The request being worked on, if the cut took it (a later one stays anyway).
    let request = if history[cut..].iter().any(is_request) { None } else { history[1..cut].iter().rev().find(|m| is_request(m)).cloned() };
    let mut kept = vec![history[0].clone(), user(DROPPED, None)];
    kept.extend(request);
    kept.extend(history.drain(cut..));
    *history = kept;
    true
}

/// What a request asks for besides the conversation.
pub struct Ask<'a> {
    pub wire: Wire,
    pub model: &'a str,
    pub tools: &'a [Value],
    /// Provider-specific fields (reasoning effort, context size), merged in at the top level.
    pub extra: &'a Map<String, Value>,
}

pub fn body(ask: &Ask, history: &[Value]) -> Value {
    let mut b = match ask.wire {
        Wire::OpenAi => json!({ "model": ask.model, "messages": history, "stream": true }),
        Wire::Ollama => json!({ "model": ask.model, "messages": to_ollama(history), "stream": true }),
    };
    if !ask.tools.is_empty() {
        b["tools"] = json!(ask.tools);
    }
    for (k, v) in ask.extra {
        b[k] = v.clone();
    }
    b
}

/// OpenAI-form history → Ollama `/api/chat` messages: text content, pictures as bare base64
/// in `images`, tool arguments as objects, tool results named by their tool.
pub fn to_ollama(history: &[Value]) -> Vec<Value> {
    let mut names = std::collections::HashMap::new();
    history
        .iter()
        .map(|m| {
            let role = m["role"].as_str().unwrap_or("user");
            let (text, images) = split_content(&m["content"]);
            let mut o = json!({ "role": role, "content": text });
            if !images.is_empty() {
                o["images"] = json!(images);
            }
            if let Some(calls) = m["tool_calls"].as_array() {
                o["tool_calls"] = calls
                    .iter()
                    .map(|c| {
                        let name = c["function"]["name"].as_str().unwrap_or_default();
                        names.insert(c["id"].as_str().unwrap_or_default().to_string(), name.to_string());
                        let args = c["function"]["arguments"].as_str().and_then(|a| serde_json::from_str::<Value>(a).ok()).unwrap_or(json!({}));
                        json!({ "function": { "name": name, "arguments": args } })
                    })
                    .collect();
            }
            if role == "tool" {
                if let Some(n) = m["tool_call_id"].as_str().and_then(|id| names.get(id)) {
                    o["tool_name"] = json!(n);
                }
            }
            o
        })
        .collect()
}

fn split_content(c: &Value) -> (String, Vec<String>) {
    match c {
        Value::String(s) => (s.clone(), Vec::new()),
        Value::Array(parts) => {
            let mut text = Vec::new();
            let mut images = Vec::new();
            for p in parts {
                if p["type"] == "text" {
                    text.push(p["text"].as_str().unwrap_or_default().to_string());
                } else if let Some(url) = p["image_url"]["url"].as_str() {
                    images.push(url.split_once(";base64,").map_or(url, |(_, b)| b).to_string());
                }
            }
            (text.join("\n"), images)
        }
        _ => (String::new(), Vec::new()),
    }
}

/// One streamed answer, put back together line by line.
#[derive(Debug, Default)]
pub struct Answer {
    pub text: String,
    pub calls: Vec<Call>,
    pub reasoning_details: Vec<Value>,
    pub finish: Option<String>,
    /// An error the server put in the stream (OpenRouter does when an upstream fails).
    pub error: Option<String>,
    /// The stream said it's complete (`[DONE]`, `done: true`).
    pub done: bool,
    /// The call whose input is reported as it streams (the first one), so Glide can start on
    /// its actions before the model has finished writing it.
    early: Option<usize>,
}

impl Answer {
    /// Feed one line of the response body; returns what to report as it streams: text, and
    /// the first tool call's start and input.
    pub fn feed(&mut self, wire: Wire, line: &str) -> Vec<AgentEvent> {
        let line = line.trim_end_matches(['\r', '\n']);
        let payload = match wire {
            Wire::OpenAi => {
                let Some(data) = line.strip_prefix("data:").map(str::trim_start) else { return Vec::new() };
                if data == "[DONE]" {
                    self.done = true;
                    return Vec::new();
                }
                data
            }
            Wire::Ollama => line.trim(),
        };
        let Ok(v) = serde_json::from_str::<Value>(payload) else { return Vec::new() };
        if let Some(e) = error_message(&v) {
            self.error = Some(e);
            return Vec::new();
        }
        let mut out = Vec::new();
        let text = match wire {
            Wire::OpenAi => self.feed_openai(&v, &mut out),
            Wire::Ollama => self.feed_ollama(&v, &mut out),
        };
        if let Some(t) = text {
            out.insert(0, AgentEvent::TextDelta(t));
        }
        out
    }

    /// Report call `i`'s start once it has a name (if no other call is reported), then its
    /// input as it comes (`new_args`: what this line added).
    fn report_call(&mut self, i: usize, new_args: &str, out: &mut Vec<AgentEvent>) {
        let call = &self.calls[i];
        match self.early {
            None if !call.name.is_empty() => {
                self.early = Some(i);
                out.push(AgentEvent::ToolInputStart { index: i as u64, id: call.id.clone(), name: call.name.clone() });
                if !call.arguments.is_empty() {
                    out.push(AgentEvent::ToolInputDelta { index: i as u64, json: call.arguments.clone() });
                }
            }
            Some(e) if e == i && !new_args.is_empty() => out.push(AgentEvent::ToolInputDelta { index: i as u64, json: new_args.to_string() }),
            _ => {}
        }
    }

    fn feed_openai(&mut self, v: &Value, out: &mut Vec<AgentEvent>) -> Option<String> {
        let choice = &v["choices"][0];
        if let Some(f) = choice["finish_reason"].as_str() {
            self.finish = Some(f.to_string());
        }
        let d = &choice["delta"];
        if let Some(rd) = d["reasoning_details"].as_array() {
            rd.iter().for_each(|r| merge_reasoning(&mut self.reasoning_details, r));
        }
        if let Some(calls) = d["tool_calls"].as_array() {
            for (pos, c) in calls.iter().enumerate() {
                let index = c["index"].as_u64().map_or(pos, |i| i as usize);
                let id = c["id"].as_str().unwrap_or_default();
                // Some servers send each whole call at index 0: a new id means a new call.
                let slot = self.calls.iter().position(|k| !id.is_empty() && k.id == id).or_else(|| {
                    (index < self.calls.len() && (id.is_empty() || self.calls[index].id.is_empty())).then_some(index)
                });
                let name = c["function"]["name"].as_str().filter(|n| !n.is_empty());
                // A named call arriving where a finished one is (index 0 again, an id reused):
                // that's the next call, not more of this one.
                let slot = slot.filter(|&i| name.is_none() || !self.calls[i].is_whole());
                let i = slot.unwrap_or_else(|| {
                    self.calls.push(Call::default());
                    self.calls.len() - 1
                });
                let call = &mut self.calls[i];
                if call.id.is_empty() {
                    call.id = id.to_string();
                }
                if let (true, Some(n)) = (call.name.is_empty(), name) {
                    call.name = n.to_string();
                }
                let args = match &c["function"]["arguments"] {
                    Value::String(a) => a.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                call.arguments.push_str(&args);
                self.report_call(i, &args, out);
            }
        }
        let t = d["content"].as_str().filter(|t| !t.is_empty())?;
        self.text.push_str(t);
        Some(t.to_string())
    }

    fn feed_ollama(&mut self, v: &Value, out: &mut Vec<AgentEvent>) -> Option<String> {
        if v["done"].as_bool() == Some(true) {
            self.done = true;
            self.finish = v["done_reason"].as_str().map(String::from);
        }
        let m = &v["message"];
        if let Some(calls) = m["tool_calls"].as_array() {
            for c in calls {
                let args = &c["function"]["arguments"];
                // Ollama sends each call whole: its start and all its input at once.
                self.calls.push(Call {
                    id: c["id"].as_str().filter(|i| !i.is_empty()).map(String::from).unwrap_or_else(new_call_id),
                    name: c["function"]["name"].as_str().unwrap_or_default().to_string(),
                    arguments: if let Value::String(s) = args { s.clone() } else { args.to_string() },
                });
                self.report_call(self.calls.len() - 1, "", out);
            }
        }
        let t = m["content"].as_str().filter(|t| !t.is_empty())?;
        self.text.push_str(t);
        Some(t.to_string())
    }

    /// The stream said it was finished (`[DONE]` or a finish reason; Ollama: `done`), rather than
    /// just stopping.
    pub fn complete(&self, wire: Wire) -> bool {
        match wire {
            Wire::OpenAi => self.done || self.finish.is_some(),
            Wire::Ollama => self.done,
        }
    }

    /// Calls missing an id get one (the conversation needs ids to pair results with calls).
    pub fn finish_calls(&mut self) {
        self.calls.retain(|c| !c.name.is_empty());
        for c in self.calls.iter_mut().filter(|c| c.id.is_empty()) {
            c.id = new_call_id();
        }
    }
}

/// An id for a call the server sent without one, unique in this run.
fn new_call_id() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!("call_glide_{}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// Streamed reasoning details come in pieces: pieces of the same entry (same type and index)
/// are joined.
fn merge_reasoning(acc: &mut Vec<Value>, piece: &Value) {
    let same = acc.last_mut().filter(|last| last["type"] == piece["type"] && last["index"] == piece["index"]);
    match same {
        Some(last) => {
            for (k, v) in piece.as_object().into_iter().flatten() {
                match (last.get_mut(k), v) {
                    (Some(Value::String(a)), Value::String(b)) if matches!(k.as_str(), "text" | "summary" | "data") => a.push_str(b),
                    (_, Value::Null) => {}
                    _ => last[k] = v.clone(),
                }
            }
        }
        None => acc.push(piece.clone()),
    }
}

/// The message in an API error body: `{"error":{"message":…}}`, `{"error":"…"}`, `{"message":…}`.
pub fn error_message(v: &Value) -> Option<String> {
    let e = &v["error"];
    let msg = match e {
        Value::String(s) => Some(s.clone()),
        Value::Object(_) => {
            let m = e["message"].as_str().unwrap_or_default().to_string();
            // OpenRouter puts the upstream provider's own words in metadata.raw.
            let raw = e["metadata"]["raw"].as_str().map(|r| r.chars().take(300).collect::<String>());
            Some(match raw {
                Some(r) if !r.is_empty() && !m.contains(&r) => format!("{m} ({r})"),
                _ => m,
            })
        }
        _ => None,
    };
    msg.filter(|m| !m.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembles_streamed_text_and_tool_call_deltas() {
        let mut a = Answer::default();
        let lines = [
            r#"data: {"choices":[{"delta":{"role":"assistant","content":"Open"}}]}"#,
            r#": OPENROUTER PROCESSING"#,
            r#"data: {"choices":[{"delta":{"content":"ing"}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_a","type":"function","function":{"name":"mcp__glide__click","arguments":""}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"x\":"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"3}"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":1,"id":"call_b","function":{"name":"web_search","arguments":"{\"query\":\"q\"}"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            "data: [DONE]",
        ];
        let shown: Vec<AgentEvent> = lines.iter().flat_map(|l| a.feed(Wire::OpenAi, l)).collect();
        assert_eq!(
            shown,
            [
                AgentEvent::TextDelta("Open".into()),
                AgentEvent::TextDelta("ing".into()),
                AgentEvent::ToolInputStart { index: 0, id: "call_a".into(), name: "mcp__glide__click".into() },
                AgentEvent::ToolInputDelta { index: 0, json: "{\"x\":".into() },
                AgentEvent::ToolInputDelta { index: 0, json: "3}".into() },
            ]
        );
        assert_eq!(a.text, "Opening");
        assert_eq!(a.calls.len(), 2);
        assert_eq!(a.calls[0], Call { id: "call_a".into(), name: "mcp__glide__click".into(), arguments: "{\"x\":3}".into() });
        assert_eq!(a.calls[0].input()["x"], 3);
        assert_eq!(a.calls[1].name, "web_search");
        assert_eq!(a.finish.as_deref(), Some("tool_calls"));
        assert!(a.done);
    }

    #[test]
    fn whole_calls_without_ids_or_with_a_shared_id_stay_apart() {
        let mut a = Answer::default();
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"a","arguments":"{\"x\":1}"}}]}}]}"#);
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"b","arguments":"{}"}}]}}]}"#);
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"s","function":{"name":"c","arguments":"{}"}}]}}]}"#);
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"s","function":{"name":"d","arguments":"{}"}}]}}]}"#);
        a.finish_calls();
        assert_eq!(a.calls.iter().map(|c| (c.name.as_str(), c.arguments.as_str())).collect::<Vec<_>>(), [("a", "{\"x\":1}"), ("b", "{}"), ("c", "{}"), ("d", "{}")]);
        // A name repeated in a continuation doesn't double: "actact".
        let mut a = Answer::default();
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"k","function":{"name":"act","arguments":"{\"a\""}}]}}]}"#);
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"act","arguments":":1}"}}]}}]}"#);
        assert_eq!((a.calls.len(), a.calls[0].name.as_str(), a.calls[0].arguments.as_str()), (1, "act", "{\"a\":1}"));
    }

    #[test]
    fn a_stream_without_its_end_isnt_complete() {
        let mut a = Answer::default();
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{"content":"Hal"}}]}"#);
        assert!(!a.complete(Wire::OpenAi));
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#);
        assert!(a.complete(Wire::OpenAi));
        let mut o = Answer::default();
        o.feed(Wire::Ollama, r#"{"message":{"content":"Hal"},"done":false}"#);
        assert!(!o.complete(Wire::Ollama));
    }

    #[test]
    fn old_long_tool_results_are_shortened_in_steps() {
        let long = "x".repeat(2000);
        let mut h: Vec<Value> = (0..4).map(|i| tool_result(&i.to_string(), &long)).collect();
        prune_tool_results(&mut h, 2, 4);
        assert!(h.iter().all(|m| m["content"].as_str().unwrap().len() == 2000));
        h.push(tool_result("4", &long));
        prune_tool_results(&mut h, 2, 4);
        let lens: Vec<usize> = h.iter().map(|m| m["content"].as_str().unwrap().chars().count()).collect();
        assert!(lens[..3].iter().all(|&l| l < 400) && lens[3..].iter().all(|&l| l == 2000), "{lens:?}");
    }

    #[test]
    fn dropping_old_turns_keeps_calls_with_their_results() {
        let call = |id: &str| assistant("", &[Call { id: id.into(), name: "t".into(), arguments: "{}".into() }], &[]);
        let mut h = vec![system("sys"), user("do the thing", None)];
        for i in 0..6 {
            h.push(call(&i.to_string()));
            h.push(tool_result(&i.to_string(), "ok"));
        }
        let before = h.len();
        assert!(drop_oldest(&mut h));
        assert!(h.len() < before);
        assert_eq!((h[0]["role"].as_str(), h[1]["content"].as_str(), h[2]["content"].as_str()), (Some("system"), Some(DROPPED), Some("do the thing")));
        assert_eq!(h[3]["role"], "assistant");
        // Every tool result still follows the call it answers.
        for (i, m) in h.iter().enumerate().filter(|(_, m)| m["role"] == "tool") {
            let id = m["tool_call_id"].as_str().unwrap();
            assert!(h[..i].iter().any(|p| p["tool_calls"][0]["id"] == id), "orphan result {id}");
        }
        let mut tiny = vec![system("s"), user("u", None)];
        assert!(!drop_oldest(&mut tiny));
    }

    #[test]
    fn whole_calls_that_all_say_index_zero_stay_apart() {
        let mut a = Answer::default();
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"a","arguments":"{}"}}]}}]}"#);
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c2","function":{"name":"b","arguments":"{}"}}]}}]}"#);
        assert_eq!(a.calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn errors_in_the_stream_are_kept() {
        let mut a = Answer::default();
        a.feed(Wire::OpenAi, r#"data: {"error":{"message":"Provider returned error","code":502,"metadata":{"raw":"overloaded"}}}"#);
        assert_eq!(a.error.as_deref(), Some("Provider returned error (overloaded)"));
    }

    #[test]
    fn reads_ollama_json_lines() {
        let mut a = Answer::default();
        assert_eq!(a.feed(Wire::Ollama, r#"{"message":{"role":"assistant","content":"Hi"},"done":false}"#), [AgentEvent::TextDelta("Hi".into())]);
        let evs = a.feed(Wire::Ollama, r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"mcp__glide__type","arguments":{"text":"x"}}}]},"done":false}"#);
        assert!(matches!(&evs[0], AgentEvent::ToolInputStart { index: 0, name, .. } if name == "mcp__glide__type"), "{evs:?}");
        assert_eq!(evs[1], AgentEvent::ToolInputDelta { index: 0, json: "{\"text\":\"x\"}".into() });
        a.feed(Wire::Ollama, r#"{"message":{"role":"assistant","content":""},"done":true,"done_reason":"stop"}"#);
        a.finish_calls();
        assert_eq!(a.text, "Hi");
        assert_eq!(a.calls[0].input()["text"], "x");
        assert!(!a.calls[0].id.is_empty());
        assert!(a.done);
    }

    #[test]
    fn reasoning_details_pieces_are_joined() {
        let mut a = Answer::default();
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{"reasoning_details":[{"type":"reasoning.text","index":0,"text":"Let "}]}}]}"#);
        a.feed(Wire::OpenAi, r#"data: {"choices":[{"delta":{"reasoning_details":[{"type":"reasoning.text","index":0,"text":"me","signature":"sig"}]}}]}"#);
        assert_eq!(a.reasoning_details, vec![json!({"type":"reasoning.text","index":0,"text":"Let me","signature":"sig"})]);
    }

    #[test]
    fn builds_messages() {
        let u = user("what's this?", Some("AAAA"));
        assert_eq!(u["content"][1]["image_url"]["url"], "data:image/jpeg;base64,AAAA");
        let calls = [Call { id: "c1".into(), name: "web_fetch".into(), arguments: String::new() }];
        let a = assistant("", &calls, &[]);
        assert_eq!(a["content"], Value::Null);
        assert_eq!(a["tool_calls"][0]["function"]["arguments"], "{}");
        assert_eq!(tool_result("c1", "ok")["tool_call_id"], "c1");
        let t = function_tool("mcp__glide__look", "Look", &json!({}));
        assert_eq!(t["function"]["parameters"]["type"], "object");
    }

    #[test]
    fn translates_history_for_ollama() {
        let calls = [Call { id: "c1".into(), name: "mcp__glide__look".into(), arguments: "{\"a\":1}".into() }];
        let h = vec![system("sys"), user("hi", Some("BBBB")), assistant("", &calls, &[]), tool_result("c1", "done")];
        let o = to_ollama(&h);
        assert_eq!(o[1]["images"][0], "BBBB");
        assert_eq!(o[1]["content"], "hi");
        assert_eq!(o[2]["tool_calls"][0]["function"]["arguments"]["a"], 1);
        assert_eq!(o[3]["tool_name"], "mcp__glide__look");
    }

    #[test]
    fn old_pictures_go_once_there_are_too_many() {
        let mut h: Vec<Value> = (0..5).map(|i| user(&i.to_string(), Some("X"))).collect();
        prune_images(&mut h, 2, 5);
        assert!(h.iter().all(|m| m["content"][1]["type"] == "image_url"));
        h.push(user("5", Some("X")));
        prune_images(&mut h, 2, 5);
        let kept: Vec<bool> = h.iter().map(|m| m["content"][1]["type"] == "image_url").collect();
        assert_eq!(kept, [false, false, false, false, true, true]);
    }

    #[test]
    fn body_merges_provider_fields() {
        let mut extra = Map::new();
        extra.insert("reasoning_effort".into(), json!("low"));
        let tools = [function_tool("web_search", "", &json!({}))];
        let b = body(&Ask { wire: Wire::OpenAi, model: "m", tools: &tools, extra: &extra }, &[user("x", None)]);
        assert_eq!((b["model"].as_str(), b["stream"].as_bool(), b["reasoning_effort"].as_str()), (Some("m"), Some(true), Some("low")));
        assert_eq!(b["tools"][0]["function"]["name"], "web_search");
    }

    #[test]
    fn spots_a_tool_call_written_as_text() {
        let act = function_tool("mcp__glide__act", "Actions: open_app, type, key.", &json!({"type":"object"}));
        let tools = [function_tool("web_search", "", &json!({})), act];
        let long = format!("mcp__glide__act{{actions:[{{do:<|\"|>type<|\"|>,text:<|\"|>{}<|\"|>}}]}}<tool_call|>", "x".repeat(400));
        for t in ["open_app \"Calculator\"", "`open_app(\"Calculator\")`", "act {\"actions\":[]}", "mcp__glide__act", "web_search: weather", "mcp__glide__act{actions:[{do:<|\"|>open_app<|\"|>,name:<|\"|>Calculator<|\"|>}]}", &long] {
            assert!(written_call(t, &tools), "{t}");
        }
        for t in ["", "The result is 69104.", "open the app", "type", "Opened Calculator: open_app worked.", &format!("open_app {}", "x".repeat(400))] {
            assert!(!written_call(t, &tools), "{t}");
        }
    }
}
