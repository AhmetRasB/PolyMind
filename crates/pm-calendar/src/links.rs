//! Meeting link detection (Google Meet, Microsoft Teams, Zoom).

use std::sync::OnceLock;

use regex::Regex;

#[derive(Debug, Clone, PartialEq)]
pub struct JoinLink {
    pub url: String,
    /// "meet" | "teams" | "zoom"
    pub provider: &'static str,
}

fn res() -> &'static [(Regex, &'static str)] {
    static R: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    R.get_or_init(|| {
        let mk = |p: &str| Regex::new(&format!("(?i){p}")).expect("link regex");
        vec![
            (mk(r#"https://meet\.google\.com/[a-z0-9_\-?=&%./]+"#), "meet"),
            // government clouds: gov.teams.microsoft.us, dod.teams.microsoft.us
            (mk(r#"https://(?:[a-z0-9-]+\.)?teams\.(?:microsoft\.com|live\.com|microsoft\.us)/(?:l/meetup-join|meet)/[^\s<>"'\\)\]]+"#), "teams"),
            (mk(r#"https://(?:[a-z0-9-]+\.)*(?:zoom\.us|zoomgov\.com)/(?:j|my|s|w|wc/join)/[^\s<>"'\\)\]]+"#), "zoom"),
        ]
    })
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            // byte-wise: slicing the &str here would panic when a multi-byte character follows the '%'
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Outlook "safe links" wrap the real address in a `url=` parameter: unwrap them so the meeting link is found.
fn unwrap_safelinks(text: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| Regex::new(r#"(?i)https://[a-z0-9.\-]*safelinks\.protection\.outlook\.com/\?[^\s<>"']*"#).unwrap());
    r.replace_all(text, |c: &regex::Captures| {
        let m = &c[0];
        let target = m.split(['?', '&']).find_map(|kv| kv.strip_prefix("url=")).map(pct_decode);
        target.unwrap_or_else(|| m.to_string())
    })
    .into_owned()
}

fn clean(url: &str) -> String {
    url.replace("&amp;", "&").trim_end_matches(['.', ',', ';', ':', '>', '"', '\'']).to_string()
}

/// First meeting link found in `texts` (earlier texts win), with the provider.
pub fn detect_link(texts: &[&str]) -> Option<JoinLink> {
    for t in texts {
        let t = unwrap_safelinks(&t.replace("&amp;", "&"));
        // The earliest match of any provider in this text wins.
        let mut best: Option<(usize, JoinLink)> = None;
        for (re, provider) in res() {
            if let Some(m) = re.find(&t) {
                let url = clean(m.as_str());
                if best.as_ref().is_none_or(|(i, _)| m.start() < *i) {
                    best = Some((m.start(), JoinLink { url, provider }));
                }
            }
        }
        if let Some((_, l)) = best {
            return Some(l);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_each_provider() {
        assert_eq!(detect_link(&["Join https://meet.google.com/abc-defg-hij?authuser=0 now"]).unwrap().provider, "meet");
        let t = detect_link(&["<https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0?context=%7b%7d>"]).unwrap();
        assert_eq!(t.provider, "teams");
        assert!(t.url.ends_with("%7d") && !t.url.ends_with('>'));
        assert_eq!(detect_link(&["https://teams.live.com/meet/9876?p=abc"]).unwrap().provider, "teams");
        assert_eq!(detect_link(&["https://gov.teams.microsoft.us/l/meetup-join/19%3ameeting_x/0"]).unwrap().provider, "teams");
        assert_eq!(detect_link(&["https://meet.google.com/lookup/abcdef?authuser=1"]).unwrap().url, "https://meet.google.com/lookup/abcdef?authuser=1");
        assert!(detect_link(&["https://teams.microsoft.com.evil.example/l/meetup-join/x"]).is_none());
        assert_eq!(detect_link(&["Zoom: https://us02web.zoom.us/j/123456789?pwd=abc."]).unwrap().url, "https://us02web.zoom.us/j/123456789?pwd=abc");
    }

    #[test]
    fn safelinks_are_unwrapped_and_order_wins() {
        let s = "https://eur01.safelinks.protection.outlook.com/?url=https%3A%2F%2Fteams.microsoft.com%2Fl%2Fmeetup-join%2Fabc%2F0&data=05";
        assert_eq!(detect_link(&[s]).unwrap().provider, "teams");
        assert_eq!(detect_link(&["no link", "https://zoom.us/j/1", "https://meet.google.com/aaa-bbbb-ccc"]).unwrap().provider, "zoom");
        assert!(detect_link(&["https://example.com/j/1"]).is_none());
    }

    #[test]
    fn percent_before_multibyte_text_does_not_panic() {
        assert_eq!(pct_decode("a%\u{e7}\u{e7}b%41"), "a%\u{e7}\u{e7}bA");
        let s = "https://eur01.safelinks.protection.outlook.com/?url=%\u{fc}\u{fc}&data=1";
        assert!(detect_link(&[s]).is_none());
    }
}
