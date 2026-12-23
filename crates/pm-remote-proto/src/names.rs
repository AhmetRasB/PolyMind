//! The one rule for names people give to devices (phones, computers, screens), shared by the desktop service, the relay
//! and the UI server. Not part of the wire format. The UI has the same rule in `apps/ui/ui/src/lib/name-rule.ts`.
//!
//! Every Unicode letter and emoji is fine. Refused is what cannot be seen but changes how a name reads or makes two
//! names look the same: control characters, line separators, bidi marks, invisible spaces and fillers.

/// Most characters (not bytes) in the name of a phone or a computer.
pub const DEVICE_NAME_MAX: usize = 64;

/// Never allowed, wherever they stand.
fn always_refused(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}'
            | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{2800}' | '\u{3164}'
            | '\u{FE00}'..='\u{FE0D}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}')
}

/// Symbols that are drawn as emoji, alone or as a part of a joined one.
fn is_emoji(c: char) -> bool {
    matches!(c,
        '\u{00A9}' | '\u{00AE}' | '\u{203C}' | '\u{2049}' | '\u{2122}' | '\u{2139}' | '\u{2190}'..='\u{21FF}' | '\u{2300}'..='\u{23FF}'
        | '\u{24C2}' | '\u{25A0}'..='\u{27BF}' | '\u{2934}' | '\u{2935}' | '\u{2B00}'..='\u{2BFF}' | '\u{3030}' | '\u{303D}' | '\u{3297}' | '\u{3299}'
        | '\u{1F000}'..='\u{1FAFF}')
}

/// Scripts in which the non-joiner changes how the letters around it are written (Arabic to Sinhala).
fn uses_non_joiner(c: char) -> bool {
    matches!(c, '\u{0620}'..='\u{0DFF}')
}

/// Whether the character at `i` may stand there. The joiner is allowed only inside an emoji, the emoji/text variation
/// marks only after a symbol (or a keycap digit), the non-joiner only between letters that use it.
fn allowed_at(s: &[char], i: usize) -> bool {
    let c = s[i];
    let prev = i.checked_sub(1).map(|p| s[p]);
    let next = s.get(i + 1).copied();
    match c {
        '\u{200D}' => prev.is_some_and(|p| is_emoji(p) || p == '\u{FE0F}') && next.is_some_and(is_emoji),
        '\u{FE0E}' | '\u{FE0F}' => prev.is_some_and(|p| is_emoji(p) || (matches!(p, '0'..='9' | '#' | '*') && next == Some('\u{20E3}'))),
        '\u{200C}' => prev.is_some_and(uses_non_joiner) && next.is_some_and(uses_non_joiner),
        c => !always_refused(c),
    }
}

/// The trimmed name when it has 1 to `max` characters and none that is refused.
pub fn valid_name(raw: &str, max: usize) -> Option<String> {
    let name = raw.trim();
    let chars: Vec<char> = name.chars().collect();
    let ok = !chars.is_empty() && chars.len() <= max && (0..chars.len()).all(|i| allowed_at(&chars, i));
    ok.then(|| name.to_string())
}

/// A name that came from somewhere else (a phone, the host name): refused characters are dropped and it is cut to `max`.
/// `None` when nothing is left. The result always passes [`valid_name`].
pub fn clean_name(raw: &str, max: usize) -> Option<String> {
    let mut chars: Vec<char> = raw.trim().chars().collect();
    // Dropping or cutting can leave a joiner without its neighbour, so repeat until nothing more goes.
    loop {
        let kept: Vec<char> = (0..chars.len()).filter(|&i| allowed_at(&chars, i)).map(|i| chars[i]).collect();
        let kept: Vec<char> = kept.iter().collect::<String>().trim().chars().take(max).collect();
        if kept == chars {
            break;
        }
        chars = kept;
    }
    (!chars.is_empty()).then(|| chars.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_emoji_of_any_language_are_names() {
        for ok in ["kişisel", "Ayşe'nin telefonu", "Çalışma masası", "电话", "👩\u{200D}💻 laptop", "🧔🏽\u{200D}♂\u{FE0F}", "❤\u{FE0F}\u{200D}🔥", "1\u{FE0F}\u{20E3} iPhone", "گوشی\u{200C}من", "🇹🇷 iPhone"] {
            assert_eq!(valid_name(ok, 64).as_deref(), Some(ok), "{ok:?}");
            assert_eq!(clean_name(ok, 64).as_deref(), Some(ok), "{ok:?}");
        }
        assert_eq!(valid_name("  Kitchen tablet ", 64).as_deref(), Some("Kitchen tablet"));
        assert_eq!(valid_name(&"ş".repeat(64), 64), Some("ş".repeat(64)), "64 letters, not 64 bytes");
        assert_eq!(valid_name(&"ş".repeat(65), 64), None);
    }

    #[test]
    fn what_cannot_be_seen_is_refused_alone_and_inside_a_name() {
        for c in [
            '\u{7}', '\n', '\u{85}', '\u{AD}', '\u{34F}', '\u{61C}', '\u{115F}', '\u{200B}', '\u{200C}', '\u{200D}', '\u{200E}', '\u{2028}', '\u{2029}', '\u{202E}', '\u{2060}', '\u{2063}', '\u{2067}', '\u{2800}', '\u{3164}',
            '\u{FE0F}', '\u{FEFF}', '\u{FFA0}', '\u{E0041}', '\u{E0100}',
        ] {
            assert_eq!(valid_name(&c.to_string(), 64), None, "{c:?} alone");
            assert_eq!(valid_name(&format!("iPhone{c}15"), 64), None, "{c:?} inside");
            assert_eq!(clean_name(&format!("iPhone{c}15"), 64).as_deref(), Some("iPhone15"), "{c:?}");
        }
        assert_eq!(valid_name("   ", 64), None);
    }

    #[test]
    fn a_cleaned_name_always_passes_the_rule() {
        assert_eq!(clean_name("\u{202E}Pix\u{200B}el", 64).as_deref(), Some("Pixel"));
        assert_eq!(clean_name("\u{2060}\u{3164}", 64), None);
        // cut in the middle of a joined emoji, and a joiner whose neighbour was dropped
        for (raw, max) in [("👩\u{200D}💻", 2), ("👩\u{200D}\u{200D}💻", 64), ("👩\u{200B}\u{200D}\u{200B}", 64), ("ab \u{2060}", 64)] {
            let n = clean_name(raw, max).unwrap();
            assert_eq!(valid_name(&n, max).as_deref(), Some(n.as_str()), "{raw:?}");
        }
    }
}
