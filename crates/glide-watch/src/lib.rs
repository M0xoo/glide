//! Watching one window, or a video, over time without sending every frame to the model.
//!
//! A helper (`helper/watch.swift`) captures the window with ScreenCaptureKit at a few frames a
//! second, hashes each one, and reads (Vision OCR) only the frames that changed: a new scene at
//! once, other changes at most once per `read_every`. It transcribes the window's sound. This
//! crate checks the agent's condition on every read and phrase ([`until`]), places the text
//! read on screen so a script can click it ([`spot`]), and gathers a text timeline with a few
//! pictures for the agent ([`digest`]).

pub mod digest;
pub mod event;
pub mod session;
pub mod spot;
pub mod until;

pub use digest::Digest;
pub use session::{frame_path, helper, on_hit, run, Ended, Judge, Next, Outcome, Seen, Spec, Stats, Target, Watcher};
pub use spot::{locate, Frame, Spot};
pub use until::{Hit, Until};
