//! Fixed states for headless snapshots (`--window panel --snap out.png --scene working`) and
//! for checking the views without an agent.

use crate::panel::Panel;
use crate::stage::StageView;
use glide_core::*;

fn task() -> Task {
    let mut stack = TaskStack::default();
    let steps = [
        ("Open the Stripe dashboard", StepStatus::Done),
        ("Find the March invoice for Acme", StepStatus::Done),
        ("Copy the total into the budget sheet", StepStatus::Active),
        ("Email Sam the updated sheet", StepStatus::Pending),
    ]
    .map(|(t, s)| Step { text: t.into(), status: s })
    .to_vec();
    stack.set_plan(Some("Update the Q1 budget".into()), Some(steps), vec![("invoice_total".into(), "$4,120".into()), ("month".into(), "March".into())]);
    stack.current().cloned().expect("plan set")
}

fn feed(items: &[(FeedKind, &str)]) -> Vec<FeedItem> {
    let mut f = Feed::default();
    for (k, t) in items {
        f.push(*k, *t);
    }
    f.items()
}

fn base(p: &mut Panel) {
    // The panel low on the screen, its card above (the *_top scenes park it at the top).
    crate::dock::set_side(crate::dock::Side::Bottom);
    p.snap.permissions = Permissions { accessibility: true, screen_recording: true };
    p.snap.provider = ProviderView { label: "Claude".into(), fix: "Sign in to Claude".into(), model: "sonnet".into(), ready: true, detail: String::new() };
}

pub fn idle(p: &mut Panel) {
    base(p);
    p.snap.phase = Phase::Idle;
}

pub fn working(p: &mut Panel) {
    base(p);
    p.snap.phase = Phase::Acting;
    p.snap.task = Some(task());
    p.snap.narration = "Copying the March total into cell C14 of the budget sheet.".into();
    p.snap.background = vec![BgTask { id: 9, title: "Hotel prices in Lisbon, 12–14 April".into(), status: BgStatus::Running, result: None, delivered: false }];
    p.snap.feed = feed(&[
        (FeedKind::User, "Update the Q1 budget with the March Acme invoice and send it to Sam"),
        (FeedKind::Action, "Open dashboard.stripe.com/invoices"),
        (FeedKind::Action, "Click [14]"),
        (FeedKind::User, "also check hotel prices in Lisbon for 12–14 April"),
        (FeedKind::Notice, "Started in the background: Hotel prices in Lisbon, 12–14 April"),
        (FeedKind::Action, "Open Numbers"),
    ]);
}

pub fn typing(p: &mut Panel) {
    working(p);
    p.draft = rune::TextEdit::new("Actually, skip the email for now. Just save the sheet and tell me the new total.");
}

pub fn review(p: &mut Panel) {
    working(p);
    p.snap.phase = Phase::Waiting;
    p.snap.narration.clear();
    p.snap.review = Some(Review {
        id: 3,
        kind: ReviewKind::Confirm { risk: Risk::High, auto_approve_at_ms: None },
        prompt: "Send the email to Sam with Q1-budget.numbers attached".into(),
        detail: Some("To: sam@acme.co · Subject: Updated Q1 budget".into()),
    });
}

pub fn answer(p: &mut Panel) {
    idle(p);
    p.snap.reply = Some(glide_core::Reply {
        id: 7,
        text: "Three hotels have rooms for **12–14 April** under €150 a night:\n\n1. **Memmo Alfama**: €142, rooftop pool, 4.7★\n2. **Hotel das Flores**: €118, breakfast included\n3. **LX Boutique**: €96, near Cais do Sodré\n\nPrices are from `booking.com`, checked just now. [See them all](https://www.booking.com).\n\n> Memmo has only 2 rooms left at this price.".into(),
    });
}

/// Training Glide to the user's voice: the fourth phrase, the third just misheard and learned.
pub fn training(p: &mut Panel) {
    idle(p);
    p.snap.voice.hands_free = true;
    p.snap.voice.state = glide_core::VoiceState::Listening;
    let mut t = glide_core::training::Training::new(glide_core::training::phrases(
        &["Google Chrome".into(), "Notes".into(), "Slack".into(), "Mail".into()],
    ));
    let is_word = |w: &str| !w.eq_ignore_ascii_case("chronodan");
    t.heard("Open Chrome.", is_word);
    t.heard("Scroll down.", is_word);
    t.heard("Close Chronodan.", is_word);
    p.snap.training = Some(t);
}

/// "Check for Updates…" found a newer release.
pub fn update(p: &mut Panel) {
    idle(p);
    let release = glide_update::parse_release(
        r#"{"tag_name":"v0.3.0","html_url":"https://github.com/M0xoo/glide/releases/tag/v0.3.0","assets":[{"name":"Glide.zip","browser_download_url":"u"}]}"#,
    )
    .expect("release");
    let current = glide_update::Version::parse("0.2.0").expect("version");
    let text = crate::updates::message(&current, &glide_update::Status::Available(release)).unwrap_or_default();
    p.snap.reply = Some(glide_core::Reply { id: 9, text });
}

/// An answer longer than the card: it scrolls; the panel stays its size.
pub fn long_answer(p: &mut Panel) {
    idle(p);
    let steps: String = (1..=14).map(|i| format!("{i}. Step {i}: open the **settings** and check `option-{i}`\n")).collect();
    p.snap.reply = Some(glide_core::Reply { id: 8, text: format!("## How to set it up\n\n{steps}\nThat's all.") });
}

pub fn ask(p: &mut Panel) {
    working(p);
    p.snap.phase = Phase::Waiting;
    p.snap.narration.clear();
    p.snap.review = Some(Review {
        id: 4,
        kind: ReviewKind::Ask {
            options: vec!["Lisbon, Portugal".into(), "Lisbon, Ohio".into(), "Both, and compare the prices for those nights".into()],
        },
        prompt: "There are two Lisbons in your recent searches. Which one should I look up hotels in for 12–14 April?".into(),
        detail: None,
    });
}

pub fn paused(p: &mut Panel) {
    working(p);
    p.snap.phase = Phase::Paused { took_over: true };
    p.snap.narration.clear();
    let mut stack = TaskStack::default();
    stack.set_plan(Some("Update the Q1 budget".into()), Some(task().steps), vec![]);
    stack.push("Reply to Dana on Slack".into());
    p.snap.paused_tasks = stack.paused().to_vec();
    p.snap.task = stack.current().cloned();
    p.snap.feed.push(FeedItem { id: 99, kind: FeedKind::Route, text: "You took over, so Glide paused. Say “continue” when you're done.".into() });
}

pub fn setup(p: &mut Panel) {
    p.snap.phase = Phase::Idle;
    p.snap.permissions = Permissions { accessibility: true, screen_recording: false };
}

pub fn stage_acting(s: &mut StageView) {
    // As the quiet stage draws it: a ring on what Glide is about to click (no label: the click
    // speaks for itself) and one mark it draws on purpose, labelled.
    s.stage = Stage {
        cursor: Some(Point { x: 640.0, y: 410.0 }),
        target: Some(Annotation { id: 1, rect: Rect::new(560.0, 392.0, 160.0, 36.0), label: String::new(), until_ms: u64::MAX }),
        annotations: vec![Annotation { id: 2, rect: Rect::new(980.0, 220.0, 220.0, 120.0), label: "Total: $4,120".into(), until_ms: u64::MAX }],
        driving: true,
        caption: None,
        picked: None,
        watched: None,
    };
}

/// Glide driving, its pointer alone (no target), for the cursor and its trail.
pub fn stage_cursor(s: &mut StageView) {
    s.stage.driving = true;
    s.stage.cursor = Some(Point { x: 420.0, y: 300.0 });
}

/// An area picked, waiting for the question: the panel's chip and the ring on screen.
pub fn picked(p: &mut Panel) {
    p.snap.phase = Phase::Idle;
    p.snap.permissions = Permissions { accessibility: true, screen_recording: true };
    p.snap.stage.picked = Some(PICKED);
}

pub fn stage_picked(s: &mut StageView) {
    s.stage.picked = Some(PICKED);
}

/// Picking: the box being dragged out.
pub fn stage_picking(s: &mut StageView) {
    s.picking = true;
    s.drag = Some([520.0, 300.0, 360.0, 180.0]);
}

/// Picking, before the drag: the one-line hint.
pub fn stage_pick_hint(s: &mut StageView) {
    s.picking = true;
    s.pick_keys = true;
}

/// The agent asked the user to point: its question leads the hint.
pub fn stage_pick_asked(s: &mut StageView) {
    s.picking = true;
    s.pick_keys = true;
    s.pick_hint = Some("Which of these photos should go in the album?".into());
}

const PICKED: glide_core::Pick = glide_core::Pick::Area(Rect::new(520.0, 300.0, 360.0, 180.0));

/// Hands-free voice on while the agent works: the panel shows the work, not "Listening".
pub fn working_voice(p: &mut Panel) {
    working(p);
    p.snap.voice = glide_core::VoiceView { state: glide_core::VoiceState::Listening, hands_free: true, ..Default::default() };
}

/// Paused mid-watch, the mic on: the most the line ever has to fit.
pub fn paused_watching(p: &mut Panel) {
    paused(p);
    a_watch(p, 134);
    p.snap.voice = glide_core::VoiceView { state: glide_core::VoiceState::Listening, hands_free: true, ..Default::default() };
}

/// Paused, and saying what's next.
pub fn paused_talking(p: &mut Panel) {
    talking(p);
    p.snap.phase = Phase::Paused { took_over: false };
}

/// Working beside a watch, the mic on.
pub fn working_watching(p: &mut Panel) {
    working_voice(p);
    a_watch(p, 134);
}

/// Idle with the mic on.
pub fn listening(p: &mut Panel) {
    idle(p);
    p.snap.voice = glide_core::VoiceView { state: glide_core::VoiceState::Listening, hands_free: true, level: 0.4, ..Default::default() };
}

/// A moment of speech, for the wave.
fn a_voice(p: &mut Panel) {
    p.wave.pose([0.1, 0.3, 0.12, 0.2, 0.5, 0.7, 0.35, 0.3, 0.8, 0.95, 0.6, 0.7, 0.9]);
}

/// A made-up voice at time `t` (seconds), for the wave: syllables in phrases, with pauses between.
pub fn speak(p: &mut Panel, t: f64, _: &mut rune::Tx) -> bool {
    let level = |t: f64| {
        let phrase = if t % 2.6 < 1.9 { 1.0 } else { 0.0 };
        let syllable = (t * 11.0).sin().abs() * (0.55 + 0.45 * (t * 4.3).sin()) + 0.12 * (t * 37.0).sin().abs();
        (phrase * syllable).clamp(0.0, 1.0) as f32
    };
    // As the mic reports it: 20 levels a second, each held until the next.
    let heard = |t: f64| level((t * 20.0).floor() / 20.0);
    p.wave.pose_at(t, heard);
    true
}

/// Mid-task, a long name: the least room the wave and the place share.
pub fn talking_going(p: &mut Panel) {
    talking(p);
    p.snap.voice.going_to = "System Settings".into();
}

/// The same with a watch on: the chip and the wave, no place.
pub fn watching_going(p: &mut Panel) {
    working_watching(p);
    a_voice(p);
    p.snap.voice = glide_core::VoiceView { state: glide_core::VoiceState::Listening, hands_free: true, level: 0.6, speaking: true, going_to: "System Settings".into(), ..Default::default() };
}

/// Talking to Glide, on its way already.
pub fn speaking_going(p: &mut Panel) {
    speaking(p);
    p.snap.voice.going_to = "Wisp".into();
}

/// Talking to Glide.
pub fn speaking(p: &mut Panel) {
    idle(p);
    a_voice(p);
    p.snap.voice = glide_core::VoiceView { state: glide_core::VoiceState::Listening, hands_free: true, level: 0.7, speaking: true, ..Default::default() };
}

/// Talking mid-task, while the agent waits for them.
pub fn talking(p: &mut Panel) {
    working(p);
    a_voice(p);
    p.snap.voice = glide_core::VoiceView {
        state: glide_core::VoiceState::Listening,
        hands_free: true,
        level: 0.6,
        text: "actually make it Porto instead of Lisbon please".into(),
        ..Default::default()
    };
}

/// The answer with the panel parked near the top of the screen: the card opens below the line.
pub fn answer_top(p: &mut Panel) {
    answer(p);
    crate::dock::set_side(crate::dock::Side::Top);
}

/// A question with the panel parked near the top of the screen.
pub fn ask_top(p: &mut Panel) {
    ask(p);
    crate::dock::set_side(crate::dock::Side::Top);
}

fn a_watch(p: &mut Panel, elapsed_s: u64) {
    p.snap.watching = vec![Watching { id: 7, app: "Google Chrome".into(), what: "for the streamer's champion to die".into(), started_ms: 0, elapsed_s }];
}

pub fn watching(p: &mut Panel) {
    idle(p);
    a_watch(p, 134);
}

pub fn watching_tip(p: &mut Panel) {
    watching(p);
    p.watch_tip = Some(7);
}

/// Opus on a hard question while Glide is free again.
pub fn thinking(p: &mut Panel) {
    idle(p);
    p.snap.thinking = vec![Thinking { id: 8, model: "Opus".into(), question: "Which order of the eleven jobs costs the least in late fees?".into(), started_ms: 0, elapsed_s: 14 }];
}

/// The same while Glide does the rest of the request.
pub fn thinking_working(p: &mut Panel) {
    thinking(p);
    p.snap.phase = Phase::Acting;
}

pub fn thinking_tip(p: &mut Panel) {
    thinking(p);
    p.watch_tip = Some(8);
}

pub fn settings_expert(s: &mut crate::settings::Sheet) {
    *s = crate::settings::preview("claude", "claude", "sonnet");
    s.expert_open = true;
}

pub fn stage_watching(s: &mut StageView) {
    s.stage.watched = Some(Annotation { id: 7, rect: Rect::new(180.0, 90.0, 1080.0, 640.0), label: String::new(), until_ms: u64::MAX });
}

pub fn settings_claude(s: &mut crate::settings::Sheet) {
    *s = crate::settings::preview("claude", "claude", "sonnet");
}

pub fn settings_codex(s: &mut crate::settings::Sheet) {
    *s = crate::settings::preview("codex", "codex", "gpt-6-luna");
}

pub fn settings_openrouter(s: &mut crate::settings::Sheet) {
    *s = crate::settings::preview("openrouter", "openrouter", "anthropic/claude-haiku-5.5");
}

pub fn settings_openai(s: &mut crate::settings::Sheet) {
    *s = crate::settings::preview("openai", "claude", "sonnet");
}

pub fn settings_ollama(s: &mut crate::settings::Sheet) {
    *s = crate::settings::preview("ollama", "ollama", "nemotron-3.5-bolt:e4b");
}

pub fn settings_gemini(s: &mut crate::settings::Sheet) {
    *s = crate::settings::preview("gemini", "claude", "sonnet");
}

pub fn settings_antigravity(s: &mut crate::settings::Sheet) {
    *s = crate::settings::preview("antigravity", "antigravity", "gemini-helium");
}

pub fn offline(p: &mut Panel) {
    base(p);
    p.snap.provider = ProviderView { label: "Ollama".into(), fix: "Start Ollama".into(), model: "nemotron-3.5-bolt:e4b".into(), ready: false, detail: String::new() };
    p.snap.phase = Phase::Offline { reason: "Ollama isn't running.".into() };
}
