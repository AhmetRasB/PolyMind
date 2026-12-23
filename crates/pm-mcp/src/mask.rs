//! What of a server's settings is a secret, and how the rest is shown.
//!
//! A command line on a review screen must hide passwords and keys, and must never hide something that runs. So a value
//! is hidden as a whole where it is plain data (the value of an option), and only up to the next space or shell sign
//! where the text is a script (`sh -c "..."`).

use crate::config::MASK;

/// Where a text stands: it decides how far a secret in it can reach.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The text is one value, not split any further.
    Whole,
    /// A message or a JSON text: only shown, never run.
    Text,
    /// Something a shell or an interpreter reads.
    Script,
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

/// Names of settings, options, headers and address parameters whose value is a secret.
pub fn is_secret_name(name: &str) -> bool {
    const ANYWHERE: [&str; 14] = [
        "KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "PASSPHRASE", "PASSCODE", "AUTH", "CREDENTIAL", "COOKIE", "BEARER", "SIGNATURE", "WEBHOOK", "CONNECTIONSTRING",
    ];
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
        || matches!(last, "PW" | "PSW" | "OTP" | "SID" | "SESSION" | "SESSIONID")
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
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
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
    if place == Place::Script {
        len = text[..len].find([';', '|']).unwrap_or(len);
        len = text[..len].find("$(").unwrap_or(len);
        // in a query "&" is no surprise; before it, a shell starts another command there
        let host = text[..len].find(['/', '\\', '?', '#']).unwrap_or(len);
        len = text[..host].find('&').unwrap_or(len);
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
    let mut end = s.find(['/', '\\', '?', '#']).unwrap_or(s.len());
    // A password with one of these signs in it: what looks like the port is no number.
    let port = s[..end].rsplit_once(':').map_or("", |(_, p)| p);
    let odd_port = !port.is_empty() && !port.chars().all(|c| c.is_ascii_digit()) && !port.ends_with('}') && !s.starts_with('[');
    if place != Place::Script && !s[..end].contains('@') && odd_port {
        if let Some(at) = s[end..].find('@').map(|i| end + i) {
            end = s[at..].find(['/', '\\', '?', '#']).map_or(s.len(), |i| at + i);
        }
    }
    let mut out = match s[..end].rsplit_once('@') {
        Some((_, host)) => format!("{MASK}@{host}"),
        None => s[..end].to_string(),
    };
    let tail = &s[end..];
    let named = |rest: &str| {
        let n = rest.find(|c: char| !(is_name_char(c) || matches!(c, '%' | '[' | ']' | '~' | '$'))).unwrap_or(rest.len());
        n > 0 && rest[n..].starts_with('=')
    };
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
    let Some((name, value)) = part.split_once('=').filter(|_| is_param) else { return mask_nested(part, place, depth) };
    // "/a;token=x/b": the path goes on
    let mut len = if in_query { value.len() } else { value.find('/').unwrap_or(value.len()) };
    if place != Place::Whole {
        len = without_closing(&value[..len]).len();
    }
    let (value, rest) = value.split_at(len);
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

/// An address for display: a user name with its password, and the values of secret parameters (`?api_key=...`,
/// `;token=...`), are replaced by [`MASK`], also in an address inside the address.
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
    map_addresses(text, Place::Text, 0, &|t| mask_pairs(t, Place::Text))
}

/// [`mask_text`] for something that runs: a mask ends at the next space or shell sign, so it never hides a command.
pub fn mask_command(text: &str) -> String {
    map_addresses(text, Place::Script, 0, &|t| mask_pairs(t, Place::Script))
}

fn mask_pairs(text: &str, place: Place) -> String {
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
        match secret_after(&text[..i], &text[i..end], after, place) {
            Some((skip, len)) if len > 0 && !(place == Place::Script && runs(&after[skip..skip + len])) => {
                out.push_str(&after[..skip]);
                out.push_str(MASK);
                i = end + skip + len;
            }
            _ => i = end,
        }
    }
    out
}

/// A shell runs what is inside, also between double quotes.
fn runs(s: &str) -> bool {
    s.contains("$(") || s.contains('`')
}

/// Where the secret that belongs to `name` stands in `after`: how much to skip, and its length.
fn secret_after(before: &str, name: &str, after: &str, place: Place) -> Option<(usize, usize)> {
    let secret = |n: &str| if n.starts_with('-') { is_secret_option(n) } else { is_secret_name(n) };
    let at = |rest: &str| after.len() - rest.len();
    // a quoted value is hidden up to its closing quote
    let value = |v: &str| match v.chars().next() {
        Some(q @ ('"' | '\'')) => (at(v) + 1, quoted_len(&v[1..], q)),
        _ => (at(v), word_len(v, place)),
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
            None if place == Place::Text => (at(v), v.find(['\n', '"', '\'']).unwrap_or(v.len())),
            None => {
                let first = word_len(v, place);
                let scheme = ["bearer", "basic", "token"].contains(&v[..first].to_ascii_lowercase().as_str());
                let rest = v[first..].trim_start_matches(' ');
                (at(v), if scheme { v.len() - rest.len() + word_len(rest, place) } else { first })
            }
        });
    }
    if place == Place::Script && name.starts_with('-') && is_secret_option(name) && after.starts_with(char::is_whitespace) {
        let v = after.trim_start();
        return (!looks_like_option(v)).then(|| value(v));
    }
    if name.eq_ignore_ascii_case("bearer") && after.starts_with(' ') {
        let v = after.trim_start_matches(' ');
        let len = word_len(v, place);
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

fn word_len(text: &str, place: Place) -> usize {
    let end = text.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | ';' | '|' | '&')).unwrap_or(text.len());
    let end = if place == Place::Script { text[..end].find("$(").unwrap_or(end) } else { end };
    without_closing(&text[..end]).trim_end_matches(',').len()
}

// ------------------------------------------------------------------ arguments

/// `--name` or `-n`, with or without a value behind `=`.
fn looks_like_option(arg: &str) -> bool {
    let name = arg.trim_start_matches('-');
    let end = name.find(|c| !is_name_char(c)).unwrap_or(name.len());
    name.len() < arg.len() && name.starts_with(|c: char| c.is_ascii_alphabetic()) && (end == name.len() || name[end..].starts_with(['=', ':']))
}

/// An option whose value is the next argument.
fn takes_next(arg: &str) -> bool {
    looks_like_option(arg) && !arg.contains(['=', ':'])
}

fn program(path: &str) -> String {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase();
    base.strip_suffix(".exe").unwrap_or(&base).to_string()
}

fn has_shell_sign(s: &str) -> bool {
    s.contains([';', '|', '&', '<', '>']) || runs(s)
}

/// Whether the next argument is read as a script (`sh -c`, `python -c`, `node -e`), and whether everything after it is
/// too (`cmd /c`, `powershell -Command`).
fn script_next(command: &str, before: &[String]) -> (bool, bool) {
    let joined = before.iter().any(|a| ["/c", "/k", "/s", "-command"].contains(&a.to_ascii_lowercase().as_str()));
    let programs: Vec<String> = std::iter::once(command).chain(before.iter().map(String::as_str)).map(program).collect();
    let runs = |list: &[&str]| programs.iter().any(|p| list.contains(&p.as_str()));
    let next = before.last().is_some_and(|a| match a.as_str() {
        "-c" | "--command" | "--eval" | "--exec" | "-exec" => true,
        // `docker run -e NAME=value`
        "-e" => !runs(&["docker", "podman", "nerdctl"]),
        // `bash -lc`
        a => a.len() <= 6 && a.starts_with('-') && a.ends_with('c') && a[1..].chars().all(|c| c.is_ascii_lowercase()) && runs(&["sh", "bash", "zsh", "dash", "ksh", "fish"]),
    });
    (next, joined)
}

/// The arguments of `command` for display. Hidden are the value of an option with a secret name (`--api-key X`,
/// `--token=X`), a variable or header given as an argument (`-e API_KEY=X`, `--header "Authorization: X"`), secrets in
/// a JSON argument, and the secret parts of addresses.
pub fn mask_args(command: &str, args: &[String]) -> Vec<String> {
    (0..args.len())
        .map(|i| {
            let arg = args[i].as_str();
            let option = i.checked_sub(1).map(|p| args[p].as_str()).filter(|p| takes_next(p));
            let (script, joined) = script_next(command, &args[..i]);
            if script || (joined && has_shell_sign(arg)) {
                return mask_command(arg);
            }
            match option {
                Some(o) if is_secret_option(o) && !looks_like_option(arg) => mask_value(arg),
                Some(o) if is_header_option(o) => mask_header(arg),
                _ => mask_arg(arg),
            }
        })
        .collect()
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
        _ => mask_arg(line),
    }
}

fn mask_arg(arg: &str) -> String {
    if arg.trim_start().starts_with(['{', '[']) {
        return mask_text(arg);
    }
    // Nothing says that this one is run, but it reads like commands: show them.
    let commands = arg.contains(char::is_whitespace) && has_shell_sign(arg);
    if let Some((name, sep, value)) = leading_name(arg, &['=', ':']).filter(|(_, _, v)| !v.starts_with("//")) {
        let option = arg.starts_with('-');
        if option && is_secret_option(name) {
            return format!("{name}{sep}{}", mask_value(value));
        }
        if option && is_header_option(name) {
            return format!("{name}{sep}{}", mask_header(value));
        }
        // ("keyring==25.0" is a version, "keycloak:26" an image)
        let pair = !option && (sep == '=' && !value.starts_with('=') || sep == ':' && value.starts_with(' ')) && is_secret_name(name);
        if pair && !commands {
            let space = &value[..value.len() - value.trim_start().len()];
            return format!("{name}{sep}{space}{}", mask_value(value.trim_start()));
        }
        if !pair && sep == '=' {
            return format!("{name}={}", mask_arg(value));
        }
    }
    if starts_with_scheme(arg) && !commands {
        return mask_url(arg);
    }
    mask_command(arg)
}

/// Whether a text holds the mask, also one with a dot missing or too many: that is never a real value.
pub fn has_mask(text: &str) -> bool {
    text.contains("\u{2022}\u{2022}\u{2022}")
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
            (vec!["-token", "X", "--apiKey", "X"], vec!["-token".into(), m.into(), "--apiKey".into(), m.into()]),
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
            ("sh", "npx p --api-key X --header 'Authorization: Bearer X' && y", format!("npx p --api-key {m} --header 'Authorization: {m}' && y")),
            ("python3", "import os; KEY='X'; os.remove('y')", format!("import os; KEY='{m}'; os.remove('y')")),
        ] {
            assert_eq!(mask_args(command, &args(&["-c", given]))[1], shown);
        }
        assert_eq!(mask_args("bash", &args(&["-lc", "TOKEN=x evil"]))[1], format!("TOKEN={m} evil"));
        // `cmd /c` joins everything behind it
        let shown = mask_args("cmd", &args(&["/c", "npx", "--api-key", "X", "--token", "X&evil", "API_KEY=X"]));
        assert_eq!(shown, args(&["/c", "npx", "--api-key", m, "--token", "X&evil", &format!("API_KEY={m}")]));
        // an unknown program may run its arguments
        assert_eq!(mask_args("npx", &args(&["concurrently", "a://b; evil @c"]))[1], "a://b; evil @c");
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
        let shown = mask_args("npx", &old);
        assert_eq!(keep_args("npx", &shown, &old), Some(old.clone()));
        // another argument changed, or the options in another order
        let mut other = shown.clone();
        other[7] = "2".into();
        let mut want = old.clone();
        want[7] = "2".into();
        assert_eq!(keep_args("npx", &other, &old), Some(want));
        assert_eq!(keep_args("npx", &args(&["--token", MASK, "--api-key", MASK]), &old), Some(args(&["--token", "K2", "--api-key", "K1"])));
        // one of two that look the same: nobody can tell which
        assert_eq!(keep_args("npx", &shown[5..6], &old), None);
        // ... unless they are the same
        let twins = args(&["https://a:P1@h/", "https://a:P1@h/"]);
        assert_eq!(keep_args("npx", &shown[5..6], &twins), Some(args(&["https://a:P1@h/"])));
        // the mask under another option, changed around, cut, or on its own
        for bad in [vec!["--password", MASK], vec!["https://\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}@evil/"], vec!["--api-key", "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}"], vec![MASK]] {
            assert_eq!(keep_args("npx", &args(&bad), &old), None, "{bad:?}");
        }
    }
}
