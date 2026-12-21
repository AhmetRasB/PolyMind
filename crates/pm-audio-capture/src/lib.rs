//! Local audio capture for meetings.
//!
//! - microphone through cpal (all platforms),
//! - system / app audio: CoreAudio process tap (macOS 14.2+), WASAPI loopback (Windows), PulseAudio/PipeWire
//!   monitor through `parec` (Linux); other systems report `Unsupported` with a reason,
//! - every source is downmixed, resampled to 16 kHz mono (rubato), written to a crash-safe WAV file while recording
//!   and cut into speech chunks for transcription,
//! - [`BackendMode::Fake`] replaces the devices with generated tones so demos and tests never touch real audio.
//!
//! The capture design follows the public CoreAudio / WASAPI recipes and the architecture notes in
//! `docs/MEETINGS_PLAN.md`; no code was copied from other projects.

mod activity;
mod backend;
mod chunker;
mod devices;
mod error;
mod fake;
pub mod permission;
mod resample;
mod session;
mod types;
pub mod wav;

/// Sample rate of every chunk and file this crate produces.
pub const TARGET_RATE: u32 = 16_000;

pub use activity::microphone_in_use;
pub use chunker::{Chunker, OVERLAP_MS};
pub use devices::list_devices;
pub use error::{CaptureError, StartError};
pub use resample::{downmix, Resampler16k};
pub use session::{CaptureSession, StartOutcome};
pub use types::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_session_records_wav_and_cuts_chunks() {
        let dir = std::env::temp_dir().join(format!("pm-cap-{}", std::process::id()));
        let mut opts = CaptureOptions::new("t1", &dir, vec![Source::Mic, Source::System]);
        opts.backend = BackendMode::Fake;
        opts.flush_secs = 1;
        let StartOutcome { mut session, mut chunks, problems } = CaptureSession::start(opts).unwrap();
        assert!(problems.is_empty());
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let l = session.levels();
        assert!(l.mic.unwrap().live && l.system.unwrap().live);
        assert!(l.mic.unwrap().rms > 0.01, "mic is speaking at 0.8-4.0 s");
        std::thread::sleep(std::time::Duration::from_millis(2500));
        // Crash safety: the WAV is valid before stop.
        let (s, rate) = wav::read_mono16(&dir.join("t1-mic.wav")).unwrap();
        assert_eq!(rate, 16_000);
        assert!(s.len() > 16_000, "{}", s.len());
        session.pause();
        assert!(session.is_paused());
        std::thread::sleep(std::time::Duration::from_millis(600));
        let e1 = session.elapsed_ms();
        std::thread::sleep(std::time::Duration::from_millis(400));
        assert_eq!(session.elapsed_ms(), e1, "time stands still while paused");
        session.resume();
        let summary = session.stop();
        assert_eq!(summary.files.len(), 2);
        assert!(summary.duration_ms >= 4_000);
        let mut got = vec![];
        while let Ok(c) = chunks.try_recv() {
            got.push(c);
        }
        assert!(got.iter().any(|c| c.source == Source::Mic), "mic chunk expected: {got:?}");
        // The mic speaks 0.8-4.0 s, so its chunk is cut when the pause flushes the pending speech.
        assert!(got.iter().filter(|c| c.source == Source::Mic).all(|c| c.start_ms < 2_000 && c.duration_ms() > 2_000));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn devices_in_fake_mode_never_touch_hardware() {
        let d = list_devices(BackendMode::Fake);
        assert!(d.fake && d.system.supported && d.mics.len() == 1);
        let p = permission::check(BackendMode::Fake);
        assert_eq!(p.mic.state, PermissionState::Granted);
    }
}
