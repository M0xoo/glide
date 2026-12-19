//! Moments where the agent waits on the user: confirming a risky action, or a question.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    /// Reversible but worth a glance (add to cart, fill a form): proceeds after a short
    /// countdown unless the user cancels.
    Normal,
    /// Irreversible or outward-facing (send, pay, delete, post): needs an explicit yes.
    High,
}

impl Risk {
    pub fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("normal") || s.eq_ignore_ascii_case("low") {
            Self::Normal
        } else {
            Self::High
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReviewKind {
    Confirm { risk: Risk, auto_approve_at_ms: Option<u64> },
    Ask { options: Vec<String> },
    /// The agent asks the user to point at something on screen (an area or a spot); typing or
    /// saying the answer works too.
    Point,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub id: u64,
    pub kind: ReviewKind,
    pub prompt: String,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Approved,
    Denied,
    Answer(String),
    /// The user pointed (`said`: their words with it, "this one", if they spoke).
    Picked { pick: crate::pick::Pick, said: Option<String> },
    TimedOut,
}

impl Verdict {
    /// What the agent reads back as the tool result.
    pub fn for_agent(&self) -> String {
        match self {
            Self::Approved => "Approved by the user. Go ahead.".into(),
            // Not "ask what they want instead": a second question after a no is a step and a
            // card the user didn't ask for. They say so if they want something else.
            Self::Denied => "The user declined. Do not do it. If they said what to do instead, do that; otherwise don't ask them again: stop, and say in one short sentence what you left as it was.".into(),
            Self::Answer(a) => format!("The user answered: {a}"),
            Self::Picked { pick, said } => {
                let said = said.as_ref().map(|w| format!(" They said: “{w}”.")).unwrap_or_default();
                format!("{}{said}", pick.note(false, None))
            }
            Self::TimedOut => "No answer from the user. Do not proceed with this action.".into(),
        }
    }
}
