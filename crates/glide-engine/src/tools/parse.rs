//! Tool arguments (JSON from the model) → desktop actions. Forgiving about shape, strict
//! about meaning: a bad action is reported with its index instead of guessed.

use glide_core::Point;
use glide_desktop::{Action, Button, Target};
use serde_json::Value;

pub fn actions(args: &Value) -> Result<Vec<Action>, String> {
    let list = args["actions"].as_array().ok_or("`actions` must be a list")?;
    if list.is_empty() {
        return Err("`actions` is empty".into());
    }
    list.iter()
        .enumerate()
        .filter(|(_, a)| looks_at(a).is_none())
        .map(|(i, a)| action(a).map_err(|e| format!("action {}: {e}", i + 1)))
        .collect()
}

/// A look at the screen put in the batch (`{"do": "screenshot"}`, `{"do": "observe"}`): not an
/// action, but what the model wants back after the actions. Rejecting it cost a round trip to
/// the model (~1.3 s) for nothing. `Some(true)` for a screenshot.
pub fn looks_at(a: &Value) -> Option<bool> {
    match a["do"].as_str()?.trim() {
        "screenshot" | "take_screenshot" => Some(true),
        "observe" => Some(false),
        _ => None,
    }
}

/// Does the batch ask for the screen's elements (`{"do": "observe"}`)?
pub fn wants_observation(args: &Value) -> bool {
    args["actions"].as_array().is_some_and(|l| l.iter().any(|a| looks_at(a) == Some(false)))
}

/// Does the batch end with a look at the screen, and with a screenshot?
pub fn wants_screenshot(args: &Value) -> bool {
    args["actions"].as_array().is_some_and(|l| l.iter().any(|a| looks_at(a) == Some(true)))
}

pub fn action(a: &Value) -> Result<Action, String> {
    let kind = a["do"].as_str().or_else(|| a["type"].as_str()).ok_or("missing \"do\"")?;
    // A stray character from the model ("type,") shouldn't fail a whole batch.
    let kind = kind.trim().trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    let text = |k: &str| a[k].as_str().map(str::to_string).ok_or(format!("{kind} needs \"{k}\""));
    let id = || a["id"].as_u64().map(|i| i as u32).ok_or(format!("{kind} needs \"id\""));
    Ok(match kind {
        "click" | "double_click" | "right_click" => Action::Click {
            target: target(a).ok_or("click needs \"id\" or \"x\"/\"y\"")?,
            button: if kind == "right_click" || a["button"] == "right" { Button::Right } else { Button::Left },
            count: if kind == "double_click" { 2 } else { a["count"].as_u64().unwrap_or(1).clamp(1, 3) as u8 },
        },
        "press" => Action::Press { id: id()? },
        "type" => Action::Type { text: text("text")? },
        "key" | "keys" | "hotkey" => Action::Key { combo: a["keys"].as_str().or(a["key"].as_str()).ok_or("key needs \"keys\"")?.to_string() },
        "scroll" => Action::Scroll { at: target(a), dx: a["dx"].as_f64().unwrap_or(0.0), dy: a["dy"].as_f64().unwrap_or(400.0) },
        "set_value" => Action::SetValue { id: id()?, text: text("text")? },
        "focus" => Action::Focus { id: id()? },
        "drag" => Action::Drag {
            from: target(&a["from"]).ok_or("drag needs \"from\"")?,
            to: target(&a["to"]).ok_or("drag needs \"to\"")?,
        },
        "move" | "hover" => Action::MovePointer { to: target(a).ok_or("move needs \"id\" or \"x\"/\"y\"")? },
        "open_url" => Action::OpenUrl { url: text("url")? },
        "open_app" => Action::OpenApp { name: text("name")? },
        "wait" => Action::Wait { ms: a["ms"].as_u64().unwrap_or(500) },
        // {"do": "left"}, {"do": "cmd+t"}: a key named as the action.
        other if other.chars().count() > 1 && glide_desktop::keys::parse(other).is_ok() => Action::Key { combo: other.to_string() },
        other => return Err(format!("unknown action \"{other}\"")),
    })
}

fn target(v: &Value) -> Option<Target> {
    if let Some(id) = v["id"].as_u64() {
        return Some(Target::Element(id as u32));
    }
    Some(Target::Point(Point { x: v["x"].as_f64()?, y: v["y"].as_f64()? }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_look_at_the_screen_in_a_batch_comes_back_after_it() {
        let args = serde_json::json!({ "actions": [{ "do": "key", "keys": "return" }, { "do": "screenshot" }] });
        assert_eq!(actions(&args).unwrap().len(), 1, "the screenshot isn't an action");
        assert!(wants_screenshot(&args));
        let observe = serde_json::json!({ "actions": [{ "do": "key", "keys": "return" }, { "do": "observe" }] });
        assert_eq!(actions(&observe).unwrap().len(), 1);
        assert!(!wants_screenshot(&observe), "an observation comes back anyway");
    }

    #[test]
    fn a_key_named_as_the_action_is_that_key() {
        assert_eq!(action(&json!({"do": "left"})).unwrap(), Action::Key { combo: "left".into() });
        assert_eq!(action(&json!({"do": "cmd+t"})).unwrap(), Action::Key { combo: "cmd+t".into() });
        assert!(action(&json!({"do": "frobnicate"})).is_err());
    }

    #[test]
    fn a_stray_character_in_the_action_name_is_forgiven() {
        let a = action(&serde_json::json!({"do": "type,", "text": "hi"})).unwrap();
        assert_eq!(a, Action::Type { text: "hi".into() });
    }

    #[test]
    fn parses_a_typical_batch() {
        let a = actions(&json!({"actions": [
            {"do":"click","id":7},
            {"do":"type","text":"hello"},
            {"do":"key","keys":"return"},
            {"do":"right_click","x":10,"y":20.5},
            {"do":"scroll","dy":-300},
            {"do":"drag","from":{"id":1},"to":{"x":5,"y":6}},
        ]}))
        .unwrap();
        assert_eq!(a[0], Action::Click { target: Target::Element(7), button: Button::Left, count: 1 });
        assert_eq!(a[2], Action::Key { combo: "return".into() });
        assert_eq!(a[3], Action::Click { target: Target::Point(Point { x: 10.0, y: 20.5 }), button: Button::Right, count: 1 });
        assert_eq!(a[4], Action::Scroll { at: None, dx: 0.0, dy: -300.0 });
        assert!(matches!(a[5], Action::Drag { from: Target::Element(1), .. }));
    }

    #[test]
    fn errors_name_the_bad_action() {
        let e = actions(&json!({"actions":[{"do":"type","text":"a"},{"do":"click"}]})).unwrap_err();
        assert_eq!(e, "action 2: click needs \"id\" or \"x\"/\"y\"");
        assert!(actions(&json!({"actions":[{"do":"fly"}]})).unwrap_err().contains("unknown action"));
        assert!(actions(&json!({})).is_err());
    }
}
