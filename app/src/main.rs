//! Glide: a native, GPU-rendered (Rune) front for the engine.
//!
//! One windowless accessory app with two overlays on the main display:
//! - `panel`: one slim glass line you type into (takes keys on demand, never activates the
//!   app; drag it anywhere and it stays there);
//! - `stage`: a full-screen, click-through layer where the work shows: the agent's cursor,
//!   targets, marks and what it says.
//!
//! Both are excluded from screen capture, so the agent never sees Glide itself.

mod dock;
mod panel;
mod preview;
mod scenes;
mod stage;
mod theme;

use glide_engine::Engine;
use panel::Panel;
use rune::{
    App, AppSpec, Cx, DisplayTarget, El, KeyPolicy, OverlayHandle, OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec,
    RunOptions, ScreenEdge, Align, Tx, WindowSpec,
};
use stage::StageView;
use std::sync::{Arc, OnceLock};

static PANEL: OnceLock<OverlayHandle<Panel>> = OnceLock::new();

/// Where the panel starts: bottom centre.
fn home() -> OverlayPlacement {
    OverlayPlacement::Edge { edge: ScreenEdge::Bottom, margin: theme::size::BOTTOM_MARGIN, align: Align::Center, inset: 0.0 }
}

/// Where the user left the panel last time, else home.
fn start_at() -> OverlayPlacement {
    dock::saved(screen_size(), (theme::size::PANEL_W, 44.0)).unwrap_or_else(home)
}

fn panel_spec() -> OverlaySpec<Panel> {
    OverlaySpec::new("panel", (theme::size::PANEL_W, 44.0), panel::view)
        .options(OverlayOptions {
            placement: Some(start_at()),
            display: DisplayTarget::Primary,
            level: OverlayLevel::AboveStatus,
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

fn stage_spec() -> OverlaySpec<StageView> {
    OverlaySpec::new("stage", (1.0, 1.0), stage::view)
        .options(OverlayOptions {
            placement: Some(OverlayPlacement::FullScreen),
            display: DisplayTarget::Primary,
            level: OverlayLevel::AboveOverlays,
            exclude_from_capture: true,
            keys: KeyPolicy::None,
            input: OverlayInput::None,
            prewarm: true,
            ..Default::default()
        })
        .srgb_blend(true)
}

fn on_panel_focus(s: &mut Panel, focused: bool, _: &mut Tx) {
    s.set_focused(focused);
}

fn screen_size() -> (f32, f32) {
    use glide_desktop::Desktop;
    let r = glide_desktop::macos::MacDesktop::new().screen();
    (r.w as f32, r.h as f32)
}

/// ⌥Space: show the panel and put the cursor in its field, or hide it.
fn toggle_panel(_: &mut Hub, _: &mut Tx) {
    if let Some(p) = PANEL.get() {
        p.show();
        p.request_keys();
    }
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
        let mut app = App::new(AppSpec::new("Glide", (1.0, 1.0), Hub::default, hub_view)).windowless().global_shortcut("Alt+Space", toggle_panel);
        let engine = start_engine();
        let panel = app.overlay(panel_spec(), Panel::new(engine.as_ref().map(|(e, _)| e.clone())));
        let stage = app.overlay(stage_spec(), StageView { screen: screen_size(), ..StageView::default() });
        if let Some((engine, slot)) = engine {
            let _ = slot.set((panel.clone(), stage.clone()));
            engine.start();
            panel.show();
            stage.show();
            panel.request_keys();
        }
        dock::start(panel.clone(), screen_size().1);
        let _ = PANEL.set(panel);
        vec![WindowSpec::from_app("glide", app)]
    });
}

type Handles = (OverlayHandle<Panel>, OverlayHandle<StageView>);

/// Build the engine. Its snapshots fan out to both overlays once they exist (`slot`).
fn start_engine() -> Option<(Engine, Arc<OnceLock<Handles>>)> {
    let slot: Arc<OnceLock<Handles>> = Arc::new(OnceLock::new());
    let targets = slot.clone();
    let desktop = Arc::new(glide_desktop::macos::MacDesktop::new());
    let engine = Engine::new(desktop, move |snap| {
        let Some((panel, stage)) = targets.get() else { return };
        let paused = matches!(snap.phase, glide_core::Phase::Paused { .. });
        let staged = snap.stage.clone();
        stage.update(move |s, _| {
            s.stage = staged;
            s.paused = paused;
        });
        panel.update(move |s, _| s.snap = snap);
    });
    match engine {
        Ok(e) => Some((e, slot)),
        Err(err) => {
            eprintln!("glide: couldn't start the engine: {err}");
            None
        }
    }
}
