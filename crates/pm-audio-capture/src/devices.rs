use crate::backend::{mic, system};
use crate::types::{BackendMode, DeviceInfo, DeviceList, SystemAudioInfo};

/// Microphones and the system-audio capability of this computer. Opens no stream and shows no OS dialog.
pub fn list_devices(mode: BackendMode) -> DeviceList {
    let platform = std::env::consts::OS.to_string();
    if mode == BackendMode::Fake {
        return DeviceList {
            platform,
            mics: vec![DeviceInfo { id: "fake-mic".into(), name: "Demo microphone (generated tones)".into(), is_default: true }],
            system: SystemAudioInfo { supported: true, reason: None, method: "generated tones (demo)".into() },
            fake: true,
        };
    }
    DeviceList { platform, mics: mic::list(), system: system::info(), fake: false }
}
