//! Text cut where a new character starts on screen, never inside one.

/// `text` in pieces of about `size` characters, cut only where a new character starts on
/// screen: never inside an emoji sequence (👩‍💻, 🇵🇹, 👍🏽) or between a letter and its accent.
pub fn pieces(text: &str, size: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let (mut prev, mut flags_in_a_row, mut len) = (None, 0, 0);
    for c in text.chars() {
        flags_in_a_row = if is_flag_half(c) { flags_in_a_row + 1 } else { 0 };
        // The second half of a flag joins the first.
        let joins = joins_previous(c) || prev == Some('\u{200D}') || (flags_in_a_row > 0 && flags_in_a_row % 2 == 0);
        match out.last_mut() {
            Some(last) if joins || len < size => {
                last.push(c);
                len += 1;
            }
            _ => {
                out.push(c.to_string());
                len = 1;
            }
        }
        prev = Some(c);
    }
    out
}

/// Marks that belong to the character before them: joiners, accents, emoji variation and
/// skin-tone modifiers, keycaps, tag characters.
pub fn joins_previous(c: char) -> bool {
    matches!(c as u32,
        0x200D | 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F | 0xE0100..=0xE01EF)
}

/// Regional indicators: two in a row make one flag.
fn is_flag_half(c: char) -> bool {
    matches!(c as u32, 0x1F1E6..=0x1F1FF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_pieces_keep_each_character_whole() {
        let text = "Coder 👩‍💻 from 🇵🇹 says 👍🏽 to café";
        let got = pieces(text, 3);
        assert_eq!(got.concat(), text);
        for p in &got {
            let first = p.chars().next().unwrap();
            assert!(!joins_previous(first), "a piece starts with a joining mark: {got:?}");
        }
        assert!(got.iter().any(|p| p.contains("👩\u{200D}💻")), "{got:?}");
        assert!(got.iter().any(|p| p.contains("🇵🇹")), "{got:?}");
        assert!(got.iter().any(|p| p.contains("👍🏽")), "{got:?}");
        assert_eq!(pieces("abcdefghij", 4), ["abcd", "efgh", "ij"]);
    }

    #[test]
    fn one_character_per_key_event() {
        assert_eq!(pieces("4827*39=", 1), ["4", "8", "2", "7", "*", "3", "9", "="]);
        assert_eq!(pieces("a👩\u{200D}💻🇵🇹e\u{301}", 1), ["a", "👩\u{200D}💻", "🇵🇹", "e\u{301}"]);
    }
}
