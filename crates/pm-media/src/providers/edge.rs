//! Microsoft Edge "Read aloud" neural voices over websocket. Free, no key.
//!
//! STATUS: as of Dec 2026 Microsoft rejects the legacy `Sec-MS-GEC` token implemented
//! here (HTTP 403); the service now expects a newer, obfuscated client-integrity token
//! which we deliberately do not re-implement. The provider is therefore hidden from
//! `list_models` unless `POLYMIND_EDGE_TTS=1` is set, and fails with a clear message on 403.
//! `sec_ms_gec` is the single place to update if a sanctioned token scheme becomes available.

use std::path::Path;

use futures::{SinkExt, StreamExt};
use pm_types::*;
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

use crate::util::*;

const TOKEN: &str = "6A5AA1D4EAFF4E9FB37E23D68491D6F4";
const CHROMIUM: &str = "143.0.3650.75";
const WSS: &str = "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1";
const WIN_EPOCH: u64 = 11_644_473_600;

pub const VOICES: &[&str] = &[
    "en-US-AriaNeural", "en-US-GuyNeural", "en-US-JennyNeural", "en-US-ChristopherNeural", "en-US-MichelleNeural",
    "en-US-EricNeural", "en-US-RogerNeural", "en-US-SteffanNeural", "en-GB-SoniaNeural", "en-GB-RyanNeural",
    "en-GB-LibbyNeural", "en-AU-NatashaNeural", "en-AU-WilliamMultilingualNeural", "tr-TR-EmelNeural", "tr-TR-AhmetNeural",
    "de-DE-KatjaNeural", "de-DE-ConradNeural", "fr-FR-DeniseNeural", "fr-FR-HenriNeural", "es-ES-ElviraNeural",
    "es-ES-AlvaroNeural", "es-MX-DaliaNeural", "it-IT-ElsaNeural", "it-IT-DiegoNeural", "pt-BR-FranciscaNeural",
    "pt-BR-AntonioNeural", "nl-NL-ColetteNeural", "ru-RU-SvetlanaNeural", "ru-RU-DmitryNeural", "ja-JP-NanamiNeural",
    "ja-JP-KeitaNeural", "ko-KR-SunHiNeural", "zh-CN-XiaoxiaoNeural", "zh-CN-YunxiNeural", "ar-SA-HamedNeural",
    "ar-SA-ZariyahNeural", "hi-IN-SwaraNeural", "pl-PL-ZofiaNeural", "sv-SE-SofieNeural", "uk-UA-OstapNeural",
];

pub struct EdgeTts;

/// Sec-MS-GEC token for a unix time in seconds.
pub fn sec_ms_gec(unix_secs: u64) -> String {
    let mut ticks = unix_secs + WIN_EPOCH;
    ticks -= ticks % 300;
    let ticks = ticks as u128 * 10_000_000;
    let mut h = Sha256::new();
    h.update(format!("{ticks}{TOKEN}").as_bytes());
    h.finalize().iter().map(|b| format!("{b:02X}")).collect()
}

pub fn escape_xml(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if (c as u32) < 32 && c != '\n' && c != '\t' => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

pub fn ssml(voice: &str, text: &str) -> String {
    let lang = voice.splitn(3, '-').take(2).collect::<Vec<_>>().join("-");
    format!(
        "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='{lang}'><voice name='{voice}'>\
         <prosody pitch='+0Hz' rate='+0%' volume='+0%'>{}</prosody></voice></speak>",
        escape_xml(text)
    )
}

pub fn default_voice(language: Option<&str>) -> &'static str {
    match language.map(|l| l.to_lowercase()) {
        Some(l) if l.starts_with("tr") => "tr-TR-EmelNeural",
        Some(l) if l.starts_with("de") => "de-DE-KatjaNeural",
        Some(l) if l.starts_with("fr") => "fr-FR-DeniseNeural",
        Some(l) if l.starts_with("es") => "es-ES-ElviraNeural",
        _ => "en-US-AriaNeural",
    }
}

/// Split into chunks < `max` bytes at sentence / whitespace boundaries.
pub fn chunk_text(text: &str, max: usize) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    for sentence in text.split_inclusive(['.', '!', '?', '\n', '。']) {
        if cur.len() + sentence.len() > max && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        if sentence.len() > max {
            for w in sentence.split_inclusive(' ') {
                if cur.len() + w.len() > max && !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                // hard split (no spaces)
                let mut rest = w;
                while rest.len() > max {
                    let mut i = max;
                    while !rest.is_char_boundary(i) {
                        i -= 1;
                    }
                    out.push(rest[..i].to_string());
                    rest = &rest[i..];
                }
                cur.push_str(rest);
            }
        } else {
            cur.push_str(sentence);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out.into_iter().filter(|c| !c.trim().is_empty()).collect()
}

fn js_timestamp() -> String {
    let (y, m, d, h, mi, s, wd) = civil(now_ms());
    const D: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {} {:02} {y:04} {h:02}:{mi:02}:{s:02} GMT+0000 (Coordinated Universal Time)", D[wd as usize], M[(m - 1) as usize], d)
}

async fn synth_chunk(voice: &str, text: &str, cancel: &CancellationToken) -> PResult<Vec<u8>> {
    let secs = now_ms() as u64 / 1000;
    let conn = new_id();
    let url = format!("{WSS}?TrustedClientToken={TOKEN}&Sec-MS-GEC={}&Sec-MS-GEC-Version=1-{CHROMIUM}&ConnectionId={conn}", sec_ms_gec(secs));
    let mut r = url.into_client_request().map_err(|e| ProviderError::other(e.to_string()))?;
    let hd = r.headers_mut();
    let ua = format!("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{0} Safari/537.36 Edg/{0}", CHROMIUM.split('.').next().unwrap_or("143").to_owned() + ".0.0.0");
    for (k, v) in [
        ("Pragma", "no-cache".to_string()),
        ("Cache-Control", "no-cache".to_string()),
        ("Origin", "chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold".to_string()),
        ("User-Agent", ua),
        ("Accept-Language", "en-US,en;q=0.9".to_string()),
        ("Cookie", format!("muid={};", new_id().to_uppercase())),
    ] {
        if let Ok(hv) = v.parse() {
            hd.insert(k, hv);
        }
    }
    let (mut ws, _) = tokio::select! {
        _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
        c = tokio::time::timeout(std::time::Duration::from_secs(20), tokio_tungstenite::connect_async(r)) => match c {
            Err(_) => return Err(ProviderError::network("Edge TTS connection timed out")),
            Ok(Err(e)) => {
                let m = e.to_string();
                return Err(if m.contains("403") {
                    ProviderError::unsupported("Microsoft rejected the Edge TTS request (403): the service now requires a newer client token. Use another speech model (Pollinations, Gemini, Kokoro, MeloTTS)")
                } else {
                    ProviderError::network(format!("Edge TTS connection failed: {m}"))
                });
            }
            Ok(Ok(x)) => x,
        },
    };
    let ts = js_timestamp();
    let cfg = format!(
        "X-Timestamp:{ts}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n\
         {{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"false\",\"wordBoundaryEnabled\":\"false\"}},\"outputFormat\":\"audio-24khz-48kbitrate-mono-mp3\"}}}}}}}}\r\n"
    );
    let msg = format!("X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{ts}Z\r\nPath:ssml\r\n\r\n{}", new_id(), ssml(voice, text));
    let werr = |e: tokio_tungstenite::tungstenite::Error| ProviderError::network(format!("Edge TTS socket error: {e}"));
    ws.send(Message::text(cfg)).await.map_err(werr)?;
    ws.send(Message::text(msg)).await.map_err(werr)?;
    let mut audio = Vec::new();
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => { let _ = ws.close(None).await; return Err(ProviderError::Cancelled) }
            n = tokio::time::timeout(std::time::Duration::from_secs(40), ws.next()) => n,
        };
        match next {
            Err(_) => return Err(ProviderError::network("Edge TTS timed out waiting for audio")),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(werr(e)),
            Ok(Some(Ok(Message::Text(t)))) => {
                if t.contains("Path:turn.end") {
                    break;
                }
            }
            Ok(Some(Ok(Message::Binary(b)))) => {
                if b.len() < 2 {
                    continue;
                }
                let hl = u16::from_be_bytes([b[0], b[1]]) as usize;
                if b.len() < 2 + hl {
                    continue;
                }
                let head = String::from_utf8_lossy(&b[2..2 + hl]);
                if head.contains("Path:audio") {
                    audio.extend_from_slice(&b[2 + hl..]);
                }
            }
            Ok(Some(Ok(Message::Close(_)))) => break,
            Ok(Some(Ok(_))) => {}
        }
    }
    let _ = ws.close(None).await;
    if audio.is_empty() {
        return Err(ProviderError::other("Edge TTS returned no audio (check the voice name)"));
    }
    Ok(audio)
}

#[async_trait::async_trait]
impl MediaProvider for EdgeTts {
    fn id(&self) -> &str {
        "edge"
    }

    async fn models(&self) -> Vec<MediaModelInfo> {
        if std::env::var("POLYMIND_EDGE_TTS").map(|v| v != "1").unwrap_or(true) {
            return vec![];
        }
        vec![model_info("edge", "neural", MediaKind::Speech, "Microsoft Edge neural voices", true)
            .desc("Free, no key. Pick a voice such as tr-TR-EmelNeural or en-US-AriaNeural.")
            .voices(VOICES)
            .price("free, no key")
            .done()]
    }

    async fn generate(&self, _model: &str, req: &MediaRequest, out_dir: &Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        if req.kind != Some(MediaKind::Speech) {
            return Err(ProviderError::unsupported("Edge TTS only does speech"));
        }
        let voice = req.voice.as_deref().filter(|v| v.contains('-')).unwrap_or_else(|| default_voice(req.language.as_deref()));
        let mut all = Vec::new();
        for c in chunk_text(&req.prompt, 2800) {
            all.extend(synth_chunk(voice, &c, &cancel).await?);
        }
        Ok(vec![save_bytes(out_dir, all, "mp3").await?])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gec_is_stable_within_window() {
        let a = sec_ms_gec(1_800_000_000);
        assert_eq!(a.len(), 64);
        assert_eq!(a, sec_ms_gec(1_800_000_000 + 10));
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
    }
    #[test]
    fn ssml_and_chunks() {
        let s = ssml("tr-TR-EmelNeural", "a < b & c");
        assert!(s.contains("xml:lang='tr-TR'"));
        assert!(s.contains("a &lt; b &amp; c"));
        let long = "Merhaba dunya. ".repeat(400);
        let ch = chunk_text(&long, 2800);
        assert!(ch.len() >= 2 && ch.iter().all(|c| c.len() <= 2800));
        assert!(VOICES.len() >= 20);
    }
}
