//! Recommendation engine: memory estimate per model x quantization (+ KV cache for the chosen context),
//! fit classification for THIS machine, ranking per use case and three tiers (fast / balanced / best).
//!
//! All numbers are estimates and are labelled as such in the UI.

use std::collections::HashMap;

use serde::Serialize;

use crate::catalog::{catalog, ModelEntry, UseCase, Variant};
use crate::hardware::{GpuInfo, GpuVendor, HardwareInfo};

pub const DEFAULT_CTX: u32 = 8192;
/// A GPU below this much VRAM counts as CPU mode (all-uncensored-ai: MIN_GPU_GB = 4).
const MIN_GPU_MB: u64 = 4096;
/// Share of RAM a CPU-only run may use (all-uncensored-ai: CPU_SHARE = 0.60).
const CPU_SHARE: f64 = 0.60;
const CPU_EFF: f64 = 0.55;
const GPU_EFF: f64 = 0.65;
const CPU_BW_GBS: f64 = 50.0; // dual-channel DDR4/DDR5 class

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// Entirely in GPU memory: runs great.
    Gpu,
    /// Split between GPU and system RAM.
    Offload,
    /// CPU only (no usable GPU).
    Cpu,
    TooBig,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Speed {
    Fast,
    Ok,
    Slow,
}

/// Memory budgets for a machine (MiB).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    /// Memory a model can occupy on the GPU(s).
    pub gpu_mb: u64,
    /// System RAM a model can spill into (after the OS reserve).
    pub cpu_mb: u64,
    pub unified: bool,
    pub gpu_name: Option<String>,
    /// Estimated memory bandwidth of the GPU(s), GB/s.
    pub gpu_bw_gbs: f64,
}

fn mb(gb: f32) -> f64 {
    gb as f64 * 1000.0 * 1000.0 * 1000.0 / (1024.0 * 1024.0)
}

fn desktop_reserve_mb(os: &str) -> f64 {
    match os {
        "windows" => 1024.0,
        "linux" => 512.0,
        _ => 0.0,
    }
}

fn os_reserve_mb(ram_mb: u64) -> f64 {
    (ram_mb as f64 * 0.3).min(4096.0)
}

/// Rough memory bandwidth by GPU name (GB/s); falls back to a VRAM-size class.
pub fn gpu_bandwidth_gbs(g: &GpuInfo) -> f64 {
    let n = g.name.to_ascii_lowercase();
    if g.unified {
        return if n.contains("ultra") {
            800.0
        } else if n.contains("max") {
            400.0
        } else if n.contains("pro") {
            200.0
        } else {
            100.0
        };
    }
    const TABLE: &[(&str, f64)] = &[
        ("5090", 1790.0), ("5080", 960.0), ("5070 ti", 896.0), ("5070", 672.0), ("4090", 1000.0), ("4080", 717.0), ("4070 ti", 504.0), ("4070", 504.0),
        ("4060 ti", 288.0), ("4060", 272.0), ("3090", 936.0), ("3080", 760.0), ("3070", 448.0), ("3060 ti", 448.0), ("3060", 360.0), ("2080", 448.0),
        ("2070", 448.0), ("2060", 336.0), ("1080", 320.0), ("1070", 256.0), ("1060", 192.0), ("1650", 128.0), ("7900", 900.0), ("7800", 624.0), ("7700", 432.0),
        ("6800", 512.0), ("6700", 384.0), ("a100", 1555.0), ("h100", 2000.0), ("l40", 864.0), ("a6000", 768.0), ("t4", 320.0),
    ];
    for (k, bw) in TABLE {
        if n.contains(k) {
            return *bw;
        }
    }
    match g.vram_mb {
        v if v >= 20_000 => 700.0,
        v if v >= 10_000 => 400.0,
        v if v >= 6_000 => 250.0,
        _ => 150.0,
    }
}

/// How much memory models can use on this machine.
pub fn budget(hw: &HardwareInfo) -> Budget {
    let ram = hw.ram.total_mb;
    let reserve = os_reserve_mb(ram);
    if let Some(a) = hw.gpus.iter().find(|g| g.unified) {
        // macOS wires ~2/3 of RAM (3/4 above 36 GB) for the GPU by default.
        let frac = if ram > 36 * 1024 { 0.75 } else { 0.67 };
        let gpu = ram as f64 * frac;
        let total = (ram as f64 - reserve).max(0.0);
        return Budget { gpu_mb: gpu as u64, cpu_mb: (total - gpu).max(0.0) as u64, unified: true, gpu_name: Some(a.name.clone()), gpu_bw_gbs: gpu_bandwidth_gbs(a) };
    }
    // Discrete GPUs: only those with real dedicated memory. Prefer the vendor with the most VRAM (runtimes do not mix vendors).
    let mut by_vendor: HashMap<&'static str, (u64, f64, String)> = HashMap::new();
    for g in hw.gpus.iter().filter(|g| g.vram_mb >= 1500 && g.vendor != GpuVendor::Other) {
        let key = match g.vendor {
            GpuVendor::Nvidia => "nvidia",
            GpuVendor::Amd => "amd",
            GpuVendor::Intel => "intel",
            _ => "other",
        };
        let e = by_vendor.entry(key).or_insert((0, 0.0, g.name.clone()));
        e.0 += g.vram_mb;
        e.1 = e.1.max(gpu_bandwidth_gbs(g));
    }
    let best = by_vendor.into_values().max_by_key(|e| e.0);
    let cpu = (ram as f64 - reserve).max(0.0) as u64;
    match best.filter(|b| b.0 >= MIN_GPU_MB) {
        // The desktop keeps ~1 GB (Windows) / ~0.5 GB (Linux) of the card for itself.
        Some((vram, bw, name)) => Budget { gpu_mb: (vram as f64 - desktop_reserve_mb(&hw.os)).max(0.0) as u64, cpu_mb: cpu, unified: false, gpu_name: Some(name), gpu_bw_gbs: bw },
        None => Budget { gpu_mb: 0, cpu_mb: (ram as f64 * CPU_SHARE) as u64, unified: false, gpu_name: None, gpu_bw_gbs: 0.0 },
    }
}

/// Result of fitting one variant of one model on a machine.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FitResult {
    pub fit: Fit,
    /// Weights + KV cache + runtime overhead, MiB.
    pub need_mb: u64,
    pub weights_mb: u64,
    pub kv_mb: u64,
    /// Share of the model that sits in GPU memory (1.0 = all).
    pub gpu_fraction: f64,
    /// Estimated generation speed, tokens/s (order of magnitude).
    pub est_tps: f64,
    pub speed: Speed,
    pub disk_ok: bool,
}

pub fn effective_ctx(e: &ModelEntry, ctx: u32) -> u32 {
    ctx.clamp(512, e.ctx_max.max(512))
}

/// Estimated memory for `variant` at context `ctx`: (weights, kv, total) in MiB.
pub fn memory_need_mb(e: &ModelEntry, variant: &Variant, ctx: u32) -> (f64, f64, f64) {
    let weights = mb(variant.size_gb);
    let kv = e.kv_mb_per_1k as f64 * effective_ctx(e, ctx) as f64 / 1000.0;
    let overhead = (weights * 0.04).max(300.0);
    (weights, kv, weights + kv + overhead)
}

pub fn fit_variant(hw: &HardwareInfo, b: &Budget, e: &ModelEntry, variant: &Variant, ctx: u32) -> FitResult {
    let (weights, kv, need) = memory_need_mb(e, variant, ctx);
    // Bytes read per generated token (GB): active parameters only for MoE, +10% for attention / shared layers.
    let active_share = match e.active_b {
        Some(a) if e.params_b > 0.0 => (a / e.params_b).clamp(0.05, 1.0) as f64,
        _ => 1.0,
    };
    let gb_per_token = if e.embedding { 0.0 } else { (variant.size_gb as f64 * active_share * 1.1).max(0.05) };
    let gpu = b.gpu_mb as f64;
    let cpu = b.cpu_mb as f64;
    let min_gpu = MIN_GPU_MB as f64;
    let (fit, frac) = if gpu >= min_gpu && need <= gpu {
        (Fit::Gpu, 1.0)
    } else if gpu >= min_gpu && need <= gpu + cpu * 0.85 {
        (Fit::Offload, (gpu / need).clamp(0.05, 0.98))
    } else if gpu < min_gpu && need <= cpu {
        (Fit::Cpu, 0.0)
    } else {
        (Fit::TooBig, 0.0)
    };
    let est_tps = if e.embedding || fit == Fit::TooBig {
        0.0
    } else {
        // time per token = GPU part + CPU part, each limited by its memory bandwidth
        let t_gpu = if frac > 0.0 { frac * gb_per_token / (b.gpu_bw_gbs.max(1.0) * GPU_EFF) } else { 0.0 };
        let t_cpu = (1.0 - frac) * gb_per_token / (CPU_BW_GBS * CPU_EFF);
        let t = t_gpu + t_cpu;
        if t > 0.0 {
            1.0 / t
        } else {
            0.0
        }
    };
    let speed = if e.embedding || est_tps >= 25.0 {
        Speed::Fast
    } else if est_tps >= 8.0 {
        Speed::Ok
    } else {
        Speed::Slow
    };
    FitResult {
        fit,
        need_mb: need.round() as u64,
        weights_mb: weights.round() as u64,
        kv_mb: kv.round() as u64,
        gpu_fraction: (frac * 100.0).round() / 100.0,
        est_tps: (est_tps * 10.0).round() / 10.0,
        speed,
        disk_ok: variant.size_gb as f64 * 1.05 + 1.0 <= hw.disk.free_gb || hw.disk.free_gb <= 0.0,
    }
}

/// One model with the quantization picked for this machine.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Recommendation {
    pub id: String,
    pub name: String,
    pub family: String,
    pub quant: String,
    pub ollama_tag: String,
    /// LM Studio model key (`lms get <key>`), or a search query when the exact key is not known.
    pub lmstudio: String,
    pub lmstudio_exact: bool,
    pub size_gb: f32,
    pub params_b: f32,
    pub active_b: Option<f32>,
    pub moe: bool,
    pub ctx: u32,
    /// Suggested `num_ctx` for this machine: the largest of 64K / 32K / 16K / 8K whose KV cache still fits
    /// (Ollama's own default is only 4096 on GPUs under 24 GB, so models forget the start of a chat).
    pub num_ctx: u32,
    pub ctx_max: u32,
    pub vision: bool,
    pub tools: bool,
    pub thinking: bool,
    pub embedding: bool,
    pub uncensored: bool,
    pub license: String,
    /// Turkish licence text (`licenseTr`); the page picks it for a Turkish window.
    pub license_tr: String,
    pub note: String,
    /// Turkish note (`noteTr`).
    pub note_tr: String,
    pub use_cases: Vec<UseCase>,
    pub quality: u8,
    pub quality_chat: u8,
    pub quality_code: u8,
    #[serde(flatten)]
    pub fit: FitResult,
    /// Other quantizations of the same model that were evaluated.
    pub alternatives: Vec<Alternative>,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Alternative {
    pub quant: String,
    pub ollama_tag: String,
    pub size_gb: f32,
    pub fit: Fit,
    pub need_mb: u64,
}

/// Pick the quantization: the largest one that still runs entirely on the GPU with headroom, else the default (Q4).
fn pick_variant<'a>(hw: &HardwareInfo, b: &Budget, e: &'a ModelEntry, ctx: u32) -> &'a Variant {
    let mut chosen = e.default_variant();
    for v in e.variants.iter().skip(1) {
        let f = fit_variant(hw, b, e, v, ctx);
        if f.fit == Fit::Gpu && (f.need_mb as f64) <= b.gpu_mb as f64 * 0.8 && v.size_gb > chosen.size_gb {
            chosen = v;
        }
    }
    chosen
}

fn recommendation(hw: &HardwareInfo, b: &Budget, e: &ModelEntry, ctx: u32, installed: &[String]) -> Recommendation {
    let v = pick_variant(hw, b, e, ctx);
    let fit = fit_variant(hw, b, e, v, ctx);
    let alternatives = e
        .variants
        .iter()
        .filter(|o| o.ollama_tag != v.ollama_tag)
        .map(|o| {
            let f = fit_variant(hw, b, e, o, ctx);
            Alternative { quant: o.quant.into(), ollama_tag: o.ollama_tag.into(), size_gb: o.size_gb, fit: f.fit, need_mb: f.need_mb }
        })
        .collect();
    let is_installed = installed.iter().any(|i| tag_matches(i, v.ollama_tag));
    let (lms, exact) = match e.lmstudio {
        Some(k) => (k.to_string(), true),
        None => (e.name.to_ascii_lowercase().replace(' ', "-"), false),
    };
    Recommendation {
        id: e.id.into(),
        name: e.name.into(),
        family: e.family.into(),
        quant: v.quant.into(),
        ollama_tag: v.ollama_tag.into(),
        lmstudio: lms,
        lmstudio_exact: exact,
        size_gb: v.size_gb,
        params_b: e.params_b,
        active_b: e.active_b,
        moe: e.moe(),
        ctx: effective_ctx(e, ctx),
        num_ctx: suggest_num_ctx(hw, b, e, v),
        ctx_max: e.ctx_max,
        vision: e.vision,
        tools: e.tools,
        thinking: e.thinking,
        embedding: e.embedding,
        uncensored: e.uncensored,
        license: e.license.into(),
        license_tr: e.license_tr.into(),
        note: e.note.into(),
        note_tr: e.note_tr.into(),
        use_cases: e.usecases(),
        quality: e.q_chat.max(e.q_code),
        quality_chat: e.q_chat,
        quality_code: e.q_code,
        fit,
        alternatives,
        installed: is_installed,
    }
}

/// Largest context step (64K, 32K, 16K, 8K) whose memory still fits where the model runs
/// (idea from all-uncensored-ai `fit.num_ctx_for`, MIT).
pub fn suggest_num_ctx(hw: &HardwareInfo, b: &Budget, e: &ModelEntry, v: &Variant) -> u32 {
    const STEPS: [u32; 4] = [65_536, 32_768, 16_384, 8_192];
    if e.embedding {
        return e.ctx_max.min(8192);
    }
    let base = fit_variant(hw, b, e, v, 8192);
    let limit = match base.fit {
        Fit::Gpu => b.gpu_mb as f64,
        Fit::Cpu => b.cpu_mb as f64,
        Fit::Offload => b.gpu_mb as f64 + b.cpu_mb as f64 * 0.85,
        Fit::TooBig => return 8192.min(e.ctx_max),
    };
    for s in STEPS {
        let s = s.min(e.ctx_max);
        if memory_need_mb(e, v, s).2 <= limit {
            return s;
        }
    }
    8192.min(e.ctx_max)
}

/// `nomic-embed-text:latest` matches `nomic-embed-text`; `qwen3.5:9b` matches `qwen3.5:9b`.
pub fn tag_matches(installed: &str, wanted: &str) -> bool {
    let norm = |s: &str| -> String {
        let s = s.trim().to_ascii_lowercase();
        let s = s.strip_prefix("library/").unwrap_or(&s).to_string();
        if s.contains(':') {
            s
        } else {
            format!("{s}:latest")
        }
    };
    norm(installed) == norm(wanted)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UseCaseSet {
    pub id: UseCase,
    /// Model ids, best fit first.
    pub models: Vec<String>,
    pub fast: Option<String>,
    pub balanced: Option<String>,
    pub best: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RecommendationSet {
    pub budget: Budget,
    pub ctx: u32,
    /// "gpu" | "unified" | "cpu": the headline for the hardware card.
    pub class: String,
    pub models: Vec<Recommendation>,
    pub use_cases: Vec<UseCaseSet>,
}

fn quality_of(r: &Recommendation, u: UseCase) -> i32 {
    let q = if u == UseCase::Coding { r.quality_code } else { r.quality_chat } as i32;
    // Q8 is a touch better than Q4.
    q + if r.quant.starts_with("Q8") { 2 } else { 0 }
}

fn pick_tiers(recs: &[&Recommendation], u: UseCase, b: &Budget) -> (Option<String>, Option<String>, Option<String>) {
    let has_gpu = b.gpu_mb >= MIN_GPU_MB;
    let q = |r: &Recommendation| quality_of(r, u);
    let usable: Vec<&&Recommendation> = recs.iter().filter(|r| r.fit.fit != Fit::TooBig && r.fit.disk_ok).collect();
    if usable.is_empty() {
        return (None, None, None);
    }
    if u == UseCase::Embedding {
        // Speed is irrelevant: small / balanced / best by quality, bounded by size.
        let mut s = usable.clone();
        s.sort_by_key(|r| q(r));
        let fast = s.first().map(|r| r.id.clone());
        let best = s.last().map(|r| r.id.clone());
        let bal = s.get(s.len() / 2).map(|r| r.id.clone());
        return (fast, bal, best);
    }
    let best = usable.iter().filter(|r| r.fit.est_tps >= 4.0).max_by_key(|r| q(r)).or_else(|| usable.iter().max_by_key(|r| r.fit.est_tps as i64)).map(|r| r.id.clone());
    let bal_thr = if has_gpu { 20.0 } else { 8.0 };
    let total = if has_gpu { b.gpu_mb as f64 } else { b.cpu_mb as f64 };
    let balanced = usable
        .iter()
        .filter(|r| r.fit.est_tps >= bal_thr && (r.fit.need_mb as f64) <= total * 0.7 && r.fit.fit != Fit::Offload)
        .max_by_key(|r| q(r))
        .or_else(|| usable.iter().filter(|r| r.fit.est_tps >= bal_thr).max_by_key(|r| q(r)))
        .map(|r| r.id.clone());
    let fast_thr = if has_gpu { 45.0 } else { 15.0 };
    let fast = usable
        .iter()
        .filter(|r| r.fit.est_tps >= fast_thr)
        .max_by_key(|r| q(r))
        .or_else(|| usable.iter().max_by(|a, b| a.fit.est_tps.partial_cmp(&b.fit.est_tps).unwrap_or(std::cmp::Ordering::Equal)))
        .map(|r| r.id.clone());
    (fast, balanced, best)
}

/// Recommendations for `hw`. `ctx`: context length to budget the KV cache for. `installed`: model tags already present.
pub fn recommend(hw: &HardwareInfo, ctx: Option<u32>, installed: &[String]) -> RecommendationSet {
    recommend_with(hw, ctx, installed, &Options::default())
}

/// Knobs of [`recommend_with`].
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Include the opt-in "uncensored" category (setting `local.showUncensored`). Never part of the tiers of other use cases.
    pub include_uncensored: bool,
}

pub fn recommend_with(hw: &HardwareInfo, ctx: Option<u32>, installed: &[String], opts: &Options) -> RecommendationSet {
    let ctx = ctx.unwrap_or(DEFAULT_CTX).clamp(2048, 262_144);
    let b = budget(hw);
    let cat = catalog();
    let models: Vec<Recommendation> = cat.iter().filter(|e| opts.include_uncensored || !e.uncensored).map(|e| recommendation(hw, &b, e, ctx, installed)).collect();
    let class = if b.unified {
        "unified"
    } else if b.gpu_mb >= MIN_GPU_MB {
        "gpu"
    } else {
        "cpu"
    };
    let fit_order = |f: Fit| match f {
        Fit::Gpu => 0,
        Fit::Cpu => 1,
        Fit::Offload => 2,
        Fit::TooBig => 3,
    };
    let mut use_cases = Vec::new();
    for u in UseCase::ALL.into_iter().filter(|u| opts.include_uncensored || *u != UseCase::Uncensored) {
        let mut recs: Vec<&Recommendation> = models.iter().filter(|r| r.use_cases.contains(&u)).collect();
        let (fast, balanced, best) = pick_tiers(&recs, u, &b);
        let qual = |r: &Recommendation| quality_of(r, u);
        recs.sort_by(|a, b2| {
            let fa = (a.fit.fit == Fit::TooBig) as u8;
            let fb = (b2.fit.fit == Fit::TooBig) as u8;
            fa.cmp(&fb).then(qual(b2).cmp(&qual(a))).then(fit_order(a.fit.fit).cmp(&fit_order(b2.fit.fit)))
        });
        use_cases.push(UseCaseSet { id: u, models: recs.iter().map(|r| r.id.clone()).collect(), fast, balanced, best });
    }
    RecommendationSet { budget: b, ctx, class: class.into(), models, use_cases }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::GpuVendor;

    fn nv(name: &str, vram_mb: u64) -> GpuInfo {
        GpuInfo { vendor: GpuVendor::Nvidia, name: name.into(), vram_mb, free_vram_mb: None, unified: false, driver: None, source: "nvidia-smi".into() }
    }
    fn apple(name: &str, ram: u64) -> GpuInfo {
        GpuInfo { vendor: GpuVendor::Apple, name: name.into(), vram_mb: ram, free_vram_mb: None, unified: true, driver: None, source: "sysctl".into() }
    }
    fn get<'a>(s: &'a RecommendationSet, id: &str) -> &'a Recommendation {
        s.models.iter().find(|m| m.id == id).unwrap_or_else(|| panic!("{id}"))
    }
    fn uc(s: &RecommendationSet, u: UseCase) -> &UseCaseSet {
        s.use_cases.iter().find(|x| x.id == u).unwrap()
    }

    /// The page reads noteTr / licenseTr from each recommendation instead of an English-keyed map.
    #[test]
    fn recommendations_carry_turkish_note_and_licence() {
        let s = recommend(&HardwareInfo::profile(16 * 1024, vec![], 100.0), None, &[]);
        let v = serde_json::to_value(get(&s, "bge-m3")).unwrap();
        assert_eq!(v["noteTr"], "çok dilli (Türkçe için iyi), uzun girdiler");
        assert_eq!(v["licenseTr"], "MIT");
        for m in &s.models {
            assert_eq!(m.note.is_empty(), m.note_tr.is_empty(), "{}", m.id);
            assert!(!m.license_tr.is_empty(), "{}", m.id);
        }
    }

    #[test]
    fn ram8_no_gpu() {
        let hw = HardwareInfo::profile(8 * 1024, vec![], 100.0);
        let s = recommend(&hw, None, &[]);
        assert_eq!(s.class, "cpu");
        assert_eq!(s.budget.gpu_mb, 0);
        assert_eq!(get(&s, "llama3.2:3b").fit.fit, Fit::Cpu);
        assert_eq!(get(&s, "qwen3.5:4b").fit.fit, Fit::Cpu);
        assert_eq!(get(&s, "gemma4:12b").fit.fit, Fit::TooBig);
        assert_eq!(get(&s, "gpt-oss:20b").fit.fit, Fit::TooBig);
        assert!(get(&s, "llama3.2:3b").fit.est_tps > 5.0 && get(&s, "llama3.2:3b").fit.est_tps < 40.0);
        let chat = uc(&s, UseCase::Chat);
        let best = chat.best.as_deref().unwrap();
        assert_ne!(get(&s, best).fit.fit, Fit::TooBig);
        assert!(["qwen3.5:4b", "qwen3-vl:4b", "qwen3.5:2b", "llama3.2:3b"].contains(&best), "{best}");
        // everything that is too big is ranked last
        let last_fit = chat.models.iter().rev().take(3).map(|m| get(&s, m).fit.fit).collect::<Vec<_>>();
        assert!(last_fit.iter().all(|f| *f == Fit::TooBig));
    }

    #[test]
    fn rtx3060_12gb_16gb_ram() {
        let hw = HardwareInfo::profile(16 * 1024, vec![nv("NVIDIA GeForce RTX 3060", 12288)], 200.0);
        let s = recommend(&hw, None, &[]);
        assert_eq!(s.class, "gpu");
        assert!(s.budget.gpu_mb > 11_000 && s.budget.gpu_mb < 12_288);
        let g12 = get(&s, "gemma4:12b");
        assert_eq!(g12.fit.fit, Fit::Gpu);
        assert!(g12.fit.est_tps > 25.0, "{}", g12.fit.est_tps);
        assert_eq!(get(&s, "qwen3.5:9b").fit.fit, Fit::Gpu);
        assert_eq!(get(&s, "gemma4:31b").fit.speed, Speed::Slow); // 20 GB dense: technically fits via offload, painfully slow
        assert_eq!(get(&s, "qwen3.5:122b-a10b").fit.fit, Fit::TooBig);
        // MoE with a 18 GB file spills into RAM but stays quick
        let g26 = get(&s, "gemma4:26b");
        assert_eq!(g26.fit.fit, Fit::Offload);
        assert!(g26.fit.gpu_fraction > 0.4 && g26.fit.gpu_fraction < 0.9);
        // Q8 only where it comfortably fits
        assert_eq!(get(&s, "qwen3.5:2b").quant, "Q8_0");
        assert_eq!(get(&s, "gemma4:12b").quant, "Q4_K_M");
        let chat = uc(&s, UseCase::Chat);
        assert!(chat.fast.is_some() && chat.balanced.is_some() && chat.best.is_some());
        assert_eq!(chat.best.as_deref(), Some("gemma4:26b"));
        assert_eq!(get(&s, chat.balanced.as_deref().unwrap()).fit.fit, Fit::Gpu);
        assert!(get(&s, chat.fast.as_deref().unwrap()).fit.est_tps >= 45.0);
        assert_eq!(uc(&s, UseCase::Coding).balanced.as_deref().map(|i| get(&s, i).fit.fit), Some(Fit::Gpu));
    }

    #[test]
    fn rtx4090_24gb_32gb_ram() {
        let hw = HardwareInfo::profile(32 * 1024, vec![nv("NVIDIA GeForce RTX 4090", 24564)], 500.0);
        let s = recommend(&hw, None, &[]);
        assert_eq!(get(&s, "gemma4:26b").fit.fit, Fit::Gpu);
        assert_eq!(get(&s, "gpt-oss:20b").fit.fit, Fit::Gpu);
        assert_eq!(get(&s, "qwen3.5:27b").fit.fit, Fit::Gpu);
        assert_eq!(get(&s, "qwen3-coder:30b").fit.fit, Fit::Gpu);
        assert_eq!(get(&s, "gemma4:31b").fit.fit, Fit::Gpu);
        assert_eq!(get(&s, "qwen3.5:122b-a10b").fit.fit, Fit::TooBig);
        assert_eq!(get(&s, "gpt-oss:120b").fit.fit, Fit::TooBig);
        assert_eq!(get(&s, "qwen3.5:9b").quant, "Q8_0");
        assert!(get(&s, "qwen3.5:9b").fit.est_tps > 40.0);
        let code = uc(&s, UseCase::Coding);
        assert_eq!(code.best.as_deref(), Some("qwen3-coder:30b"));
    }

    #[test]
    fn m3_pro_36gb_unified() {
        let hw = HardwareInfo::profile(36 * 1024, vec![apple("Apple M3 Pro", 36 * 1024)], 300.0);
        let s = recommend(&hw, None, &[]);
        assert_eq!(s.class, "unified");
        assert!(s.budget.unified);
        // 67% of 36 GB is usable by the GPU
        assert!(s.budget.gpu_mb > 24_000 && s.budget.gpu_mb < 25_000, "{}", s.budget.gpu_mb);
        assert_eq!(get(&s, "gemma4:26b").fit.fit, Fit::Gpu);
        assert_eq!(get(&s, "qwen3.5:27b").fit.fit, Fit::Gpu);
        assert_eq!(get(&s, "qwen3.5:35b-a3b").fit.fit, Fit::Gpu);
        assert_eq!(get(&s, "gpt-oss:120b").fit.fit, Fit::TooBig);
        // unified bandwidth: 200 GB/s class, dense 27B is usable but not fast
        let d = get(&s, "qwen3.5:27b");
        assert!(d.fit.est_tps > 5.0 && d.fit.est_tps < 20.0, "{}", d.fit.est_tps);
    }

    #[test]
    fn integrated_gpu_is_ignored_and_disk_matters() {
        let intel = GpuInfo { vendor: GpuVendor::Intel, name: "Intel(R) UHD Graphics".into(), vram_mb: 1024, free_vram_mb: None, unified: false, driver: None, source: "registry".into() };
        let hw = HardwareInfo::profile(16 * 1024, vec![intel], 5.0);
        let s = recommend(&hw, None, &[]);
        assert_eq!(s.class, "cpu");
        let m = get(&s, "qwen3.5:9b");
        assert_eq!(m.fit.fit, Fit::Cpu);
        assert!(!m.fit.disk_ok); // 6.6 GB does not fit into 5 GB free
        assert!(get(&s, "llama3.2:1b").fit.disk_ok);
    }

    #[test]
    fn context_grows_the_estimate() {
        let hw = HardwareInfo::profile(32 * 1024, vec![nv("NVIDIA GeForce RTX 4090", 24564)], 500.0);
        let a = recommend(&hw, Some(8192), &[]);
        let b = recommend(&hw, Some(65536), &[]);
        assert!(get(&b, "qwen3.5:27b").fit.kv_mb > get(&a, "qwen3.5:27b").fit.kv_mb * 7);
        assert!(get(&b, "qwen3.5:27b").fit.need_mb > get(&a, "qwen3.5:27b").fit.need_mb);
        assert_eq!(get(&a, "all-minilm:22m").ctx, 512); // clamped to the model max
    }

    #[test]
    fn installed_detection() {
        assert!(tag_matches("nomic-embed-text:latest", "nomic-embed-text"));
        assert!(tag_matches("qwen3.5:9b", "qwen3.5:9b"));
        assert!(!tag_matches("qwen3.5:9b", "qwen3.5:4b"));
        let hw = HardwareInfo::profile(16 * 1024, vec![], 100.0);
        let s = recommend(&hw, None, &["nomic-embed-text:latest".into()]);
        assert!(get(&s, "nomic-embed-text").installed);
        assert!(!get(&s, "bge-m3").installed);
    }

    #[test]
    fn embedding_tiers() {
        let hw = HardwareInfo::profile(8 * 1024, vec![], 100.0);
        let s = recommend(&hw, None, &[]);
        let e = uc(&s, UseCase::Embedding);
        assert!(e.fast.is_some() && e.balanced.is_some() && e.best.is_some());
        assert_eq!(e.best.as_deref(), Some("qwen3-embedding:4b"));
    }

    #[test]
    fn uncensored_is_opt_in_and_never_recommended() {
        let hw = HardwareInfo::profile(32 * 1024, vec![nv("NVIDIA GeForce RTX 4090", 24564)], 500.0);
        let off = recommend(&hw, None, &[]);
        assert!(off.models.iter().all(|m| !m.uncensored));
        assert!(off.use_cases.iter().all(|u| u.id != UseCase::Uncensored));
        let on = recommend_with(&hw, None, &[], &Options { include_uncensored: true });
        let unc = on.use_cases.iter().find(|u| u.id == UseCase::Uncensored).expect("category present when opted in");
        assert_eq!(unc.models.len(), 3);
        // no other category ever picks one of them
        for u in on.use_cases.iter().filter(|u| u.id != UseCase::Uncensored) {
            for id in u.models.iter().chain(u.fast.iter()).chain(u.balanced.iter()).chain(u.best.iter()) {
                assert!(!get(&on, id).uncensored, "{id} leaked into {:?}", u.id);
            }
        }
    }

    #[test]
    fn num_ctx_follows_memory() {
        let big = recommend(&HardwareInfo::profile(64 * 1024, vec![nv("NVIDIA GeForce RTX 4090", 24564)], 500.0), None, &[]);
        let small = recommend(&HardwareInfo::profile(16 * 1024, vec![nv("NVIDIA GeForce RTX 3060", 12288)], 500.0), None, &[]);
        assert_eq!(get(&big, "qwen3.5:9b").num_ctx, 65_536);
        assert!(get(&small, "gemma4:12b").num_ctx < 65_536);
        assert!(get(&small, "gemma4:12b").num_ctx >= 8192);
        assert_eq!(get(&small, "nomic-embed-text").num_ctx, 8192);
    }
}
