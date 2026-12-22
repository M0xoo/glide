use crate::foreground;
use crate::inner::Inner;
use crate::prompts;
use crate::route;
use crate::voice;
use crate::publisher::Publisher;
use crate::settings::{support_dir, Settings};
use crate::takeover;
use crate::tools::Tools;
use glide_core::{FeedKind, Phase, Rect, Snapshot, Verdict};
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
        let _ = inner.publisher.set(Publisher::start(move || {
            let snap = render_inner.read(|s| s.snapshot());
            if let Some(t) = &render_inner.trace {
                t.snapshot(&snap);
            }
            on_change(snap)
        }));
        Ok(Self { inner, _mcp: Arc::new(mcp) })
    }

    /// Check permissions, watch for the user's input, and warm up the agent.
    /// Tests: hear the user through `rec` instead of the Mac's microphone, hands-free.
    #[doc(hidden)]
    pub fn listen_to(&self, rec: Arc<dyn glide_voice::Recognizer>, events: std::sync::mpsc::Receiver<glide_voice::VoiceEvent>) {
        self.inner.update(|s| s.voice = Default::default());
        voice::listen_to(&self.inner, rec, events);
        voice::listen(&self.inner);
    }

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
        voice::start(&inner);
        crate::soundalikes::start(&inner);
        std::thread::spawn(move || {
            foreground::ensure(&inner);
        });
    }

    pub fn snapshot(&self) -> Snapshot {
        self.inner.read(|s| s.snapshot())
    }

    /// Everything the user types or says goes through here.
    pub fn submit(&self, text: &str) {
        route::submit(&self.inner, text);
    }

    /// Something said aloud, as the recognizer heard it (its first reading, then the others):
    /// what replays and tests send in place of the mic.
    pub fn submit_heard(&self, readings: &[&str]) {
        let Some(first) = readings.first() else { return };
        let heard = crate::state::Heard {
            first: first.to_string(),
            alts: readings[1..].iter().map(|r| r.to_string()).collect(),
            text: first.to_string(),
            at_ms: self.inner.now_ms(),
            ..Default::default()
        };
        self.inner.update_quiet(|s| {
            s.heard = Some(heard);
            false
        });
        route::submit(&self.inner, first);
    }

    pub fn stop(&self) {
        // Esc while training ends the training, not a task.
        if self.inner.read(|s| s.training.is_some()) {
            return crate::training::stop(&self.inner);
        }
        pause(&self.inner, false);
    }

    pub fn resume(&self) {
        route::resume(&self.inner);
    }

    /// Answer the open review (confirm or question).
    pub fn answer(&self, verdict: Verdict) {
        route::answer(&self.inner, verdict);
    }

    /// Turn hands-free listening on or off (the panel's mic button).
    pub fn toggle_voice(&self) {
        voice::toggle_hands_free(&self.inner);
    }

    /// The microphone was refused: open its page in System Settings.
    pub fn open_mic_settings(&self) {
        voice::open_mic_settings();
    }

    /// How many words Glide learned the user means differently from how they're heard.
    pub fn learned_count(&self) -> usize {
        crate::learning::refresh(&self.inner);
        self.inner.learned.lock().unwrap_or_else(|p| p.into_inner()).pairs.len()
    }

    /// Open the learned words in a text editor (one `heard<TAB>meant<TAB>…` a line; delete a
    /// line to forget it; read again on the next utterance).
    pub fn edit_learned(&self) {
        crate::learning::open_in_editor(&self.inner);
    }

    /// Forget every word Glide learned.
    pub fn forget_learned(&self) {
        crate::learning::forget(&self.inner);
    }

    /// How many facts Glide keeps about the user (`profile.md`).
    pub fn profile_count(&self) -> usize {
        crate::profile::count(&self.inner)
    }

    /// Open what Glide knows about the user in a text editor (one `- fact` a line; edits count
    /// from the next session).
    pub fn edit_profile(&self) {
        crate::profile::open_in_editor(&self.inner);
    }

    /// Forget everything Glide was told to keep about the user.
    pub fn forget_profile(&self) {
        crate::profile::forget(&self.inner);
    }

    /// How to make the panel let go of the keyboard. Glide calls it before it presses keys or
    /// types while the panel has the keyboard, so its keys reach the app, not its own field.
    pub fn on_release_keys(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.inner.release_keys.set(Box::new(f));
    }

    /// Train Glide to the user's voice: phrases to read aloud on the panel (see
    /// `glide_core::training`); what they say goes to it, not the agent, until it ends.
    pub fn start_training(&self) {
        crate::training::start(&self.inner);
    }

    /// Next phrase.
    pub fn skip_training_phrase(&self) {
        crate::training::skip(&self.inner);
    }

    /// End training (what was learned stays).
    pub fn stop_training(&self) {
        crate::training::stop(&self.inner);
    }

    /// Show a message from Glide itself (not the agent) in the panel, like an answer.
    pub fn tell(&self, text: &str) {
        self.inner.update(|s| s.show_reply(text));
    }

    /// Close the answer shown in the panel.
    pub fn dismiss_reply(&self) {
        self.inner.update(|s| s.reply = None);
    }

    /// The user is done with the task (Done, "never mind"): stopped if it's running, and not
    /// waiting for "continue" any more.
    pub fn drop_task(&self) {
        drop_task(&self.inner);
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
        if old.provider != new.provider {
            voice::follow_provider(&self.inner);
        }
        let switched = (&old.provider, &old.model, &old.effort) != (&new.provider, &new.model, &new.effort);
        if switched || old.experts != new.experts {
            let inner = self.inner.clone();
            // Whether there's an expert to ask is in the agent's prompt and tools; which one isn't.
            let offered = |s: &Settings| crate::inner::Inner::expert_for(s).is_some();
            std::thread::spawn(move || {
                if switched || offered(&old) != offered(&new) {
                    foreground::restart(&inner);
                }
            });
        }
    }

    /// Start the agent again on the same settings (its API key changed).
    pub fn restart_agent(&self) {
        let inner = self.inner.clone();
        std::thread::spawn(move || foreground::restart(&inner));
    }

    /// The user picked an area or a spot: it goes with their next message (and replaces any
    /// earlier pick).
    /// When the agent asked the user to point, it's the answer instead (returns true).
    pub fn pick(&self, pick: glide_core::Pick) -> bool {
        self.inner.update(|s| s.picked(pick))
    }

    /// The user let go without picking (Esc): a request to point is declined.
    pub fn pick_cancelled(&self) {
        self.inner.update(|s| s.pick_cancelled());
    }

    /// Drop the pick (the × on its chip).
    /// Stops a watch the user no longer wants (× on its chip); the agent hears what it saw.
    pub fn stop_watch(&self, id: u64) {
        let _ = crate::tools::stop_watch(&self.inner, id);
    }

    /// Stops an expert the user won't wait for (× on its chip); the agent goes on without.
    pub fn stop_expert(&self, id: u64) {
        crate::background::stop_expert(&self.inner, id);
    }

    pub fn clear_pick(&self) {
        self.inner.update(|s| {
            s.stage.picked = None;
            s.pick_sent = false;
        });
    }

    /// The user is (or no longer is) dragging out a pick.
    pub fn set_picking(&self, picking: bool) {
        self.inner.update_quiet(|s| {
            s.picking = picking;
            false
        });
    }

    /// Tell the engine where the panel is, so using it never counts as taking over.
    pub fn set_panel(&self, rect: Option<Rect>, has_keys: bool) {
        self.inner.update(|s| {
            s.panel = rect;
            s.panel_has_keys = has_keys;
        });
    }

    /// The user typed (in any app) within the last `ms`.
    pub fn typed_within(&self, ms: u64) -> bool {
        let now = self.inner.now_ms();
        self.inner.read(|s| s.typed_ms.is_some_and(|t| now.saturating_sub(t) < ms))
    }

    pub fn shutdown(&self) {
        self.inner.closed.store(true, std::sync::atomic::Ordering::Relaxed);
        self.inner.close_outbox();
        for w in self.inner.watches.lock().unwrap_or_else(|p| p.into_inner()).values() {
            w.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(fg) = self.inner.foreground.lock().unwrap_or_else(|p| p.into_inner()).take() {
            fg.session.kill();
        }
        crate::background::drop_experts(&self.inner);
        if let Some(p) = self.inner.publisher.get() {
            p.stop();
        }
        if let Some(rec) = self.inner.voice.get() {
            rec.shutdown();
        }
    }
}

/// Stop the agent's turn but keep its conversation. `took_over`: the user grabbed the
/// mouse/keyboard (vs. pressed stop).
pub(crate) fn pause(inner: &Arc<Inner>, took_over: bool) {
    if !took_over {
        crate::background::stop_experts(inner);
    }
    let paused = inner.update(|s| {
        if !s.phase.is_busy() {
            return false;
        }
        s.phase = Phase::Paused { took_over };
        // Only a turn that's running has an end to wait for.
        s.stopping = s.turn_on;
        s.to_the_end = None;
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

/// Stop the task for good: back to idle, ready for a new one. The agent hears of it with the
/// next request.
pub(crate) fn drop_task(inner: &Arc<Inner>) {
    pause(inner, false);
    inner.update(|s| {
        if !s.is_paused() {
            return;
        }
        s.phase = Phase::Idle;
        s.stack.clear();
        s.requests.clear();
        (s.rest, s.to_the_end) = (None, None);
        // What it pointed at, on screen, goes with it.
        (s.stage.target, s.stage.caption) = (None, None);
        s.stage.annotations.clear();
        if std::mem::take(&mut s.pick_sent) {
            s.stage.picked = None;
        }
        // An expert's answer to it would set the agent off again.
        s.inbox.retain(|n| !n.starts_with(prompts::EXPERT_NOTICE) && n != prompts::DROPPED);
        s.inbox.push(prompts::DROPPED.into());
        s.feed.push(FeedKind::Route, "Dropped the task. Ready for a new one.");
    });
}

/// Expires on-screen marks and captions on time (nothing else would trigger a refresh).
fn spawn_ticker(inner: Arc<Inner>) {
    std::thread::Builder::new()
        .name("glide-ticker".into())
        .spawn(move || while !inner.is_closed() {
            std::thread::sleep(Duration::from_millis(200));
            let now = inner.now_ms();
            let stale = inner.read(|s| s.stage.has_expired(now));
            if stale {
                inner.update(|s| s.stage.expire(now));
            }
            // A watch's clock in the panel, a second at a time.
            let secs = |since: u64| now.saturating_sub(since) / 1000;
            let behind = inner.read(|s| s.watching.iter().any(|w| secs(w.started_ms) != w.elapsed_s) || s.experts.iter().any(|e| secs(e.view.started_ms) != e.view.elapsed_s));
            if behind {
                inner.update(|s| {
                    for w in &mut s.watching {
                        w.elapsed_s = secs(w.started_ms);
                    }
                    for e in &mut s.experts {
                        e.view.elapsed_s = secs(e.view.started_ms);
                    }
                });
            }
        })
        .expect("spawn ticker");
}
