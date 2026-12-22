//! Glide's domain model. Pure data and rules, no I/O and no clocks (time comes in as
//! milliseconds), so every rule here is unit-tested and shared by the engine and the UI.

pub mod arrows;
pub mod background;
pub mod feed;
pub mod gate;
pub mod geometry;
pub mod intent;
pub mod learn;
pub mod names;
pub mod open_app;
pub mod pacing;
pub mod pick;
pub mod profile;
pub mod review;
pub mod snapshot;
pub mod stage;
pub mod task;
pub mod places;
pub mod quick;
pub mod text;
pub mod quiet;
pub mod training;
pub mod soundalike;
pub mod vocab;
pub mod voice;
pub mod expert;
pub mod watching;

pub use arrows::{arrows_meant, spoken_arrows, unmistakable_arrows};
pub use background::{BgStatus, BgTask};
pub use feed::{Feed, FeedItem, FeedKind};
pub use gate::InterjectionGate;
pub use geometry::{Point, Rect};
pub use intent::{classify, to_the_end, Command, IntentContext};
pub use names::join_names;
pub use review::{Review, ReviewKind, Risk, Verdict};
pub use snapshot::{Permissions, Phase, ProviderView, Reply, Snapshot};
pub use stage::{Annotation, Caption, Stage};
pub use expert::Thinking;
pub use watching::Watching;
pub use task::{Step, StepStatus, Task, TaskStack};
pub use pick::{points_at, Pick};
pub use pacing::{Pacing, PauseKind, Pauses};
pub use voice::{pause_kind, turn_ends_after_ms, turn_ends_after_ms_paced, turn_ends_after_ms_with, Pause, Transcript, VoiceState, VoiceView};
