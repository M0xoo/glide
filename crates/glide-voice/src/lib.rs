//! Glide's voice input: streaming speech-to-text behind [`Recognizer`].
//!
//! [`apple::AppleSpeech`] runs Apple's on-device SpeechAnalyzer in a small Swift helper
//! (`helper/main.swift`) and talks to it over pipes. [`agent::WithAgent`] wraps it: while
//! Claude or Codex is the agent, its own voice input has the last word on what was said.

pub mod agent;
pub mod apple;
pub mod claude;
pub mod codex;
mod event;
mod live;
mod relay;

pub use event::{parse, Loudness, Mic, VoiceEvent};

/// A streaming recognizer. Calls return at once; results arrive as [`VoiceEvent`]s.
pub trait Recognizer: Send + Sync {
    /// Open the mic and start transcribing.
    fn start(&self);
    /// End this utterance but keep listening: its words are delivered, then its
    /// [`VoiceEvent::Ended`], while new audio already goes to the next utterance. Hands-free uses
    /// this, so there's no gap between one thing said and the next.
    fn next(&self);
    /// The user is done: close the mic, deliver every word, then [`VoiceEvent::Ended`].
    fn stop(&self);
    /// Throw the utterance away: close the mic, then [`VoiceEvent::Cancelled`].
    fn cancel(&self);
    /// Words likely to be said (names on screen), to bias recognition. Applies from the next
    /// utterance.
    fn set_context(&self, words: &[String]);
    /// Glide is closing: end the recognizer for good (the mic closes with it).
    fn shutdown(&self) {}
    /// Does the turn so far sound finished? Answered with [`VoiceEvent::Turn`], if the
    /// recognizer can tell.
    fn judge_turn(&self) {}
    /// Unless more is said, [`Recognizer::next`] follows in a moment: a recognizer that takes a
    /// while to settle its words can start on it.
    fn soon(&self) {}
    /// Use this agent's voice input for what was said (`None`: don't), if the recognizer can.
    fn use_agent(&self, _with: Option<agent::Ear>) {}
}
