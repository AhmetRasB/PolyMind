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

/// The name a tuned copy of `from` is saved under: `name`, or one made from `from`. Never `from` itself: the original
/// would be replaced by the copy.
pub fn target_name(from: &str, name: Option<&str>) -> Result<String, LocalError> {
    let name = name.map(String::from).unwrap_or_else(|| tuned_name(from));
    if !crate::pull::valid_model_name(&name) || name.contains('/') {
        return Err(LocalError::Invalid(format!("invalid model name: {name}")));
    }
    if full_name(&name) == full_name(from) {
        return Err(LocalError::Invalid(SAME_NAME.into()));
    }
    Ok(name)
}

/// Ollama ignores the case, and a name without a tag means `:latest`.
fn full_name(n: &str) -> String {
    if n.contains(':') { n.to_ascii_lowercase() } else { format!("{}:latest", n.to_ascii_lowercase()) }
}

/// Refuse a copy of `from` that would replace another installed model without a word. The name made from `from`
/// itself is an earlier tuned copy of it, which tuning again is meant to replace.
pub fn check_free<'a>(from: &str, name: &str, installed: impl IntoIterator<Item = &'a str>) -> Result<(), LocalError> {
    let wanted = full_name(name);
    if wanted != full_name(&tuned_name(from)) && installed.into_iter().any(|m| full_name(m) == wanted) {
        return Err(LocalError::Invalid(format!("{name}{NAME_TAKEN}")));
    }
    Ok(())
}

/// End of the [`LocalError::Invalid`] text of [`check_free`].
pub const NAME_TAKEN: &str = " is already installed";

/// [`LocalError::Invalid`] text of [`target_name`] when the copy would replace the original.
pub const SAME_NAME: &str = "the new model needs a name of its own, not the name of the model it is made from";

/// Create `name` from `from` with `num_ctx`. Returns the new model name.
pub async fn ollama_create_tuned(base: &str, from: &str, name: Option<&str>, num_ctx: u32, system: Option<&str>) -> Result<String, LocalError> {
    if !crate::pull::valid_model_name(from) {
        return Err(LocalError::Invalid(format!("invalid model name: {from}")));
    }
    if !valid_num_ctx(num_ctx) {
        return Err(LocalError::Invalid("numCtx must be between 2048 and 1048576".into()));
    }
    let name = target_name(from, name)?;
    let c = reqwest::Client::builder().timeout(Duration::from_secs(300)).no_proxy().build().map_err(|e| LocalError::Failed(e.to_string()))?;
    let unreachable = |e: reqwest::Error| LocalError::Failed(format!("cannot reach Ollama: {}", e.without_url()));
    // Not knowing what is installed is no reason to risk replacing it.
    let tags: Value = c.get(format!("{}/api/tags", ollama_root(base))).timeout(Duration::from_secs(20)).send().await.and_then(|r| r.error_for_status()).map_err(unreachable)?.json().await.map_err(unreachable)?;
    check_free(from, &name, crate::runtime::parse_ollama_tags(&tags).iter().map(|m| m.id.as_str()))?;
    let mut body = json!({ "model": name, "from": from, "parameters": { "num_ctx": num_ctx }, "stream": false });
    if let Some(sys) = system.map(clean_line).filter(|s| !s.is_empty()) {
        body["system"] = Value::String(sys);
    }
    let r = c.post(format!("{}/api/create", ollama_root(base))).json(&body).send().await.map_err(unreachable)?;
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
    fn a_tuned_copy_never_replaces_its_source() {
        assert_eq!(target_name("qwen3:8b", None).unwrap(), "qwen3-8b-pm");
        assert_eq!(target_name("qwen3:8b", Some("mine")).unwrap(), "mine");
        for (from, name) in [("qwen3:8b", "qwen3:8b"), ("qwen3:8b", "Qwen3:8B"), ("qwen3", "qwen3:latest"), ("qwen3:latest", "qwen3")] {
            assert!(matches!(target_name(from, Some(name)), Err(LocalError::Invalid(m)) if m == SAME_NAME), "{from} {name}");
        }
        for bad in ["../evil", "a/b", "..", "x:..", "a b", ""] {
            assert!(target_name("qwen3:8b", Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_tuned_copy_never_replaces_another_model() {
        let installed = ["qwen3:8b", "mine:latest", "qwen3-8b-pm:latest"];
        for taken in ["mine", "MINE", "mine:latest"] {
            assert!(matches!(check_free("qwen3:8b", taken, installed), Err(LocalError::Invalid(m)) if m.ends_with(NAME_TAKEN)), "{taken}");
        }
        assert!(check_free("qwen3:8b", "mine:v2", installed).is_ok());
        // tuning again with another length replaces the earlier copy
        assert!(check_free("qwen3:8b", "qwen3-8b-pm", installed).is_ok());
        assert!(check_free("llama3:8b", "qwen3-8b-pm", installed).is_err());
    }

    #[test]
    fn model_names_have_no_path_steps() {
        use crate::pull::valid_model_name;
        for ok in ["qwen3.5:9b", "hf.co/org/repo-GGUF:Q4_K_M", "https://huggingface.co/org/repo", "a..b"] {
            assert!(valid_model_name(ok), "{ok}");
        }
        for bad in ["../../etc", "a/../b", "..", "./x", "x:..", "", "-x"] {
            assert!(!valid_model_name(bad), "{bad}");
        }
    }

    #[test]
    fn names() {
        assert_eq!(tuned_name("qwen3.5:9b"), "qwen3.5-9b-pm");
        assert_eq!(tuned_name("hf.co/mradermacher/Qwen3.5-9B-heretic-v2-GGUF:Q4_K_M"), "qwen3.5-9b-heretic-v2-gguf-q4_k_m-pm");
        assert!(valid_num_ctx(8192) && !valid_num_ctx(100));
    }
}
