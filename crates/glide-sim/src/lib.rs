//! A simulated Mac for testing Glide without the user's screen: [`SimDesktop`] implements
//! `glide_desktop::Desktop` over apps that live in memory ([`apps`]), so the real engine and the
//! real agent can run tasks, be timed and be checked, while nothing is clicked, typed, shown,
//! heard or played on the computer it runs on.

pub mod app;
pub mod apps;
pub mod desktop;
pub mod files;
pub mod render;
pub mod speaker;

pub use desktop::{Latency, SimDesktop};
pub use speaker::Speaker;
