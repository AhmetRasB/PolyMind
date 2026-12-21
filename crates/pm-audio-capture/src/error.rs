use crate::types::Source;

#[derive(Debug, Clone, thiserror::Error)]
pub enum CaptureError {
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Permission(String),
    #[error("{0}")]
    Device(String),
    #[error("{0}")]
    Io(String),
}

impl CaptureError {
    pub fn kind(&self) -> &'static str {
        match self {
            CaptureError::Unsupported(_) => "unsupported",
            CaptureError::Permission(_) => "permission",
            CaptureError::Device(_) => "device",
            CaptureError::Io(_) => "io",
        }
    }
}

impl From<std::io::Error> for CaptureError {
    fn from(e: std::io::Error) -> Self {
        CaptureError::Io(e.to_string())
    }
}

/// Every requested source failed to start.
#[derive(Debug, Clone, thiserror::Error)]
#[error("no audio source could be started: {}", .0.iter().map(|(s, e)| format!("{}: {e}", s.as_str())).collect::<Vec<_>>().join("; "))]
pub struct StartError(pub Vec<(Source, CaptureError)>);
