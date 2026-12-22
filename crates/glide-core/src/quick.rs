//! Small things said on their own that need no model: "scroll down", "close this tab". Done here
//! by rules, at once, as opening an app is ([`crate::open_app`]); anything more goes to the agent.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quick {
    ScrollDown,
    ScrollUp,
    /// In a browser only (the caller checks): elsewhere ⌘W is the window.
    CloseTab,
}

const LEAD: &[&str] = &["ok", "okay", "please", "now", "so", "just", "and", "then", "yeah", "yes"];
const TAIL: &[&str] = &["please", "now", "thanks"];

/// The quick thing `text` asks for, when that's all it asks.
pub fn quick(text: &str) -> Option<Quick> {
    let lower = text.to_lowercase();
    let mut w: Vec<&str> = lower.split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | '!')).filter(|w| !w.is_empty()).collect();
    let lead = w.iter().take_while(|x| LEAD.contains(x)).count();
    w.drain(..lead);
    while w.last().is_some_and(|x| TAIL.contains(x)) {
        w.pop();
    }
    match w.join(" ").as_str() {
        "scroll down" | "scroll down a bit" | "scroll down more" => Some(Quick::ScrollDown),
        "scroll up" | "scroll up a bit" | "scroll up more" => Some(Quick::ScrollUp),
        "close this tab" | "close the tab" => Some(Quick::CloseTab),
        _ => None,
    }
}

impl Quick {
    /// Its name among what Glide can open: [`quick`] reads it back.
    pub fn name(self) -> &'static str {
        match self {
            Quick::ScrollDown => "scroll down",
            Quick::ScrollUp => "scroll up",
            Quick::CloseTab => "close this tab",
        }
    }

    /// What Glide did, in its note to the agent.
    pub fn done(self) -> &'static str {
        match self {
            Quick::ScrollDown => "scrolled down",
            Quick::ScrollUp => "scrolled up",
            Quick::CloseTab => "closed the tab in front",
        }
    }
}

/// Whether the app called this has tabs that ⌘W closes one at a time, sites in them.
pub fn is_browser(app: &str) -> bool {
    // As accessibility names them: Chrome is "Chrome" there, "Google Chrome" on disk.
    const BROWSERS: &[&str] = &["chrome", "safari", "firefox", "arc", "edge", "brave", "brave browser", "chromium", "opera", "vivaldi", "orion", "zen", "dia", "comet"];
    let low = app.to_lowercase();
    let name = low.trim_start_matches("google ").trim_start_matches("microsoft ");
    let name = [" beta", " canary", " dev", " nightly", " technology preview"].iter().find_map(|v| name.strip_suffix(v)).unwrap_or(name);
    BROWSERS.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_said_on_its_own() {
        assert_eq!(quick("Okay, scroll down."), Some(Quick::ScrollDown));
        assert_eq!(quick("Scroll up, please"), Some(Quick::ScrollUp));
        assert_eq!(quick("close this tab"), Some(Quick::CloseTab));
        for no in ["scroll down to the second point", "close this tab and open Notes", "close all tabs", "close the chess tab", "don't scroll down", "scroll", ""] {
            assert_eq!(quick(no), None, "{no}");
        }
        assert!(["Google Chrome", "Chrome", "Chrome Beta", "Microsoft Edge", "Safari"].iter().all(|b| is_browser(b)) && !is_browser("Finder") && !is_browser("Chrome Remote Desktop"));
    }
}
