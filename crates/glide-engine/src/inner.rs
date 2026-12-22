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
    /// Messages to the agent, sent one after another on a thread of their own (one may read
    /// the screen first): they arrive in the order they were said, and no caller waits.
    outbox: Mutex<Option<std::sync::mpsc::Sender<SendJob>>>,
    /// What Glide learned about how this user is heard (`learned-words.tsv`).
    pub learned: Mutex<glide_core::learn::Learned>,
    /// How names the recognizer doesn't know come out of it (`heard-names.tsv`).
    pub heard_names: Mutex<glide_core::soundalike::Heard>,
    /// What's open and where the user goes (`crate::places`).
    pub places: crate::places::Known,
    /// An `act` call being run as the model writes it.
    pub early: Mutex<Option<crate::tools::Early>>,
    /// The screen as it was when the agent began asking an expert (see `tools::look`).
    pub looks: Mutex<crate::tools::Looks>,
    /// The app and window in front when the model last saw the screen (a tool result, a
    /// request): an action written since is stale if they changed.
    pub seen_front: Mutex<Option<(String, Option<String>)>>,
    /// The small model that decides what can start while the user still talks.
    pub judge: crate::judge::Judge,
    /// Set by [`crate::Engine::shutdown`]: the background loops end.
    pub closed: std::sync::atomic::AtomicBool,
    /// Running watches (`watch` tool), by id: set one's flag to stop it.
    pub watches: Mutex<std::collections::HashMap<u64, RunningWatch>>,
    clock: Instant,
}

/// A watch going on in the background.
pub struct RunningWatch {
    pub stop: Arc<std::sync::atomic::AtomicBool>,
    /// What the agent asked for (its arguments), to tell a repeated request from a new one.
    pub asked: String,
}

/// A message for the agent, waiting its turn in the outbox.
type SendJob = Box<dyn FnOnce() + Send>;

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

    /// Run `job` after every job queued before it, off the caller's thread.
    pub fn queue_send(&self, job: impl FnOnce() + Send + 'static) {
        let mut outbox = self.outbox.lock().unwrap_or_else(|p| p.into_inner());
        let tx = outbox.get_or_insert_with(|| {
            let (tx, rx) = std::sync::mpsc::channel::<SendJob>();
            std::thread::spawn(move || {
                for job in rx {
                    // One message going wrong must not stop the ones after it.
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                }
            });
            tx
        });
        let _ = tx.send(Box::new(job));
    }

    /// No more messages: the outbox thread ends once the queued ones are out.
    pub fn close_outbox(&self) {
        self.outbox.lock().unwrap_or_else(|p| p.into_inner()).take();
    }

    pub fn new(desktop: Arc<dyn Desktop>, settings: Settings, support_dir: PathBuf) -> Self {
        let learned = crate::learning::load(&support_dir);
        let heard_names = crate::soundalikes::load(&support_dir);
        let places = crate::places::load(&support_dir);
        let mut pauses = crate::learning::load_pauses(&support_dir);
        let state = State { pacing: pauses.pacing(), pauses, ..State::default() };
        Self {
            state: Mutex::new(state),
            desktop,
            settings: RwLock::new(settings),
            support_dir,
            foreground: Mutex::new(None),
            mcp: OnceLock::new(),
            publisher: OnceLock::new(),
            voice: OnceLock::new(),
            trace: crate::trace::Trace::from_env(),
            release_keys: OnceLock::new(),
            outbox: Mutex::new(None),
            learned: Mutex::new(learned),
            heard_names: Mutex::new(heard_names),
            places,
            early: Mutex::default(),
            looks: Mutex::default(),
            seen_front: Mutex::default(),
            judge: Default::default(),
            closed: std::sync::atomic::AtomicBool::new(false),
            watches: Mutex::default(),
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

    /// The provider, model and effort a new session uses: settings, made to fit the provider.
    pub fn choice(&self) -> (Arc<dyn Provider>, String, Option<String>) {
        let (p, s) = (self.provider(), self.settings());
        let model = glide_provider::resolve_model(&*p, &s.model);
        let effort = glide_provider::resolve_effort(&*p, s.effort.as_deref());
        (p, model, effort)
    }

    /// Who hard questions go to (`ask_expert`): provider, model, effort. `None` when there's
    /// nobody who'd think harder than the agent, or the user turned it off.
    pub fn expert(&self) -> Option<(Arc<dyn Provider>, String, Option<String>)> {
        Self::expert_for(&self.settings())
    }

    /// [`Inner::expert`] under these settings. May ask the provider for its models (a file, a
    /// local server): not for the UI thread.
    pub fn expert_for(s: &Settings) -> Option<(Arc<dyn Provider>, String, Option<String>)> {
        let p = glide_provider::by_id(&s.provider).unwrap_or_else(|| glide_provider::registry().remove(0));
        let model = glide_provider::resolve_model(&*p, &s.model);
        let wanted = s.experts.get(p.id()).cloned();
        let (model, effort) = glide_provider::resolve_expert(&*p, wanted.as_deref(), &model)?;
        Some((p, model, effort))
    }

    pub fn session(&self) -> Option<Arc<dyn Session>> {
        let fg = self.foreground.lock().unwrap_or_else(|p| p.into_inner());
        fg.as_ref().filter(|f| f.session.is_alive()).map(|f| f.session.clone())
    }
}
