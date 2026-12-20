//! The models agy offers this account, for the Model sheet: one row per model, its efforts
//! (`gemini-helium-low`, `-medium`, …) folded into Glide's effort setting.
//!
//! Kept in memory: every session's `session/new` lists them (free, fresh), and `agy models`
//! (a second or two) refreshes them on a thread of its own when they're older than [`TTL`].
//! Until either has answered, the models agy 1.6 offers a Google AI plan.

use super::acp::strip_effort;
use crate::ModelInfo;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const TTL: Duration = Duration::from_secs(6 * 3600);

/// Known models, fastest first (measured: time to a first tool call on a small task), with
/// their notes. The first takes pictures (it answers the watch's quick looks).
const KNOWN: [(&str, &str, &str); 6] = [
    ("gemini-helium", "Gemini Helium", "fastest"),
    ("gemini-4-hydrogen", "Gemini Hydrogen", "fast"),
    ("gemini-4-carbon", "Gemini Carbon", "balanced"),
    ("gemini-4-neon", "Gemini Neon", "smartest"),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5", "Claude"),
    ("claude-opus-5-5", "Claude Opus 5.5", "Claude, smartest"),
];

struct Cache {
    at: Option<Instant>,
    offered: Vec<(String, String)>,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache { at: None, offered: Vec::new() });
static REFRESHING: AtomicBool = AtomicBool::new(false);

/// What a session (or `agy models`) just said agy offers, as (id, name).
pub fn remember(offered: &[(String, String)]) {
    if offered.is_empty() {
        return;
    }
    let mut c = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    c.at = Some(Instant::now());
    c.offered = offered.to_vec();
}

/// The model ids agy offered last (with their efforts), empty before it said.
pub fn offered_ids() -> Vec<String> {
    CACHE.lock().unwrap_or_else(|p| p.into_inner()).offered.iter().map(|(id, _)| id.clone()).collect()
}

/// The Model sheet's rows. Never waits: a stale list starts `refresh` on a thread of its own.
pub fn models(refresh: impl FnOnce() -> Option<Vec<(String, String)>> + Send + 'static) -> Vec<ModelInfo> {
    let (stale, offered) = {
        let c = CACHE.lock().unwrap_or_else(|p| p.into_inner());
        (c.at.is_none_or(|t| t.elapsed() > TTL), c.offered.clone())
    };
    if stale && !REFRESHING.swap(true, Ordering::AcqRel) {
        std::thread::spawn(move || {
            if let Some(list) = refresh() {
                remember(&list);
            }
            REFRESHING.store(false, Ordering::Release);
        });
    }
    rows_or_known(&offered)
}

fn rows_or_known(offered: &[(String, String)]) -> Vec<ModelInfo> {
    let rows = rows(offered);
    if rows.is_empty() {
        KNOWN.iter().map(|(id, label, note)| ModelInfo::new(id, label, note)).collect()
    } else {
        rows
    }
}

/// One row per model, known ones in [`KNOWN`]'s order, new ones after. Orchestrators (a planner
/// handing work to another model) are left out: slow, and not one model.
pub fn rows(offered: &[(String, String)]) -> Vec<ModelInfo> {
    let mut rows: Vec<ModelInfo> = Vec::new();
    for (id, name) in offered {
        let base = strip_effort(id);
        if base.contains("orchestrator") || rows.iter().any(|r| r.id == base) {
            continue;
        }
        let known = KNOWN.iter().find(|(k, _, _)| *k == base);
        // "Gemini Neon (High)" names the model at one effort.
        let label = name.rsplit_once(" (").map_or(name.as_str(), |(l, _)| l).trim();
        let label = if label.is_empty() { known.map_or(base, |k| k.1) } else { label };
        rows.push(ModelInfo::new(base, label, known.map_or("", |k| k.2)));
    }
    let rank = |id: &str| KNOWN.iter().position(|(k, _, _)| *k == id).unwrap_or(KNOWN.len());
    rows.sort_by_key(|r| rank(&r.id)); // Stable: new models keep agy's order.
    rows
}

/// `agy models` output: `<id>\t<name>` per line, after a "Fetching…" line.
pub fn parse_list(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(id, name)| (id.trim().to_string(), name.trim().to_string()))
        .filter(|(id, _)| !id.is_empty() && !id.contains(' '))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTED: &str = "Fetching available models...\ngemini-4-neon-high\tGemini Neon (High)\ngemini-4-neon-xhigh\tGemini Neon (XHigh)\ngemini-4-neon-low\tGemini Neon (Low)\ngemini-4-carbon-low\tGemini Carbon (Low)\ngemini-helium-high\tGemini Helium (High)\ngemini-helium-low\tGemini Helium (Low)\ngemini-4-hydrogen-low\tGemini Hydrogen (Low)\ngemini-pro-orchestrator\tOrchestrator (Carbon)\nclaude-opus-5-5-low\tClaude Opus 5.5 (Low)\nclaude-sonnet-5-5-low\tClaude Sonnet 5.5 (Low)\ngemini-5-zinc-low\tGemini Zinc (Low)\n";

    #[test]
    fn one_row_per_model_fastest_first_new_ones_last() {
        let offered = parse_list(LISTED);
        assert_eq!(offered[0], ("gemini-4-neon-high".to_string(), "Gemini Neon (High)".to_string()));
        assert_eq!(offered.len(), 11);
        let r = rows(&offered);
        let ids: Vec<&str> = r.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["gemini-helium", "gemini-4-hydrogen", "gemini-4-carbon", "gemini-4-neon", "claude-sonnet-5-5", "claude-opus-5-5", "gemini-5-zinc"]);
        assert_eq!(r[0], ModelInfo::new("gemini-helium", "Gemini Helium", "fastest"));
        assert_eq!(r[6], ModelInfo::new("gemini-5-zinc", "Gemini Zinc", ""));
        assert!(parse_list("Fetching available models...\nerror: not signed in\n").is_empty());
    }

    #[test]
    fn before_agy_answers_the_known_models_show() {
        let known = rows_or_known(&[]);
        assert_eq!(known[0], ModelInfo::new("gemini-helium", "Gemini Helium", "fastest"));
        assert_eq!(known.len(), KNOWN.len());
        assert_eq!(rows_or_known(&parse_list(LISTED)).len(), 7);
    }
}
