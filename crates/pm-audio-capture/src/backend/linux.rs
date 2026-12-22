//! Linux system audio: the monitor of the default output through `parec` (PulseAudio and PipeWire's pulse
//! server both provide it). Compiled only on Linux and not tested on the machine this was written on.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::{spawn_run, BackendHandle, Sink};
use crate::error::CaptureError;
use crate::types::SystemAudioInfo;

fn parec_available() -> bool {
    std::env::var_os("PATH").map(|p| std::env::split_paths(&p).any(|d| d.join("parec").is_file())).unwrap_or(false)
}

pub(crate) fn info() -> SystemAudioInfo {
    if parec_available() {
        SystemAudioInfo { supported: true, reason: None, method: "PulseAudio/PipeWire monitor (parec)".into() }
    } else {
        SystemAudioInfo { supported: false, reason: Some("capturing the audio of other apps needs the `parec` tool (package pulseaudio-utils or pipewire-pulse) which was not found".into()), method: "parec".into() }
    }
}

const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;

pub(crate) fn start(sink: Sink) -> Result<BackendHandle, CaptureError> {
    if !parec_available() {
        return Err(CaptureError::Unsupported(info().reason.unwrap_or_default()));
    }
    spawn_run("system", move |ready, stop| {
        let child = Command::new("parec")
            .args(["--device=@DEFAULT_MONITOR@", "--format=float32le", "--rate=48000", "--channels=2", "--latency-msec=50"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                ready(Err(CaptureError::Device(format!("cannot start parec: {e}"))));
                return;
            }
        };
        let Some(mut out) = child.stdout.take() else {
            ready(Err(CaptureError::Device("parec gave no output".into())));
            let _ = child.kill();
            return;
        };
        // parec exits at once when no PulseAudio/PipeWire server answers: report that instead of a silent source.
        let t = std::time::Instant::now();
        while t.elapsed() < Duration::from_millis(300) {
            if let Ok(Some(status)) = child.try_wait() {
                ready(Err(CaptureError::Device(format!("parec stopped right away ({status}); is PulseAudio or PipeWire running?"))));
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        ready(Ok(()));
        let reader = std::thread::spawn(move || {
            let mut buf = vec![0u8; 4800 * 8];
            let mut rest: Vec<u8> = Vec::new();
            loop {
                match out.read(&mut buf) {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        rest.extend_from_slice(&buf[..n]);
                        let usable = rest.len() / 8 * 8;
                        if usable > 0 {
                            let samples: Vec<f32> = rest[..usable].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                            rest.drain(..usable);
                            sink(&samples, RATE, CHANNELS);
                        }
                    }
                }
            }
        });
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
            if reader.is_finished() {
                break;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        let _ = reader.join();
    })
}
