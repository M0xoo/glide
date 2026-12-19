//! Playing a game by voice: the real Glide, the real agent, a real web game (2048 at
//! play2048.co) in a Chrome window of its own, and words said into the mic (`say` recordings
//! fed into the mic signal).
//!
//! `scripts/e2e.sh game`. Measures what the user feels: from the end of their words to
//! Glide's first key. "down" and "right arrow" said alone are arrow keys, pressed without a
//! trip to the model; "keep going" has the agent play on until the game is over (or won),
//! without stopping to ask. A whole game takes 10–25 minutes and some Claude usage.

use std::time::{Duration, Instant};

use glide_e2e::agent::{AgentRun, Browser};
use glide_e2e::report::record;
use serde_json::json;

const GAME: Duration = Duration::from_secs(30 * 60);

#[test]
#[ignore = "real Mac, mic and agent: run with scripts/e2e.sh game"]
fn plays_2048_by_voice_to_the_end() {
    // The room is left out: someone talking nearby would make this a test of the room. (How
    // Glide copes with that is the voice suite's job.)
    let glide = AgentRun::launch_voice("2048", true);
    let chrome = Browser::open("2048", "https://play2048.co");
    std::thread::sleep(Duration::from_secs(5));
    chrome.front();
    let started = Instant::now();

    // Arrow keys said alone: pressed at once, no model in the way.
    let mut arrows = vec![];
    for (said, key) in [("down", "down"), ("right arrow", "right"), ("left", "left"), ("right", "right")] {
        chrome.front();
        let (mark, spoke) = glide.say(said);
        let first = glide.first_action(mark, Duration::from_secs(20));
        let heard = glide.submitted(mark);
        let (what, at) = first.unwrap_or_else(|| panic!("nothing happened after “{said}”; heard {heard:?}"));
        let ms = at.saturating_sub(spoke);
        let agent_tools = glide.tools(mark).iter().filter(|t| t["name"] != "keys").count();
        arrows.push(json!({ "said": said, "heard": heard, "did": what, "ms": ms, "agent_tools": agent_tools }));
        assert!(what.to_lowercase().contains(key), "“{said}” (heard {heard:?}) did {what}");
        assert_eq!(agent_tools, 0, "“{said}” went to the agent instead of straight to the key");
        std::thread::sleep(Duration::from_millis(1500));
    }

    // "keep going": the agent plays on until the game ends.
    chrome.front();
    let (mark, spoke) = glide.say("keep going");
    let first = glide.first_action(mark, Duration::from_secs(90));
    let first_ms = first.as_ref().map(|(_, at)| at.saturating_sub(spoke));
    let phase = glide.wait_settled(mark, GAME);
    let events = glide.events();
    let after = &events[mark.min(events.len())..];
    let keys = after.iter().filter(|e| e["kind"] == "action" && e["what"].as_str().is_some_and(|w| w.starts_with("Key"))).count();
    let asked = after.iter().filter(|e| e["kind"] == "review").count();
    let reply = glide.reply(mark).unwrap_or_default();
    let low = reply.to_lowercase();
    let ended = ["game over", "no moves", "no more moves", "won", "2048"].iter().any(|w| low.contains(w));
    let passed = phase.as_deref() == Some("Idle") && ended && asked == 0;
    let mut m = glide.measure(mark, started);
    m["arrows"] = json!(arrows);
    m["keep_going_first_action_ms"] = json!(first_ms);
    m["keep_going_heard"] = json!(glide.submitted(mark));
    m["moves"] = json!(keys);
    m["questions"] = json!(asked);
    m["reply"] = json!(reply);
    record("game: plays 2048 by voice to the end", passed, m);
    glide.assert_no_stray_submits();
    assert!(first.is_some(), "the agent never started after “keep going”");
    assert_eq!(asked, 0, "it stopped to ask instead of playing on");
    assert!(ended, "it stopped before the game ended: {reply:?} after {keys} moves");
    assert_eq!(phase.as_deref(), Some("Idle"));
}
