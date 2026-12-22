//! Headless previews: each overlay view as its own window over a wallpaper-like backdrop,
//! so Rune's tooling can render it:
//! `GLIDE_PREVIEW=panel glide --snap out.png --scene working` (or `GLIDE_PREVIEW=stage`).

use crate::panel::{self, Panel};
use crate::scenes;
use crate::stage::{self, StageView};
use rune::{col, oklch, AppSpec, Cx, El};

/// Which view to preview, from `GLIDE_PREVIEW`.
pub fn requested() -> Option<String> {
    std::env::var("GLIDE_PREVIEW").ok()
}

pub fn run(which: &str) {
    if which == "settings" {
        rune::run(AppSpec {
            scenes: &[("claude", scenes::settings_claude), ("expert", scenes::settings_expert), ("codex", scenes::settings_codex), ("openrouter", scenes::settings_openrouter), ("openai", scenes::settings_openai), ("ollama", scenes::settings_ollama), ("gemini", scenes::settings_gemini), ("antigravity", scenes::settings_antigravity)],
            ..AppSpec::new("settings", (crate::settings::W + 80.0, crate::settings::H + 80.0), || crate::settings::Sheet::new(None), settings_view)
        });
    } else if which == "stage" {
        rune::run(AppSpec { scenes: &[("acting", scenes::stage_acting), ("picked", scenes::stage_picked), ("picking", scenes::stage_picking), ("pick_hint", scenes::stage_pick_hint), ("pick_asked", scenes::stage_pick_asked), ("cursor", scenes::stage_cursor), ("watching", scenes::stage_watching)], ..AppSpec::new("stage", (1440.0, 900.0), StageView::default, stage_view) });
    } else if which == "voice" {
        // Someone talking, to see the wave move: `GLIDE_PREVIEW=voice glide --video out.mp4 --duration 6`.
        rune::run(AppSpec {
            scenes: &[("speaking", scenes::speaking), ("speaking_going", scenes::speaking_going), ("talking_going", scenes::talking_going), ("watching_going", scenes::watching_going), ("talking", scenes::talking), ("paused_talking", scenes::paused_talking)],
            poll: Some(scenes::speak),
            ..AppSpec::new("panel", (crate::theme::size::PANEL_W + 80.0, 124.0), || Panel::new(None), panel_view)
        });
    } else {
        rune::run(AppSpec {
            scenes: &[("idle", scenes::idle), ("working", scenes::working), ("typing", scenes::typing), ("working_voice", scenes::working_voice), ("listening", scenes::listening), ("speaking", scenes::speaking), ("talking", scenes::talking), ("review", scenes::review), ("ask", scenes::ask), ("answer", scenes::answer), ("long_answer", scenes::long_answer), ("update", scenes::update), ("paused", scenes::paused), ("setup", scenes::setup), ("answer_top", scenes::answer_top), ("ask_top", scenes::ask_top), ("picked", scenes::picked), ("training", scenes::training), ("watching", scenes::watching), ("thinking", scenes::thinking), ("thinking_working", scenes::thinking_working), ("thinking_tip", scenes::thinking_tip), ("watching_tip", scenes::watching_tip), ("offline", scenes::offline), ("paused_watching", scenes::paused_watching), ("paused_talking", scenes::paused_talking), ("working_watching", scenes::working_watching)],
            ..AppSpec::new("panel", (360.0, 520.0), || Panel::new(None), panel_view)
        });
    }
}

fn wallpaper() -> El {
    // GLIDE_PREVIEW_LIGHT: a white page, as most apps are.
    if std::env::var_os("GLIDE_PREVIEW_LIGHT").is_some() {
        return col().w_full().h_full().fill(rune::Color::WHITE);
    }
    col().w_full().h_full().linear_gradient(2.2, [(0.0, oklch(0.32, 0.09, 250.0)), (0.55, oklch(0.24, 0.07, 300.0)), (1.0, oklch(0.18, 0.05, 20.0))])
}

fn panel_view(s: &Panel, cx: &mut Cx<Panel>) -> El {
    // Where the panel sits on screen: low (the card above), or parked near the top.
    let w = wallpaper().padding(40.0);
    let w = if crate::dock::card_below() { w.justify_start() } else { w.justify_end() };
    w.child(panel::view(s, cx))
}

fn settings_view(s: &crate::settings::Sheet, cx: &mut Cx<crate::settings::Sheet>) -> El {
    wallpaper().padding(40.0).child(crate::settings::view(s, cx))
}

fn stage_view(s: &StageView, cx: &mut Cx<StageView>) -> El {
    // A press moves Glide's pointer there, so a `--script` can show it travel (and its trail).
    wallpaper().key("desk").on_drag(|s: &mut StageView, d: &mut rune::Drag, _| {
        if d.phase == rune::Phase::Down {
            s.stage.cursor = Some(glide_core::Point { x: f64::from(d.x), y: f64::from(d.y) });
        }
    }).child(stage::view(s, cx))
}
