//! Generated audio for demos and tests: nothing is opened, nothing is heard. Two voices that take turns,
//! as 16 kHz mono blocks delivered in real time through the same sink the real backends use.

use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::backend::{spawn, BackendHandle, Sink};
use crate::error::CaptureError;
use crate::types::Source;

/// Windows (seconds, within a 14 s cycle) in which each voice "speaks".
fn windows(source: Source) -> &'static [(f32, f32)] {
    match source {
        Source::Mic => &[(0.8, 4.0), (9.0, 12.0)],
        Source::System => &[(4.8, 8.2), (12.6, 13.8)],
    }
}

pub(crate) fn speaking(source: Source, t: f32) -> bool {
    let c = t % 14.0;
    windows(source).iter().any(|(a, b)| c >= *a && c < *b)
}

pub(crate) fn start(source: Source, sink: Sink) -> Result<BackendHandle, CaptureError> {
    spawn("fake", move || {
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        let t0 = Instant::now();
        let handle = std::thread::spawn(move || {
            let rate = 16_000u32;
            let block = 320usize;
            let freq = if source == Source::Mic { 180.0f32 } else { 130.0 };
            let mut n: u64 = 0;
            while !s2.load(Ordering::Relaxed) {
                let due = Duration::from_micros(n * block as u64 * 1_000_000 / rate as u64);
                let now = t0.elapsed();
                if due > now {
                    std::thread::sleep((due - now).min(Duration::from_millis(20)));
                    continue;
                }
                let mut buf = Vec::with_capacity(block);
                for i in 0..block {
                    let t = (n * block as u64 + i as u64) as f32 / rate as f32;
                    let v = if speaking(source, t) {
                        let env = 0.55 + 0.45 * (t * 3.1).sin().abs();
                        ((t * freq * std::f32::consts::TAU).sin() + 0.4 * (t * freq * 2.0 * std::f32::consts::TAU).sin()) * 0.18 * env
                    } else {
                        0.0
                    };
                    buf.push(v);
                }
                sink(&buf, rate, 1);
                n += 1;
            }
        });
        struct G(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);
        impl Drop for G {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
                if let Some(h) = self.1.take() {
                    let _ = h.join();
                }
            }
        }
        Ok(Box::new(G(stop, Some(handle))) as Box<dyn Any>)
    })
}
