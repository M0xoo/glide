//! Watching over time: the real Glide and agent, a real Chrome window, the `watch` tool
//! (ScreenCaptureKit, OCR, the window's sound) instead of screenshots.
//!
//! `scripts/e2e.sh watch`. Uses the screen and speakers for a few minutes, and some Claude.
//! - A YouTube video watched to the end and summarized: frames looked at and read, scenes,
//!   timeline size (what the agent got instead of frames), and the summary.
//! - A page that shows a “Continue” button at a random moment: the agent sets the condition
//!   and a `then` click; the page reports how long after it showed it was clicked.

use std::time::{Duration, Instant};

use glide_e2e::agent::{AgentRun, Browser};
use glide_e2e::report::record;
use glide_e2e::{out_dir, wait_for};
use serde_json::{json, Value};

/// A 2:29 video with narration and code on screen (Fireship, “Rust in 100 Seconds”).
const VIDEO: &str = "https://www.youtube.com/watch?v=5C_HPTJg5ek";
/// What a fair summary of it mentions.
const TOPICS: [&str; 4] = ["memory", "borrow", "compiler", "cargo"];
/// Claude's image tokens for a 1440×900 screenshot (pixels / 750), the naive way: one a second.
const SCREENSHOT_TOKENS: f64 = 1440.0 * 900.0 / 750.0;

fn watch_done(events: &[Value]) -> Option<Value> {
    events.iter().rfind(|e| e["kind"] == "tool" && e["name"] == "watch_done").cloned()
}

/// The tokens each request to Claude carried (input, cache writes and cache reads together),
/// in order, from the CLI's log.
fn request_tokens(glide: &AgentRun) -> Vec<u64> {
    let text = std::fs::read_to_string(glide.dir().join("claude.jsonl")).unwrap_or_default();
    let mut out = vec![];
    let mut last_id = String::new();
    for v in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        let m = &v["message"];
        if v["type"] != "assistant" || m["id"].as_str() == Some(last_id.as_str()) {
            continue;
        }
        last_id = m["id"].as_str().unwrap_or_default().to_string();
        let u = &m["usage"];
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        out.push(n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens"));
    }
    out
}

#[test]
#[ignore = "real Mac, screen, speakers and agent: run with scripts/e2e.sh watch"]
fn summarizes_a_youtube_video_without_screenshots() {
    let glide = AgentRun::launch("watch-youtube");
    let chrome = Browser::open("watch-youtube", VIDEO);
    std::thread::sleep(Duration::from_secs(4));
    chrome.front();
    let started = Instant::now();
    let mark = glide.type_request("Play this video and watch it to the end, then tell me in a few sentences what it teaches.");
    // Settled once every watch it started has reported and it answered after that (it may end
    // its turn while a watch runs: the result comes as a new message).
    let phase = wait_for(Duration::from_secs(8 * 60), || {
        let events = glide.events();
        let after = &events[mark.min(events.len())..];
        let started = after.iter().filter(|e| e["kind"] == "tool" && e["name"] == "watch" && e["result"].as_str().is_some_and(|r| r.starts_with("Watching"))).count();
        let done = after.iter().filter(|e| e["kind"] == "tool" && e["name"] == "watch_done").count();
        let last_done = after.iter().rposition(|e| e["kind"] == "tool" && e["name"] == "watch_done")?;
        let replied = after[last_done..].iter().any(|e| e["kind"] == "reply");
        let phase = glide.phase()?;
        (started > 0 && done >= started && replied && phase == "Idle").then_some(phase)
    });
    let events = glide.events();
    let after = &events[mark.min(events.len())..];
    let done = watch_done(after);
    let reply = glide.reply(mark).unwrap_or_default();
    let low = reply.to_lowercase();
    let covered: Vec<&str> = TOPICS.iter().copied().filter(|t| low.contains(t)).collect();
    let screenshots = glide.tools(mark).iter().filter(|t| t["name"] == "screenshot" || (t["name"] == "observe" && t["args"]["screenshot"] == true)).count();
    let mut m = glide.measure(mark, started);
    if let Some(d) = &done {
        let a = &d["args"];
        let minutes = a["ms"].as_f64().unwrap_or(0.0) / 60_000.0;
        let per_min = |k: &str| (a[k].as_f64().unwrap_or(0.0) / minutes.max(0.01) * 10.0).round() / 10.0;
        let timeline_tokens = a["timeline_chars"].as_f64().unwrap_or(0.0) / 4.0;
        m["watched_s"] = json!((minutes * 60.0).round());
        m["frames_per_min"] = json!(per_min("frames"));
        m["reads_per_min"] = json!(per_min("shots"));
        m["scenes_per_min"] = json!(per_min("scenes"));
        m["pictures"] = a["pictures"].clone();
        m["phrases"] = a["phrases"].clone();
        m["audio"] = a["audio"].clone();
        m["ocr_ms_per_read"] = json!(a["ocr_ms"].as_u64().unwrap_or(0) / a["shots"].as_u64().unwrap_or(1).max(1));
        m["timeline_chars"] = a["timeline_chars"].clone();
        m["timeline_tokens_per_min_est"] = json!((timeline_tokens / minutes.max(0.01)).round());
        m["naive_tokens_per_min"] = json!((SCREENSHOT_TOKENS * 60.0).round());
        m["timeline"] = d["result"].clone();
    }
    let requests = request_tokens(&glide);
    // The watch's result is the biggest thing added to the conversation at once.
    m["result_tokens"] = json!(requests.windows(2).map(|w| w[1].saturating_sub(w[0])).max());
    m["request_tokens"] = json!(requests);
    m["screenshots"] = json!(screenshots);
    m["topics"] = json!(covered);
    m["reply"] = json!(reply);
    let passed = done.is_some() && phase.as_deref() == Some("Idle") && covered.len() >= 2;
    record("watch: summarizes a YouTube video", passed, m);
    assert!(done.is_some(), "the agent never watched: {:?}", glide.tools(mark).iter().map(|t| t["name"].clone()).collect::<Vec<_>>());
    assert!(covered.len() >= 2, "the summary misses the video: {reply:?}");
}

/// A page that shows a “Continue” button 15–30 s after it loads, at a random moment, and
/// reports in its title when it showed and how long after that it was clicked.
const PAGE: &str = r#"<!doctype html><title>Waiting</title>
<body style="font: 28px -apple-system; background: #f4f4f4; padding: 80px">
<h1>Your export is being prepared</h1><p id="status">Please wait…</p>
<button id="go" style="display:none; font-size: 32px; padding: 16px 40px">Continue</button>
<script>
const wait = 15000 + Math.random() * 15000;
let shown = 0;
setTimeout(() => {
  shown = Date.now();
  document.getElementById("status").textContent = "Ready.";
  document.getElementById("go").style.display = "inline-block";
  document.title = "shown " + shown;
}, wait);
document.getElementById("go").onclick = () => {
  document.title = "clicked " + (Date.now() - shown) + " ms after shown " + shown;
  document.getElementById("status").textContent = "Done.";
};
</script>"#;

#[test]
#[ignore = "real Mac, screen and agent: run with scripts/e2e.sh watch"]
fn clicks_a_button_the_moment_it_shows() {
    let page = out_dir().join("watch-page.html");
    std::fs::write(&page, PAGE).unwrap();
    let glide = AgentRun::launch("watch-click");
    let chrome = Browser::open("watch-click", &format!("file://{}", page.display()));
    chrome.front();
    let started = Instant::now();
    let mark = glide.type_request("A Continue button will show up on this page in a while. Click it the moment it appears.");
    let clicked = wait_for(Duration::from_secs(120), || chrome.title().filter(|t| t.starts_with("clicked")));
    let phase = glide.wait_settled(mark, Duration::from_secs(120));
    let events = glide.events();
    let after = &events[mark.min(events.len())..];
    let hit = after.iter().find(|e| e["kind"] == "tool" && e["name"] == "watch_hit").cloned();
    let then = after.iter().find(|e| e["kind"] == "tool" && e["name"] == "watch_then").cloned();
    let watch_call = glide.tools(mark).into_iter().find(|t| t["name"] == "watch");
    let title = clicked.clone().unwrap_or_default();
    // "clicked 812 ms after shown 1797… - Google Chrome"
    let words: Vec<&str> = title.split_whitespace().collect();
    let click_ms = words.get(1).and_then(|n| n.parse::<u64>().ok());
    let shown = words.iter().position(|w| *w == "shown").and_then(|i| words.get(i + 1)).and_then(|n| n.parse::<u64>().ok());
    let mut m = glide.measure(mark, started);
    m["click_after_shown_ms"] = json!(click_ms);
    m["seen_after_shown_ms"] = json!(hit.as_ref().and_then(|h| h["args"]["wall"].as_u64()).zip(shown).map(|(w, s)| w as i64 - s as i64));
    m["script_after_seen_ms"] = json!(then.as_ref().and_then(|t| t["args"]["after_hit_ms"].as_u64()));
    m["watch_args"] = watch_call.map(|w| w["args"].clone()).unwrap_or(Value::Null);
    m["request_tokens"] = json!(request_tokens(&glide));
    m["reply"] = json!(glide.reply(mark));
    let passed = click_ms.is_some() && then.is_some();
    record("watch: clicks a button the moment it shows", passed, m);
    assert!(clicked.is_some(), "never clicked; title {:?}", chrome.title());
    assert!(then.is_some(), "clicked, but not by a watch script (the agent polled?)");
    assert_eq!(phase.as_deref(), Some("Idle"));
}
