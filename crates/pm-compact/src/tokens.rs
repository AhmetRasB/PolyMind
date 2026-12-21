//! Cheap, deterministic token estimator (no tokenizer dependency).
//!
//! It models BPE behaviour closely enough for before/after comparisons (+-15% against `o200k`
//! on English text, code, logs and JSON; a little less accurate for CJK). It is an *estimate*:
//! the UI labels the numbers as approximate.

/// Estimate how many tokens `s` costs.
pub fn estimate_tokens(s: &str) -> u64 {
    #[derive(PartialEq, Clone, Copy)]
    enum Run {
        None,
        Word,
        Digit,
        Space,
        Punct,
    }
    let mut total: u64 = 0;
    let mut run = Run::None;
    let mut n: u64 = 0; // length of the current run
    let mut had_nl = false;

    fn flush(run: Run, n: u64, had_nl: bool) -> u64 {
        match run {
            Run::None => 0,
            Run::Word => n.div_ceil(4),
            Run::Digit => n.div_ceil(3),
            // spaces glue to the next word in BPE; only newlines and wide indentation cost
            Run::Space => {
                // newline = 1; indentation after it merges into at most one more token
                let nl = had_nl as u64;
                nl + if had_nl && n >= 3 { 1 } else { 0 } + if !had_nl && n >= 4 { 1 } else { 0 } + n / 16
            }
            Run::Punct => n.div_ceil(2).max(1),
        }
    }

    for c in s.chars() {
        let cjk = (c as u32) >= 0x2E80 && c.is_alphabetic();
        if cjk {
            // CJK and friends: roughly one token per character
            total += flush(run, n, had_nl);
            run = Run::None;
            n = 0;
            had_nl = false;
            total += 1;
            continue;
        }
        let next = if c.is_alphabetic() || c == '_' {
            Run::Word
        } else if c.is_ascii_digit() {
            Run::Digit
        } else if c.is_whitespace() {
            Run::Space
        } else {
            Run::Punct
        };
        if next == run {
            n += 1;
            if c == '\n' {
                had_nl = true;
            }
        } else {
            total += flush(run, n, had_nl);
            run = next;
            n = 1;
            had_nl = c == '\n';
        }
    }
    total += flush(run, n, had_nl);
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_simple() {
        assert_eq!(estimate_tokens(""), 0);
        let t = estimate_tokens("Hello, world!");
        assert!((3..=6).contains(&t), "{t}");
    }

    #[test]
    fn monotonic_in_length() {
        let a = estimate_tokens(&"word ".repeat(100));
        let b = estimate_tokens(&"word ".repeat(200));
        assert!(b > a);
    }
}
