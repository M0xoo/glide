//! Drive the real engine without the UI: `cargo run -p glide-engine --example headless -- "task" ["interjection after N s" ...]`.
//! Interjections are `SECONDS:TEXT`, e.g. `8:no, use Safari`. Prints the feed as it grows.

#[cfg(target_os = "macos")]
fn main() {
    use glide_core::{FeedKind, Phase};
    use glide_engine::Engine;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    let mut args = std::env::args().skip(1);
    let task = args.next().expect("usage: headless \"task\" [SECONDS:TEXT ...]");
    let mut later: Vec<(u64, String)> = args.filter_map(|a| a.split_once(':').map(|(s, t)| (s.parse().unwrap_or(5), t.to_string()))).collect();
    later.sort_by_key(|l| l.0);

    let seen = Arc::new(Mutex::new(0u64));
    let start = Instant::now();
    let printed = seen.clone();
    let phase = Arc::new(Mutex::new(Phase::Starting));
    let phase_w = phase.clone();
    let desk = Arc::new(glide_desktop::macos::MacDesktop::new());
    let engine = Engine::new(desk, move |snap| {
        let mut last = printed.lock().unwrap();
        let from = *last;
        for item in snap.feed.iter().filter(|i| i.id > from) {
            let tag = match item.kind {
                FeedKind::User => "you ",
                FeedKind::Agent => "glide",
                FeedKind::Action => "  ↳ ",
                FeedKind::Route => "route",
                FeedKind::Notice => "note ",
                FeedKind::Error => "ERROR",
            };
            println!("{:6.1}s {tag} {}", start.elapsed().as_secs_f64(), item.text);
            *last = item.id;
        }
        let mut p = phase_w.lock().unwrap();
        if *p != snap.phase {
            println!("{:6.1}s phase {:?}{}", start.elapsed().as_secs_f64(), snap.phase,
                snap.task.as_ref().map(|t| format!("  plan: {} {:?}", t.title, t.progress())).unwrap_or_default());
            *p = snap.phase.clone();
        }
    })
    .expect("engine");
    engine.start();
    std::thread::sleep(Duration::from_millis(300));
    engine.submit(&task);
    let mut idle_since: Option<Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let t = start.elapsed().as_secs();
        while later.first().is_some_and(|l| l.0 <= t) {
            let (_, text) = later.remove(0);
            engine.submit(&text);
        }
        let p = phase.lock().unwrap().clone();
        let done = matches!(p, Phase::Idle | Phase::Offline { .. }) && later.is_empty();
        idle_since = if done { idle_since.or(Some(Instant::now())) } else { None };
        if idle_since.is_some_and(|i| i.elapsed() > Duration::from_secs(4)) || t > 300 {
            break;
        }
    }
    match engine.snapshot().reply {
        Some(r) => println!("--- answer shown in the panel (Markdown) ---\n{}\n---", r.text),
        None => println!("--- no answer shown (the screen said it) ---"),
    }
    engine.shutdown();
}

#[cfg(not(target_os = "macos"))]
fn main() {}
