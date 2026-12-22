//! Curated catalog of local models (verified against https://ollama.com/library and https://lmstudio.ai/models,
//! 2026-12-21). Download sizes are the sizes listed on the Ollama tag pages; memory estimates are derived
//! from them in [`crate::recommend`].

use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum UseCase {
    Chat,
    Coding,
    Vision,
    Embedding,
    /// Small and fast: runs on almost anything.
    Small,
    /// Explicit opt-in only (setting `local.showUncensored`); never recommended by default.
    Uncensored,
}

impl UseCase {
    pub const ALL: [UseCase; 6] = [UseCase::Chat, UseCase::Coding, UseCase::Vision, UseCase::Embedding, UseCase::Small, UseCase::Uncensored];
    pub fn id(self) -> &'static str {
        match self {
            UseCase::Chat => "chat",
            UseCase::Coding => "coding",
            UseCase::Vision => "vision",
            UseCase::Embedding => "embedding",
            UseCase::Small => "small",
            UseCase::Uncensored => "uncensored",
        }
    }
}

/// One downloadable quantization of a model.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Variant {
    pub quant: &'static str,
    /// Exact `ollama pull` tag.
    pub ollama_tag: &'static str,
    /// Download / on-disk size, GB (decimal, as Ollama lists it).
    pub size_gb: f32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    /// Default Ollama tag, unique.
    pub id: &'static str,
    pub family: &'static str,
    pub name: &'static str,
    /// Total parameters, billions.
    pub params_b: f32,
    /// Active parameters per token for mixture-of-experts models.
    pub active_b: Option<f32>,
    pub vision: bool,
    pub tools: bool,
    pub thinking: bool,
    pub embedding: bool,
    /// Community model with its refusals removed. Opt-in category only.
    pub uncensored: bool,
    /// Maximum context, tokens.
    pub ctx_max: u32,
    pub license: &'static str,
    /// `license` in Turkish (the same text when it is a licence id such as "Apache-2.0").
    pub license_tr: &'static str,
    /// Hand-curated quality scores 0-100 (0 = not suited): general chat / coding. For embeddings: retrieval quality.
    pub q_chat: u8,
    pub q_code: u8,
    /// KV cache cost, MB per 1000 tokens of context (f16).
    pub kv_mb_per_1k: f32,
    /// LM Studio model key for `lms get`, when known.
    pub lmstudio: Option<&'static str>,
    pub variants: Vec<Variant>,
    /// Short English note ("" = none).
    pub note: &'static str,
    /// The same note in Turkish ("" when there is no note).
    pub note_tr: &'static str,
}

impl ModelEntry {
    pub fn moe(&self) -> bool {
        self.active_b.is_some_and(|a| a < self.params_b * 0.8)
    }
    pub fn default_variant(&self) -> &Variant {
        &self.variants[0]
    }
    pub fn has_usecase(&self, u: UseCase) -> bool {
        if self.uncensored {
            return u == UseCase::Uncensored;
        }
        match u {
            UseCase::Uncensored => false,
            UseCase::Chat => !self.embedding && self.q_chat > 0,
            UseCase::Coding => !self.embedding && self.q_code > 0,
            UseCase::Vision => self.vision,
            UseCase::Embedding => self.embedding,
            UseCase::Small => !self.embedding && self.q_chat > 0 && self.default_variant().size_gb <= 4.0,
        }
    }
    pub fn usecases(&self) -> Vec<UseCase> {
        UseCase::ALL.iter().copied().filter(|u| self.has_usecase(*u)).collect()
    }
    /// Quality used to rank this model for a use case.
    pub fn quality_for(&self, u: UseCase) -> u8 {
        match u {
            UseCase::Coding => self.q_code,
            _ => self.q_chat,
        }
    }
}

fn v(quant: &'static str, ollama_tag: &'static str, size_gb: f32) -> Variant {
    Variant { quant, ollama_tag, size_gb }
}

struct B(ModelEntry);

/// Placeholder licences (English, Turkish) for models whose licence is not a plain id.
const LICENSE_SEE_PAGE: (&str, &str) = ("see model page", "model sayfasına bakın");
const LICENSE_COMMUNITY: (&str, &str) = ("community / see model page", "topluluk / model sayfasına bakın");

/// Catalog notes in English and Turkish. Every `.note()` takes one of these, so no note is left untranslated.
mod notes {
    pub type Note = (&'static str, &'static str);
    pub const MOE_BIG: Note = ("mixture of experts: big-model quality at small-model speed", "uzmanlar karışımı: küçük model hızında büyük model kalitesi");
    pub const MOE_FAST: Note = ("mixture of experts: fast for its size", "uzmanlar karışımı: boyutuna göre hızlı");
    pub const WORKSTATION: Note = ("workstation class", "iş istasyonu sınıfı");
    pub const AGENTIC_CODING: Note = ("agentic coding model: tool calling, long context", "ajan tipi kodlama modeli: araç çağırma, uzun bağlam");
    pub const OCR: Note = ("good at OCR / documents", "metin tanıma (OCR) ve belgelerde iyi");
    pub const TINY_EN: Note = ("tiny, English", "çok küçük, İngilizce");
    pub const RAG_DEFAULT: Note = ("default choice for RAG, English", "RAG için varsayılan seçim, İngilizce");
    pub const MULTI_TR: Note = ("multilingual (good for Turkish), long inputs", "çok dilli (Türkçe için iyi), uzun girdiler");
    pub const MULTI_100: Note = ("multilingual, 100+ languages", "çok dilli, 100'den fazla dil");
    pub const MULTI_BEST: Note = ("multilingual, best retrieval quality here", "çok dilli, buradaki en iyi arama kalitesi");
    pub const NO_REFUSALS: Note = ("community model without safety refusals", "güvenlik retleri kaldırılmış topluluk modeli");
}

#[allow(clippy::too_many_arguments)]
fn m(id: &'static str, family: &'static str, name: &'static str, params_b: f32, ctx_max: u32, q_chat: u8, q_code: u8, kv: f32, size_gb: f32) -> B {
    B(ModelEntry {
        id,
        family,
        name,
        params_b,
        active_b: None,
        vision: false,
        tools: true,
        thinking: false,
        embedding: false,
        uncensored: false,
        ctx_max,
        license: LICENSE_SEE_PAGE.0,
        license_tr: LICENSE_SEE_PAGE.1,
        q_chat,
        q_code,
        kv_mb_per_1k: kv,
        lmstudio: None,
        variants: vec![v("Q4_K_M", id, size_gb)],
        note: "",
        note_tr: "",
    })
}

impl B {
    fn moe(mut self, active: f32) -> Self {
        self.0.active_b = Some(active);
        self
    }
    fn vision(mut self) -> Self {
        self.0.vision = true;
        self
    }
    fn think(mut self) -> Self {
        self.0.thinking = true;
        self
    }
    fn no_tools(mut self) -> Self {
        self.0.tools = false;
        self
    }
    /// A licence id ("Apache-2.0", "MIT"): the same in every language.
    fn lic(mut self, l: &'static str) -> Self {
        self.0.license = l;
        self.0.license_tr = l;
        self
    }
    fn lms(mut self, k: &'static str) -> Self {
        self.0.lmstudio = Some(k);
        self
    }
    fn q(mut self, quant: &'static str, tag: &'static str, gb: f32) -> Self {
        self.0.variants.push(v(quant, tag, gb));
        self
    }
    fn quant0(mut self, quant: &'static str) -> Self {
        self.0.variants[0].quant = quant;
        self
    }
    fn note(mut self, n: notes::Note) -> Self {
        self.0.note = n.0;
        self.0.note_tr = n.1;
        self
    }
    fn uncensored(mut self) -> Self {
        self.0.uncensored = true;
        self.0.license = LICENSE_COMMUNITY.0;
        self.0.license_tr = LICENSE_COMMUNITY.1;
        self
    }
    fn embed(mut self) -> Self {
        self.0.embedding = true;
        self.0.tools = false;
        self
    }
}

/// The curated model table.
pub fn catalog() -> Vec<ModelEntry> {
    const K256: u32 = 256 * 1024;
    const K128: u32 = 128 * 1024;
    let all = vec![
        // ---- Gemma 4 (vision + tools + thinking)
        m("gemma4:e2b", "gemma4", "Gemma 4 E2B", 5.1, K128, 52, 38, 20.0, 4.6).moe(2.3).vision().think().q("Q8_0", "gemma4:e2b-it-q8_0", 6.0),
        m("gemma4:e4b", "gemma4", "Gemma 4 E4B", 7.9, K128, 64, 50, 40.0, 6.6).moe(4.5).vision().think().q("Q8_0", "gemma4:e4b-it-q8_0", 9.0),
        m("gemma4:12b", "gemma4", "Gemma 4 12B", 12.0, K256, 76, 66, 130.0, 8.0).vision().think().q("Q8_0", "gemma4:12b-it-q8_0", 13.0),
        m("gemma4:26b", "gemma4", "Gemma 4 26B-A4B", 26.0, K256, 84, 76, 90.0, 18.0).moe(4.0).vision().think().q("Q8_0", "gemma4:26b-a4b-it-q8_0", 28.0).note(notes::MOE_BIG),
        m("gemma4:31b", "gemma4", "Gemma 4 31B", 31.0, K256, 88, 80, 220.0, 20.0).vision().think().q("Q8_0", "gemma4:31b-it-q8_0", 34.0),
        // ---- Qwen 3.5 (vision + tools + thinking)
        m("qwen3.5:0.8b", "qwen3.5", "Qwen3.5 0.8B", 0.8, K256, 30, 20, 12.0, 1.2).vision().think().lic("Apache-2.0"),
        m("qwen3.5:2b", "qwen3.5", "Qwen3.5 2B", 2.0, K256, 46, 34, 24.0, 1.9).vision().think().lic("Apache-2.0").q("Q8_0", "qwen3.5:2b-q8_0", 2.7),
        m("qwen3.5:4b", "qwen3.5", "Qwen3.5 4B", 4.0, K256, 62, 54, 48.0, 3.3).vision().think().lic("Apache-2.0").q("Q8_0", "qwen3.5:4b-q8_0", 5.2),
        m("qwen3.5:9b", "qwen3.5", "Qwen3.5 9B", 9.0, K256, 74, 66, 96.0, 6.6).vision().think().lic("Apache-2.0").q("Q8_0", "qwen3.5:9b-q8_0", 10.0),
        m("qwen3.5:27b", "qwen3.5", "Qwen3.5 27B", 27.0, K256, 87, 82, 200.0, 17.0).vision().think().lic("Apache-2.0").q("Q8_0", "qwen3.5:27b-q8_0", 30.0),
        m("qwen3.5:35b-a3b", "qwen3.5", "Qwen3.5 35B-A3B", 35.0, K256, 82, 78, 64.0, 22.0).moe(3.0).vision().think().lic("Apache-2.0").q("Q8_0", "qwen3.5:35b-a3b-q8_0", 39.0).note(notes::MOE_FAST),
        m("qwen3.5:122b-a10b", "qwen3.5", "Qwen3.5 122B-A10B", 122.0, K256, 95, 92, 160.0, 81.0).moe(10.0).vision().think().lic("Apache-2.0").note(notes::WORKSTATION),
        // ---- OpenAI gpt-oss
        m("gpt-oss:20b", "gpt-oss", "gpt-oss 20B", 21.0, K128, 78, 74, 24.0, 14.0).moe(3.6).think().lic("Apache-2.0").lms("openai/gpt-oss-20b").quant0("MXFP4"),
        m("gpt-oss:120b", "gpt-oss", "gpt-oss 120B", 117.0, K128, 92, 88, 36.0, 65.0).moe(5.1).think().lic("Apache-2.0").lms("openai/gpt-oss-120b").quant0("MXFP4"),
        // ---- Llama 3.2 (small, fast)
        m("llama3.2:1b", "llama3.2", "Llama 3.2 1B", 1.2, K128, 28, 18, 32.0, 1.3).lic("Llama 3.2 Community"),
        m("llama3.2:3b", "llama3.2", "Llama 3.2 3B", 3.2, K128, 42, 30, 112.0, 2.0).lic("Llama 3.2 Community"),
        // ---- Coding
        m("qwen2.5-coder:1.5b", "qwen2.5-coder", "Qwen2.5-Coder 1.5B", 1.5, 32 * 1024, 20, 40, 28.0, 1.0).lic("Apache-2.0"),
        m("qwen2.5-coder:7b", "qwen2.5-coder", "Qwen2.5-Coder 7B", 7.6, 32 * 1024, 38, 62, 56.0, 4.7).lic("Apache-2.0"),
        m("qwen2.5-coder:14b", "qwen2.5-coder", "Qwen2.5-Coder 14B", 14.7, 32 * 1024, 46, 72, 192.0, 9.0).lic("Apache-2.0").lms("qwen/qwen2.5-coder-14b"),
        m("qwen2.5-coder:32b", "qwen2.5-coder", "Qwen2.5-Coder 32B", 32.8, 32 * 1024, 55, 80, 256.0, 20.0).lic("Apache-2.0"),
        m("qwen3-coder:30b", "qwen3-coder", "Qwen3-Coder 30B-A3B", 30.5, K256, 55, 84, 96.0, 19.0).moe(3.3).lic("Apache-2.0").q("Q8_0", "qwen3-coder:30b-a3b-q8_0", 32.0).lms("qwen/qwen3-coder-30b").note(notes::AGENTIC_CODING),
        // ---- Vision
        m("qwen3-vl:4b", "qwen3-vl", "Qwen3-VL 4B", 4.0, K256, 62, 40, 48.0, 3.3).vision().think().lic("Apache-2.0"),
        m("qwen3-vl:8b", "qwen3-vl", "Qwen3-VL 8B", 8.0, K256, 72, 50, 96.0, 6.1).vision().think().lic("Apache-2.0").lms("qwen/qwen3-vl-8b"),
        m("qwen3-vl:30b", "qwen3-vl", "Qwen3-VL 30B-A3B", 30.0, K256, 82, 60, 96.0, 20.0).moe(3.0).vision().think().lic("Apache-2.0"),
        m("minicpm-v:8b", "minicpm-v", "MiniCPM-V 8B", 8.0, 32 * 1024, 58, 30, 96.0, 5.5).vision().no_tools().lic("Apache-2.0").note(notes::OCR),
        m("llama3.2-vision:11b", "llama3.2-vision", "Llama 3.2 Vision 11B", 10.7, K128, 56, 30, 160.0, 7.8).vision().no_tools().lic("Llama 3.2 Community"),
        // ---- Embeddings
        m("all-minilm:22m", "all-minilm", "all-MiniLM 22M", 0.022, 512, 40, 0, 0.0, 0.046).embed().lic("Apache-2.0").note(notes::TINY_EN),
        m("nomic-embed-text", "nomic-embed-text", "nomic-embed-text", 0.137, 8192, 60, 0, 0.0, 0.274).embed().lic("Apache-2.0").lms("nomic-ai/nomic-embed-text-v1.5").note(notes::RAG_DEFAULT),
        m("mxbai-embed-large", "mxbai-embed-large", "mxbai-embed-large", 0.335, 512, 68, 0, 0.0, 0.67).embed().lic("Apache-2.0"),
        m("bge-m3", "bge-m3", "BGE-M3", 0.567, 8192, 70, 0, 0.0, 1.2).embed().lic("MIT").note(notes::MULTI_TR),
        m("qwen3-embedding:0.6b", "qwen3-embedding", "Qwen3-Embedding 0.6B", 0.6, 32 * 1024, 72, 0, 0.0, 0.64).embed().lic("Apache-2.0").note(notes::MULTI_100),
        m("qwen3-embedding:4b", "qwen3-embedding", "Qwen3-Embedding 4B", 4.0, 32 * 1024, 82, 0, 0.0, 2.5).embed().lic("Apache-2.0").note(notes::MULTI_BEST),
        // ---- Uncensored / abliterated community builds (opt-in category, see `UseCase::Uncensored`).
        // Source of the list: https://github.com/51bodila/all-uncensored-ai (MIT). Pulled from Hugging Face GGUF repos.
        m("hf.co/mradermacher/Qwen3.5-4B-SOMPOA-heresy-v2-GGUF:Q4_K_M", "uncensored", "Qwen3.5 4B heresy v2", 4.0, K256, 40, 30, 48.0, 2.7).vision().think().uncensored().note(notes::NO_REFUSALS),
        m("hf.co/mradermacher/Qwen3.5-9B-heretic-v2-GGUF:Q4_K_M", "uncensored", "Qwen3.5 9B heretic v2", 9.0, K256, 56, 44, 96.0, 5.6).vision().think().uncensored().note(notes::NO_REFUSALS),
        m("hf.co/mradermacher/gemma-4-31B-it-heretic-GGUF:Q4_K_M", "uncensored", "Gemma 4 31B heretic", 31.0, K256, 78, 66, 220.0, 18.7).vision().think().uncensored().note(notes::NO_REFUSALS),
    ];
    all.into_iter().map(|b| b.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalog_is_consistent() {
        let c = catalog();
        let ids: HashSet<_> = c.iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), c.len(), "duplicate ids");
        for e in &c {
            assert!(!e.variants.is_empty());
            assert_eq!(e.variants[0].ollama_tag, e.id);
            assert!(e.variants.iter().all(|v| v.size_gb > 0.0));
            assert!(!e.usecases().is_empty(), "{} has no use case", e.id);
            if e.embedding {
                assert!(!e.tools && e.q_code == 0);
            }
        }
        for u in UseCase::ALL {
            assert!(c.iter().filter(|e| e.has_usecase(u)).count() >= 3, "too few models for {u:?}");
        }
    }

    /// Notes and licences carry their Turkish form, so the UI never shows catalog English in Turkish.
    #[test]
    fn notes_and_licences_have_turkish() {
        let c = catalog();
        assert!(c.iter().filter(|e| !e.note.is_empty()).count() >= 10);
        for e in &c {
            assert_eq!(e.note.is_empty(), e.note_tr.is_empty(), "{}", e.id);
            if !e.note.is_empty() {
                assert_ne!(e.note, e.note_tr, "{}", e.id);
            }
            assert!(!e.license_tr.is_empty(), "{}", e.id);
            if [LICENSE_SEE_PAGE.0, LICENSE_COMMUNITY.0].contains(&e.license) {
                assert_ne!(e.license, e.license_tr, "{} licence placeholder is not translated", e.id);
            }
        }
        let v = serde_json::to_value(c.iter().find(|e| e.id == "bge-m3").unwrap()).unwrap();
        assert_eq!(v["noteTr"], "çok dilli (Türkçe için iyi), uzun girdiler");
        assert_eq!(v["licenseTr"], "MIT");
    }
}
