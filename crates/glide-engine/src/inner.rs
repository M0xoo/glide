use crate::publisher::Publisher;
use crate::settings::Settings;
use crate::state::State;
use glide_desktop::Desktop;
use glide_provider::{McpEndpoint, Provider, Session};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Instant;

/// Shared by the public [`crate::Engine`], session pumps and tool calls.
pub struct Inner {
    pub state: Mutex<State>,
    pub desktop: Arc<dyn Desktop>,
    pub settings: RwLock<Settings>,
    pub support_dir: PathBuf,
    pub foreground: Mutex<Option<Foreground>>,
    pub mcp: OnceLock<McpEndpoint>,
    pub publisher: OnceLock<Publisher>,
    /// Speech-to-text, when this Mac has it.
    pub voice: OnceLock<Arc<dyn glide_voice::Recognizer>>,
    /// `GLIDE_TRACE`: a line per thing Glide did (tests, diagnosis).
    pub trace: Option<crate::trace::Trace>,
    /// The UI's way to make the panel let go of the keyboard (see [`crate::Engine::on_release_keys`]).
    pub release_keys: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// Messages to the agent still being put together on a thread of their own (reading the
    /// screen to go with them): later ones wait, so they arrive in the order they were said.
    pub sends_pending: std::sync::atomic::AtomicUsize,
    /// Set by [`crate::Engine::shutdown`]: the background loops end.
    pub closed: std::sync::atomic::AtomicBool,
    clock: Instant,
}

/// The live foreground session and its generation (events from older ones are ignored).
pub struct Foreground {
    pub session: Arc<dyn Session>,
    pub generation: u64,
}

impl Inner {
    /// Whether the engine was shut down.
    pub fn is_closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn new(desktop: Arc<dyn Desktop>, settings: Settings, support_dir: PathBuf) -> Self {
        Self {
            state: Mutex::new(State::default()),
            desktop,
            settings: RwLock::new(settings),
            support_dir,
            foreground: Mutex::new(None),
            mcp: OnceLock::new(),
            publisher: OnceLock::new(),
            voice: OnceLock::new(),
            trace: crate::trace::Trace::from_env(),
            release_keys: OnceLock::new(),
            sends_pending: std::sync::atomic::AtomicUsize::new(0),
            closed: std::sync::atomic::AtomicBool::new(false),
            clock: Instant::now(),
        }
    }

    /// Mutate state and schedule a UI refresh.
    pub fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let r = f(&mut self.state.lock().unwrap_or_else(|p| p.into_inner()));
        if let Some(p) = self.publisher.get() {
            p.notify();
        }
        r
    }

    /// Mutate state; refresh the UI only if `f` says something changed (polling loops).
    pub fn update_quiet(&self, f: impl FnOnce(&mut State) -> bool) -> bool {
        let changed = f(&mut self.state.lock().unwrap_or_else(|p| p.into_inner()));
        if changed {
            if let Some(p) = self.publisher.get() {
                p.notify();
            }
        }
        changed
    }

    /// Read state without scheduling a refresh.
    pub fn read<R>(&self, f: impl FnOnce(&State) -> R) -> R {
        f(&self.state.lock().unwrap_or_else(|p| p.into_inner()))
    }

    pub fn now_ms(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn provider(&self) -> Arc<dyn Provider> {
        let id = self.settings().provider;
        glide_provider::by_id(&id).unwrap_or_else(|| glide_provider::registry().remove(0))
    }

    pub fn session(&self) -> Option<Arc<dyn Session>> {
        let fg = self.foreground.lock().unwrap_or_else(|p| p.into_inner());
        fg.as_ref().filter(|f| f.session.is_alive()).map(|f| f.session.clone())
    }
}
