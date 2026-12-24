//! The name of a new chat: its first user message, cut to one short line. No model is asked for it.
//!
//! A message that shows any sign of a secret gives no title at all. Where a password ends in a sentence or a command
//! cannot be known, so nothing is cut out: the chat keeps its neutral name until a message without such a sign comes. A
//! missing title is a small harm, a password in the chat list is not, so the list of signs is generous.

use pm_remote_proto::names::clean_name;
use pm_types::*;

use crate::Engine;

mod signs;

/// Longest title made from a message (characters), without the number that tells equal ones apart.
const MAX_TITLE_CHARS: usize = 60;
/// Only the start of a long message is read.
const MAX_READ_CHARS: usize = 4000;

/// After a message with a sign of a secret, only a message of this many words is a title: a shorter one may be the
/// secret itself.
const SENTENCE_WORDS: usize = 4;
/// What a fork and a `/newtask` add to the name of the chat they come from, in both languages ("(fork 2)").
const COPY_WORDS: [&str; 4] = ["fork", "çatal", "continued", "devamı"];

/// A chat nobody has named yet. Only what the program writes counts: the name [`Engine::create_session`] gives, also as
/// a fork or a `/newtask` of such a chat has it, in the language of the window. A chat the user called "Untitled" keeps
/// that name, and so does one called "Yeni sohbet": without a mark behind it nobody but the user writes that.
fn is_placeholder(title: &str) -> bool {
    let whole = title.trim();
    let mut title = whole;
    while let Some(of) = copied_from(title) {
        title = of;
    }
    matches!(title, "" | "New chat") || (title == "Yeni sohbet" && title != whole)
}

/// The name of the chat that goes on with the one called `title` (`/newtask`), all of it in one language.
pub(crate) fn continued_title(title: &str, turkish: bool) -> String {
    let of = match (is_placeholder(title), turkish) {
        (true, true) => "Yeni sohbet",
        (true, false) => "New chat",
        _ => title,
    };
    format!("{of} ({})", if turkish { "devamı" } else { "continued" })
}

/// "X (fork)", "X (çatal 2)", "X (continued)" -> "X".
fn copied_from(title: &str) -> Option<&str> {
    let (of, mark) = title.strip_suffix(')')?.rsplit_once(" (")?;
    let word = match mark.split_once(' ') {
        Some((word, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => word,
        Some(_) => return None,
        None => mark,
    };
    COPY_WORDS.contains(&word).then_some(of)
}

impl Engine {
    /// Name a chat that has no name yet after its first user message with words in it and no sign of a secret. A name the
    /// user gave is kept: the check and the write are one step.
    pub(crate) async fn title_from_first_message(&self, session_id: &str) {
        match self.load_session(session_id).await {
            Ok(s) if matches!(s.kind, SessionKind::Chat | SessionKind::SubChat | SessionKind::Compare) && is_placeholder(&s.title) => {}
            _ => return,
        }
        let Ok(msgs) = self.deps.store.list_messages(session_id).await else { return };
        let Some(base) = title_of_chat(msgs.iter().filter(|m| m.role == Role::User).map(|m| m.text())) else { return };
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

/// What a message gives for a title.
#[derive(Debug, PartialEq)]
enum Read {
    Title(String),
    /// No words in it (only an image, only signs).
    Empty,
    /// It shows a sign of a secret.
    Secret,
}

/// The title of a chat or a run that starts with `text`: one line of at most 60 characters, cut between words, without
/// hidden characters. `None` when there are no words in it or when it shows any sign of a secret (the name of one in
/// English or Turkish, a login in a link or a command, a text that looks like a key, a card or an account number). The
/// caller then uses a neutral name; it must not fall back to the text.
pub fn safe_title(text: &str) -> Option<String> {
    match read(text) {
        Read::Title(t) => Some(t),
        Read::Empty | Read::Secret => None,
    }
}

/// The title from the user messages of a chat, first to last.
fn title_of_chat(texts: impl Iterator<Item = String>) -> Option<String> {
    let mut after_secret = false;
    for text in texts {
        // The brief of `/newtask` is not the user's own message. A model wrote it about a chat that could not be named,
        // so it may repeat the secret.
        if text.starts_with(crate::slash::HANDOFF_PREFIX) {
            after_secret = true;
            continue;
        }
        let text = without_command(&text);
        match read(text) {
            Read::Secret => after_secret = true,
            Read::Empty => {}
            // "my password is", then "wait", then the password: short messages never end the wait
            Read::Title(_) if after_secret && !is_sentence(text) => {}
            Read::Title(t) => return Some(t),
        }
    }
    None
}

/// Whether a message is clearly more than a password: enough words, and not all of one length (a key in groups).
fn is_sentence(text: &str) -> bool {
    let lens: Vec<usize> = text.split_whitespace().filter(|w| w.chars().any(char::is_alphabetic)).map(|w| w.chars().count()).collect();
    lens.len() >= SENTENCE_WORDS && lens.iter().any(|l| *l != lens[0])
}

/// A `/council` question and a `/team` task are stored with the command in front of them.
fn without_command(text: &str) -> &str {
    let team = || text.strip_prefix("[Team: ").and_then(|t| t.split_once("] ")).filter(|(mode, _)| mode.chars().all(char::is_alphanumeric)).map(|(_, task)| task);
    text.strip_prefix(crate::slash::COUNCIL_PREFIX).or_else(team).unwrap_or(text)
}

fn read(text: &str) -> Read {
    let start: String = text.chars().take(MAX_READ_CHARS).collect();
    let lines: Vec<String> = start
        .replace("\r\n", "\n")
        .split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
        .filter_map(|line| {
            let line: String = line.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
            // hidden characters go first: one inside a key must not keep the key from being seen
            clean_name(&line, MAX_READ_CHARS)
        })
        .collect();
    if signs::any(&lines) {
        return Read::Secret;
    }
    // the marks of a heading, a list, a quote or a code block are no words
    let words: Vec<&str> = lines.iter().flat_map(|l| l.split_whitespace()).map(public_link).skip_while(|w| w.chars().all(|c| "#>*-`~".contains(c))).collect();
    if !words.iter().any(|w| w.chars().any(|c| c.is_alphanumeric() || !c.is_ascii())) {
        return Read::Empty;
    }
    clean_name(&cut(&words.join(" ")), MAX_TITLE_CHARS).map_or(Read::Empty, Read::Title)
}

/// A link without its parameters; any other word as it is.
fn public_link(word: &str) -> &str {
    if word.contains("://") { word.split(['?', '#']).next().unwrap_or(word) } else { word }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> String {
        safe_title(s).unwrap_or_default()
    }

    fn gives_none<S: AsRef<str>>(messages: impl IntoIterator<Item = S>) {
        let shown: Vec<String> = messages.into_iter().filter(|m| read(m.as_ref()) != Read::Secret).map(|m| m.as_ref().to_string()).collect();
        assert!(shown.is_empty(), "no sign seen in: {shown:#?}");
    }

    #[test]
    fn a_title_is_one_short_line_cut_between_words() {
        assert_eq!(t("  Plan a trip\n to  Izmir\t"), "Plan a trip to Izmir");
        assert_eq!(t("## Notes\n- one"), "Notes - one");
        assert_eq!(t("Türkçe bir başlık: çok güzel 👨\u{200D}👩\u{200D}👧"), "Türkçe bir başlık: çok güzel 👨\u{200D}👩\u{200D}👧");
        let long = t("Please explain how the borrow checker of Rust decides when a reference is still alive");
        assert_eq!(long, "Please explain how the borrow checker of Rust decides when…");
        assert_eq!(t(&"ж".repeat(500)).chars().count(), MAX_TITLE_CHARS);
        // a message that just fits is not cut
        let fits = format!("{}final", "word ".repeat(11));
        assert_eq!(fits.len(), MAX_TITLE_CHARS);
        assert_eq!(t(&fits), fits);
        assert_eq!(t(&format!("{fits}s")), format!("{}…", ["word"; 11].join(" ")));
        assert_eq!(t("Read https://example.com/docs?page=2#top now"), "Read https://example.com/docs now");
    }

    #[test]
    fn the_name_rule_holds() {
        assert_eq!(t("\u{202E}gnp.exe\u{202C} a\u{200B}b\0c"), "gnp.exe abc");
        for empty in ["\u{200B}\u{2060}", "", "```"] {
            assert_eq!(read(empty), Read::Empty, "{empty:?}");
        }
        assert_eq!(t("👍"), "👍");
    }

    // built from pieces everywhere below: no text here may look like a real key, card or account number
    const CARD: [&str; 4] = ["4111", "1111", "1111", "1111"];
    const IBAN: [&str; 7] = ["TR33", "0006", "1005", "1978", "6457", "8413", "26"];

    #[test]
    fn a_text_that_looks_like_a_key_gives_no_title() {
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
            ["AbCdEf", "GhIjKl", "MnOp"].concat(),
            ["YWxpOnN3", "b3Jk", "=="].concat(),
        ];
        for k in &keys {
            gives_none([k.clone(), format!("use {k} please"), format!("use \"{k}\", please"), format!("use X={k} please"), format!("use https://example.com/{k} please"), format!("use https://example.com/a?x={k} please")]);
        }
        gives_none([format!("fix {}{} abc", "-----BEGIN", " PRIVATE KEY-----"), "use abc4def&3 there".into()]);
    }

    #[test]
    fn the_name_of_a_secret_gives_no_title() {
        gives_none([
            "my password is hunter2 ok",
            "password: swordfish help",
            "PASSWORD=swordfish run it",
            "Authorization: Bearer swordfish fails",
            "My password is correct horse. How do I change it?",
            "password:\nswordfish\n\nPlan a trip",
            "Password\nswordfish",
            "my pass is swordfish",
            "pass: swordfish",
            "change the pass swordfish",
            "my token swordfish",
            "token for the server: swordfish",
            "passcode 4821",
            "PIN: 4821",
            "my pin 4821",
            "set DB_PASS=swordfish now",
            "Cookie: session=swordfish",
            "send session=swordfish",
            "Server=db;Password=swordfish;x",
            "{\"password\":\"swordfish\"}",
            "password: “sword. fish cat” help. Then rest",
            "p@ssw0rd swordfish",
            "the key is swordfish",
            "Passwort: swordfish",
            // the forms of QA14-C 2: joined names, endings, tags, pairs
            "clientSecret: swordfish",
            "{\"clientSecret\": \"swordfish\"}",
            "webhookSecret=swordfish",
            "signingKey: swordfish",
            "masterKey=swordfish",
            "AccountKey=swordfish",
            "client_secret swordfish",
            "TOKEN2=swordfish",
            "SECRET_2=swordfish",
            "GITHUB_TOKEN_OLD=swordfish",
            "<password>swordfish</password>",
            "username/password admin/swordfish",
            "try admin/swordfish",
            "password(swordfish)",
            "password,swordfish",
            // QA14-C 4: the value on the next line
            "my password is below:\nswordfish",
            "here is the password for the office:\nswordfish",
            // QA14-C 6: before the name, after a stop, other names
            "is swordfish a good password?",
            "swordfish is my new password",
            "swordfish is our office password",
            "use swordfish for the password",
            "here is my wifi password. swordfish",
            "Wifi password... swordfish",
            "login details: ali swordfish",
            "mnemonic: sword fish cat",
            "recovery phrase sword fish cat",
            "psk=swordfish",
            "WIFI:S:home;T:WPA;P:swordfish;;",
            "pwd swordfish",
            "my code is 482913",
            "log in as ali with swordfish",
            "user: ali, swordfish",
            "basic auth ali:swordfish",
        ]);
    }

    #[test]
    fn the_name_of_a_secret_in_turkish_gives_no_title() {
        gives_none([
            "ŞİFREM kedi123 olsun",
            "ŞİFREM: kedibalık yardım et",
            "ŞİFRE=kedibalık",
            "SİFRE: kedibalık",
            "SIFRE: kedibalık",
            "WİFİ ŞİFRESİ kedibalık",
            "ANAHTARI: kedibalık",
            "API ANAHTARI: kedibalık",
            "api anahtarı kedibalık",
            "ANAHTARIM kedibalık",
            "TOKENI: kedibalık",
            "TOKENİM: kedibalık",
            "token'ım kedibalık",
            "PİN: kedibalık",
            "PAROLA: kedibalık",
            // the marks typed as characters of their own, and wide letters
            "S\u{327}I\u{307}FRE: kedibalık",
            "s\u{327}ifrem kedibalık",
            "ｐａｓｓｗｏｒｄ： swordfish",
            // QA14-C 2, 4 and 6
            "kullanıcı adı/şifre ali/kedibalık",
            "şifre-kedibalık",
            "wifi şifresi şu\nkedibalık",
            "Şifrem aşağıda\nkedibalık",
            "API anahtarım bu:\nkedibalık",
            "Şifrem… kedibalık",
            "kedibalık şifrem",
            "giriş bilgilerim: ali kedibalık",
            "GİRİŞ BİLGİLERİM ali kedibalık",
            "kimlik bilgileri: ali kedibalık",
            "kurtarma kelimelerim: kedi balık kuş",
            "2FA kodum 482913",
            "onay kodu kedibalık",
            "kodum 482913",
            "kullanıcı adım ali, kedibalık",
            "giriş yap: ali kedibalık",
            "kart no 4111",
        ]);
    }

    /// QA15-C 2: an everyday word in the name of a setting does not make it harmless.
    #[test]
    fn a_setting_named_like_a_secret_gives_no_title() {
        gives_none([
            "PRIMARY_KEY=swordfish",
            "COSMOS_PRIMARY_KEY=swordfish run it",
            "COSMOS_PRIMARY_KEY = swordfish",
            "primaryKey: swordfish",
            "primaryKey: swordfish does not work",
            "{\"primaryKey\": \"swordfish\", \"a\": 1}",
            "INNGEST_EVENT_KEY=swordfish",
            "eventKey=swordfish",
            "CACHE_KEY=swordfish",
            "SORT_KEY=swordfish",
            "keyValue: swordfish",
            "PHPSESSID=swordfish",
            "sess=swordfish",
            "csrf=swordfish",
            "xsrf: swordfish",
            "salt=swordfish",
            "SALT: swordfish",
            "APP_SALT=swordfish",
            "nonce=swordfish",
            "LICENSE=swordfish",
            "DSN=ali/swordfish",
            "DATABASE_URL=ali/swordfish",
            "OPENAI_API=swordfish",
            "WEBHOOK=swordfish",
            "SMTP_AUTH swordfish",
            "Signature: swordfish",
            "code: swordfish",
            "kod: kedibalık",
            "lisans: kedibalık",
            "LİSANS=kedibalık",
            "oturum=kedibalık",
            "jeton: kedibalık",
            "BİRİNCİL_ANAHTAR=kedibalık",
        ]);
    }

    /// QA16-C 1: whatever stands between the name of a setting and its value.
    #[test]
    fn a_setting_in_any_notation_gives_no_title() {
        for name in ["salt", "sess", "csrf", "nonce", "dsn", "license", "lisans", "oturum", "auth", "key", "token", "pass"] {
            let upper = name.to_uppercase();
            gives_none([
                format!("{upper} ?= swordfish"),
                format!("{upper}?=swordfish"),
                format!("{upper} += swordfish"),
                format!("app.{name}.value=swordfish"),
                format!("{name}[id]=swordfish"),
                format!("config[\"{name}\"][\"v\"]=\"swordfish\""),
                format!("<{name}>=swordfish"),
                format!("let {name}: string = \"swordfish\""),
                format!("{name}: str = \"swordfish\""),
                format!("let {name}: &str = \"swordfish\";"),
                format!("{{\"{name}\" : \"swordfish\", \"n\" : 10}}"),
                format!("{{'{name}' : 'swordfish', 'n' : 10}}"),
                format!("{{ {name}: \"swordfish\", n: 10 }}"),
                format!("{name}: \"swordfish\", n: 10"),
                format!("{name}: swordfish # prod"),
                format!("{name}: 'swordfish' // do not share"),
                format!("fix this config: {name}: swordfish, port: 80"),
                format!("X-{name}: swordfish header fails"),
            ]);
        }
        gives_none([
            "salt : string = \"swordfish\"",
            "let salt: Option<&'static str> = Some(\"swordfish\");",
            "salt: Optional[str] = \"swordfish\"",
            "salt: dict[str, str] = \"swordfish\"",
            "let salt: string | null = \"swordfish\"",
            "var salt string = \"swordfish\"",
            "val salt: String = \"swordfish\"",
            "def f(a: int = 1, salt: str = \"swordfish\")",
            "class A { salt?: string = \"swordfish\" }",
            "$app->salt->value = \"swordfish\"",
            "App::salt::value = swordfish",
            "app.salt.value = swordfish fish",
            "app.salt.value: swordfish",
            "SALT ??= swordfish",
            "salt ||= \"swordfish\"",
            "SALT := swordfish fish",
            "{ n: 10, salt: swordfish }",
            "{ salt: sword fish, n: 10 }",
            "salt: \"sword fish\", n : 10",
            "salt: \"sword fish\" # prod",
            "salt: swordfish; port: 80",
            "{ \"salt\" : { \"value\" : \"swordfish\", \"n\" : 1 } }",
            "API ?= swordfish",
            "salt[0] = swordfish",
            "settings['salt']['v'] = 'swordfish'",
            "salt: swordfish /* prod */",
        ]);
    }

    /// QA17-C 1: text after a quoted value, other quotation marks, objects, `--` and `;` before a comment.
    #[test]
    fn a_setting_with_text_around_its_value_gives_no_title() {
        for name in ["salt", "sess", "csrf", "nonce", "dsn", "license", "lisans", "oturum", "auth", "key", "token", "pass"] {
            gives_none([
                format!("{name}: \"swordfish\" does not work"),
                format!("{name}: 'swordfish' is rejected, why?"),
                format!("{name}: \"sword fish\" does not work"),
                format!("{name}: “swordfish” does not work"),
                format!("app.{name}: \"swordfish\" fails on start"),
                format!("curl -d \"{{\\\"{name}\\\":\\\"swordfish\\\"}}\" h.invalid fails"),
                format!("\"{{\\\"{name}\\\": \\\"swordfish\\\"}}\""),
                format!("«{name}»: swordfish"),
                format!("“{name}”: swordfish is what I use"),
                format!("‘{name}’: swordfish is what I use"),
                format!("&quot;{name}&quot;: &quot;swordfish&quot;"),
                format!("{name}: {{ value: swordfish }}"),
                format!("{name}: {{ value: \"swordfish\" }}"),
                format!("{name}: {{\"id\": \"swordfish\"}}"),
                format!("{name}: {{ rounds: 10, value: \"swordfish\" }} fails"),
                format!("{name}:\n  value: swordfish"),
                format!("{name}:\n  rounds: 10\n  value: swordfish\nport: 80"),
                format!("{name}: swordfish -- prod"),
                format!("{name}: swordfish ;prod"),
            ]);
        }
        gives_none(["Session: \"swordfish\" does not work", "Lisans: \"kedibalık\" çalışmıyor", "Session: { id: swordfish }"]);
    }

    /// QA17-C, notes: the general parts.
    #[test]
    fn a_setting_beside_an_arrow_in_a_call_an_option_or_a_tag_gives_no_title() {
        for name in ["salt", "sess", "csrf", "nonce", "dsn", "license", "lisans", "oturum", "auth", "key", "token", "pass"] {
            gives_none([
                format!("{name} -> swordfish"),
                format!("{name} → swordfish"),
                format!("{name} <- \"swordfish\""),
                format!("{name}<-\"swordfish\" fails"),
                format!("{name} => swordfish"),
                format!("config.set(\"{name}\", \"swordfish\")"),
                format!("setItem('{name}','swordfish') fails"),
                format!("(\"{name}\", \"swordfish\")"),
                format!("run --{name} swordfish"),
                format!("run --app-{name} swordfish now"),
                format!("<{name}>swordfish</{name}>"),
                format!("<app><{name}>\nsword fish\n</{name}></app>"),
                format!("{name} ﹦ swordfish"),
            ]);
        }
    }

    /// The forms with a sign from the notes of QA16-C.
    #[test]
    fn other_names_with_one_value_give_no_title() {
        gives_none(["hash: swordfish", "OPENAI=swordfish", "GROQ = swordfish", "mdp: swordfish", "clave: swordfish", "recovery: swordfish", "kurtarma: kedibalık"]);
    }

    #[test]
    fn a_long_line_of_signs_is_read_quickly() {
        let start = std::time::Instant::now();
        for piece in ["a:b=", "a:b= ", "{ salt: ", "a.b[c]= ", "::=", "let x: y ", "salt: { a: ", "salt: {a:1 ", "salt:\na: b c\n", "salt -> a b ", "(\"salt\", ", "</salt>", "a</salt>", "salt: \"", "\\\"", "user_id ", "user.id", "\"key\", ", "max_tokens: ", "—salt "] {
            read(&piece.repeat(MAX_READ_CHARS));
        }
        // far above what it needs, also on a slow machine
        assert!(start.elapsed() < std::time::Duration::from_secs(20));
    }

    /// QA16-C: 60 ordinary messages, then sentences and code close to the rules for settings.
    #[test]
    fn ordinary_messages_near_the_setting_rules_keep_their_words() {
        for s in [
            "Write a farewell email to my team",
            "How long should I boil an egg?",
            "Plan a budget weekend in Prague",
            "Explain recursion with a simple example",
            "What are the symptoms of a cold?",
            "Suggest a name for my grey kitten",
            "Rewrite this paragraph in a friendlier tone",
            "Why is the sky blue at noon?",
            "Make a packing list for a ski trip",
            "Debug: TypeError undefined is not a function",
            "Compare Postgres and SQLite for a small app",
            "Write unit tests for my date parser",
            "Can you help me learn Spanish verbs?",
            "What does HTTP status code 404 mean?",
            "Convert 3 cups of flour to grams",
            "Give me a 20 minute yoga routine",
            "Session notes: what we discussed on Monday",
            "Summarise https://example.invalid/blog/rust-traits for me",
            "Author biography for my new novel",
            "How do I change the oil in my car?",
            "Error code: 1045 when I start MySQL",
            "git rebase or merge, which is cleaner?",
            "Meeting at 10:30 with Anna, draft an agenda",
            "npm install fails with ERESOLVE",
            "Create a keyboard layout for left handed users",
            "Tell me a joke about penguins",
            "Is a passive house worth the money?",
            "User story: as a teacher I want to grade faster",
            "Best books about the Roman Empire",
            "Draw an ASCII cat",
            "Yarın için hızlı bir kahvaltı öner",
            "Bilgisayarım neden yavaşladı?",
            "Kızıma uyku masalı yaz",
            "İstanbul Ankara arası kaç kilometre?",
            "Rust öğrenmek için nereden başlamalıyım?",
            "Sunumum için üç ana başlık bul",
            "Bu metni İngilizceye çevir: hava çok güzel",
            "Düğün konuşması yazmama yardım et",
            "Docker nedir, kısaca anlat",
            "Haftalık yemek listesi hazırla",
            "Ev arkadaşı arıyorum, ilan yaz",
            "Müşteriye nazik bir özür e-postası yaz",
            "JavaScript dizisini nasıl sıralarım?",
            "Hata: dosya bulunamadı ne demek?",
            "Çiçeklerim neden soluyor?",
            "Kitap kulübü için soru hazırla",
            "Yüzde 18 KDV nasıl hesaplanır?",
            "Spor salonuna başlamak istiyorum",
            "Fransa Devrimi neden başladı?",
            "Bana bir bilmece sor",
            "CSV dosyasını Excel ile aç",
            "Toplantı notlarını özetle",
            "Kapadokya balon turu için öneriler",
            "Kış lastiği ne zaman takılır?",
            "SQL ile en çok satan ürünü bul",
            "Bisiklet mi scooter mı almalıyım?",
            "Türkçe klavye kısayolları listesi",
            "Eski telefonumu nasıl satarım?",
            "Gitar akorlarını öğret",
            "Saat 09:15 trenine yetişir miyim?",
            "Write a thank you note to my neighbour",
            "What is the capital of Australia?",
            "Refactor this React component into hooks",
            "Why does my bread not rise?",
            "Explain quantum entanglement like I am ten",
            "Draft a cover letter for a data analyst job",
            "Translate \"good morning\" into Japanese",
            "Give me 5 dinner ideas with lentils",
            "How do I center a div in CSS?",
            "Compare electric and hybrid cars in 2026",
            "Summarize the French Revolution in 200 words",
            "What is the best way to learn piano?",
            "Convert 72 fahrenheit to celsius",
            "Create a workout plan for 3 days a week",
            "Fix the off by one error in my loop",
            "Which laptop should I buy for video editing?",
            "Write a haiku about winter rain",
            "How much water should a cactus get?",
            "Docker compose file for postgres and redis",
            "Difference between TCP and UDP",
            "Name ideas for a coffee shop",
            "Rename all .jpeg files to .jpg with bash",
            "My flight is at 07:45 on 12 March, what should I pack?",
            "Turn this table into JSON: a,b,c",
            "Bana kısa bir masal anlat",
            "Python ile basit bir hesap makinesi yaz",
            "Evde yoğurt nasıl yapılır?",
            "Ankara mı İstanbul mu, hangisi daha pahalı?",
            "Osmanlı tarihini 10 maddede özetle",
            "İngilizce özgeçmiş hazırlamama yardım et",
            "Bu cümleyi daha resmi yaz: yarın gelemem",
            "Çocuklar için 5 bilim deneyi öner",
            "Kedim neden sürekli miyavlıyor?",
            "React ile Vue arasındaki farklar neler?",
            "Bahçeme hangi çiçekleri ekmeliyim?",
            "Annem için doğum günü mesajı yaz",
            "Koşuya yeni başlayanlar için plan",
            "Excel'de iki sütunu nasıl birleştiririm?",
            "15 Mart 2026 hangi güne denk geliyor?",
            "Balıkesir'de gezilecek yerler",
            "Session: plan the week",
            "Session: \"Rust for beginners\" by Anna",
            "Session (Monday): plan the week",
            "src/auth.rs: fix the login bug",
            "auth.rs:42 does not compile",
            "session.test.ts: fix it",
            "auth.example.com:8080 is down",
            "auth.example.com: is it down?",
            "if salt.length >= 16 is it safe?",
            "Why is session.count != 3 here?",
            "session.start: what does it do in PHP?",
            "Recovery: how long after a marathon?",
            "Hash: how does a hash table work?",
            "Commit hash: abc1234",
            "MDP: explain it with a small example",
            "Palabras clave: rust",
            "Kurtarma: diski nasıl geri getiririm?",
            "OPENAI=true turns it on, why?",
            "AWS = what does it stand for?",
            "openai=good or bad?",
            "Let x: number = 5 and explain it",
            "const total: number = 10; what is wrong?",
            "What does x += 1 do in C?",
            "Author: \"Dune\" is by whom?",
            "Oturum: haftayı planla",
            "Lisans: hangi bölümü seçmeliyim?",
            "Set margin.top = 5 in my CSS",
            "Use CC ?= gcc in the Makefile",
            "{ name: \"Ali\", n: 10 } is this JSON?",
            "for item in items: total += item",
            "Session: rust; tauri and more",
            "Agenda: intro, session: rust, end",
        ] {
            // a longer one is cut between words
            let title = t(s);
            assert!(title == s || title.strip_suffix('…').is_some_and(|head| s.starts_with(head)), "{s:?} -> {title:?}");
        }
    }

    /// Sentences and code close to the rules of QA17-C.
    #[test]
    fn ordinary_messages_near_quotes_arrows_and_tags_keep_their_words() {
        for s in [
            "Session: rust -- the basics",
            "Session: rust — the basics",
            "Oturum: \"Rust ile oyun\" kimin?",
            "Session:\nTopic: Rust",
            "session -> what comes next in the flow?",
            "state machine: idle -> auth -> ready",
            "What does session->get() return?",
            "Why <AuthProvider><App/></AuthProvider> renders twice?",
            "<AuthContext.Provider>{children}</AuthContext.Provider> explain",
            "what does --session do?",
            "tmux new --session fails",
            "npm init --license MIT",
            "claude --no-session-persistence works?",
            "What does session: { secure: true, maxAge: 60 } do?",
            "str.replace(\"a\", \"b\") in JS",
            "Map<String, Session> -> List<Session> in Java",
            "He said “hello” to me",
            "«Bonjour» means what?",
        ] {
            let (title, whole) = (t(s), s.replace('\n', " "));
            assert!(title == whole || title.strip_suffix('…').is_some_and(|head| whole.starts_with(head)), "{s:?} -> {title:?}");
        }
    }

    /// QA17-C: 120 ordinary messages of developers and of an office. The nine in the first list have no title today, mostly
    /// because of the word "key"; one that gets a title moves to the second list.
    #[test]
    fn at_most_nine_of_120_ordinary_messages_have_no_title() {
        gives_none([
            "My nginx returns 502 for location /api, here is the block: proxy_pass http://127.0.0.1:3000;",
            "const session = await getSession() returns null in Next.js, why?",
            "Sort a dict by key in Python",
            "How do I iterate over keys and values of a Map in Rust?",
            "Sözlükte anahtar yoksa varsayılan değer nasıl dönerim?",
            "=VLOOKUP(B2;Sheet2!A:C;3;FALSE) gives #N/A",
            "Answer key for a 10 question history quiz",
            "=DÜŞEYARA(B2;Sayfa2!A:C;3;YANLIŞ) hata veriyor",
            "Sınav cevap anahtarı şablonu hazırla",
        ]);
        for s in [
            "Why does `const x = arr.map(i => i * 2)` return undefined values?",
            "TypeError: Cannot read properties of undefined (reading 'map')",
            "What does the := operator do in Go?",
            "for (let i = 0; i < keys.length; i++) is this loop fine?",
            "src/components/Header.tsx: the menu flickers on resize",
            "In Python, is `if x == None:` wrong?",
            "error[E0382]: borrow of moved value: `config`",
            "How do I set NODE_ENV=production in a Dockerfile?",
            "Refactor crates/server/src/session.rs so the parser is separate",
            "Fix the failing test in tests/auth.test.ts",
            "interface Props { title: string; onClose: () => void } how do I make title optional?",
            "SELECT * FROM orders WHERE status = 'open' is slow, which index helps?",
            "What is the difference between let x: any and let x: unknown in TypeScript?",
            "git push fails: remote rejected (pre-receive hook declined)",
            "Where should I put the primary key in this table: orders(id, customer_id, total)?",
            "npm ERR! code ELIFECYCLE when I run npm run build",
            "Which environment variables does docker compose read by default?",
            "Explain this regex: ^[a-z0-9_-]{3,16}$",
            "app.config.timeout = 30 has no effect, what am I missing?",
            "java.lang.NullPointerException at com.acme.Main.run(Main.java:42)",
            "Add a dark mode toggle to settings.html: button in the top right",
            "Write a GitHub Action that runs cargo test on push",
            "What does export PATH=\"$HOME/bin:$PATH\" do?",
            "How can I log out a user after 30 minutes of inactivity in Django?",
            "width: 100% overflows its parent div, box-sizing: border-box did not help",
            "TODO: split utils.py into smaller modules",
            "Python'da `x = [i for i in range(10)]` ne yapar?",
            "Hata: ModuleNotFoundError: No module named 'requests'",
            "src/pages/index.tsx dosyasında: sayfa iki kez yükleniyor",
            "Rust'ta let mut x = 5 ile let x = 5 farkı nedir?",
            "docker-compose.yml içinde ports: \"8080:80\" ne demek?",
            "NullReferenceException: Object reference not set, nasıl çözerim?",
            "SELECT count(*) FROM siparis WHERE durum = 1 neden yavaş?",
            "React useEffect içinde fetch neden iki kez çalışıyor?",
            "Kullanıcı tablosuna yeni sütun ekleyen bir migration yaz",
            "Oturum yönetimi için hangi kütüphaneyi önerirsin?",
            "git merge sonrası çakışma: src/app.js içinde iki sürüm var",
            "config.json dosyasında debug: true yaptım ama log gelmiyor",
            "Bu fonksiyonu açıkla: def topla(a, b=2): return a + b",
            "CSS'te display: flex ile ortalama nasıl yapılır?",
            "JAVA_HOME değişkenini macOS'ta nasıl ayarlarım?",
            "Lisans: MIT mi Apache mi seçmeliyim?",
            "Flutter'da setState() ile Provider farkı nedir?",
            "npm run dev çalışmıyor: port 3000 is already in use",
            "if (a = b) yazmak neden hata vermiyor?",
            "Kodumu gözden geçir: for i in range(len(liste)): print(liste[i])",
            "API yanıtı 404 dönüyor: /api/v1/urunler",
            "Typescript type Durum = 'acik' | 'kapali' nasıl genişletilir?",
            "Excel makrosu: A sütunundaki boş satırları sil",
            "Pandas df[df[\"yas\"] > 30] ifadesi ne döndürür?",
            "Giriş ekranı için basit bir HTML formu yaz",
            ".env dosyası git'e neden eklenmemeli?",
            "tsconfig.json: strict true olunca 200 hata çıktı",
            "Linux'ta chmod 755 ile 644 arasındaki fark ne?",
            "İki tarihi karşılaştıran bir SQL sorgusu yaz: baslangic <= bitis",
            "Shopping list: milk, eggs, bread, olive oil, 2 lemons",
            "Meeting notes 12 May: budget approved, Anna hires two people, next call Friday",
            "Agenda: 1) hiring 2) office move 3) Q3 goals",
            "Subject: Invoice for March, please make this email more polite",
            "To do: call the plumber, book the dentist, pay rent",
            "Make a table from this: Berlin = 12, Paris = 9, Rome = 15",
            "Write a job ad for an account manager in Leeds",
            "Session 3: summary of the workshop on teamwork",
            "Key points of this text: sales grew 8% and costs fell",
            "Is =SUM(A1:A10) the right formula for a total?",
            "Turn these notes into minutes: Tom late, new printer, party on 18 June",
            "Recipe for 4: rice, chicken, saffron, what is missing?",
            "Rewrite: we regret to inform you that the event is cancelled",
            "Compare hotel A: 90 per night, hotel B: 110 with breakfast",
            "Draft a reply to the landlord about the broken heating",
            "Name: Maria, role: designer. Write a short bio",
            "Ticket prices for the museum: adults 12, children 6. Make a sign",
            "Training plan: Mon run, Wed swim, Fri rest",
            "Goal: walk 10000 steps a day, how do I start?",
            "Q: What is inflation? Answer in two sentences",
            "Parents evening 17:30 to 19:00, write the invitation",
            "Translate to German: the delivery arrives on Tuesday",
            "Pros and cons of a four day week: list five each",
            "Author: unknown, title: The Old Mill. How do I cite this?",
            "Our passenger lift is out of order, write a notice",
            "Budget 2027: travel 4000, software 2500, training 1500, show shares",
            "Reminder: hand in the holiday form by 15 July",
            "License plate frames as a gift, any ideas?",
            "Alışveriş listesi: süt, yumurta, ekmek, 2 kilo domates",
            "Toplantı notları: bütçe onaylandı, Ayşe sunumu hazırlayacak, cuma tekrar görüşme",
            "Gündem: 1) işe alım 2) taşınma 3) yıl sonu hedefleri",
            "Konu: Mart faturası, bu e-postayı daha nazik yaz",
            "Yapılacaklar: tesisatçıyı ara, dişçi randevusu al, kirayı öde",
            "Bunu tabloya çevir: İzmir = 12, Bursa = 9, Konya = 15",
            "Müşteri ziyareti raporu: Ankara, 3 firma, 2 teklif",
            "2. oturum: ekip çalışması atölyesinin özeti",
            "=TOPLA(A1:A10) formülü neden sıfır veriyor?",
            "Anahtar kelimeler: turizm, sahil, aile. Kısa bir tanıtım yaz",
            "Kapıcı için ilan: tam gün, lojman var",
            "Not: yarın saat 14:00 toplantı ertelendi, ekibe haber metni yaz",
            "Tarif: 4 kişilik mercimek çorbası",
            "Yıllık izin dilekçesi yaz, 5 iş günü",
            "Bütçe: kira 15000, mutfak 8000, ulaşım 2500, yüzdelerini göster",
            "Okul gezisi için veli izin yazısı: 18 Mayıs, Eskişehir",
            "Kargo kodu ile gönderi nasıl takip edilir?",
            "Hesap makinesi ile yüzde nasıl alınır?",
            "Doğum günü davetiyesi: 7 Haziran, saat 15:00, bahçede",
            "Şu cümleyi düzelt: toplantıya gelemiyecem",
            "Karşılaştır: A oteli 2500, B oteli 3100 kahvaltı dahil",
            "Eğitim planı: pazartesi Excel, çarşamba sunum, cuma sınav",
            "Ad: Mehmet, meslek: mimar. Kısa bir özgeçmiş yaz",
            "Hedef: günde 20 sayfa kitap okumak",
            "Soru: enflasyon nedir? İki cümleyle anlat",
            "Tapu devri için hangi belgeler gerekir?",
            "Kimlik yenileme randevusu nasıl alınır?",
            "Personel listesi: Ali satış, Veli depo, Ece muhasebe. Alfabetik sırala",
        ] {
            let title = t(s);
            assert!(title == s || title.strip_suffix('…').is_some_and(|head| s.starts_with(head)), "{s:?} -> {title:?}");
        }
    }

    /// QA18-C, notes: common names in code, examples, numbers and ways are no secrets.
    #[test]
    fn names_in_code_without_a_value_keep_their_words() {
        for s in [
            "Why is user.name undefined in this component?",
            "Why is {user.name} empty in my template?",
            "<p>{user.name}</p> shows nothing",
            "What does user.id return in Django?",
            "user.id::text in Postgres, why?",
            "if user.id == other.id is always false",
            "if (user?.id === owner) never matches",
            "SELECT user_id FROM orders",
            "SELECT user_id, COUNT(*) FROM orders GROUP BY user_id",
            "WHERE user_id IS NULL is slow",
            "df.groupby(\"user_id\") is slow",
            "Should userId be a string or a number?",
            "Why does `userId` change on every render?",
            "const { userId } = useParams() explain",
            "userId undefined",
            "user_id nedir?",
            "user.name neden boş geliyor?",
            "key -> value pairs in a Rust HashMap",
            "key → value pairs in a Rust HashMap",
            "key => value in a PHP array",
            "key: value lines in YAML explained",
            "Write a parser for key=value lines",
            "{ \"key\": \"value\" } is this valid JSON?",
            "{\"key\":\"value\"} is this valid JSON?",
            "map.set(\"key\", \"value\") does not update the view",
            "map.set(\"key\",\"value\") does not update the view",
            "map.set(key, value) günceller mi?",
            "map.put(\"key\", \"placeholder\") compiles",
            "config.set(\"salt\", \"value\") as an example",
            "for key, value in d.items(): explain",
            "dict.items() vs dict.keys(), which is faster?",
            "A list needs a unique \"key\" prop",
            "SyntaxError: unexpected token in my Babel config",
            "Beklenmeyen token hatası: JSON 0. karakter",
            "--max-tokens 500 has no effect",
            "--max-tokens=500 has no effect",
            "What does --max-tokens do?",
            "max_tokens: 500 is ignored",
            "\"max_tokens\": 4096 gives an error",
            "maxTokens = 500 in my config",
            "config.session.timeout = 30 has no effect",
            "run --session-timeout 30 fails",
            "run --salt-rounds 10 is slow",
            "login -> session -> home is the flow I want",
            "login → session → home akışı doğru mu?",
            "login ➜ session ➜ home",
            "home -> login -> session is my flow",
            "state: login --> session --> home",
            "<!-- session --> what is this comment?",
            "The workshop —session two— was great",
            "We talked —license questions mostly— for an hour",
        ] {
            let title = t(s);
            assert!(title == s || title.strip_suffix('…').is_some_and(|head| s.starts_with(head)), "{s:?} -> {title:?}");
        }
    }

    /// The other side: the same names with a value.
    #[test]
    fn names_in_code_with_a_value_give_no_title() {
        gives_none([
            "user.name = \"swordfish\"",
            "user.name=swordfish",
            "user.name: swordfish",
            "{user.name: \"swordfish\"}",
            "user.name ?= swordfish",
            "user.name :swordfish",
            "user_id: swordfish fails",
            "\"user_id\" : \"swordfish\"",
            "userId=swordfish",
            "userId -> swordfish",
            "user_id swordfish",
            "user_id ali swordfish",
            "user_id\nswordfish",
            "userName: ali, swordfish",
            "username ali swordfish",
            "my user_id is ali and swordfish",
            "DB_USER_ID swordfish",
            "config.set(\"user_id\", \"swordfish\")",
            "config.set( \"app.user_id\" , \"swordfish\" )",
            "<userId>swordfish</userId>",
            "<appUserId>swordfish</appUserId>",
            "user.id->swordfish",
            "user_name/password ali/swordfish",
            "user.name token swordfish",
            "key -> swordfish",
            "key: \"swordfish\"",
            "key: value: swordfish",
            "key: value is swordfish",
            "key: value = swordfish",
            "key -> value -> swordfish",
            "key value swordfish",
            "the key value is swordfish",
            "key.value=swordfish",
            "API_KEY=value swordfish",
            "{ \"key\": \"value\", \"salt\": \"swordfish\" }",
            "key=value,salt=swordfish",
            "key=value&token=swordfish",
            "let key: value = \"swordfish\"",
            "map.set(\"key\", \"swordfish\")",
            "map.set(\"token\", \"swordfish\")",
            "map.set(\"apiKey\", \"value\", \"swordfish\")",
            "map.set(\"salt\", \"value\", \"swordfish\")",
            "unexpected token: swordfish",
            "--max-tokens swordfish",
            "--max-tokens=swordfish",
            "max_tokens=swordfish",
            "max_tokens: swordfish",
            "max_tokens = swordfish",
            "max_tokens =swordfish",
            "max_tokens=500,api_key=swordfish",
            "max_tokens=500&salt=swordfish",
            "max_tokens: 500, salt: swordfish",
            "--max-tokens 500 --salt swordfish",
            "access_tokens swordfish",
            "MAX_SECRET=swordfish",
            "session.timeout: swordfish",
            "SESSION_TIMEOUT=swordfish",
            "--session-timeout swordfish",
            "key_size=swordfish",
            "password.max=4821",
            "login -> swordfish",
            "login --> swordfish",
        ]);
    }

    /// QA18-C, notes: the cheap ones of the forms that still leaked.
    #[test]
    fn a_setting_before_a_comment_beside_a_long_arrow_or_after_a_long_dash_gives_no_title() {
        for name in ["salt", "sess", "csrf", "nonce", "dsn", "license", "lisans", "oturum", "auth", "key", "token", "pass"] {
            gives_none([
                format!("{name}: swordfish <!-- prod -->"),
                format!("{name}: swordfish REM prod"),
                format!("{name} --> swordfish"),
                format!("{name} ==> swordfish"),
                format!("{name} ➜ swordfish"),
                format!("{name} ➔ swordfish"),
                format!("{name} ➡\u{FE0F} swordfish"),
                format!("{name} ⟶ \"swordfish\" fails"),
                format!("{name} ⟵ \"swordfish\""),
                format!("run —{name} swordfish"),
                format!("run —app-{name} swordfish —port 80"),
                format!("run --{name} \\\n swordfish"),
            ]);
        }
    }

    /// QA15-C 5.
    #[test]
    fn an_identity_number_gives_no_title() {
        let id = ["1000", "0000", "146"].concat();
        let short = ["1234", "5678"].concat();
        gives_none([
            format!("TC {id}"),
            format!("TC no {id}"),
            format!("TC: {id}"),
            format!("T.C. {id}'dir"),
            format!("tc:{id} sorgula"),
            format!("{id} numaralı kişi"),
            format!("pasaport no U{short}"),
            format!("passport U{short}"),
            format!("vergi no {short}90"),
            format!("{} is my social", ["078", "05", "1120"].join("-")),
        ]);
    }

    /// QA15-C 4: the address and the password, nothing else.
    #[test]
    fn an_address_with_one_word_after_it_gives_no_title() {
        gives_none([
            "ali@a.invalid swordfish",
            "ali@a.invalid, swordfish",
            "ali@a.invalid - swordfish",
            "ali@a.invalid;swordfish",
            "ali@a.invalid|swordfish",
            "ali@a.invalid\nswordfish",
            "mail ali@a.invalid hunter2x",
            "ssh root@h.invalid swordfish",
            "ssh root@host swordfish",
            "root@10.0.0.7 swordfish",
        ]);
    }

    #[test]
    fn a_login_in_a_command_gives_no_title() {
        gives_none([
            "check user:swordfish@db.example.test please",
            "check ali@example.test:swordfish please",
            "ali@example.test / swordfish",
            "curl -u ali:hunter2x example.test",
            "curl --user=ali:swordfish example.test",
            "mysql -u root -pswordfish shop",
            "mysql \\\n-pswordfish shop",
            "try -phunter2x here",
            "run it with --password swordfish",
            "docker login -u ali -p swordfish",
            "docker login -u ali -p hunter2x",
            "az login --service-principal -p swordfish",
            "az login -p swordfish",
            "unzip -P swordfish a.zip",
            "unzip –P swordfish a.zip",
            "7z x a.7z -pswordfish",
            "sqlplus ali/swordfish@db",
            "connect ali/swordfish@db",
            "redis-cli -a swordfish",
            // QA15-C 3
            "CREATE USER ali IDENTIFIED BY 'swordfish'",
            "GRANT ALL ON x TO ali IDENTIFIED BY swordfish",
            "ALTER USER ali IDENTIFIED WITH sha2 BY 'swordfish'",
            "ALTER ROLE ali WITH LOGIN ENCRYPTED 'swordfish'",
            "curl -su ali:swordfish example.test",
            "curl -sSu a:swordfish h",
            "tool -xp swordfish",
            "xfreerdp /u:ali /p:swordfish",
            "mstsc /p:swordfish",
            "net use x: /user:ali",
        ]);
    }

    #[test]
    fn a_login_in_a_link_gives_no_title() {
        let bot = format!("https://bot.example.test/bot{}:{}/send", "123456789", "abcdefghijklmnop");
        gives_none([
            "open ftp://me:pw@example.com now",
            "jdbc:sqlserver://db.invalid;user=sa;password=swordfish",
            "https://ali:pa/swordfish@db.invalid/x",
            "https://ali:pa#swordfish@db.invalid/x",
            "https://ali:pa?swordfish@db.invalid/x",
            "https://ali:12/@db.invalid/x",
            "postgres://ali:sword#fish@db.invalid/x",
            "https://a.invalid,https://ali:swordfish@b.invalid",
            "https://a.invalid/login;token=swordfish",
            "https://a.invalid/token/swordfish",
            "https://a.invalid/x?token=swordfish",
            "https://a.invalid/x?sig=swordfish",
            "https://a.invalid/x#token=swordfish",
            "https://swordfish@a.invalid/x",
            "mongodb+srv://db.invalid/x",
            &bot,
        ]);
    }

    #[test]
    fn a_card_or_account_number_gives_no_title() {
        let mut all = Vec::new();
        for between in [" ", "-", " - ", "—", ", ", ".", "/", "\n", ""] {
            all.push(format!("pay {} now", CARD.join(between)));
        }
        let card = CARD.join(" ");
        for (head, tail) in [("Kartım ", "'dir"), ("", "'e para gönder"), ("", "’e para gönder"), ("", "'s limit"), ("kart#", " ile"), ("card:", ""), ("see https://example.com/", "")] {
            all.push(format!("{head}{card}{tail}"));
        }
        // fifteen digits, and groups of another size
        all.push(format!("pay {} now", ["3782", "822463", "10005"].join(" ")));
        all.push(format!("pay {} now", ["41111111", "11111111"].join(" ")));
        let british = ["GB82", "WEST", "1234", "5698", "7654", "32"];
        let dutch = ["nl91", "abna", "0417", "1643", "00"];
        for groups in [&IBAN[..], &british[..], &dutch[..]] {
            for between in [" ", "-", "", "\n"] {
                all.push(format!("send to {} today", groups.join(between)));
            }
        }
        all.push(format!("{}'ya gönder", IBAN.join(" ")));
        gives_none(all);
    }

    #[test]
    fn ordinary_messages_keep_their_words() {
        for s in [
            // English
            "Compare claude-sonnet-4-5-20250929 with gpt-4o",
            "Fix crates/pm-engine/src/agentloop2.rs line 1080",
            "Read https://example.com/docs/page",
            "Summarize https://example.com/@writer/a-long-story",
            "Is 2026-12-23 a holiday?",
            "How do I pass arguments to a function",
            "Why do my tests pass locally but fail in CI?",
            "Key points: speed and cost",
            "What are the key differences between Rust and Go?",
            "Explain primary key and foreign key in SQL",
            "Write a letter to my secretary",
            "How many tokens does gpt-4o read",
            "Token bucket: how does it work?",
            "Cookie recipe: butter, sugar and flour",
            "Pin the chat to the top of the list",
            "Compare 2021 2022 2023 2024 2025",
            "From 2026-12-23 2026-12-24 on",
            "Add 1000, 2000, 3000, 4000",
            "Find the average of 120 135 150 165 180",
            "Is 192.168.1.10 255.255.255.0 a valid pair?",
            "Run docker -p 8080:80 nginx",
            "cargo test -p pm-engine fails, why?",
            "git push -u origin main is refused",
            "clone git@example.test:team/app please",
            "Use actions/checkout@v4 in the workflow",
            "Session: plan the week",
            "Review this code and find bugs",
            "What does error code 1045 mean in MySQL?",
            "Monkey see, monkey do: where is it from?",
            "Write 1500 words about the sea",
            "Call me at 09:30 or 14:45 on Monday",
            "std::vector or std::array for 10 items?",
            "Author: who wrote Dune?",
            "Turkey: Ankara",
            "Keywords: rust",
            "Error code: 1045",
            "Session: rust, tauri and more",
            "Write to ali@example.test about the meeting",
            "Reply to ali@example.test please",
            "react@18.2.0 hooks",
            "Upgrade tailwind@latest now",
            "How are species identified by their DNA?",
            "Alter the plan and create a list of identified risks",
            "grep -rnp foo src",
            "What do cp -rp and tar -xp do?",
            "java -cp lib Main fails",
            "msbuild /p:Configuration=Release fails",
            "My passport expires on 2027-01-15, what now?",
            "There are no 5000000 people in this city",
            // Turkish
            "İzmir için üç günlük bir gezi planla",
            "Şifreleme nedir ve nasıl çalışır",
            "Anahtar kelime: SEO için öneriler",
            "Kodum çalışmıyor, neden?",
            "Bu kodu daha hızlı yap",
            "Giriş: yapay zekâ ve eğitim",
            "Hesap makinesi uygulaması yaz",
            "Kaç token kullandım?",
            "Kurabiye tarifi ver, 24 adet olsun",
            "Türkiye'nin başkenti neresi?",
            "Toplantı notlarını 5 maddede özetle",
            "Kredi kartı seçerken nelere bakmalıyım?",
            "-su bardağı al",
            "Pasaport için hangi belgeler gerekli?",
            "Vergi beyannamesi nasıl verilir?",
        ] {
            assert_eq!(t(s), s);
        }
    }

    #[test]
    fn a_chat_is_named_from_the_first_message_without_a_sign() {
        let of = |texts: &[&str]| title_of_chat(texts.iter().map(|t| t.to_string()));
        assert_eq!(of(&["my password is swordfish", "Plan a trip to Izmir"]).as_deref(), Some("Plan a trip to Izmir"));
        assert_eq!(of(&["my password is swordfish"]), None);
        // the password alone in the next message
        assert_eq!(of(&["my wifi password is", "swordfish"]), None);
        assert_eq!(of(&["my wifi password is", "", "swordfish", "Plan a trip to Izmir"]).as_deref(), Some("Plan a trip to Izmir"));
        // however many short messages come between (QA15-C 1)
        assert_eq!(of(&["my wifi password is", "wait", "one second", "swordfish"]), None);
        assert_eq!(of(&["wifi şifrem", "bekle", "kedibalık", "sword fish cat", "İzmir için bir gezi planla"]).as_deref(), Some("İzmir için bir gezi planla"));
        assert_eq!(of(&["my app password is", "abcd efgh ijkl mnop"]), None);
        assert_eq!(of(&["my password is", "12 34 56 78 90"]), None);
        // the brief of /newtask is not a message of the user
        let brief = format!("{}The word is swordfish.", crate::slash::HANDOFF_PREFIX);
        assert_eq!(of(&[&brief]), None);
        assert_eq!(of(&[&brief, "swordfish"]), None);
        assert_eq!(of(&[&brief, "Plan a trip to Izmir"]).as_deref(), Some("Plan a trip to Izmir"));
        assert_eq!(of(&["", "Hi"]).as_deref(), Some("Hi"));
        // the commands stored in front of a question or a task
        assert_eq!(of(&["/council Should we use Rust?"]).as_deref(), Some("Should we use Rust?"));
        assert_eq!(of(&["[Team: parallel] write a plan"]).as_deref(), Some("write a plan"));
        assert_eq!(of(&["[Team: parallel] my password is swordfish"]), None);
    }

    #[test]
    fn equal_titles_get_a_number() {
        assert_eq!(distinct("Hi", ["Hello"].into_iter()), "Hi");
        assert_eq!(distinct("Hi", ["hi", "Hi (2)"].into_iter()), "Hi (3)");
        // it would count as a chat without a name
        assert_eq!(distinct("New chat", std::iter::empty()), "New chat (2)");
    }

    #[test]
    fn a_copy_of_a_chat_without_a_name_has_no_name() {
        for t in ["", "New chat", "New chat (fork)", "New chat (fork 2)", "New chat (çatal)", "New chat (çatal 12)", "New chat (continued)", "New chat (devamı)", "New chat (fork 2) (devamı)", "Yeni sohbet (çatal)", "Yeni sohbet (çatal 2) (devamı)"] {
            assert!(is_placeholder(t), "{t:?}");
        }
        for t in ["New chat (2)", "New chat (fork x)", "New chat (forked)", "New chat fork", "Plan (fork)", "Untitled", "Yeni sohbet", "(fork)"] {
            assert!(!is_placeholder(t), "{t:?}");
        }
        assert_eq!(continued_title("New chat", true), "Yeni sohbet (devamı)");
        assert_eq!(continued_title("Yeni sohbet (çatal)", false), "New chat (continued)");
        assert_eq!(continued_title("Plan (fork)", true), "Plan (fork) (devamı)");
    }
}
