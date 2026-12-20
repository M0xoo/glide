//! The whole loop against a fake chat server and a fake Glide MCP server on this Mac, through
//! the real curl.

use super::*;
use crate::{AgentEvent, McpEndpoint, ToolProfile};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A 48×48 red square.
const RED_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAADAAAAAwCAIAAADYYG7QAAAAQUlEQVR4nO3OQQ0AIAwAsQmb/yALFxyPJhXQObtfmXwgJCQkVA+EhISE6oGQkJBQPRASEhKqB0JCQkL1QEhI6LEL/eVApkKKBrIAAAAASUVORK5CYII=";

/// One scripted answer: lines of SSE, written with a pause before each.
#[derive(Clone)]
struct Reply {
    status: u16,
    lines: Vec<String>,
    pause: Duration,
}

fn sse(chunks: &[Value]) -> Reply {
    let mut lines: Vec<String> = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    lines.push("data: [DONE]\n\n".into());
    Reply { status: 200, lines, pause: Duration::ZERO }
}

fn text_reply(t: &str) -> Reply {
    sse(&[json!({"choices":[{"delta":{"role":"assistant","content":t}}]}), json!({"choices":[{"delta":{},"finish_reason":"stop"}]})])
}

fn call_reply(id: &str, name: &str, args: &str) -> Reply {
    let (a, b) = args.split_at(args.len() / 2);
    sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":id,"type":"function","function":{"name":name,"arguments":a}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":b}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ])
}

#[derive(Default)]
struct Seen {
    /// Chat request bodies, in order.
    chats: Vec<Value>,
    /// Authorization headers the chat endpoint got.
    auth: Vec<String>,
    /// MCP methods called, with params.
    mcp: Vec<(String, Value)>,
}

struct Fake {
    base: String,
    seen: Arc<Mutex<Seen>>,
}

/// Serves `/v1/chat/completions` from `replies` in order and `/mcp` as a tiny Glide tool server
/// (tools `look`, which returns a picture, and `slow`, which takes 400 ms).
fn fake(replies: Vec<Reply>) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Seen::default()));
    let replies = Arc::new(Mutex::new(std::collections::VecDeque::from(replies)));
    let s = seen.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming().map_while(Result::ok) {
            let (seen, replies) = (s.clone(), replies.clone());
            std::thread::spawn(move || serve(conn, &seen, &replies));
        }
    });
    Fake { base, seen }
}

fn serve(conn: TcpStream, seen: &Mutex<Seen>, replies: &Mutex<std::collections::VecDeque<Reply>>) {
    let mut r = BufReader::new(conn.try_clone().unwrap());
    let mut first = String::new();
    r.read_line(&mut first).unwrap();
    let path = first.split_whitespace().nth(1).unwrap_or_default().to_string();
    let (mut len, mut auth) = (0usize, String::new());
    loop {
        let mut h = String::new();
        r.read_line(&mut h).unwrap();
        if h.trim().is_empty() {
            break;
        }
        let (k, v) = h.split_once(':').unwrap();
        match k.trim().to_ascii_lowercase().as_str() {
            "content-length" => len = v.trim().parse().unwrap(),
            "authorization" => auth = v.trim().to_string(),
            "expect" => {
                let _ = (&conn).write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
            }
            _ => {}
        }
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let mut w = conn;
    if path == "/mcp" {
        assert_eq!(auth, "Bearer mcp-token");
        let method = body["method"].as_str().unwrap_or_default().to_string();
        seen.lock().unwrap().mcp.push((method.clone(), body["params"].clone()));
        let result = match method.as_str() {
            "initialize" => json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"glide","version":"0"}}),
            "tools/list" => json!({"tools":[
                {"name":"look","description":"See the screen","inputSchema":{"type":"object","properties":{}}},
                {"name":"slow","description":"Takes a while","inputSchema":{"type":"object","properties":{}}},
            ]}),
            "tools/call" => match body["params"]["name"].as_str() {
                Some("look") => json!({"content":[{"type":"text","text":"Calculator is open"},{"type":"image","mimeType":"image/png","data":RED_PNG}],"isError":false}),
                Some("tell_user") => json!({"content":[{"type":"text","text":"Shown to the user."}],"isError":false}),
                // Another result every time, like a scroll or a key in a game.
                Some("scroll") => json!({"content":[{"type":"text","text":format!("now at {}", seen.lock().unwrap().mcp.len())}],"isError":false}),
                Some("key") => json!({"content":[{"type":"text","text":"pressed"}],"isError":false}),
                Some("screenshot") => {
                    // Another picture each time: something moves on a canvas.
                    let data = format!("{RED_PNG}{}", seen.lock().unwrap().mcp.len());
                    json!({"content":[{"type":"image","mimeType":"image/png","data":data}],"isError":false})
                }
                Some("slow") => {
                    std::thread::sleep(Duration::from_millis(400));
                    json!({"content":[{"type":"text","text":"slow done"}],"isError":false})
                }
                _ => json!({"content":[{"type":"text","text":"no such tool"}],"isError":true}),
            },
            _ => {
                let _ = write!(w, "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                return;
            }
        };
        let reply = json!({"jsonrpc":"2.0","id":body["id"],"result":result}).to_string();
        let _ = write!(w, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
        return;
    }
    {
        let mut s = seen.lock().unwrap();
        s.chats.push(body);
        s.auth.push(auth);
    }
    let reply = replies.lock().unwrap().pop_front().unwrap_or_else(|| text_reply("(no more scripted replies)"));
    if reply.status != 200 {
        let b = reply.lines.concat();
        let _ = write!(w, "HTTP/1.1 {} Nope\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", reply.status, b.len());
        return;
    }
    let _ = write!(w, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
    for l in reply.lines {
        std::thread::sleep(reply.pause);
        if w.write_all(l.as_bytes()).and_then(|()| w.flush()).is_err() {
            return;
        }
    }
}

fn endpoint(base: &str) -> session::Endpoint {
    session::Endpoint {
        label: "OpenAI",
        url: format!("{base}/v1/chat/completions"),
        wire: Wire::OpenAi,
        headers: vec![("Authorization".into(), "Bearer sk-test-key".into())],
        extra: Map::new(),
        images: (4, 8),
        explain: explain_openai,
        warm: None,
    }
}

fn spec(base: &str, mcp: bool) -> SessionSpec {
    SessionSpec {
        system_prompt: "You drive a Mac.".into(),
        model: "gpt-test".into(),
        effort: None,
        profile: ToolProfile::Desk,
        hard: false,
        mcp: mcp.then(|| McpEndpoint { name: "glide".into(), url: format!("{base}/mcp"), token: "mcp-token".into() }),
        cwd: std::env::temp_dir(),
    }
}

/// Events until (and with) the first that `stop` matches.
fn until(rx: &Receiver<AgentEvent>, stop: impl Fn(&AgentEvent) -> bool) -> Vec<AgentEvent> {
    until_within(rx, Duration::from_secs(10), stop)
}

fn until_within(rx: &Receiver<AgentEvent>, wait: Duration, stop: impl Fn(&AgentEvent) -> bool) -> Vec<AgentEvent> {
    let mut out = Vec::new();
    loop {
        let ev = rx.recv_timeout(wait).unwrap_or_else(|_| panic!("timed out; so far: {out:?}"));
        let done = stop(&ev);
        out.push(ev);
        if done {
            return out;
        }
    }
}

fn is_turn_end(e: &AgentEvent) -> bool {
    matches!(e, AgentEvent::TurnEnd { .. })
}

#[test]
fn runs_tools_and_answers() {
    let f = fake(vec![call_reply("call_1", "mcp__glide__look", "{\"why\":\"check\"}"), text_reply("The result is 69104.")]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, true)).unwrap();
    let ready = until(&rx, |e| matches!(e, AgentEvent::Ready { .. }));
    assert!(matches!(&ready[0], AgentEvent::Ready { model, .. } if model == "gpt-test"));
    // The tool list was fetched before Ready: the first turn starts warm.
    assert_eq!(f.seen.lock().unwrap().mcp.iter().map(|(m, _)| m.as_str()).collect::<Vec<_>>(), ["initialize", "notifications/initialized", "tools/list"]);

    session.send("What's 1234 × 56?");
    let evs = until(&rx, is_turn_end);
    let tool = evs.iter().find_map(|e| match e {
        AgentEvent::ToolUse { id, name, input } => Some((id.clone(), name.clone(), input.clone())),
        _ => None,
    });
    assert_eq!(tool, Some(("call_1".into(), "mcp__glide__look".into(), json!({"why":"check"}))));
    // The call's input streamed out before it ran, in the pieces it came in.
    let pos = |f: &dyn Fn(&AgentEvent) -> bool| evs.iter().position(f).unwrap_or(usize::MAX);
    let start = pos(&|e| matches!(e, AgentEvent::ToolInputStart { index: 0, id, name } if id == "call_1" && name == "mcp__glide__look"));
    let input: String = evs.iter().filter_map(|e| if let AgentEvent::ToolInputDelta { index: 0, json } = e { Some(json.as_str()) } else { None }).collect();
    let used = pos(&|e| matches!(e, AgentEvent::ToolUse { .. }));
    assert!(start < used && used != usize::MAX, "{evs:?}");
    assert_eq!(input, "{\"why\":\"check\"}");
    assert!(evs.contains(&AgentEvent::TextDelta("The result is 69104.".into())));
    assert!(evs.contains(&AgentEvent::Text("The result is 69104.".into())));
    match evs.last() {
        Some(AgentEvent::TurnEnd { ok: true, interrupted: false, text, .. }) => assert_eq!(text, "The result is 69104."),
        other => panic!("{other:?}"),
    }

    let seen = f.seen.lock().unwrap();
    assert_eq!(seen.auth, ["Bearer sk-test-key", "Bearer sk-test-key"]);
    let first = &seen.chats[0];
    assert_eq!(first["model"], "gpt-test");
    assert_eq!(first["stream"], true);
    assert_eq!(first["messages"][0], json!({"role":"system","content":"You drive a Mac."}));
    let names: Vec<&str> = first["tools"].as_array().unwrap().iter().map(|t| t["function"]["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["web_search", "web_fetch", "mcp__glide__look", "mcp__glide__slow"]);
    assert!(!names.iter().any(|n| n.contains("shell") || n.contains("bash") || n.contains("file")));
    // The MCP call got the model's arguments.
    let call = seen.mcp.iter().find(|(m, _)| m == "tools/call").unwrap();
    assert_eq!(call.1, json!({"name":"look","arguments":{"why":"check"}}));
    // Second request: the call, its text result, then its picture as a user message.
    let m = seen.chats[1]["messages"].as_array().unwrap();
    let n = m.len();
    assert_eq!(m[n - 3]["tool_calls"][0]["function"]["arguments"], "{\"why\":\"check\"}");
    assert_eq!(m[n - 2], json!({"role":"tool","tool_call_id":"call_1","content":"Calculator is open"}));
    assert_eq!(m[n - 1]["role"], "user");
    assert_eq!(m[n - 1]["content"][1]["image_url"]["url"], format!("data:image/png;base64,{RED_PNG}"));
    drop(seen);

    session.kill();
    assert!(!session.is_alive());
    let end = until(&rx, |e| matches!(e, AgentEvent::Exited(_)));
    assert!(matches!(end.last(), Some(AgentEvent::Exited(_))));
}

#[test]
fn interrupt_ends_the_turn_and_keeps_the_conversation() {
    let mut slow = text_reply("Counting one two three four five six seven eight nine ten");
    // Many slow lines: the answer would take seconds.
    let chunk = json!({"choices":[{"delta":{"content":" more"}}]});
    slow.lines.splice(1..1, std::iter::repeat_n(format!("data: {chunk}\n\n"), 40));
    slow.pause = Duration::from_millis(100);
    let f = fake(vec![slow, text_reply("Okay, stopping.")]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, false)).unwrap();
    until(&rx, |e| matches!(e, AgentEvent::Ready { .. }));
    session.send("count to a hundred");
    until(&rx, |e| matches!(e, AgentEvent::TextDelta(_)));
    let t = Instant::now();
    session.interrupt();
    let evs = until(&rx, is_turn_end);
    assert!(t.elapsed() < Duration::from_secs(2), "interrupt took {:?}", t.elapsed());
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: false, interrupted: true, .. })), "{evs:?}");
    assert!(session.is_alive());

    session.send("never mind");
    let evs = until(&rx, is_turn_end);
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: true, .. })));
    let seen = f.seen.lock().unwrap();
    let m = seen.chats[1]["messages"].as_array().unwrap();
    let texts: Vec<String> = m.iter().map(|m| format!("{}:{}", m["role"].as_str().unwrap(), m["content"].as_str().unwrap_or_default())).collect();
    assert_eq!(texts[1], "user:count to a hundred");
    assert!(texts[2].starts_with("assistant:Counting"), "{texts:?}");
    assert_eq!(texts.last().unwrap(), "user:never mind");
}

#[test]
fn a_message_sent_mid_turn_reaches_the_model_after_the_tool() {
    let f = fake(vec![call_reply("call_s", "mcp__glide__slow", "{}"), text_reply("Done, and noted.")]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, true)).unwrap();
    until(&rx, |e| matches!(e, AgentEvent::Ready { .. }));
    session.send("do the slow thing");
    until(&rx, |e| matches!(e, AgentEvent::ToolUse { .. }));
    session.send("also make it blue");
    let evs = until(&rx, is_turn_end);
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: true, .. })));
    let seen = f.seen.lock().unwrap();
    assert_eq!(seen.chats.len(), 2);
    let m = seen.chats[1]["messages"].as_array().unwrap();
    let n = m.len();
    assert_eq!(m[n - 2]["role"], "tool");
    assert_eq!(m[n - 1], json!({"role":"user","content":"also make it blue"}));
}

#[test]
fn a_bad_key_is_a_sign_in_problem() {
    let bad = Reply { status: 401, lines: vec![json!({"error":{"message":"Incorrect API key provided: sk-te***","type":"invalid_request_error"}}).to_string()], pause: Duration::ZERO };
    let f = fake(vec![bad]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, false)).unwrap();
    session.send("hi");
    let evs = until(&rx, is_turn_end);
    let err = evs.iter().find_map(|e| if let AgentEvent::Error(e) = e { Some(e.clone()) } else { None }).expect("an error");
    assert!(err.starts_with("OpenAI refused the API key: Incorrect API key"), "{err}");
    assert!(openai().is_sign_in_problem(&err));
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: false, interrupted: false, .. })));
    assert!(session.is_alive(), "a failed turn keeps the session");
}

#[test]
fn a_tool_call_ollama_cant_parse_is_tried_again_then_explained_to_the_model() {
    let bad = Reply { status: 500, lines: vec![json!({"error":"invalid arguments in call to tool \"mcp__glide__act\": invalid character '}' after top-level value\nrepair failed to produce valid JSON arguments"}).to_string()], pause: Duration::ZERO };
    let f = fake(vec![bad.clone(), bad.clone(), bad, text_reply("Done.")]);
    let mut ep = endpoint(&f.base);
    ep.explain = explain_ollama;
    let (session, rx) = session::start(ep, spec(&f.base, false)).unwrap();
    session.send("make a folder");
    let evs = until(&rx, is_turn_end);
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: true, text, .. }) if text == "Done."), "{evs:?}");
    assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Error(_))), "{evs:?}");
    let seen = f.seen.lock().unwrap();
    assert_eq!(seen.chats.len(), 4);
    let last = seen.chats[3]["messages"].as_array().unwrap().last().unwrap().clone();
    assert!(last["content"].as_str().unwrap().contains("weren't valid JSON"), "{last}");
}

#[test]
fn ollama_not_running_says_how_to_start_it() {
    // A port nothing listens on.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut ep = endpoint(&format!("http://127.0.0.1:{port}"));
    ep.explain = explain_ollama;
    let (session, rx) = session::start(ep, spec("http://127.0.0.1:1", false)).unwrap();
    session.send("hi");
    let evs = until(&rx, is_turn_end);
    let err = evs.iter().find_map(|e| if let AgentEvent::Error(e) = e { Some(e.clone()) } else { None }).expect("an error");
    assert!(err.contains("isn't running") && err.contains("ollama serve"), "{err}");
    assert!(ollama().is_sign_in_problem(&err));
}

/// Answers `/api/version` and `/api/tags` (with `models`) like Ollama, one connection each.
fn fake_ollama(models: Value) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for conn in listener.incoming().map_while(Result::ok) {
            let mut r = BufReader::new(conn.try_clone().unwrap());
            let mut first = String::new();
            r.read_line(&mut first).unwrap();
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap() == 0 || h.trim().is_empty() {
                    break;
                }
            }
            let body = if first.contains("/api/version") { json!({"version":"0.13.0"}) } else { json!({ "models": models }) }.to_string();
            let mut w = conn;
            let _ = write!(w, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    base
}

#[test]
fn ollama_health_tells_not_running_from_no_models_from_ready() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let down = ollama_health_at(&format!("http://127.0.0.1:{port}"));
    assert!(!down.installed && down.version.is_none(), "{down:?}");
    assert!(down.detail.contains("isn't running") || down.detail.contains("isn't installed"), "{down:?}");

    let empty = ollama_health_at(&fake_ollama(json!([])));
    assert!(!empty.installed, "{empty:?}");
    assert_eq!(empty.version.as_deref(), Some("0.13.0"));
    assert!(empty.detail.contains("is running but has no models") && empty.detail.contains("ollama pull"), "{empty:?}");
    assert!(!empty.detail.contains("isn't running"), "{empty:?}");

    let ready = ollama_health_at(&fake_ollama(json!([{"name":"qwen3:8b"}])));
    assert!(ready.installed && ready.version.as_deref() == Some("0.13.0"), "{ready:?}");
    assert!(ready.detail.contains("1 model pulled"), "{ready:?}");
}

fn ndjson(lines: &[Value]) -> Reply {
    Reply { status: 200, lines: lines.iter().map(|l| format!("{l}\n")).collect(), pause: Duration::ZERO }
}

#[test]
fn ollama_wire_warms_the_prompt_then_streams_json_lines() {
    let f = fake(vec![
        ndjson(&[json!({"message":{"role":"assistant","content":"H"},"done":true})]),
        ndjson(&[json!({"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"mcp__glide__look","arguments":{}}}]},"done":false}), json!({"message":{"content":""},"done":true,"done_reason":"stop"})]),
        ndjson(&[json!({"message":{"content":"It's "},"done":false}), json!({"message":{"content":"red."},"done":false}), json!({"message":{"content":""},"done":true})]),
    ]);
    let mut ep = endpoint(&f.base);
    ep.wire = Wire::Ollama;
    ep.url = format!("{}/api/chat", f.base);
    ep.extra.insert("options".into(), json!({"num_ctx": 16384}));
    ep.warm = Some(ep.url.clone());
    let (session, rx) = session::start(ep, spec(&f.base, true)).unwrap();
    until(&rx, |e| matches!(e, AgentEvent::Ready { .. }));
    let t = Instant::now();
    while f.seen.lock().unwrap().chats.is_empty() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    session.send("What colour is it?");
    let evs = until(&rx, is_turn_end);
    assert!(evs.contains(&AgentEvent::TextDelta("It's ".into())));
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: true, text, .. }) if text == "It's red."), "{evs:?}");
    let seen = f.seen.lock().unwrap();
    let (warm, first, second) = (&seen.chats[0], &seen.chats[1], &seen.chats[2]);
    // The warm-up is the real requests' start: same system prompt, same tools, same context size.
    assert_eq!((warm["stream"].as_bool(), warm["options"]["num_predict"].as_u64(), warm["options"]["num_ctx"].as_u64()), (Some(false), Some(1), Some(16384)));
    assert_eq!(warm["messages"][0], first["messages"][0]);
    assert_eq!(warm["tools"], first["tools"]);
    assert_eq!((first["stream"].as_bool(), first["options"]["num_ctx"].as_u64(), first["options"].get("num_predict")), (Some(true), Some(16384), None));
    let m = second["messages"].as_array().unwrap();
    let n = m.len();
    assert_eq!(m[n - 3]["tool_calls"][0]["function"], json!({"name":"mcp__glide__look","arguments":{}}));
    assert_eq!((m[n - 2]["role"].as_str(), m[n - 2]["tool_name"].as_str()), (Some("tool"), Some("mcp__glide__look")));
    assert_eq!(m[n - 1]["images"][0], RED_PNG);
}

#[test]
fn presets() {
    assert_eq!((openai().id(), openrouter().id(), ollama().id()), ("openai", "openrouter", "ollama"));
    assert!(matches!(openrouter().access(), Access::ApiKey { get_key_url: "https://openrouter.ai/keys" }));
    assert_eq!(ollama().access(), Access::Local);
    assert!(openrouter().accepts_any_model() && ollama().accepts_any_model() && !openai().accepts_any_model());
    assert_eq!(crate::resolve_model(&openai(), "sonnet"), "gpt-6.2-sol");
    assert_eq!(crate::resolve_effort(&openai(), Some("max")).as_deref(), Some("low"));
    assert_eq!(crate::resolve_effort(&ollama(), Some("high")), None);
    assert!(openai_reasons("gpt-6-luna") && openai_reasons("gpt-5-mini") && openai_reasons("o4-mini") && !openai_reasons("gpt-4.1-mini") && !openai_reasons("gpt-chat-latest"));
    assert_eq!(openai().tool_note("web_search"), Some("Searching the web"));
}

#[test]
fn ollama_host_like_ollama_reads_it() {
    assert_eq!(base_from(None), "http://127.0.0.1:11434");
    assert_eq!(base_from(Some("0.0.0.0")), "http://127.0.0.1:11434");
    assert_eq!(base_from(Some("0.0.0.0:9999")), "http://127.0.0.1:9999");
    assert_eq!(base_from(Some("http://box.local:8080/")), "http://box.local:8080");
    assert_eq!(base_from(Some("https://ollama.example.com")), "https://ollama.example.com:11434");
}

#[test]
fn the_key_never_reaches_curls_arguments() {
    let mut slow = text_reply("hello");
    slow.pause = Duration::from_millis(300);
    let f = fake(vec![slow]);
    let slot = curl::ChildSlot::default();
    let mut listing = String::new();
    let headers = [("Authorization", "Bearer sk-glide-argv-probe")];
    curl::post_lines(&format!("{}/v1/chat/completions", f.base), &headers, b"{}", &slot, &|| false, |_| {
        if listing.is_empty() {
            // curl is running now: what does the process list show?
            let pid = slot.lock().unwrap().as_ref().map(|c| c.id()).unwrap();
            listing = String::from_utf8(std::process::Command::new("/bin/ps").args(["-o", "args=", "-p", &pid.to_string()]).output().unwrap().stdout).unwrap();
        }
        true
    })
    .unwrap();
    assert!(listing.contains("curl") && listing.contains("-K -"), "{listing}");
    // -q first: the user's ~/.curlrc never applies.
    assert!(listing.starts_with("/usr/bin/curl -q "), "{listing}");
    assert!(!listing.contains("sk-glide-argv-probe"), "{listing}");
    assert_eq!(f.seen.lock().unwrap().auth, ["Bearer sk-glide-argv-probe"]);
}

#[test]
fn kill_mid_answer_ends_without_a_successful_turn() {
    let mut slow = text_reply("a long answer");
    let chunk = json!({"choices":[{"delta":{"content":" more"}}]});
    slow.lines.splice(1..1, std::iter::repeat_n(format!("data: {chunk}\n\n"), 40));
    slow.pause = Duration::from_millis(100);
    let f = fake(vec![slow]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, false)).unwrap();
    session.send("go");
    until(&rx, |e| matches!(e, AgentEvent::TextDelta(_)));
    session.kill();
    let evs = until(&rx, |e| matches!(e, AgentEvent::Exited(_)));
    assert!(!evs.iter().any(|e| matches!(e, AgentEvent::TurnEnd { ok: true, .. })), "{evs:?}");
}

/// The real Ollama with a real model, when it's running here.
/// `GLIDE_TEST_OLLAMA_MODEL=nemotron-3.5-bolt:e4b cargo test -p glide-provider -- --ignored ollama_live`
#[test]
#[ignore]
fn ollama_live_answers_and_calls_a_tool() {
    let model = std::env::var("GLIDE_TEST_OLLAMA_MODEL").unwrap_or_else(|_| OLLAMA_SUGGESTED.into());
    let f = fake(vec![]);
    let p = ollama();
    assert!(p.health().installed, "{}", p.health().detail);
    let mut s = spec(&f.base, true);
    s.model = model;
    s.system_prompt = "You control a Mac through tools. Use the look tool to see the screen before answering.".into();
    let (session, rx) = p.start(s).unwrap();
    until(&rx, |e| matches!(e, AgentEvent::Ready { .. }));
    let t = Instant::now();
    session.send("Is Calculator open? Look first.");
    let evs = until_within(&rx, Duration::from_secs(120), is_turn_end);
    eprintln!("{:?} in {:?}", evs.iter().filter(|e| !matches!(e, AgentEvent::TextDelta(_))).collect::<Vec<_>>(), t.elapsed());
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolUse { name, .. } if name == "mcp__glide__look")));
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: true, .. })));
}

/// The curated OpenRouter models (and the OpenAI ones, as `openai/…`) still exist and take
/// tools and pictures. Network: `cargo test -p glide-provider -- --ignored models_still_exist`
#[test]
#[ignore]
fn models_still_exist_and_take_tools_and_pictures() {
    let out = std::process::Command::new("/usr/bin/curl").args(["-sS", "--max-time", "20", "https://openrouter.ai/api/v1/models"]).output().unwrap();
    let list: Value = serde_json::from_slice(&out.stdout).unwrap();
    let ok = |id: &str| {
        list["data"].as_array().unwrap().iter().any(|m| {
            m["id"] == id
                && m["architecture"]["input_modalities"].as_array().is_some_and(|a| a.contains(&json!("image")))
                && m["supported_parameters"].as_array().is_some_and(|a| a.contains(&json!("tools")))
        })
    };
    let ids: Vec<String> = openrouter().models().into_iter().map(|m| m.id).chain(openai().models().into_iter().map(|m| format!("openai/{}", m.id))).collect();
    let missing: Vec<&String> = ids.iter().filter(|id| !ok(id)).collect();
    assert!(missing.is_empty(), "gone or without tools/pictures: {missing:?}");
}

fn first_error(evs: &[AgentEvent]) -> Option<String> {
    evs.iter().find_map(|e| if let AgentEvent::Error(e) = e { Some(e.clone()) } else { None })
}

fn raw(status: u16, lines: &[&str]) -> Reply {
    Reply { status, lines: lines.iter().map(|l| l.to_string()).collect(), pause: Duration::ZERO }
}

#[test]
fn a_panic_in_the_session_ends_it_instead_of_hanging() {
    let f = fake(vec![]);
    let mut s = spec(&f.base, false);
    s.system_prompt = "glide-test: panic".into();
    let (session, rx) = session::start(endpoint(&f.base), s).unwrap();
    let evs = until(&rx, |e| matches!(e, AgentEvent::Exited(_)));
    assert!(first_error(&evs).is_some_and(|e| e.contains("stopped unexpectedly") && e.contains("test panic")), "{evs:?}");
    assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Ready { .. })));
    assert!(!session.is_alive());
}

#[test]
fn a_session_without_glides_tools_ends_so_it_can_be_started_again() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let f = fake(vec![]);
    let mut s = spec(&f.base, true);
    s.mcp.as_mut().unwrap().url = format!("http://127.0.0.1:{port}/mcp");
    let (session, rx) = session::start(endpoint(&f.base), s).unwrap();
    let evs = until(&rx, |e| matches!(e, AgentEvent::Exited(_)));
    assert!(first_error(&evs).is_some_and(|e| e.contains("Couldn't reach Glide's tools")), "{evs:?}");
    assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Ready { .. })), "{evs:?}");
    assert!(!session.is_alive());
}

#[test]
fn interrupt_cuts_the_wait_before_a_retry() {
    let busy = raw(503, &[r#"{"error":{"message":"overloaded"}}"#]);
    let f = fake(vec![busy.clone(), busy.clone(), busy]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, false)).unwrap();
    until(&rx, |e| matches!(e, AgentEvent::Ready { .. }));
    session.send("hi");
    let t = Instant::now();
    while f.seen.lock().unwrap().chats.is_empty() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(100)); // In the 800 ms wait now.
    let t = Instant::now();
    session.interrupt();
    let evs = until(&rx, is_turn_end);
    assert!(t.elapsed() < Duration::from_millis(400), "interrupt took {:?}", t.elapsed());
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { interrupted: true, .. })), "{evs:?}");
    assert_eq!(f.seen.lock().unwrap().chats.len(), 1, "no retry after the interrupt");
}

#[test]
fn a_stream_that_just_stops_is_tried_again_or_reported() {
    // Nothing at all, then an answer: tried again, quietly.
    let f = fake(vec![raw(200, &[]), text_reply("Here.")]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, false)).unwrap();
    session.send("hi");
    let evs = until(&rx, is_turn_end);
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: true, text, .. }) if text == "Here."), "{evs:?}");
    assert_eq!(f.seen.lock().unwrap().chats.len(), 2);
    // Some text, then nothing: not taken as a finished answer.
    let f = fake(vec![raw(200, &["data: {\"choices\":[{\"delta\":{\"content\":\"Hal\"}}]}\n\n"])]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, false)).unwrap();
    session.send("hi");
    let evs = until(&rx, is_turn_end);
    assert!(first_error(&evs).is_some_and(|e| e.contains("cut off")), "{evs:?}");
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: false, .. })));
}

#[test]
fn output_limits_and_content_filters_are_said() {
    let long = sse(&[json!({"choices":[{"delta":{"content":"Partial"}}]}), json!({"choices":[{"delta":{},"finish_reason":"length"}]})]);
    let filtered = sse(&[json!({"choices":[{"delta":{},"finish_reason":"content_filter"}]})]);
    let f = fake(vec![long, filtered]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, false)).unwrap();
    session.send("write a lot");
    let evs = until(&rx, is_turn_end);
    assert!(first_error(&evs).is_some_and(|e| e.contains("output limit")), "{evs:?}");
    session.send("something else");
    let evs = until(&rx, is_turn_end);
    assert!(first_error(&evs).is_some_and(|e| e.contains("content filter")), "{evs:?}");
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: false, .. })));
}

#[test]
fn a_full_context_drops_the_oldest_turns_and_goes_on() {
    let full = raw(400, &[r#"{"error":{"message":"This model's maximum context length is 128000 tokens.","code":"context_length_exceeded"}}"#]);
    let f = fake(vec![text_reply("one"), text_reply("two"), full, text_reply("three")]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, false)).unwrap();
    for msg in ["first", "second", "third"] {
        session.send(msg);
        let evs = until(&rx, is_turn_end);
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: true, .. })), "{msg}: {evs:?}");
    }
    let seen = f.seen.lock().unwrap();
    let (before, after) = (seen.chats[2]["messages"].as_array().unwrap(), seen.chats[3]["messages"].as_array().unwrap());
    assert!(after.len() < before.len());
    assert!(after[1]["content"].as_str().unwrap().contains("dropped"));
    assert_eq!(after.last().unwrap()["content"], "third");
}

#[test]
fn an_error_in_the_stream_is_tried_again_when_nothing_came_yet() {
    let upstream = raw(200, &["data: {\"error\":{\"message\":\"Provider returned error\",\"code\":502}}\n\n"]);
    let f = fake(vec![upstream, text_reply("Fine.")]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, false)).unwrap();
    session.send("hi");
    let evs = until(&rx, is_turn_end);
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: true, .. })), "{evs:?}");
    assert!(first_error(&evs).is_none());
}

#[test]
fn only_a_bad_key_is_a_key_problem() {
    let st = |c: u16, b: &str| Failure::Status(c, b.to_string());
    let (m, retry) = explain_openai(&st(401, r#"{"error":{"message":"Incorrect API key provided"}}"#), "m");
    assert!(m.contains("refused the API key") && !retry && openai().is_sign_in_problem(&m));
    let (m, _) = explain_openai(&st(403, r#"{"error":{"message":"Country, region, or territory not supported"}}"#), "m");
    assert!(m.contains("refused the request") && !openai().is_sign_in_problem(&m), "{m}");
    let (m, retry) = explain_openai(&st(429, r#"{"error":{"message":"You exceeded your current quota","code":"insufficient_quota"}}"#), "m");
    assert!(m.contains("out of credit") && !retry, "{m}");
    let (m, retry) = explain_openai(&st(429, r#"{"error":{"message":"Rate limit reached"}}"#), "m");
    assert!(m.contains("busy") && retry, "{m}");
    let (m, retry) = explain_openrouter(&st(402, r#"{"error":{"message":"Insufficient credits"}}"#), "m");
    assert!(m.contains("out of credit") && !retry, "{m}");
}

#[test]
fn openrouter_asks_claude_models_to_cache_and_leaves_their_thinking_off() {
    let claude = key_api_extra(Kind::OpenRouter, "anthropic/claude-haiku-5.5", Some("low"), false);
    assert_eq!(claude.get("cache_control"), Some(&json!({"type":"ephemeral"})));
    assert!(claude.get("reasoning").is_none());
    let gpt = key_api_extra(Kind::OpenRouter, "openai/gpt-6-luna", Some("low"), false);
    assert_eq!((gpt.get("cache_control"), gpt.get("reasoning")), (None, Some(&json!({"effort":"low"}))));
    assert_eq!(key_api_extra(Kind::OpenAi, "gpt-6-luna", Some("low"), false).get("reasoning_effort"), Some(&json!("low")));
    assert!(key_api_extra(Kind::OpenAi, "gpt-4.1-mini", Some("low"), false).is_empty());
}

#[test]
fn the_request_log_is_private() {
    // GLIDE_API_LOG can't be set here without racing other tests: check the opener directly.
    let src = include_str!("session.rs");
    let log = &src[src.find("fn log_request").unwrap()..];
    assert!(log[..log.find("\n}\n").unwrap()].contains(".mode(0o600)"));
}

#[test]
fn another_providers_model_name_falls_back_to_the_default() {
    assert_eq!(openrouter().usable_model("sonnet"), openrouter().default_model());
    assert_eq!(openrouter().usable_model("x-ai/some-new-model"), "x-ai/some-new-model");
    assert_eq!(openai().usable_model("gpt-6-luna"), "gpt-6-luna");
}

/// Needs Ollama running with a model pulled.
#[test]
#[ignore]
fn ollama_runs_only_pulled_models() {
    let o = ollama();
    let pulled = o.models();
    assert!(!pulled.is_empty());
    assert_eq!(o.usable_model("sonnet"), o.default_model());
    assert_eq!(o.usable_model(&pulled[0].id), pulled[0].id);
}

#[test]
fn a_tool_call_written_as_text_is_asked_for_again() {
    let f = fake(vec![text_reply("look {\"why\":\"check\"}"), call_reply("call_1", "mcp__glide__look", "{\"why\":\"check\"}"), text_reply("Done.")]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, true)).unwrap();
    session.send("Check the screen.");
    let evs = until(&rx, is_turn_end);
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolUse { name, .. } if name == "mcp__glide__look")), "{evs:?}");
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: true, text, .. }) if text == "Done."), "{evs:?}");
    let seen = f.seen.lock().unwrap();
    let m = seen.chats[1]["messages"].as_array().unwrap();
    assert_eq!(m[m.len() - 2]["content"], "look {\"why\":\"check\"}");
    assert!(m[m.len() - 1]["content"].as_str().unwrap().contains("wrote a tool call as text"));
}

#[test]
fn a_hard_question_makes_claude_think_on_openrouter() {
    // Kept from thinking for speed as the agent; as the expert that's all it's for.
    let model = "anthropic/claude-sonnet-5.5";
    assert!(key_api_extra(Kind::OpenRouter, model, Some("medium"), false).get("reasoning").is_none());
    assert_eq!(key_api_extra(Kind::OpenRouter, model, Some("medium"), true)["reasoning"], json!({ "effort": "medium" }));
}

#[test]
fn plain_words_without_tell_user_still_reach_the_user() {
    // Small local models often answer in plain text: Glide shows only what goes through
    // `tell_user`, so the user saw nothing at all ("Ollama never responds").
    let f = fake(vec![text_reply("It's 69,104.")]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, true)).unwrap();
    until(&rx, |e| matches!(e, AgentEvent::Ready { .. }));
    session.send("What's 1234 × 56?");
    let evs = until(&rx, is_turn_end);
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolUse { name, input, .. } if name == "mcp__glide__tell_user" && input["text"] == "It's 69,104.")), "{evs:?}");
    let calls: Vec<Value> = f.seen.lock().unwrap().mcp.iter().filter(|(m, _)| m == "tools/call").map(|(_, p)| p.clone()).collect();
    assert_eq!(calls, [json!({"name":"tell_user","arguments":{"text":"It's 69,104."}})]);
    session.kill();
}

#[test]
fn words_already_shown_arent_shown_twice() {
    let f = fake(vec![call_reply("c1", "mcp__glide__tell_user", "{\"text\":\"69,104\"}"), text_reply("Done.")]);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, true)).unwrap();
    until(&rx, |e| matches!(e, AgentEvent::Ready { .. }));
    session.send("What's 1234 × 56?");
    until(&rx, is_turn_end);
    let calls = f.seen.lock().unwrap().mcp.iter().filter(|(m, _)| m == "tools/call").count();
    assert_eq!(calls, 1);
    session.kill();
}

/// The words shown to the user over one scripted turn.
fn shown(replies: Vec<Reply>) -> Vec<String> {
    let f = fake(replies);
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, true)).unwrap();
    until(&rx, |e| matches!(e, AgentEvent::Ready { .. }));
    session.send("Go");
    until(&rx, is_turn_end);
    session.kill();
    let seen = f.seen.lock().unwrap();
    seen.mcp.iter().filter(|(m, p)| m == "tools/call" && p["name"] == "tell_user").map(|(_, p)| p["arguments"]["text"].as_str().unwrap_or_default().to_string()).collect()
}

#[test]
fn only_the_closing_words_are_shown_for_the_model() {
    let preamble = || sse(&[json!({"choices":[{"delta":{"content":"Let me look first.","tool_calls":[{"index":0,"id":"c","function":{"name":"mcp__glide__look","arguments":"{}"}}]}}]}), json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})]);
    assert!(shown(vec![preamble(), text_reply("")]).is_empty(), "a preamble isn't the answer");
    assert_eq!(shown(vec![preamble(), text_reply("It's open.")]), ["It's open."]);
    // A call written out as text, tries used up: not something to read out.
    let written = || text_reply("mcp__glide__look({\"why\":\"check\"})");
    assert!(shown(vec![written(), written(), written(), written()]).iter().all(|t| !t.contains("mcp__")));
    // Waiting for an expert's answer: nothing to say yet.
    assert!(shown(vec![text_reply("Waiting.")]).is_empty());
}

#[test]
fn the_same_call_that_gets_somewhere_goes_on() {
    let mut replies: Vec<Reply> = (0..12).map(|_| call_reply("c", "mcp__glide__scroll", "{\"dy\":300}")).collect();
    replies.push(text_reply("At the end."));
    assert_eq!(shown(replies), ["At the end."]);
}

#[test]
fn progress_only_the_picture_shows_goes_on() {
    let mut replies: Vec<Reply> = (0..24).map(|i| call_reply("c", if i % 2 == 0 { "mcp__glide__key" } else { "mcp__glide__screenshot" }, "{}")).collect();
    replies.push(text_reply("Game over."));
    assert_eq!(shown(replies), ["Game over."]);
}

#[test]
fn a_model_that_repeats_itself_is_told_then_stopped() {
    let f = fake((0..12).map(|_| call_reply("c", "mcp__glide__look", "{\"why\":\"again\"}")).collect());
    let (session, rx) = session::start(endpoint(&f.base), spec(&f.base, true)).unwrap();
    until(&rx, |e| matches!(e, AgentEvent::Ready { .. }));
    session.send("Open TextEdit");
    let evs = until(&rx, is_turn_end);
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { ok: false, .. })), "{evs:?}");
    assert!(first_error(&evs).is_some_and(|e| e.contains("kept repeating")), "{evs:?}");
    let seen = f.seen.lock().unwrap();
    assert_eq!(seen.mcp.iter().filter(|(m, _)| m == "tools/call").count(), 8);
    let nudges = seen.chats.last().unwrap()["messages"].as_array().unwrap().iter().filter(|m| m["content"].as_str().is_some_and(|t| t.contains("nothing changed"))).count();
    assert_eq!(nudges, 1, "told once");
    drop(seen);
    session.kill();
}
