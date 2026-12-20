//! Where text was read on screen: a `then` action can click “Skip Ad” where it showed, since
//! the element ids of an observation made minutes before mean nothing by then.

/// A line read in a frame, with its box in screen points.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub line: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The window's frame in screen points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A frame's lines placed on screen: boxes are fractions of the window.
pub fn spots(window: Frame, lines: &[String], boxes: &[[f64; 4]]) -> Vec<Spot> {
    lines
        .iter()
        .zip(boxes)
        .map(|(line, b)| Spot { line: line.clone(), x: window.x + b[0] * window.w, y: window.y + b[1] * window.h, w: b[2] * window.w, h: b[3] * window.h })
        .collect()
}

/// The middle of `text` where it was read: in the first line that has it (whole words, case
/// and punctuation aside), at its share of the line's width. The line as a whole when the
/// words are only there once normalized.
pub fn locate(spots: &[Spot], text: &str) -> Option<(f64, f64)> {
    let want = crate::until::normalize(text);
    if want.is_empty() {
        return None;
    }
    let spot = spots.iter().find(|s| format!(" {} ", crate::until::normalize(&s.line)).contains(&format!(" {want} ")))?;
    let y = spot.y + spot.h / 2.0;
    let line: Vec<char> = spot.line.chars().collect();
    let needle: Vec<char> = text.trim().chars().collect();
    let x = match find_ignoring_case(&line, &needle) {
        Some(start) => spot.x + spot.w * (start as f64 + needle.len() as f64 / 2.0) / line.len().max(1) as f64,
        None => spot.x + spot.w / 2.0,
    };
    Some((x, y))
}

/// Where `needle` starts in `hay`, in characters, case aside: where it stands as words of its
/// own (“Skip”, not inside “Skipping”) if it does anywhere. Character by character: a
/// lowercased line can be longer than the line (“İ”), so its positions aren't the line's.
fn find_ignoring_case(hay: &[char], needle: &[char]) -> Option<usize> {
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    let word = |i: Option<usize>| i.and_then(|i| hay.get(i)).is_some_and(|c| c.is_alphanumeric());
    let mut found = (0..=hay.len() - needle.len()).filter(|&i| needle.iter().enumerate().all(|(j, c)| same(hay[i + j], *c)));
    let first = found.next()?;
    let alone = |i: usize| !word(i.checked_sub(1)) && !word(Some(i + needle.len()));
    Some(std::iter::once(first).chain(found).find(|&i| alone(i)).unwrap_or(first))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window() -> Frame {
        Frame { x: 100.0, y: 50.0, w: 1000.0, h: 500.0 }
    }

    #[test]
    fn boxes_are_placed_in_the_window() {
        let s = spots(window(), &["Skip Ad".into()], &[[0.8, 0.9, 0.1, 0.04]]);
        assert_eq!(s[0], Spot { line: "Skip Ad".into(), x: 900.0, y: 500.0, w: 100.0, h: 20.0 });
    }

    #[test]
    fn text_is_found_inside_its_line() {
        let s = spots(window(), &["Video will play after ad".into(), "Skip Ad".into()], &[[0.0, 0.1, 0.4, 0.04], [0.8, 0.9, 0.1, 0.04]]);
        assert_eq!(locate(&s, "skip ad"), Some((950.0, 510.0)), "the whole line: its middle");
        let (x, _) = locate(&s, "Skip").unwrap();
        assert!((x - (900.0 + 100.0 * 2.0 / 7.0)).abs() < 0.01, "the first word's middle: {x}");
        assert_eq!(locate(&s, "Cancel"), None);
        assert_eq!(locate(&s, "  "), None);
    }

    #[test]
    fn text_whose_lowercase_is_longer_is_found_without_a_crash() {
        // "İ" is 2 bytes and lowercases to 3: a byte index from the lowercased line isn't one
        // into the line.
        let s = spots(window(), &["İptal Çık".into()], &[[0.0, 0.0, 0.9, 0.1]]);
        let (x, _) = locate(&s, "Çık").expect("found");
        assert!((x - (100.0 + 900.0 * 7.5 / 9.0)).abs() < 0.01, "the last word's middle: {x}");
    }

    #[test]
    fn punctuation_read_differently_still_finds_the_line() {
        let s = spots(window(), &["Score: 2–1 (final)".into()], &[[0.0, 0.0, 0.5, 0.1]]);
        assert_eq!(locate(&s, "final"), Some((100.0 + 500.0 * 14.5 / 18.0, 75.0)), "“final” starts at the 13th character");
        assert_eq!(locate(&s, "2-1 final"), Some((350.0, 75.0)), "only matches normalized: the line's middle");
    }

    #[test]
    fn a_word_is_aimed_at_where_it_stands_alone_not_inside_another() {
        // “Skip” is a whole word only at the end; the first “skip” is inside “Skipping”.
        let s = spots(window(), &["Skipping ads? Skip".into()], &[[0.0, 0.0, 0.9, 0.04]]);
        let (x, _) = locate(&s, "Skip").unwrap();
        let end = 100.0 + 900.0 * (14.0 + 2.0) / 18.0;
        assert!((x - end).abs() < 0.01, "aimed at {x}, inside “Skipping”, not at the button word ({end})");
    }
}
