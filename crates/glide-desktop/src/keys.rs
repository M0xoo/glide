//! Key chords: `cmd+shift+t` → macOS virtual key code + modifier flags. Pure, so tested
//! anywhere; only the codes are macOS-specific.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub cmd: bool,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub func: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub key: u16,
    pub mods: Modifiers,
}

pub fn parse(combo: &str) -> Result<Chord, String> {
    let mut mods = Modifiers::default();
    let parts: Vec<String> = combo.split('+').map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()).collect();
    let Some((key, modifiers)) = parts.split_last() else {
        return Err("empty key combo".into());
    };
    for m in modifiers {
        match m.as_str() {
            "cmd" | "command" | "meta" | "super" | "⌘" => mods.cmd = true,
            "shift" | "⇧" => mods.shift = true,
            "alt" | "option" | "opt" | "⌥" => mods.alt = true,
            "ctrl" | "control" | "⌃" => mods.ctrl = true,
            "fn" => mods.func = true,
            other => return Err(format!("unknown modifier “{other}”")),
        }
    }
    let key = code(key).ok_or_else(|| format!("unknown key “{key}”"))?;
    Ok(Chord { key, mods })
}

fn code(k: &str) -> Option<u16> {
    let named = match k {
        "return" | "enter" | "⏎" => 36,
        "tab" => 48,
        "space" | " " => 49,
        "delete" | "backspace" => 51,
        "escape" | "esc" => 53,
        "forwarddelete" | "del" => 117,
        "home" => 115,
        "end" => 119,
        "pageup" => 116,
        "pagedown" => 121,
        "left" | "arrowleft" => 123,
        "right" | "arrowright" => 124,
        "down" | "arrowdown" => 125,
        "up" | "arrowup" => 126,
        "f1" => 122, "f2" => 120, "f3" => 99, "f4" => 118, "f5" => 96, "f6" => 97,
        "f7" => 98, "f8" => 100, "f9" => 101, "f10" => 109, "f11" => 103, "f12" => 111,
        "-" | "minus" => 27,
        "=" | "equal" | "plus" => 24,
        "[" => 33, "]" => 30, ";" => 41, "'" => 39, "," | "comma" => 43, "." | "period" => 47,
        "/" | "slash" => 44, "\\" => 42, "`" => 50,
        _ => return single(k),
    };
    Some(named)
}

/// ANSI layout codes for letters and digits.
fn single(k: &str) -> Option<u16> {
    let mut chars = k.chars();
    let (c, None) = (chars.next()?, chars.next()) else { return None };
    const LETTERS: [u16; 26] = [0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6];
    const DIGITS: [u16; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
    match c {
        'a'..='z' => Some(LETTERS[(c as u8 - b'a') as usize]),
        '0'..='9' => Some(DIGITS[(c as u8 - b'0') as usize]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords() {
        let c = parse("Cmd+Shift+T").unwrap();
        assert_eq!(c.key, 17);
        assert!(c.mods.cmd && c.mods.shift && !c.mods.alt);
        assert_eq!(parse("return").unwrap(), Chord { key: 36, mods: Modifiers::default() });
        assert_eq!(parse("cmd+l").unwrap().key, 37);
        assert_eq!(parse("ctrl+0").unwrap().key, 29);
    }

    #[test]
    fn rejects_unknown_parts() {
        assert!(parse("hyper+a").is_err());
        assert!(parse("cmd+banana").is_err());
        assert!(parse("").is_err());
    }
}
