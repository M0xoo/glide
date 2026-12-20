//! User settings, persisted as JSON in Glide's support folder.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// How visibly Glide moves: the pause before each action that shows where it will land.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pace {
    Fast,
    #[default]
    Balanced,
    Deliberate,
}

impl Pace {
    pub fn preview_ms(self) -> u64 {
        match self {
            Self::Fast => 0,
            // The pointer's own glide to the target shows where it's going and the ring stays
            // up after the click; this is only the beat before it (it adds up: nine Calculator
            // keys spent half a second in it at 60 ms).
            Self::Balanced => 25,
            Self::Deliberate => 450,
        }
    }

    pub const ALL: [Pace; 3] = [Self::Fast, Self::Balanced, Self::Deliberate];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Balanced => "Balanced",
            Self::Deliberate => "Deliberate",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub provider: String,
    pub model: String,
    /// Reasoning effort passed to the provider (`low` keeps steps quick).
    pub effort: Option<String>,
    pub pace: Pace,
    /// Countdown before a normal-risk confirmation proceeds on its own.
    pub confirm_countdown_ms: u64,
    /// Listen hands-free from launch (the panel's mic button turns it off, and that sticks).
    pub voice: bool,
    /// End a turn soon after a pause that sounds finished (Smart Turn), instead of waiting the
    /// learned pause. Off: the model is still asked, and what it says only traced.
    pub smart_turn: bool,
    /// The model and effort last used on each other provider, so switching back to one picks
    /// up where it was (Claude on low effort after a spell on Codex at medium).
    pub remembered: BTreeMap<String, Choice>,
    /// The model hard questions go to (`ask_expert`), by provider: a model id, or "off". None
    /// for a provider: its smartest.
    pub experts: BTreeMap<String, String>,
}

/// A provider's model and effort, as last picked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub model: String,
    pub effort: Option<String>,
}

impl Settings {
    /// Switch to `provider`'s `model`: the provider left is remembered, and the effort is the
    /// one last used on `provider` (its default the first time).
    pub fn switch_to(&mut self, provider: &str, model: &str, default_effort: Option<&str>) {
        if self.provider != provider {
            let left = Choice { model: std::mem::take(&mut self.model), effort: self.effort.take() };
            self.remembered.insert(std::mem::replace(&mut self.provider, provider.to_string()), left);
            self.effort = match self.remembered.get(provider) {
                Some(c) => c.effort.clone(),
                None => default_effort.map(String::from),
            };
        }
        self.model = model.to_string();
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: "claude".into(),
            model: "sonnet".into(),
            effort: Some("low".into()),
            pace: Pace::Balanced,
            confirm_countdown_ms: 4000,
            voice: true,
            smart_turn: false,
            remembered: BTreeMap::new(),
            experts: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self).map_err(std::io::Error::other)?)
    }
}

/// `~/Library/Application Support/Glide`, or `GLIDE_SUPPORT_DIR` (tests run Glide with their own
/// settings there, leaving the user's alone).
pub fn support_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("GLIDE_SUPPORT_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Library/Application Support/Glide")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_provider_keeps_its_own_model_and_effort() {
        let mut s = Settings::default();
        assert_eq!((s.provider.as_str(), s.effort.as_deref()), ("claude", Some("low")));
        s.switch_to("codex", "gpt-6-luna", Some("medium"));
        assert_eq!((s.model.as_str(), s.effort.as_deref()), ("gpt-6-luna", Some("medium")));
        s.effort = Some("high".into());
        s.switch_to("claude", "opus", Some("low"));
        assert_eq!((s.model.as_str(), s.effort.as_deref()), ("opus", Some("low")), "Claude's own effort, not Codex's");
        s.switch_to("codex", "gpt-6-luna", Some("medium"));
        assert_eq!(s.effort.as_deref(), Some("high"), "Codex as it was left");
        s.switch_to("codex", "gpt-5.6-luna", Some("medium"));
        assert_eq!((s.model.as_str(), s.effort.as_deref()), ("gpt-5.6-luna", Some("high")), "same provider: only the model changes");
    }

    #[test]
    fn round_trips_and_fills_missing_fields() {
        let dir = std::env::temp_dir().join(format!("glide-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        let s = Settings { model: "opus".into(), pace: Pace::Fast, ..Default::default() };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        std::fs::write(&path, r#"{"model":"haiku"}"#).unwrap();
        let partial = Settings::load(&path);
        assert_eq!(partial.model, "haiku");
        assert_eq!(partial.provider, "claude");
        let _ = std::fs::remove_dir_all(dir);
    }
}
