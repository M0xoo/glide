//! Rebuilds a watch's timeline from the helper's log (`GLIDE_WATCH_LOG`), to tune the digest
//! on a real watch without watching again.
//!
//!   cargo run -p glide-watch --example replay -- <watch.jsonl> [n-th watch in it, default last] [max chars]

use glide_watch::event::Event;
use glide_watch::Digest;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).expect("usage: replay <watch.jsonl> [watch] [max chars]");
    let text = std::fs::read_to_string(path).expect("reading the log");
    // One run of events per watch: from its `ready` to its `ended`.
    let mut watches: Vec<Vec<Event>> = Vec::new();
    for e in text.lines().filter_map(Event::parse) {
        if matches!(e, Event::Ready { .. }) {
            watches.push(Vec::new());
        }
        if let Some(w) = watches.last_mut() {
            w.push(e);
        }
    }
    let n = args.get(2).and_then(|n| n.parse::<usize>().ok()).unwrap_or(watches.len());
    let max = args.get(3).and_then(|n| n.parse::<usize>().ok()).unwrap_or(usize::MAX);
    let events = watches.get(n.saturating_sub(1)).expect("no such watch in the log");
    let mut d = Digest::default();
    let (mut frames, mut shots, mut last_t) = (0, 0, 0);
    for e in events {
        match e {
            Event::Frame { t, .. } => {
                frames += 1;
                last_t = *t;
            }
            Event::Shot { t, why, lines, .. } => {
                shots += 1;
                d.shot(*t, *why, lines);
            }
            Event::Speech { start, end, text, .. } => d.said(*start, *end, text),
            _ => {}
        }
    }
    let timeline = d.text(max);
    println!("{timeline}");
    let minutes = last_t as f64 / 60_000.0;
    eprintln!(
        "watch {n} of {}: {:.1} min, {frames} frames, {shots} reads, {} scenes, {} pictures, {} phrases, {} chars ({:.0} a minute)",
        watches.len(),
        minutes,
        d.scenes(),
        d.pictures().len(),
        d.phrases(),
        timeline.chars().count(),
        timeline.chars().count() as f64 / minutes.max(0.01)
    );
}
