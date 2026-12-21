//! Language capability of speech / transcription models, read from `catalog/media.json` (`languages` array).
//!
//! `languages` holds two letter codes; `"*"` means "many languages including Turkish, picked automatically".
//! A model that is not in the catalog, or has no `languages` array, is `Unknown`: it may be tried, but ranks below models
//! known to support the language and is never chosen automatically over one that does.

use std::collections::HashMap;
use std::sync::OnceLock;

use pm_types::MediaKind;

const CATALOG: &str = include_str!("../../../catalog/media.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Yes,
    No,
    Unknown,
}

#[derive(Debug, Clone, Default)]
struct Entry {
    languages: Option<Vec<String>>,
}

fn table() -> &'static HashMap<String, Entry> {
    static T: OnceLock<HashMap<String, Entry>> = OnceLock::new();
    T.get_or_init(|| {
        let mut m = HashMap::new();
        if let Ok(serde_json::Value::Array(list)) = serde_json::from_str::<serde_json::Value>(CATALOG) {
            for e in list {
                let Some(id) = e.get("model").and_then(|v| v.as_str()) else { continue };
                let languages = e.get("languages").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(|s| s.to_ascii_lowercase())).collect());
                m.insert(id.to_string(), Entry { languages });
            }
        }
        m
    })
}

/// Language codes of a model id (`provider/model`) as listed in the catalog.
pub fn languages(model_id: &str) -> Option<Vec<String>> {
    table().get(model_id).and_then(|e| e.languages.clone())
}

/// `tr`, `tr-TR`, `TR_tr` -> `tr`.
pub fn base_code(lang: &str) -> String {
    lang.split(['-', '_']).next().unwrap_or("").trim().to_ascii_lowercase()
}

pub fn supports(model_id: &str, lang: &str) -> Support {
    let code = base_code(lang);
    match languages(model_id) {
        None => Support::Unknown,
        Some(l) if l.iter().any(|x| x == "*" || *x == code) => Support::Yes,
        Some(_) => Support::No,
    }
}

/// Rank of a model for `lang` (lower is better). Tiers differ by kind; `None` = must not be chosen automatically.
///
/// Turkish speech to text: local whisper, Gemini, Groq whisper, other models that list Turkish, unknown.
/// Turkish text to speech: Gemini, other models that list Turkish, unknown (the browser voice sits between the
/// first two; the page knows about it, the server does not).
pub fn rank(kind: MediaKind, model_id: &str, lang: &str) -> Option<u8> {
    match supports(model_id, lang) {
        Support::No => return None,
        Support::Unknown => return Some(9),
        Support::Yes => {}
    }
    if base_code(lang) != "tr" {
        return Some(5);
    }
    let (provider, model) = model_id.split_once('/').unwrap_or((model_id, ""));
    Some(match (kind, provider) {
        (MediaKind::Transcription, "local") => 0,
        (MediaKind::Transcription, "gemini") => 1 + u8::from(!model.contains("transcribe")),
        (MediaKind::Transcription, "groq") => 3 + u8::from(model.contains("turbo")),
        (MediaKind::Speech, "gemini") => 0,
        (MediaKind::Speech, "local") => 1,
        _ => 6,
    })
}

/// Why a model is recommended for Turkish (None = not specially recommended). English text, translated by the page.
pub fn turkish_reason(kind: MediaKind, model_id: &str) -> Option<&'static str> {
    if supports(model_id, "tr") != Support::Yes {
        return None;
    }
    let (provider, _) = model_id.split_once('/').unwrap_or((model_id, ""));
    match (kind, provider) {
        (MediaKind::Transcription, "local") => Some("whisper-large-v3 / turbo runs on this computer and knows Turkish well"),
        (MediaKind::Transcription, "gemini") => Some("Free with a Google AI Studio key, very good Turkish"),
        (MediaKind::Transcription, "groq") => Some("Free tier, Whisper large v3 handles Turkish well"),
        (MediaKind::Speech, "gemini") => Some("Free with a Google AI Studio key, natural Turkish voices (language is detected from the text)"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_languages_are_read() {
        assert_eq!(supports("gemini/gemini-3.8-flash-tts", "tr-TR"), Support::Yes);
        assert_eq!(supports("groq/whisper-large-v3", "tr"), Support::Yes);
        assert_eq!(supports("local/kokoro", "tr"), Support::No);
        assert_eq!(supports("cloudflare/@cf/deepgram/aura-1", "tr"), Support::No);
        assert_eq!(supports("groq/canopylabs/orpheus-v1-english", "tr"), Support::No);
        assert_eq!(supports("nobody/knows", "tr"), Support::Unknown);
    }

    #[test]
    fn turkish_ranking_order_for_transcription() {
        let r = |m: &str| rank(MediaKind::Transcription, m, "tr");
        assert!(r("local/whisper.cpp") < r("gemini/gemini-transcribe-1"));
        assert!(r("gemini/gemini-transcribe-1") < r("gemini/gemini-3.8-flash"));
        assert!(r("gemini/gemini-3.8-flash") < r("groq/whisper-large-v3"));
        assert!(r("groq/whisper-large-v3") < r("groq/whisper-large-v3-turbo"));
        assert!(r("groq/whisper-large-v3-turbo") < r("openai/whisper-1"));
        assert!(r("openai/whisper-1") < r("pollinations/microsoft/mai-transcribe-2.5"));
    }

    #[test]
    fn turkish_ranking_for_speech_never_picks_english_only() {
        let r = |m: &str| rank(MediaKind::Speech, m, "tr");
        assert_eq!(r("gemini/gemini-3.8-flash-tts"), Some(0));
        assert!(r("gemini/gemini-3.8-flash-tts") < r("elevenlabs/eleven_v3"));
        assert_eq!(r("local/kokoro"), None);
        assert_eq!(r("cloudflare/@cf/deepgram/aura-1"), None);
        assert_eq!(r("groq/canopylabs/orpheus-v1-english"), None);
        assert_eq!(rank(MediaKind::Speech, "local/kokoro", "en"), Some(5));
    }
}
