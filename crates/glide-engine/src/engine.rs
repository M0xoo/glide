use crate::foreground;
use crate::inner::Inner;
use crate::prompts;
use crate::publisher::Publisher;
use crate::settings::{support_dir, Settings};
use crate::takeover;
use crate::tools::Tools;
use glide_core::{classify, Command, FeedKind, IntentContext, Phase, Rect, ReviewKind, Snapshot, Verdict};
use glide_desktop::Desktop;
use glide_mcp::{McpServer, ServerInfo};
use glide_provider::McpEndpoint;
use std::sync::Arc;
use std::time::Duration;

/// The handle the UI holds. Cheap to clone; every method returns immediately.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
    _mcp: Arc<McpServer>,
}

impl Engine {
    /// Build the engine and its tool server. `on_change` receives a fresh snapshot (on the
    /// publisher thread) whenever something visible changed.
    pub fn new(desktop: Arc<dyn Desktop>, on_change: impl Fn(Snapshot) + Send + 'static) -> std::io::Result<Self> {
        let dir = support_dir();
        let settings = Settings::load(&dir.join("settings.json"));
        let inner = Arc::new(Inner::new(desktop, settings, dir));
        let mcp = McpServer::start(
            Arc::new(Tools::new(inner.clone())),
            ServerInfo { name: "glide".into(), version: env!("CARGO_PKG_VERSION").into(), instructions: "Glide's hands on this Mac.".into() },
        )?;
        let _ = inner.mcp.set(McpEndpoint { name: "glide".into(), url: mcp.url.clone(), token: mcp.token.clone() });
        let render_inner = inner.clone();
        let _ = inner.publisher.set(Publisher::start(move || on_change(render_inner.read(|s| s.snapshot()))));
        Ok(Self { inner, _mcp: Arc::new(mcp) })
    }

    /// Check permissions, watch for the user's input, and warm up the agent.
    pub fn start(&self) {
        let inner = self.inner.clone();
        let permissions = inner.desktop.permissions();
        inner.update(|s| s.permissions = permissions);
        if !permissions.accessibility || !permissions.screen_recording {
            // Registers Glide in Privacy & Security and opens the pane for what's missing.
            inner.desktop.request_permissions();
        }
        let watcher = inner.clone();
        if let Err(e) = inner.desktop.watch_user(Box::new(move |sig| takeover::on_signal(&watcher, sig))) {
            inner.update(|s| s.feed.push(FeedKind::Notice, format!("Takeover detection is off: {e}")));
        }
        spawn_ticker(inner.clone());
        std::thread::spawn(move || {
            foreground::ensure(&inner);
        });
    }

    pub fn snapshot(&self) -> Snapshot {
        self.inner.read(|s| s.snapshot())
    }

    /// Everything the user types or says goes through here.
    pub fn submit(&self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let ctx = self.inner.read(|s| IntentContext { review_open: s.review.is_some(), paused: s.is_paused(), busy: s.phase.is_busy() });
        match classify(text, ctx) {
            Command::Stop => pause(&self.inner, false),
            Command::Resume => self.resume(),
            Command::Approve => self.answer(Verdict::Approved),
            Command::Deny => self.answer(Verdict::Denied),
            Command::Message(t) => self.message(&t),
        }
    }

    fn message(&self, text: &str) {
        let inner = &self.inner;
        // An open question takes the text as its answer; an open confirmation is declined
        // and the text goes to the agent as new instructions.
        let answered = inner.update(|s| {
            s.feed.push(FeedKind::User, text);
            match s.review.as_ref().map(|r| &r.review.kind) {
                Some(ReviewKind::Ask { .. }) => {
                    s.close_review(Verdict::Answer(text.into()));
                    true
                }
                Some(ReviewKind::Confirm { .. }) => {
                    s.close_review(Verdict::Denied);
                    false
                }
                None => false,
            }
        });
        if answered {
            return;
        }
        let was = inner.read(|s| s.phase.clone());
        if !foreground::ensure(inner) {
            return;
        }
        let Some(session) = inner.session() else { return };
        let outgoing = inner.update(|s| match was {
            ref p if p.is_busy() => {
                s.gate.note(text);
                s.feed.push(FeedKind::Route, "Heard you mid-task. Glide will adjust before its next action.");
                prompts::interjection(text)
            }
            Phase::Paused { .. } => {
                s.gate.reset();
                s.phase = Phase::Thinking;
                format!("{text}\n\n(You were paused; the screen may have changed. Observe before acting.)")
            }
            _ => {
                s.gate.reset();
                s.phase = Phase::Thinking;
                text.to_string()
            }
        });
        session.send(&outgoing);
    }

    pub fn stop(&self) {
        pause(&self.inner, false);
    }

    pub fn resume(&self) {
        let resumed = self.inner.update(|s| {
            if !s.is_paused() {
                return false;
            }
            s.phase = Phase::Thinking;
            s.feed.push(FeedKind::Route, "Continuing.");
            true
        });
        if resumed && foreground::ensure(&self.inner) {
            if let Some(session) = self.inner.session() {
                session.send(prompts::RESUME);
            }
        }
    }

    /// Answer the open review (confirm or question).
    pub fn answer(&self, verdict: Verdict) {
        self.inner.update(|s| s.close_review(verdict));
    }

    /// Forget the current and parked tasks (after a stop, "never mind").
    pub fn clear_tasks(&self) {
        self.inner.update(|s| {
            s.stack.clear();
            s.feed.push(FeedKind::Route, "Cleared the task list.");
        });
    }

    pub fn request_permissions(&self) {
        self.inner.desktop.request_permissions();
    }

    /// Re-read permission state (call when the app becomes active again).
    pub fn refresh_permissions(&self) {
        let p = self.inner.desktop.permissions();
        self.inner.update(|s| s.permissions = p);
    }

    pub fn settings(&self) -> Settings {
        self.inner.settings()
    }

    /// Save settings; restarts the agent if the provider, model or effort changed.
    pub fn set_settings(&self, new: Settings) {
        let old = self.inner.settings();
        if old == new {
            return;
        }
        *self.inner.settings.write().unwrap_or_else(|p| p.into_inner()) = new.clone();
        let _ = new.save(&self.inner.support_dir.join("settings.json"));
        if (old.provider, old.model, old.effort) != (new.provider.clone(), new.model.clone(), new.effort.clone()) {
            let inner = self.inner.clone();
            std::thread::spawn(move || foreground::restart(&inner));
        }
    }

    /// Tell the engine where the panel is, so using it never counts as taking over.
    pub fn set_panel(&self, rect: Option<Rect>, has_keys: bool) {
        self.inner.update(|s| {
            s.panel = rect;
            s.panel_has_keys = has_keys;
        });
    }

    pub fn shutdown(&self) {
        if let Some(fg) = self.inner.foreground.lock().unwrap_or_else(|p| p.into_inner()).take() {
            fg.session.kill();
        }
        if let Some(p) = self.inner.publisher.get() {
            p.stop();
        }
    }
}

/// Stop the agent's turn but keep its conversation. `took_over`: the user grabbed the
/// mouse/keyboard (vs. pressed stop).
pub(crate) fn pause(inner: &Arc<Inner>, took_over: bool) {
    let paused = inner.update(|s| {
        if !s.phase.is_busy() {
            return false;
        }
        s.phase = Phase::Paused { took_over };
        s.stage.driving = false;
        s.stage.target = None;
        s.narration.clear();
        s.close_review(Verdict::Denied);
        s.feed.push(
            FeedKind::Route,
            if took_over { "You took over, so Glide paused. Say “continue” when you're done." } else { "Stopped. Say “continue” to pick up where it left off." },
        );
        true
    });
    if paused {
        if let Some(session) = inner.session() {
            session.interrupt();
        }
    }
}

/// Expires on-screen marks on time (nothing else would trigger a refresh).
fn spawn_ticker(inner: Arc<Inner>) {
    std::thread::Builder::new()
        .name("glide-ticker".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(200));
            let now = inner.now_ms();
            let stale = inner.read(|s| s.stage.annotations.iter().any(|a| a.until_ms <= now) || s.stage.target.as_ref().is_some_and(|t| t.until_ms <= now));
            if stale {
                inner.update(|s| s.stage.expire(now));
            }
        })
        .expect("spawn ticker");
}
