//! Windows system audio: WASAPI loopback of the default render endpoint (everything the computer plays, no
//! permission prompt). Written against the `wasapi` 0.23 API; it follows default-endpoint changes (headset
//! plugged in, Bluetooth profile switch) and keeps the timeline running with silence when nothing is playing,
//! because loopback delivers no packets while the endpoint is silent.
//!
//! NOTE: compiled and run only on Windows. It could not be tested on the machine this was written on.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use wasapi::{initialize_mta, AudioCaptureClient, AudioClient, DeviceEnumerator, Direction, Handle, SampleType, StreamMode, WaveFormat};

use super::{spawn_run, BackendHandle, Sink};
use crate::error::CaptureError;
use crate::types::SystemAudioInfo;

const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;

pub(crate) fn info() -> SystemAudioInfo {
    SystemAudioInfo { supported: true, reason: None, method: "WASAPI loopback".into() }
}

struct Open {
    client: AudioClient,
    capture: AudioCaptureClient,
    event: Handle,
    endpoint_id: String,
}

fn open() -> Result<Open, CaptureError> {
    let dev_err = |what: &str, e: &dyn std::fmt::Display| CaptureError::Device(format!("{what}: {e}"));
    let enumerator = DeviceEnumerator::new().map_err(|e| dev_err("cannot list audio devices", &e))?;
    let device = enumerator.get_default_device(&Direction::Render).map_err(|e| dev_err("no default playback device", &e))?;
    let endpoint_id = device.get_id().unwrap_or_default();
    let mut client = device.get_iaudioclient().map_err(|e| dev_err("cannot open the playback device", &e))?;
    let fmt = WaveFormat::new(32, 32, &SampleType::Float, RATE as usize, CHANNELS as usize, None);
    let (default_period, _min) = client.get_device_period().map_err(|e| dev_err("cannot read the device period", &e))?;
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: default_period };
    // Direction::Capture on a render device = loopback.
    client.initialize_client(&fmt, &Direction::Capture, &mode).map_err(|e| dev_err("cannot start loopback capture", &e))?;
    let event = client.set_get_eventhandle().map_err(|e| dev_err("cannot create the capture event", &e))?;
    let capture = client.get_audiocaptureclient().map_err(|e| dev_err("cannot get the capture client", &e))?;
    client.start_stream().map_err(|e| dev_err("cannot start the stream", &e))?;
    Ok(Open { client, capture, event, endpoint_id })
}

fn current_endpoint() -> Option<String> {
    let en = DeviceEnumerator::new().ok()?;
    en.get_default_device(&Direction::Render).ok()?.get_id().ok()
}

pub(crate) fn start(sink: Sink) -> Result<BackendHandle, CaptureError> {
    spawn_run("system", move |ready, stop| {
        let _ = initialize_mta();
        let mut cur = match open() {
            Ok(o) => {
                ready(Ok(()));
                Some(o)
            }
            Err(e) => {
                ready(Err(e));
                return;
            }
        };
        let t0 = Instant::now();
        let mut frames_sent: u64 = 0;
        let mut last_check = Instant::now();
        let mut queue: VecDeque<u8> = VecDeque::with_capacity(RATE as usize * 8 * 2);
        let bytes_per_frame = CHANNELS as usize * 4;
        while !stop.load(Ordering::Relaxed) {
            let mut got = false;
            let mut broken = false;
            if let Some(o) = cur.as_ref() {
                let timed_out = o.event.wait_for_event(100).is_err();
                match o.capture.read_from_device_to_deque(&mut queue) {
                    Ok(_) => {
                        let n = queue.len() / bytes_per_frame * bytes_per_frame;
                        if n > 0 {
                            let bytes: Vec<u8> = queue.drain(..n).collect();
                            let samples: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                            frames_sent += (samples.len() / CHANNELS as usize) as u64;
                            sink(&samples, RATE, CHANNELS);
                            got = true;
                        }
                    }
                    Err(e) => {
                        tracing::warn!("loopback read failed ({e}); reopening");
                        broken = true;
                    }
                }
                let _ = timed_out;
            } else {
                std::thread::sleep(Duration::from_millis(100));
            }
            // Follow the default endpoint (every 2 s) and recover from a lost device.
            if broken || last_check.elapsed() > Duration::from_secs(2) {
                last_check = Instant::now();
                let changed = match (&cur, current_endpoint()) {
                    (Some(o), Some(now)) => o.endpoint_id != now,
                    (None, _) => true,
                    (Some(_), None) => false,
                };
                if broken || changed {
                    if let Some(o) = cur.take() {
                        let _ = o.client.stop_stream();
                    }
                    queue.clear();
                    cur = open().ok();
                }
            }
            // Loopback is silent when nothing plays: keep the timeline moving with zeros.
            if !got {
                let expected = (t0.elapsed().as_secs_f64() * RATE as f64) as u64;
                if expected > frames_sent + RATE as u64 / 10 {
                    let gap = ((expected - frames_sent) as usize).min(RATE as usize);
                    let zeros = vec![0f32; gap * CHANNELS as usize];
                    frames_sent += gap as u64;
                    sink(&zeros, RATE, CHANNELS);
                }
            }
        }
        if let Some(o) = cur.take() {
            let _ = o.client.stop_stream();
        }
    })
}
