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
        // not llama-server's own 8080: the Whisper server uses that port (pm-local whisper.rs)
        default_base: "http://localhost:9931/v1",
        install_url: "https://github.com/ggml-org/llama.cpp/releases",
    },
    Spec { id: "vllm", name: "vLLM", default_base: "http://localhost:8000/v1", install_url: "https://docs.vllm.ai/en/latest/getting_started/installation.html" },
    Spec { id: "jan", name: "Jan", default_base: "http://127.0.0.1:1337/v1", install_url: "https://jan.ai" },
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

/// Model names from a runtime's listing; `None` when the answer does not look like that runtime's
/// API at all (another web server on the same port answering 200 with HTML or unrelated JSON).
/// `ollama`: the runtime speaks Ollama's native API (`/api/tags`), else the OpenAI-style `/models`.
fn parse_models(ollama: bool, v: &serde_json::Value) -> Option<Vec<String>> {
    let (field, name_keys): (&str, &[&str]) = if ollama { ("models", &["name", "model"]) } else { ("data", &["id"]) };
    let a = v.get(field)?.as_array()?;
    Some(
        a.iter()
            .filter_map(|m| name_keys.iter().find_map(|k| m.get(*k).and_then(|n| n.as_str())))
            .filter(|n| !n.trim().is_empty())
            .map(str::to_string)
            .collect(),
    )
}

async fn probe(client: &reqwest::Client, ollama: bool, base: &str) -> Option<Vec<String>> {
    let base = base.trim().trim_end_matches('/');
    let url = if ollama { format!("{base}/api/tags") } else { format!("{base}/models") };
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let v: serde_json::Value = resp.json().await.ok()?;
    parse_models(ollama, &v)
}

/// One endpoint to probe: a well-known runtime ([`SPECS`]) or any other keyless local-tier provider
/// (catalog entries such as LocalAI, Docker Model Runner, Lemonade, or the user's own).
struct Target {
    id: String,
    name: String,
    base: String,
    ollama: bool,
    install_url: String,
    /// Known runtime: has an install check.
    known: bool,
}

/// Probe list: every [`SPECS`] runtime (its configured base URL, else the default), then each other
/// keyless local provider that has a base URL. Without the second part those providers could never be
/// seen as running, so they stayed "not installed" and unusable whatever the user started.
fn targets(configs: &[ProviderConfig]) -> Vec<Target> {
    let mut out: Vec<Target> = SPECS
        .iter()
        .map(|s| {
            let cfg = configs.iter().find(|c| c.id == s.id);
            Target {
                id: s.id.to_string(),
                name: s.name.to_string(),
                base: cfg
                    .and_then(|c| c.base_url.clone())
                    .filter(|b| !b.trim().is_empty())
                    .unwrap_or_else(|| s.default_base.to_string()),
                ollama: s.id == "ollama" || cfg.is_some_and(|c| c.kind == ProviderKind::Ollama),
                install_url: s.install_url.to_string(),
                known: true,
            }
        })
        .collect();
    for c in configs {
        if c.tier != ProviderTier::Local || c.auth != AuthMethod::None || SPECS.iter().any(|s| s.id == c.id) {
            continue;
        }
        if !matches!(c.kind, ProviderKind::OpenaiCompatible | ProviderKind::Ollama) {
            continue;
        }
        let Some(base) = c.base_url.clone().filter(|b| !b.trim().is_empty()) else { continue };
        out.push(Target {
            id: c.id.clone(),
            name: if c.display_name.trim().is_empty() { c.id.clone() } else { c.display_name.clone() },
            base,
            ollama: c.kind == ProviderKind::Ollama,
            install_url: c.signup_url.clone().or_else(|| c.docs_url.clone()).unwrap_or_default(),
            known: false,
        });
    }
    out
}

impl Router {
    /// Probe the well-known local ports; running runtimes become enabled providers
    /// (unless the user explicitly disabled them) and their models are cached.
    pub async fn detect_local_runtimes(&self) -> Vec<LocalRuntime> {
        let client = match reqwest::Client::builder().timeout(PROBE_TIMEOUT).connect_timeout(PROBE_TIMEOUT).no_proxy().build() {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        let targets = targets(&self.st.read().unwrap().all_configs());
        let futs = targets.into_iter().map(|t| {
            let client = client.clone();
            async move {
                let models = probe(&client, t.ollama, &t.base).await;
                let installed = match &models {
                    Some(_) => true,
                    None if t.known => {
                        let id = t.id.clone();
                        tokio::task::spawn_blocking(move || is_installed(&id)).await.unwrap_or(false)
                    }
                    None => false,
                };
                LocalRuntime {
                    id: t.id,
                    name: t.name,
                    base_url: t.base,
                    running: models.is_some(),
                    installed,
                    models: models.unwrap_or_default(),
                    install_url: t.install_url,
                }
            }
        });
        let runtimes: Vec<LocalRuntime> = futures::future::join_all(futs).await;

        {
            let mut st = self.st.write().unwrap();
            for r in &runtimes {
                if r.running {
                    st.local_running.insert(r.id.clone());
                    if r.models.is_empty() {
                        // runtime up but nothing loaded/pulled: drop models cached from an earlier run
                        st.models.remove(&r.id);
                    } else {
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

#[cfg(test)]
mod tests {
    use super::parse_models;
    use serde_json::json;

    #[test]
    fn parses_runtime_listings() {
        let o = json!({"models": [{"name": "llama3.2:3b"}, {"model": "qwen3:8b"}, {"name": ""}]});
        assert_eq!(parse_models(true, &o), Some(vec!["llama3.2:3b".to_string(), "qwen3:8b".to_string()]));
        let oa = json!({"object": "list", "data": [{"id": "gemma-3"}, {"object": "model"}]});
        assert_eq!(parse_models(false, &oa), Some(vec!["gemma-3".to_string()]));
        // running but empty is still a runtime
        assert_eq!(parse_models(false, &json!({"data": []})), Some(vec![]));
    }

    #[test]
    fn unrelated_servers_are_not_runtimes() {
        // a dev server on :8000 / :8080 answering 200 with other JSON must not show up as vLLM / llama.cpp
        assert_eq!(parse_models(false, &json!({"status": "ok"})), None);
        assert_eq!(parse_models(false, &json!({"data": "x"})), None);
        assert_eq!(parse_models(true, &json!({"data": []})), None);
        assert_eq!(parse_models(false, &serde_json::Value::Null), None);
    }
}

#[cfg(test)]
mod target_tests {
    use super::targets;
    use pm_types::*;

    #[test]
    fn every_keyless_local_provider_is_probed() {
        let mut cfgs: Vec<ProviderConfig> = serde_json::from_str(crate::Router::builtin_catalog()).unwrap();
        let mut mine = cfgs.iter().find(|c| c.id == "ollama").unwrap().clone();
        mine.id = "ollama-lan".into();
        mine.base_url = Some("http://192.168.1.20:11434/".into());
        cfgs.push(mine);
        let t = targets(&cfgs);
        let base = |id: &str| t.iter().find(|x| x.id == id).map(|x| (x.base.clone(), x.ollama));
        // catalog entries outside the well-known list used to stay "not installed" forever
        assert_eq!(base("localai"), Some(("http://localhost:8080/v1".into(), false)));
        assert_eq!(base("docker-model-runner"), Some(("http://localhost:12434/engines/v1".into(), false)));
        assert_eq!(base("lemonade"), Some(("http://localhost:13305/api/v1".into(), false)));
        // configured base URL wins over the built-in default
        assert_eq!(base("llamacpp"), Some(("http://localhost:9931/v1".into(), false)));
        assert_eq!(base("ollama-lan"), Some(("http://192.168.1.20:11434/".into(), true)));
        // hosted providers are never probed, and nothing twice
        assert!(base("groq").is_none() && base("ovh").is_none());
        let mut ids: Vec<&str> = t.iter().map(|x| x.id.as_str()).collect();
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }

    #[test]
    fn known_runtime_defaults_match_the_catalog() {
        // one default per runtime: the probe fallback and the catalog entry must agree
        let cfgs: Vec<ProviderConfig> = serde_json::from_str(crate::Router::builtin_catalog()).unwrap();
        for s in super::SPECS {
            let c = cfgs.iter().find(|c| c.id == s.id).unwrap_or_else(|| panic!("{} missing from the catalog", s.id));
            assert_eq!(c.base_url.as_deref(), Some(s.default_base), "{}", s.id);
        }
        let llama = super::SPECS.iter().find(|s| s.id == "llamacpp").unwrap();
        // llama-server's own default, 8080, is where the Whisper server listens
        assert!(!llama.default_base.contains(":8080"), "{}", llama.default_base);
    }
}
