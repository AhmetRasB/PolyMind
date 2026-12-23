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

    /// The forms with a sign from the notes of QA16-C.
    #[test]
    fn other_names_with_one_value_give_no_title() {
        gives_none(["hash: swordfish", "OPENAI=swordfish", "GROQ = swordfish", "mdp: swordfish", "clave: swordfish", "recovery: swordfish", "kurtarma: kedibalık"]);
    }

    #[test]
    fn a_long_line_of_signs_is_read_quickly() {
        let start = std::time::Instant::now();
        for piece in ["a:b=", "a:b= ", "{ salt: ", "a.b[c]= ", "::=", "let x: y "] {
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
