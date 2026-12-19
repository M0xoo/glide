//! Vocabulary benchmark scoring: how often screen commands are heard right, per recognizer
//! setup, before and after Glide's vocabulary correction (`glide_core::vocab`).
//!
//! `scripts/vocab-bench.sh` records the corpus (`e2e/vocab/corpus.json`) with several voices,
//! transcribes it every way (`e2e/vocab/bench.swift`) into `target/vocab/results.jsonl`, then
//! runs this. A command is right when every term it names (the app, the label, the key) is in
//! what Glide got.

use std::collections::BTreeMap;

use glide_core::vocab::{correct, Kind, Vocab};
use glide_e2e::report::record;
use serde_json::{json, Value};

fn letters(s: &str) -> String {
    let mut out = String::new();
    for w in s.to_lowercase().split(|c: char| !c.is_alphanumeric() && c != '.') {
        for (i, part) in w.split('.').enumerate() {
            if i > 0 {
                out.push_str("dot");
            }
            out.push_str(part);
        }
    }
    out
}

/// Every term (any of its `|` spellings) is in `text`.
fn right(text: &str, terms: &[Value]) -> bool {
    let got = letters(text);
    terms.iter().all(|t| t.as_str().unwrap_or("").split('|').any(|alt| got.contains(&letters(alt))))
}

/// Whole-utterance readings from per-segment alternatives: the best of each, then each
/// segment's alternatives in turn with the others' best.
fn readings(segments: &[Value]) -> Vec<String> {
    let segs: Vec<Vec<String>> = segments
        .iter()
        .map(|s| s.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default())
        .filter(|s: &Vec<String>| !s.is_empty())
        .collect();
    let best: Vec<String> = segs.iter().map(|s| s[0].clone()).collect();
    let mut out = vec![best.concat()];
    for (i, s) in segs.iter().enumerate() {
        for alt in s.iter().skip(1) {
            let mut r = best.clone();
            r[i] = alt.clone();
            out.push(r.concat());
        }
    }
    out
}

fn base_vocab() -> Vocab {
    let mut v = Vocab::new();
    v.add(Kind::App, glide_desktop::apps::app_names());
    // The corpus's apps, as if installed (this Mac may not have them all).
    v.add(Kind::App, ["TextEdit", "Xcode", "System Settings", "Figma", "Slack", "Calculator", "Spotify", "Notion", "iTerm", "Keynote", "Safari", "Finder"]);
    v.add(Kind::Key, ["escape", "enter", "return", "tab", "space", "delete", "page up", "page down", "up arrow", "down arrow", "left arrow", "right arrow"]);
    v.add(Kind::Command, ["left", "right", "down", "keep going", "finish it", "scroll down", "scroll up", "go back", "select all", "zoom in", "zoom out", "close this tab"]);
    // Names Glide heard ahead of time (glide_core::soundalike): `glide-voice --hear-names` output.
    if let Ok(path) = std::env::var("GLIDE_BENCH_HEARD") {
        let words: std::collections::HashSet<String> = std::fs::read_to_string("/usr/share/dict/words").unwrap().lines().map(str::to_lowercase).collect();
        let mut heard = glide_core::soundalike::Heard::default();
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let Ok(e) = serde_json::from_str::<Value>(line) else { continue };
            let said = e["said"].as_str().unwrap_or_default();
            let name = said.split_once(' ').map_or("", |(_, n)| n).trim_end_matches('.');
            let segs: Vec<Vec<String>> = serde_json::from_value(e["segs"].clone()).unwrap_or_default();
            heard.add(name, &glide_core::soundalike::heard_forms(&segs), |w| glide_core::soundalike::is_english(w, |x| words.contains(x)));
        }
        println!("self-heard pairs: {:?}", heard.pairs());
        v.add_learned(heard.pairs());
    }
    v
}

#[test]
#[ignore = "needs target/vocab/results.jsonl: run scripts/vocab-bench.sh"]
fn score_vocabulary_benchmark() {
    let root = glide_e2e::root();
    let corpus: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(root.join("e2e/vocab/corpus.json")).unwrap()).unwrap();
    let by_id: BTreeMap<String, &Value> = corpus.iter().map(|c| (c["id"].as_str().unwrap().to_string(), c)).collect();
    let results = std::fs::read_to_string(root.join("target/vocab/results.jsonl")).expect("run scripts/vocab-bench.sh first");
    let base = base_vocab();
    // config+noise → (n, raw right, best-only corrected right, n-best corrected right, made worse,
    // ms, changed into something else that's still wrong)
    let mut table: BTreeMap<String, [f64; 7]> = BTreeMap::new();
    let mut misses: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in results.lines() {
        let Ok(r) = serde_json::from_str::<Value>(line) else { continue };
        let item = by_id[r["id"].as_str().unwrap()];
        let terms = item["terms"].as_array().unwrap();
        let mut vocab = base.clone();
        vocab.add(Kind::Label, item["screen"].as_array().unwrap().iter().filter_map(|s| s.as_str()));
        let hyps = readings(r["segments"].as_array().map(Vec::as_slice).unwrap_or_default());
        let raw = r["text"].as_str().unwrap_or("").to_string();
        let top = correct(&hyps[..1.min(hyps.len())], &vocab).text;
        let nbest = correct(&hyps, &vocab).text;
        let key = format!("{} {}", r["config"].as_str().unwrap(), if r["noise"].is_null() { "clean".into() } else { format!("snr{}", r["noise"]) });
        let row = table.entry(key.clone()).or_default();
        let (a, b, c) = (right(&raw, terms), right(&top, terms), right(&nbest, terms));
        row[0] += 1.0;
        row[1] += a as u8 as f64;
        row[2] += b as u8 as f64;
        row[3] += c as u8 as f64;
        row[4] += (a && !c) as u8 as f64;
        row[5] += r["ms"].as_f64().unwrap_or(0.0);
        let changed = |x: &str| x.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
        let wrong_fix = !c && changed(&nbest) != changed(&raw);
        row[6] += wrong_fix as u8 as f64;
        if wrong_fix {
            misses.entry(format!("{key} WRONG FIX")).or_default().push(format!("{} [{}] heard {:?} → {:?}", item["say"], r["voice"].as_str().unwrap_or(""), raw, nbest));
        }
        if a && !c {
            misses.entry(format!("{key} MADE WORSE")).or_default().push(format!("{} [{}] heard {:?} → {:?}", item["say"], r["voice"].as_str().unwrap_or(""), raw, nbest));
        }
        if !c {
            misses.entry(key).or_default().push(format!("{} [{}] heard {:?} → {:?}", item["say"], r["voice"].as_str().unwrap_or(""), raw, nbest));
        }
    }
    println!("{:<24} {:>5} {:>8} {:>10} {:>10} {:>6} {:>9} {:>7}", "setup", "n", "raw", "corrected", "+n-best", "worse", "wrong fix", "ms");
    for (k, r) in &table {
        let pct = |x: f64| format!("{:.1}%", 100.0 * x / r[0]);
        println!("{:<24} {:>5} {:>8} {:>10} {:>10} {:>6} {:>9} {:>7.0}", k, r[0], pct(r[1]), pct(r[2]), pct(r[3]), r[4], r[6], r[5] / r[0]);
        record(
            &format!("vocab: {k}"),
            true,
            json!({ "n": r[0], "raw": r[1] / r[0], "corrected": r[2] / r[0], "nbest": r[3] / r[0], "worse": r[4], "wrong_fix": r[6], "ms": r[5] / r[0] }),
        );
    }
    // A lone direction mid-game, routed as Glide routes it: the best reading if it's a direction,
    // else one of the others that is.
    let mut arrows: BTreeMap<String, (u32, u32, Vec<String>)> = BTreeMap::new();
    for line in results.lines() {
        let Ok(r) = serde_json::from_str::<Value>(line) else { continue };
        let said = r["said"].as_str().unwrap_or("");
        if !matches!(said, "up" | "down" | "left" | "right") {
            continue;
        }
        let key = format!("{} {}", r["config"].as_str().unwrap(), if r["noise"].is_null() { "clean".into() } else { format!("snr{}", r["noise"]) });
        let hyps = readings(r["segments"].as_array().map(Vec::as_slice).unwrap_or_default());
        let pressed = hyps.iter().find_map(|h| glide_core::spoken_arrows(h)).unwrap_or_default();
        let row = arrows.entry(key).or_default();
        row.0 += 1;
        if pressed == [said] {
            row.1 += 1;
        } else {
            row.2.push(format!("{said} [{}] heard {:?}", r["voice"].as_str().unwrap_or(""), hyps));
        }
    }
    for (k, (n, ok, missed)) in &arrows {
        println!("arrows mid-game, {k}: {ok}/{n} pressed the key said; missed: {missed:?}");
        record(&format!("vocab arrows: {k}"), true, json!({ "n": n, "pressed": ok }));
    }
    for (k, m) in &misses {
        println!("\n--- {k}: {} misses", m.len());
        for x in m.iter().take(std::env::var("VOCAB_MISSES").ok().and_then(|n| n.parse().ok()).unwrap_or(14)) {
            println!("  {x}");
        }
    }
}
