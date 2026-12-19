//! Waiting for the screen to settle after an action, instead of for a fixed time: browser
//! automation (Playwright's auto-waiting) waits for a condition, not a duration. A new window, a
//! sheet, a focused field all show within a few tens of ms; a fixed half-second wait after every
//! key is most of what a step costs.

use std::time::{Duration, Instant};

/// How often the screen is read while waiting.
pub const POLL: Duration = Duration::from_millis(25);

/// Waits until `read` gives the same value for `quiet`, `max` at most. Returns how long it
/// waited. `read` is a cheap summary of what's in front (see `macos::settle::fingerprint`).
/// With `after_change`, stillness only counts once something changed: a long wait is for a
/// page or document to load, which the summary may not see start.
pub fn until_quiet(quiet: Duration, max: Duration, after_change: bool, mut read: impl FnMut() -> u64, mut sleep: impl FnMut(Duration)) -> Duration {
    let start = Instant::now();
    let mut waited = Duration::ZERO;
    let mut last = read();
    let mut same_for = Duration::ZERO;
    let mut changed = !after_change;
    while waited < max && same_for < quiet {
        let step = POLL.min(max - waited);
        sleep(step);
        waited = start.elapsed().max(waited + step);
        let now = read();
        if now != last {
            last = now;
            same_for = Duration::ZERO;
            changed = true;
        } else if changed {
            same_for += step;
        }
    }
    waited.min(max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn run(quiet_ms: u64, max_ms: u64, changes_until_ms: u64) -> u64 {
        run_with(quiet_ms, max_ms, changes_until_ms, false)
    }

    fn run_with(quiet_ms: u64, max_ms: u64, changes_until_ms: u64, after_change: bool) -> u64 {
        // A fake clock: the screen keeps changing until `changes_until_ms`, then holds.
        let t = Cell::new(0u64);
        let read = || if t.get() < changes_until_ms { t.get() } else { u64::MAX };
        let sleep = |d: Duration| t.set(t.get() + d.as_millis() as u64);
        until_quiet(Duration::from_millis(quiet_ms), Duration::from_millis(max_ms), after_change, read, sleep);
        t.get()
    }

    #[test]
    fn returns_once_the_screen_holds_still() {
        assert_eq!(run(150, 1_500, 0), 150, "nothing changing: just the quiet period");
        assert_eq!(run(150, 1_500, 300), 450, "a window opening for 300 ms, then quiet");
    }

    #[test]
    fn never_longer_than_asked() {
        assert_eq!(run(150, 500, 10_000), 500, "a page that never stops changing");
        assert_eq!(run(150, 60, 0), 60, "a wait shorter than the quiet period");
    }

    #[test]
    fn a_long_wait_ends_early_only_once_something_changed() {
        assert_eq!(run_with(200, 3_000, 0, true), 3_000, "nothing seen to change: maybe a page loading unseen");
        assert_eq!(run_with(200, 3_000, 500, true), 700, "it changed, then held still");
    }
}
