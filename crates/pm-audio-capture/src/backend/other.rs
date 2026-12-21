use super::{BackendHandle, Sink};
use crate::error::CaptureError;
use crate::types::SystemAudioInfo;

pub(crate) fn info() -> SystemAudioInfo {
    SystemAudioInfo { supported: false, reason: Some("capturing the audio of other apps is not implemented for this operating system".into()), method: "none".into() }
}

pub(crate) fn start(_sink: Sink) -> Result<BackendHandle, CaptureError> {
    Err(CaptureError::Unsupported(info().reason.unwrap_or_default()))
}
