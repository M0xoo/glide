//! A question or confirmation from Glide: the one time the panel grows. It opens above the line
//! (below it when the panel is parked near the top of the screen)
//! with the question in full and its answers as chips that wrap, so nothing is cut, and closes
//! as soon as it's answered. The line below stays live: typing or saying an answer works too.
//! From the keyboard: arrows or a number pick an answer, Return sends it.

use super::widgets::chip;
use super::Panel;
use crate::theme::{self, font};
use glide_core::{Review, ReviewKind, Risk, Verdict};
use rune::{col, row, text, El, Key, KeyEvent, Tx};
use std::time::{Duration, Instant};

/// The most answer chips shown; the line below takes anything else.
const MAX_OPTIONS: usize = 4;

/// A Return this soon after the question opened was meant for something else.
const SETTLE: Duration = Duration::from_millis(500);

/// `below`: it opens under the line (the panel is near the top), so its room is on the other side.
pub fn view(s: &Panel, r: &Review, below: bool) -> El {
    let (top, bottom) = if below { (2.0, 12.0) } else { (12.0, 2.0) };
    let mut card = col().key("question").w_full().gap(8.0).px(14.0).pt(top).pb(bottom).no_window_drag();
    card = card.child(text(r.prompt.clone()).font(font::QUESTION).color(theme::text()).wrap().max_lines(5));
    if let Some(d) = r.detail.as_deref().filter(|d| !d.trim().is_empty()) {
        card = card.child(text(d.to_string()).font(font::DETAIL).color(theme::text_dim()).wrap().max_lines(2));
    }
    card.child(answers(r, s.picked(r)))
}

/// The answers shown, in order: what each chip says and what pressing it sends.
fn choices(r: &Review) -> Vec<(String, Verdict)> {
    match &r.kind {
        ReviewKind::Confirm { risk, .. } => vec![
            ("Cancel".into(), Verdict::Denied),
            (if *risk == Risk::High { "Do it" } else { "Go now" }.into(), Verdict::Approved),
        ],
        ReviewKind::Ask { options } => options.iter().take(MAX_OPTIONS).map(|o| (o.clone(), Verdict::Answer(o.clone()))).collect(),
        // Answered on screen (the picker shows the question) or in the line.
        ReviewKind::Point => vec![],
    }
}

/// What Return takes until the user picks another: the first option, or going ahead.
fn first_pick(r: &Review) -> usize {
    usize::from(matches!(r.kind, ReviewKind::Confirm { .. }))
}

fn answers(r: &Review, picked: usize) -> El {
    let chips = choices(r).into_iter().enumerate().map(|(i, (label, _))| {
        let id = r.id;
        chip(&format!("answer-{}", i + 1), i + 1, &label, i == picked, move |s: &mut Panel| s.answer(id, i))
    });
    row().key("answers").w_full().flex_wrap().gap(6.0).children(chips)
}

/// The open question's keyboard side: which answer is highlighted.
pub struct Asking {
    pub id: u64,
    /// When it opened: a Return already on its way then isn't an answer.
    opened: Instant,
    picked: usize,
    /// The digit that picked it, while nothing followed: more typing makes it the start of a
    /// typed answer ("3 nights").
    digit: Option<String>,
    /// Sent (the snapshot that closes the card comes a moment later).
    pub sent: Option<Verdict>,
    /// The panel took the keyboard for it, so it gives it back.
    pub took_keys: bool,
}

impl Asking {
    pub fn new(r: &Review, opened: Instant) -> Self {
        Self { id: r.id, opened, picked: first_pick(r), digit: None, sent: None, took_keys: false }
    }
}

/// Whether the question waits for an answer however long it takes: then the panel takes the
/// keyboard. A countdown goes ahead by itself, so it leaves the keyboard where it is.
pub fn wants_keys(r: &Review) -> bool {
    match &r.kind {
        ReviewKind::Confirm { risk, .. } => *risk == Risk::High,
        ReviewKind::Ask { .. } => true,
        ReviewKind::Point => false,
    }
}

impl Panel {
    /// The highlighted answer.
    fn picked(&self, r: &Review) -> usize {
        self.asking.as_ref().filter(|a| a.id == r.id).map_or_else(|| first_pick(r), |a| a.picked)
    }

    /// Send answer `i` of question `id`, once.
    fn answer(&mut self, id: u64, i: usize) {
        let Some(r) = self.snap.review.as_ref().filter(|r| r.id == id) else { return };
        let Some((_, verdict)) = choices(r).into_iter().nth(i) else { return };
        if let Some(a) = self.asking.as_mut().filter(|a| a.id == id) {
            if a.sent.is_some() {
                return;
            }
            a.sent = Some(verdict.clone());
        }
        self.with_engine(|e| e.answer(verdict));
    }
}

/// Keys for the open question, before the line gets them: arrows and numbers move the
/// highlight, Return sends it. With text in the line the keys are the line's.
/// Whether the key was taken.
pub fn on_key(s: &mut Panel, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(r) = &s.snap.review else { return false };
    let (id, n) = (r.id, choices(r).len());
    let m = ev.mods;
    if n == 0 || !s.draft.text.is_empty() || m.cmd || m.ctrl || m.alt {
        return false;
    }
    let Some(a) = s.asking.as_mut().filter(|a| a.id == id) else { return false };
    let digit = a.digit.take();
    match &ev.key {
        Key::Left | Key::Up if !m.shift => a.picked = (a.picked + n - 1) % n,
        Key::Right | Key::Down if !m.shift => a.picked = (a.picked + 1) % n,
        Key::Enter if !m.shift => {
            if !tx.key_repeat() && a.opened.elapsed() >= SETTLE {
                let i = a.picked;
                s.answer(id, i);
            }
        }
        // Shift too: some layouts have the digits there.
        Key::Text(t) => match t.parse::<usize>() {
            Ok(k) if (1..=n).contains(&k) => {
                a.picked = k - 1;
                a.digit = Some(t.clone());
            }
            _ => {
                if let Some(d) = digit {
                    s.draft.insert(&d);
                }
                return false;
            }
        },
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::Keys;
    use rune::{Env, Mods, Runtime};

    fn asked(kind: ReviewKind, ago: Duration) -> Runtime<Panel> {
        let mut p = Panel::new(None);
        let r = Review { id: 4, kind, prompt: "Which one?".into(), detail: None };
        p.asking = Some(Asking::new(&r, Instant::now().checked_sub(ago).unwrap()));
        p.snap.review = Some(r);
        let mut rt = Runtime::new(p, crate::panel::view, (276.0, 400.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("composer", false));
        rt.frame(0.0);
        rt.frame(0.1);
        rt
    }

    fn cities() -> Runtime<Panel> {
        asked(ReviewKind::Ask { options: vec!["Lisbon".into(), "Porto".into(), "Faro".into()] }, SETTLE * 2)
    }

    fn high() -> ReviewKind {
        ReviewKind::Confirm { risk: Risk::High, auto_approve_at_ms: None }
    }

    fn press(rt: &mut Runtime<Panel>, keys: &[Key]) {
        for key in keys {
            rt.key(KeyEvent { key: key.clone(), mods: Mods::default() });
            rt.frame(0.02);
        }
    }

    fn typed(t: &str) -> Key {
        Key::Text(t.into())
    }

    fn sent(rt: &Runtime<Panel>) -> Option<Verdict> {
        rt.state.asking.as_ref().and_then(|a| a.sent.clone())
    }

    fn says(t: &str) -> Option<Verdict> {
        Some(Verdict::Answer(t.into()))
    }

    #[test]
    fn return_sends_the_highlighted_answer() {
        let mut rt = cities();
        press(&mut rt, &[Key::Enter]);
        assert_eq!(sent(&rt), says("Lisbon"));
    }

    #[test]
    fn arrows_move_the_highlight_and_wrap() {
        let mut rt = cities();
        press(&mut rt, &[Key::Right, Key::Down]);
        assert_eq!(sent(&rt), None, "moving isn't answering");
        press(&mut rt, &[Key::Right, Key::Up, Key::Enter]);
        assert_eq!(sent(&rt), says("Faro"));
    }

    #[test]
    fn a_number_picks_and_return_sends() {
        let mut rt = cities();
        press(&mut rt, &[typed("2")]);
        assert_eq!((sent(&rt), rt.state.draft.text.as_str()), (None, ""));
        press(&mut rt, &[Key::Enter]);
        assert_eq!(sent(&rt), says("Porto"));
    }

    #[test]
    fn a_typed_answer_may_start_with_a_number() {
        let mut rt = cities();
        press(&mut rt, &[typed("3"), typed(" "), typed("n"), typed("1")]);
        assert_eq!(rt.state.draft.text, "3 n1");
        press(&mut rt, &[Key::Left, typed("2")]);
        assert_eq!(rt.state.draft.text, "3 n21", "with text in the line the keys are the line's");
        press(&mut rt, &[Key::Enter]);
        assert_eq!((sent(&rt), rt.state.draft.text.as_str()), (None, ""), "the text was sent, not the option");
    }

    #[test]
    fn a_confirmation_goes_ahead_on_return_and_cancels_on_one() {
        let mut rt = asked(high(), SETTLE * 2);
        press(&mut rt, &[Key::Enter]);
        assert_eq!(sent(&rt), Some(Verdict::Approved));
        let mut rt = asked(high(), SETTLE * 2);
        press(&mut rt, &[typed("1"), Key::Enter]);
        assert_eq!(sent(&rt), Some(Verdict::Denied));
    }

    #[test]
    fn a_return_already_on_its_way_isnt_an_answer() {
        let mut rt = asked(high(), Duration::ZERO);
        press(&mut rt, &[Key::Enter]);
        assert_eq!(sent(&rt), None);
    }

    #[test]
    fn a_question_without_options_leaves_the_keys_to_the_line() {
        let mut rt = asked(ReviewKind::Ask { options: vec![] }, SETTLE * 2);
        press(&mut rt, &[typed("1"), Key::Enter]);
        assert_eq!((sent(&rt), rt.state.draft.text.as_str()), (None, ""), "typed, then sent");
    }

    #[test]
    fn a_press_on_an_answer_still_sends_it() {
        let mut rt = cities();
        let (x, y) = rt.find("answer-2").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert_eq!(sent(&rt), says("Porto"));
    }

    #[test]
    fn the_keyboard_is_taken_once_and_given_back() {
        let snap = |id: u64, kind: ReviewKind| glide_core::Snapshot {
            review: Some(Review { id, kind, prompt: "?".into(), detail: None }),
            ..Default::default()
        };
        let mut p = Panel::new(None);
        assert_eq!(p.show(snap(1, high())), Keys::Take);
        p.focused = true;
        assert_eq!(p.show(snap(1, high())), Keys::Leave);
        assert_eq!(p.show(snap(2, high())), Keys::Leave, "the next question keeps it");
        assert_eq!(p.show(glide_core::Snapshot::default()), Keys::GiveBack);

        // The user had it already (typing to Glide): it stays theirs.
        assert_eq!(p.show(snap(3, high())), Keys::Leave);
        assert_eq!(p.show(glide_core::Snapshot::default()), Keys::Leave);

        // A countdown goes ahead by itself.
        p.focused = false;
        assert_eq!(p.show(snap(4, ReviewKind::Confirm { risk: Risk::Normal, auto_approve_at_ms: Some(1) })), Keys::Leave);
    }
}
