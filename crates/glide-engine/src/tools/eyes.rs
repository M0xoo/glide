//! Eyes for a watch's `until.looks`: models shown the window's frames one at a time and asked
//! whether what the agent described is in them. Text and speech conditions are checked on this
//! Mac for free; this is for what has no words (a game, a stream, a face).
//!
//! Two looks: a small, fast model on every frame, and when it says yes, the agent's own model
//! on the same frame before the watch fires. The small one alone mistakes a dark scene for a
//! grey death screen; a wrong stop costs more than a second spent checking.

use base64::Engine as _;
use glide_provider::{AgentEvent, Provider, Session, SessionSpec, ToolProfile};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Looks before a session starts over, so the pictures it was shown don't pile up in its
/// context (each is ~1k tokens).
const LOOKS_PER_SESSION: u32 = 20;
/// The longest one look may take.
const LOOK_MAX: Duration = Duration::from_secs(30);

const GLANCE: &str = "You look at frames of a window on a Mac, one at a time, for something a person described. \
Judge only the picture you're shown, not earlier ones. Don't use tools. Say yes only when it's unmistakably there, \
not when the picture merely resembles it (a dark scene isn't a grey screen; a similar colour isn't the thing). Answer on one line: \
`YES: <what you see that matches, in at most 12 words>`, else `NO`.";

const CHECK: &str = "You check frames of a window on a Mac that a quicker look flagged as showing something a person \
described. It is often wrong: be strict. Use what you know about the app or game in the picture to tell the real thing \
from a look-alike (e.g. a game's death screen from a merely dark scene). Don't use tools. Answer on one line: \
`YES: <the evidence you see, in at most 15 words>` only if it's clearly there, else `NO: <why not, in a few words>`.";

/// One model's conversation, started again every `LOOKS_PER_SESSION` looks.
struct Eye {
    model: String,
    prompt: &'static str,
    open: Option<Open>,
}

struct Open {
    session: Box<dyn Session>,
    events: Receiver<AgentEvent>,
    looks: u32,
}

impl Eye {
    fn new(model: String, prompt: &'static str) -> Self {
        Self { model, prompt, open: None }
    }

    /// Its answer to `question` about the picture. A look that fails ends the session: its late
    /// events would otherwise be read as the next look's answer, about another picture.
    fn ask(&mut self, provider: &dyn Provider, cwd: &Path, question: &str, jpeg_base64: &str) -> Result<String, String> {
        let answer = self.ask_open(provider, cwd, question, jpeg_base64);
        if answer.is_err() {
            self.close();
        }
        answer
    }

    fn ask_open(&mut self, provider: &dyn Provider, cwd: &Path, question: &str, jpeg_base64: &str) -> Result<String, String> {
        if self.open.as_ref().is_some_and(|o| o.looks >= LOOKS_PER_SESSION || !o.session.is_alive()) {
            self.close();
        }
        if self.open.is_none() {
            let _ = std::fs::create_dir_all(cwd);
            let spec = SessionSpec {
                system_prompt: self.prompt.into(),
                model: self.model.clone(),
                effort: None,
                profile: ToolProfile::WebOnly,
                hard: false,
                mcp: None,
                cwd: cwd.to_path_buf(),
            };
            let (session, events) = provider.start(spec)?;
            self.open = Some(Open { session, events, looks: 0 });
        }
        let open = self.open.as_mut().expect("opened");
        open.looks += 1;
        open.session.send_with_image(question, jpeg_base64);
        let asked = Instant::now();
        let mut last_text = String::new();
        let answer = loop {
            let left = LOOK_MAX.checked_sub(asked.elapsed()).ok_or("no answer in time")?;
            match open.events.recv_timeout(left) {
                Ok(AgentEvent::Text(t)) => last_text = t,
                Ok(AgentEvent::TurnEnd { ok: true, text, .. }) => break if text.trim().is_empty() { last_text } else { text },
                Ok(AgentEvent::TurnEnd { ok: false, text, .. }) => break Err(if text.is_empty() { "the look failed".into() } else { text })?,
                Ok(AgentEvent::Error(e)) => break Err(e)?,
                Ok(AgentEvent::Exited(_)) | Err(RecvTimeoutError::Disconnected) => break Err("the model that looks stopped".to_string())?,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => break Err("no answer in time".to_string())?,
            }
        };
        if answer.trim().is_empty() {
            return Err("an empty answer".into());
        }
        Ok(answer)
    }

    fn close(&mut self) {
        if let Some(o) = self.open.take() {
            o.session.kill();
        }
    }
}

impl Drop for Eye {
    fn drop(&mut self) {
        self.close();
    }
}

pub struct Eyes {
    provider: Arc<dyn Provider>,
    cwd: PathBuf,
    glance: Eye,
    /// The agent's model, when it isn't the one that glances.
    check: Option<Eye>,
}

impl Eyes {
    /// `check_model`: the model that confirms a yes (the agent's).
    pub fn new(provider: Arc<dyn Provider>, cwd: PathBuf, check_model: &str) -> Self {
        // The fastest the provider has: most looks are a no.
        let quick = provider.models().first().map(|m| m.id.clone()).unwrap_or_else(|| provider.default_model());
        let check = (check_model != quick).then(|| Eye::new(check_model.to_string(), CHECK));
        Self { provider, cwd, glance: Eye::new(quick, GLANCE), check }
    }

    /// The watch's judge: one look at a time, on the watch's own thread.
    pub fn judge(self) -> glide_watch::Judge {
        let eyes = Mutex::new(self);
        glide_watch::Judge(Arc::new(move |path: &Path, wanted: &[String]| eyes.lock().unwrap_or_else(|p| p.into_inner()).look(path, wanted)))
    }

    fn look(&mut self, path: &Path, wanted: &[String]) -> Result<Option<String>, String> {
        let jpeg = std::fs::read(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        let jpeg = base64::engine::general_purpose::STANDARD.encode(jpeg);
        let q = question(wanted);
        let glanced = parse(&self.glance.ask(&*self.provider, &self.cwd, &q, &jpeg)?);
        let (Some(seen), Some(check)) = (&glanced, self.check.as_mut()) else { return Ok(glanced) };
        let asked = format!("{q}\nThe quicker look said: {seen}");
        Ok(parse(&check.ask(&*self.provider, &self.cwd, &asked, &jpeg)?))
    }
}

fn question(wanted: &[String]) -> String {
    match wanted {
        [one] => format!("Is this in the picture: {one}?"),
        many => format!("Is any of these in the picture?\n{}", many.iter().map(|w| format!("- {w}")).collect::<Vec<_>>().join("\n")),
    }
}

/// `YES: a kill feed entry` → what was seen; anything else is a no.
fn parse(answer: &str) -> Option<String> {
    let line = answer.lines().map(str::trim).find(|l| !l.is_empty())?.trim_matches(|c| c == '`' || c == '*');
    let rest = line.strip_prefix("YES").or_else(|| line.strip_prefix("Yes")).or_else(|| line.strip_prefix("yes"))?;
    if rest.starts_with(char::is_alphanumeric) {
        return None;
    }
    let what = rest.trim_start_matches([':', ',', '.', '-', ' ', '—']).trim();
    Some(if what.is_empty() { "it".into() } else { what.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_yes_or_a_no() {
        assert_eq!(parse("YES: a kill feed entry, top right"), Some("a kill feed entry, top right".into()));
        assert_eq!(parse("`YES: the streamer on camera`"), Some("the streamer on camera".into()));
        assert_eq!(parse("Yes"), Some("it".into()));
        assert_eq!(parse("NO"), None);
        assert_eq!(parse("No, only the map."), None);
        assert_eq!(parse("\n\nNO\n"), None);
        assert_eq!(parse(""), None);
        assert_eq!(parse("Yesterday's match, not this one"), None, "a word that starts with yes isn't one");
    }

    /// Its first session fails a look and answers it late; the next one answers at once.
    #[derive(Default)]
    struct Late(std::sync::atomic::AtomicUsize);

    impl Provider for Late {
        fn id(&self) -> &'static str {
            "late"
        }
        fn label(&self) -> &'static str {
            "Late"
        }
        fn health(&self) -> glide_provider::Health {
            Default::default()
        }
        fn models(&self) -> Vec<glide_provider::ModelInfo> {
            Vec::new()
        }
        fn default_model(&self) -> String {
            "m".into()
        }
        fn sign_in_hint(&self) -> String {
            String::new()
        }
        fn start(&self, _: SessionSpec) -> Result<glide_provider::Started, String> {
            let (tx, rx) = std::sync::mpsc::channel();
            let end = |text: &str| AgentEvent::TurnEnd { ok: true, interrupted: false, text: text.into(), duration_ms: 0 };
            if self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                let _ = tx.send(AgentEvent::Error("overloaded".into()));
                let _ = tx.send(end("about the first picture"));
            } else {
                let _ = tx.send(end("about the second picture"));
            }
            Ok((Box::new(crate::testing::Recorded::default()), rx))
        }
    }

    #[test]
    fn a_failed_looks_late_answer_isnt_the_next_ones() {
        let (p, cwd) = (Late::default(), std::env::temp_dir().join("glide-eyes-late"));
        let mut eye = Eye::new("m".into(), "");
        assert!(eye.ask(&p, &cwd, "?", "").is_err());
        assert_eq!(eye.ask(&p, &cwd, "?", "").as_deref(), Ok("about the second picture"));
    }

    fn asset(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/assets").join(name)
    }

    fn eyes() -> Eyes {
        let provider = glide_provider::by_id("claude").expect("the claude provider");
        Eyes::new(provider, std::env::temp_dir().join("glide-eyes-test"), "sonnet")
    }

    /// From a live Twitch watch: Haiku alone said this dark river scene was the grey death screen.
    #[test]
    #[ignore = "real model (Claude CLI): cargo test -p glide-engine eyes -- --ignored"]
    fn a_dark_scene_is_not_a_death_screen() {
        let wanted = ["the game screen is grey/desaturated because the streamer's champion died".to_string()];
        let mut eyes = eyes();
        for _ in 0..3 {
            let seen = eyes.look(&asset("lol-dark-river-not-dead.jpg"), &wanted).expect("looked");
            assert_eq!(seen, None, "a false alarm");
        }
    }

    #[test]
    #[ignore = "real model (Claude CLI): cargo test -p glide-engine eyes -- --ignored"]
    fn what_is_there_is_seen() {
        let seen = eyes().look(&asset("red-circle.jpg"), &["a red circle is visible on the page".to_string()]).expect("looked");
        assert!(seen.is_some(), "missed it");
    }

    #[test]
    fn asks_for_one_or_any() {
        assert_eq!(question(&["a red banner".into()]), "Is this in the picture: a red banner?");
        assert!(question(&["a".into(), "b".into()]).contains("- a\n- b"));
    }
}
