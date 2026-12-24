//! Speech-to-text for live meeting chunks: runs each speech chunk through the user's usable transcription models
//! (local whisper server first, then cloud ones) with the same one-shot media path the voice conversation uses,
//! and cleans the text (overlap between chunks, typical silence hallucinations).

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pm_audio_capture::{wav, Source, SpeechChunk, TARGET_RATE};
use pm_types::*;

use crate::ctx::UiCtx;

/// There is no media service to transcribe with.
pub(super) const NO_MEDIA: &str = "the media studio is not set up in this build";

const MODEL_TTL: Duration = Duration::from_secs(45);

pub(super) struct Heard {
    pub text: String,
    pub model: String,
}

pub(super) struct Engine {
    ctx: Arc<UiCtx>,
    /// A model id (`provider/model`) the user picked; empty = automatic.
    preferred: String,
    language: Option<String>,
    /// Demo mode: scripted lines instead of a model (the capture is generated tones then).
    scripted: bool,
    cache: Mutex<Option<(Instant, Vec<MediaModelInfo>)>>,
    sticky: Mutex<Option<String>>,
    pub calls: AtomicUsize,
}

fn provider_rank(provider: &str) -> u8 {
    match provider {
        "local" => 0,
        "groq" => 1,
        "cloudflare" => 2,
        "gemini" => 3,
        "huggingface" => 4,
        "elevenlabs" => 5,
        _ => 6,
    }
}

/// Usable transcription models, best first: local, then by the catalog's `free` flag, then by provider preference.
pub(super) fn usable_sorted(list: &[MediaModelInfo]) -> Vec<MediaModelInfo> {
    let mut v: Vec<MediaModelInfo> = list.iter().filter(|m| m.kind == MediaKind::Transcription && !m.needs_key).cloned().collect();
    v.sort_by_key(|m| (!m.local, !m.free, provider_rank(&m.model.provider)));
    v
}

impl Engine {
    pub fn new(ctx: Arc<UiCtx>, preferred: String, language: Option<String>, scripted: bool) -> Arc<Self> {
        Arc::new(Self { ctx, preferred, language, scripted, cache: Mutex::new(None), sticky: Mutex::new(None), calls: AtomicUsize::new(0) })
    }

    pub fn scripted(&self) -> bool {
        self.scripted
    }

    async fn models(&self, fresh: bool) -> Vec<MediaModelInfo> {
        if !fresh {
            if let Some((at, v)) = self.cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                if at.elapsed() < MODEL_TTL {
                    return v.clone();
                }
            }
        }
        let Some(hub) = self.ctx.deps.extras.media.clone() else { return vec![] };
        let list = usable_sorted(&hub.list_models().await);
        *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), list.clone()));
        list
    }

    /// The model the next chunk will try first (for the page: "Transcribing with ...").
    pub async fn first_model(&self) -> Option<MediaModelInfo> {
        self.order(self.models(false).await).into_iter().next()
    }

    fn order(&self, mut list: Vec<MediaModelInfo>) -> Vec<MediaModelInfo> {
        let sticky = self.sticky.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let first = sticky.filter(|s| list.iter().any(|m| &m.model.to_string() == s)).or_else(|| Some(self.preferred.clone()).filter(|p| !p.is_empty()));
        if let Some(f) = first {
            if let Some(i) = list.iter().position(|m| m.model.to_string() == f) {
                let m = list.remove(i);
                list.insert(0, m);
            }
        }
        list.truncate(4);
        list
    }

    pub async fn transcribe(&self, chunk: &SpeechChunk, tmp: &Path) -> Result<Heard, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.scripted {
            tokio::time::sleep(Duration::from_millis(350)).await;
            return Ok(Heard { text: scripted_line(chunk.source, chunk.seq, self.language.as_deref()), model: "demo/scripted-stt".into() });
        }
        let hub = self.ctx.deps.extras.media.clone().ok_or_else(|| NO_MEDIA.to_string())?;
        tokio::fs::create_dir_all(tmp).await.map_err(|e| format!("cannot create the temporary folder: {e}"))?;
        let path = tmp.join(format!("{}-{}.wav", chunk.source.as_str(), chunk.seq));
        tokio::fs::write(&path, wav::encode(&chunk.samples, TARGET_RATE)).await.map_err(|e| format!("cannot write the chunk: {e}"))?;
        let result = self.run_models(&hub, &path).await;
        let _ = tokio::fs::remove_file(&path).await;
        result
    }

    async fn run_models(&self, hub: &Arc<pm_media::MediaHub>, path: &Path) -> Result<Heard, String> {
        let mut last = String::new();
        for attempt in 0..2 {
            let cands = self.order(self.models(attempt == 1).await);
            if cands.is_empty() {
                last = "no transcription model is usable: add a Groq key in Accounts & models, or start a local whisper server".into();
                continue;
            }
            for m in cands {
                let req = MediaRequest { kind: Some(MediaKind::Transcription), models: vec![m.model.clone()], input_path: Some(path.to_string_lossy().into_owned()), language: self.language.clone(), ..Default::default() };
                match hub.run_once(req).await {
                    Ok(assets) => {
                        let text = assets.iter().find_map(|a| a.text.clone()).unwrap_or_default().trim().to_string();
                        pm_media::oneshot::remove_assets(&assets).await;
                        *self.sticky.lock().unwrap_or_else(|e| e.into_inner()) = Some(m.model.to_string());
                        return Ok(Heard { text, model: m.model.to_string() });
                    }
                    Err(e) => {
                        // the kind of failure only: the provider's own answer can hold account ids
                        last = format!("{}: {}", m.model, super::super::feat_talk::failure_reason(&e));
                    }
                }
            }
        }
        Err(last)
    }
}

// ------------------------------------------------------------------ text cleanup

fn norm(w: &str) -> String {
    w.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// Drops from `text` the words that repeat the end of `tail` (the previous chunk of the same speaker): a forced cut
/// inside long speech makes the next chunk start one second earlier, so its first words are the previous last words.
pub(super) fn merge_overlap(tail: &str, text: &str) -> (String, usize) {
    let tw: Vec<String> = tail.split_whitespace().map(norm).collect();
    let words: Vec<&str> = text.split_whitespace().collect();
    let nw: Vec<String> = words.iter().map(|w| norm(w)).collect();
    let max = 14.min(tw.len()).min(nw.len());
    for k in (1..=max).rev() {
        let a = &tw[tw.len() - k..];
        let b = &nw[..k];
        if a == b && !a.iter().all(|x| x.is_empty()) && (k >= 2 || a[0].chars().count() >= 5) {
            return (words[k..].join(" "), k);
        }
    }
    (words.join(" "), 0)
}

/// Phrases speech models invent on silence or music.
pub(super) fn is_hallucination(text: &str) -> bool {
    let t: String = text.to_lowercase().chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return true;
    }
    const JUNK: &[&str] = &[
        "thanks for watching",
        "thank you for watching",
        "please subscribe",
        "subtitles by the amara org community",
        "altyazı mk",
        "altyazı",
        "izlediğiniz için teşekkürler",
        "izlediğiniz için teşekkür ederim",
        "bu videoyu izlediğiniz için teşekkürler",
        "music",
        "müzik",
    ];
    JUNK.contains(&t.as_str())
}

pub(super) fn tail_words(text: &str, n: usize) -> String {
    let w: Vec<&str> = text.split_whitespace().collect();
    w[w.len().saturating_sub(n)..].join(" ")
}

// ------------------------------------------------------------------ demo script

const SCRIPT_EN_YOU: &[&str] = &[
    "Good morning everyone, thanks for joining. Let's start with the launch plan for the new release.",
    "I will send the updated checklist to the whole team by Thursday.",
    "So we agreed: the beta goes out on the fifteenth, and the public release follows two weeks later.",
    "Thanks all, that is everything from my side.",
];
const SCRIPT_EN_OTHERS: &[&str] = &[
    "Sounds good. From the design side, the onboarding screens are ready and reviewed.",
    "One risk is the payment provider review, it can take up to ten days, so we should file it now.",
    "I can take that. I will file the review request tomorrow morning.",
];
const SCRIPT_TR_YOU: &[&str] = &[
    "Herkese günaydın, katıldığınız için teşekkürler. Yeni sürümün yayın planıyla başlayalım.",
    "Güncellenmiş kontrol listesini perşembeye kadar tüm ekibe göndereceğim.",
    "Yani anlaştık: beta ayın on beşinde çıkıyor, herkese açık sürüm iki hafta sonra.",
    "Teşekkürler, benden bu kadar.",
];
const SCRIPT_TR_OTHERS: &[&str] = &[
    "Güzel. Tasarım tarafında karşılama ekranları hazır ve gözden geçirildi.",
    "Bir risk ödeme sağlayıcısının incelemesi, on güne kadar sürebilir, o yüzden hemen başvurmalıyız.",
    "Onu ben alıyorum. İnceleme başvurusunu yarın sabah yapacağım.",
];

pub(super) fn scripted_line(source: Source, seq: u64, language: Option<&str>) -> String {
    let tr = language == Some("tr");
    let list = match (source, tr) {
        (Source::Mic, false) => SCRIPT_EN_YOU,
        (Source::System, false) => SCRIPT_EN_OTHERS,
        (Source::Mic, true) => SCRIPT_TR_YOU,
        (Source::System, true) => SCRIPT_TR_OTHERS,
    };
    list[seq as usize % list.len()].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Takes the place of the local whisper server. `a` is always refused, `b` answers when `b_works`.
    struct Fake {
        b_works: bool,
    }

    #[async_trait::async_trait]
    impl MediaProvider for Fake {
        fn id(&self) -> &str {
            "local"
        }
        async fn models(&self) -> Vec<MediaModelInfo> {
            let one = |m: &str| MediaModelInfo { model: format!("local/{m}").parse().unwrap(), kind: MediaKind::Transcription, display_name: m.into(), description: None, free: true, needs_key: false, local: true, voices: vec![], sizes: vec![], price_hint: None };
            vec![one("a"), one("b")]
        }
        async fn generate(&self, model: &str, _req: &MediaRequest, _out: &Path, _c: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
            if model == "b" && self.b_works {
                return Ok(vec![MediaAsset { path: String::new(), mime: "text/plain".into(), width: None, height: None, duration_secs: None, text: Some(" hello ".into()) }]);
            }
            Err(ProviderError::bad_request("WORDS OF THE PROVIDER"))
        }
    }

    /// S2-305: a model that fails while a recording runs. The next one is tried, and when none is left the error has the
    /// model and a plain reason, never what the provider wrote.
    #[tokio::test]
    async fn a_model_that_fails_during_a_recording_is_followed_by_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let chunk = SpeechChunk { source: Source::Mic, seq: 0, start_ms: 0, end_ms: 100, overlap_ms: 0, samples: (0..1600).map(|i| if i % 40 < 20 { 0.3 } else { -0.3 }).collect() };
        for b_works in [true, false] {
            let ctx = super::super::super::polymind_studio::tests::test_ctx_with(|store, events| {
                let media = pm_media::MediaHub::new(store, Arc::new(pm_router::MemorySecrets::new()), dir.path().join("media"), events);
                media.register(Arc::new(Fake { b_works }));
                crate::UiExtras { media: Some(media), ..Default::default() }
            })
            .await;
            let engine = Engine::new(ctx, String::new(), None, false);
            // (only the models of the fake: a real local server of the machine is never asked)
            *engine.cache.lock().unwrap() = Some((Instant::now(), Fake { b_works }.models().await));
            let r = engine.transcribe(&chunk, &dir.path().join("tmp")).await;
            if b_works {
                let heard = r.unwrap_or_else(|e| panic!("{e}"));
                assert_eq!((heard.text.as_str(), heard.model.as_str()), ("hello", "local/b"));
                // and it is asked first from now on
                assert_eq!(engine.order(engine.models(false).await)[0].model.to_string(), "local/b");
            } else {
                let e = r.err().expect("no model is left");
                assert!(e.ends_with(": it refused the request") && e.starts_with("local/") && !e.contains("WORDS"), "{e}");
            }
        }
    }

    #[test]
    fn overlap_words_are_removed() {
        let (t, k) = merge_overlap("so we agreed the beta goes out on the fifteenth", "on the fifteenth and the public release follows");
        assert_eq!(k, 3);
        assert_eq!(t, "and the public release follows");
    }

    #[test]
    fn overlap_ignores_case_and_punctuation() {
        let (t, k) = merge_overlap("we ship on Friday.", "Friday, and then we rest");
        assert_eq!((k, t.as_str()), (1, "and then we rest"));
        let (t, k) = merge_overlap("ok.", "ok, next topic");
        assert_eq!(k, 0, "a short single word is not treated as overlap");
        assert_eq!(t, "ok, next topic");
    }

    #[test]
    fn no_overlap_keeps_text() {
        let (t, k) = merge_overlap("hello there", "something else entirely");
        assert_eq!((k, t.as_str()), (0, "something else entirely"));
    }

    #[test]
    fn silence_hallucinations_are_dropped() {
        assert!(is_hallucination("Thanks for watching!"));
        assert!(is_hallucination("  ♪ "));
        assert!(is_hallucination("Altyazı M.K."));
        assert!(!is_hallucination("Thank you all for joining."));
    }

    #[test]
    fn scripted_lines_follow_language_and_source() {
        assert!(scripted_line(Source::Mic, 0, Some("tr")).contains("günaydın"));
        assert!(scripted_line(Source::System, 4, None).contains("risk"));
    }

    #[test]
    fn local_models_come_first() {
        fn mi(p: &str, free: bool, local: bool) -> MediaModelInfo {
            // Built from JSON so the test does not depend on optional fields of the struct.
            serde_json::from_value(serde_json::json!({ "model": format!("{p}/whisper"), "kind": "transcription", "displayName": p, "free": free, "needsKey": false, "local": local })).unwrap()
        }
        let v = usable_sorted(&[mi("gemini", true, false), mi("groq", true, false), mi("local", true, true), mi("elevenlabs", false, false)]);
        assert_eq!(v.iter().map(|m| m.model.provider.as_str()).collect::<Vec<_>>(), ["local", "groq", "gemini", "elevenlabs"]);
    }
}
