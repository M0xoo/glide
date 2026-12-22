//! The foreground agent session: started early (so the first request doesn't pay for a
//! cold start) and pumped into engine state.

use crate::inner::{Foreground, Inner};
use crate::prompts;
use glide_core::quiet;
use glide_core::{FeedKind, Phase, ProviderView};
use glide_provider::{Access, AgentEvent, SessionSpec, ToolProfile};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

static GENERATION: AtomicU64 = AtomicU64::new(0);
/// One start or restart at a time. Two at once (the user picks a model, then an effort, in the
/// Model sheet) could otherwise finish in either order and leave the agent on the older choice.
static STARTING: Mutex<()> = Mutex::new(());

/// Start the foreground session if there isn't a live one. Returns whether one is running.
pub fn ensure(inner: &Arc<Inner>) -> bool {
    // The usual case, on the UI thread: a live session, nothing to wait for.
    if inner.session().is_some() {
        return true;
    }
    let _one = STARTING.lock().unwrap_or_else(|p| p.into_inner());
    ensure_locked(inner)
}

fn ensure_locked(inner: &Arc<Inner>) -> bool {
    if inner.session().is_some() {
        return true;
    }
    match start(inner) {
        Ok(()) => true,
        Err(reason) => {
            inner.update(|s| {
                s.feed.push(FeedKind::Error, reason.clone());
                s.phase = Phase::Offline { reason };
            });
            false
        }
    }
}

/// (Re)start the session, e.g. after the model changed.
/// Restarts run one after another, each reading the settings as they are when it starts, so the
/// last one runs on the latest choice.
pub fn restart(inner: &Arc<Inner>) {
    let _one = STARTING.lock().unwrap_or_else(|p| p.into_inner());
    end_session(inner);
    ensure_locked(inner);
}

/// Kill the session in use, ending the task it was on.
pub(crate) fn end_session(inner: &Arc<Inner>) {
    let old = inner.foreground.lock().unwrap_or_else(|p| p.into_inner()).take();
    // Its end won't come any more, and the next session never saw what this one was given.
    inner.update(|s| {
        crate::headstart::session_gone(s);
        (s.stopping, s.turn_on, s.rest, s.head) = (false, false, None, None);
    });
    if let Some(old) = old {
        old.session.kill();
        crate::background::drop_experts(inner);
        // A task the old session was on ends here: its turn end never comes (the pump drops
        // a replaced session's events), so the panel would stay on "working" with nothing
        // running. End it the way Stop does, and say why.
        // Paused too: "go on" would reach a session that never saw the task.
        let busy = inner.read(|s| s.phase.is_busy() || matches!(s.phase, Phase::Paused { .. }));
        if busy {
            inner.update(|s| {
                s.close_review(glide_core::Verdict::Denied);
                s.feed.push(FeedKind::Notice, "Stopped: the model changed. Ask again to go on.".to_string());
                if matches!(s.phase, Phase::Paused { .. }) {
                    s.phase = Phase::Idle; // `turn_end` keeps a pause.
                }
            });
            turn_end(inner, false, true, String::new());
        }
    }
}

/// Wait for a start or restart under way to finish, so what's sent next goes to the session it
/// starts and not to the one it replaced.
pub(crate) fn wait_for_start() {
    drop(STARTING.lock().unwrap_or_else(|p| p.into_inner()));
}

/// A few words for the panel on what gets the agent going again: set up (installed, signed in,
/// key, server), or, `signed_out`, sign in again.
fn fix_for(p: &dyn glide_provider::Provider, signed_out: bool) -> String {
    match (p.access(), signed_out) {
        (Access::Subscription, true) => format!("Sign in to {}", p.label()),
        (Access::Subscription, false) => format!("Set up {}", p.label()),
        (Access::ApiKey { .. }, true) => format!("Check your {} key", p.label()),
        (Access::ApiKey { .. }, false) => format!("Add your {} key", p.label()),
        (Access::Local, _) => format!("Start {}", p.label()),
    }
}

/// [`fix_for`] at start, from what the check found: a local server that answers but has no
/// model needs one pulled, not starting.
fn fix_at_start(p: &dyn glide_provider::Provider, health: &glide_provider::Health) -> String {
    match p.access() {
        Access::Local if health.version.is_some() => format!("Pull a model for {}", p.label()),
        _ => fix_for(p, false),
    }
}

fn start(inner: &Arc<Inner>) -> Result<(), String> {
    let (provider, model, effort) = inner.choice();
    let health = provider.health();
    inner.update(|s| {
        s.provider = ProviderView {
            label: provider.label().into(),
            // Only says something when setup is what's missing; other failures leave it empty.
            fix: if health.installed { String::new() } else { fix_at_start(&*provider, &health) },
            model: model.clone(),
            ready: health.installed,
            detail: health.detail.clone(),
        }
    });
    if !health.installed {
        return Err(health.detail);
    }
    let spec = SessionSpec {
        // What the user told Glide before goes in the system prompt: cached with it.
        system_prompt: format!("{}{}{}", prompts::FOREGROUND, if inner.expert().is_some() { prompts::FOREGROUND_EXPERT } else { "" }, crate::profile::for_prompt(&inner.support_dir)),
        model,
        effort,
        profile: ToolProfile::Desk,
        hard: false,
        mcp: inner.mcp.get().cloned(),
        cwd: inner.support_dir.join("work"),
    };
    let (session, events) = provider.start(spec)?;
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    *inner.foreground.lock().unwrap_or_else(|p| p.into_inner()) = Some(Foreground { session: Arc::from(session), generation });
    inner.update(|s| {
        // Nothing of an earlier session's turns is left to wait for.
        (s.stopping, s.turn_on) = (false, false);
        if matches!(s.phase, Phase::Starting | Phase::Offline { .. }) {
            s.phase = Phase::Idle;
        }
    });
    let pump_inner = inner.clone();
    std::thread::Builder::new()
        .name("glide-foreground".into())
        .spawn(move || pump(&pump_inner, &events, generation))
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn is_current(inner: &Inner, generation: u64) -> bool {
    inner.foreground.lock().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|f| f.generation == generation)
}

fn pump(inner: &Arc<Inner>, events: &Receiver<AgentEvent>, generation: u64) {
    for ev in events {
        if !is_current(inner, generation) {
            return;
        }
        apply(inner, ev);
    }
}

pub(crate) fn apply(inner: &Arc<Inner>, ev: AgentEvent) {
    match ev {
        // `model` stays the one picked in settings (the provider may report a dated id for it).
        AgentEvent::Ready { .. } => inner.update(|s| s.provider.ready = true),
        // The agent's text is never shown: what the user sees, it shows with `tell_user`. The last
        // of it is kept for "keep going" (has it said it's over?).
        AgentEvent::TextDelta(t) => inner.update(|s| s.narration.push_str(&t)),
        AgentEvent::Text(t) => {
            inner.update(|s| {
                s.narration.clear();
                s.last_reply = Some(t.clone());
                s.feed.push(FeedKind::Agent, t);
            });
        }
        AgentEvent::ToolInputStart { index, name, .. } => {
            crate::tools::look_for_expert(inner, &name);
            crate::tools::early_start(inner, index, &name);
        }
        AgentEvent::ToolInputDelta { index, json } => crate::tools::early_more(inner, index, &json),
        AgentEvent::ToolUse { name, .. } => {
            if let Some(note) = inner.provider().tool_note(&name) {
                inner.update(|s| s.feed.push(FeedKind::Action, note));
            }
        }
        AgentEvent::TurnEnd { ok, interrupted, text, .. } => {
            let spoken_since = inner.update(|s| {
                s.turn_on = false;
                let stopped = std::mem::take(&mut s.stopping);
                // Dropped as it finished: nobody wants its answer any more.
                if stopped && s.phase == Phase::Idle {
                    s.quiet_turn = false;
                }
                let old = stopped && s.phase.is_busy();
                if old {
                    s.last_reply = None;
                    s.last_told = None;
                }
                old
            });
            if spoken_since {
                // The turn the user stopped, ending after they said what's next: that's on
                // already, so the panel stays busy with it.
                crate::tools::clear_early(inner);
                return;
            }
            if keep_going(inner, ok && !interrupted, &text) {
                return;
            }
            turn_end(inner, ok, interrupted, text);
        }
        AgentEvent::Notice(n) => inner.update(|s| s.feed.push(FeedKind::Notice, n)),
        AgentEvent::Error(e) => {
            let provider = inner.provider();
            let signed_out = provider.is_sign_in_problem(&e).then(|| (provider.sign_in_hint(), fix_for(&*provider, true)));
            inner.update(|s| {
                if let Some((reason, fix)) = signed_out {
                    s.phase = Phase::Offline { reason };
                    s.provider.fix = fix;
                }
                s.feed.push(FeedKind::Error, e);
            });
        }
        AgentEvent::Exited(_) => {
            inner.foreground.lock().unwrap_or_else(|p| p.into_inner()).take();
            crate::background::drop_experts(inner);
            inner.update(|s| {
                (s.stopping, s.turn_on) = (false, false);
                // The first part went to the session that's gone: the next gets the whole.
                crate::headstart::session_gone(s);
                // Stopped, and now idle: there's no "continue" to wait for, and the user's stop
                // still holds. The rest of what they said doesn't start a new session on its own.
                if s.is_paused() && s.rest.take().is_some() {
                    s.feed.push(FeedKind::Notice, "The rest of your last request was dropped with the session; say it again to go on.");
                }
                if !matches!(s.phase, Phase::Offline { .. }) {
                    s.phase = Phase::Idle;
                    s.feed.push(FeedKind::Notice, "The agent session ended; it restarts with your next request.");
                }
            });
            crate::route::send_rest_afresh(inner);
        }
    }
}

fn turn_end(inner: &Arc<Inner>, ok: bool, interrupted: bool, text: String) {
    crate::tools::clear_early(inner);
    crate::tools::clear_looks(inner);
    crate::headstart::recheck(inner);
    let rest = inner.update(|s| {
        s.narration.clear();
        s.last_reply = None;
        s.last_told = None;
        // Words the user said mid-task that arrived as the turn ended are what the agent's
        // next turn starts from: whatever it plans then has heard them.
        s.gate.reset();
        s.ahead.unheard = false;
        // Waiting for an expert isn't the end: "finish it" still holds for the turn its answer starts.
        if !ok || s.experts.is_empty() {
            s.to_the_end = None;
        }
        s.stage.driving = false;
        s.stage.target = None;
        // Answered about: the ring around what the user picked goes.
        if std::mem::take(&mut s.pick_sent) {
            s.stage.picked = None;
        }
        let quiet = std::mem::take(&mut s.quiet_turn);
        if !ok && !interrupted && !text.is_empty() {
            s.feed.push(FeedKind::Error, text);
        } else if ok && !interrupted && quiet && !s.is_paused() && !text.trim().is_empty() && !glide_provider::is_waiting(&text) {
            // An answer written as plain text, never shown: it is now.
            // Written ahead of the end of what they say: shown then, if that was all of it.
            if crate::headstart::held(s) {
                s.ahead.reply = Some(text);
            } else {
                s.show_reply(&text);
            }
        }
        if !s.is_paused() && !matches!(s.phase, Phase::Offline { .. }) {
            s.phase = Phase::Idle;
        }
        // The whole of a request it had the first part of goes next, and the notes with it.
        s.rest.is_some() && s.phase == Phase::Idle
    });
    if rest {
        crate::route::send_rest(inner);
        return;
    }
    // A background task (a watch that hit at once) that finished during the turn waits in the
    // inbox for the next tool result, and there was none: it goes out now, with any other
    // notes, rather than when the user next speaks.
    crate::background::deliver_waiting(inner);
}

/// The user asked for the task to be taken to its end ("keep going", "finish it") and the
/// agent stopped early (a progress report, "shall I go on?"): send it back to work instead of
/// ending the turn. Not when it says it's over, asks for something real (a review is open),
/// or the user stopped it.
fn keep_going(inner: &Arc<Inner>, ok: bool, result: &str) -> bool {
    // Without a session nothing can be sent: decide nothing, so the turn ends normally (and
    // its reply is still shown).
    let Some(session) = inner.session() else { return false };
    let again = inner.update(|s| {
        let last = s.last_reply.clone().unwrap_or_else(|| result.to_string());
        // Or said only to the user: Codex puts “Finished:” in `tell_user` and closes with
        // something else, and was sent back two dozen times to a task it had done. Just that
        // word there: "I couldn't find it in Safari, trying Chrome" may come mid-turn.
        let told_over = s.last_told.as_deref().is_some_and(|t| t.trim_start().trim_start_matches('*').starts_with("Finished:"));
        let over = last.trim_start().starts_with("Finished") || quiet::says_over(&last) || told_over;
        let Some(left) = s.to_the_end.filter(|n| *n > 0) else { return false };
        // The whole request is still to go: it goes as this turn ends, not "keep going" on the part.
        if s.rest.is_some() {
            return false;
        }
        // With an expert still at it, its turn ended to wait for the answer, which starts the next.
        if !ok || over || !s.experts.is_empty() || s.is_paused() || s.review.is_some() || matches!(s.phase, Phase::Offline { .. }) {
            return false;
        }
        s.to_the_end = Some(left - 1);
        s.last_reply = None;
        s.last_told = None;
        s.narration.clear();
        s.phase = Phase::Thinking;
        true
    });
    if again {
        // In the outbox, behind anything the user said that's still going out.
        let sender = inner.clone();
        inner.queue_send(move || crate::route::current_session(&sender, session).send(prompts::KEEP_GOING));
    }
    again
}

#[cfg(test)]
mod tests {
    use crate::inner::Inner;
    use std::sync::Arc;

    use crate::testing::NoScreen;

    #[test]
    fn words_said_as_a_turn_ends_are_the_next_turns_start() {
        // Measured (agent e2e): the agent finished typing twelve months, then "actually, only
        // the first three" arrived; its fix, planned after reading that, was refused as stale.
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        inner.update(|s| s.gate.note("actually, only the first three months"));
        super::turn_end(&inner, true, false, String::new());
        assert_eq!(inner.update(|s| s.gate.check_action()), Ok(()), "the fix goes ahead");
    }

    #[test]
    fn a_model_change_mid_task_ends_the_task() {
        // The killed session's turn end never comes: without this the panel stayed on
        // "working", Stop showing, with nothing running.
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(crate::testing::Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session, generation: 1 });
        inner.update(|s| {
            s.phase = glide_core::Phase::Acting;
            s.stage.driving = true;
        });
        super::end_session(&inner);
        assert!(inner.session().is_none());
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Idle);
        assert!(!inner.read(|s| s.stage.driving));
        assert!(inner.read(|s| s.feed.items().iter().any(|i| i.text.contains("model changed"))));
    }

    #[test]
    fn finished_said_to_the_user_ends_keep_going() {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(crate::testing::Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session, generation: 1 });
        let tell = |t: &str| crate::tools::talk::tell_user(&inner, &serde_json::json!({ "text": t }));
        inner.update(|s| s.to_the_end = Some(40));
        for t in ["Two of five done.", "I couldn't find it in Safari, so I'm trying Chrome.", "Finished the first list, on to the second."] {
            tell(t);
            assert!(super::keep_going(&inner, true, "Three of five done."), "not over: back to work after {t:?}");
        }
        tell("Finished: the note is written and 12 × 12 is **144**.");
        assert!(!super::keep_going(&inner, true, "Both are complete."));
    }

    #[test]
    fn an_answer_written_as_plain_text_is_shown() {
        // Claude, asked "How much is this one a month?", sometimes just writes "**95**" and ends:
        // the user saw nothing. Only for a turn the user started that showed them nothing else.
        use glide_mcp::ToolHandler;
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session: Arc<dyn glide_provider::Session> = Arc::new(crate::testing::Recorded::default());
        let tools = crate::tools::Tools::new(inner.clone());
        let shown = |calls: &[&str], text: &str, user: bool| {
            inner.update(|s| s.reply = None);
            if user {
                crate::route::session_for_user(&inner, session.clone());
            } else {
                crate::route::current_session(&inner, session.clone());
            }
            for c in calls {
                tools.call(c, &serde_json::json!({ "text": "Told.", "marks": [] }));
            }
            super::apply(&inner, glide_provider::AgentEvent::TurnEnd { ok: true, interrupted: false, text: text.into(), duration_ms: 0 });
            inner.read(|s| s.reply.as_ref().map(|r| r.text.clone()))
        };
        assert_eq!(shown(&[], "**95**", true).as_deref(), Some("**95**"));
        assert_eq!(shown(&["observe", "screenshot"], "It's **95** a month.", true).as_deref(), Some("It's **95** a month."), "it only looked");
        assert_eq!(shown(&["annotate"], "I circled it.", true), None, "it showed the user something");
        assert_eq!(shown(&["tell_user"], "Answered.", true).as_deref(), Some("Told."), "said once, with tell_user");
        assert_eq!(shown(&[], "Waiting.", true), None, "waiting for an expert");
        assert_eq!(shown(&[], "The expert agrees.", false), None, "not a turn the user started");
    }

    #[test]
    fn words_said_right_after_a_stop_keep_the_panel_busy() {
        // The stopped turn's end comes after the user's next words: it went idle (no Stop
        // button, "open Chrome" taken as a new request) while the new turn ran.
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let end = |ok| glide_provider::AgentEvent::TurnEnd { ok, interrupted: !ok, text: String::new(), duration_ms: 0 };
        let working = |s: &mut crate::state::State| (s.phase, s.turn_on) = (glide_core::Phase::Acting, true);
        inner.update(working);
        crate::engine::pause(&inner, false);
        inner.update(|s| s.phase = glide_core::Phase::Thinking); // "no, the other one"
        super::apply(&inner, end(false));
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Thinking, "the new turn is on");
        super::apply(&inner, end(true));
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Idle, "its own end ends it");
        // Nothing said: the pause stays, and the next turn ends as usual.
        inner.update(working);
        crate::engine::pause(&inner, false);
        super::apply(&inner, end(false));
        assert!(inner.read(|s| s.is_paused()));
        inner.update(|s| s.phase = glide_core::Phase::Thinking);
        super::apply(&inner, end(false));
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Idle);
    }

    #[test]
    fn a_dropped_task_is_over() {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(crate::testing::Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 1 });
        inner.update(|s| {
            (s.phase, s.turn_on, s.quiet_turn) = (glide_core::Phase::Acting, true, true);
            s.stack.set_plan(Some("Book a flight".into()), None, vec![]);
        });
        crate::engine::pause(&inner, true);
        crate::engine::drop_task(&inner);
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Idle, "nothing waits for a continue");
        assert!(inner.read(|s| s.stack.current().is_none()));
        // A call it had on its way does nothing, and its question doesn't open.
        let act = [glide_desktop::Action::OpenApp { name: "Notes".into() }];
        assert!(crate::tools::desk::run_checked(&inner, &act).is_err_and(|e| e.contains("Paused by the user")));
        assert_eq!(crate::tools::talk::go_ahead(&inner, "Pay?", None, glide_core::Risk::Normal), glide_core::Verdict::Denied);
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Idle);
        // Its end shows no answer and sets nothing off.
        super::apply(&inner, glide_provider::AgentEvent::TurnEnd { ok: true, interrupted: false, text: "Booked.".into(), duration_ms: 0 });
        assert!(inner.read(|s| s.phase == glide_core::Phase::Idle && s.reply.is_none() && !s.is_halted()));
        assert!(session.0.lock().unwrap().is_empty());
        // The next request is a new one, and says the old one is off.
        crate::route::submit(&inner, "What's the weather in Porto?");
        for _ in 0..200 {
            if !session.0.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let got = session.0.lock().unwrap().join("\n");
        assert!(got.contains(crate::prompts::DROPPED) && got.contains("Porto") && !got.contains("You were paused"), "{got}");
    }

    #[test]
    fn saying_never_mind_mid_task_drops_it() {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        inner.update(|s| s.phase = glide_core::Phase::Thinking);
        crate::route::submit(&inner, "Okay, never mind.");
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Idle);
    }

    #[test]
    fn a_stop_while_glide_opens_an_app_doesnt_eat_the_next_turns_end() {
        // "Open Chrome" is Glide's own doing: the agent has no turn to end, so the next turn's
        // end is its own. Taken for a stopped one's, it left the panel on "thinking" for good.
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(crate::testing::Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 1 });
        inner.update(|s| s.phase = glide_core::Phase::Acting); // `open_now`
        crate::engine::pause(&inner, true);
        inner.update(|s| s.phase = glide_core::Phase::Thinking);
        crate::route::current_session(&inner, session);
        super::apply(&inner, glide_provider::AgentEvent::TurnEnd { ok: true, interrupted: false, text: String::new(), duration_ms: 0 });
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Idle);
    }

    #[test]
    fn a_model_change_ends_a_paused_task() {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(crate::testing::Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session, generation: 1 });
        inner.update(|s| s.phase = glide_core::Phase::Paused { took_over: false });
        super::end_session(&inner);
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Idle);
    }

    #[test]
    fn a_model_change_when_idle_says_nothing() {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(crate::testing::Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session, generation: 1 });
        inner.update(|s| s.phase = glide_core::Phase::Idle);
        super::end_session(&inner);
        assert!(inner.read(|s| s.feed.items().is_empty()));
    }

    #[test]
    fn the_agents_own_text_is_never_shown() {
        // What the user sees is up to the agent (`tell_user`): its text, however much it looks
        // like an answer, stays out of the panel.
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        super::apply(&inner, glide_provider::AgentEvent::Text("This is a release announcement from Vercel.".into()));
        super::turn_end(&inner, true, false, String::new());
        assert!(inner.read(|s| s.reply.is_none()));
    }

    #[test]
    fn the_ring_goes_once_the_agent_has_answered_about_it() {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let pick = glide_core::Pick::Area(glide_core::Rect::new(1.0, 2.0, 30.0, 40.0));
        inner.update(|s| s.stage.picked = Some(pick));
        super::turn_end(&inner, true, false, String::new());
        assert_eq!(inner.read(|s| s.stage.picked), Some(pick), "not sent yet: it waits for the user's question");
        inner.update(|s| s.pick_sent = true);
        super::turn_end(&inner, true, false, String::new());
        assert_eq!(inner.read(|s| s.stage.picked), None);
    }

    #[test]
    fn a_result_that_came_while_the_turn_ended_is_sent_once_it_has() {
        // A watch whose condition already held hit a second in, while the agent was still
        // writing “I'm watching…”: its result went to the inbox, which only rides along with a
        // tool result, and the turn ended without one.
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(crate::testing::Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 1 });
        inner.update(|s| {
            s.phase = glide_core::Phase::Thinking;
            s.inbox.push("📬 Background task “Watching” finished: “Continue” on screen.".into());
        });
        super::turn_end(&inner, true, false, String::new());
        let (tx, rx) = std::sync::mpsc::channel();
        inner.queue_send(move || tx.send(()).unwrap());
        rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        let sent = session.0.lock().unwrap().clone();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].contains("“Continue” on screen"));
        assert!(inner.read(|s| s.inbox.is_empty()));
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Thinking, "a turn for it is on");
    }

    #[test]
    fn finish_it_outlasts_the_wait_for_an_expert() {
        // "Finish it": the agent ends its turn to wait for the expert. Sent straight back to
        // work it would only spend its turns waiting; forgotten, it could stop early after.
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(crate::testing::Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session, generation: 1 });
        inner.update(|s| {
            s.phase = glide_core::Phase::Thinking;
            s.to_the_end = Some(5);
            let view = glide_core::Thinking { id: 1, model: "Opus".into(), question: "q".into(), started_ms: 0, elapsed_s: 0 };
            s.experts.push(crate::background::Expert::of(view));
        });
        let ends = || super::apply(&inner, glide_provider::AgentEvent::TurnEnd { ok: true, interrupted: false, text: "Waiting".into(), duration_ms: 0 });
        ends();
        assert_eq!(inner.read(|s| (s.phase.clone(), s.to_the_end)), (glide_core::Phase::Idle, Some(5)));
        inner.update(|s| s.experts.clear());
        ends();
        assert_eq!(inner.read(|s| (s.phase.clone(), s.to_the_end)), (glide_core::Phase::Thinking, Some(4)), "back to work");
    }

    #[test]
    fn a_note_alone_waits_for_the_user() {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(crate::testing::Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 1 });
        inner.update(|s| {
            s.phase = glide_core::Phase::Thinking;
            s.inbox.push(crate::prompts::pressed_for_user("down", &["down"]));
        });
        super::turn_end(&inner, true, false, String::new());
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Idle);
        assert_eq!(inner.read(|s| s.inbox.len()), 1);
        assert!(session.0.lock().unwrap().is_empty());
    }

    #[test]
    fn spots_sign_in_errors() {
        let p = glide_provider::by_id("claude").unwrap();
        assert!(p.is_sign_in_problem("Not logged in · Please run /login"));
        assert!(!p.is_sign_in_problem("Rate limited"));
    }
}
