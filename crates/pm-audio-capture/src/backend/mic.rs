//! Microphone capture through cpal (CoreAudio, WASAPI, ALSA/Pulse).

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream};

use super::{spawn, BackendHandle, Sink};
use crate::error::CaptureError;
use crate::types::DeviceInfo;

fn dev_name(d: &cpal::Device) -> String {
    d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "Unknown device".into())
}

fn dev_id(d: &cpal::Device) -> String {
    d.id().map(|i| i.to_string()).unwrap_or_else(|_| dev_name(d))
}

/// Names that belong to loopback / virtual taps, not to a person's microphone.
fn is_virtual(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("monitor of") || n.contains("polymind") || n.contains("process tap")
}

pub(crate) fn list() -> Vec<DeviceInfo> {
    let host = cpal::default_host();
    let default_id = host.default_input_device().map(|d| dev_id(&d));
    let Ok(devs) = host.input_devices() else { return vec![] };
    let mut out: Vec<DeviceInfo> = devs
        .filter_map(|d| {
            let name = dev_name(&d);
            if is_virtual(&name) {
                return None;
            }
            let id = dev_id(&d);
            Some(DeviceInfo { is_default: default_id.as_deref() == Some(id.as_str()), id, name })
        })
        .collect();
    out.sort_by_key(|d| !d.is_default);
    out
}

fn find(host: &cpal::Host, wanted: Option<&str>) -> Result<cpal::Device, CaptureError> {
    if let Some(w) = wanted.filter(|w| !w.is_empty()) {
        if let Ok(id) = w.parse::<cpal::DeviceId>() {
            if let Some(d) = host.device_by_id(&id) {
                return Ok(d);
            }
        }
        if let Ok(devs) = host.input_devices() {
            for d in devs {
                if dev_id(&d) == w || dev_name(&d) == w {
                    return Ok(d);
                }
            }
        }
        return Err(CaptureError::Device(format!("the microphone '{w}' is not connected any more")));
    }
    host.default_input_device().ok_or_else(|| CaptureError::Device("no microphone was found on this computer".into()))
}

fn build<T>(device: &cpal::Device, cfg: &cpal::StreamConfig, sink: Sink, conv: fn(T) -> f32) -> Result<Stream, CaptureError>
where
    T: cpal::SizedSample + Send + 'static,
{
    let rate = cfg.sample_rate;
    let ch = cfg.channels;
    let mut scratch: Vec<f32> = Vec::new();
    device
        .build_input_stream(
            cfg,
            move |data: &[T], _| {
                scratch.clear();
                scratch.extend(data.iter().map(|s| conv(*s)));
                sink(&scratch, rate, ch);
            },
            |e| tracing::warn!("microphone stream error: {e}"),
            None,
        )
        .map_err(map_build_err)
}

fn map_build_err(e: cpal::BuildStreamError) -> CaptureError {
    let s = e.to_string();
    let low = s.to_ascii_lowercase();
    if low.contains("permission") || low.contains("denied") || low.contains("access") || low.contains("not authorized") {
        CaptureError::Permission(format!("the microphone is blocked ({s})"))
    } else {
        CaptureError::Device(format!("cannot open the microphone: {s}"))
    }
}

pub(crate) fn start(device: Option<String>, sink: Sink) -> Result<BackendHandle, CaptureError> {
    spawn("mic", move || {
        let host = cpal::default_host();
        let dev = find(&host, device.as_deref())?;
        let supported = dev.default_input_config().map_err(|e| CaptureError::Device(format!("the microphone has no usable format: {e}")))?;
        let fmt = supported.sample_format();
        let cfg: cpal::StreamConfig = supported.into();
        let stream = match fmt {
            SampleFormat::F32 => build::<f32>(&dev, &cfg, sink, |s| s)?,
            SampleFormat::I16 => build::<i16>(&dev, &cfg, sink, |s| s as f32 / 32768.0)?,
            SampleFormat::U16 => build::<u16>(&dev, &cfg, sink, |s| (s as f32 - 32768.0) / 32768.0)?,
            SampleFormat::I32 => build::<i32>(&dev, &cfg, sink, |s| s as f32 / 2_147_483_648.0)?,
            SampleFormat::F64 => build::<f64>(&dev, &cfg, sink, |s| s as f32)?,
            SampleFormat::I8 => build::<i8>(&dev, &cfg, sink, |s| s as f32 / 128.0)?,
            SampleFormat::U8 => build::<u8>(&dev, &cfg, sink, |s| (s as f32 - 128.0) / 128.0)?,
            SampleFormat::U32 => build::<u32>(&dev, &cfg, sink, |s| ((s as f64 - 2_147_483_648.0) / 2_147_483_648.0) as f32)?,
            other => return Err(CaptureError::Device(format!("unsupported microphone sample format {other:?}"))),
        };
        stream.play().map_err(|e| CaptureError::Device(format!("cannot start the microphone: {e}")))?;
        Ok(Box::new(stream) as Box<dyn std::any::Any>)
    })
}
