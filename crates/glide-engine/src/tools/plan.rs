//! plan, switch_task, finish_task: the task stack the user sees.

use crate::inner::Inner;
use glide_core::{FeedKind, Step, StepStatus};
use glide_mcp::ToolOutput;
use serde_json::Value;

pub fn plan(inner: &Inner, args: &Value) -> ToolOutput {
    let title = args["title"].as_str().map(str::to_string);
    let steps = args["steps"].as_array().map(|list| {
        list.iter()
            .filter_map(|s| {
                let text = s["text"].as_str().or_else(|| s.as_str())?.trim();
                (!text.is_empty()).then(|| Step { text: text.into(), status: StepStatus::parse(s["status"].as_str().unwrap_or("pending")) })
            })
            .collect()
    });
    let facts = args["facts"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect())
        .unwrap_or_default();
    inner.update(|s| {
        s.stack.set_plan(title, steps, facts);
    });
    ToolOutput::text("Plan updated.")
}

pub fn switch_task(inner: &Inner, args: &Value) -> ToolOutput {
    let Some(title) = args["title"].as_str().map(str::trim).filter(|t| !t.is_empty()) else {
        return ToolOutput::error("switch_task needs a title");
    };
    let parked = inner.update(|s| {
        let parked = s.stack.push(title.to_string()).map(|t| t.resume_line());
        s.feed.push(FeedKind::Route, format!("Switched to “{title}”{}", parked.as_ref().map(|p| format!("; parked {p}")).unwrap_or_default()));
        parked
    });
    ToolOutput::text(match parked {
        Some(p) => format!("Parked {p}. Now on “{title}”. Call finish_task when it's done to go back."),
        None => format!("Now on “{title}”."),
    })
}

pub fn finish_task(inner: &Inner, args: &Value) -> ToolOutput {
    let summary = args["summary"].as_str().unwrap_or_default().trim().to_string();
    let resumed = inner.update(|s| {
        let finished = s.stack.current().map(|t| t.title.clone());
        let resumed = s.stack.finish().map(|t| t.resume_line());
        if let Some(f) = finished {
            s.feed.push(FeedKind::Route, format!("Finished “{f}”{}", if summary.is_empty() { String::new() } else { format!(": {summary}") }));
        }
        if let Some(r) = &resumed {
            s.feed.push(FeedKind::Route, format!("Back to {r}"));
        }
        resumed
    });
    ToolOutput::text(match resumed {
        Some(r) => format!("Back to {r}. The screen has changed since: observe before acting."),
        None => "Done. No parked tasks.".into(),
    })
}
