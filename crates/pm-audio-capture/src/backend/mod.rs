//! Platform capture backends. Each one delivers interleaved f32 blocks to a [`Sink`] from its own thread.

use std::any::Any;
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;

use crate::error::CaptureError;

pub(crate) mod mic;

#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "windows")]
pub(crate) mod windows;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub(crate) mod other;

/// System / app audio: `system::start(sink)` and `system::info()`.
#[cfg(target_os = "macos")]
pub(crate) use macos as system;
#[cfg(target_os = "windows")]
pub(crate) use windows as system;
#[cfg(target_os = "linux")]
pub(crate) use linux as system;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub(crate) use other as system;

/// Receives audio blocks: interleaved samples, sample rate, channel count. Must be cheap and never block.
pub(crate) type Sink = Arc<dyn Fn(&[f32], u32, u16) + Send + Sync>;

/// A running capture. Dropping it stops the capture and joins its thread.
pub(crate) struct BackendHandle {
    stop: Option<Box<dyn FnOnce() + Send>>,
    join: Option<JoinHandle<()>>,
}

impl Drop for BackendHandle {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            s();
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Runs `init` on a dedicated thread (many audio streams are not `Send`), waits until it has reported whether the
/// capture started, then keeps the returned guard alive until the handle is dropped.
pub(crate) fn spawn<F>(name: &str, init: F) -> Result<BackendHandle, CaptureError>
where
    F: FnOnce() -> Result<Box<dyn Any>, CaptureError> + Send + 'static,
{
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), CaptureError>>();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let join = std::thread::Builder::new()
        .name(format!("pm-capture-{name}"))
        .spawn(move || match init() {
            Ok(guard) => {
                let _ = ready_tx.send(Ok(()));
                let _ = stop_rx.recv();
                drop(guard);
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
            }
        })
        .map_err(|e| CaptureError::Io(format!("cannot start the capture thread: {e}")))?;
    match ready_rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(())) => Ok(BackendHandle { stop: Some(Box::new(move || {
            let _ = stop_tx.send(());
        })), join: Some(join) }),
        Ok(Err(e)) => {
            let _ = join.join();
            Err(e)
        }
        Err(e) => Err(not_ready(e)),
    }
}

/// The capture thread neither started nor reported an error: it hung (timeout) or crashed (disconnected).
fn not_ready(e: mpsc::RecvTimeoutError) -> CaptureError {
    match e {
        mpsc::RecvTimeoutError::Timeout => CaptureError::Device("the audio device did not answer within 15 seconds".into()),
        mpsc::RecvTimeoutError::Disconnected => CaptureError::Device("the audio capture stopped unexpectedly while starting".into()),
    }
}

/// Like [`spawn`] but for capture loops that run on the thread themselves: `run` must call `ready` once (with the
/// result of the first setup) and then loop until the flag is set.
#[allow(dead_code)] // used by the Windows and Linux backends
pub(crate) fn spawn_run<F>(name: &str, run: F) -> Result<BackendHandle, CaptureError>
where
    F: FnOnce(Box<dyn FnOnce(Result<(), CaptureError>) + Send>, Arc<std::sync::atomic::AtomicBool>) + Send + 'static,
{
    use std::sync::atomic::{AtomicBool, Ordering};
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), CaptureError>>();
    let flag = Arc::new(AtomicBool::new(false));
    let f2 = flag.clone();
    let join = std::thread::Builder::new()
        .name(format!("pm-capture-{name}"))
        .spawn(move || {
            let ready: Box<dyn FnOnce(Result<(), CaptureError>) + Send> = Box::new(move |r| {
                let _ = ready_tx.send(r);
            });
            run(ready, f2);
        })
        .map_err(|e| CaptureError::Io(format!("cannot start the capture thread: {e}")))?;
    match ready_rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(())) => {
            let f = flag.clone();
            Ok(BackendHandle { stop: Some(Box::new(move || f.store(true, Ordering::Relaxed))), join: Some(join) })
        }
        Ok(Err(e)) => {
            flag.store(true, Ordering::Relaxed);
            let _ = join.join();
            Err(e)
        }
        Err(e) => {
            flag.store(true, Ordering::Relaxed);
            Err(not_ready(e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn spawn_reports_init_errors_and_crashes() {
        let e = spawn("t-err", || Err(CaptureError::Permission("blocked".into()))).err().unwrap();
        assert_eq!(e.kind(), "permission");
        let e = spawn("t-panic", || -> Result<Box<dyn Any>, CaptureError> { panic!("driver crashed") }).err().unwrap();
        assert!(e.to_string().contains("stopped unexpectedly"), "{e}");
    }

    #[test]
    fn spawn_keeps_the_guard_until_dropped() {
        struct G(Arc<AtomicBool>);
        impl Drop for G {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let d2 = dropped.clone();
        let h = spawn("t-ok", move || Ok(Box::new(G(d2)) as Box<dyn Any>)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!dropped.load(Ordering::SeqCst));
        drop(h);
        assert!(dropped.load(Ordering::SeqCst), "dropping the handle stops the capture and joins its thread");
    }

    #[test]
    fn spawn_run_without_ready_is_an_error_and_stop_ends_the_loop() {
        let e = spawn_run("t-noready", |_ready, _stop| {}).err().unwrap();
        assert!(e.to_string().contains("stopped unexpectedly"), "{e}");
        let ended = Arc::new(AtomicBool::new(false));
        let e2 = ended.clone();
        let h = spawn_run("t-loop", move |ready, stop| {
            ready(Ok(()));
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            e2.store(true, Ordering::SeqCst);
        })
        .unwrap();
        drop(h);
        assert!(ended.load(Ordering::SeqCst));
    }
}
