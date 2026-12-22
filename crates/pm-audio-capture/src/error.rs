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

/// Every requested source failed to start (an empty list: no source was requested).
#[derive(Debug, Clone, thiserror::Error)]
#[error("{}", start_message(.0))]
pub struct StartError(pub Vec<(Source, CaptureError)>);

fn start_message(list: &[(Source, CaptureError)]) -> String {
    if list.is_empty() {
        return "no audio source was selected: choose the microphone, the meeting audio or both".into();
    }
    format!("no audio source could be started: {}", list.iter().map(|(s, e)| format!("{}: {e}", s.as_str())).collect::<Vec<_>>().join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_error_names_each_source() {
        let e = StartError(vec![(Source::Mic, CaptureError::Permission("blocked".into())), (Source::System, CaptureError::Unsupported("old OS".into()))]);
        assert_eq!(e.to_string(), "no audio source could be started: mic: blocked; system: old OS");
        assert!(StartError(vec![]).to_string().contains("no audio source was selected"));
    }
}
