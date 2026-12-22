//! Glide: a native, GPU-rendered (Rune) front for the engine.
//!
//! One windowless accessory app with overlays:
//! - `panel`: one slim glass line you type into (takes keys on demand, never activates the
//!   app; drag it anywhere and it stays there);
//! - `stage`: a full-screen, click-through layer on every display where the work shows: the
//!   agent's cursor, targets, marks and (rarely) what it says. Re-fitted on display changes.
//!
//! Both are excluded from screen capture, so the agent never sees Glide itself.

mod displays;
mod dock;
mod drag;
mod markdown;
mod menubar;
mod panel;
mod picker;
mod preview;
mod scenes;
mod settings;
mod stage;
mod theme;
mod updates;

use glide_engine::Engine;
use panel::Panel;
use rune::{
    Align, App, AppSpec, Cx, DisplayTarget, El, KeyPolicy, OverlayHandle, OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec,
    RunOptions, ScreenEdge, Tx, WindowSpec,
};
use displays::Stages;
use std::sync::{Arc, OnceLock};

static PANEL: OnceLock<OverlayHandle<Panel>> = OnceLock::new();

/// Where the panel starts: bottom centre.
fn home() -> OverlayPlacement {
    OverlayPlacement::Edge { edge: ScreenEdge::Bottom, margin: theme::size::BOTTOM_MARGIN, align: Align::Center, inset: 0.0 }
}

/// Where the user left the panel last time, else home.
fn start_at() -> OverlayPlacement {
    dock::saved(screen_size(), theme::size::PANEL_W).unwrap_or_else(home)
}

fn panel_spec() -> OverlaySpec<Panel> {
    OverlaySpec::new("panel", (theme::size::PANEL_W, 44.0), panel::view)
        .options(OverlayOptions {
            placement: Some(start_at()),
            display: DisplayTarget::Primary,
            // Above the stage, so nothing Glide draws can ever cover its own panel.
            level: OverlayLevel::AboveOverlays,
            exclude_from_capture: true,
            keys: KeyPolicy::OnDemand,
            input: OverlayInput::All,
            prewarm: true,
            ..Default::default()
        })
        .fit_content_height()
        .srgb_blend(true)
        .on_focus(on_panel_focus)
}

/// The Model sheet: centred on the main display, a little above the middle, hidden until
/// the menu bar's Model… opens it.
fn settings_spec() -> OverlaySpec<settings::Sheet> {
    let (w, h) = screen_size();
    let (sw, sh) = (settings::W, settings::H);
    let mut spec = OverlaySpec::new("settings", (sw, sh), settings::view).options(OverlayOptions {
        placement: Some(OverlayPlacement::Rect { x: ((w - sw) / 2.0).max(0.0), y: ((h - sh) * 0.4).max(0.0), width: sw, height: sh }),
        display: DisplayTarget::Primary,
        level: OverlayLevel::AboveOverlays,
        exclude_from_capture: true,
        keys: KeyPolicy::OnDemand,
        input: OverlayInput::All,
        ..Default::default()
    });
    spec.on_key = Some(settings::on_key);
    spec.srgb_blend(true)
}

fn on_panel_focus(s: &mut Panel, focused: bool, _: &mut Tx) {
    s.set_focused(focused);
    picker::panel_keys(focused);
}

fn screen_size() -> (f32, f32) {
    use glide_desktop::Desktop;
    let r = glide_desktop::macos::MacDesktop::new().screen();
    (r.w as f32, r.h as f32)
}

/// Bring the panel up with the cursor in its field (⌥Space, the Dock icon, the menu bar).
fn show_panel() {
    if let Some(p) = PANEL.get() {
        ready_to_type(p);
    }
}

/// Show the panel with the caret in its field, so typing goes straight in (taking the
/// window's keys alone leaves no field focused until it's clicked). After a frame, so the field
/// exists on first launch.
fn ready_to_type(p: &OverlayHandle<Panel>) {
    p.show();
    p.request_keys();
    p.after_presented(|_, _, tx| tx.focus("composer", false));
}

/// The panel gives up the keyboard and stays on screen. Hiding resigns the keyboard; showing
/// again doesn't take it back. Shown again only once the hide has happened: requests in one turn
/// are merged, so a show right after the hide cancels it and the panel keeps the keys (Glide's
/// typing went into it).
fn let_go(p: &OverlayHandle<Panel>) {
    p.hide();
    let again = p.clone();
    p.after_hidden(move |_, _| again.show());
}

fn toggle_panel(_: &mut Hub, _: &mut Tx) {
    show_panel();
}

/// Picking started or ended: the panel's button follows, and after a pick the panel is up for
/// the question. Let go (Esc), the keyboard goes back to where it was.
fn picking_changed(on: bool, picked: bool) {
    let Some(p) = PANEL.get() else { return };
    p.update(move |s, _| s.picking = on);
    if picked {
        ready_to_type(p);
    }
}

/// Point Glide at something (or stop pointing).
fn toggle_pick(_: &mut Hub, _: &mut Tx) {
    picker::toggle();
}

/// The Dock icon was clicked.
fn on_reopen(_: &mut Hub, _: bool, _: &mut Tx) -> bool {
    show_panel();
    true
}

/// The windowless app's own (empty) state.
#[derive(Default)]
struct Hub;

fn hub_view(_: &Hub, _: &mut Cx<Hub>) -> El {
    rune::el()
}

fn main() {
    if let Some(which) = preview::requested() {
        preview::run(&which);
        return;
    }
    rune::run_windows_with(RunOptions { accessory: true }, move |_| {
        let mut app =
            App::new(AppSpec::new("Glide", (1.0, 1.0), Hub::default, hub_view)).windowless().global_shortcut("Alt+Space", toggle_panel).global_shortcut("Alt+Shift+Space", toggle_pick).on_reopen(on_reopen).prewarm_shaders([panel::wave::shader()]);
        // In the Dock (and ⌘Tab) while it runs, with its own icon; launched as an accessory so
        // no window opens, then shown.
        app.handle().set_dock_icon(true);
        let _ = rune::set_app_icon(menubar::APP_ICON);
        let engine = start_engine();
        let panel = app.overlay(panel_spec(), Panel::new(engine.as_ref().map(|(e, _)| e.clone())));
        let sheet = app.overlay(settings_spec(), settings::Sheet::new(engine.as_ref().map(|(e, _)| e.clone())));
        settings::install(sheet);
        let stages = Stages::create(&mut app);
        let refit = stages.clone();
        app = app.on_displays(move |_, displays| refit.fit(displays));
        updates::start(engine.as_ref().map(|(e, _)| e.clone()), show_panel);
        menubar::install(engine.as_ref().map(|(e, _)| e.clone()), show_panel);
        if let Some((engine, slot)) = engine {
            let _ = slot.set((panel.clone(), stages.clone()));
            picker::install(engine.clone(), stages.clone(), picking_changed);
            let p = panel.clone();
            engine.on_release_keys(move || let_go(&p));
            engine.start();
            stages.fit(&rune::displays());
            ready_to_type(&panel);
            // Launching, the app becomes active a moment after the panel first shows; ask again
            // then, or the first keys go nowhere.
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(700));
                show_panel();
            });
        }
        dock::start(panel.clone(), screen_size, home);
        drag::install(|| PANEL.get().and_then(|p| p.window_number()));
        let _ = PANEL.set(panel);
        vec![WindowSpec::from_app("glide", app)]
    });
}

type Handles = (OverlayHandle<Panel>, Stages);

/// Build the engine. Its snapshots fan out to both overlays once they exist (`slot`).
fn start_engine() -> Option<(Engine, Arc<OnceLock<Handles>>)> {
    let slot: Arc<OnceLock<Handles>> = Arc::new(OnceLock::new());
    let targets = slot.clone();
    let desktop = Arc::new(glide_desktop::macos::MacDesktop::new());
    let engine = Engine::new(desktop, move |snap| {
        let Some((panel, stages)) = targets.get() else { return };
        let paused = matches!(snap.phase, glide_core::Phase::Paused { .. });
        stages.show(&snap.stage, paused, snap.panel);
        // The agent asked the user to point: picking opens with its question.
        picker::asked(snap.review.as_ref().filter(|r| r.kind == glide_core::ReviewKind::Point).map(|r| (r.id, r.prompt.clone())));
        panel.update(move |s, _| {
            let keys = s.show(snap);
            let Some(p) = PANEL.get() else { return };
            match keys {
                panel::Keys::Take => ready_to_type(p),
                panel::Keys::GiveBack => let_go(p),
                panel::Keys::Leave => {}
            }
        });
    });
    match engine {
        Ok(e) => Some((e, slot)),
        Err(err) => {
            eprintln!("glide: couldn't start the engine: {err}");
            None
        }
    }
}
