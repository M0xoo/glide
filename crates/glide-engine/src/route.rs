//! Where what the user says goes, typed or spoken: the quick commands (stop, continue, yes,
//! no) are decided here by rules; everything else goes to the agent, as an interjection if it
//! is working.

use crate::foreground;
use crate::inner::Inner;
use crate::engine::{drop_task, pause};
use crate::headstart::Started;
use crate::prompts;
use glide_core::{classify, Command, FeedKind, IntentContext, Phase, ReviewKind, Verdict};
use std::sync::Arc;

pub fn submit(inner: &Arc<Inner>, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    // Typed while training to their voice: they've moved on (what was learned stays).
    if inner.read(|s| s.training.is_some()) {
        crate::training::finish(inner);
    }
    if let Some(t) = &inner.trace {
        t.submit(text);
    }
    // "No, I said Figma": learned before anything else, so the next utterance has it.
    let learned = crate::learning::learn_from(inner, text);
    // With an expert at work there's something to stop, though the agent itself is idle.
    let ctx = inner.read(|s| IntentContext { review_open: s.review.is_some(), paused: s.is_paused(), busy: s.phase.is_busy() && !thinking_on(s, text) || !s.experts.is_empty() });
    match classify(text, ctx) {
        Command::Stop => pause(inner, false),
        Command::Drop => drop_task(inner),
        Command::Resume => {
            if glide_core::to_the_end(text) {
                inner.update(|s| s.to_the_end = Some(prompts::TO_THE_END_TURNS));
            }
            resume(inner)
        }
        Command::Approve => answer(inner, Verdict::Approved),
        Command::Deny => answer(inner, Verdict::Denied),
        Command::Message(t) => message(inner, &t, learned),
    }
}

/// The agent is thinking on just these words, ahead of their end: they don't come in mid-task.
fn thinking_on(s: &crate::state::State, text: &str) -> bool {
    crate::headstart::held(s) && s.head.as_ref().is_some_and(|h| crate::headstart::same_words(&h.said, text))
}

fn message(inner: &Arc<Inner>, text: &str, learned: Option<(String, String)>) {
    // Said, not typed: logged, kept for a "no, I said …" to correct, and sent with the
    // recognizer's other readings when they differ in a word that matters.
    let heard = crate::learning::heard_for(inner, text);
    if let Some(h) = &heard {
        crate::learning::log(inner, h, text, learned.clone());
        // A correction (whether it taught anything or not) isn't a request a later "no, I
        // said …" could correct.
        if glide_core::learn::correction(text).is_none() {
            let h = h.clone();
            inner.update_quiet(|s| {
                s.last_voice_request = Some(h);
                false
            });
        }
    }
    let also = heard.as_ref().map(crate::learning::voice_note);
    // Asked to point, the user may point and say "this one": where the pointer is goes too.
    let pointing = glide_core::points_at(text).then(|| inner.desktop.pointer());
    // An open question takes the text as its answer; an open confirmation is declined
    // and the text goes to the agent as new instructions.
    let answered = inner.update(|s| {
        s.feed.push(FeedKind::User, text);
        // The user has moved on: the last answer makes way, unless it's about this request.
        if s.ahead.shown.take().is_none_or(|id| s.reply.as_ref().is_some_and(|r| r.id != id)) {
            s.reply = None;
        }
        match s.review.as_ref().map(|r| &r.review.kind) {
            Some(ReviewKind::Ask { .. }) => {
                s.close_review(Verdict::Answer(with_also(text.into(), &also)));
                true
            }
            Some(ReviewKind::Point) => {
                let on_panel = |p: &glide_core::Point| s.panel.is_some_and(|r| r.intersects(&glide_core::Rect::around(*p, 1.0)));
                let verdict = match pointing.filter(|p| !on_panel(p)) {
                    Some(p) => {
                        let pick = glide_core::Pick::Point(p);
                        s.stage.picked = Some(pick);
                        s.pick_sent = true;
                        Verdict::Picked { pick, said: Some(text.into()) }
                    }
                    None => Verdict::Answer(with_also(text.into(), &also)),
                };
                s.close_review(verdict);
                true
            }
            Some(ReviewKind::Confirm { .. }) => {
                s.close_review(Verdict::Denied);
                false
            }
            None => false,
        }
    });
    let head = inner.update(|s| {
        // Stopped, anything said replaces a request that waited for "continue". Not otherwise:
        // the rest of a request split at a pause comes after it.
        if !s.phase.is_busy() {
            // A part that never got to the agent: it doesn't have what it's thought to.
            if let Some(had) = s.rest.take().and_then(|r| r.had) {
                if let Some(h) = s.head.as_mut().filter(|h| h.what == Started::Sent) {
                    (h.what, h.done) = (Started::Failed, Some(had));
                }
            }
        }
        // Thinking on this with its actions held: they're let go only once it has these words, or
        // has them already.
        let went_on = s.head.as_ref().is_some_and(|h| h.held && h.what == Started::Sent && !crate::headstart::same_words(&h.said, text));
        let head = if went_on { s.head.clone() } else { s.head.take() };
        // An app still opening for this request is Glide's own doing, not a task the words
        // interrupt; its worker leaves the phase alone from here.
        if matches!(head, Some(crate::headstart::Head { what: Started::Opening(_), .. })) && s.phase == Phase::Acting {
            s.phase = Phase::Idle;
        }
        head
    });
    if answered {
        return;
    }
    let was = inner.read(|s| s.phase.clone());
    // It had a question while they talked, and was told to wait with it.
    let asked = inner.update(|s| {
        let asked = std::mem::take(&mut s.ahead.asked);
        s.inbox.extend(asked.then(|| prompts::ASK_NOW.to_string()));
        asked
    });
    if let Some(h) = head.as_ref().filter(|h| h.what == Started::Sent) {
        // It has every word of this: nothing to add but the recognizer's other readings.
        if crate::headstart::same_words(&h.said, text) {
            // It was told more would follow, and that was all: it hears so, unless it has answered.
            let unsure = inner.update(|s| {
                let answer = s.ahead.reply.take().filter(|_| h.held && !asked);
                let unsure = asked || h.held && h.more && answer.is_none();
                if h.held {
                    s.ahead.let_go = h.id;
                }
                if let Some(answer) = answer {
                    s.show_reply(&answer);
                }
                s.requests.push(text.to_string());
                let old = s.requests.len().saturating_sub(REQUESTS_KEPT);
                s.requests.drain(..old);
                if !unsure && s.phase.is_busy() {
                    s.inbox.extend(also.clone().filter(|a| !a.is_empty()));
                }
                unsure
            });
            if unsure {
                to_agent_or_rest(inner, text, prompts::thats_all(text), was, also);
            }
            return;
        }
        if h.held {
            inner.update(|s| s.ahead.unheard = s.phase.is_busy());
            to_agent_as(inner, text, &prompts::went_on(text, &h.said, h.done.as_deref()), was, also);
            inner.update(|s| s.head = None);
            return;
        }
    }
    match head.as_ref().map(|h| (&h.what, &h.said)) {
        // The agent has the start of this: now the whole of it.
        // Still on its way (typed before it went): it won't go now, and this goes as it is.
        Some((Started::Sent, part)) => {
            let to_the_end = glide_core::to_the_end(text);
            // With the to-the-end note: held, it may go as a tool result, not through [`to_agent_as`].
            let whole = prompts::whole_request(text, part);
            let whole = if to_the_end { format!("{whole}\n\n{}", prompts::TO_THE_END) } else { whole };
            // Still on that part: with its next result, or once its turn ends ([`send_rest`]). Not as
            // a message now: one that lands as the turn ends starts a turn nobody waits for.
            let held = inner.update(|s| {
                let on_it = s.phase.is_busy();
                if on_it {
                    s.to_the_end = to_the_end.then_some(prompts::TO_THE_END_TURNS);
                    let message = with_also(whole.clone(), &also);
                    // One still waiting (the last request's) goes first, not overwritten.
                    s.rest = Some(match s.rest.take() {
                        Some(old) => crate::state::Rest { said: if old.said.is_empty() { text.to_string() } else { format!("{}\n\n{text}", old.said) }, message: format!("{}\n\n{message}", old.message), had: None, opens: None, older: None },
                        None => crate::state::Rest { said: text.to_string(), message, had: None, opens: None, older: None },
                    });
                }
                on_it
            });
            if !held {
                to_agent_as(inner, text, &whole, was, also);
            }
            return;
        }
        // The app is up already. Only that asked for: done. More: the agent goes on from there.
        Some((Started::Opened(app), said)) => {
            // As it was understood then: things may have moved since (the pointer, the tab in front).
            let all = glide_core::quick::quick(text).map_or_else(|| app_to_open(inner, text), |q| Some(q.name().to_string())).as_ref() == Some(app);
            let h = head.as_ref().expect("matched");
            // Several things, all of them started: the agent has its own, and hears of this one.
            if !all && crate::headstart::same_words(said, text) {
                inner.update(|s| s.inbox.extend(h.apps().iter().map(|(app, part)| prompts::opened_for_user(part, app))));
                if asked {
                    to_agent_or_rest(inner, text, prompts::thats_all(text), was, also);
                }
                return;
            }
            inner.update(|s| {
                if all {
                    s.inbox.push(prompts::opened_for_user(text, app));
                } else {
                    s.inbox.extend(h.apps().iter().map(|(app, part)| prompts::opened_as_they_spoke(app, part)));
                }
            });
            if all {
                return;
            }
            if let Some(done) = &h.done {
                to_agent_as(inner, text, &prompts::whole_request(text, done), was, also);
                return;
            }
        }
        // This part didn't start, but the ones before it did.
        Some((Started::Failed, _)) if head.as_ref().is_some_and(|h| h.done.is_some() || !h.opened.is_empty()) => {
            let h = head.as_ref().expect("matched");
            inner.update(|s| s.inbox.extend(h.opened.iter().map(|(app, part)| prompts::opened_as_they_spoke(app, part))));
            let message = h.done.as_ref().map_or_else(|| text.to_string(), |done| prompts::whole_request(text, done));
            to_agent_as(inner, text, &message, was, also);
            return;
        }
        _ => {}
    }
    // "down", "right, arrow": the key goes out now. Mid-task, the agent decides what it means.
    if !was.is_busy() {
        if let Some(keys) = glide_core::spoken_arrows(text) {
            return arrows(inner, text, keys);
        }
    }
    // "open Chrome": opened now, without a round trip to the model; it hears about it with the
    // next request. Not mid-task or paused: there, it may be part of what the agent is doing.
    // While the agent is still starting too (a slower provider, or right at launch): opening
    // an app doesn't need it.
    if matches!(was, Phase::Idle | Phase::Starting) {
        if let Some(app) = app_to_open(inner, text) {
            return open_now(inner, text, app, also);
        }
    }
    to_agent(inner, text, was, also);
}

/// `message` for `text`: with the agent's next result if it's on something, else now.
/// Not once they've stopped it: nothing here is new to it.
fn to_agent_or_rest(inner: &Arc<Inner>, text: &str, message: String, was: Phase, also: Option<String>) {
    if inner.read(crate::state::State::is_paused) {
        return;
    }
    let waits = inner.update(|s| {
        let busy = s.phase.is_busy();
        if busy {
            let (mut all, mut words) = (with_also(message.clone(), &also), text.to_string());
            if let Some(old) = s.rest.take() {
                all = format!("{}\n\n{all}", old.message);
                if !old.said.is_empty() {
                    words = format!("{}\n\n{words}", old.said);
                }
            }
            s.rest = Some(crate::state::Rest { said: words, message: all, had: None, opens: None, older: None });
        }
        busy
    });
    if !waits {
        to_agent_as(inner, text, &message, was, also);
    }
}

/// What a plain "open …" or "go to …" names that Glide can open itself: an installed app, or a
/// web address said as one ("chess.com").
/// Or something quick ("scroll down").
pub(crate) fn app_to_open(inner: &Inner, text: &str) -> Option<String> {
    if let Some(quick) = glide_core::quick::quick(text) {
        return can_do(inner, quick).then(|| quick.name().to_string());
    }
    installed_app(inner, text).or_else(|| {
        // "Go to GitHub" with that name on screen (a tab, a channel) or an app called that: not the site.
        let taken = |name: &str| {
            let is = |w: &String| w.trim().eq_ignore_ascii_case(name);
            glide_core::open_app::go_request(text).is_some() && (inner.read(|s| s.screen_words.iter().any(is)) || inner.desktop.app_names().iter().any(is))
        };
        glide_core::open_app::site(text).filter(|_| !glide_core::open_app::site_by_name(text).is_some_and(taken))
    })
}

/// Whether Glide can do `quick` itself, as things stand.
pub(crate) fn can_do(inner: &Inner, quick: glide_core::quick::Quick) -> bool {
    match quick {
        glide_core::quick::Quick::CloseTab => inner.desktop.front().is_some_and(|(app, _)| glide_core::quick::is_browser(&app)),
        // What's under the pointer scrolls: the page in front, not Glide's own panel.
        // No window in front to be read: the agent looks.
        _ if inner.desktop.front_frame().is_none() => false,
        _ => {
            let p = crate::tools::scroll_at(inner).unwrap_or_else(|| inner.desktop.pointer());
            !inner.read(|s| s.panel.is_some_and(|r| r.intersects(&glide_core::Rect::around(p, 1.0))))
        }
    }
}

/// Whether `text` ("open Chrome") names an installed app in full: no other place of the user's
/// goes on from there ("Chrome Beta").
pub(crate) fn whole_app(inner: &Inner, text: &str) -> bool {
    let Some(app) = installed_app(inner, text) else { return false };
    let longer = format!("{} ", app.to_lowercase());
    let often = inner.places.often.lock().unwrap_or_else(|p| p.into_inner()).top(usize::MAX);
    !often.iter().any(|n| n.to_lowercase().starts_with(&longer))
}

fn installed_app(inner: &Inner, text: &str) -> Option<String> {
    let phrase = match glide_core::open_app::open_request(text) {
        Some(p) => p,
        // "Go to Notes" is the app, unless something on screen has that name (a "Notes" tab).
        None => {
            let p = glide_core::open_app::go_request(text)?;
            let named = |w: &String| w.trim().eq_ignore_ascii_case(&p);
            if inner.read(|s| s.screen_words.iter().any(named)) {
                return None;
            }
            let learned = inner.heard_names.lock().unwrap_or_else(|p| p.into_inner()).pairs();
            return glide_core::open_app::resolve_go(&p, &inner.desktop.app_names(), &learned);
        }
    };
    let apps = inner.desktop.app_names();
    if apps.is_empty() {
        return None;
    }
    let learned = inner.heard_names.lock().unwrap_or_else(|p| p.into_inner()).pairs();
    glide_core::open_app::resolve(&phrase, &apps, &learned)
}

/// Open `app` the way `act` would (held while the user talks, stopped by a takeover), then go
/// back to idle. If it didn't open, the request goes to the agent as it was said.
fn open_now(inner: &Arc<Inner>, said: &str, app: String, also: Option<String>) {
    inner.update(|s| {
        s.gate.reset();
        s.phase = Phase::Acting;
    });
    let (inner, said) = (inner.clone(), said.to_string());
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let done = crate::tools::open_app_now(&inner, &app);
        let ms = started.elapsed().as_millis() as u64;
        if let Some(t) = &inner.trace {
            let result = match &done { Ok(r) | Err(r) => r.clone() };
            t.tool("open_app_now", &serde_json::json!({ "said": said, "app": app }), ms, done.is_err(), &result);
        }
        inner.update(|s| {
            s.stage.driving = false;
            s.stage.target = None;
            if s.phase == Phase::Thinking || s.phase == Phase::Acting {
                s.phase = Phase::Idle;
            }
            if done.is_ok() {
                s.inbox.push(prompts::opened_for_user(&said, &app));
            }
        });
        // An expert may have answered while the app opened.
        crate::background::deliver_waiting(&inner);
        if done.is_err() {
            let was = inner.read(|s| s.phase.clone());
            to_agent(&inner, &said, was, also);
        }
    });
}

/// How many of the user's latest messages an expert gets with a question.
const REQUESTS_KEPT: usize = 4;

/// Everything that isn't decided here goes to the agent: a new request, words after a pause,
/// or words mid-task.
pub(crate) fn to_agent(inner: &Arc<Inner>, text: &str, was: Phase, also: Option<String>) -> bool {
    to_agent_as(inner, text, text, was, also)
}

/// [`to_agent_as`], for a head start: it goes only if head start `head` is still on its way
/// when it does (the turn may have ended meanwhile, and its whole request gone without it).
pub(crate) fn head_to_agent(inner: &Arc<Inner>, said: &str, text: &str, head: u64) -> bool {
    to_agent_guarded(inner, said, text, Phase::Idle, None, Some(head))
}

/// [`to_agent`], with `text` worded by Glide around what the user `said` (which is what tells
/// whether they point at something or want it done to the end). Whether it went.
pub(crate) fn to_agent_as(inner: &Arc<Inner>, said: &str, text: &str, was: Phase, also: Option<String>) -> bool {
    to_agent_guarded(inner, said, text, was, also, None)
}

fn to_agent_guarded(inner: &Arc<Inner>, said: &str, text: &str, was: Phase, also: Option<String>, head: Option<u64>) -> bool {
    // "keep going", "finish it": carry on until it's over, not a few steps and a question.
    // Anything else the user says is a new instruction, which ends that.
    let to_the_end = glide_core::to_the_end(said);
    let text = &if to_the_end && !text.contains(prompts::TO_THE_END) { format!("{text}\n\n{}", prompts::TO_THE_END) } else { text.to_string() };
    if !foreground::ensure(inner) {
        return false;
    }
    let Some(session) = inner.session() else { return false };
    // Said aloud: what's open and where they go, for a name heard wrong. New to this session only.
    let generation = inner.foreground.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map_or(0, |f| f.generation);
    let places = if also.is_some() || head.is_some() { crate::places::for_agent(inner, generation) } else { None };
    // A new request: say what's in front, so the model can often act without looking first.
    let front = if was.is_busy() { None } else { inner.desktop.front() };
    // "What's this?" with nothing picked: where the pointer is may be what they mean.
    let pointer = glide_core::points_at(said).then(|| inner.desktop.pointer());
    // The phase as it is now, not as read above: a turn that ended meanwhile reset the gate, and
    // a note made after that would hold up the next turn's first action.
    let outgoing = inner.update(|s| {
        if head.is_some_and(|id| !s.head.as_ref().is_some_and(|h| h.id == id && h.what == Started::Sending)) {
            return None;
        }
        // Only once it goes: a head start that's refused leaves the request's own alone.
        s.to_the_end = to_the_end.then_some(prompts::TO_THE_END_TURNS);
        // What the user asked, for an expert: as they said it, once (a head start's part is in the whole).
        if head.is_none() && !said.is_empty() && s.requests.last().is_none_or(|last| last != said) {
            s.requests.push(said.to_string());
            let old = s.requests.len().saturating_sub(REQUESTS_KEPT);
            s.requests.drain(..old);
        }
        let pick = take_pick(s, pointer);
        Some((pick, match s.phase.clone() {
        ref p if p.is_busy() => {
            // What the user said, not Glide's wording around a head start.
            s.gate.note(if head.is_some() { said } else { text });
            s.feed.push(FeedKind::Route, "Heard you mid-task. Glide will adjust before its next action.");
            Outgoing::Now(with_also(with_notes(places.clone().into_iter().collect(), &prompts::interjection(text)), &also))
        }
        Phase::Paused { .. } => {
            s.gate.reset();
            s.ahead.unheard = false;
            s.phase = Phase::Thinking;
            let mut notes = std::mem::take(&mut s.inbox);
            notes.extend(places.clone());
            Outgoing::AfterPause(with_also(with_notes(notes, text), &also))
        }
        _ => {
            s.gate.reset();
            s.ahead.unheard = false;
            s.phase = Phase::Thinking;
            let mut notes = std::mem::take(&mut s.inbox);
            // With the notes that come back if this never leaves: it counts as told.
            notes.extend(places.clone());
            if let Some(id) = head {
                s.ahead.notes = Some((id, notes.clone()));
            }
            notes.extend(front.as_ref().map(|(app, window)| prompts::in_front(app, window.as_deref())));
            Outgoing::Request(with_also(with_notes(notes, text), &also))
        }
    }))
    });
    let Some((pick, outgoing)) = outgoing else { return false };
    if let Some(note) = &places {
        crate::places::told(inner, generation, note);
    }
    if front.is_some() {
        *inner.seen_front.lock().unwrap_or_else(|p| p.into_inner()) = front.clone();
    }
    match outgoing {
        // Behind any message still reading the screen, so they arrive in order.
        Outgoing::Now(message) => {
            let sender = inner.clone();
            inner.queue_send(move || {
                let picture = pick.and_then(|p| picture_within(&sender, p, PICTURE_BUDGET));
                send_picked(&session_for_user(&sender, session), message, pick, picture);
            });
        }
        // The screen goes with it, so the model can act on what's there without looking first
        // (a step, ~1.4 s; reading it takes tens of ms).
        Outgoing::Request(message) => send_with_screen(inner, session, pick, head, move |screen| match screen {
            Some(screen) => prompts::request_seen(&message, &screen),
            None => message,
        }),
        Outgoing::AfterPause(text) => send_with_screen(inner, session, pick, head, move |screen| match screen {
            Some(screen) => prompts::after_pause_seen(&text, &screen),
            None => format!("{text}\n\n(You were paused; the screen may have changed. Observe before acting.)"),
        }),
    }
    true
}

/// The agent's turn ended on the first part of a request before the rest reached it: the whole of
/// it now. Whether there was one to send.
pub(crate) fn send_rest(inner: &Arc<Inner>) -> bool {
    // Stopped: it waits for "continue".
    let Some(rest) = inner.update(|s| if s.is_paused() { None } else { s.rest.take() }) else { return false };
    to_agent_as(inner, &rest.said, &rest.message, Phase::Idle, None);
    true
}

/// The session the agent had the first part of a request in is gone: the next one gets the
/// request as the user said it.
pub(crate) fn send_rest_afresh(inner: &Arc<Inner>) {
    // Only a part of what they're still saying: the whole of it is on its way.
    if let Some(rest) = inner.update(|s| if s.is_paused() { None } else { s.rest.take() }).filter(|r| !r.said.is_empty()) {
        to_agent(inner, &rest.said, Phase::Idle, None);
    }
}

/// What the user pointed at goes with this message: a pick not yet sent, else (when their words
/// point, "what's this?", and nothing is picked) the spot under the pointer, unless the pointer
/// is on Glide's own panel. The bool: it's the pointer's, only a hint.
fn take_pick(s: &mut crate::state::State, pointer: Option<glide_core::Point>) -> Option<(glide_core::Pick, bool)> {
    if let Some(p) = s.stage.picked.filter(|_| !s.pick_sent) {
        s.pick_sent = true;
        return Some((p, false));
    }
    // While Glide drives, the pointer is where its own last action left it, not the user's.
    let p = pointer.filter(|_| s.stage.picked.is_none() && !s.stage.driving)?;
    if s.panel.is_some_and(|r| r.intersects(&glide_core::Rect::around(p, 1.0))) {
        return None;
    }
    let pick = glide_core::Pick::Point(p);
    // Ringed, so the user sees what Glide took "this" to be.
    s.stage.picked = Some(pick);
    s.pick_sent = true;
    Some((pick, true))
}

/// A picture of what was picked, and the part of the screen it shows.
type Picture = (String, glide_core::Rect);

/// The picture of `pick`, if it can be taken within `budget`.
fn picture_within(inner: &Arc<Inner>, pick: (glide_core::Pick, bool), budget: std::time::Duration) -> Option<Picture> {
    let (tx, rx) = std::sync::mpsc::channel();
    let inner = inner.clone();
    std::thread::spawn(move || {
        let _ = tx.send(crate::tools::picture_of(&inner, &pick.0));
    });
    rx.recv_timeout(budget).ok().flatten()
}

/// Send `message` with what the user picked: a note saying what it is, and its picture.
fn send_picked(session: &Arc<dyn glide_provider::Session>, message: String, pick: Option<(glide_core::Pick, bool)>, picture: Option<Picture>) {
    let Some((p, by_pointer)) = pick else { return session.send(&message) };
    let text = format!("{message}\n\n{}", p.note(by_pointer, picture.as_ref().map(|(_, crop)| *crop)));
    match picture {
        Some((jpeg, _)) => session.send_with_image(&text, &jpeg),
        None => session.send(&text),
    }
}

/// The longest a message waits for its picture (`screencapture` takes ~150 ms).
const PICTURE_BUDGET: std::time::Duration = std::time::Duration::from_millis(900);

/// What a message becomes for the agent.
enum Outgoing {
    /// Mid-task words, sent as they are.
    Now(String),
    /// A new request, sent with the screen as it is now.
    Request(String),
    /// Words after a pause, sent with the screen as it is now.
    AfterPause(String),
}

/// Read the user's screen and send what `message` makes of it, in the outbox: the caller may
/// be the UI thread (a typed message, the Continue button) or the voice thread, and reading an
/// app's accessibility tree can take a while.
fn send_with_screen(
    inner: &Arc<Inner>,
    session: Arc<dyn glide_provider::Session>,
    pick: Option<(glide_core::Pick, bool)>,
    head: Option<u64>,
    message: impl FnOnce(Option<String>) -> String + Send + 'static,
) {
    let reader = inner.clone();
    inner.queue_send(move || {
        // The picture is taken while the screen is read: neither waits on the other.
        let picture = pick.map(|p| {
            let (tx, rx) = std::sync::mpsc::channel();
            let inner = reader.clone();
            std::thread::spawn(move || {
                let _ = tx.send(picture_within(&inner, p, PICTURE_BUDGET));
            });
            rx
        });
        let text = message(screen_within(&reader, SCREEN_BUDGET, pick.map(|(p, _)| p)));
        let picture = picture.and_then(|rx| rx.recv().ok().flatten());
        // Thought ahead on a turn that was dropped while this waited here.
        if head.is_some_and(|id| !reader.update(|s| crate::headstart::leaves(s, id))) {
            return;
        }
        send_picked(&session_for_user(&reader, session), text, pick, picture);
    });
}

/// The session to send to now: the one a message was queued for may have been replaced while
/// it waited (a model change restarts it), and a message sent to the old one is lost.
/// A restart under way (the old session already killed, the new one not stored yet) is waited
/// for. Called off the UI thread, right before sending: the agent's turn counts as on from here.
pub(crate) fn current_session(inner: &Inner, queued_for: Arc<dyn glide_provider::Session>) -> Arc<dyn glide_provider::Session> {
    start_turn(inner, queued_for, false)
}

/// [`current_session`] for the user's own words: a turn they start (not one already on) may
/// end with an answer written as plain text, which Glide then shows them.
pub(crate) fn session_for_user(inner: &Inner, queued_for: Arc<dyn glide_provider::Session>) -> Arc<dyn glide_provider::Session> {
    start_turn(inner, queued_for, true)
}

fn start_turn(inner: &Inner, queued_for: Arc<dyn glide_provider::Session>, user: bool) -> Arc<dyn glide_provider::Session> {
    foreground::wait_for_start();
    let session = inner.session().unwrap_or(queued_for);
    inner.update(|s| {
        if user {
            // One that's stopping doesn't count: its end goes by before this one's.
            s.quiet_turn = !s.turn_on || s.stopping;
        }
        s.turn_on = true;
    });
    session
}

/// The user's screen to go with a message, if it can be read soon enough. Off the UI thread.
pub(crate) fn screen_now_for(inner: &Arc<Inner>) -> Option<String> {
    screen_within(inner, SCREEN_BUDGET, None)
}

/// The user's screen, if it can be read within `budget`: an app that hangs makes every
/// accessibility call wait out its timeout, and the request must not wait on that. A read that
/// ends later is dropped whole, its element ids too (the agent never saw them).
fn screen_within(inner: &Arc<Inner>, budget: std::time::Duration, pick: Option<glide_core::Pick>) -> Option<String> {
    let started = std::time::Instant::now();
    // The reader keeps its ids only if it ends a little before the wait does, so a read that
    // made it is always the one sent.
    let keep_by = started + budget.saturating_sub(SCREEN_MARGIN);
    let (tx, rx) = std::sync::mpsc::channel();
    let inner = inner.clone();
    std::thread::spawn(move || {
        let _ = tx.send(crate::tools::screen_now(&inner, keep_by, pick.as_ref()));
    });
    rx.recv_timeout(budget).ok().flatten()
}

/// The longest a message waits for the screen to go with it (a read takes tens of ms; a
/// hung app, seconds).
const SCREEN_BUDGET: std::time::Duration = std::time::Duration::from_millis(500);
/// Between the read's last moment to keep its ids and the end of the wait for it.
const SCREEN_MARGIN: std::time::Duration = std::time::Duration::from_millis(50);

/// Arrow keys said on their own: pressed at once, and the agent told with the next message.
/// On a thread of their own: typed words arrive on the UI thread, which must not sit out the
/// gaps between keys, nor wait for the panel to let go of the keyboard (that needs the UI
/// thread). One press at a time, so "left" then "down" land in that order.
fn arrows(inner: &Arc<Inner>, said: &str, keys: Vec<&'static str>) {
    static PRESSING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let (inner, said) = (inner.clone(), said.to_string());
    std::thread::spawn(move || {
        let _one_at_a_time = PRESSING.lock().unwrap_or_else(|p| p.into_inner());
        match crate::tools::press_keys(&inner, &keys) {
            Ok(()) => inner.update(|s| s.inbox.push(prompts::pressed_for_user(&said, &keys))),
            Err(e) => {
                let message = format!("Couldn't press {}: {e}", keys.join(", "));
                if let Some(t) = &inner.trace {
                    t.error(&message);
                }
                inner.update(|s| s.feed.push(FeedKind::Error, message));
            }
        }
    });
}

/// The user's words, then the recognizer's other readings of them, if any.
fn with_also(message: String, also: &Option<String>) -> String {
    match also {
        Some(a) => format!("{message}\n{a}"),
        None => message,
    }
}

/// What happened since the agent's last turn, then the user's new words.
fn with_notes(notes: Vec<String>, text: &str) -> String {
    if notes.is_empty() {
        return text.to_string();
    }
    format!("{}\n\n{text}", notes.join("\n"))
}

pub fn resume(inner: &Arc<Inner>) {
    let resumed = inner.update(|s| {
        if !s.is_paused() {
            return false;
        }
        s.phase = Phase::Thinking;
        s.feed.push(FeedKind::Route, "Continuing.");
        true
    });
    if resumed && foreground::ensure(inner) {
        if let Some(session) = inner.session() {
            // The whole of a request it was stopped on the first part of: with the "continue".
            let (to_the_end, rest, notes) = inner.update(|s| {
                let rest = s.rest.take();
                if rest.as_ref().is_some_and(|r| glide_core::to_the_end(&r.said)) {
                    s.to_the_end = Some(prompts::TO_THE_END_TURNS);
                }
                (s.to_the_end.is_some() && !rest.as_ref().is_some_and(|r| r.message.contains(prompts::TO_THE_END)), rest, std::mem::take(&mut s.inbox))
            });
            send_with_screen(inner, session, None, None, move |screen| {
                let resume = with_notes(notes, &screen.map_or_else(|| prompts::RESUME.to_string(), |screen| prompts::resume_seen(&screen)));
                let resume = match rest {
                    Some(rest) => format!("{resume}\n\n{}", rest.message),
                    None => resume,
                };
                if to_the_end { format!("{resume}\n\n{}", prompts::TO_THE_END) } else { resume }
            });
        }
    }
}

pub fn answer(inner: &Inner, verdict: Verdict) {
    inner.update(|s| s.close_review(verdict));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A desktop whose screen takes `read` to read.
    struct Slow {
        read: Duration,
    }

    impl glide_desktop::Desktop for Slow {
        fn permissions(&self) -> glide_core::Permissions {
            Default::default()
        }
        fn request_permissions(&self) {}
        fn observe(&self, _: &glide_desktop::ObserveOptions) -> Result<glide_desktop::Observation, glide_desktop::DesktopError> {
            std::thread::sleep(self.read);
            let button = |id, x| glide_desktop::Node { id, role: "Button".into(), label: format!("b{id}"), value: None, frame: glide_core::Rect::new(x, 100.0, 40.0, 20.0), enabled: true, focused: false };
            Ok(glide_desktop::Observation { nodes: vec![button(1, 100.0), button(2, 600.0)], ..Default::default() })
        }
        fn screenshot(&self, _: u32) -> Result<glide_desktop::Screenshot, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn element_frame(&self, _: glide_desktop::ElementId) -> Option<glide_core::Rect> {
            None
        }
        fn perform(&self, _: &glide_desktop::Action) -> Result<String, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn pointer(&self) -> glide_core::Point {
            Default::default()
        }
        fn screen(&self) -> glide_core::Rect {
            glide_core::Rect::new(0.0, 0.0, 1440.0, 900.0)
        }
        fn screenshot_area(&self, area: glide_core::Rect, _: u32) -> Result<glide_desktop::Screenshot, glide_desktop::DesktopError> {
            Ok(glide_desktop::Screenshot { jpeg: vec![1, 2, 3], width: area.w as u32, height: area.h as u32, points_per_pixel: 1.0 })
        }
        fn watch_user(&self, _: Box<dyn Fn(glide_desktop::UserSignal) + Send + Sync>) -> Result<(), glide_desktop::DesktopError> {
            Ok(())
        }
    }

    fn inner(read_ms: u64) -> Arc<Inner> {
        Arc::new(Inner::new(Arc::new(Slow { read: Duration::from_millis(read_ms) }), Default::default(), crate::testing::own_dir()))
    }

    /// A session that keeps what it was sent: (text, picture).
    #[derive(Default)]
    struct Sent(std::sync::Mutex<Vec<(String, Option<String>)>>);

    impl glide_provider::Session for Sent {
        fn send(&self, text: &str) {
            self.0.lock().unwrap().push((text.into(), None));
        }
        fn send_with_image(&self, text: &str, jpeg: &str) {
            self.0.lock().unwrap().push((text.into(), Some(jpeg.into())));
        }
        fn interrupt(&self) {}
        fn kill(&self) {}
        fn is_alive(&self) -> bool {
            true
        }
    }

    fn sent_after(inner: &Arc<Inner>, session: &Arc<Sent>) -> Vec<(String, Option<String>)> {
        let (tx, rx) = std::sync::mpsc::channel();
        inner.queue_send(move || tx.send(()).unwrap());
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        session.0.lock().unwrap().clone()
    }

    const AREA: glide_core::Pick = glide_core::Pick::Area(glide_core::Rect::new(90.0, 90.0, 100.0, 40.0));
    const AT: glide_core::Point = glide_core::Point { x: 700.0, y: 400.0 };

    #[test]
    fn a_pick_goes_with_the_next_message_once() {
        let mut s = crate::state::State::default();
        s.stage.picked = Some(AREA);
        assert_eq!(take_pick(&mut s, None), Some((AREA, false)));
        assert_eq!(take_pick(&mut s, None), None, "sent already");
        assert_eq!(take_pick(&mut s, Some(AT)), None, "a pick on show isn't swapped for the pointer");
        assert_eq!(s.stage.picked, Some(AREA), "still ringed until the turn ends");
    }

    #[test]
    fn this_with_nothing_picked_means_under_the_pointer() {
        let mut s = crate::state::State::default();
        assert_eq!(take_pick(&mut s, Some(AT)), Some((glide_core::Pick::Point(AT), true)));
        assert_eq!(s.stage.picked, Some(glide_core::Pick::Point(AT)), "ringed, so the user sees what Glide took");
        assert!(s.pick_sent);
    }

    #[test]
    fn while_glide_drives_the_pointer_is_glides_not_the_users() {
        // Mid-task "do those first": the pointer is where Glide's last click left it (the user
        // moving it would have paused the task), so it says nothing about what they mean.
        let mut s = crate::state::State::default();
        s.stage.driving = true;
        s.stage.cursor = Some(AT);
        assert_eq!(take_pick(&mut s, Some(AT)), None);
        assert_eq!(s.stage.picked, None, "no ring on Glide's own click");
    }

    #[test]
    fn the_pointer_on_glides_panel_points_at_nothing() {
        let mut s = crate::state::State { panel: Some(glide_core::Rect::new(650.0, 380.0, 300.0, 60.0)), ..Default::default() };
        assert_eq!(take_pick(&mut s, Some(AT)), None);
        assert_eq!(s.stage.picked, None);
    }

    #[test]
    fn a_request_carries_the_picks_elements_and_picture() {
        let inner = inner(0);
        let session = Arc::new(Sent::default());
        send_with_screen(&inner, session.clone(), Some((AREA, false)), None, |screen| prompts::request_seen("what's this?", &screen.unwrap()));
        let sent = sent_after(&inner, &session);
        let (text, picture) = &sent[0];
        assert!(text.contains("Picked elements: [1]\n"), "{text}");
        assert!(!text.contains("[2]\n[Picked]"), "{text}");
        assert!(text.contains("[Picked] The user selected an area of the screen, @90,90 100×40."), "{text}");
        assert_eq!(picture.as_deref(), Some("AQID"));
    }

    #[test]
    fn a_message_without_a_pick_goes_as_it_was() {
        let inner = inner(0);
        let session = Arc::new(Sent::default());
        send_with_screen(&inner, session.clone(), None, None, |screen| prompts::request_seen("open mail", &screen.unwrap()));
        let (text, picture) = &sent_after(&inner, &session)[0];
        assert!(!text.contains("Picked"), "{text}");
        assert_eq!(picture, &None);
    }

    fn asked_to_point(inner: &Arc<Inner>) -> std::sync::mpsc::Receiver<Verdict> {
        let (tx, rx) = std::sync::mpsc::channel();
        inner.update(|s| {
            let review = glide_core::Review { id: 1, kind: ReviewKind::Point, prompt: "Which one?".into(), detail: None };
            s.review = Some(crate::state::PendingReview { review, reply: tx });
        });
        rx
    }

    #[test]
    fn this_one_said_when_asked_to_point_is_the_pointers_spot() {
        let inner = inner(0);
        let rx = asked_to_point(&inner);
        submit(&inner, "this one");
        let pick = glide_core::Pick::Point(glide_core::Point::default());
        assert_eq!(rx.try_recv(), Ok(Verdict::Picked { pick, said: Some("this one".into()) }));
        assert_eq!(inner.read(|s| s.stage.picked), Some(pick), "ringed");
    }

    #[test]
    fn a_named_answer_when_asked_to_point_is_just_words() {
        let inner = inner(0);
        let rx = asked_to_point(&inner);
        submit(&inner, "the March invoice");
        assert_eq!(rx.try_recv(), Ok(Verdict::Answer("the March invoice".into())));
    }

    #[test]
    fn a_hung_app_doesnt_hold_up_the_request() {
        let started = Instant::now();
        assert!(screen_within(&inner(3_000), Duration::from_millis(100), None).is_none());
        assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());
        assert!(screen_within(&inner(5), Duration::from_millis(500), None).is_some());
    }

    #[test]
    fn messages_go_out_in_the_order_they_were_said() {
        let inner = inner(0);
        let (tx, rx) = std::sync::mpsc::channel();
        for n in 0..20 {
            let tx = tx.clone();
            // The first one is slow, as a screen read would be: the rest still wait for it.
            inner.queue_send(move || {
                if n == 0 {
                    std::thread::sleep(Duration::from_millis(80));
                }
                tx.send(n).unwrap();
            });
        }
        let got: Vec<i32> = (0..20).map(|_| rx.recv_timeout(Duration::from_secs(2)).unwrap()).collect();
        assert_eq!(got, (0..20).collect::<Vec<_>>());
    }

    #[test]
    fn one_failed_message_doesnt_stop_the_rest() {
        let inner = inner(0);
        let (tx, rx) = std::sync::mpsc::channel();
        inner.queue_send(|| panic!("a message blew up"));
        inner.queue_send(move || tx.send("next").unwrap());
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok("next"));
    }
}
