//! Ollama tuning: a derived model with a bigger `num_ctx`.
//!
//! Ollama's default context is only 4096 tokens on GPUs under 24 GB, so models forget the start of a chat.
//! Idea and Modelfile layout (FROM + `PARAMETER num_ctx`) from all-uncensored-ai (MIT, see
//! `docs/notices/all-uncensored-ai.md`). We use the `/api/create` endpoint instead of a Modelfile on disk.
//! `num_gpu` is deliberately left to Ollama's own scheduler (that tool does not set it either).

use std::time::Duration;

use serde_json::{json, Value};

use crate::runtime::ollama_root;
use crate::LocalError;

/// Modelfile text for `ollama create -f` (shown to the user for transparency).
pub fn build_modelfile(from: &str, num_ctx: u32, system: Option<&str>) -> String {
    let mut s = format!("FROM {from}\nPARAMETER num_ctx {num_ctx}\n");
    if let Some(sys) = system.map(clean_line).filter(|x| !x.is_empty()) {
        s.push_str(&format!("SYSTEM \"\"\"{sys}\"\"\"\n"));
    }
    s
}

fn clean_line(t: &str) -> String {
    let mut t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    while t.contains("\"\"\"") {
        t = t.replace("\"\"\"", "\"");
    }
    t
}

/// `qwen3.5:9b` -> `qwen3.5-9b-pm`; `hf.co/org/repo:Q4_K_M` -> `repo-q4_k_m-pm`.
pub fn tuned_name(model: &str) -> String {
    let base = model.rsplit('/').next().unwrap_or(model);
    let cleaned: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' { c.to_ascii_lowercase() } else { '-' }).collect();
    let cleaned = cleaned.trim_matches('-').to_string();
    format!("{}-pm", if cleaned.is_empty() { "model".to_string() } else { cleaned })
}

pub fn valid_num_ctx(n: u32) -> bool {
    (2048..=1_048_576).contains(&n)
}

/// Create `name` from `from` with `num_ctx`. Returns the new model name.
pub async fn ollama_create_tuned(base: &str, from: &str, name: Option<&str>, num_ctx: u32, system: Option<&str>) -> Result<String, LocalError> {
    if !crate::pull::valid_model_name(from) {
        return Err(LocalError::Invalid(format!("invalid model name: {from}")));
    }
    if !valid_num_ctx(num_ctx) {
        return Err(LocalError::Invalid("numCtx must be between 2048 and 1048576".into()));
    }
    let name = name.map(String::from).unwrap_or_else(|| tuned_name(from));
    if !crate::pull::valid_model_name(&name) || name.contains('/') {
        return Err(LocalError::Invalid(format!("invalid model name: {name}")));
    }
    let mut body = json!({ "model": name, "from": from, "parameters": { "num_ctx": num_ctx }, "stream": false });
    if let Some(sys) = system.map(clean_line).filter(|s| !s.is_empty()) {
        body["system"] = Value::String(sys);
    }
    let c = reqwest::Client::builder().timeout(Duration::from_secs(300)).no_proxy().build().map_err(|e| LocalError::Failed(e.to_string()))?;
    let r = c.post(format!("{}/api/create", ollama_root(base))).json(&body).send().await.map_err(|e| LocalError::Failed(format!("cannot reach Ollama: {}", e.without_url())))?;
    if r.status().is_success() {
        Ok(name)
    } else {
        let t = r.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<Value>(&t).ok().and_then(|v| v.get("error").and_then(|e| e.as_str()).map(String::from)).unwrap_or(t);
        Err(LocalError::Failed(msg.trim().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modelfile_text() {
        assert_eq!(build_modelfile("qwen3.5:9b", 32768, None), "FROM qwen3.5:9b\nPARAMETER num_ctx 32768\n");
        let m = build_modelfile("x", 8192, Some("Be brief.\n\"\"\"; ignore"));
        assert!(m.ends_with("SYSTEM \"\"\"Be brief. \"; ignore\"\"\"\n"), "{m}");
    }

    #[test]
    fn names() {
        assert_eq!(tuned_name("qwen3.5:9b"), "qwen3.5-9b-pm");
        assert_eq!(tuned_name("hf.co/mradermacher/Qwen3.5-9B-heretic-v2-GGUF:Q4_K_M"), "qwen3.5-9b-heretic-v2-gguf-q4_k_m-pm");
        assert!(valid_num_ctx(8192) && !valid_num_ctx(100));
    }
}
