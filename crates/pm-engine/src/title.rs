//! The name of a new chat: its first user message, cut to one short line. No model is asked for it.

use pm_remote_proto::names::clean_name;
use pm_types::*;

use crate::Engine;

/// Longest title made from a message (characters), without the number that tells equal ones apart.
const MAX_TITLE_CHARS: usize = 60;
/// Only the start of a long message is read.
const MAX_READ_CHARS: usize = 4000;

/// A chat nobody has named yet. Only what [`Engine::create_session`] writes counts: a chat the user called "Untitled"
/// keeps that name.
fn is_placeholder(title: &str) -> bool {
    matches!(title.trim(), "" | "New chat")
}

impl Engine {
    /// Name a chat that has no name yet after its first user message with words in it. A name the user gave is kept:
    /// the check and the write are one step.
    pub(crate) async fn title_from_first_message(&self, session_id: &str) {
        match self.load_session(session_id).await {
            Ok(s) if matches!(s.kind, SessionKind::Chat | SessionKind::SubChat) && is_placeholder(&s.title) => {}
            _ => return,
        }
        let Ok(msgs) = self.deps.store.list_messages(session_id).await else { return };
        let Some(base) = msgs.iter().filter(|m| m.role == Role::User).find_map(|m| title_of(&m.text())) else { return };
        let named = {
            // two chats that start with the same words at the same moment must not get the same number
            let _rows = self.lock_session_rows().await;
            let Ok(all) = self.deps.store.list_sessions(None, true).await else { return };
            let Ok(mut s) = self.load_session(session_id).await else { return };
            if !is_placeholder(&s.title) {
                return;
            }
            s.title = distinct(&base, all.iter().filter(|o| o.id != s.id).map(|o| o.title.as_str()));
            if let Err(e) = self.deps.store.upsert_session(&s).await {
                tracing::warn!("could not name the chat: {e}");
                return;
            }
            s
        };
        self.emit(AgentEvent::SessionUpdated { session: named });
    }
}

/// `base`, or "base (2)", "base (3)" when another chat has that name (upper and lower case count as equal).
fn distinct<'a>(base: &str, others: impl Iterator<Item = &'a str>) -> String {
    let taken: std::collections::HashSet<String> = others.map(|t| t.trim().to_lowercase()).collect();
    let free = |t: &String| !is_placeholder(t) && !taken.contains(&t.to_lowercase());
    std::iter::once(base.to_string())
        .chain((2u32..).map(|n| format!("{base} ({n})")))
        .find(free)
        .unwrap_or_else(|| base.to_string())
}

/// One line of at most [`MAX_TITLE_CHARS`] characters, cut between words, without anything that looks like a secret and
/// without hidden characters (the shared name rule). `None` when no words are left.
fn title_of(text: &str) -> Option<String> {
    let start: String = text.chars().take(MAX_READ_CHARS).map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
    // hidden characters go first: one inside a key must not keep the key from being seen
    let line = clean_name(&start, MAX_READ_CHARS)?;
    // a key block has no single word that gives it away
    let line = line.split("-----BEGIN").next().unwrap_or_default();
    let words = without_secrets(line);
    // the marks of a heading, a list, a quote or a code block are no words
    let words: Vec<&str> = words.iter().map(String::as_str).skip_while(|w| w.chars().all(|c| "#>*-`~".contains(c))).collect();
    if !words.iter().any(|w| w.chars().any(|c| c.is_alphanumeric() || !c.is_ascii())) {
        return None;
    }
    clean_name(&cut(&words.join(" ")), MAX_TITLE_CHARS)
}

fn cut(line: &str) -> String {
    if line.chars().count() <= MAX_TITLE_CHARS {
        return line.to_string();
    }
    // one character is kept for the dots; the character after the cut tells whether a word ends there
    let head: String = line.chars().take(MAX_TITLE_CHARS).collect();
    let kept = match head.rfind(' ') {
        Some(i) => head[..i].to_string(),
        // one very long word
        None => head.chars().take(MAX_TITLE_CHARS - 1).collect(),
    };
    format!("{}…", kept.trim_end_matches([' ', ',', ';', ':', '.', '-']))
}

// ------------------------------------------------------------------------------------------------ secrets

/// Starts of API keys and tokens (lower case).
const KEY_PREFIXES: &[&str] = &[
    "sk-", "sk_", "pk-", "pk_", "rk_", "gsk_", "xai-", "hf_", "nvapi-", "r8_", "csk-", "pplx-", "fw_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_",
    "github_pat_", "glpat-", "xoxb-", "xoxp-", "xoxa-", "xoxs-", "xapp-", "aiza", "akia", "asia", "eyj",
];

/// The words of a line without the ones that look like a secret. Rather one harmless word too few than a key in the
/// chat list.
fn without_secrets(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    // words left that may be the value of a secret named just before, and whether a ':' or '=' announced it
    let (mut near, mut announced) = (0u8, false);
    for word in line.split_whitespace() {
        let sign_only = matches!(word, ":" | "=" | "=>" | ":=" | "==");
        if near > 0 && sign_only {
            announced = true;
            out.push(word.to_string());
            continue;
        }
        if near > 0 && (announced || value_like(word)) {
            // "Authorization: Bearer <value>": the value is still to come
            if !is_secret_name(word) {
                (near, announced) = (0, false);
            }
            continue;
        }
        near = near.saturating_sub(1);
        if let Some((name, value)) = word.split_once(['=', ':']).filter(|(n, _)| is_secret_name(n)) {
            if !value.trim_matches(|c: char| !c.is_alphanumeric()).is_empty() {
                continue;
            }
            out.push(name.to_string());
            (near, announced) = (2, true);
            continue;
        }
        if is_secret_name(word) {
            (near, announced) = (2, false);
        }
        match word.split_once("://") {
            Some((_, rest)) => out.extend(public_link(word, rest)),
            None if looks_secret(word) => {}
            None => out.push(word.to_string()),
        }
    }
    out
}

/// A link without its parameters. `None` when a user name, a password or a key is in it.
fn public_link(link: &str, rest: &str) -> Option<String> {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let plain = link.split(['?', '#']).next().unwrap_or_default();
    (!authority.contains('@') && !plain.split('/').any(looks_secret)).then(|| plain.to_string())
}

/// Words that name a secret, in English and Turkish ("password", "api_key", "şifrem").
fn is_secret_name(word: &str) -> bool {
    let w = word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    ["password", "passwd", "passphrase", "secret", "parola", "şifre", "sifre", "apikey", "api_key", "api-key", "credential", "authorization"].iter().any(|n| w.contains(n))
        || ["token", "tokens", "tokenı", "tokenim", "_key", "-key", "_pat", "_pwd"].iter().any(|n| w.ends_with(n))
        || ["key", "keys", "pwd", "pat", "bearer", "pin", "anahtar", "anahtarı", "anahtarım"].contains(&w.as_str())
}

/// Whether a word can be a password: letters mixed with digits or signs, or a run of digits.
fn value_like(word: &str) -> bool {
    let w = word.trim_matches(['"', '\'', '`', '(', ')', ',', '.', ';', '?']);
    let digits = w.chars().filter(char::is_ascii_digit).count();
    let letters = w.chars().any(char::is_alphabetic);
    let signs = w.chars().any(|c| "!@#$%^&*_+=~|\\".contains(c));
    (letters && (digits > 0 || signs)) || digits >= 4
}

fn looks_secret(word: &str) -> bool {
    let w = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let lower = w.to_ascii_lowercase();
    // anywhere in the word: `key=<key>`, `"<key>"`, `(<key>)`
    let prefixed = lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).any(|part| {
        KEY_PREFIXES.iter().any(|p| part.strip_prefix(p).is_some_and(|rest| rest.len() >= 16 || (rest.len() >= 6 && rest.chars().any(|c| c.is_ascii_digit()))))
    });
    let runs = || w.split(|c: char| !c.is_ascii_alphanumeric()).filter(|r| !r.is_empty());
    let mixed = |r: &str| r.bytes().any(|b| b.is_ascii_digit()) && r.bytes().any(|b| b.is_ascii_alphabetic());
    let random = runs().any(|r| {
        let digits_only = r.bytes().all(|b| b.is_ascii_digit());
        (r.len() >= 16 && mixed(r)) || (r.len() >= 13 && digits_only) || r.len() >= 32
    });
    // a key in groups ("ab12-cd34-..."), but not a path with numbered folders
    let grouped = w.len() >= 19 && !w.contains('/') && runs().filter(|r| r.len() >= 4 && mixed(r)).count() >= 2;
    prefixed || random || grouped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> String {
        title_of(s).unwrap_or_default()
    }

    #[test]
    fn a_title_is_one_short_line_cut_between_words() {
        assert_eq!(t("  Plan a trip\n to  Izmir\t"), "Plan a trip to Izmir");
        assert_eq!(t("## Notes\n- one"), "Notes - one");
        assert_eq!(t("Türkçe bir başlık: çok güzel 👨\u{200D}👩\u{200D}👧"), "Türkçe bir başlık: çok güzel 👨\u{200D}👩\u{200D}👧");
        let long = t("Please explain how the borrow checker of Rust decides when a reference is still alive");
        assert_eq!(long, "Please explain how the borrow checker of Rust decides when…");
        assert_eq!(t(&"ğ".repeat(500)).chars().count(), MAX_TITLE_CHARS);
        // a message that just fits is not cut
        let fits = format!("{}final", "word ".repeat(11));
        assert_eq!(fits.len(), MAX_TITLE_CHARS);
        assert_eq!(t(&fits), fits);
        assert_eq!(t(&format!("{fits}s")), format!("{}…", ["word"; 11].join(" ")));
    }

    #[test]
    fn the_name_rule_holds() {
        assert_eq!(t("\u{202E}gnp.exe\u{202C} a\u{200B}b\0c"), "gnp.exe abc");
        assert_eq!(title_of("\u{200B}\u{2060}"), None);
        assert_eq!(title_of(""), None);
        assert_eq!(title_of("```"), None);
        assert_eq!(t("👍"), "👍");
    }

    #[test]
    fn nothing_that_looks_like_a_secret_is_in_a_title() {
        // built from pieces: no text here may look like a real key
        let body = ["Ab3dEf6h", "Ij9kLm2n", "Op5qRs8t"].concat();
        let keys = [
            format!("{}{}", "sk-", body),
            format!("{}{}", "ghp_", body),
            format!("{}{}", "AKIA", "QWERTY12ZXCV34AB"),
            format!("{}.{}.{}", ["ey", "J"].concat(), body, body),
            body.clone(),
            format!("{}\u{200B}{}", "sk-", body),
            "ab12-cd34-ef56-gh78-ij90".to_string(),
            "4".repeat(16),
        ];
        for k in &keys {
            for (msg, want) in [
                (format!("use {k} please"), "use please"),
                (format!("use \"{k}\", please"), "use please"),
                (format!("use KEY={k} please"), "use please"),
                (format!("use https://example.com/{k} please"), "use please"),
                (format!("use https://example.com/a?x={k} please"), "use https://example.com/a please"),
            ] {
                assert_eq!(t(&msg), want, "{msg:?}");
            }
            assert_eq!(title_of(k), None, "{k:?}");
        }
        for (msg, want) in [
            ("my password is hunter2 ok", "my password is ok"),
            ("password: swordfish help", "password help"),
            ("PASSWORD=swordfish run it", "run it"),
            ("password = swordfish help", "password = help"),
            ("şifrem kedi123 olsun", "şifrem olsun"),
            ("Authorization: Bearer swordfish fails", "Authorization fails"),
            ("open ftp://me:pw@example.com now", "open now"),
        ] {
            assert_eq!(t(msg), want);
        }
        assert_eq!(t(&format!("fix {}{} abc", "-----BEGIN", " PRIVATE KEY-----")), "fix");
    }

    #[test]
    fn ordinary_words_stay() {
        for s in [
            "Compare claude-sonnet-4-5-20250929 with gpt-4o",
            "Why is my password wrong?",
            "What is a token and how many are used",
            "Fix crates/pm-engine/src/agentloop2.rs line 1080",
            "Read https://example.com/docs/page",
            "Is 2026-12-23 a holiday?",
        ] {
            assert_eq!(t(s), s);
        }
    }

    #[test]
    fn equal_titles_get_a_number() {
        assert_eq!(distinct("Hi", ["Hello"].into_iter()), "Hi");
        assert_eq!(distinct("Hi", ["hi", "Hi (2)"].into_iter()), "Hi (3)");
        // it would count as a chat without a name
        assert_eq!(distinct("New chat", std::iter::empty()), "New chat (2)");
    }
}
