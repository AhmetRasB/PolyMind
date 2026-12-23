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
    let start: String = text.chars().take(MAX_READ_CHARS).collect();
    let mut found = Words::default();
    for line in start.replace("\r\n", "\n").split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']) {
        if line.trim().is_empty() {
            found.hold = false;
            continue;
        }
        let line: String = line.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
        // hidden characters go first: one inside a key must not keep the key from being seen
        let Some(line) = clean_name(&line, MAX_READ_CHARS) else { continue };
        // a key block has no single word that gives it away
        let (line, key_block) = line.split_once("-----BEGIN").map_or((line.as_str(), false), |(before, _)| (before, true));
        found.read_line(line);
        if key_block {
            break;
        }
    }
    let words = found.finish();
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

/// The words of a message without its secrets. Where the value of a named secret ends cannot be known ("my password is
/// correct horse"), so the rest of the sentence goes with it. Rather a short title than a password in the chat list.
#[derive(Default)]
struct Words {
    /// The words kept, and whether the word is the name of a secret.
    kept: Vec<(String, bool)>,
    /// A secret was named: words that can be a password are dropped from the whole title.
    named: bool,
    /// The value of a secret named at the end of a line is on the next lines, up to an empty one.
    hold: bool,
}

/// What a word says about a secret.
enum Found {
    Nothing,
    /// The name of a secret, but nothing in the sentence can be its value.
    Name,
    /// This word is a secret.
    Word,
    /// The rest of the sentence goes. `name` is what is shown of this word; `hold`: the value is on the next line.
    Rest { name: Option<String>, hold: bool },
}

impl Words {
    fn read_line(&mut self, line: &str) {
        if self.hold {
            return;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let mut sentence = self.kept.len();
        let mut i = 0;
        while i < words.len() {
            let word = words[i];
            let found = secret_at(&words, i);
            let numbers = if matches!(found, Found::Rest { .. }) { 0 } else { account_number(&words[i..]) };
            if numbers > 0 {
                i += numbers;
                continue;
            }
            if matches!(found, Found::Name | Found::Rest { .. }) {
                self.named = true;
                if value_came_first(&self.kept[sentence..]) {
                    self.kept.truncate(sentence);
                }
            }
            i += 1;
            match found {
                Found::Word => {}
                Found::Rest { name, hold } => {
                    self.kept.extend(name.map(|n| (n, true)));
                    let (end, open) = sentence_end(&words, i - 1);
                    self.hold = hold || open;
                    i = end;
                    sentence = self.kept.len();
                    continue;
                }
                Found::Name => {
                    self.kept.push((word.to_string(), true));
                    // a label on a line of its own, its value below it
                    self.hold = i == words.len() && i <= 3 && !ends_sentence(word);
                }
                Found::Nothing => match word.split_once("://") {
                    Some((_, rest)) => self.kept.extend(public_link(word, rest).map(|l| (l, false))),
                    None if looks_secret(word) => {}
                    None => self.kept.push((word.to_string(), false)),
                },
            }
            if ends_sentence(word) {
                sentence = self.kept.len();
            }
        }
    }

    fn finish(self) -> Vec<String> {
        let named = self.named;
        self.kept.into_iter().filter(|(w, name)| *name || !named || !value_like(w)).map(|(w, _)| w).collect()
    }
}

/// Whether the word is the last of a sentence.
fn ends_sentence(word: &str) -> bool {
    let w = word.trim_end_matches(['"', '\'', '`', ')', ']', '”', '’', '»']);
    w.chars().count() > 1 && w.ends_with(['.', '!', '?', ';', '…'])
}

/// The index after the sentence the word at `from` is in, and whether a quoted text goes on after the line. A quoted text
/// is one piece, whatever is in it.
fn sentence_end(words: &[&str], from: usize) -> (usize, bool) {
    let mut open: Option<char> = None;
    for (i, word) in words.iter().enumerate().skip(from) {
        let rest = match open {
            Some(_) => *word,
            None => {
                // the quote stands at the start of the word, or after the sign (`password:"a b"`)
                let value = word.trim_start_matches(|c: char| !matches!(c, ':' | '=' | '：' | '＝') && !is_quote(c));
                let value = value.trim_start_matches([':', '=', '：', '＝', '(', '[', '{']);
                let at_start = value.len() == word.len() || word[..word.len() - value.len()].ends_with([':', '=', '：', '＝', '(', '[', '{']);
                match value.chars().next().filter(|c| at_start && is_quote(*c)) {
                    Some(q) => {
                        open = Some(match q {
                            '“' => '”',
                            '‘' => '’',
                            '«' => '»',
                            q => q,
                        });
                        &value[q.len_utf8()..]
                    }
                    None => value,
                }
            }
        };
        if open.is_some_and(|q| rest.contains(q)) {
            open = None;
        }
        if open.is_none() && ends_sentence(word) {
            return (i + 1, false);
        }
    }
    (words.len(), open.is_some())
}

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '\'' | '`' | '“' | '‘' | '«')
}

/// "swordfish is my password", "use swordfish as the password": the words of the sentence before the name hold the
/// value. Not a question ("what is my password") and not "this is my password".
fn value_came_first(before: &[(String, bool)]) -> bool {
    const NO_VALUE: &[&str] = &["what", "whats", "why", "where", "how", "when", "which", "who", "this", "that", "it", "here", "there", "if", "is"];
    let words: Vec<String> = before.iter().map(|(w, _)| fold(w).chars().filter(|c| c.is_alphanumeric()).collect()).collect();
    let mut last = words.iter().rev().map(String::as_str).filter(|w| !matches!(*w, "my" | "the" | "a" | "our" | "your" | "wifi" | "api"));
    matches!(last.next(), Some("is" | "was" | "as")) && words.first().is_some_and(|w| !NO_VALUE.contains(&w.as_str()))
}

/// Lower case for comparing with the names below: all four Turkish i are one letter (`to_lowercase` makes "İ" two
/// characters and "I" never "ı"), marks on letters are dropped however they were typed, wide letters are plain ones.
fn fold(word: &str) -> String {
    word.chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            c => c,
        })
        .flat_map(char::to_lowercase)
        .filter(|c| !matches!(c, '\u{300}'..='\u{36F}'))
        .map(|c| match c {
            'ı' | 'î' => 'i',
            'ş' => 's',
            'ç' => 'c',
            'ğ' => 'g',
            'ö' => 'o',
            'ü' | 'û' => 'u',
            'â' => 'a',
            c => c,
        })
        .collect()
}

/// How sure it is that a word names a secret.
#[derive(Clone, Copy, PartialEq)]
enum Name {
    No,
    /// Only in `name=value` ("session").
    Assigned,
    /// An everyday word too ("key", "token", "pass"): only with a sign or a value close behind it.
    Maybe,
    Sure,
}

fn secret_name(word: &str, before: Option<&str>) -> Name {
    let folded = fold(word);
    let w: String = folded.chars().filter(|c| c.is_alphanumeric()).collect();
    let before: String = before.map(fold).unwrap_or_default().chars().filter(|c| c.is_alphanumeric()).collect();
    let last = folded.trim_matches(|c: char| !c.is_alphanumeric()).rsplit(['_', '-']).next().unwrap_or_default().replace(['\'', '’'], "");
    // encryption, and signing in without a password
    if ["sifreleme", "sifrelen", "sifreli", "passwordless"].iter().any(|n| w.contains(n)) {
        return Name::No;
    }
    let sure = ["password", "passwd", "passphrase", "passcode", "parola", "sifre", "apikey", "secretkey", "privatekey", "accesskey", "credential"];
    if sure.iter().any(|n| w.contains(n)) || matches!(last.as_str(), "bearer" | "cvv" | "cvc") {
        return Name::Sure;
    }
    // Turkish endings: "anahtarı", "tokenim"
    let ending = |stem: &str| last.strip_prefix(stem).filter(|e| ["", "i", "im", "imi", "imiz", "in", "ini", "lar", "lari", "larim", "ler", "leri", "lerim", "u", "um", "umu"].contains(e));
    let key = matches!(last.as_str(), "key" | "keys") || ending("anahtar").is_some();
    if key && ["api", "access", "secret", "private", "license", "licence", "encryption", "ssh", "master", "gizli", "ozel", "erisim", "lisans"].contains(&before.as_str()) {
        return Name::Sure;
    }
    let code = matches!(last.as_str(), "code" | "codes" | "phrase") || ending("kod").is_some();
    if code && ["recovery", "security", "verification", "backup", "seed", "dogrulama", "guvenlik", "onay", "kurtarma", "sms"].contains(&before.as_str()) {
        return Name::Sure;
    }
    let mine = |stem: &str| ending(stem).is_some_and(|e| e.contains("im"));
    if ["anahtar", "token", "pin"].iter().any(|s| mine(s)) || (before == "my" && matches!(last.as_str(), "token" | "pin" | "pass" | "secret")) {
        return Name::Sure;
    }
    let pass = last.ends_with("pass") && !["bypass", "compass", "trespass", "surpass", "overpass", "underpass"].iter().any(|n| last.ends_with(n));
    if key || pass || ending("token").is_some() || ending("pin").is_some()
        || ["token", "tokens", "pwd"].iter().any(|n| last.ends_with(n))
        || ["secret", "secrets", "pat", "pw", "psw", "otp", "jwt", "iban", "cookie", "cookies", "authorization"].contains(&last.as_str())
    {
        return Name::Maybe;
    }
    if ["session", "sessionid", "sid", "auth"].contains(&last.as_str()) {
        return Name::Assigned;
    }
    Name::No
}

/// Words that may follow the name of a secret in a question about it. Anything else could be the value.
const ABOUT: &[&str] = &[
    "a", "about", "again", "an", "and", "are", "auth", "authentication", "be", "can", "cannot", "cant", "change", "correct", "do", "does", "doesnt", "expired", "field", "for",
    "forgotten", "generator", "hashing", "how", "i", "if", "in", "incorrect", "invalid", "is", "isnt", "it", "lost", "manager", "missing", "my", "need", "not", "of", "on", "or",
    "policy", "required", "reset", "rules", "safe", "safely", "should", "strength", "the", "to", "token", "tokens", "what", "when", "where", "why", "with", "work", "working",
    "works", "wrong", // Turkish, folded
    "calismiyor", "degistir", "degistirilir", "degistirme", "gecersiz", "guvenli", "hatali", "icin", "kabul", "edilmiyor", "kurallari", "mi", "nasil", "neden", "nedir",
    "politikasi", "sifirla", "sifirlama", "sifirlanir", "unuttum", "ve", "yanlis", "yoneticisi",
];

/// What the word at `i` says about a secret, with the words around it.
fn secret_at(words: &[&str], i: usize) -> Found {
    let word = words[i];
    let next = words.get(i + 1).copied();
    if let Some(found) = login(words, i) {
        return found;
    }
    // `name=value`, `name: value`, `{"name":"value"}`, also as a later part of the word
    let before_link = word.split("://").next().unwrap_or_default();
    let link = before_link.len() < word.len();
    for (at, sign) in before_link.char_indices().filter(|(_, c)| matches!(c, ':' | '=' | '：' | '＝')) {
        let head = before_link[..at].trim_end_matches(|c: char| is_quote(c) || c == ':');
        let name = head.rsplit(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '\'' | '’' | '\u{300}'..='\u{36F}'))).next().unwrap_or_default();
        let before = if name.len() == head.len() { i.checked_sub(1).map(|p| words[p]) } else { None };
        let sure = match secret_name(name, before) {
            Name::No => false,
            Name::Assigned => matches!(sign, '=' | '＝'),
            Name::Maybe | Name::Sure => true,
        };
        if sure {
            let value = word[at..].chars().any(char::is_alphanumeric);
            return Found::Rest { name: shown(name), hold: !value && next.is_none() };
        }
    }
    if link {
        return Found::Nothing;
    }
    let kind = secret_name(word, i.checked_sub(1).map(|p| words[p]));
    if matches!(kind, Name::No | Name::Assigned) {
        let assigned = kind == Name::Assigned && next.is_some_and(|n| n.starts_with(['=', '＝']));
        return if assigned { Found::Rest { name: shown(word), hold: i + 2 == words.len() && words[i + 1].len() == 1 } } else { Found::Nothing };
    }
    let end = if ends_sentence(word) { i + 1 } else { sentence_end(words, i + 1).0 };
    let rest = &words[(i + 1).min(end)..end];
    let sign = rest.first().is_some_and(|n| n.starts_with([':', '=', '：', '＝']));
    let copula = rest.first().is_some_and(|n| matches!(fold(n).as_str(), "is" | "was" | "are"));
    // the sign or the "is" is the last word: the value is on the next line
    let hold = (sign || copula) && rest.len() == 1 && !rest[0].chars().any(char::is_numeric) && (copula || !rest[0].chars().any(char::is_alphanumeric));
    // a file or a function is no name of a secret, unless a sign says so
    let file = word.trim_end_matches(['.', '!', '?', ',', ';', '…']).contains(['/', '.', '\\']);
    let drop = match kind {
        _ if sign => true,
        _ if file => return Found::Nothing,
        Name::Sure => hold || rest.iter().any(|w| !ABOUT.contains(&plain(w).as_str())),
        // "how many tokens does gpt-4o read" is about counting: only the word right after "tokens" can be a value
        _ => copula || rest.iter().take(if plain(word) == "tokens" { 1 } else { 2 }).any(|w| value_like(w)) || later_sign(word, rest),
    };
    match (drop, kind) {
        (true, _) => Found::Rest { name: shown(word), hold },
        (false, Name::Sure) if shown(word).is_some() => Found::Name,
        (false, Name::Sure) => Found::Word,
        _ => Found::Nothing,
    }
}

/// "token for the server: value". Not for "key" and "pass", which are everyday words ("key points: ...").
fn later_sign(name: &str, rest: &[&str]) -> bool {
    let everyday = ["key", "keys", "pass"].contains(&plain(name).as_str());
    !everyday && rest.iter().take(3).any(|w| w.ends_with([':', '=', '：', '＝']) || w.starts_with(['=', '＝']))
}

fn plain(word: &str) -> String {
    fold(word).chars().filter(|c| c.is_alphanumeric()).collect()
}

/// A name as it is shown. A name with a digit in it may be the password itself ("password123").
fn shown(name: &str) -> Option<String> {
    let name = name.trim_end_matches([':', '=', '：', '＝']);
    (!name.is_empty() && !name.chars().any(char::is_numeric) && !looks_secret(name)).then(|| name.to_string())
}

/// `user:password@host` without `https://`, `name@host:password`, `-u user:password`, and the `-p` of programs that take a password there.
fn login(words: &[&str], i: usize) -> Option<Found> {
    let word = words[i];
    let rest = || Some(Found::Rest { name: None, hold: false });
    let pair = |w: &str| !w.contains("://") && w.split_once(':').is_some_and(|(user, pw)| !user.is_empty() && !pw.is_empty());
    if !word.contains("://") && word.rsplit_once('@').is_some_and(|(who, host)| !host.is_empty() && pair(who)) {
        return Some(Found::Word);
    }
    // not the address of a repository (`git@host:owner/name`)
    if word.split_once('@').is_some_and(|(who, rest)| !who.is_empty() && who != "git" && pair(rest)) {
        return Some(Found::Word);
    }
    let next = words.get(i + 1).copied().unwrap_or_default();
    if matches!(word, "-u" | "-U" | "--user" | "--proxy-user") && pair(next.trim_start_matches(is_quote)) {
        return rest();
    }
    if ["--user=", "--proxy-user=", "-u", "-U"].iter().any(|o| word.strip_prefix(o).is_some_and(pair)) {
        return rest();
    }
    let takes_password = || {
        words[..i].iter().any(|w| {
            let program = fold(w.rsplit(['/', '\\']).next().unwrap_or_default());
            let program = program.trim_matches(|c: char| !c.is_alphanumeric());
            ["mysql", "mariadb", "mongo", "sshpass", "redis-cli"].iter().any(|p| program.starts_with(p))
        })
    };
    match word.strip_prefix("-p").or_else(|| word.strip_prefix("-a")) {
        Some(_) if takes_password() => rest(),
        Some(v) if word.starts_with("-p") && value_like(v) => Some(Found::Word),
        _ => None,
    }
}

/// How many of the first words are one card or account number in groups ("4111 ...", an IBAN). 0 = none.
fn account_number(words: &[&str]) -> usize {
    let (mut digits_only, mut whole, mut dates) = (true, String::new(), true);
    let mut len = 0;
    for (i, word) in words.iter().enumerate() {
        // a link is read by `public_link`
        if word.contains("://") {
            break;
        }
        // `card:4111-...`
        let value = if i == 0 { word.rsplit([':', '=']).next().unwrap_or_default() } else { word };
        let group = value.trim_matches(|c: char| !c.is_alphanumeric());
        if group.is_empty() {
            // "4111 - 1111"
            if i == 0 {
                return 0;
            }
            continue;
        }
        if !group.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '/' | '_' | '–')) {
            break;
        }
        let compact: String = group.chars().filter(char::is_ascii_alphanumeric).collect();
        let digits = compact.bytes().all(|b| b.is_ascii_digit());
        if i == 0 {
            digits_only = digits;
            let b = compact.as_bytes();
            let iban = b.len() >= 4 && b[..2].iter().all(u8::is_ascii_alphabetic) && b[2..4].iter().all(u8::is_ascii_digit);
            if !digits && !iban {
                return 0;
            }
        } else if (digits_only && !digits) || (!digits_only && (compact.len() > 4 || !(digits || compact.bytes().any(|b| b.is_ascii_digit()) || compact.bytes().all(|b| b.is_ascii_uppercase())))) {
            break;
        }
        dates &= is_date(group);
        whole.push_str(&compact);
        let numbers = whole.bytes().filter(u8::is_ascii_digit).count();
        if if digits_only { numbers >= 13 && !dates } else { (15..=34).contains(&whole.len()) && numbers >= 10 } {
            len = i + 1;
        }
        // the last group may be short; a comma ends a number
        if compact.len() < 3 || value.ends_with(',') {
            break;
        }
    }
    len
}

/// A year or a full date: several in a row are no card number.
fn is_date(group: &str) -> bool {
    let year = |y: &str| y.len() == 4 && (y.starts_with("19") || y.starts_with("20"));
    let parts: Vec<&str> = group.split(['-', '/', '.', '–']).collect();
    parts.iter().filter(|p| year(p)).count() >= 1 && parts.iter().all(|p| year(p) || p.len() <= 2)
}

/// A link without its parameters. `None` when a user name, a password or a key is in it.
fn public_link(link: &str, rest: &str) -> Option<String> {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let plain = link.split(['?', '#']).next().unwrap_or_default();
    (!authority.contains('@') && !plain.split('/').any(|part| looks_secret(part) || account_number(&[part]) > 0)).then(|| plain.to_string())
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
                (format!("use KEY={k} please"), "use KEY"),
                (format!("use https://example.com/{k} please"), "use please"),
                (format!("use https://example.com/a?x={k} please"), "use https://example.com/a please"),
            ] {
                assert_eq!(t(&msg), want, "{msg:?}");
            }
            assert_eq!(title_of(k), None, "{k:?}");
        }
        for (msg, want) in [
            ("my password is hunter2 ok", "my password"),
            ("password: swordfish help", "password"),
            ("PASSWORD=swordfish run it", "PASSWORD"),
            ("password = swordfish help", "password"),
            ("şifrem kedi123 olsun", "şifrem"),
            ("Authorization: Bearer swordfish fails", "Authorization"),
            ("open ftp://me:pw@example.com now", "open now"),
            // what comes after the sentence stays
            ("My password is correct horse. How do I change it?", "My password How do I change it?"),
            ("password: swordfish\nPlan a trip", "password Plan a trip"),
            // the value on the next line, or before the name
            ("password:\nswordfish\n\nPlan a trip", "password Plan a trip"),
            ("my password is\r\nswordfish", "my password"),
            ("Password\nswordfish", "Password"),
            ("swordfish is my password", "password"),
            ("use swordfish as the password", "password"),
            ("try hunter2 for my password", "try for my password"),
        ] {
            assert_eq!(t(msg), want);
        }
        assert_eq!(t(&format!("fix {}{} abc", "-----BEGIN", " PRIVATE KEY-----")), "fix");
    }

    #[test]
    fn names_of_secrets_are_seen_in_turkish_capitals() {
        for (msg, want) in [
            ("ŞİFREM kedi123 olsun", "ŞİFREM"),
            ("ŞİFRE: kedibalık yardım et", "ŞİFRE"),
            ("ŞİFRE=kedibalık", "ŞİFRE"),
            ("SİFRE: kedibalık", "SİFRE"),
            ("SIFRE: kedibalık", "SIFRE"),
            ("WİFİ ŞİFRESİ kedibalık", "WİFİ ŞİFRESİ"),
            ("ANAHTARI: kedibalık", "ANAHTARI"),
            ("API ANAHTARI: kedibalık", "API ANAHTARI"),
            ("api anahtarı kedibalık", "api anahtarı"),
            ("ANAHTARIM kedibalık", "ANAHTARIM"),
            ("TOKENI: kedibalık", "TOKENI"),
            ("TOKENİM: kedibalık", "TOKENİM"),
            ("PİN: kedibalık", "PİN"),
            ("PAROLA: kedibalık", "PAROLA"),
            // the marks typed as characters of their own, and wide letters
            ("S\u{327}I\u{307}FRE: kedibalık", "S\u{327}I\u{307}FRE"),
            ("s\u{327}ifrem kedibalık", "s\u{327}ifrem"),
            ("ｐａｓｓｗｏｒｄ： swordfish", "ｐａｓｓｗｏｒｄ"),
        ] {
            assert_eq!(t(msg), want, "{msg:?}");
        }
    }

    #[test]
    fn more_forms_of_secrets_are_seen() {
        let card = ["4111", "1111", "1111", "1111"];
        let iban = ["TR33", "0006", "1005", "1978", "6457", "8413", "26"];
        let british = ["GB82", "WEST", "1234", "5698", "7654", "32"];
        for (msg, want) in [
            ("set DB_PASS=swordfish now".to_string(), "set DB_PASS"),
            ("GH_PASS=swordfish".into(), "GH_PASS"),
            ("pass: swordfish".into(), "pass"),
            ("my pass is hunter2".into(), "my pass"),
            ("my token swordfish".into(), "my token"),
            ("token for the server: swordfish".into(), "token"),
            ("passcode 4821".into(), "passcode"),
            ("PASSCODE 4821".into(), "PASSCODE"),
            ("check user:swordfish@db.example.test please".into(), "check please"),
            ("check ali@example.test:swordfish please".into(), "check please"),
            ("clone git@example.test:team/app please".into(), "clone git@example.test:team/app please"),
            ("curl -u ali:hunter2x example.test".into(), "curl"),
            ("curl --user=ali:swordfish example.test".into(), "curl"),
            ("mysql -u root -pswordfish shop".into(), "mysql -u root"),
            ("try -phunter2x here".into(), "try here"),
            ("Cookie: session=swordfish".into(), "Cookie"),
            ("send session=swordfish".into(), "send session"),
            ("Server=db;Password=swordfish;x".into(), "Password"),
            ("{\"password\":\"swordfish\"}".into(), "password"),
            ("password:\"sword fish cat\" help".into(), "password"),
            // a stop inside the quotes does not end the value
            ("password: \"sword. fish cat\" help. Then rest".into(), "password Then rest"),
            ("password: “sword. fish cat” help. Then rest".into(), "password Then rest"),
            // nor does the end of the line
            ("password: \"sword\nfish cat\"\n\nPlan a trip".into(), "password Plan a trip"),
            (format!("pay {} now", card.join(" ")), "pay now"),
            (format!("pay {} now", card.join("-")), "pay now"),
            (format!("pay {} now", card.join(" - ")), "pay now"),
            (format!("pay card:{} now", card.join("-")), "pay now"),
            (format!("open https://example.com/{} now", card.join("-")), "open now"),
            (format!("send to {} today", iban.join(" ")), "send to today"),
            (format!("send to {} today", iban.join("-")), "send to today"),
            (format!("send to {} today", iban.concat()), "send to today"),
            (format!("send to {} today", british.join(" ")), "send to today"),
        ] {
            assert_eq!(t(&msg), want, "{msg:?}");
        }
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
            "What is my password and how do I reset it",
            "Şifremi unuttum",
            "Şifreleme nedir ve nasıl çalışır",
            "How do I pass arguments to a function",
            "Key points: speed and cost",
            "Write a letter to my secretary",
            "How many tokens does gpt-4o read",
            "Open src/password.rs line 12",
            "Compare 2021 2022 2023 2024 2025",
            "From 2026-12-23 2026-12-24 on",
            "Add 1000, 2000, 3000, 4000",
            "Run docker -p 8080:80 nginx",
            "Session: plan the week",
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
