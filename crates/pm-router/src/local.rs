//! Detection of local model runtimes (Ollama, LM Studio, llama.cpp, vLLM, Jan).

use std::path::PathBuf;
use std::time::Duration;

use pm_types::*;
use serde::{Deserialize, Serialize};

use crate::Router;

const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LocalRuntime {
    /// ollama | lmstudio | llamacpp | vllm | jan
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub running: bool,
    pub installed: bool,
    pub models: Vec<String>,
    pub install_url: String,
}

struct Spec {
    id: &'static str,
    name: &'static str,
    default_base: &'static str,
    install_url: &'static str,
}

const SPECS: &[Spec] = &[
    Spec { id: "ollama", name: "Ollama", default_base: "http://localhost:11434", install_url: "https://ollama.com/download" },
    Spec { id: "lmstudio", name: "LM Studio", default_base: "http://localhost:1234/v1", install_url: "https://lmstudio.ai" },
    Spec {
        id: "llamacpp",
        name: "llama.cpp server",
        default_base: "http://localhost:8080/v1",
        install_url: "https://github.com/ggml-org/llama.cpp/releases",
    },
    Spec { id: "vllm", name: "vLLM", default_base: "http://localhost:8000/v1", install_url: "https://docs.vllm.ai/en/latest/getting_started/installation.html" },
    Spec { id: "jan", name: "Jan", default_base: "http://localhost:1337/v1", install_url: "https://jan.ai" },
];

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Blocking filesystem / PATH checks.
fn is_installed(id: &str) -> bool {
    let on_path = |names: &[&str]| names.iter().any(|n| which::which(n).is_ok());
    let any_exists = |paths: Vec<PathBuf>| paths.iter().any(|p| p.exists());
    let home = env_dir("USERPROFILE").or_else(|| env_dir("HOME"));
    let local_app = env_dir("LOCALAPPDATA");
    match id {
        "ollama" => {
            on_path(&["ollama"])
                || any_exists(vec![
                    PathBuf::from("/Applications/Ollama.app"),
                    local_app.clone().map(|d| d.join("Programs").join("Ollama").join("ollama.exe")).unwrap_or_default(),
                ])
        }
        "lmstudio" => {
            on_path(&["lms"])
                || any_exists(vec![
                    PathBuf::from("/Applications/LM Studio.app"),
                    local_app.clone().map(|d| d.join("Programs").join("LM Studio")).unwrap_or_default(),
                    home.clone().map(|d| d.join(".lmstudio").join("bin")).unwrap_or_default(),
                ])
        }
        "llamacpp" => on_path(&["llama-server", "llama-cpp-server"]),
        "vllm" => on_path(&["vllm"]),
        "jan" => {
            any_exists(vec![
                PathBuf::from("/Applications/Jan.app"),
                local_app.clone().map(|d| d.join("Programs").join("Jan")).unwrap_or_default(),
                home.map(|d| d.join("jan")).unwrap_or_default(),
            ]) || on_path(&["jan"])
        }
        _ => false,
    }
}

fn local_model_info(provider: &str, name: &str) -> ModelInfo {
    let l = name.to_lowercase();
    let vision = ["llava", "vision", "-vl", "vl:", "gemma3", "minicpm-v", "moondream", "pixtral"].iter().any(|k| l.contains(k));
    let mut tags = crate::state::infer_tags(name);
    tags.retain(|t| t != "fast");
    tags.push("local".to_string());
    if vision && !tags.iter().any(|t| t == "vision") {
        tags.push("vision".into());
    }
    ModelInfo {
        id: name.to_string(),
        provider: provider.to_string(),
        display_name: name.to_string(),
        description: None,
        context_window: None,
        max_output: None,
        capabilities: Capabilities { tools: true, vision, reasoning: l.contains("r1") || l.contains("qwq") || l.contains("thinking"), streaming: true, json_mode: true },
        input_modalities: if vision { vec![Modality::Text, Modality::Image] } else { vec![Modality::Text] },
        output_modalities: vec![Modality::Text],
        pricing: Pricing::Local,
        free: true,
        tags,
    }
}

fn parse_models(id: &str, v: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    if id == "ollama" {
        if let Some(a) = v.get("models").and_then(|m| m.as_array()) {
            for m in a {
                if let Some(n) = m.get("name").or_else(|| m.get("model")).and_then(|n| n.as_str()) {
                    out.push(n.to_string());
                }
            }
        }
    } else if let Some(a) = v.get("data").and_then(|m| m.as_array()) {
        for m in a {
            if let Some(n) = m.get("id").and_then(|n| n.as_str()) {
                out.push(n.to_string());
            }
        }
    }
    out
}

async fn probe(client: &reqwest::Client, id: &str, base: &str) -> Option<Vec<String>> {
    let base = base.trim_end_matches('/');
    let url = if id == "ollama" { format!("{base}/api/tags") } else { format!("{base}/models") };
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let v: serde_json::Value = resp.json().await.unwrap_or(serde_json::Value::Null);
    Some(parse_models(id, &v))
}

impl Router {
    /// Probe the well-known local ports; running runtimes become enabled providers
    /// (unless the user explicitly disabled them) and their models are cached.
    pub async fn detect_local_runtimes(&self) -> Vec<LocalRuntime> {
        let client = match reqwest::Client::builder().timeout(PROBE_TIMEOUT).connect_timeout(PROBE_TIMEOUT).no_proxy().build() {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        let bases: Vec<(&'static Spec, String)> = {
            let st = self.st.read().unwrap();
            SPECS
                .iter()
                .map(|s| {
                    let base = st
                        .config(s.id)
                        .and_then(|c| c.base_url)
                        .filter(|b| !b.trim().is_empty())
                        .unwrap_or_else(|| s.default_base.to_string());
                    (s, base)
                })
                .collect()
        };
        let futs = bases.into_iter().map(|(spec, base)| {
            let client = client.clone();
            async move {
                let models = probe(&client, spec.id, &base).await;
                let id = spec.id;
                let installed = match &models {
                    Some(_) => true,
                    None => tokio::task::spawn_blocking(move || is_installed(id)).await.unwrap_or(false),
                };
                LocalRuntime {
                    id: spec.id.to_string(),
                    name: spec.name.to_string(),
                    base_url: base,
                    running: models.is_some(),
                    installed,
                    models: models.unwrap_or_default(),
                    install_url: spec.install_url.to_string(),
                }
            }
        });
        let runtimes: Vec<LocalRuntime> = futures::future::join_all(futs).await;

        {
            let mut st = self.st.write().unwrap();
            for r in &runtimes {
                if r.running {
                    st.local_running.insert(r.id.clone());
                    if !r.models.is_empty() {
                        let infos = r.models.iter().map(|m| local_model_info(&r.id, m)).collect();
                        st.models.insert(r.id.clone(), infos);
                    }
                    st.health.insert(r.id.clone(), (ProviderHealth::Ok, None));
                } else {
                    st.local_running.remove(&r.id);
                    st.models.remove(&r.id);
                    st.health.remove(&r.id);
                }
            }
        }
        runtimes
    }
}
