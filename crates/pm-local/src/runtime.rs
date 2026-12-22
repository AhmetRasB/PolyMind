//! Local runtimes: Ollama and LM Studio. Detect, describe the official install command, start, list and delete models.
//!
//! Installing is never silent: [`install_plan`] returns the exact command line for the UI to show; the adapter runs
//! [`run_install`] only after the user approved it.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::proc::{env_path, find_in_path, home_dir, run_capture};
use crate::LocalError;

pub const OLLAMA: &str = "ollama";
pub const LMSTUDIO: &str = "lmstudio";

/// Base URLs of the runtimes (without `/v1`).
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub ollama: String,
    pub lmstudio: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self { ollama: "http://localhost:11434".into(), lmstudio: "http://localhost:1234".into() }
    }
}

/// `http://host:11434/api`, `http://host:11434/v1` (OpenAI-compatible URL) or `.../` -> `http://host:11434`.
pub fn ollama_root(base: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    b.strip_suffix("/api").or_else(|| b.strip_suffix("/v1")).unwrap_or(b).trim_end_matches('/').to_string()
}

/// The `OLLAMA_HOST` value that makes `ollama serve` listen where `root` points.
/// `Ok(None)` when the root cannot be parsed (keep Ollama's default), `Err(host)` when it is another machine.
pub fn ollama_serve_host(root: &str) -> Result<Option<String>, String> {
    let Ok(u) = reqwest::Url::parse(root) else { return Ok(None) };
    let Some(host) = u.host_str() else { return Ok(None) };
    let port = u.port_or_known_default().unwrap_or(11434);
    let h = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    match h.as_str() {
        "localhost" | "127.0.0.1" => Ok(Some(format!("127.0.0.1:{port}"))),
        "::1" => Ok(Some(format!("[::1]:{port}"))),
        "0.0.0.0" => Ok(Some(format!("0.0.0.0:{port}"))),
        _ if h.starts_with("127.") => Ok(Some(format!("{h}:{port}"))),
        _ => Err(host.to_string()),
    }
}

/// Is `root` an address on this machine (so a server started here answers there)?
pub fn is_local_root(root: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(root) else { return true };
    let Some(host) = u.host_str() else { return true };
    let h = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    matches!(h.as_str(), "localhost" | "::1" | "0.0.0.0" | "::") || h.starts_with("127.") || h.ends_with(".localhost")
}

/// `http://host:1234/v1` -> `http://host:1234`.
pub fn lmstudio_root(base: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    b.strip_suffix("/v1").unwrap_or(b).trim_end_matches('/').to_string()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InstallPlan {
    /// winget | brew | manual
    pub method: String,
    /// The exact command line (shown to the user, then run after approval). `None` for manual installs.
    pub command: Option<String>,
    #[serde(skip)]
    pub program: Option<String>,
    #[serde(skip)]
    pub args: Vec<String>,
    /// Official download page.
    pub url: String,
    /// Can the command be run from here (winget / brew present)?
    pub available: bool,
    pub reason: Option<String>,
    /// Stable key of `reason` for translations: no_winget | no_brew | linux_script | manual.
    pub reason_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeInfo {
    pub id: String,
    pub name: String,
    /// Binary or app found on this machine.
    pub installed: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub running: bool,
    pub base_url: String,
    pub model_count: usize,
    /// LM Studio only: the `lms` CLI is available (it is created the first time the LM Studio app runs).
    pub cli_ready: bool,
    pub can_start: bool,
    pub start_command: Option<String>,
    pub install: InstallPlan,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct InstalledModel {
    /// ollama | lmstudio
    pub runtime: String,
    /// The id used to call it (Ollama tag, LM Studio model key).
    pub id: String,
    pub name: String,
    pub size_bytes: u64,
    pub params: Option<String>,
    pub quant: Option<String>,
    pub family: Option<String>,
    pub modified_at: Option<String>,
    /// llm | embedding | vlm
    pub kind: String,
}

// ------------------------------------------------------------------ install plans

fn runtime_name(id: &str) -> &'static str {
    if id == OLLAMA {
        "Ollama"
    } else {
        "LM Studio"
    }
}

fn runtime_url(id: &str) -> &'static str {
    if id == OLLAMA {
        "https://ollama.com/download"
    } else {
        "https://lmstudio.ai/download"
    }
}

/// The official, non-interactive install command for `runtime` on `os` (windows | macos | linux).
pub fn install_plan(runtime: &str, os: &str, has_winget: bool, has_brew: bool) -> InstallPlan {
    let url = runtime_url(runtime).to_string();
    let manual = |(code, reason): (&str, &str)| InstallPlan { method: "manual".into(), command: None, program: None, args: vec![], url: url.clone(), available: false, reason: Some(reason.into()), reason_code: Some(code.into()) };
    const NO_WINGET: (&str, &str) = ("no_winget", "winget is not available; use the download page");
    const NO_BREW: (&str, &str) = ("no_brew", "Homebrew is not installed; use the download page");
    let (prog, args, method, present, missing): (&str, Vec<&str>, &str, bool, (&str, &str)) = match (os, runtime) {
        ("windows", OLLAMA) => ("winget", vec!["install", "--id", "Ollama.Ollama", "-e", "--accept-package-agreements", "--accept-source-agreements", "--disable-interactivity"], "winget", has_winget, NO_WINGET),
        ("windows", LMSTUDIO) => ("winget", vec!["install", "--id", "ElementLabs.LMStudio", "-e", "--accept-package-agreements", "--accept-source-agreements", "--disable-interactivity"], "winget", has_winget, NO_WINGET),
        ("macos", OLLAMA) => ("brew", vec!["install", "ollama"], "brew", has_brew, NO_BREW),
        ("macos", LMSTUDIO) => ("brew", vec!["install", "--cask", "lm-studio"], "brew", has_brew, NO_BREW),
        ("linux", OLLAMA) => return manual(("linux_script", "On Linux use the official install script from the download page (it needs sudo)")),
        _ => return manual(("manual", "Download the installer from the official page")),
    };
    if !present {
        return manual(missing);
    }
    let command = std::iter::once(prog).chain(args.iter().copied()).collect::<Vec<_>>().join(" ");
    InstallPlan { method: method.into(), command: Some(command), program: Some(prog.into()), args: args.into_iter().map(String::from).collect(), url, available: true, reason: None, reason_code: None }
}

/// Run an install plan (only plans from [`install_plan`], never user text). Returns the exit code.
pub async fn run_install(plan: &InstallPlan, cancel: &CancellationToken, on_line: impl FnMut(String) + Send) -> Result<i32, LocalError> {
    let Some(prog) = &plan.program else { return Err(LocalError::Unsupported("this runtime has to be installed manually".into())) };
    if plan.method != "winget" && plan.method != "brew" {
        return Err(LocalError::Unsupported("unknown install method".into()));
    }
    // A desktop app started from the Dock / Finder gets a minimal PATH without Homebrew's folder: run the binary
    // that detection found, by its full path.
    let resolved = match plan.method.as_str() {
        "brew" => tokio::task::spawn_blocking(brew_binary).await.ok().flatten(),
        _ => tokio::task::spawn_blocking(winget_binary).await.ok().flatten(),
    };
    let program = resolved.map(|p| p.display().to_string()).unwrap_or_else(|| prog.clone());
    crate::pull::run_streaming(&program, &plan.args, cancel, on_line).await
}

// ------------------------------------------------------------------ discovery

fn first_existing(v: Vec<Option<PathBuf>>) -> Option<PathBuf> {
    v.into_iter().flatten().find(|p| p.exists())
}

pub fn ollama_binary() -> Option<PathBuf> {
    find_in_path("ollama").or_else(|| {
        first_existing(vec![
            env_path("LOCALAPPDATA").map(|d| d.join("Programs").join("Ollama").join("ollama.exe")),
            Some(PathBuf::from("/Applications/Ollama.app/Contents/Resources/ollama")),
            Some(PathBuf::from("/opt/homebrew/bin/ollama")),
            Some(PathBuf::from("/usr/local/bin/ollama")),
            Some(PathBuf::from("/usr/bin/ollama")),
        ])
    })
}

pub fn lms_binary() -> Option<PathBuf> {
    find_in_path("lms").or_else(|| {
        let exe = if cfg!(windows) { "lms.exe" } else { "lms" };
        first_existing(vec![home_dir().map(|h| h.join(".lmstudio").join("bin").join(exe))])
    })
}

/// Homebrew, also when its folder is not on PATH (apps started from the Dock / Finder).
pub fn brew_binary() -> Option<PathBuf> {
    find_in_path("brew").or_else(|| first_existing(vec![Some(PathBuf::from("/opt/homebrew/bin/brew")), Some(PathBuf::from("/usr/local/bin/brew")), Some(PathBuf::from("/home/linuxbrew/.linuxbrew/bin/brew"))]))
}

/// winget (an app execution alias under `%LOCALAPPDATA%\Microsoft\WindowsApps`).
pub fn winget_binary() -> Option<PathBuf> {
    find_in_path("winget").or_else(|| find_in_path("winget.exe")).or_else(|| {
        let p = env_path("LOCALAPPDATA")?.join("Microsoft").join("WindowsApps").join("winget.exe");
        std::fs::symlink_metadata(&p).is_ok().then_some(p)
    })
}

fn lmstudio_app() -> Option<PathBuf> {
    first_existing(vec![
        env_path("LOCALAPPDATA").map(|d| d.join("Programs").join("LM Studio").join("LM Studio.exe")),
        env_path("LOCALAPPDATA").map(|d| d.join("Programs").join("LM Studio")),
        Some(PathBuf::from("/Applications/LM Studio.app")),
        home_dir().map(|h| h.join(".lmstudio")),
    ])
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().timeout(Duration::from_millis(2500)).connect_timeout(Duration::from_millis(1500)).no_proxy().build().unwrap_or_default()
}

pub fn parse_ollama_version(out: &str) -> Option<String> {
    // "ollama version is 0.13.5" | "ollama version 0.5.0"
    out.split_whitespace().rev().find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit())).map(|w| w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-').to_string())
}

pub fn parse_lms_version(out: &str) -> Option<String> {
    // "lms - LM Studio CLI - v0.0.47" or "0.0.47"
    let clean = crate::pull::strip_ansi(out);
    clean.split_whitespace().rev().find_map(|w| {
        let w = w.trim_start_matches('v');
        (w.chars().next().is_some_and(|c| c.is_ascii_digit()) && w.contains('.')).then(|| w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.').to_string())
    })
}

/// `lms status`: "Server:  ON (port: 1234)".
pub fn parse_lms_status(out: &str) -> (bool, Option<u16>) {
    let clean = crate::pull::strip_ansi(out);
    for l in clean.lines() {
        let low = l.to_ascii_lowercase();
        if low.contains("server") {
            let words: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
            let on = words.contains(&"on") || words.contains(&"running");
            let off = words.contains(&"off") || low.contains("not running") || words.contains(&"stopped");
            let port = low.split("port").nth(1).and_then(|r| r.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok());
            return (on && !off, port);
        }
    }
    (false, None)
}

/// Is `v` the answer of Ollama's `/api/version`? Any other JSON (an error body, another server's reply) is not.
fn ollama_version_answer(v: &Value) -> Option<Option<String>> {
    let version = v.get("version")?;
    Some(version.as_str().map(String::from))
}

async fn probe_ollama(c: &reqwest::Client, root: &str) -> Option<(Option<String>, usize)> {
    // A server on the port that answers with an error status (or JSON without a version) is not a running Ollama.
    let r = c.get(format!("{root}/api/version")).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    let version = ollama_version_answer(&r.json::<Value>().await.ok()?)?;
    let n = match c.get(format!("{root}/api/tags")).send().await {
        Ok(r) if r.status().is_success() => r.json::<Value>().await.ok().map(|v| parse_ollama_tags(&v).len()).unwrap_or(0),
        _ => 0,
    };
    Some((version, n))
}

async fn probe_lmstudio(c: &reqwest::Client, root: &str) -> Option<usize> {
    let r = c.get(format!("{root}/v1/models")).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v: Value = r.json().await.ok()?;
    Some(v.get("data").and_then(|d| d.as_array()).map(|a| a.len()).unwrap_or(0))
}

/// Status of both runtimes.
pub async fn detect_runtimes(ep: &Endpoints) -> Vec<RuntimeInfo> {
    let os = std::env::consts::OS;
    let (paths, tools) = tokio::task::spawn_blocking(|| {
        (
            (ollama_binary(), lms_binary(), lmstudio_app()),
            (winget_binary().is_some(), brew_binary().is_some()),
        )
    })
    .await
    .unwrap_or(((None, None, None), (false, false)));
    let ((ollama_bin, lms_bin, lm_app), (winget, brew)) = (paths, tools);
    let c = client();
    let (oroot, lroot) = (ollama_root(&ep.ollama), lmstudio_root(&ep.lmstudio));
    let (oprobe, lprobe) = tokio::join!(probe_ollama(&c, &oroot), probe_lmstudio(&c, &lroot));

    // Ollama
    let o_installed = ollama_bin.is_some() || oprobe.is_some();
    let mut o_version = oprobe.as_ref().and_then(|p| p.0.clone());
    if o_version.is_none() {
        if let Some(b) = &ollama_bin {
            o_version = run_capture(b, &["--version"], Duration::from_secs(5)).await.and_then(|o| parse_ollama_version(&format!("{}{}", o.stdout, o.stderr)));
        }
    }
    let ollama = RuntimeInfo {
        id: OLLAMA.into(),
        name: runtime_name(OLLAMA).into(),
        installed: o_installed,
        path: ollama_bin.as_ref().map(|p| p.display().to_string()),
        version: o_version,
        running: oprobe.is_some(),
        base_url: oroot,
        model_count: oprobe.as_ref().map(|p| p.1).unwrap_or(0),
        cli_ready: ollama_bin.is_some(),
        can_start: ollama_bin.is_some() && oprobe.is_none(),
        start_command: ollama_bin.as_ref().map(|_| "ollama serve".to_string()),
        install: install_plan(OLLAMA, os, winget, brew),
        note: None,
    };

    // LM Studio
    let l_installed = lm_app.is_some() || lms_bin.is_some() || lprobe.is_some();
    let mut l_version = None;
    if let Some(b) = &lms_bin {
        l_version = run_capture(b, &["version"], Duration::from_secs(5)).await.and_then(|o| parse_lms_version(&o.stdout));
    }
    let note = if l_installed && lms_bin.is_none() { Some("Open LM Studio once so it installs the `lms` command line tool, then refresh.".to_string()) } else { None };
    let lmstudio = RuntimeInfo {
        id: LMSTUDIO.into(),
        name: runtime_name(LMSTUDIO).into(),
        installed: l_installed,
        path: lms_bin.as_ref().map(|p| p.display().to_string()).or_else(|| lm_app.as_ref().map(|p| p.display().to_string())),
        version: l_version,
        running: lprobe.is_some(),
        base_url: format!("{lroot}/v1"),
        model_count: lprobe.unwrap_or(0),
        cli_ready: lms_bin.is_some(),
        can_start: lms_bin.is_some() && lprobe.is_none(),
        start_command: lms_bin.as_ref().map(|_| "lms server start".to_string()),
        install: install_plan(LMSTUDIO, os, winget, brew),
        note,
    };
    vec![ollama, lmstudio]
}

/// One start at a time: two clicks (or a pull and the Start button) must not launch two servers that race for the port.
static START_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Start the runtime's server and wait until it answers (up to ~25 s).
pub async fn start_runtime(id: &str, ep: &Endpoints) -> Result<(), LocalError> {
    let _guard = START_LOCK.lock().await;
    let c = client();
    match id {
        OLLAMA => {
            let root = ollama_root(&ep.ollama);
            if probe_ollama(&c, &root).await.is_some() {
                return Ok(());
            }
            // Listen where the configured endpoint points (a custom port would otherwise never answer).
            let bind = ollama_serve_host(&root).map_err(|h| LocalError::Unsupported(format!("Ollama at {h} runs on another machine; start it there")))?;
            let bin = tokio::task::spawn_blocking(ollama_binary).await.ok().flatten().ok_or_else(|| LocalError::Failed("Ollama is not installed".into()))?;
            let mut cmd = std::process::Command::new(bin);
            cmd.arg("serve").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            if let Some(b) = bind {
                cmd.env("OLLAMA_HOST", b);
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(crate::proc::CREATE_NO_WINDOW | crate::proc::DETACHED_PROCESS);
            }
            let mut child = cmd.spawn().map_err(|e| LocalError::Failed(format!("cannot start ollama: {e}")))?;
            for _ in 0..50 {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if probe_ollama(&c, &root).await.is_some() {
                    // The server keeps running on its own; reap it when it ends so no zombie is left behind.
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                    return Ok(());
                }
                // `ollama serve` quit (port taken, broken install): say so now instead of waiting 25 s.
                if let Ok(Some(st)) = child.try_wait() {
                    // Another server (the desktop app starting at login) may hold the port and answer a moment later:
                    // that is a success.
                    for _ in 0..4 {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        if probe_ollama(&c, &root).await.is_some() {
                            return Ok(());
                        }
                    }
                    return Err(LocalError::Failed(format!("ollama serve exited early ({st})")));
                }
            }
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Err(LocalError::Failed("Ollama did not answer within 25 s".into()))
        }
        LMSTUDIO => {
            let root = lmstudio_root(&ep.lmstudio);
            if probe_lmstudio(&c, &root).await.is_some() {
                return Ok(());
            }
            if !is_local_root(&root) {
                let host = reqwest::Url::parse(&root).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
                return Err(LocalError::Unsupported(format!("LM Studio at {host} runs on another machine; start it there")));
            }
            let lms = tokio::task::spawn_blocking(lms_binary).await.ok().flatten().ok_or_else(|| LocalError::Failed("the `lms` CLI is not available; open LM Studio once".into()))?;
            let port = reqwest::Url::parse(&root).ok().and_then(|u| u.port());
            let port_s = port.map(|p| p.to_string());
            let mut args = vec!["server", "start"];
            if let Some(p) = &port_s {
                args.extend(["--port", p.as_str()]);
            }
            let o = run_capture(&lms, &args, Duration::from_secs(40)).await;
            if let Some(o) = &o {
                if !o.ok() {
                    return Err(LocalError::Failed(format!("lms server start failed: {}", o.stderr.trim().lines().last().unwrap_or("unknown error"))));
                }
            }
            for _ in 0..20 {
                if probe_lmstudio(&c, &root).await.is_some() {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(LocalError::Failed("LM Studio's server did not answer".into()))
        }
        other => Err(LocalError::Invalid(format!("unknown runtime: {other}"))),
    }
}

// ------------------------------------------------------------------ models

/// `/api/tags` of Ollama.
pub fn parse_ollama_tags(v: &Value) -> Vec<InstalledModel> {
    v.get("models")
        .and_then(|m| m.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|m| {
                    // An entry without a usable name could not be called or deleted: leave it out.
                    let name = m.get("name").or_else(|| m.get("model")).and_then(|n| n.as_str()).map(str::trim).filter(|n| !n.is_empty())?;
                    let d = m.get("details");
                    let s = |k: &str| d.and_then(|d| d.get(k)).and_then(|x| x.as_str()).filter(|x| !x.is_empty()).map(String::from);
                    let lower = name.to_ascii_lowercase();
                    let kind = if lower.contains("embed") || lower.contains("bge-") || lower.contains("minilm") { "embedding" } else { "llm" };
                    Some(InstalledModel {
                        runtime: OLLAMA.into(),
                        id: name.to_string(),
                        name: name.to_string(),
                        size_bytes: m.get("size").and_then(|x| x.as_u64()).unwrap_or(0),
                        params: s("parameter_size"),
                        quant: s("quantization_level"),
                        family: s("family"),
                        modified_at: m.get("modified_at").and_then(|x| x.as_str()).map(String::from),
                        kind: kind.into(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `lms ls --json`.
pub fn parse_lms_ls_json(out: &str) -> Vec<InstalledModel> {
    let Ok(v) = serde_json::from_str::<Value>(out.trim()) else { return vec![] };
    let arr = match &v {
        Value::Array(a) => a.clone(),
        Value::Object(o) => o.get("models").and_then(|m| m.as_array()).cloned().unwrap_or_default(),
        _ => vec![],
    };
    arr.iter()
        .filter_map(|m| {
            let key = m.get("modelKey").or_else(|| m.get("path")).or_else(|| m.get("id")).and_then(|x| x.as_str())?;
            let kind = match m.get("type").and_then(|t| t.as_str()).unwrap_or("llm") {
                "embedding" => "embedding",
                _ if m.get("vision").and_then(|x| x.as_bool()).unwrap_or(false) => "vlm",
                _ => "llm",
            };
            Some(InstalledModel {
                runtime: LMSTUDIO.into(),
                id: key.to_string(),
                name: m.get("displayName").and_then(|x| x.as_str()).unwrap_or(key).to_string(),
                size_bytes: m.get("sizeBytes").and_then(|x| x.as_u64()).unwrap_or(0),
                params: m.get("paramsString").and_then(|x| x.as_str()).map(String::from),
                quant: m.get("quantization").and_then(|q| q.get("name").and_then(|n| n.as_str()).or_else(|| q.as_str())).map(String::from),
                family: m.get("architecture").and_then(|x| x.as_str()).map(String::from),
                modified_at: None,
                kind: kind.into(),
            })
        })
        .collect()
}

/// `/v1/models` of any OpenAI-compatible server (LM Studio fallback).
pub fn parse_openai_models(v: &Value, runtime: &str) -> Vec<InstalledModel> {
    v.get("data")
        .and_then(|d| d.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|m| m.get("id").and_then(|i| i.as_str()))
                .map(|id| InstalledModel { runtime: runtime.into(), id: id.into(), name: id.into(), kind: if id.contains("embed") { "embedding".into() } else { "llm".into() }, ..Default::default() })
                .collect()
        })
        .unwrap_or_default()
}

pub async fn list_installed(ep: &Endpoints) -> Vec<InstalledModel> {
    let c = client();
    let (oroot, lroot) = (ollama_root(&ep.ollama), lmstudio_root(&ep.lmstudio));
    let ollama = async {
        let v: Option<Value> = match c.get(format!("{oroot}/api/tags")).send().await {
            Ok(r) if r.status().is_success() => r.json().await.ok(),
            _ => None,
        };
        v.map(|v| parse_ollama_tags(&v)).unwrap_or_default()
    };
    let lm = async {
        if let Some(lms) = tokio::task::spawn_blocking(lms_binary).await.ok().flatten() {
            if let Some(o) = run_capture(&lms, &["ls", "--json"], Duration::from_secs(20)).await {
                let list = parse_lms_ls_json(&o.stdout);
                if !list.is_empty() {
                    return list;
                }
            }
        }
        match c.get(format!("{lroot}/v1/models")).send().await {
            Ok(r) if r.status().is_success() => r.json::<Value>().await.ok().map(|v| parse_openai_models(&v, LMSTUDIO)).unwrap_or_default(),
            _ => vec![],
        }
    };
    let (mut a, b) = tokio::join!(ollama, lm);
    a.extend(b);
    a
}

/// Delete an Ollama model. LM Studio has no delete command: its models are removed in the app.
pub async fn delete_model(runtime: &str, model: &str, ep: &Endpoints) -> Result<(), LocalError> {
    if !crate::pull::valid_model_name(model) {
        return Err(LocalError::Invalid(format!("invalid model name: {model}")));
    }
    match runtime {
        OLLAMA => {
            let c = reqwest::Client::builder().timeout(Duration::from_secs(30)).no_proxy().build().unwrap_or_default();
            let r = c.delete(format!("{}/api/delete", ollama_root(&ep.ollama))).json(&serde_json::json!({ "model": model })).send().await.map_err(|e| LocalError::Failed(format!("cannot reach Ollama: {}", e.without_url())))?;
            if r.status().is_success() {
                Ok(())
            } else if r.status().as_u16() == 404 {
                Err(LocalError::Failed(format!("model not found: {model}")))
            } else {
                Err(LocalError::Failed(format!("Ollama answered {}", r.status())))
            }
        }
        LMSTUDIO => Err(LocalError::Unsupported("LM Studio models are deleted in the LM Studio app (My Models)".into())),
        other => Err(LocalError::Invalid(format!("unknown runtime: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn install_commands() {
        let p = install_plan(OLLAMA, "windows", true, false);
        assert_eq!(p.method, "winget");
        assert_eq!(p.command.as_deref(), Some("winget install --id Ollama.Ollama -e --accept-package-agreements --accept-source-agreements --disable-interactivity"));
        assert!(p.available);
        let p = install_plan(LMSTUDIO, "windows", true, false);
        assert!(p.command.unwrap().contains("ElementLabs.LMStudio"));
        let p = install_plan(LMSTUDIO, "macos", false, true);
        assert_eq!(p.command.as_deref(), Some("brew install --cask lm-studio"));
        let p = install_plan(OLLAMA, "macos", false, false);
        assert_eq!((p.method.as_str(), p.available, p.command), ("manual", false, None));
        assert_eq!(p.url, "https://ollama.com/download");
        let p = install_plan(OLLAMA, "linux", true, true);
        assert_eq!(p.method, "manual");
        let p = install_plan(OLLAMA, "windows", false, false);
        assert!(!p.available && p.reason.is_some());
    }

    #[test]
    fn install_reason_codes() {
        let code = |os, has_winget, has_brew| install_plan(OLLAMA, os, has_winget, has_brew).reason_code;
        assert_eq!(code("windows", false, false).as_deref(), Some("no_winget"));
        assert_eq!(code("macos", false, false).as_deref(), Some("no_brew"));
        assert_eq!(code("linux", true, true).as_deref(), Some("linux_script"));
        assert_eq!(install_plan(LMSTUDIO, "linux", true, true).reason_code.as_deref(), Some("manual"));
        assert_eq!(code("macos", false, true), None);
        let v = serde_json::to_value(install_plan(OLLAMA, "macos", false, false)).unwrap();
        assert_eq!(v["reasonCode"], "no_brew");
        assert!(v.get("program").is_none() && v.get("args").is_none());
    }

    #[test]
    fn local_roots() {
        assert!(is_local_root("http://localhost:1234"));
        assert!(is_local_root("http://127.0.0.1:1234"));
        assert!(is_local_root("http://[::1]:1234"));
        assert!(is_local_root("not a url"));
        assert!(!is_local_root("http://192.168.1.5:1234"));
        assert!(!is_local_root("http://gpu-box.lan:1234"));
    }

    #[test]
    fn versions_and_status() {
        assert_eq!(parse_ollama_version("ollama version is 0.13.5\n").as_deref(), Some("0.13.5"));
        assert_eq!(parse_ollama_version("Warning: could not connect to a running Ollama instance\nWarning: client version is 0.5.0").as_deref(), Some("0.5.0"));
        assert_eq!(parse_lms_version("\u{1b}[1mlms\u{1b}[0m - LM Studio CLI - v0.0.47").as_deref(), Some("0.0.47"));
        assert_eq!(parse_lms_status("Server:  ON (port: 1234)\n"), (true, Some(1234)));
        assert_eq!(parse_lms_status("Server:  OFF\n"), (false, None));
        assert!(parse_lms_status("Server:  ON").0); // no port, no trailing text
        assert_eq!(parse_lms_status("The server is running on port 1234.\n"), (true, Some(1234)));
        assert!(!parse_lms_status("The server is not running.\n").0);
        assert_eq!(parse_lms_status("nothing"), (false, None));
    }

    #[test]
    fn url_roots() {
        assert_eq!(ollama_root("http://localhost:11434/"), "http://localhost:11434");
        assert_eq!(ollama_root("http://h:1/api"), "http://h:1");
        assert_eq!(lmstudio_root("http://localhost:1234/v1/"), "http://localhost:1234");
        assert_eq!(ollama_root("http://localhost:11434/v1"), "http://localhost:11434");
    }

    #[test]
    fn serve_host_follows_endpoint() {
        assert_eq!(ollama_serve_host("http://localhost:11500"), Ok(Some("127.0.0.1:11500".into())));
        assert_eq!(ollama_serve_host("http://127.0.0.1:11434"), Ok(Some("127.0.0.1:11434".into())));
        assert_eq!(ollama_serve_host("http://[::1]:9000"), Ok(Some("[::1]:9000".into())));
        assert_eq!(ollama_serve_host("http://localhost"), Ok(Some("127.0.0.1:80".into())));
        assert_eq!(ollama_serve_host("http://192.168.1.20:11434"), Err("192.168.1.20".into()));
        assert_eq!(ollama_serve_host("not a url"), Ok(None));
    }

    #[test]
    fn ollama_tags() {
        let v = json!({"models":[
            {"name":"llama3.2:3b","size":2019393189,"modified_at":"2025-01-01T00:00:00Z","details":{"family":"llama","parameter_size":"3.2B","quantization_level":"Q4_K_M"}},
            {"name":"nomic-embed-text:latest","size":274302450,"details":{"family":"nomic-bert","parameter_size":"137M","quantization_level":"F16"}}]});
        let m = parse_ollama_tags(&v);
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].params.as_deref(), m[0].quant.as_deref(), m[0].size_bytes), (Some("3.2B"), Some("Q4_K_M"), 2019393189));
        assert_eq!(m[0].kind, "llm");
        assert_eq!(m[1].kind, "embedding");
        assert!(parse_ollama_tags(&json!({})).is_empty());
        // entries without a name are dropped, a negative size reads as 0
        let m = parse_ollama_tags(&json!({"models":[{"name":"","size":-5},{"name":"  "},{"model":"qwen3:8b","size":-5}]}));
        assert_eq!(m.len(), 1);
        assert_eq!((m[0].id.as_str(), m[0].size_bytes), ("qwen3:8b", 0));
    }

    #[test]
    fn only_a_version_answer_means_ollama() {
        assert_eq!(ollama_version_answer(&json!({"version":"0.13.5"})), Some(Some("0.13.5".into())));
        assert_eq!(ollama_version_answer(&json!({"error":"boom"})), None);
        assert_eq!(ollama_version_answer(&json!({"detail":"Not Found"})), None);
        assert_eq!(ollama_version_answer(&json!([])), None);
    }

    #[test]
    fn lms_ls() {
        let out = r#"[{"type":"llm","modelKey":"qwen/qwen3-4b-2507","displayName":"Qwen3 4B 2507","sizeBytes":2497281024,"paramsString":"4B","architecture":"qwen3","vision":false,"quantization":{"name":"Q4_K_M","bits":4}},
                       {"type":"embedding","modelKey":"text-embedding-nomic-embed-text-v1.5","displayName":"Nomic Embed Text v1.5","sizeBytes":84106624}]"#;
        let m = parse_lms_ls_json(out);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].id, "qwen/qwen3-4b-2507");
        assert_eq!(m[0].quant.as_deref(), Some("Q4_K_M"));
        assert_eq!(m[1].kind, "embedding");
        assert!(parse_lms_ls_json("not json").is_empty());
        let oa = parse_openai_models(&json!({"data":[{"id":"text-embedding-x"},{"id":"qwen"}]}), LMSTUDIO);
        assert_eq!((oa[0].kind.as_str(), oa[1].kind.as_str()), ("embedding", "llm"));
    }
}
