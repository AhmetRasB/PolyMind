//! A capture session: starts the requested sources, writes each to a WAV file as it arrives and cuts it into
//! speech chunks. Capture callbacks only hand blocks to a channel, so a slow disk or a slow transcriber can never
//! make the audio device drop samples.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::backend::{self, BackendHandle, Sink};
use crate::chunker::Chunker;
use crate::error::{CaptureError, StartError};
use crate::resample::{downmix, Resampler16k};
use crate::types::*;
use crate::wav::WavWriter;
use crate::TARGET_RATE;

enum Msg {
    Audio(Vec<f32>, u32),
    Pause,
    Resume,
    Stop,
}

#[derive(Default)]
struct LevelCell {
    rms: AtomicU32,
    peak: AtomicU32,
    /// ms since the session started when audio last arrived; `u64::MAX` = never.
    last_ms: AtomicU64,
}

impl LevelCell {
    fn new() -> Self {
        let c = Self::default();
        c.last_ms.store(u64::MAX, Ordering::Relaxed);
        c
    }
    fn update(&self, rms: f32, peak: f32, now_ms: u64) {
        let old_r = f32::from_bits(self.rms.load(Ordering::Relaxed));
        let old_p = f32::from_bits(self.peak.load(Ordering::Relaxed));
        self.rms.store(rms.max(old_r * 0.9).to_bits(), Ordering::Relaxed);
        self.peak.store(peak.max(old_p * 0.9).to_bits(), Ordering::Relaxed);
        self.last_ms.store(now_ms, Ordering::Relaxed);
    }
    fn snapshot(&self, now_ms: u64) -> Level {
        let last = self.last_ms.load(Ordering::Relaxed);
        Level { rms: f32::from_bits(self.rms.load(Ordering::Relaxed)), peak: f32::from_bits(self.peak.load(Ordering::Relaxed)), live: last != u64::MAX && now_ms.saturating_sub(last) < 2000 }
    }
}

#[derive(Default)]
struct Timeline {
    paused_since: Option<Instant>,
    paused_total: Duration,
}

struct Shared {
    start: Instant,
    timeline: Mutex<Timeline>,
    mic: LevelCell,
    system: LevelCell,
}

impl Shared {
    fn wall_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    /// Recorded time: wall time minus pauses.
    fn recorded_ms(&self) -> u64 {
        let t = self.timeline.lock().unwrap_or_else(|e| e.into_inner());
        let paused = t.paused_total + t.paused_since.map(|s| s.elapsed()).unwrap_or_default();
        self.start.elapsed().saturating_sub(paused).as_millis() as u64
    }
    fn cell(&self, s: Source) -> &LevelCell {
        match s {
            Source::Mic => &self.mic,
            Source::System => &self.system,
        }
    }
}

struct Pipe {
    source: Source,
    path: PathBuf,
    tx: Sender<Msg>,
    join: JoinHandle<Option<RecordedFile>>,
    backend: Option<BackendHandle>,
}

pub struct CaptureSession {
    shared: Arc<Shared>,
    pipes: Vec<Pipe>,
    paused: bool,
    pub dir: PathBuf,
}

pub struct StartOutcome {
    pub session: CaptureSession,
    /// Speech chunks as they are cut. Closes after `stop` once everything pending was sent.
    pub chunks: UnboundedReceiver<SpeechChunk>,
    /// Sources that could not start (the session still runs with the others).
    pub problems: Vec<SourceProblem>,
}

/// Replaces NaN / infinite samples (some drivers send them on glitches) with silence. One such sample would otherwise
/// poison the FFT resampler's state and silence the rest of the recording.
fn sanitize(samples: &mut [f32]) {
    for s in samples.iter_mut() {
        if !s.is_finite() {
            *s = 0.0;
        }
    }
}

/// Closes a writer after a failed write or flush and keeps what reached the disk.
fn close_saved(source: Source, w: WavWriter) -> Option<RecordedFile> {
    match w.finish_saved() {
        Ok((path, samples)) => Some(RecordedFile { source, path, duration_ms: samples * 1000 / TARGET_RATE as u64 }),
        Err(e) => {
            tracing::warn!("the recording file could not be closed: {e}");
            None
        }
    }
}

/// Writes `ms` of silence, so that sample 0 of every file is the start of the recording even when this source
/// delivered its first audio later than the others (the mixed file and re-transcription stay in sync).
fn write_lead_in(w: &mut WavWriter, ms: u64) -> std::io::Result<()> {
    let mut left = ms * TARGET_RATE as u64 / 1000;
    let zeros = vec![0f32; TARGET_RATE as usize];
    while left > 0 {
        let n = left.min(zeros.len() as u64) as usize;
        w.write(&zeros[..n])?;
        left -= n as u64;
    }
    Ok(())
}

fn pipeline(source: Source, rx: Receiver<Msg>, out: UnboundedSender<SpeechChunk>, shared: Arc<Shared>, path: PathBuf, flush_every: Duration) -> Option<RecordedFile> {
    let mut wav: Option<WavWriter> = None;
    let mut res: Option<Resampler16k> = None;
    let mut chunker: Option<Chunker> = None;
    let mut paused = false;
    let mut last_flush = Instant::now();
    let mut wav_failed = false;
    // What was saved before a write error (disk full, drive removed): still worth keeping for re-transcription.
    let mut partial: Option<RecordedFile> = None;
    let send = |cs: Vec<SpeechChunk>| {
        for c in cs {
            let _ = out.send(c);
        }
    };
    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::Audio(mut mono, rate) => {
                if paused || mono.is_empty() {
                    continue;
                }
                sanitize(&mut mono);
                let now_ms = shared.wall_ms();
                let (mut sum, mut peak) = (0f32, 0f32);
                for s in &mono {
                    sum += s * s;
                    peak = peak.max(s.abs());
                }
                shared.cell(source).update((sum / mono.len() as f32).sqrt(), peak, now_ms);
                if res.as_ref().map(|r| r.rate()) != Some(rate) {
                    res = Some(Resampler16k::new(rate));
                }
                let at_ms = shared.recorded_ms();
                if chunker.is_none() {
                    chunker = Some(Chunker::new(source, at_ms));
                }
                if wav.is_none() && !wav_failed {
                    match WavWriter::create(&path, TARGET_RATE) {
                        Ok(mut w) => match write_lead_in(&mut w, at_ms) {
                            Ok(()) => wav = Some(w),
                            Err(e) => {
                                tracing::warn!("recording write failed: {e}");
                                wav_failed = true;
                                partial = close_saved(source, w);
                            }
                        },
                        Err(e) => {
                            tracing::warn!("cannot create {}: {e}", path.display());
                            wav_failed = true;
                        }
                    }
                }
                let out16 = res.as_mut().map(|r| r.push(&mono)).unwrap_or_default();
                if out16.is_empty() {
                    continue;
                }
                if let Some(w) = wav.as_mut() {
                    let mut r = w.write(&out16);
                    if r.is_ok() && last_flush.elapsed() >= flush_every {
                        r = w.flush();
                        last_flush = Instant::now();
                    }
                    if let Err(e) = r {
                        // Disk full or drive removed: stop writing, keep what was saved for re-transcription.
                        tracing::warn!("recording write failed: {e}");
                        wav_failed = true;
                        if let Some(w) = wav.take() {
                            partial = close_saved(source, w);
                        }
                    }
                }
                if let Some(c) = chunker.as_mut() {
                    send(c.push(&out16));
                }
            }
            Msg::Pause => {
                paused = true;
                if let Some(c) = chunker.as_mut() {
                    send(c.finish());
                }
                // A new chunker starts after the pause so speech before and after is never glued together.
                chunker = None;
                if let Some(w) = wav.as_mut() {
                    let _ = w.flush();
                }
            }
            Msg::Resume => {
                paused = false;
                res = None;
            }
            Msg::Stop => break,
        }
    }
    if let Some(c) = chunker.as_mut() {
        send(c.finish());
    }
    match wav {
        Some(w) => close_saved(source, w),
        None => partial,
    }
}

fn recorded_on_disk(source: Source, path: &std::path::Path) -> Option<RecordedFile> {
    let len = std::fs::metadata(path).ok()?.len();
    let samples = len.checked_sub(44).filter(|n| *n > 0)? / 2;
    Some(RecordedFile { source, path: path.to_path_buf(), duration_ms: samples * 1000 / TARGET_RATE as u64 })
}

impl CaptureSession {
    pub fn start(opts: CaptureOptions) -> Result<StartOutcome, StartError> {
        let shared = Arc::new(Shared { start: Instant::now(), timeline: Mutex::new(Timeline::default()), mic: LevelCell::new(), system: LevelCell::new() });
        let (out_tx, out_rx) = unbounded_channel::<SpeechChunk>();
        let mut pipes: Vec<Pipe> = vec![];
        let mut problems: Vec<SourceProblem> = vec![];
        let mut errors: Vec<(Source, CaptureError)> = vec![];
        let mut seen = vec![];
        for source in opts.sources.iter().copied() {
            if seen.contains(&source) {
                continue;
            }
            seen.push(source);
            let (tx, rx) = mpsc::channel::<Msg>();
            let path = opts.dir.join(format!("{}-{}.wav", opts.session_id, source.as_str()));
            let sh = shared.clone();
            let out = out_tx.clone();
            let flush = Duration::from_secs(opts.flush_secs.max(1));
            let p2 = path.clone();
            let join = match std::thread::Builder::new().name(format!("pm-capture-pipe-{}", source.as_str())).spawn(move || pipeline(source, rx, out, sh, p2, flush)) {
                Ok(j) => j,
                Err(e) => {
                    errors.push((source, CaptureError::Io(e.to_string())));
                    continue;
                }
            };
            let tx2 = tx.clone();
            let sink: Sink = Arc::new(move |data: &[f32], rate: u32, channels: u16| {
                let _ = tx2.send(Msg::Audio(downmix(data, channels), rate));
            });
            let started = match (opts.backend, source) {
                (BackendMode::Fake, s) => crate::fake::start(s, sink),
                (BackendMode::Real, Source::Mic) => backend::mic::start(opts.mic_device.clone(), sink),
                (BackendMode::Real, Source::System) => backend::system::start(sink),
            };
            match started {
                Ok(h) => pipes.push(Pipe { source, path, tx, join, backend: Some(h) }),
                Err(e) => {
                    let _ = tx.send(Msg::Stop);
                    let _ = join.join();
                    problems.push(SourceProblem { source, message: e.to_string(), kind: e.kind().into() });
                    errors.push((source, e));
                }
            }
        }
        drop(out_tx);
        if pipes.is_empty() {
            return Err(StartError(errors));
        }
        Ok(StartOutcome { session: CaptureSession { shared, pipes, paused: false, dir: opts.dir }, chunks: out_rx, problems })
    }

    pub fn sources(&self) -> Vec<Source> {
        self.pipes.iter().map(|p| p.source).collect()
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn pause(&mut self) {
        if self.paused {
            return;
        }
        self.paused = true;
        self.shared.timeline.lock().unwrap_or_else(|e| e.into_inner()).paused_since = Some(Instant::now());
        for p in &self.pipes {
            let _ = p.tx.send(Msg::Pause);
        }
    }

    pub fn resume(&mut self) {
        if !self.paused {
            return;
        }
        self.paused = false;
        {
            let mut t = self.shared.timeline.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = t.paused_since.take() {
                t.paused_total += s.elapsed();
            }
        }
        for p in &self.pipes {
            let _ = p.tx.send(Msg::Resume);
        }
    }

    /// Recorded time so far (pauses excluded).
    pub fn elapsed_ms(&self) -> u64 {
        self.shared.recorded_ms()
    }

    pub fn levels(&self) -> Levels {
        let now = self.shared.wall_ms();
        let has = |s| self.pipes.iter().any(|p| p.source == s);
        Levels {
            mic: has(Source::Mic).then(|| self.shared.mic.snapshot(now)),
            system: has(Source::System).then(|| self.shared.system.snapshot(now)),
        }
    }

    /// Stops the devices, flushes the files and the last chunks. Blocking: call from a blocking task.
    pub fn stop(mut self) -> StopSummary {
        let duration_ms = self.shared.recorded_ms();
        // Backends first (no more audio), then tell the pipelines to finish.
        for p in self.pipes.iter_mut() {
            p.backend = None;
        }
        let mut files = vec![];
        for p in self.pipes.drain(..) {
            let _ = p.tx.send(Msg::Stop);
            match p.join.join() {
                Ok(Some(f)) => files.push(f),
                Ok(None) => {}
                Err(_) => {
                    // The pipeline panicked: its writer saved the buffered audio while unwinding, keep the file.
                    tracing::warn!("the {} recording pipeline stopped unexpectedly", p.source.as_str());
                    if let Some(f) = recorded_on_disk(p.source, &p.path) {
                        files.push(f);
                    }
                }
            }
        }
        StopSummary { files, duration_ms }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared_started_ago(ms: u64) -> Arc<Shared> {
        let start = Instant::now().checked_sub(Duration::from_millis(ms)).unwrap_or_else(Instant::now);
        Arc::new(Shared { start, timeline: Mutex::new(Timeline::default()), mic: LevelCell::new(), system: LevelCell::new() })
    }

    fn tone(n: usize) -> Vec<f32> {
        (0..n).map(|i| (i as f32 / 16_000.0 * 220.0 * std::f32::consts::TAU).sin() * 0.3).collect()
    }

    #[test]
    fn late_source_file_starts_with_silence_so_tracks_line_up() {
        let dir = std::env::temp_dir().join(format!("pm-pipe-lead-{}", std::process::id()));
        let path = dir.join("x-system.wav");
        // This source delivers its first audio 1.5 s after the recording started (a slow system-audio tap).
        let shared = shared_started_ago(1_500);
        let (tx, rx) = mpsc::channel();
        let (out, mut chunks) = unbounded_channel();
        tx.send(Msg::Audio(tone(16_000), 16_000)).unwrap();
        tx.send(Msg::Stop).unwrap();
        let f = pipeline(Source::System, rx, out, shared.clone(), path.clone(), Duration::from_secs(1)).unwrap();
        let (s, _) = crate::wav::read_mono16(&path).unwrap();
        let lead = s.iter().position(|v| v.abs() > 0.001).unwrap();
        assert!((23_500..26_000).contains(&lead), "lead-in {lead} samples");
        assert!(f.duration_ms >= 2_400, "{}", f.duration_ms);
        // The live chunk and the file agree on where the speech is.
        let c = chunks.try_recv().unwrap();
        let file_ms = lead as u64 * 1000 / 16_000;
        assert!(c.start_ms.abs_diff(file_ms) < 400, "chunk {} vs file {}", c.start_ms, file_ms);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn non_finite_samples_do_not_silence_the_rest() {
        let dir = std::env::temp_dir().join(format!("pm-pipe-nan-{}", std::process::id()));
        let path = dir.join("x-mic.wav");
        let shared = shared_started_ago(0);
        let (tx, rx) = mpsc::channel();
        let (out, _chunks) = unbounded_channel();
        let mut bad = tone(4_800);
        bad[10] = f32::NAN;
        bad[20] = f32::INFINITY;
        tx.send(Msg::Audio(bad, 48_000)).unwrap();
        for _ in 0..20 {
            tx.send(Msg::Audio(tone(4_800), 48_000)).unwrap();
        }
        tx.send(Msg::Stop).unwrap();
        pipeline(Source::Mic, rx, out, shared.clone(), path.clone(), Duration::from_secs(1)).unwrap();
        let (s, _) = crate::wav::read_mono16(&path).unwrap();
        let tail = &s[s.len() / 2..];
        assert!(tail.iter().any(|v| v.abs() > 0.05), "audio after the glitch must survive");
        let l = shared.mic.snapshot(shared.wall_ms());
        assert!(l.rms.is_finite() && l.peak.is_finite() && l.live);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unwritable_folder_still_gives_live_chunks() {
        // The target folder is a file: no WAV can be created, but transcription keeps getting speech.
        let base = std::env::temp_dir().join(format!("pm-pipe-ro-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let blocker = base.join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        let shared = shared_started_ago(0);
        let (tx, rx) = mpsc::channel();
        let (out, mut chunks) = unbounded_channel();
        tx.send(Msg::Audio(tone(32_000), 16_000)).unwrap();
        tx.send(Msg::Stop).unwrap();
        assert!(pipeline(Source::Mic, rx, out, shared, blocker.join("x-mic.wav"), Duration::from_secs(1)).is_none());
        assert!(chunks.try_recv().is_ok());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn no_sources_is_a_clear_error() {
        let mut opts = CaptureOptions::new("t", std::env::temp_dir(), vec![]);
        opts.backend = BackendMode::Fake;
        let e = CaptureSession::start(opts).err().unwrap();
        assert!(e.0.is_empty() && e.to_string().contains("no audio source was selected"));
    }
}
