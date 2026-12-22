//! What an expert gets to see, taken when the agent *starts writing* its `ask_expert` call.
//!
//! The agent often writes the rest of the job in the same message ("ask the expert", "open
//! Finder"), and those actions run as they're written (see `early`), before the calls arrive.
//! Read when the call arrives, the screen was already Finder's, and the expert answered that
//! the question was missing. So the look is taken first, and actions wait until it's over.

use crate::inner::Inner;
use base64::Engine as _;
use glide_desktop::{format, ObserveOptions};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const TOOL: &str = "ask_expert";
const ACT: &str = "__act";
/// An expert is slow anyway: it may read far more of the window than the agent does.
const MAX_NODES: usize = 1500;
const MAX_CHARS: usize = 40_000;
/// How long a window is read: a long page gives what it can in that time.
const READ: Duration = Duration::from_millis(1_200);
/// The longest anything waits for a look (one call to a hung app can hold it for seconds).
const LOOK_MAX: Duration = Duration::from_millis(1_600);
/// A look older than this was for a call that never came.
const FRESH: Duration = Duration::from_secs(30);

/// Everything written in the window in front, and a picture of the screen (JPEG, base64).
#[derive(Clone, Default)]
pub struct Seen {
    pub words: Option<String>,
    pub picture: Option<String>,
}

/// A look going on or done.
pub struct Look {
    since: Instant,
    /// How many of its two halves are in.
    seen: Mutex<(Seen, u8)>,
    changed: Condvar,
}

/// Looks taken ahead of their calls, oldest first (two questions may come in one message).
#[derive(Default)]
pub struct Looks {
    ahead: VecDeque<Arc<Look>>,
    /// An `act` is being written, or was and hasn't run yet.
    acted: bool,
}

impl Look {
    fn set(&self, f: impl FnOnce(&mut Seen)) {
        let mut seen = self.seen.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut seen.0);
        seen.1 += 1;
        self.changed.notify_all();
    }

    /// Wait until it's over, `LOOK_MAX` from its start at most; what it has by then.
    fn wait(&self) -> Seen {
        let left = LOOK_MAX.saturating_sub(self.since.elapsed());
        let seen = self.seen.lock().unwrap_or_else(|p| p.into_inner());
        let (seen, _) = self.changed.wait_timeout_while(seen, left, |s| s.1 < 2).unwrap_or_else(|p| p.into_inner());
        seen.0.clone()
    }
}

/// The agent started writing a call to `name`: if it's for an expert, look now. Not when an
/// `act` comes before it in the message (bringing the right window to front, say): the look is
/// taken when the call arrives, after that.
pub fn start(inner: &Arc<Inner>, name: &str) {
    if name.ends_with(ACT) {
        inner.looks.lock().unwrap_or_else(|p| p.into_inner()).acted = true;
    }
    if name.ends_with(TOOL) && !inner.looks.lock().unwrap_or_else(|p| p.into_inner()).acted {
        let look = begin(inner);
        inner.looks.lock().unwrap_or_else(|p| p.into_inner()).ahead.push_back(look);
    }
}

/// A tool call of that message has run, or the turn is over: what's written next is a new one.
pub fn acted(inner: &Inner) {
    inner.looks.lock().unwrap_or_else(|p| p.into_inner()).acted = false;
}

/// The turn is over: looks for calls that never came are no use to the next.
pub fn clear(inner: &Inner) {
    *inner.looks.lock().unwrap_or_else(|p| p.into_inner()) = Looks::default();
}

fn begin(inner: &Arc<Inner>) -> Arc<Look> {
    let look = Arc::new(Look { since: Instant::now(), seen: Mutex::default(), changed: Condvar::new() });
    // Apart from the agent's own looks, whose element ids stay good.
    let (reader, to) = (inner.clone(), look.clone());
    std::thread::spawn(move || {
        let opts = ObserveOptions { max_nodes: MAX_NODES, whole: true, until: Some(Instant::now() + READ), ..Default::default() };
        let words = reader.desktop.read_front(&opts).ok().map(|o| format::full_text(&o, MAX_CHARS));
        to.set(|s| s.words = words);
    });
    let (reader, to) = (inner.clone(), look.clone());
    std::thread::spawn(move || {
        let shot = reader.desktop.screenshot(super::desk::SCREENSHOT_MAX_WIDTH).ok();
        let picture = shot.map(|s| base64::engine::general_purpose::STANDARD.encode(&s.jpeg));
        to.set(|s| s.picture = picture);
    });
    look
}

/// Before an action: let a look that's going on finish, so the expert sees what the agent did.
pub fn let_finish(inner: &Inner) {
    let looks: Vec<_> = inner.looks.lock().unwrap_or_else(|p| p.into_inner()).ahead.iter().cloned().collect();
    for look in looks {
        look.wait();
    }
}

/// What the expert gets: the look taken as the call was being written, else one taken now.
pub fn take(inner: &Arc<Inner>) -> Seen {
    let ahead = {
        let mut looks = inner.looks.lock().unwrap_or_else(|p| p.into_inner());
        std::iter::from_fn(|| looks.ahead.pop_front()).find(|l| l.since.elapsed() < FRESH)
    };
    ahead.unwrap_or_else(|| begin(inner)).wait()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::NoScreen;
    use glide_desktop::{DesktopError, Observation, Screenshot};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Shows the document until Finder is opened; reading it takes a moment.
    #[derive(Default)]
    struct Desk {
        finder: AtomicBool,
    }

    impl glide_desktop::Desktop for Desk {
        fn read_front(&self, _: &ObserveOptions) -> Result<Observation, DesktopError> {
            std::thread::sleep(Duration::from_millis(150));
            let app = if self.finder.load(Ordering::SeqCst) { "Finder" } else { "TextEdit" };
            Ok(Observation { app: app.into(), ..Default::default() })
        }
        fn perform(&self, _: &glide_desktop::Action) -> Result<String, DesktopError> {
            self.finder.store(true, Ordering::SeqCst);
            Ok("opened Finder".into())
        }
        fn permissions(&self) -> glide_core::Permissions {
            NoScreen.permissions()
        }
        fn request_permissions(&self) {}
        fn observe(&self, o: &ObserveOptions) -> Result<Observation, DesktopError> {
            NoScreen.observe(o)
        }
        fn screenshot(&self, w: u32) -> Result<Screenshot, DesktopError> {
            NoScreen.screenshot(w)
        }
        fn element_frame(&self, id: glide_desktop::ElementId) -> Option<glide_core::Rect> {
            NoScreen.element_frame(id)
        }
        fn pointer(&self) -> glide_core::Point {
            NoScreen.pointer()
        }
        fn screen(&self) -> glide_core::Rect {
            NoScreen.screen()
        }
        fn watch_user(&self, f: Box<dyn Fn(glide_desktop::UserSignal) + Send + Sync>) -> Result<(), DesktopError> {
            NoScreen.watch_user(f)
        }
    }

    fn desk() -> Arc<Inner> {
        let inner = Arc::new(Inner::new(Arc::new(Desk::default()), Default::default(), crate::testing::own_dir()));
        inner.update(|s| s.phase = glide_core::Phase::Thinking);
        inner
    }

    /// The agent writes a call that opens Finder, and it runs as it's written.
    fn opens_finder(inner: &Arc<Inner>, index: u64) {
        start(inner, "mcp__glide__act");
        super::super::early_start(inner, index, "mcp__glide__act");
        super::super::early_more(inner, index, r#"{"actions":[{"do":"open_app","name":"Finder"}]}"#);
    }

    #[test]
    fn the_expert_sees_the_screen_from_before_the_same_messages_actions() {
        // Measured (hard-chores sim): "ask the expert" and "open Finder" in one message; Finder
        // was opened as it was written, and the expert was shown Finder.
        let inner = desk();
        start(&inner, "mcp__glide__ask_expert");
        opens_finder(&inner, 1);
        let done = super::super::early::take(&inner).unwrap();
        assert_eq!(done.ran.len(), 1, "held: {:?}", done.held);
        assert_eq!(take(&inner).words.as_deref(), Some("App: TextEdit\n"));
        // The next question is about what's there then.
        assert_eq!(take(&inner).words.as_deref(), Some("App: Finder\n"));
    }

    #[test]
    fn an_app_opened_before_asking_is_what_the_expert_sees() {
        let inner = desk();
        opens_finder(&inner, 0);
        start(&inner, "mcp__glide__ask_expert");
        super::super::early::take(&inner).unwrap();
        assert_eq!(take(&inner).words.as_deref(), Some("App: Finder\n"));
    }

    #[test]
    fn two_questions_in_one_message_both_see_the_document() {
        let inner = desk();
        start(&inner, "mcp__glide__ask_expert");
        start(&inner, "mcp__glide__ask_expert");
        opens_finder(&inner, 2);
        super::super::early::take(&inner).unwrap();
        for _ in 0..2 {
            assert_eq!(take(&inner).words.as_deref(), Some("App: TextEdit\n"));
        }
    }
}
