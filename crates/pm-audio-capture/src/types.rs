//! Plain data types shared by the capture API.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Where a piece of audio comes from. The label doubles as the speaker name in the transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The microphone: the user ("You").
    Mic,
    /// Everything the computer plays (meeting app, browser tab): the other participants ("Others").
    System,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Mic => "mic",
            Source::System => "system",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Source::Mic => "You",
            Source::System => "Others",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mic" | "microphone" | "you" => Some(Source::Mic),
            "system" | "others" | "app" | "loopback" => Some(Source::System),
            _ => None,
        }
    }
}

/// Which capture implementation to use. `Fake` generates tones and silence and opens no device (demo and tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendMode {
    #[default]
    Real,
    Fake,
}

impl BackendMode {
    /// `Fake` when `POLYMIND_FAKE_AUDIO` is set to 1/true (the demo server sets it), else `Real`.
    pub fn from_env() -> Self {
        match std::env::var("POLYMIND_FAKE_AUDIO") {
            Ok(v) if matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes") => BackendMode::Fake,
            _ => BackendMode::Real,
        }
    }
}

/// A speech segment cut out of one source, 16 kHz mono f32, ready for speech-to-text.
#[derive(Debug, Clone)]
pub struct SpeechChunk {
    pub source: Source,
    /// Per-source sequence number, starting at 0.
    pub seq: u64,
    /// Offset of the first sample from the start of the recording (paused time excluded).
    pub start_ms: u64,
    pub end_ms: u64,
    /// The first `overlap_ms` of this chunk repeat the end of the previous chunk of the same source
    /// (a forced cut inside long speech); transcript merging drops the duplicated words.
    pub overlap_ms: u32,
    pub samples: Vec<f32>,
}

impl SpeechChunk {
    pub fn duration_ms(&self) -> u64 {
        self.samples.len() as u64 * 1000 / crate::TARGET_RATE as u64
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SystemAudioInfo {
    pub supported: bool,
    /// Why system audio cannot be captured on this computer (only when `supported` is false).
    pub reason: Option<String>,
    /// How it is captured, for display: "CoreAudio process tap", "WASAPI loopback", ...
    pub method: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceList {
    pub platform: String,
    pub mics: Vec<DeviceInfo>,
    pub system: SystemAudioInfo,
    pub fake: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionState {
    Granted,
    Denied,
    Undetermined,
    Unsupported,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Permission {
    pub state: PermissionState,
    /// What to do, in plain words ("Open System Settings > Privacy & Security > ...").
    pub hint: Option<String>,
    /// A link the shell can open to land on the right settings page, when the OS has one.
    pub settings_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PermissionReport {
    pub platform: String,
    pub mic: Permission,
    pub system: Permission,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Level {
    /// 0..1, recent RMS.
    pub rms: f32,
    /// 0..1, recent peak.
    pub peak: f32,
    /// True when audio data arrived in the last two seconds.
    pub live: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Levels {
    pub mic: Option<Level>,
    pub system: Option<Level>,
}

#[derive(Debug, Clone)]
pub struct CaptureOptions {
    /// Used for file names only.
    pub session_id: String,
    /// Folder for the WAV files (created when missing).
    pub dir: PathBuf,
    pub sources: Vec<Source>,
    /// A microphone id from [`DeviceInfo::id`]; `None` = system default.
    pub mic_device: Option<String>,
    pub backend: BackendMode,
    /// How often the WAV files are flushed to disk and their headers patched.
    pub flush_secs: u64,
}

impl CaptureOptions {
    pub fn new(session_id: impl Into<String>, dir: impl Into<PathBuf>, sources: Vec<Source>) -> Self {
        Self { session_id: session_id.into(), dir: dir.into(), sources, mic_device: None, backend: BackendMode::from_env(), flush_secs: 3 }
    }
}

/// A source that could not be started, with a message for the user.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SourceProblem {
    pub source: Source,
    pub message: String,
    /// "permission" | "unsupported" | "device" | "io"
    pub kind: String,
}

#[derive(Debug, Clone)]
pub struct RecordedFile {
    pub source: Source,
    pub path: PathBuf,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct StopSummary {
    pub files: Vec<RecordedFile>,
    pub duration_ms: u64,
}
