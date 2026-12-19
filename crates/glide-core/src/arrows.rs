//! Spoken arrow keys: "down", "right", "left left up", "down three times".
//!
//! Said on its own, a direction means "press that arrow key" (moving in a game, a list, a
//! slide deck). It's decided here, by rules, so the key goes out at once instead of after a
//! round trip to the model, and so the recognizer's slips on such short words still land:
//! "Down, Hero" and "Right, arrow" are a direction and the word "arrow" misheard or said.

/// Keys for a message that is only arrow directions (and words around them), or `None` when
/// it says anything else.
pub fn spoken_arrows(text: &str) -> Option<Vec<&'static str>> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| !w.is_empty()).collect();
    if words.is_empty() || words.len() > MAX_WORDS {
        return None;
    }
    let mut keys: Vec<&'static str> = vec![];
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        if let Some(key) = direction(w) {
            keys.push(key);
        } else if let Some(n) = times(&words, &mut i) {
            // "down three times", "left twice": repeat the last direction.
            let last = *keys.last()?;
            keys.extend(std::iter::repeat_n(last, n.saturating_sub(1)));
        } else if !FILLER.contains(&w) {
            return None;
        }
        i += 1;
    }
    (!keys.is_empty() && keys.len() <= MAX_KEYS).then_some(keys)
}

/// Is `text` arrow keys beyond doubt? "Right." alone (or "right, right", "okay, right") is
/// also how people agree, and the way they start a sentence before a pause ("Right, so…"),
/// so it's a key only with something that makes it one: another direction, "arrow", "go",
/// "press", a count. Hands-free, the doubtful ones are not acted on, nor hurried.
pub fn unmistakable_arrows(text: &str) -> bool {
    let Some(keys) = spoken_arrows(text) else { return false };
    let lower = text.to_lowercase();
    let words = lower.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| !w.is_empty());
    keys.iter().any(|k| *k != "right") || words.into_iter().any(|w| MAKES_IT_A_KEY.contains(&w) || w.chars().any(|c| c.is_ascii_digit()))
}

/// Arrow keys to press: beyond doubt, or any directions while arrows are in play (the user or
/// Glide pressed one a moment ago, as in a game), when a lone "right" is a move, not a yes.
pub fn arrows_meant(text: &str, arrows_in_play: bool) -> bool {
    unmistakable_arrows(text) || (arrows_in_play && spoken_arrows(text).is_some())
}

/// Words that turn a lone "right" into the arrow key.
const MAKES_IT_A_KEY: &[&str] = &[
    "ar", "arr", "arro", "arrow", "arrows", "hero", "heroes", "error", "errors", "aero", "arrow's", "harrow", "key", "keys", "press", "hit",
    "tap", "go", "move", "swipe", "slide", "twice", "thrice", "times", "time", "two", "three", "four", "five", "six", "seven", "eight",
    "nine", "ten",
];

/// A message longer than this is a sentence, not a key command.
const MAX_WORDS: usize = 16;
const MAX_KEYS: usize = 40;

fn direction(word: &str) -> Option<&'static str> {
    Some(match word {
        "up" | "upward" | "upwards" => "up",
        "down" | "downward" | "downwards" | "dawn" => "down",
        "left" | "lift" => "left",
        // What a recognizer writes for a lone "right".
        "right" | "write" | "rite" | "wright" => "right",
        _ => return None,
    })
}

/// "twice", "three times", "3 times", "x3" at `words[*i]`; advances past "times".
fn times(words: &[&str], i: &mut usize) -> Option<usize> {
    let w = words[*i];
    if w == "twice" {
        return Some(2);
    }
    if w == "thrice" {
        return Some(3);
    }
    if let Some(n) = w.strip_prefix('x').and_then(|n| n.parse().ok()) {
        return Some(n).filter(|n| (1..=MAX_KEYS).contains(n));
    }
    let n = number(w)?;
    if matches!(words.get(*i + 1), Some(&"times" | &"time")) {
        *i += 1;
        return Some(n);
    }
    None
}

fn number(w: &str) -> Option<usize> {
    const WORDS: [&str; 11] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
    WORDS.iter().position(|n| *n == w).or_else(|| w.parse().ok()).filter(|n| (1..=MAX_KEYS).contains(n))
}

/// Words said around a direction, or the recognizer's version of "arrow" ("hero", "error"), or
/// its first guess at it while the word is still coming ("ar"), so the turn can end on time.
const FILLER: &[&str] = &[
    "ar", "arr", "arro", "arrow", "arrows", "hero", "heroes", "error", "errors", "aero", "arrow's", "harrow", "key", "keys", "press", "hit", "tap", "go", "move",
    "swipe", "slide", "the", "and", "then", "please", "now", "again", "more", "once", "one", "a", "an", "uh", "um", "okay", "ok",
    "yeah", "yes", "yep",
];

#[cfg(test)]
mod tests {
    use super::spoken_arrows as keys;

    #[test]
    fn a_lone_direction_is_its_arrow_key() {
        assert_eq!(keys("down"), Some(vec!["down"]));
        assert_eq!(keys("Right."), Some(vec!["right"]));
        assert_eq!(keys("Up!"), Some(vec!["up"]));
        assert_eq!(keys("left"), Some(vec!["left"]));
    }

    #[test]
    fn what_the_recognizer_made_of_it_still_lands() {
        assert_eq!(keys("Down, Hero."), Some(vec!["down"]));
        assert_eq!(keys("Right, arrow."), Some(vec!["right"]));
        assert_eq!(keys("Write."), Some(vec!["right"]));
        assert_eq!(keys("Lift."), Some(vec!["left"]), "two voices of six");
        assert_eq!(keys("press the down arrow key"), Some(vec!["down"]));
        assert_eq!(keys("Down error"), Some(vec!["down"]));
        assert_eq!(keys("Right ar"), Some(vec!["right"]), "“arrow” still being recognized");
        assert_eq!(keys("Yeah. Down."), Some(vec!["down"]), "a breath before the word, heard as “yeah”");
        assert_eq!(keys("yes"), None);
    }

    #[test]
    fn several_directions_and_repeats() {
        assert_eq!(keys("left, left, up"), Some(vec!["left", "left", "up"]));
        assert_eq!(keys("down three times"), Some(vec!["down"; 3]));
        assert_eq!(keys("right twice then up"), Some(vec!["right", "right", "up"]));
        assert_eq!(keys("down 4 times"), Some(vec!["down"; 4]));
    }

    #[test]
    fn anything_more_is_a_message_for_the_agent() {
        assert_eq!(keys("write a note to Sam"), None);
        assert_eq!(keys("scroll down"), None);
        assert_eq!(keys("turn left at the station"), None);
        assert_eq!(keys("go"), None);
        assert_eq!(keys("three times"), None);
        assert_eq!(keys(""), None);
        assert_eq!(keys("that's right"), None);
    }

    #[test]
    fn a_lone_right_is_also_agreement() {
        use super::unmistakable_arrows as sure;
        for t in ["Right.", "right, right", "Okay, right.", "Write.", "Right now"] {
            assert!(!sure(t), "{t}");
        }
        for t in ["Right, arrow.", "right arrow", "go right", "right twice", "Down.", "left", "right then up", "right x3"] {
            assert!(sure(t), "{t}");
        }
        assert!(!sure("open Safari"));
    }

    #[test]
    fn a_lone_right_is_a_move_while_arrows_are_in_play() {
        use super::arrows_meant;
        assert!(!arrows_meant("Right.", false), "out of the blue: agreement");
        assert!(arrows_meant("Right.", true), "mid-game: the arrow");
        assert!(arrows_meant("down", false));
        assert!(!arrows_meant("open Mail", true));
    }
}
