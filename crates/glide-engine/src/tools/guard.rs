//! Deletions are asked about by rule, not left to the model. Before an `act` batch presses a
//! shortcut that deletes (Move to Trash, Empty Trash, Delete Immediately), Glide asks the user
//! itself, unless they approved a confirmation moments ago.

use glide_core::Risk;
use glide_desktop::Action;

/// An approval this recent covers the next guarded action (the model asked, then acts).
pub const APPROVAL_COVERS_MS: u64 = 60_000;

/// What the batch would delete, as the question to ask, and how risky it is.
pub fn deletion(actions: &[Action]) -> Option<(&'static str, Risk)> {
    actions.iter().find_map(|a| match a {
        Action::Key { combo } => deleting_shortcut(combo),
        _ => None,
    })
}

/// Does an approval (when, how risky the confirmed action was) cover a guarded action of `risk`
/// now? Only a recent one, and a "normal" approval (which goes ahead by itself when the
/// countdown runs out, with no click from the user) never covers an action that can't be undone.
pub fn covered(approved: Option<(u64, Risk)>, now_ms: u64, risk: Risk) -> bool {
    approved.is_some_and(|(at, approved_risk)| {
        now_ms.saturating_sub(at) < APPROVAL_COVERS_MS && (approved_risk == Risk::High || risk == Risk::Normal)
    })
}

fn deleting_shortcut(combo: &str) -> Option<(&'static str, Risk)> {
    let mut keys: Vec<&str> = combo
        .split(['+', '-', ' '])
        .filter(|k| !k.is_empty())
        .map(|k| match k.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "⌘" | "meta" | "super" => "cmd",
            "alt" | "opt" | "option" | "⌥" => "alt",
            "shift" | "⇧" => "shift",
            "backspace" | "delete" | "del" | "⌫" => "delete",
            _ => "other",
        })
        .collect();
    keys.sort_unstable();
    keys.dedup();
    match keys.as_slice() {
        ["cmd", "delete"] => Some(("Move the selected items to the Trash", Risk::Normal)),
        ["cmd", "delete", "shift"] => Some(("Empty the Trash (this can't be undone)", Risk::High)),
        ["alt", "cmd", "delete"] => Some(("Delete the selected items immediately (this can't be undone)", Risk::High)),
        ["alt", "cmd", "delete", "shift"] => Some(("Empty the Trash without asking (this can't be undone)", Risk::High)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: &str) -> Vec<Action> {
        vec![Action::Key { combo: c.into() }]
    }

    #[test]
    fn delete_shortcuts_are_caught_however_they_are_written() {
        assert_eq!(deletion(&key("cmd+backspace")).map(|d| d.1), Some(Risk::Normal));
        assert_eq!(deletion(&key("Command+Delete")).map(|d| d.1), Some(Risk::Normal));
        assert_eq!(deletion(&key("shift+cmd+backspace")).map(|d| d.1), Some(Risk::High));
        assert_eq!(deletion(&key("cmd+alt+delete")).map(|d| d.1), Some(Risk::High));
    }

    #[test]
    fn ordinary_editing_keys_pass() {
        for c in ["backspace", "cmd+z", "cmd+a", "alt+backspace", "shift+delete", "cmd+n"] {
            assert_eq!(deletion(&key(c)), None, "{c}");
        }
        assert_eq!(deletion(&[Action::Type { text: "cmd+backspace".into() }]), None);
    }

    #[test]
    fn a_countdown_approval_never_covers_what_cant_be_undone() {
        let now = 100_000;
        assert!(covered(Some((now - 5_000, Risk::Normal)), now, Risk::Normal));
        assert!(!covered(Some((now - 5_000, Risk::Normal)), now, Risk::High), "nobody clicked yes");
        assert!(covered(Some((now - 5_000, Risk::High)), now, Risk::High));
        assert!(!covered(Some((now - APPROVAL_COVERS_MS, Risk::High)), now, Risk::High), "too long ago");
        assert!(!covered(None, now, Risk::Normal));
    }
}
