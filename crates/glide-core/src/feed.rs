//! The activity feed: a short, bounded log of what was said and done.

use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedKind {
    /// What the user typed or said.
    User,
    /// The agent's own words.
    Agent,
    /// Something the agent did on screen.
    Action,
    /// How Glide routed an input (stop, resume, interjection, …).
    Route,
    /// Background results and system notices.
    Notice,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeedItem {
    pub id: u64,
    pub kind: FeedKind,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Feed {
    items: VecDeque<FeedItem>,
    cap: usize,
    next_id: u64,
}

impl Default for Feed {
    fn default() -> Self {
        Self::with_capacity(80)
    }
}

impl Feed {
    pub fn with_capacity(cap: usize) -> Self {
        Self { items: VecDeque::with_capacity(cap), cap, next_id: 0 }
    }

    pub fn push(&mut self, kind: FeedKind, text: impl Into<String>) {
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        self.next_id += 1;
        if self.items.len() == self.cap {
            self.items.pop_front();
        }
        self.items.push_back(FeedItem { id: self.next_id, kind, text });
    }

    pub fn items(&self) -> Vec<FeedItem> {
        self.items.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_and_skips_blank() {
        let mut f = Feed::with_capacity(2);
        f.push(FeedKind::User, "a");
        f.push(FeedKind::Agent, "  ");
        f.push(FeedKind::Agent, "b");
        f.push(FeedKind::Action, "c");
        let items = f.items();
        assert_eq!(items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["b", "c"]);
        assert!(items[0].id < items[1].id);
    }
}
