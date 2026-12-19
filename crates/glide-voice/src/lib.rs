//! Glide's voice input: streaming speech-to-text behind [`Recognizer`].
//!
//! The macOS implementation, [`apple::AppleSpeech`], runs Apple's on-device SpeechAnalyzer in a
//! small Swift helper (`helper/main.swift`) and talks to it over pipes. A cloud recognizer
//! would implement the same trait and emit the same [`VoiceEvent`]s.

pub mod apple;
mod event;

pub use event::{parse, Loudness, Mic, VoiceEvent};

/// A streaming recognizer. Calls return at once; results arrive as [`VoiceEvent`]s.
pub trait Recognizer: Send + Sync {
    /// Open the mic and start transcribing.
    fn start(&self);
    /// End this utterance but keep listening: its words are delivered, then its
    /// [`VoiceEvent::Ended`], while new audio already goes to the next utterance. Hands-free uses
    /// this, so there's no gap between one thing said and the next.
    fn next(&self);
    /// The speaker paused: deliver what they said so far as settled words, and listen on (a
    /// pause may or may not end what they're saying).
    fn settle(&self) {}
    /// The user is done: close the mic, deliver every word, then [`VoiceEvent::Ended`].
    fn stop(&self);
    /// Throw the utterance away: close the mic, then [`VoiceEvent::Cancelled`].
    fn cancel(&self);
    /// Words likely to be said (names on screen), to bias recognition. Applies from the next
    /// utterance.
    fn set_context(&self, words: &[String]);
    /// Glide is closing: end the recognizer for good (the mic closes with it).
    fn shutdown(&self) {}
}
