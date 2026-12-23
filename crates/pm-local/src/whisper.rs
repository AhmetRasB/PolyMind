//! whisper.cpp speech-to-text server: which ggml model fits this machine, and the exact commands to install and start it.
//!
//! Nothing here runs anything. The commands are text for the user to read, copy and run themselves (the project rule
//! is that installs go through the user). The Talk page shows them and watches 127.0.0.1:9932 for the server.
//! Licences: whisper.cpp is MIT, the OpenAI Whisper weights are MIT.

use serde::Serialize;

use crate::hardware::HardwareInfo;

/// Not whisper-server's own default (8080): llama-server, LocalAI and many dev servers use 8080 too, and any answer
/// there would look like a running Whisper server. Next to llama.cpp's 9931 (pm-router local.rs).
/// Keep in step with `pm_media::providers::local::WHISPER`.
pub const PORT: u16 = 9932;
const HF: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WhisperModel {
    pub id: &'static str,
    pub file: &'static str,
    pub url: String,
    pub size_mb: u32,
    /// Rough memory needed while running.
    pub memory_mb: u32,
    pub note: &'static str,
}

fn m(id: &'static str, file: &'static str, size_mb: u32, memory_mb: u32, note: &'static str) -> WhisperModel {
    WhisperModel { id, file, url: format!("{HF}/{file}"), size_mb, memory_mb, note }
}

/// Multilingual models only (the `.en` ones cannot do Turkish), best first.
pub fn models() -> Vec<WhisperModel> {
    vec![
        m("large-v3-turbo-q5_0", "ggml-large-v3-turbo-q5_0.bin", 574, 1800, "Best Turkish for its speed; needs about 8 GB of RAM"),
        m("medium-q5_0", "ggml-medium-q5_0.bin", 539, 1700, "Good Turkish on machines with 6 GB of RAM"),
        m("small-q5_1", "ggml-small-q5_1.bin", 181, 600, "For weak machines: fast, Turkish is usable but makes more mistakes"),
    ]
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Pick {
    pub model: WhisperModel,
    pub reason: String,
    pub alternatives: Vec<WhisperModel>,
}

/// The model for this machine: large-v3-turbo with 8 GB RAM or more, medium from 5 GB, small below.
pub fn pick(hw: &HardwareInfo) -> Pick {
    let all = models();
    let ram_gb = hw.ram.total_mb as f64 / 1024.0;
    let idx = if ram_gb >= 7.5 {
        0
    } else if ram_gb >= 5.0 {
        1
    } else {
        2
    };
    let reason = match idx {
        0 => format!("This machine has {ram_gb:.0} GB of RAM, enough for the best model."),
        1 => format!("This machine has {ram_gb:.0} GB of RAM: the medium model is the best that fits comfortably."),
        _ => if hw.ram.total_mb == 0 { "RAM could not be read; the small model works almost everywhere.".to_string() } else { format!("This machine has {ram_gb:.0} GB of RAM: the small model keeps it responsive.") },
    };
    Pick { model: all[idx].clone(), reason, alternatives: all.iter().enumerate().filter(|(i, _)| *i != idx).map(|(_, x)| x.clone()).collect() }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    /// `install` | `download` | `start`: lets the page show the step in the user's language.
    pub id: &'static str,
    pub title: String,
    /// Shell command to copy (None = a manual step).
    pub command: Option<String>,
    pub note: Option<String>,
}

/// Where the model file goes, written for the shell of `os` (`~` or `%USERPROFILE%`).
pub fn model_path(os: &str, file: &str) -> String {
    if os == "windows" {
        format!("$HOME\\.polymind\\models\\whisper\\{file}")
    } else {
        format!("$HOME/.polymind/models/whisper/{file}")
    }
}

/// Install steps for `os` (`macos` | `linux` | `windows`), in order. Shown to the user, never run by Polymind.
pub fn guide(os: &str, has_brew: bool, model: &WhisperModel) -> Vec<Step> {
    let path = model_path(os, model.file);
    let mut steps = vec![];
    match os {
        "macos" => steps.push(Step {
            id: "install",
            title: "Install whisper.cpp".into(),
            command: Some("brew install whisper-cpp".into()),
            note: Some(if has_brew { "Homebrew is installed. The package provides the whisper-server program.".into() } else { "Needs Homebrew (https://brew.sh). The package provides the whisper-server program.".into() }),
        }),
        "windows" => steps.push(Step {
            id: "install",
            title: "Get whisper.cpp".into(),
            command: None,
            note: Some("Download the release zip from https://github.com/ggml-org/whisper.cpp/releases and unpack it; it contains whisper-server.exe.".into()),
        }),
        _ => steps.push(Step {
            id: "install",
            title: "Build whisper.cpp".into(),
            command: Some("git clone https://github.com/ggml-org/whisper.cpp && cd whisper.cpp && cmake -B build && cmake --build build -j --config Release".into()),
            note: Some("Needs git, cmake and a C++ compiler. The server is build/bin/whisper-server.".into()),
        }),
    }
    let download = if os == "windows" {
        format!("$ProgressPreference = 'SilentlyContinue'; New-Item -ItemType Directory -Force \"$HOME\\.polymind\\models\\whisper\" | Out-Null; Invoke-WebRequest -Uri {} -OutFile \"{path}\"", model.url)
    } else {
        format!("mkdir -p \"$HOME/.polymind/models/whisper\" && curl -fL -o \"{path}\" {}", model.url)
    };
    steps.push(Step { id: "download", title: format!("Download the {} model (about {} MB)", model.id, model.size_mb), command: Some(download), note: Some("From the official ggerganov/whisper.cpp repository on Hugging Face.".into()) });
    let bin = if os == "windows" { ".\\whisper-server.exe" } else if os == "macos" { "whisper-server" } else { "./build/bin/whisper-server" };
    steps.push(Step {
        id: "start",
        title: "Start the server".into(),
        command: Some(format!("{bin} -m \"{path}\" --host 127.0.0.1 --port {PORT} -l auto")),
        note: Some(format!("Keep it running. Polymind finds it on 127.0.0.1:{PORT} by itself; no key is needed and the audio never leaves this computer.")),
    });
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_follows_ram() {
        assert_eq!(pick(&HardwareInfo::profile(16 * 1024, vec![], 50.0)).model.id, "large-v3-turbo-q5_0");
        assert_eq!(pick(&HardwareInfo::profile(6 * 1024, vec![], 50.0)).model.id, "medium-q5_0");
        assert_eq!(pick(&HardwareInfo::profile(4 * 1024, vec![], 50.0)).model.id, "small-q5_1");
        let p = pick(&HardwareInfo::profile(16 * 1024, vec![], 50.0));
        assert_eq!(p.alternatives.len(), 2);
        assert!(p.model.url.starts_with("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-"));
    }

    /// 8080 is whisper-server's own default and is shared with llama-server and LocalAI; 9931 is llama.cpp here.
    #[test]
    fn whisper_port_does_not_clash() {
        assert!(![8080, 9931, 11434, 1234, 8000, 1337, 8880, 8188].contains(&PORT));
    }

    #[test]
    fn no_english_only_models() {
        assert!(models().iter().all(|m| !m.file.contains(".en")));
    }

    #[test]
    fn guide_is_text_for_the_user() {
        let model = models().remove(0);
        let mac = guide("macos", true, &model);
        assert_eq!(mac[0].command.as_deref(), Some("brew install whisper-cpp"));
        assert!(mac[1].command.as_ref().unwrap().contains("curl -fL -o"));
        assert!(mac[2].command.as_ref().unwrap().contains("--port 9932"));
        assert!(mac[2].note.as_ref().unwrap().contains("127.0.0.1:9932"));
        assert_eq!(mac.iter().map(|s| s.id).collect::<Vec<_>>(), ["install", "download", "start"]);
        let win = guide("windows", false, &model);
        assert!(win[0].command.is_none());
        assert!(win[1].command.as_ref().unwrap().contains("Invoke-WebRequest"));
        // Windows PowerShell 5.1 downloads many times slower while it draws its progress bar
        assert!(win[1].command.as_ref().unwrap().starts_with("$ProgressPreference = 'SilentlyContinue';"));
    }
}
