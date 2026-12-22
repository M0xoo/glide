//! Glide in the menu bar and the Dock, so it's always findable while it runs.
//!
//! - Menu bar: Glide's pointer mark; its menu shows the panel, turns the mic on or off, stops a
//!   task, updates Glide and quits. Built fresh each time it opens, so it always matches what Glide is doing.
//! - Dock: Glide's icon; clicking it brings the panel up, ready to type.
//!
//! Neither takes focus from the app the user (or Glide) is working in until they click it.

use glide_engine::Engine;
use rune::{Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};
use std::sync::{Mutex, OnceLock};

const ICON: &[u8] = include_bytes!("../assets/tray.png");
pub const APP_ICON: &[u8] = include_bytes!("../assets/glide.png");

/// The menu-bar item lives as long as the app.
static TRAY: OnceLock<Tray> = OnceLock::new();
/// The engine the menu was built for, so [`refresh`] can rebuild it from any thread.
static MENU_ENGINE: Mutex<Option<Engine>> = Mutex::new(None);

/// Rebuild the menu now (an update check changed what it offers).
pub fn refresh() {
    if let Some(t) = TRAY.get() {
        let engine = MENU_ENGINE.lock().unwrap_or_else(|p| p.into_inner()).clone();
        t.set_menu(menu(engine.as_ref()));
    }
}

/// Put Glide in the menu bar. Main thread. `show` brings up the panel; `engine` is `None` when
/// Glide couldn't start (the menu then only offers Quit).
pub fn install(engine: Option<Engine>, show: fn()) {
    *MENU_ENGINE.lock().unwrap_or_else(|p| p.into_inner()) = engine.clone();
    let icon = match TrayIcon::from_png(ICON) {
        Ok(i) => i.template(true),
        Err(e) => return eprintln!("glide: menu-bar icon: {e}"),
    };
    let spec = TraySpec::new("dev.glide.Glide", "Glide", icon).tooltip("Glide").menu(menu(engine.as_ref())).menu_on_primary_click(true);
    let on_event = move |ev: TrayEvent| match ev {
        TrayEvent::MenuOpened => {
            if let Some(t) = TRAY.get() {
                t.set_menu(menu(engine.as_ref()));
            }
        }
        TrayEvent::Menu(id) => pick(&id, engine.as_ref(), show),
        TrayEvent::Activate { .. } => show(),
        _ => {}
    };
    match Tray::new(spec, on_event) {
        Ok(t) => {
            let _ = TRAY.set(t);
        }
        Err(e) => eprintln!("glide: menu-bar item: {e}"),
    }
}

/// The menu as Glide stands now.
fn menu(engine: Option<&Engine>) -> Vec<TrayItem> {
    let action = |id: &str, label: &str, enabled: bool| TrayItem::Action { id: id.into(), label: label.into(), enabled };
    let Some(engine) = engine else {
        let mut items = crate::updates::menu_items();
        if !items.is_empty() {
            items.push(TrayItem::Separator);
        }
        items.push(action("quit", "Quit Glide", true));
        return items;
    };
    let snap = engine.snapshot();
    let voice_ok = !matches!(snap.voice.state, glide_core::VoiceState::Unavailable(_));
    let mut items = vec![
        action("show", "Show Glide  (⌥Space)", true),
        TrayItem::Check { id: "voice".into(), label: "Listen hands-free".into(), enabled: voice_ok, checked: snap.voice.hands_free },
        TrayItem::Separator,
    ];
    if snap.phase.is_busy() {
        items.push(action("stop", "Stop the task", true));
    } else if matches!(snap.phase, glide_core::Phase::Paused { .. }) {
        items.push(action("continue", "Continue the task", true));
        items.push(action("drop", "Done with the task", true));
    }
    if snap.voice.mic_blocked {
        items.push(action("mic", "Allow the microphone…", true));
    }
    if !snap.permissions.all_granted() {
        items.push(action("grant", "Grant permissions…", true));
    }
    if !matches!(items.last(), Some(TrayItem::Separator)) {
        items.push(TrayItem::Separator);
    }
    let model = if snap.provider.label.is_empty() { "Model…".to_string() } else { format!("Model: {}…", model_label(&snap.provider)) };
    items.push(action("model", &model, true));
    items.push(action("train", "Train Glide to your voice…", voice_ok && !snap.voice.mic_blocked && snap.training.is_none() && !snap.phase.is_busy()));
    items.push(TrayItem::Separator);
    let learned = engine.learned_count();
    if learned > 0 {
        let words = if learned == 1 { "1 word".to_string() } else { format!("{learned} words") };
        items.push(action("learned", &format!("Words Glide learned ({words})…"), true));
        items.push(action("forget", "Forget the words Glide learned", true));
        items.push(TrayItem::Separator);
    }
    let facts = engine.profile_count();
    if facts > 0 {
        let things = if facts == 1 { "1 thing".to_string() } else { format!("{facts} things") };
        items.push(action("profile", &format!("What Glide knows about you ({things})…"), true));
        items.push(action("forget-profile", "Forget what Glide knows about you", true));
        items.push(TrayItem::Separator);
    }
    items.extend(crate::updates::menu_items());
    items.push(action("quit", "Quit Glide", true));
    items
}

/// "Claude Sonnet", "Ollama qwen3-vl:4b": what the agent runs on, for the menu.
fn model_label(p: &glide_core::ProviderView) -> String {
    let model = if p.label == "Claude" { capitalized(&p.model) } else { p.model.clone() };
    format!("{} {}", p.label, model).trim().to_string()
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn pick(id: &str, engine: Option<&Engine>, show: fn()) {
    if crate::updates::pick(id) {
        return;
    }
    match (id, engine) {
        ("show", _) => show(),
        ("voice", Some(e)) => e.toggle_voice(),
        ("stop", Some(e)) => e.stop(),
        ("continue", Some(e)) => e.resume(),
        ("drop", Some(e)) => e.drop_task(),
        ("mic", Some(e)) => e.open_mic_settings(),
        ("grant", Some(e)) => e.request_permissions(),
        ("train", Some(e)) => {
            show();
            e.start_training();
        }
        ("model", _) => crate::settings::show(),
        ("learned", Some(e)) => e.edit_learned(),
        ("forget", Some(e)) => e.forget_learned(),
        ("profile", Some(e)) => e.edit_profile(),
        ("forget-profile", Some(e)) => e.forget_profile(),
        ("quit", e) => {
            if let Some(e) = e {
                e.shutdown();
            }
            std::process::exit(0);
        }
        _ => {}
    }
}
