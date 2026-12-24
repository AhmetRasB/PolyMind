//! The signs of a secret in a message. Every rule here only says "there may be one"; none says where it starts or ends.
//! When in doubt a rule says yes: the chat then has no title from this message, nothing else happens.

/// Parts of a word that name a secret wherever they stand ("clientSecret", "ŞİFREMİZ"). Folded, see [`plain_letters`].
const NAME_STEMS: &[&str] = &[
    "password", "passwor", "pasword", "passwrd", "passwd", "passphrase", "passcode", "passkey", "credential", "secret", "username", "userid", "mnemonic", "apikey",
    "privatekey", "accesskey", "sessionid", "otpauth", "token", // Turkish
    "sifre", "parola", "anahtar", // other languages
    "passwort", "kennwort", "contrasen", "motdepasse", "wachtwoord", "losenord", "парол", "密码", "密碼", "口令", "パスワード", "비밀번호",
];

/// Words that hold one of the stems above and mean something else: encryption, an office job, a part of a text.
const OTHER_WORDS: &[&str] = &["sifreleme", "sifrelen", "passwordless", "secretar", "secretion", "tokeniz"];

/// Whole words, or parts of a joined name ("DB_PW"), that name a secret.
const NAMES: &[&str] = &[
    "pw", "pwd", "pwds", "psw", "psk", "otp", "totp", "mfa", "jwt", "iban", "cvv", "cvc", "bearer", "authorization", "cred", "creds", "tckn", "ssn", "senha", "haslo", "heslo", "pswd", "pword", "paswrd",
    "sfre", "sfrem", "tokn", "keyphrase",
];

/// Names only when a value is set with ":" or "=".
const SET_NAMES: &[&str] = &["user", "uid", "usr", "login", "logon", "signin", "auth", "account", "acct", "admin", "root", "hesap", "hesabim", "kullanici", "pin", "pass", "seed"];
/// Everyday words before a colon ("Session: plan the week"): names only with "=", or when one word is all that follows.
const EQUALS_NAMES: &[&str] = &["session", "sid", "code", "sig", "signature", "ticket", "kod", "api", "webhook", "enc", "encryption", "hash", "mdp", "clave", "recovery", "kurtarma"];

/// Parts of the name of a setting (`PHPSESSID=x`, `primaryKey: x`) that make its value a secret.
const SETTING_STEMS: &[&str] = &[
    "key", "token", "secret", "pass", "auth", "salt", "sess", "csrf", "xsrf", "nonce", "dsn", "license", "licence", "databaseurl", // Turkish
    "anahtar", "sifre", "parola", "gizli", "lisans", "oturum", "jeton", "yetki",
];

/// Whole words that hold one of these and mean something else.
const OTHER_SETTINGS: &[&str] = &[
    "monkey", "turkey", "donkey", "hockey", "jockey", "whiskey", "hotkey", "turnkey", "mickey", "smokey", "keyboard", "keynote", "keyword", "keystone", "keyframe", "author", "authored",
    "authority", "passage", "passenger", "passion", "passive", "passed", "passing", "bypass", "compass", "trespass", "surpass", "overpass", "underpass", "encompass", "assess", "assessment",
    "possession", "obsession", "secretary", "secretion", "tokenizer", "passwordless", "sifreleme", "anahtarlik",
];

/// Words before "code" that make it a number everybody may see.
const PUBLIC_CODES: &[&str] = &["error", "status", "exit", "http", "zip", "postal", "area", "hata", "posta", "durum"];

/// Words before "hash" that make it the name of a version or a file.
const PUBLIC_HASHES: &[&str] = &["commit", "git", "file", "content", "image", "block", "build"];

/// Services whose name alone, in upper case, is used for the key to them (`OPENAI=x`).
const PROVIDERS: &[&str] = &[
    "openai", "anthropic", "claude", "gemini", "groq", "mistral", "cohere", "openrouter", "huggingface", "deepseek", "xai", "together", "fireworks", "perplexity", "cerebras", "nvidia", "replicate",
    "elevenlabs", "deepl", "tavily", "pinecone", "github", "gitlab", "stripe", "twilio", "sendgrid", "slack", "discord", "telegram", "aws", "azure", "cloudflare", "supabase", "sentry",
];

/// Settings whose name starts a heading too ("Session: rust -- the basics"), see [`is_heading`].
const HEADINGS: &[&str] = &["session", "sessions", "license", "licence", "oturum", "lisans"];

/// Words after an option that is talked about ("what does --session do?").
const ABOUT_OPTIONS: &[&str] = &[
    "do", "does", "mean", "means", "option", "options", "flag", "flags", "argument", "switch", "is", "in", "and", "or", "for", "not", "fails", "works", "ne", "nedir", "secenegi", "parametresi", "ve", "ile", "icin",
];

/// Fields of a user in code: `user.name`, `user_id`, `userId`.
const USER_FIELDS: &[&str] = &["name", "id"];
/// Words beside such a field that make a short line a question about it.
const ABOUT_FIELDS: &[&str] = &["undefined", "null", "none", "empty", "missing", "vs", "or", "and", "field", "column", "nedir", "neden", "ne", "ve", "bos", "yok"];

/// What stands for a value in an example (`key: value`).
const EXAMPLE_VALUES: &[&str] = &["value", "values", "val", "placeholder", "deger"];

/// First words of a number of tokens (`max_tokens`), and last words of a setting that holds a number (`session.timeout`).
const TOKEN_COUNTS: &[&str] = &["max", "min", "num", "total", "input", "output", "prompt", "completion"];
const MEASURES: &[&str] = &["size", "length", "len", "count", "limit", "limits", "timeout", "ttl", "rounds", "bits", "budget", "usage", "window", "age", "expiry", "lifetime"];
/// Parts of a name that make even a number a secret.
const STRONG_STEMS: &[&str] = &["passw", "passphrase", "passcode", "secret", "credential", "sifre", "parola"];

/// Names of public licenses (`npm init --license MIT`).
const PUBLIC_LICENSES: &[&str] = &["mit", "apache", "bsd", "gpl", "lgpl", "agpl", "mpl", "isc", "unlicense", "cc"];

/// Quotation marks written as in a page.
const QUOTE_ENTITIES: &[(&str, &str)] = &[
    ("&quot;", "\""), ("&#34;", "\""), ("&#x22;", "\""), ("&ldquo;", "\""), ("&rdquo;", "\""), ("&laquo;", "\""), ("&raquo;", "\""), ("&apos;", "'"), ("&#39;", "'"), ("&#x27;", "'"), ("&lsquo;", "'"),
    ("&rsquo;", "'"),
];

/// Ends of the names of files and computers ("auth.rs: fix it", "auth.example.com: is it down?").
const FILE_AND_HOST_ENDS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "java", "kt", "swift", "rb", "php", "cs", "cpp", "cc", "c", "h", "hpp", "css", "html", "vue", "svelte", "sql", "sh", "ps1", "json", "yaml",
    "yml", "toml", "xml", "ini", "conf", "env", "md", "txt", "log", "csv", "pdf", "docx", "service", "com", "net", "org", "io", "dev", "ai", "app", "tr", "de", "uk", "eu", "local", "test", "invalid", "example",
];

/// A word that holds a code or a list of words, and the words before it that make it a secret.
const CODES: &[&str] = &["code", "codes", "phrase", "phrases", "words", "number", "combination"];
const CODE_KINDS: &[&str] = &[
    "recovery", "security", "verification", "backup", "seed", "sms", "access", "login", "door", "gate", "alarm", "unlock", "activation", "license", "licence", "lock", "pairing",
    "authentication", "auth", "confirmation", "safe", "time", "wallet", "card", "account", "dogrulama", "guvenlik", "onay", "kurtarma", "erisim", "giris", "kapi", "aktivasyon",
    "lisans", "kilit", "invite", "davet", "gecis", "eslestirme", "gizli", "yedek", "kasa", "cuzdan", "kart", "karti", "kimlik", "hesap",
];

/// "login details", "giriş bilgilerim": the word, and what stands before it.
const DETAILS: &[&str] = &["detail", "details", "info", "information"];
const DETAIL_KINDS: &[&str] = &[
    "login", "logon", "signin", "account", "access", "bank", "card", "user", "giris", "kimlik", "hesap", "oturum", "banka", "kart", "karti", "erisim", "uyelik", "kullanici",
];

/// Starts of API keys and tokens (lower case).
const KEY_PREFIXES: &[&str] = &[
    "sk-", "sk_", "pk-", "pk_", "rk_", "gsk_", "xai-", "hf_", "nvapi-", "r8_", "csk-", "pplx-", "fw_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_",
    "github_pat_", "glpat-", "xoxb-", "xoxp-", "xoxa-", "xoxs-", "xapp-", "aiza", "akia", "asia", "eyj",
];

/// Addresses of databases, directories and file servers: connection strings, which mostly hold a login.
const CONNECTIONS: &[&str] = &[
    "postgres", "postgresql", "mysql", "mariadb", "mongodb", "srv", "redis", "rediss", "amqp", "amqps", "mssql", "sqlserver", "oracle", "clickhouse", "snowflake", "ldap", "ldaps", "smb",
];

/// Programs that are started with a login.
const LOGIN_PROGRAMS: &[&str] = &["sqlplus", "sqlcl", "sqlldr", "expdp", "impdp", "sshpass"];

/// One word of the message in the forms the rules read.
struct Word {
    /// Plain letters, upper and lower case kept.
    raw: String,
    lower: String,
    /// Lower case, letters and digits only, without a Turkish or English ending after an apostrophe.
    squash: String,
    /// The pieces of a joined name: "clientSecret", "TOKEN2" and "GITHUB_TOKEN_OLD" are two, two and three.
    parts: Vec<String>,
    starts_line: bool,
}

/// Whether the message shows any sign of a secret.
pub(super) fn any(lines: &[String]) -> bool {
    let text = plain_letters(&lines.join("\n"));
    let lower = text.to_lowercase();
    if ["-----begin", "jdbc:", "connection string", "connectionstring", "mot de passe", "social security", "كلمة المرور", "كلمة السر"].iter().any(|s| lower.contains(s))
        // the text of a Wi-Fi QR code
        || (lower.contains("wifi:") && lower.contains(';'))
    {
        return true;
    }
    if card_number(&text) || account_number(&lower) || sql_login(&lower) || pair_in_call(&text) || value_in_tags(&text) || lines.iter().any(|l| long_dash_option(l)) {
        return true;
    }
    // "-->" is an arrow too, but not at the end of a comment
    let text = if text.contains("<!--") { text } else { text.replace("-->", "->").replace("==>", "=>") };
    let mut words = Vec::new();
    // a command may go on in the next line
    let mut goes_on = false;
    for line in text.lines() {
        for (i, w) in line.split_whitespace().enumerate() {
            words.push(Word::new(w, i == 0 && !goes_on));
        }
        goes_on = line.trim_end().ends_with(['\\', '\'', '^']);
    }
    (0..words.len()).any(|i| {
        let w = &words[i];
        looks_secret(&w.raw) || looks_typed_in(&w.raw) || login_in(&words, i) || option(&words, i) || address_and_word(&words, i) || identity_number(&words, i) || names_secret(&words, i) || sets_value(&words, i) || arrow(&words, i)
    })
}

/// The letters of `text` without what makes one word look different: marks on Turkish letters however they were typed,
/// all four Turkish i, wide letters and digits, long dashes, every kind of quotation mark (also `\"` and `&quot;`), arrows.
/// Upper and lower case stay (they part "clientSecret").
fn plain_letters(text: &str) -> String {
    let arrows = text.replace(['→', '⟶', '➜', '➔', '➝', '➞', '➡', '⇨'], "->").replace(['←', '⟵', '⬅'], "<-").replace(['⇒', '⟹'], "=>");
    let text = QUOTE_ENTITIES.iter().fold(arrows, |t, (entity, quote)| t.replace(entity, quote));
    let plain = text
        .chars()
        .filter(|c| !matches!(c, '\u{300}'..='\u{36F}' | '\u{FE0E}' | '\u{FE0F}'))
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{660}'..='\u{669}' => char::from(b'0' + (c as u32 - 0x660) as u8),
            '\u{6F0}'..='\u{6F9}' => char::from(b'0' + (c as u32 - 0x6F0) as u8),
            'ı' | 'î' | 'í' => 'i',
            'İ' | 'Î' | 'Í' => 'I',
            'ş' | 'ș' | 'ś' => 's',
            'Ş' | 'Ș' | 'Ś' => 'S',
            'ç' => 'c',
            'Ç' => 'C',
            'ğ' => 'g',
            'Ğ' => 'G',
            'ö' | 'ó' => 'o',
            'Ö' | 'Ó' => 'O',
            'ü' | 'û' | 'ú' => 'u',
            'Ü' | 'Û' | 'Ú' => 'U',
            'â' | 'á' | 'ä' => 'a',
            'Â' | 'Á' | 'Ä' => 'A',
            'ñ' => 'n',
            'Ñ' => 'N',
            'ł' => 'l',
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            '’' | '‘' | '`' | '´' | '‹' | '›' | '‚' | '‛' => '\'',
            '“' | '”' | '„' | '‟' | '«' | '»' | '″' => '"',
            '﹦' => '=',
            '﹕' => ':',
            c => c,
        });
    let mut out = String::with_capacity(text.len());
    for c in plain {
        if matches!(c, '"' | '\'') {
            // `\"` and `\\\"`: a quote inside a quoted text
            out.truncate(out.trim_end_matches('\\').len());
        }
        out.push(c);
    }
    out
}

impl Word {
    fn new(raw: &str, starts_line: bool) -> Self {
        let lower = raw.to_lowercase();
        // "API'nin", "key'im", "password's"
        let bare = lower.trim_end_matches(|c: char| !c.is_alphanumeric());
        let bare = match bare.rsplit_once('\'') {
            Some((stem, end)) if stem.ends_with(char::is_alphanumeric) && end.chars().count() <= 5 && end.chars().all(char::is_alphabetic) => stem,
            _ => bare,
        };
        Word { raw: raw.to_string(), squash: bare.chars().filter(|c| c.is_alphanumeric()).collect(), parts: parts(raw), lower, starts_line }
    }
}

fn parts(raw: &str) -> Vec<String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = vec![String::new()];
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            out.push(String::new());
            continue;
        }
        if let Some(&prev) = i.checked_sub(1).and_then(|p| chars.get(p)).filter(|p| p.is_alphanumeric()) {
            let next_is_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            if (prev.is_lowercase() && c.is_uppercase()) || (prev.is_uppercase() && c.is_uppercase() && next_is_lower) || prev.is_numeric() != c.is_numeric() {
                out.push(String::new());
            }
        }
        if let Some(last) = out.last_mut() {
            last.extend(c.to_lowercase());
        }
    }
    out.retain(|p| !p.is_empty());
    out
}

/// The word before (or after) the one at `i`, signs standing alone left out.
fn before(words: &[Word], i: usize) -> &str {
    words[..i].iter().rev().map(|w| w.squash.as_str()).find(|s| !s.is_empty()).unwrap_or_default()
}

fn after(words: &[Word], i: usize) -> &str {
    words[i + 1..].iter().map(|w| w.squash.as_str()).find(|s| !s.is_empty()).unwrap_or_default()
}

/// Whether ":" or "=" follows the word.
fn has_sign(words: &[Word], i: usize) -> bool {
    let quotes = |c: char| matches!(c, '"' | '\'' | ')' | ']' | '*');
    words[i].raw.trim_end_matches(quotes).ends_with([':', '=']) || words.get(i + 1).is_some_and(|n| n.raw.starts_with([':', '=']))
}

/// Whether the word at `i` is an arrow standing alone.
fn is_arrow(words: &[Word], i: usize) -> bool {
    words.get(i).is_some_and(|w| matches!(w.raw.as_str(), "->" | "<-" | "=>"))
}

/// Whether the word at `i` is one step of a way: "login -> session -> home".
fn in_chain(words: &[Word], i: usize) -> bool {
    is_arrow(words, i + 1) && (is_arrow(words, i + 3) || i.checked_sub(1).is_some_and(|b| is_arrow(words, b)))
}

/// What the word at `i` has after a sign at its start that sets a value (`=x`, `:`, `?=`, `->`); `None` when it starts
/// with something else, also with `==` and `::`.
fn after_sign(words: &[Word], i: usize) -> Option<&str> {
    let raw = words.get(i)?.raw.as_str();
    let rest = raw.trim_start_matches(|c: char| "=:?+-*/%|&^~.<>!".contains(c));
    let sign = &raw[..raw.len() - rest.len()];
    let sets = matches!(sign, "->" | "<-") || (sign.contains([':', '=']) && !["==", "===", "!=", "!==", "<=", ">=", "::"].contains(&sign));
    sets.then_some(rest)
}

// ------------------------------------------------------------------------------------------------ names that are none

/// The word at `i` in lower case without fields of a user in code (`user.name`, `{user.name}`, `user_id`, `userId`).
/// `None` when it has none, or when one may be set or be a part of a login.
fn without_user_field(words: &[Word], i: usize) -> Option<String> {
    let w = &words[i];
    let raw = w.raw.as_str();
    // `DB_USER_ID x` is a setting
    if (w.parts.len() > 2 && !raw.contains(char::is_lowercase)) || ["my", "benim"].contains(&before(words, i)) {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    let (mut rest, mut from) = (String::new(), 0);
    for (at, user) in lower.match_indices("user") {
        let tail = &lower[at + user.len()..];
        let joint = ["?.", "->", "::", ".", "_", "-"].into_iter().find(|j| tail.starts_with(j)).unwrap_or_default();
        let field_at = at + user.len() + joint.len();
        let Some(field) = USER_FIELDS.iter().find(|f| lower[field_at..].starts_with(**f)) else { continue };
        // "username" is the word of a login, "userName" a name in code
        let bytes = raw.as_bytes();
        if joint.is_empty() && !(bytes[field_at - 1].is_ascii_lowercase() && bytes[field_at].is_ascii_uppercase()) {
            continue;
        }
        let end = field_at + field.len();
        if field_is_set(words, i, at, end) {
            return None;
        }
        rest.push_str(&lower[from..at]);
        rest.push(' ');
        from = end;
    }
    (from > 0).then(|| rest + &lower[from..]).map(|r| r.chars().filter(|c| c.is_alphanumeric() || *c == ' ').collect())
}

/// Whether a value may follow the field at `at..end` in the word at `i`: a sign, a call, a tag, or a line that is no more
/// than the name and a login.
fn field_is_set(words: &[Word], i: usize, at: usize, end: usize) -> bool {
    let raw = words[i].raw.as_str();
    let (head, tail) = (&raw[..at], &raw[end..]);
    let quotes = ['"', '\''];
    let in_tag = head.rfind("</").is_some_and(|p| head[p + 2..].chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ':')));
    let in_call = (head.contains('(') || i.checked_sub(1).is_some_and(|b| words[b].raw.ends_with('('))) && !head.contains('[');
    let comma = tail.trim_start_matches(quotes).starts_with(',') || words.get(i + 1).is_some_and(|w| w.raw.starts_with(','));
    if in_tag || (in_call && head.contains(quotes) && comma) || tail.starts_with("->") {
        return true;
    }
    let sign = tail.find([':', '=']).map(|p| (&tail[..p], &tail[p + 1..]));
    if sign.is_some_and(|(head, tail)| !compares(head, tail) && !tail.starts_with(':')) || after_sign(words, i + 1).is_some() {
        return true;
    }
    let line_end = (i + 1..words.len()).find(|j| words[*j].starts_line).unwrap_or(words.len());
    let line = &words[i + 1..line_end];
    // the field is all of the word
    let alone = !head.contains(char::is_alphanumeric) && !tail.contains(char::is_alphanumeric);
    words[i].starts_line
        && alone
        && match line.len() {
            0 => line_end < words.len(),
            1 | 2 => !line.iter().any(|w| w.raw.ends_with('?') || ABOUT_FIELDS.contains(&w.squash.as_str())),
            _ => false,
        }
}

/// Whether `text` is only a word that stands for a value: `"value");`.
fn is_example(text: &str) -> bool {
    EXAMPLE_VALUES.contains(&text.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().as_str())
}

/// Whether nothing after the example value at the end of the word at `i` says what the value is ("value: x", "value is x").
fn example_ends(words: &[Word], i: usize) -> bool {
    let sign = words[i].raw.trim_end_matches(['"', '\'', ')', ']', '*']).ends_with([':', '=']);
    let told = !words[i].raw.ends_with(['}', ')', ']']) && words.get(i + 1).is_some_and(|w| ["is", "are", "was", "su"].contains(&w.squash.as_str()));
    !sign && !told && after_sign(words, i + 1).is_none()
}

/// `key -> value`, `"key": "value"`, `map.set("key", "value")`, "for key, value in": the word at `i` ends with "key" alone
/// and the word "value" follows.
fn key_of_example(words: &[Word], i: usize) -> bool {
    let raw = words[i].raw.as_str();
    let name = raw.trim_end_matches(|c: char| !c.is_alphanumeric());
    let lower = name.to_ascii_lowercase();
    let Some(head) = lower.strip_suffix("keys").or_else(|| lower.strip_suffix("key")) else { return false };
    let alone = head.is_empty() || head.ends_with(['"', '\'', '(', '{', '[', '<', '*']);
    let squash: String = head.chars().filter(|c| c.is_alphanumeric()).collect();
    if !alone || is_setting(head) || NAME_STEMS.iter().any(|n| squash.contains(n)) {
        return false;
    }
    let Some(at) = (i + 1..words.len()).find(|j| !words[*j].squash.is_empty()) else { return false };
    // "the key value x" has nothing between the two words
    (at > i + 1 || raw[name.len()..].contains([':', '=', ',', '>', '/'])) && is_example(&words[at].raw) && example_ends(words, at)
}

/// `--max-tokens 500`, `max_tokens: 500`, `session.timeout = 30`: a setting that holds a number, with a number or nothing
/// after it.
fn is_number_setting(words: &[Word], i: usize) -> bool {
    let raw = words[i].raw.as_str();
    let (left, value) = raw.split_once([':', '=']).map_or((raw, None), |(l, v)| (l, Some(v)));
    let left = left.trim_end_matches(|c: char| !c.is_alphanumeric());
    let start = left.rfind(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))).map_or(0, |p| p + left[p..].chars().next().map_or(1, char::len_utf8));
    let (head, name) = left.split_at(start);
    let parts = parts(name);
    let Some((first, last)) = parts.first().zip(parts.last()).filter(|_| parts.len() > 1) else { return false };
    let tokens = TOKEN_COUNTS.contains(&first.as_str()) && parts.iter().any(|p| p == "tokens" || p == "token");
    let strong = |p: &String| STRONG_STEMS.iter().any(|s| p.contains(s)) || NAMES.contains(&p.as_str()) || ["pin", "code"].contains(&p.as_str());
    if !(tokens || MEASURES.contains(&last.as_str())) || parts.iter().any(strong) || is_setting(head) {
        return false;
    }
    let next = (i + 1..words.len()).find(|j| !words[*j].squash.is_empty()).map(|j| &words[j]);
    let next_fits = || next.is_none_or(|n| is_number(n.raw.trim_start_matches([':', '='])));
    match value {
        Some(v) if v.contains(char::is_alphanumeric) => is_number(v),
        Some(_) => next_fits(),
        None if after_sign(words, i + 1).is_some() => next_fits(),
        None if name.starts_with('-') => next_fits() || next.is_some_and(|n| n.starts_line || n.raw.starts_with('-') || ABOUT_OPTIONS.contains(&n.squash.as_str())),
        None => true,
    }
}

/// `500`, `4_096,`, `"30s"`, `8k`: a number of at most seven digits, with a unit or not.
fn is_number(text: &str) -> bool {
    let text = text.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let unit = text.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '_' | '.'));
    let digits = text[..text.len() - unit.len()].bytes().filter(u8::is_ascii_digit).count();
    (1..=7).contains(&digits) && ["", "k", "m", "s", "h", "d", "ms", "min"].contains(&unit)
}

// ------------------------------------------------------------------------------------------------ names

fn names_secret(words: &[Word], i: usize) -> bool {
    let w = &words[i];
    if w.squash.is_empty() || key_of_example(words, i) || is_number_setting(words, i) {
        return false;
    }
    let (prev, next) = (before(words, i), after(words, i));
    let sign = has_sign(words, i);
    let without_others = |w: &str| OTHER_WORDS.iter().fold(w.to_string(), |w, other| w.replace(other, " "));
    let (rest, read_as_letters) = (without_others(&without_user_field(words, i).unwrap_or_else(|| w.squash.clone())), without_others(&unleet(&w.lower)));
    if NAME_STEMS.iter().any(|n| rest.contains(n)) || ["password", "passwor", "sifre", "parola"].iter().any(|n| read_as_letters.contains(n)) {
        return sign || w.parts.len() > 1 || !everyday(&w.squash, prev, next);
    }
    let is = |list: &[&str]| w.parts.iter().map(String::as_str).chain([w.squash.as_str()]).any(|p| list.contains(&p));
    if is(NAMES) || w.squash.contains("2fa") || (w.raw.contains("PAT") && is(&["pat"])) || (is(&["pat"]) && ["my", "github", "gitlab", "access"].contains(&prev)) {
        return true;
    }
    // "key", "pass" and "pin" alone are everyday words too; as a part of a name they are not
    let joined = w.parts.len() > 1;
    let key = |p: &str| (p.ends_with("key") || p.ends_with("keys")) && !["monkey", "turkey", "donkey", "hockey", "jockey", "whiskey", "hotkey", "turnkey", "mickey", "smokey"].contains(&p.trim_end_matches('s'));
    // the method of a map: "dict.keys()"
    let method = w.raw.trim_end_matches([',', '.', ';', ':', '?', '!', ')']).strip_suffix(".keys(").is_some_and(|map| !is_setting(map));
    if !method && (w.parts.iter().any(|p| key(p)) || key(&w.squash)) {
        let plain = joined && w.parts.iter().any(|p| ["primary", "foreign", "composite", "partition", "sort", "arrow", "hot", "cache", "low", "off", "turn", "value", "on", "code", "event", "board", "word", "frame"].contains(&p.as_str()));
        return sign && !plain || !plain && (joined || !everyday(&w.squash, prev, next));
    }
    let pass = |p: &str| p.ends_with("pass") && !["bypass", "compass", "trespass", "surpass", "overpass", "underpass", "encompass"].contains(&p);
    if w.parts.iter().any(|p| pass(p)) {
        return sign || joined || w.squash != "pass" || w.raw.starts_with('-') || !everyday(&w.squash, prev, next);
    }
    if ["pin", "pini", "pinim", "pinimi", "pinimiz", "pinin"].iter().any(|p| w.squash == *p) || (joined && is(&["pin"])) {
        return sign || joined || !everyday(&w.squash, prev, next);
    }
    if is(&["cookie", "cookies"]) {
        return sign || !everyday(&w.squash, prev, next);
    }
    // "SMTP_AUTH x": a name written like this is a setting, also without a sign
    if joined && w.raw.contains('_') && !w.raw.contains(char::is_lowercase) && is(&["auth", "salt", "license", "licence", "dsn", "nonce", "csrf", "sess"]) {
        return true;
    }
    // Turkish endings: "kodum", "kodları", "kelimelerim", "bilgileriniz"
    let code = CODES.contains(&w.squash.as_str()) || ["kod", "kelimeler", "kelimesi", "ifade", "cumle", "numara"].iter().any(|s| w.squash.starts_with(s));
    let kod = ["kod", "kodu", "kodum", "kodumu", "kodumuz", "kodun", "kodunuz", "kodlar", "kodlari", "kodlarim"];
    let one_code = ["code", "codes"].contains(&w.squash.as_str()) || kod.contains(&w.squash.as_str());
    if code && (CODE_KINDS.contains(&prev) || (one_code && sets_a_number(words, i) && !PUBLIC_CODES.contains(&prev))) {
        return true;
    }
    if (DETAILS.contains(&w.squash.as_str()) || w.squash.starts_with("bilgi")) && DETAIL_KINDS.contains(&prev) {
        return true;
    }
    match w.squash.as_str() {
        "adi" | "adim" => prev == "kullanici",
        "name" | "id" => prev == "user",
        "kimlik" => prev == "tc",
        "no" => ["card", "kart", "karti", "hesap", "kimlik"].contains(&prev),
        "yap" => prev == "giris" && sign,
        "dizesi" | "dizem" | "dizgisi" | "cumlesi" => prev == "baglanti",
        "login" | "signin" | "logon" => ["as", "with", "is", "ile"].contains(&next) || (words.get(i + 1).is_some_and(|n| n.raw.starts_with('-')) && !in_chain(words, i)),
        "as" | "with" => prev == "in" && i >= 2 && ["log", "sign", "logged", "signed"].contains(&words[i - 2].squash.as_str()),
        _ => false,
    }
}

/// Uses of "key", "token", "pass", "pin", "cookie" and "anahtar" that have nothing to do with a login.
fn everyday(word: &str, prev: &str, next: &str) -> bool {
    match word {
        "key" | "keys" => {
            [
                "points", "point", "takeaways", "takeaway", "ideas", "idea", "differences", "difference", "features", "feature", "concepts", "concept", "metrics", "findings", "steps",
                "events", "players", "role", "roles", "factors", "facts", "messages", "themes", "terms", "components", "benefits", "issues", "insights", "questions", "results", "trends",
                "person", "bindings", "binding", "presses", "prop", "props",
            ]
            .contains(&next)
                || ["primary", "foreign", "composite", "arrow", "escape", "shift", "piano", "minor", "major", "shortcut", "partition", "sort"].contains(&prev)
        }
        "token" | "tokens" => {
            ["limit", "limits", "count", "counts", "usage", "bucket", "window", "budget", "budgets", "per", "counter", "counting", "sayisi", "siniri", "limiti", "kullanimi", "sayaci", "tuketimi"].contains(&next)
                || ["many", "kac", "max", "maximum", "input", "output", "context", "fewer", "design", "milyon", "million", "bin", "unexpected", "beklenmeyen"].contains(&prev)
                || (word == "tokens" && prev.starts_with(|c: char| c.is_ascii_digit()))
        }
        "pass" => {
            ["to", "i", "we", "you", "not", "cant", "cannot", "can", "could", "should", "must", "will", "tests", "test", "dont", "doesnt", "didnt", "boarding", "ski", "mountain"].contains(&prev)
                || ["argument", "arguments", "args", "props", "parameter", "parameters", "variables", "through"].contains(&next)
        }
        "pin" => {
            !["my", "the", "card", "sim", "kart", "your", "our", "bank", "phone", "door", "new"].contains(&prev)
                && ["the", "a", "an", "this", "these", "to", "chat", "chats", "it", "them", "message", "messages", "dependencies", "versions", "version", "tabs"].contains(&next)
        }
        "cookie" | "cookies" => ["recipe", "recipes", "dough", "banner", "jar", "policy", "tarifi"].contains(&next) || ["chocolate", "chip", "oatmeal", "butter", "christmas"].contains(&prev),
        "anahtar" => ["kelime", "kelimeler", "nokta", "noktalar", "teslim", "sozcuk", "sozcukler", "rol", "fikirler", "kavramlar"].contains(&next),
        "anahtari" => prev == "ingiliz",
        _ => false,
    }
}

/// "p@ssw0rd", "$ifre".
fn unleet(lower: &str) -> String {
    lower
        .chars()
        .filter_map(|c| match c {
            '@' | '4' => Some('a'),
            '$' | '5' => Some('s'),
            '0' => Some('o'),
            '1' | '!' => Some('i'),
            '3' => Some('e'),
            c => c.is_alphanumeric().then_some(c),
        })
        .collect()
}

/// A number of four digits or more within three words of the one at `i` ("kodum 482913").
fn sets_a_number(words: &[Word], i: usize) -> bool {
    let near = &words[i.saturating_sub(3)..(i + 4).min(words.len())];
    near.iter().any(|w| w.raw.split(|c: char| !c.is_ascii_digit()).any(|d| d.len() >= 4))
}

/// `user=x`, `login: x`, `?sig=x`: a name that only a sign makes one, anywhere in the word. The name is everything that
/// stands before the sign: `app.salt.value=x`, `salt[id]=x`, `SALT ?= x`, `let salt: string = "x"`.
fn sets_value(words: &[Word], i: usize) -> bool {
    let raw = &words[i].raw;
    raw.char_indices().filter(|(_, c)| matches!(c, ':' | '=')).any(|(at, sign)| {
        let (head, tail) = (&raw[..at], &raw[at + 1..]);
        // "https://", "std::string"
        if sign == ':' && (tail.starts_with("//") || tail.starts_with(':') || head.ends_with(':')) {
            return false;
        }
        let in_link = head.contains("://");
        // "a.b == c" asks and sets nothing: only the word next to the sign counts there
        let sets = sign == '=' && !in_link && !compares(head, tail);
        let own = match sign {
            _ if in_link => head,
            // "?=", "+=", ":=", "||="
            '=' if sets => head.trim_end_matches(|c: char| "?+:-*/%|&^~.<>".contains(c)),
            ':' => head.trim_end_matches(['?', '!']),
            _ => head,
        };
        let marks = |c: char| matches!(c, '"' | '\'' | ']' | ')' | '*');
        // with a blank before the sign the name is in the word before
        let apart = own.trim_end_matches(marks).is_empty();
        let name_at = if apart { words[..i].iter().rposition(|w| !w.squash.is_empty()) } else { Some(i) };
        let Some(name_at) = name_at else { return false };
        let written = if apart { words[name_at].raw.as_str() } else { own };
        let quoted = written.ends_with(['"', '\'']);
        let written = if apart { written.trim_end_matches(|c: char| !c.is_alphanumeric()) } else { written.trim_end_matches(marks) };
        let full = written.rsplit(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-'))).next().unwrap_or_default();

        // `key: value`, `key=value`, `max_tokens: 500`
        let example = if tail.contains(char::is_alphanumeric) {
            ["key", "keys"].contains(&path(written).trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().as_str()) && is_example(tail) && example_ends(words, i)
        } else {
            key_of_example(words, name_at)
        };
        if example || is_number_setting(words, name_at) {
            return false;
        }

        let heading = !quoted && is_heading(written);
        let ends = || value_ends(words, i, heading) || quoted_value(words, i, heading) || object_value(words, i, tail, heading);

        let glued = tail.contains(char::is_alphanumeric);
        if is_setting(full) {
            let joined = parts(full).len() > 1 && (!full.contains('-') || full.to_lowercase().starts_with("x-"));
            if glued || value_after(words, i, sign == '=' || quoted || joined) || ends() || in_braces(words, i, head) {
                return true;
            }
        }
        if sets && (glued || value_after(words, i, true)) && (is_setting(&path(written)) || typed_name(words, i, own)) {
            return true;
        }
        if sign == ':' && !in_link && !is_file_or_host(written, tail) && is_setting(&path(written)) && (glued || value_after(words, i, false) || ends()) {
            return true;
        }
        let name = parts(full);
        let Some(name) = name.last().map(String::as_str) else { return false };
        // `OPENAI=x`
        if sets && PROVIDERS.contains(&name) && !full.contains(char::is_lowercase) {
            let value = if glued { Some(tail) } else { words.get(i + 1).filter(|_| value_after(words, i, false)).map(|w| w.raw.as_str()) };
            if value.is_some_and(|v| !is_switch(v)) {
                return true;
            }
        }
        // "Error code: 1045", "Commit hash: abc", "Palabras clave: rust"
        let public = match name {
            "code" | "kod" => PUBLIC_CODES,
            "hash" => PUBLIC_HASHES,
            "clave" => &["palabra", "palabras"],
            _ => &[],
        }
        .contains(&before(words, name_at));
        SET_NAMES.contains(&name) || (EQUALS_NAMES.contains(&name) && (sign == '=' || (!public && (glued || value_after(words, i, false)))))
    })
}

/// Whether the "=" between `head` and `tail` is a part of "==", "!=", "<=" or ">=", but not of `<salt>=x`.
fn compares(head: &str, tail: &str) -> bool {
    let less_or_more = head.ends_with(['<', '>']) && !head.ends_with("<<") && !head.ends_with(">>") && !(head.ends_with('>') && head.contains('<'));
    tail.starts_with('=') || head.ends_with(['=', '!']) || less_or_more
}

/// The whole name at the end of `text`: `config["salt"].value`, `$app->salt`, `App::salt`.
fn path(text: &str) -> String {
    let text = text.replace("->", ".").replace("::", ".").replace("?.", ".");
    let from = text.char_indices().rev().take_while(|(_, c)| c.is_alphanumeric() || "_-.[]\"'$".contains(*c)).last().map_or(text.len(), |(at, _)| at);
    text[from..].to_string()
}

/// `let salt: string =`, `salt: Optional[str] =`, `var salt string =`: a type stands between the name and the "=" in
/// the word at `i`. `own`: what that word has before the sign.
fn typed_name(words: &[Word], i: usize, own: &str) -> bool {
    let from = words[..=i].iter().rposition(|w| w.starts_line).unwrap_or(0);
    let line = &words[from..i];
    let declared = line.iter().rposition(|w| ["let", "var", "const", "val", "static", "final", "dim", "declare"].contains(&w.lower.as_str()));
    if declared.is_some_and(|at| line.len() - at <= 5 && line[at + 1..].iter().any(|w| is_setting(&path(w.raw.trim_end_matches([':', '?', '!', ',']))))) {
        return true;
    }
    let text = line[line.len().saturating_sub(8)..].iter().map(|w| w.raw.as_str()).chain([own]).collect::<Vec<_>>().join(" ");
    // a name and its type are short, and a long line without blanks must not take long
    let text: String = text.chars().skip(text.chars().count().saturating_sub(120)).collect();
    text.match_indices(':').any(|(at, _)| {
        let name = text[..at].trim_end().trim_end_matches(['?', '!', '"', '\'']);
        is_type(text[at + 1..].trim()) && is_setting(&path(name))
    })
}

/// One word, or more that signs or brackets hold together: `string | null`, `&'static str`, `dict[str, str]`.
fn is_type(text: &str) -> bool {
    let mut depth = 0usize;
    let mut outside = String::new();
    for c in text.chars() {
        if matches!(c, ']' | '>' | ')' | '}') {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            outside.push(c);
        }
        if matches!(c, '[' | '<' | '(' | '{') {
            depth += 1;
        }
    }
    let one = outside.replace("'static ", "").replace("mut ", "").replace("const ", "").replace(" | ", "|").replace(" & ", "&");
    let one = one.trim();
    // "Session: x = 5" is a sum
    !one.contains(' ') && (one.starts_with(['&', '*', '[', '(', '?']) || (one.starts_with(char::is_alphabetic) && one.chars().count() >= 2))
}

/// `auth.rs:42`, `session.test.ts: fix it`, `auth.example.com:8080`: a dotted name that is no setting.
fn is_file_or_host(name: &str, tail: &str) -> bool {
    let last = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    let number = tail.starts_with(|c: char| c.is_ascii_digit()) && !tail.contains(char::is_alphabetic);
    number || FILE_AND_HOST_ENDS.contains(&last.as_str())
}

/// Values that only switch something on or off, small numbers and links.
fn is_switch(value: &str) -> bool {
    let v = value.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    v.is_empty() || value.contains("://") || (v.len() <= 4 && v.bytes().all(|b| b.is_ascii_digit())) || ["true", "false", "on", "off", "yes", "no", "null", "none", "enabled", "disabled"].contains(&v.as_str())
}

/// Whether a setting with this name holds a secret.
fn is_setting(name: &str) -> bool {
    let secret = |p: &str| SETTING_STEMS.iter().any(|s| p.contains(s)) && !OTHER_SETTINGS.contains(&p) && !OTHER_SETTINGS.contains(&p.trim_end_matches('s'));
    let parts = parts(name);
    parts.iter().any(|p| secret(p)) || parts.concat().contains("databaseurl")
}

/// Whether a value follows the sign that ends the word at `i`: any word when `any_length`, else one word that is alone
/// up to the end of its line ("Session: plan the week" is a sentence).
fn value_after(words: &[Word], i: usize, any_length: bool) -> bool {
    let Some(at) = (i + 1..words.len()).find(|j| !words[*j].squash.is_empty()) else { return false };
    any_length || words.get(at + 1).is_none_or(|w| w.starts_line)
}

/// "Session", "Lisans": one everyday word written like the start of a heading. `session`, `SESSION` and `app.session` are
/// settings.
fn is_heading(name: &str) -> bool {
    HEADINGS.contains(&name.to_lowercase().as_str()) && name.starts_with(char::is_uppercase) && !name.chars().skip(1).any(char::is_uppercase)
}

/// Whether a quoted text follows the sign in the word at `i`, whatever comes after it (`salt: "x" does not work`). After
/// a heading only one word in quotes counts ("Session: "Rust for beginners" by Anna").
fn quoted_value(words: &[Word], i: usize, heading: bool) -> bool {
    let Some(at) = (i + 1..words.len()).find(|j| !words[*j].squash.is_empty()) else { return false };
    let quotes = ['"', '\''];
    let Some(quote) = words[i + 1..=at].iter().map(|w| w.raw.trim_start_matches(['(', '['])).find(|w| w.starts_with(quotes)) else { return false };
    !heading || quote[1..].contains(quotes)
}

/// Whether the value after the sign in the word at `i` is an object or a mapping that holds a value: `salt: { value: x }`,
/// `salt: {"id": "x"}`, or `value: x` in the lines below. `tail`: what the word has after the sign.
fn object_value(words: &[Word], i: usize, tail: &str, heading: bool) -> bool {
    let holds = |value: &str| value.contains(char::is_alphanumeric) && !is_switch(value);
    let next = words.get(i + 1);
    let first = if tail.is_empty() { next.map_or("", |w| w.raw.as_str()) } else { tail };
    if first.trim_start_matches('[').starts_with('{') {
        let text = [tail].into_iter().chain(words[i + 1..].iter().map(|w| w.raw.as_str())).collect::<Vec<_>>().join(" ");
        let mut depth = 0usize;
        for (at, c) in text.char_indices() {
            match c {
                '{' => depth += 1,
                '}' if depth <= 1 => return false,
                '}' => depth -= 1,
                ':' | '=' => {
                    let value = text[at + 1..].trim_start_matches([' ', '"', '\'', '[', '>', '=']);
                    if holds(value.split([' ', ',', ';', '"', '\'', '{', '}', ']']).next().unwrap_or_default()) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        return false;
    }
    if heading || !tail.is_empty() || !next.is_some_and(|w| w.starts_line) {
        return false;
    }
    // the lines below, as long as each is a name and a value
    let mut at = i + 1;
    while at < words.len() {
        let name = if words[at].squash.is_empty() { at + 1 } else { at };
        let end = (at + 1..words.len()).find(|j| words[*j].starts_line).unwrap_or(words.len());
        if name + 1 >= end || !words[name].raw.ends_with(':') {
            return false;
        }
        if holds(&words[name + 1].raw) && (value_after(words, name, false) || value_ends(words, name, false) || quoted_value(words, name, false)) {
            return true;
        }
        at = end;
    }
    false
}

/// `salt -> x`, `salt <- "x"`: an arrow between the name of a setting and one value. A chain ("login -> session -> home")
/// is a way, and `session->id` a part of an object.
fn arrow(words: &[Word], i: usize) -> bool {
    let raw = words[i].raw.as_str();
    ["->", "<-"].iter().any(|sign| {
        raw.match_indices(sign).any(|(at, _)| {
            let (head, tail) = (&raw[..at], &raw[at + 2..]);
            let name_at = if head.is_empty() { i.checked_sub(1) } else { Some(i) };
            let Some(name_at) = name_at else { return false };
            let name = if head.is_empty() { words[name_at].raw.as_str() } else { head };
            // "(key: Key) -> Value" is a function
            let name = name.trim_end_matches(['"', '\'', ']', '*']);
            if !is_setting(&path(name)) || name_at.checked_sub(1).is_some_and(|b| is_arrow(words, b)) || key_of_example(words, name_at) {
                return false;
            }
            if !tail.is_empty() {
                return tail.starts_with(['"', '\'']) && tail.contains(char::is_alphanumeric);
            }
            !is_arrow(words, i + 2) && (value_after(words, i, false) || value_ends(words, i, false) || quoted_value(words, i, false))
        })
    })
}

/// `config.set("salt", "x")`, `("salt", "x")`: the name of a setting in quotes and then a value in quotes, first in a
/// bracket. The word "value" itself is an example.
fn pair_in_call(text: &str) -> bool {
    let quoted = |text: &str| -> Option<(String, usize)> {
        let start = text.len() - text.trim_start().len();
        let quote = text[start..].chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let length = text[start + 1..].find(quote)?;
        Some((text[start + 1..start + 1 + length].to_string(), start + length + 2))
    };
    text.match_indices('(').any(|(at, _)| {
        let rest = &text[at + 1..];
        let Some((name, end)) = quoted(rest) else { return false };
        let Some(rest) = rest[end..].trim_start().strip_prefix(',') else { return false };
        !name.contains(' ') && is_setting(&name) && quoted(rest).is_some_and(|(value, end)| value.contains(char::is_alphanumeric) && !(is_example(&value) && rest[end..].trim_start().starts_with(')')))
    })
}

/// `<salt>x</salt>`: a text right before the closing tag of a setting. `<AuthProvider><App/></AuthProvider>` and
/// `<Auth>{children}</Auth>` hold no text.
fn value_in_tags(text: &str) -> bool {
    text.match_indices("</").any(|(at, _)| {
        let Some(name) = text[at + 2..].split('>').next().filter(|n| n.len() < 80 && !n.contains(char::is_whitespace)) else { return false };
        if !is_setting(name) {
            return false;
        }
        let Some(open) = text[..at].rfind('>') else { return false };
        let value = text[open + 1..at].trim();
        value.contains(char::is_alphanumeric) && !value.starts_with('{')
    })
}

/// Whether what follows the sign in the word at `i` is one value of a mapping: a word or a quoted text, and then the
/// end, a comment, a closing bracket or the next name (`salt: "x", n: 10`, `salt: x # prod`, `salt: x -- prod`). After a
/// `heading` two dashes are a part of the sentence.
fn value_ends(words: &[Word], i: usize, heading: bool) -> bool {
    let Some(at) = (i + 1..words.len()).find(|j| !words[*j].squash.is_empty()) else { return false };
    let quotes = ['"', '\''];
    let closing = |c: char| matches!(c, ',' | ';' | '}' | ')' | ']');
    let mut last = at;
    if words[at].raw.starts_with(quotes) {
        let line_end = (at + 1..words.len()).find(|j| words[*j].starts_line).unwrap_or(words.len());
        let ends_quote = |j: &usize| words[*j].raw.trim_end_matches(closing).strip_suffix(quotes).is_some_and(|w| !w.is_empty());
        last = (at..line_end).find(ends_quote).unwrap_or(at);
    }
    let is_key = |w: &Word| w.raw.contains([':', '=']) && !w.raw.contains("://");
    let next = words.get(last + 1);
    next.is_none_or(|w| w.starts_line || w.raw.chars().all(closing) || w.raw.starts_with(['#', '}', ';']) || w.raw == "REM" || w.raw.starts_with("//") || w.raw.starts_with("<!--") || (!heading && w.raw.starts_with("--")) || w.raw.starts_with("/*"))
        || words[last].raw.ends_with('}')
        || (words[last].raw.ends_with([',', ';']) && (next.is_some_and(is_key) || words.get(last + 2).is_some_and(|w| w.raw.starts_with([':', '=']))))
}

/// Whether the sign after `head` in the word at `i` stands inside `{ … }` and a value follows it.
fn in_braces(words: &[Word], i: usize, head: &str) -> bool {
    let count = |c: char| words[..i].iter().map(|w| w.raw.as_str()).chain([head]).map(|w| w.matches(c).count()).sum::<usize>();
    count('{') > count('}') && value_after(words, i, true)
}

// ------------------------------------------------------------------------------------------------ logins and commands

/// A login in a link, an address or a pair ("ali:pw@host", "ali/pw@db", "admin/pw").
fn login_in(words: &[Word], i: usize) -> bool {
    let raw = words[i].raw.as_str();
    let lower = words[i].lower.as_str();
    if raw.contains("://") {
        return link_with_login(lower);
    }
    if ["admin", "root", "administrator", "sa", "scott"].iter().any(|u| lower.trim_start_matches(['"', '\'', '(']).strip_prefix(u).and_then(|r| r.strip_prefix('/')).is_some_and(|r| !r.is_empty())) {
        return true;
    }
    let address = lower.strip_prefix("mailto:").unwrap_or(lower);
    let pair = |w: &str| w.split_once(':').is_some_and(|(user, pw)| !user.is_empty() && pw.chars().any(|c| !matches!(c, ',' | '.' | ';' | ')' | '"' | '\'')));
    if let Some((who, host)) = address.rsplit_once('@') {
        if !host.is_empty() && pair(who) {
            return true;
        }
        // not a package or an action with its version (`tool/name@v4`, `@scope/name@1.2`)
        let version = host.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit()) || ["main", "master", "latest", "next", "beta", "canary"].contains(&host);
        if !who.starts_with('@') && !who.ends_with('/') && who.contains('/') && !version {
            return true;
        }
        // "ali@example.com / password"
        if !who.is_empty() && words.get(i + 1).is_some_and(|n| n.raw.starts_with(['/', '|', ':'])) {
            return true;
        }
    }
    // not the address of a repository (`git@host:owner/name`)
    if address.split_once('@').is_some_and(|(who, rest)| !who.is_empty() && who != "git" && pair(rest)) {
        return true;
    }
    // "basic auth ali:pw"
    if pair(address) && words[i.saturating_sub(2)..i].iter().any(|w| w.squash == "basic") {
        return true;
    }
    bot_token(raw)
}

/// An address and one more word, which is the password ("ali@example.com x", "ssh root@host x"), but not a sentence that
/// goes on after the address.
fn address_and_word(words: &[Word], i: usize) -> bool {
    let address = words[i].lower.trim_matches(|c: char| !c.is_alphanumeric());
    let Some((who, host)) = address.split_once('@') else { return false };
    let numbers = host.split('.').filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).count();
    let version = numbers != 4 && (host.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit()) || ["main", "master", "latest", "next", "beta", "canary"].contains(&host));
    if who.is_empty() || who == "git" || who.contains('/') || address.contains("://") || version {
        return false;
    }
    // "ali@example.com;x", but not a list of addresses
    if host.split_once(['|', ';', ',']).is_some_and(|(_, rest)| !rest.contains('@') && rest.contains(char::is_alphanumeric)) {
        return true;
    }
    let Some(at) = (i + 1..words.len()).find(|j| !words[*j].squash.is_empty()) else { return false };
    let word = &words[at];
    if words.get(at + 1).is_some_and(|w| !w.starts_line) || ["please", "now", "today", "tomorrow", "thanks", "fails", "lutfen", "simdi", "bugun", "yarin"].contains(&word.squash.as_str()) {
        return false;
    }
    let apart = at > i + 1 || word.starts_line || words[i].raw.ends_with([',', ';', '|']);
    let program = words[..i].iter().any(|w| ["ssh", "sftp", "scp", "ftp", "rsync"].contains(&w.squash.as_str()));
    words[i].starts_line || apart || program || word.raw.contains(|c: char| c.is_ascii_digit())
}

/// `IDENTIFIED BY 'x'`, `IDENTIFIED WITH plugin BY 'x'`, `ENCRYPTED 'x'`.
fn sql_login(lower: &str) -> bool {
    let words: Vec<&str> = lower.split_whitespace().collect();
    let quoted = |i: usize| words.get(i).is_some_and(|w| w.starts_with(['\'', '"']));
    let changes_a_user = words.iter().any(|w| ["create", "alter", "grant"].contains(w));
    words.iter().enumerate().any(|(i, w)| match *w {
        "identified" => match words.get(i + 1) {
            Some(&"by") => changes_a_user || quoted(i + 2),
            Some(&"with") => changes_a_user,
            _ => false,
        },
        "encrypted" => changes_a_user && quoted(i + 1),
        _ => false,
    })
}

fn link_with_login(lower: &str) -> bool {
    // the user of a repository address is always "git"
    let link = lower.replace("//git@", "//");
    let schemes_and_rests = link.match_indices("://").map(|(at, _)| (&link[..at], &link[at + 3..]));
    for (head, rest) in schemes_and_rests {
        let scheme = head.rsplit(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default();
        if CONNECTIONS.contains(&scheme) {
            return true;
        }
        let authority = rest.split(['/', '?', '#', ',', ';']).next().unwrap_or_default();
        let authority = authority.trim_end_matches(|c: char| !c.is_alphanumeric() && c != ':');
        let port_only = |a: &str| a.starts_with('[') || a.split_once(':').is_none_or(|(_, port)| port.len() <= 5 && port.chars().all(|c| c.is_ascii_digit()));
        if !port_only(authority) {
            return true;
        }
        // "/@name" is a path of many sites; any other "@" ends a login
        let is_path = |at: usize| rest[..at].ends_with('/') && !authority.contains(':') && at > authority.len();
        if rest.match_indices('@').any(|(at, _)| !is_path(at)) {
            return true;
        }
    }
    link.contains("webhook") || link.contains("hooks.slack") || link.contains("%40") || bot_token(&link) || link.split(['/', '?', '&', '=', '#']).any(looks_secret)
}

/// `<digits>:<letters>`, the form of a chat bot's token.
fn bot_token(word: &str) -> bool {
    word.match_indices(':').any(|(at, _)| {
        let digits = word[..at].chars().rev().take_while(char::is_ascii_digit).count();
        let rest = word[at + 1..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).count();
        digits >= 6 && rest >= 10
    })
}

/// Whether the word after the option `name` is no secret: a word of a question, or a public license.
fn is_no_value(name: &str, next: &Word) -> bool {
    ABOUT_OPTIONS.contains(&next.squash.as_str()) || (name.starts_with("licen") && next.parts.first().is_some_and(|p| PUBLIC_LICENSES.contains(&p.as_str())))
}

/// `run —salt x`: an editor made one long dash of the two. In a sentence such a dash stands before a word too, so the
/// value must end the line or come before another option.
fn long_dash_option(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    (1..words.len()).any(|i| {
        let Some(name) = words[i].strip_prefix('—').map(plain_letters) else { return false };
        let Some(value) = words.get(i + 1).map(|w| Word::new(&plain_letters(w), false)) else { return false };
        let ends = words.get(i + 2).is_none_or(|w| w.starts_with(['-', '—']));
        let is_name = name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')) && is_setting(&name);
        ends && is_name && !value.squash.is_empty() && !value.raw.starts_with('-') && !value.raw.ends_with(['-', '?']) && !is_number(&value.raw) && !is_no_value(&name, &value)
    })
}

/// An option of a command that takes a user name or a password.
fn option(words: &[Word], i: usize) -> bool {
    let w = &words[i];
    let program = |w: &Word| w.lower.rsplit(['/', '\\']).next().unwrap_or_default().trim_matches(|c: char| !c.is_ascii_alphanumeric()).trim_end_matches(".exe").to_string();
    if LOGIN_PROGRAMS.contains(&program(w).as_str()) {
        return true;
    }
    let raw = w.raw.trim_start_matches(['"', '\'', '(', '`', '[']);
    // options of Windows programs; "/p:Name=value" of the build tools is a property
    let windows = |name: &str| raw.to_lowercase().strip_prefix(name).is_some_and(|value| !value.is_empty());
    if ["/p:", "/u:", "/user:", "/pass:", "/pwd:", "/password:"].iter().any(|o| windows(o)) {
        return !words[..i].iter().any(|w| ["msbuild", "dotnet"].contains(&program(w).as_str()));
    }
    if raw.starts_with("--") {
        // `--salt x`; `--no-session` switches something off
        let name = raw.trim_start_matches('-');
        // the value may stand in the next line, after a "\\"
        let value = words[i + 1..].iter().find(|n| n.raw != "\\");
        let takes_value = || value.is_some_and(|n| !n.starts_line && !n.raw.starts_with('-') && !n.squash.is_empty() && !is_no_value(name, n)) && !is_number_setting(words, i);
        let sets = !name.starts_with("no-") && !name.contains(['=', '?', ',', ')']) && is_setting(name) && takes_value();
        return sets || w.parts.iter().take(3).any(|p| ["user", "login", "auth", "p", "u"].contains(&p.as_str()));
    }
    let uses = |name: &str| words[..i].iter().any(|w| program(w).starts_with(name));
    let Some(rest) = raw.strip_prefix('-') else { return false };
    let mut chars = rest.chars();
    let (letter, value) = (chars.next().unwrap_or_default(), chars.as_str().trim_end_matches(['"', '\'', ')', ',', '.', '`', ']']));
    let next = words.get(i + 1).map(|n| n.raw.as_str()).unwrap_or_default();
    match letter {
        'a' => uses("redis"),
        'w' | 'W' => uses("ldap"),
        'p' | 'P' | 'u' | 'U' if value.is_empty() => {
            let harmless = match letter {
                'p' => before(words, i) == "mkdir" || uses("cargo") || is_port_map(next),
                'u' => ["push", "sort", "python", "python3"].contains(&before(words, i)),
                _ => false,
            };
            !harmless
        }
        'p' | 'P' | 'u' | 'U' => {
            let known = ["path", "print", "print0", "prune", "perm", "profile", "project", "process", "property", "preset", "update", "upgrade", "utf8", "unique", "url", "uri"];
            // "-plan the trip": a list without a space after its mark
            let list = w.starts_line && value.chars().all(char::is_alphabetic) && !next.is_empty();
            !(list || known.contains(&rest.to_lowercase().as_str()) || is_port_map(value))
        }
        // short options in one word, the last one takes the value: "curl -sSu ali:x"
        _ if (2..=4).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphabetic()) && rest.ends_with(['u', 'U', 'p', 'P']) => {
            let login = next.split_once(':').is_some_and(|(user, pw)| !user.is_empty() && !pw.is_empty()) && !next.contains("://");
            let word = ["cp", "help", "gnu", "cpu", "gpu", "zip", "tcp", "udp", "map", "top", "tmp", "dump", "skip", "step", "menu"].contains(&rest.to_lowercase().as_str());
            let files = ["cp", "tar", "ls", "ps", "sort", "mkdir", "rsync", "scp", "bsdtar", "install", "du", "diff", "grep"].iter().any(|p| words[..i].iter().any(|w| program(w) == *p));
            !next.is_empty() && !next.starts_with('-') && !is_port_map(next) && (login || !(word || files || w.starts_line))
        }
        _ => false,
    }
}

/// `8080:80`, `127.0.0.1:53:53/udp`.
fn is_port_map(value: &str) -> bool {
    let v = value.trim_end_matches("/udp").trim_end_matches("/tcp");
    v.contains(':') && v.split([':', '.', '-']).all(|n| !n.is_empty() && n.len() <= 5 && n.bytes().all(|b| b.is_ascii_digit()))
}

// ------------------------------------------------------------------------------------------------ keys and numbers

/// A text made by a machine: a known start of a key, or a long run of mixed letters and digits.
fn looks_secret(word: &str) -> bool {
    let w = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let lower = w.to_ascii_lowercase();
    // anywhere in the word: `key=<key>`, `"<key>"`, `(<key>)`
    let prefixed = lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).any(|part| {
        KEY_PREFIXES.iter().any(|p| part.strip_prefix(p).is_some_and(|rest| rest.len() >= 16 || (rest.len() >= 6 && rest.chars().any(|c| c.is_ascii_digit()))))
    });
    let runs = || w.split(|c: char| !c.is_ascii_alphanumeric()).filter(|r| !r.is_empty());
    let mixed = |r: &str| r.bytes().any(|b| b.is_ascii_digit()) && r.bytes().any(|b| b.is_ascii_alphabetic());
    // upper and lower case change more often than in a joined name
    let shuffled = |r: &str| r.as_bytes().windows(2).filter(|p| p[0].is_ascii_lowercase() && p[1].is_ascii_uppercase()).count() * 4 >= r.len();
    let random = runs().any(|r| {
        let digits_only = r.bytes().all(|b| b.is_ascii_digit());
        (r.len() >= 16 && (mixed(r) || shuffled(r))) || (r.len() >= 13 && digits_only) || r.len() >= 32
    });
    // a key in groups ("ab12-cd34-..."), but not a path with numbered folders
    let grouped = w.len() >= 19 && !w.contains('/') && runs().filter(|r| r.len() >= 4 && mixed(r)).count() >= 2;
    // the end of an encoded text ("Basic ...==")
    let padded = word.match_indices("==").any(|(at, _)| {
        let run = word[..at].rsplit(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '/'))).next().unwrap_or_default();
        run.len() >= 6 && run.contains(|c: char| c.is_ascii_uppercase()) && run.contains(|c: char| c.is_ascii_lowercase()) && !word[at + 2..].starts_with(|c: char| c.is_alphanumeric())
    });
    prefixed || random || grouped || padded
}

/// A password a person made up: letters, digits and a sign inside one word ("abc4def&3").
fn looks_typed_in(word: &str) -> bool {
    let w = word.trim_matches(|c: char| !c.is_alphanumeric());
    !w.contains("://")
        && w.chars().count() >= 8
        && w.chars().any(|c| "!#$%^&*".contains(c))
        && w.chars().any(char::is_alphabetic)
        && w.chars().any(|c| c.is_ascii_digit())
}

/// A long number near a word for an identity, tax or passport number ("TC no ...", "passport U...").
fn identity_number(words: &[Word], i: usize) -> bool {
    let digits = words[i]
        .raw
        .split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .map(|piece| {
            // a passport has a letter or two in front; "123-45-6789" is one number, a date is not
            let number = piece.trim_start_matches(|c: char| c.is_ascii_alphabetic());
            let grouped = number.split('-').map(str::len).eq([3, 2, 4]);
            let is_number = piece.len() - number.len() <= 2 && number.bytes().all(|b| b.is_ascii_digit() || (grouped && b == b'-'));
            if is_number { number.bytes().filter(u8::is_ascii_digit).count() } else { 0 }
        })
        .max()
        .unwrap_or(0);
    let near = |names: &[&str]| {
        let around = &words[i.saturating_sub(3)..(i + 4).min(words.len())];
        around.iter().any(|w| names.contains(&w.squash.as_str()) || w.parts.iter().any(|p| names.contains(&p.as_str())) || (names.contains(&"numara") && w.squash.starts_with("numara")))
    };
    (digits >= 7 && near(&["passport", "pasaport", "pasaportum", "vergi", "ssn", "social", "routing", "acct"])) || (digits >= 11 && near(&["tc", "tckn", "no", "nolu", "number", "numara", "kimlik", "id"]))
}

/// A payment card number, whatever stands between its groups (also a line break) and whatever follows it.
fn card_number(text: &str) -> bool {
    // runs of digit groups with no letter and at most five signs between them
    let mut chains: Vec<Vec<String>> = vec![Vec::new()];
    let mut between = 0;
    for c in text.chars() {
        let chain = chains.last_mut().expect("never empty");
        if c.is_ascii_digit() {
            match chain.last_mut() {
                Some(group) if between == 0 => group.push(c),
                _ => chain.push(c.to_string()),
            }
            between = 0;
        } else {
            between += 1;
            if (c.is_alphanumeric() || between > 5) && !chain.is_empty() {
                chains.push(Vec::new());
            }
        }
    }
    chains.iter().any(|chain| {
        (0..chain.len()).any(|from| {
            let digits = |to: usize| chain[from..to].iter().map(String::len).sum::<usize>();
            (from + 1..=chain.len()).take_while(|to| digits(*to) <= 19).any(|to| digits(to) >= 13 && is_card(&chain[from..to]))
        })
    })
}

fn is_card(groups: &[String]) -> bool {
    let lens: Vec<usize> = groups.iter().map(String::len).collect();
    // years, and round numbers ("1000, 2000, 3000, 4000")
    if groups.iter().all(|g| g.len() == 4 && (g.starts_with("19") || g.starts_with("20"))) || groups.iter().all(|g| g.len() <= 4 && g.ends_with("00")) {
        return false;
    }
    let usual = matches!(lens[..], [4, 4, 4, 4] | [4, 4, 4, 4, 1..=3] | [4, 6, 4 | 5]);
    let (last, first) = lens.split_last().expect("at least one group");
    let even = first.iter().all(|l| *l >= 4) || (*last <= 2 && first.iter().all(|l| l == last) && groups[0].starts_with(['3', '4', '5', '6']));
    usual || (even && check_digit_fits(&groups.concat()))
}

/// The check digit every card number ends with.
fn check_digit_fits(digits: &str) -> bool {
    let sum: u32 = digits
        .bytes()
        .rev()
        .enumerate()
        .map(|(i, b)| {
            let d = u32::from(b - b'0') * if i % 2 == 1 { 2 } else { 1 };
            if d > 9 { d - 9 } else { d }
        })
        .sum();
    sum % 10 == 0
}

/// An IBAN in one piece or in groups, in upper or lower case. `lower`: the text in lower case.
fn account_number(lower: &str) -> bool {
    let tokens: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).collect();
    let digits = |t: &str| t.bytes().filter(u8::is_ascii_digit).count();
    (0..tokens.len()).any(|i| {
        let b = tokens[i].as_bytes();
        if b.len() < 4 || !b[..2].iter().all(u8::is_ascii_alphabetic) || !b[2..4].iter().all(u8::is_ascii_digit) || !tokens[i].is_ascii() {
            return false;
        }
        let (mut len, mut numbers) = (b.len(), digits(tokens[i]));
        let mut next = i + 1;
        loop {
            if (15..=34).contains(&len) && numbers >= 10 {
                return true;
            }
            let Some(t) = tokens.get(next).filter(|t| t.is_ascii() && len <= 34) else { return false };
            let bank = next == i + 1 && t.len() == 4 && digits(t) == 0;
            if !(bank || digits(t) == t.len() || (t.len() <= 4 && digits(t) > 0)) {
                return false;
            }
            len += t.len();
            numbers += digits(t);
            next += 1;
        }
    })
}
