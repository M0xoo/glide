//! The Model sheet: which provider and model Glide's agent runs on. Opens from the menu bar
//! (Model…), centred on the main display, and closes with Esc or Done.
//!
//! Providers on the left, each with its state (signed in, not installed, needs a key, not
//! running); the one picked on the right with its models, its effort, and for key-based ones
//! the key field. Picking a model switches the agent at once (the engine restarts it).

use crate::panel::widgets::button;
use crate::theme::{self, font};
use glide_engine::{Engine, Settings};
use glide_provider::{Access, ModelInfo, Provider, NO_EXPERT};
use rune::{col, el, row, text, text_input, Cx, El, OverlayHandle, Shadow, SystemMaterial, TextEdit, TextStyle};
use std::sync::OnceLock;

pub const W: f32 = 560.0;
pub const H: f32 = 384.0;
const LIST_W: f32 = 168.0;
const RADIUS: f32 = 18.0;
const SMALL: TextStyle = TextStyle::new(11.5, 450.0);

static SHEET: OnceLock<OverlayHandle<Sheet>> = OnceLock::new();

/// What the sheet shows about one provider. Built off the main thread: health checks run CLIs
/// and ask local servers.
#[derive(Clone, Debug)]
pub struct Row {
    pub id: String,
    pub label: String,
    pub access: Access,
    /// Checked yet? Until then the row says "Checking…".
    pub checked: bool,
    pub ready: bool,
    pub detail: String,
    pub models: Vec<ModelInfo>,
    pub efforts: Vec<String>,
    pub any_model: bool,
    pub has_key: bool,
    /// The key comes from the environment (`OPENAI_API_KEY`, `GLIDE_KEY_…`), not the Keychain.
    pub env_key: bool,
    /// A local server that answers (it may still have no model).
    pub running: bool,
    /// The agent on this provider went offline with a sign-in error.
    pub signed_out: bool,
    /// Which check this row came from ([`Sheet::recheck`]).
    check: u64,
    /// The provider's default model, and (for the provider in use) the model settings asked
    /// for with the one it resolves to: worked out off the main thread with the check.
    default_model: String,
    resolved: Option<(String, String)>,
    /// For the provider in use: the model hard questions go to, and its effort. `None`: nobody
    /// to ask, or turned off.
    expert: Option<(String, Option<String>)>,
}

impl Row {
    fn quick(p: &dyn Provider) -> Self {
        Self {
            id: p.id().into(),
            label: p.label().into(),
            access: p.access(),
            checked: false,
            ready: false,
            detail: String::new(),
            models: Vec::new(),
            efforts: p.efforts().iter().map(|e| e.to_string()).collect(),
            any_model: p.accepts_any_model(),
            has_key: false,
            env_key: false,
            running: false,
            signed_out: false,
            check: 0,
            default_model: String::new(),
            resolved: None,
            expert: None,
        }
    }

    fn checked(p: &dyn Provider, current: &Settings) -> Self {
        let h = p.health();
        let api = matches!(p.access(), Access::ApiKey { .. });
        let has_key = api && glide_provider::keys::in_keychain(p.id());
        // `GLIDE_KEY_<ID>` wins over the Keychain; `OPENAI_API_KEY` and the like only stand in
        // when it has none.
        let env_key = api && (glide_provider::keys::in_env(p.id()) || (h.installed && !has_key));
        let resolved = (current.provider == p.id()).then(|| (current.model.clone(), glide_provider::resolve_model(p, &current.model)));
        let expert = resolved.as_ref().and_then(|(_, model)| {
            glide_provider::resolve_expert(p, current.experts.get(p.id()).map(String::as_str), model)
        });
        Self { checked: true, ready: h.installed, detail: h.detail, models: p.models(), has_key, env_key, running: h.version.is_some(), default_model: p.default_model(), resolved, expert, ..Self::quick(p) }
    }

    /// The word or two under its name.
    fn state(&self) -> String {
        if !self.checked {
            return "Checking…".into();
        }
        match (self.access, self.ready) {
            // Installed is all a CLI's check can tell; a sign-out shows once the agent hits it.
            (Access::Subscription, true) if self.signed_out => "Signed out".into(),
            (Access::Subscription, true) => "Ready".into(),
            (Access::Subscription, false) => "Not set up".into(),
            (Access::ApiKey { .. }, true) if self.env_key => "Key from environment".into(),
            (Access::ApiKey { .. }, true) => "Key saved".into(),
            (Access::ApiKey { .. }, false) => "Needs a key".into(),
            (Access::Local, true) if self.models.len() == 1 => "1 model".into(),
            (Access::Local, true) => format!("{} models", self.models.len()),
            (Access::Local, false) if self.running => "No models".into(),
            (Access::Local, false) => "Not running".into(),
        }
    }
}

pub struct Sheet {
    pub engine: Option<Engine>,
    pub rows: Vec<Row>,
    /// The provider whose models are on the right (not necessarily the one in use).
    pub open: String,
    /// What the agent runs on now.
    pub current: Settings,
    pub key: TextEdit,
    /// A model id typed in, for providers that take any (OpenRouter, Ollama).
    pub custom: TextEdit,
    /// The outcome of the last key save, shown under the field.
    /// A word on the last key change, and the provider it was for: shown only on that one.
    pub note: Option<(String, String)>,
    /// Bumped by every check, so an older, slower one can't overwrite a newer result.
    checks: u64,
    /// The list on the right is who hard questions go to, not the agent's models.
    pub expert_open: bool,
}

impl Sheet {
    pub fn new(engine: Option<Engine>) -> Self {
        let current = engine.as_ref().map(Engine::settings).unwrap_or_default();
        let rows = glide_provider::registry().iter().map(|p| Row::quick(&**p)).collect();
        Self { engine, rows, open: current.provider.clone(), current, key: TextEdit::new(""), custom: TextEdit::new(""), note: None, checks: 0, expert_open: false }
    }

    fn row(&self) -> Option<&Row> {
        self.rows.iter().find(|r| r.id == self.open).or(self.rows.first())
    }

    /// The model the agent uses for `row` if it's the current provider.
    /// From the row (already checked), so drawing never asks a provider for its models.
    fn model_in_use(&self, row: &Row) -> Option<String> {
        if self.current.provider != row.id {
            return None;
        }
        let wanted = self.current.model.trim();
        if row.models.iter().any(|m| m.id == wanted) {
            return Some(wanted.to_string());
        }
        if let Some((asked, resolved)) = &row.resolved {
            if asked == wanted {
                return Some(resolved.clone());
            }
        }
        // Just typed into the field and not checked yet: what was picked.
        if row.any_model && !wanted.is_empty() {
            return Some(wanted.to_string());
        }
        Some(row.default_model.clone()).filter(|m| !m.is_empty())
    }

    fn effort_in_use(&self, row: &Row) -> Option<String> {
        let p = glide_provider::by_id(&row.id)?;
        glide_provider::resolve_effort(&*p, self.current.effort.as_deref())
    }

    /// Run the agent on `model` of the open provider.
    fn choose(&mut self, model: &str) {
        let Some(row) = self.row().cloned() else { return };
        let Some(p) = glide_provider::by_id(&row.id) else { return };
        let model = model.to_string();
        self.apply(move |s| {
            s.switch_to(&row.id, &model, p.default_effort());
            s.effort = glide_provider::resolve_effort(&*p, s.effort.as_deref());
        });
    }

    fn choose_effort(&mut self, effort: &str) {
        let effort = effort.to_string();
        self.apply(move |s| s.effort = Some(effort));
    }

    /// Who hard questions go to on the provider in use: a model, or [`NO_EXPERT`].
    fn choose_expert(&mut self, model: &str) {
        let model = model.to_string();
        self.expert_open = false;
        self.apply(move |s| {
            s.experts.insert(s.provider.clone(), model);
        });
    }

    /// Change only what the sheet owns, on the settings as they are now: the mic switch or the
    /// pace may have changed since the sheet opened.
    fn apply(&mut self, change: impl FnOnce(&mut Settings)) {
        let mut s = self.engine.as_ref().map(Engine::settings).unwrap_or_else(|| self.current.clone());
        change(&mut s);
        self.current = s.clone();
        let id = s.provider.clone();
        if let Some(e) = &self.engine {
            e.set_settings(s);
        }
        if self.engine.is_some() {
            self.recheck(&id);
        }
    }

    fn save_key(&mut self) {
        let key = self.key.text.trim().to_string();
        if !key.is_empty() {
            self.key.clear();
            self.write_key(key, "Saved in your Keychain.");
        }
    }

    fn remove_key(&mut self) {
        self.write_key(String::new(), "Key removed.");
    }

    /// Save (or, empty, remove) the open provider's key off the main thread: the Keychain may be
    /// locked and wait on its dialog. Once it's written, the row is checked again and the agent,
    /// if it runs on this provider, starts again with the new key (or without one).
    fn write_key(&mut self, key: String, done: &'static str) {
        let Some(row) = self.row().cloned() else { return };
        self.note = Some((row.id.clone(), "Saving…".into()));
        let in_use = self.current.provider == row.id;
        let engine = self.engine.clone();
        std::thread::spawn(move || {
            let result = glide_provider::keys::set(&row.id, &key);
            let ok = result.is_ok();
            if ok && in_use {
                if let Some(e) = &engine {
                    e.restart_agent();
                }
            }
            if let Some(h) = SHEET.get() {
                h.update(move |s, _| {
                    s.note = Some((row.id.clone(), result.map(|()| done.to_string()).unwrap_or_else(|e| e)));
                    if ok {
                        s.recheck(&row.id);
                    }
                });
            }
        });
    }

    fn use_custom(&mut self) {
        let id = self.custom.text.trim().to_string();
        if !id.is_empty() {
            self.custom.clear();
            self.choose(&id);
        }
    }

    /// Check one provider again, off the main thread. Only the newest check of a row lands.
    fn recheck(&mut self, id: &str) {
        self.checks += 1;
        let check = self.checks;
        if let Some(r) = self.rows.iter_mut().find(|r| r.id == id) {
            r.check = check;
        }
        let id = id.to_string();
        let signed_out = self.signed_out_of(&id);
        let current = self.current.clone();
        std::thread::spawn(move || {
            let Some(p) = glide_provider::by_id(&id) else { return };
            let row = Row { signed_out, check, ..Row::checked(&*p, &current) };
            if let Some(h) = SHEET.get() {
                h.update(move |s, _| {
                    if let Some(r) = s.rows.iter_mut().find(|r| r.id == row.id && r.check == row.check) {
                        *r = row;
                    }
                });
            }
        });
    }

    /// The agent runs on `id` and went offline because it's signed out.
    fn signed_out_of(&self, id: &str) -> bool {
        let Some(e) = &self.engine else { return false };
        let snap = e.snapshot();
        self.current.provider == id && matches!(snap.phase, glide_core::Phase::Offline { .. }) && snap.provider.fix.starts_with("Sign in")
    }
}

pub fn install(handle: OverlayHandle<Sheet>) {
    let _ = SHEET.set(handle);
}

/// Bring the sheet up, on the provider in use, and check every provider again.
pub fn show() {
    let Some(h) = SHEET.get() else { return };
    h.update(|s, _| {
        s.current = s.engine.as_ref().map(Engine::settings).unwrap_or_default();
        s.open = s.current.provider.clone();
        s.note = None;
        s.expert_open = false;
        s.key.clear();
        for p in glide_provider::registry() {
            s.recheck(p.id());
        }
    });
    h.show();
    h.request_keys();
}

pub fn hide() {
    if let Some(h) = SHEET.get() {
        h.hide();
    }
}

pub fn on_key(_: &mut Sheet, ev: &rune::KeyEvent, _: &mut rune::Tx) -> bool {
    let esc = ev.key == rune::Key::Escape;
    if esc {
        hide();
    }
    esc
}

pub fn view(s: &Sheet, _cx: &mut Cx<Sheet>) -> El {
    col()
        .key("sheet")
        .w_full()
        .h_full()
        .child(header())
        .child(el().key("head-rule").w_full().h(1.0).fill(theme::hairline()))
        .child(row().key("cols").w_full().grow(1.0).min_h(0.0).child(providers(s)).child(el().key("col-rule").w(1.0).h_full().fill(theme::hairline())).child(detail(s)))
        .radius(RADIUS)
        .continuous_corners()
        .clip_rounded(RADIUS)
        .fill(theme::frost())
        .border(1.0, theme::hairline())
        .box_shadow(Shadow::core_animation(0.0, 0.5, 1.5, theme::BLACK.alpha(0.35)))
        .box_shadow(Shadow::core_animation(0.0, 14.0, 32.0, theme::BLACK.alpha(0.45)))
        .system_material(SystemMaterial::Glass)
}

fn header() -> El {
    row()
        .key("head")
        .w_full()
        .items_center()
        .px(16.0)
        .py(10.0)
        .child(text("Model").font(font::HEADING).color(theme::text()))
        .child(el().grow(1.0))
        .child(button("done", "Done", false, |_: &mut Sheet| hide()))
}

fn providers(s: &Sheet) -> El {
    let items: Vec<El> = s
        .rows
        .iter()
        .map(|r| {
            let open = r.id == s.open;
            let id = r.id.clone();
            let in_use = r.id == s.current.provider;
            let name = row().gap(6.0).items_center().child(text(r.label.clone()).font(font::LABEL).color(if open { theme::accent() } else { theme::text() })).children(in_use.then(|| crate::panel::widgets::dot(theme::success(), false).size(6.0, 6.0)));
            col()
                .key(format!("prov-{}", r.id))
                .role("button")
                .label(format!("{}, {}", r.label, r.state()))
                .focusable(true)
                .w_full()
                .px(14.0)
                .py(7.0)
                .gap(1.0)
                .fill(if open { theme::well() } else { theme::BLACK.alpha(0.0) })
                .hover_fill(theme::well_hover())
                .child(name)
                .child(text(r.state()).font(SMALL).color(theme::text_faint()))
                .on_press(move |s: &mut Sheet| {
                    s.open = id.clone();
                    s.note = None;
                    s.expert_open = false;
                    s.key.clear();
                })
        })
        .collect();
    col().key("providers").w(LIST_W).h_full().py(6.0).children(items)
}

fn detail(s: &Sheet) -> El {
    let Some(r) = s.row() else { return el() };
    let mut c = col().key(format!("detail-{}", r.id)).grow(1.0).h_full().min_w(0.0).px(8.0).py(6.0).gap(2.0);
    if !r.checked {
        return c.child(text("Checking…").font(font::DETAIL).color(theme::text_faint()).mx(8.0).my(6.0));
    }
    let in_use = s.model_in_use(r);
    if r.ready && s.expert_open && in_use.is_some() {
        return c.children(expert_list(r, in_use.as_deref().unwrap_or_default()));
    }
    // Models: only when the provider can run them; otherwise what it needs.
    if r.ready {
        let mut models = r.models.clone();
        // A model typed in earlier that isn't listed stays visible, ticked.
        if let Some(m) = in_use.as_ref().filter(|m| !models.iter().any(|x| &x.id == *m)) {
            models.push(ModelInfo::new(m, m, ""));
        }
        let rows: Vec<El> = models.iter().map(|m| model_row(m, in_use.as_deref() == Some(m.id.as_str()))).collect();
        c = c.child(col().key("models").w_full().max_h(if r.efforts.is_empty() { 220.0 } else { 172.0 }).min_h(0.0).scroll(rune::ScrollSpec::default()).scroll_edge_fade(16.0).children(rows));
        if r.any_model {
            c = c.child(custom_model(s));
        }
        // Effort belongs to the session that's running: shown for the provider in use.
        if !r.efforts.is_empty() && in_use.is_some() {
            c = c.child(section("Effort")).child(efforts(r, s.effort_in_use(r)));
        }
        if in_use.is_some() {
            c = c.child(expert_row(r));
        }
    }
    // Not ready: what it needs comes first. Ready: models first, then how it runs.
    if !r.ready {
        c = c.child(note(&r.detail));
    }
    c = c.child(el().grow(1.0));
    if let Access::ApiKey { get_key_url } = r.access {
        c = c.child(key_field(s, r, get_key_url));
    }
    if r.ready {
        c = c.child(note(&r.detail));
    }
    c
}

fn model_row(m: &ModelInfo, ticked: bool) -> El {
    let id = m.id.clone();
    pick_row("model", m, ticked, move |s| s.choose(&id))
}

fn pick_row(key: &str, m: &ModelInfo, ticked: bool, on_press: impl Fn(&mut Sheet) + 'static) -> El {
    row()
        .key(format!("{key}-{}", m.id))
        .role("button")
        .label(format!("{} {}", m.label, m.note))
        .focusable(true)
        .w_full()
        .items_center()
        .gap(8.0)
        .px(8.0)
        .py(6.0)
        .radius(8.0)
        .hover_fill(theme::well_hover())
        .child(text(if ticked { "✓" } else { "" }).font(SMALL).color(theme::accent()).w(10.0))
        .child(text(m.label.clone()).font(font::LABEL).color(if ticked { theme::accent() } else { theme::text() }).shrink().max_lines(1))
        .child(el().grow(1.0))
        .child(text(m.note.clone()).font(SMALL).color(theme::text_faint()))
        .on_press(move |s: &mut Sheet| on_press(s))
}

fn section(label: &str) -> El {
    text(label.to_string()).font(SMALL).color(theme::text_faint()).mx(8.0).mt(8.0).mb(2.0)
}

fn efforts(r: &Row, current: Option<String>) -> El {
    let parts: Vec<El> = r
        .efforts
        .iter()
        .map(|e| {
            let on = current.as_deref() == Some(e.as_str());
            let effort = e.clone();
            row()
                .key(format!("effort-{e}"))
                .role("button")
                .label(format!("Effort {e}"))
                .grow(1.0)
                .center()
                .py(4.0)
                .radius(6.0)
                .fill(if on { theme::well_hover() } else { theme::BLACK.alpha(0.0) })
                .hover_fill(theme::well_hover())
                .child(text(capitalized(e)).font(SMALL).color(if on { theme::text() } else { theme::text_dim() }))
                .on_press(move |s: &mut Sheet| s.choose_effort(&effort))
        })
        .collect();
    row().key("efforts").mx(8.0).padding(2.0).gap(2.0).radius(8.0).fill(theme::well()).children(parts)
}

/// “Hard questions  Opus ›”: opens the list of who they can go to.
fn expert_row(r: &Row) -> El {
    let who = match &r.expert {
        None => "Off".to_string(),
        Some((id, effort)) => {
            let label = r.models.iter().find(|m| &m.id == id).map_or(id.as_str(), |m| m.label.as_str());
            match effort {
                Some(e) => format!("{label}, {e} effort"),
                None => label.to_string(),
            }
        }
    };
    row()
        .key("expert")
        .role("button")
        .label(format!("Hard questions: {who}"))
        .focusable(true)
        .w_full()
        .items_center()
        .gap(8.0)
        .px(8.0)
        .py(6.0)
        .mt(6.0)
        .radius(8.0)
        .hover_fill(theme::well_hover())
        .child(text("Hard questions").font(font::LABEL).color(theme::text()))
        .child(el().grow(1.0))
        .child(text(who).font(SMALL).color(theme::text_dim()).shrink().max_lines(1))
        .child(text("›").font(font::LABEL).color(theme::text_faint()))
        .on_press(|s: &mut Sheet| s.expert_open = true)
}

/// Every model but the agent's own (`in_use`): that one would be no help.
fn expert_list(r: &Row, in_use: &str) -> Vec<El> {
    let current = r.expert.as_ref().map_or(NO_EXPERT, |(id, _)| id.as_str());
    let back = row()
        .key("expert-back")
        .role("button")
        .label("Back to models")
        .focusable(true)
        .items_center()
        .gap(6.0)
        .px(8.0)
        .py(6.0)
        .radius(8.0)
        .hover_fill(theme::well_hover())
        .child(text("‹").font(font::LABEL).color(theme::text_faint()))
        .child(text("Hard questions go to").font(font::LABEL).color(theme::text()))
        .on_press(|s: &mut Sheet| s.expert_open = false);
    let off = ModelInfo::new(NO_EXPERT, "Off", "");
    let rows: Vec<El> = r.models.iter().filter(|m| m.id != in_use).chain([&off]).map(|m| {
        let id = m.id.clone();
        pick_row("expert", m, current == m.id, move |s| s.choose_expert(&id))
    }).collect();
    vec![
        back,
        col().key("experts").w_full().max_h(220.0).min_h(0.0).scroll(rune::ScrollSpec::default()).scroll_edge_fade(16.0).children(rows),
        note("When part of a request takes careful reasoning, Glide asks this model and keeps working while it thinks."),
    ]
}

fn custom_model(s: &Sheet) -> El {
    let field = text_input(&s.custom, font::DETAIL)
        .key("custom-model")
        .label("Another model")
        .placeholder("Another model id, then Return", theme::text_faint())
        .color(theme::text())
        .w_full()
        .single_line()
        .on_edit(|s: &mut Sheet| &mut s.custom)
        .on_submit(|s: &mut Sheet, _| s.use_custom());
    row().key("custom-box").mx(8.0).mt(4.0).px(9.0).py(6.0).radius(8.0).fill(theme::well()).child(field)
}

fn key_field(s: &Sheet, r: &Row, get_key_url: &str) -> El {
    let field = text_input(&s.key, font::DETAIL)
        .key("api-key")
        .label(format!("{} API key", r.label))
        .placeholder(if r.has_key { "Paste a new key to replace it" } else { "Paste your API key" }, theme::text_faint())
        .color(theme::text())
        .secure()
        .w_full()
        .single_line()
        .on_edit(|s: &mut Sheet| &mut s.key)
        .on_submit(|s: &mut Sheet, _| s.save_key());
    let url = get_key_url.to_string();
    let mut links = row().gap(12.0).items_center().child(link("get-key", "Get a key", move |_: &mut Sheet| {
        let _ = std::process::Command::new("/usr/bin/open").arg(&url).spawn();
    }));
    if r.has_key {
        links = links.child(link("remove-key", "Remove key", |s: &mut Sheet| s.remove_key()));
    }
    let env_note = r.env_key.then(|| "Using the key from your environment.".to_string());
    if let Some(n) = s.note.as_ref().filter(|(id, _)| *id == r.id).map(|(_, n)| n).or(env_note.as_ref()) {
        links = links.child(el().grow(1.0)).child(text(n.clone()).font(SMALL).color(theme::text_dim()));
    }
    col()
        .key("key")
        .mx(8.0)
        .mb(6.0)
        .gap(6.0)
        .child(row().key("key-row").w_full().gap(6.0).items_center().child(row().grow(1.0).min_w(0.0).px(9.0).py(6.0).radius(8.0).fill(theme::well()).child(field)).child(button("save-key", "Save", true, |s: &mut Sheet| s.save_key())))
        .child(links)
}

fn link<S: 'static>(key: &str, label: &str, on_press: impl Fn(&mut S) + 'static) -> El {
    row()
        .key(key.to_string())
        .role("link")
        .label(label.to_string())
        .focusable(true)
        .child(text(label.to_string()).font(SMALL).color(theme::accent()))
        .on_press(on_press)
}

fn note(detail: &str) -> El {
    if detail.trim().is_empty() {
        return el();
    }
    col().key("note").mx(8.0).my(6.0).px(10.0).py(7.0).radius(8.0).fill(theme::well()).child(text(detail.replace('`', "")).font(SMALL).color(theme::text_dim()).wrap().max_lines(4))
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The sheet for headless previews: fixed rows, no engine.
pub fn preview_rows() -> Vec<Row> {
    let m = |id: &str, label: &str, note: &str| ModelInfo::new(id, label, note);
    let row = |id: &str, label: &str, access: Access, ready: bool, detail: &str, models: Vec<ModelInfo>, efforts: &[&str], any: bool| Row {
        id: id.into(),
        label: label.into(),
        access,
        checked: true,
        ready,
        detail: detail.into(),
        models,
        efforts: efforts.iter().map(|e| e.to_string()).collect(),
        any_model: any,
        has_key: ready && matches!(access, Access::ApiKey { .. }),
        env_key: false,
        running: false,
        signed_out: false,
        check: 0,
        default_model: String::new(),
        resolved: None,
        expert: None,
    };
    vec![
        row("claude", "Claude", Access::Subscription, true, "Runs on your Claude subscription through Claude Code, which also hears what you say: while you talk, the sound goes to Anthropic to be written down.", vec![m("haiku", "Haiku", "fastest"), m("sonnet", "Sonnet", "balanced"), m("opus", "Opus", "smartest")], &["low", "medium", "high"], false),
        row("codex", "Codex", Access::Subscription, true, "Runs on your ChatGPT plan through the Codex CLI. On a plan with voice it also hears what you say: while you talk, the sound goes to OpenAI to be written down, and the minutes count against your Codex usage.", vec![m("gpt-6-luna", "GPT-6 Luna", "fastest"), m("gpt-5.6-luna", "GPT-5.6 Luna", "smarter")], &["medium", "high", "xhigh", "max"], false),
        row("gemini", "Gemini", Access::Subscription, false, "Gemini CLI isn't installed. Install it with `npm install -g @google/gemini-cli`, run `gemini` once to sign in, then reopen Glide.", vec![], &[], false),
        row("antigravity", "Antigravity", Access::Subscription, true, "Runs on your Google account through the Antigravity CLI.", vec![m("gemini-helium", "Gemini Helium", "fastest"), m("gemini-4-hydrogen", "Gemini Hydrogen", "fast"), m("gemini-4-carbon", "Gemini Carbon", "balanced"), m("gemini-4-neon", "Gemini Neon", "smartest"), m("claude-sonnet-5-5", "Claude Sonnet 5.5", "Claude"), m("claude-opus-5-5", "Claude Opus 5.5", "Claude, smartest")], &["low", "medium", "high", "xhigh"], false),
        row("openai", "OpenAI", Access::ApiKey { get_key_url: "https://platform.openai.com/api-keys" }, false, "Add your OpenAI API key to use it.", vec![], &[], false),
        row("openrouter", "OpenRouter", Access::ApiKey { get_key_url: "https://openrouter.ai/keys" }, true, "Runs on your OpenRouter API key.", vec![m("anthropic/claude-haiku-5.5", "Claude Haiku 5.5", "fastest"), m("openai/gpt-6-luna", "GPT-6 Luna", "fast"), m("google/gemini-3.8-flash", "Gemini 3.8 Flash", "balanced"), m("anthropic/claude-sonnet-5.5", "Claude Sonnet 5.5", "smartest")], &[], true),
        row("ollama", "Ollama", Access::Local, true, "Runs on this Mac: 2 models pulled.", vec![m("nemotron-3.5-bolt:e4b", "nemotron-3.5-bolt:e4b", "7.2 GB"), m("qwen3-vl:8b-instruct", "qwen3-vl:8b-instruct", "6.2 GB")], &[], true),
    ]
}

pub fn preview(open: &str, provider: &str, model: &str) -> Sheet {
    let mut s = Sheet::new(None);
    s.rows = preview_rows();
    s.open = open.into();
    s.current = Settings { provider: provider.into(), model: model.into(), ..Settings::default() };
    for r in &mut s.rows {
        let (expert, effort) = match r.id.as_str() {
            "claude" => ("opus", Some("medium")),
            "openrouter" => ("anthropic/claude-sonnet-5.5", Some("medium")),
            _ => continue,
        };
        r.expert = Some((expert.into(), effort.map(String::from)));
    }
    s
}
