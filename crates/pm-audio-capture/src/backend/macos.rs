//! macOS system audio: a CoreAudio process tap (global tap, macOS 14.2+) wrapped in a private aggregate device.
//! The permission is "System Audio Recording" (Privacy & Security > Screen & System Audio Recording), separate
//! from Screen Recording and Microphone. The recipe follows the public CoreAudio sample for process taps.

use ca::aggregate_device_keys as agg_keys;
use ca::sub_device_keys as sub_keys;
use cidre::{cat, cf, core_audio as ca, ns, os};

use super::{spawn, BackendHandle, Sink};
use crate::error::CaptureError;
use crate::types::SystemAudioInfo;

pub(crate) const SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture";

pub(crate) fn os_version() -> (u32, u32) {
    static V: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *V.get_or_init(|| {
        let out = std::process::Command::new("/usr/bin/sw_vers").arg("-productVersion").output().ok();
        let s = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        let mut it = s.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
        (it.next().unwrap_or(0), it.next().unwrap_or(0))
    })
}

fn tap_supported() -> bool {
    let (maj, min) = os_version();
    maj > 14 || (maj == 14 && min >= 2)
}

pub(crate) fn info() -> SystemAudioInfo {
    if tap_supported() {
        SystemAudioInfo { supported: true, reason: None, method: "CoreAudio process tap".into() }
    } else {
        let (a, b) = os_version();
        SystemAudioInfo { supported: false, reason: Some(format!("capturing the audio of other apps needs macOS 14.2 or newer (this Mac runs {a}.{b})")), method: "CoreAudio process tap".into() }
    }
}

struct Ctx {
    sink: Sink,
    rate: u32,
    channels: u16,
}

extern "C" fn io_proc(
    _device: ca::Device,
    _now: &cat::AudioTimeStamp,
    input_data: &cat::AudioBufList<1>,
    _input_time: &cat::AudioTimeStamp,
    _output_data: &mut cat::AudioBufList<1>,
    _output_time: &cat::AudioTimeStamp,
    ctx: Option<&mut Ctx>,
) -> os::Status {
    let Some(ctx) = ctx else { return Default::default() };
    if input_data.number_buffers == 0 {
        return Default::default();
    }
    let b = input_data.buffers[0];
    if b.data.is_null() || b.data_bytes_size < 4 {
        return Default::default();
    }
    let n = b.data_bytes_size as usize / 4;
    // SAFETY: the tap delivers 32-bit float PCM; the buffer is valid for the duration of this callback.
    let samples = unsafe { std::slice::from_raw_parts(b.data as *const f32, n) };
    let ch = if b.number_channels > 0 { b.number_channels as u16 } else { ctx.channels };
    (ctx.sink)(samples, ctx.rate, ch);
    Default::default()
}

struct Running {
    // Field order is drop order: stop the IO first (this also destroys the aggregate device), then the tap,
    // then free the callback context.
    _started: ca::hardware::StartedDevice<ca::AggregateDevice>,
    _tap: ca::TapGuard,
    _ctx: Box<Ctx>,
}

pub(crate) fn start(sink: Sink) -> Result<BackendHandle, CaptureError> {
    if !tap_supported() {
        return Err(CaptureError::Unsupported(info().reason.unwrap_or_default()));
    }
    if let Some(crate::types::PermissionState::Denied) = crate::permission::macos_system_state() {
        return Err(CaptureError::Permission(crate::permission::SYSTEM_DENIED_HINT.into()));
    }
    spawn("system", move || {
        let perm = |what: &str, e: os::Error| CaptureError::Permission(format!("{what} ({e:?}). {}", crate::permission::SYSTEM_DENIED_HINT));
        let output = ca::System::default_output_device().map_err(|e| CaptureError::Device(format!("no output device to listen to ({e:?})")))?;
        let output_uid = output.uid().map_err(|e| CaptureError::Device(format!("cannot read the output device id ({e:?})")))?;

        let sub_device = cf::DictionaryOf::with_keys_values(&[sub_keys::uid()], &[output_uid.as_type_ref()]);

        let tap_desc = ca::TapDesc::with_mono_global_tap_excluding_processes(&ns::Array::new());
        let tap = tap_desc.create_process_tap().map_err(|e| perm("the system audio tap could not be created", e))?;
        let tap_uid = tap.uid().map_err(|e| CaptureError::Device(format!("cannot read the tap id ({e:?})")))?;
        let sub_tap = cf::DictionaryOf::with_keys_values(&[sub_keys::uid()], &[tap_uid.as_type_ref()]);

        let dict = cf::DictionaryOf::with_keys_values(
            &[
                agg_keys::is_private(),
                agg_keys::is_stacked(),
                agg_keys::tap_auto_start(),
                agg_keys::name(),
                agg_keys::main_sub_device(),
                agg_keys::uid(),
                agg_keys::sub_device_list(),
                agg_keys::tap_list(),
            ],
            &[
                cf::Boolean::value_true().as_type_ref(),
                cf::Boolean::value_false(),
                cf::Boolean::value_true(),
                cf::str!(c"Polymind meeting tap"),
                &output_uid,
                &cf::Uuid::new().to_cf_string(),
                &cf::ArrayOf::from_slice(&[sub_device.as_ref()]),
                &cf::ArrayOf::from_slice(&[sub_tap.as_ref()]),
            ],
        );
        let agg = ca::AggregateDevice::with_desc(&dict).map_err(|e| perm("the capture device could not be created", e))?;

        let asbd = tap.asbd().map_err(|e| CaptureError::Device(format!("cannot read the tap format ({e:?})")))?;
        let mut ctx = Box::new(Ctx { sink, rate: asbd.sample_rate.round().max(8000.0) as u32, channels: asbd.channels_per_frame.max(1) as u16 });

        let proc_id = agg.create_io_proc_id(io_proc, Some(&mut *ctx)).map_err(|e| perm("the capture callback could not be installed", e))?;
        let started = ca::device_start(agg, Some(proc_id)).map_err(|e| perm("the capture could not be started", e))?;
        Ok(Box::new(Running { _started: started, _tap: tap, _ctx: ctx }) as Box<dyn std::any::Any>)
    })
}
