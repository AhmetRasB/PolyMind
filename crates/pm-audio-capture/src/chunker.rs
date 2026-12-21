//! Energy based speech chunker. Takes a continuous 16 kHz mono stream and cuts it into speech segments for
//! speech-to-text: a segment ends after a pause (shorter pauses are enough the longer the segment already is) or is
//! force-cut at the quietest spot before `MAX_SECS`, in which case the next segment starts `OVERLAP_MS` earlier so
//! no word is lost at the cut. Silence is never sent, which keeps cost and hallucinated text down.

use crate::types::{Source, SpeechChunk};
use crate::TARGET_RATE;

const FRAME: usize = 320; // 20 ms
const FRAME_MS: u64 = 20;
const PREROLL_FRAMES: usize = 15; // 300 ms kept before the first loud frame
const HANG_FRAMES: usize = 8; // 160 ms of "still speech" after the level drops
const MIN_SPEECH_FRAMES: usize = 12; // shorter blips (clicks, keys) are dropped
const ABS_FLOOR_RMS: f32 = 0.004; // about -48 dBFS: below this it is never speech
const MAX_SECS: usize = 25;
const SOFT_SECS: usize = 12; // past this a short pause is enough to cut
pub const OVERLAP_MS: u32 = 1000;
const TRAIL_KEEP_FRAMES: usize = 8;

pub struct Chunker {
    source: Source,
    /// Absolute sample index of the next sample to arrive (timeline of this source).
    base_ms: u64,
    total_samples: u64,
    carry: Vec<f32>,
    noise_floor: f32,
    preroll: std::collections::VecDeque<Vec<f32>>,
    cur: Option<Cur>,
    next_seq: u64,
    hang: usize,
    /// Number of samples at the start of `cur` that duplicate the end of the previous chunk.
    out: Vec<SpeechChunk>,
}

struct Cur {
    frames: Vec<f32>,
    /// Absolute sample index of frames[0].
    start_sample: u64,
    speech_frames: usize,
    silence_run: usize,
    overlap_samples: usize,
    /// Per-frame rms, for choosing the quietest cut.
    rms: Vec<f32>,
}

fn rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    (frame.iter().map(|x| x * x).sum::<f32>() / frame.len() as f32).sqrt()
}

impl Chunker {
    /// `base_ms`: offset of this source's first sample from the start of the recording.
    pub fn new(source: Source, base_ms: u64) -> Self {
        Self { source, base_ms, total_samples: 0, carry: Vec::new(), noise_floor: 0.002, preroll: Default::default(), cur: None, next_seq: 0, hang: 0, out: Vec::new() }
    }

    fn ms_of(&self, sample: u64) -> u64 {
        self.base_ms + sample * 1000 / TARGET_RATE as u64
    }

    /// Adds samples; returns the chunks completed by them.
    pub fn push(&mut self, samples: &[f32]) -> Vec<SpeechChunk> {
        self.carry.extend_from_slice(samples);
        while self.carry.len() >= FRAME {
            let frame: Vec<f32> = self.carry.drain(..FRAME).collect();
            self.frame(frame);
        }
        std::mem::take(&mut self.out)
    }

    fn is_speech(&mut self, level: f32) -> bool {
        // Track the noise floor: fall quickly, rise slowly (so steady speech does not become "noise").
        if level < self.noise_floor {
            self.noise_floor = self.noise_floor * 0.9 + level * 0.1;
        } else {
            self.noise_floor = (self.noise_floor * 1.002).min(level);
        }
        self.noise_floor = self.noise_floor.clamp(0.0005, 0.05);
        level > ABS_FLOOR_RMS && level > self.noise_floor * 3.0
    }

    fn frame(&mut self, frame: Vec<f32>) {
        let level = rms(&frame);
        let speech = self.is_speech(level);
        let frame_start = self.total_samples;
        self.total_samples += FRAME as u64;

        if self.cur.is_none() {
            if speech {
                let mut frames = Vec::with_capacity(FRAME * 64);
                let mut r = Vec::new();
                let pre = std::mem::take(&mut self.preroll);
                let start_sample = frame_start - (pre.len() * FRAME) as u64;
                for p in pre {
                    r.push(rms(&p));
                    frames.extend_from_slice(&p);
                }
                r.push(level);
                frames.extend_from_slice(&frame);
                self.cur = Some(Cur { frames, start_sample, speech_frames: 1, silence_run: 0, overlap_samples: 0, rms: r });
                self.hang = HANG_FRAMES;
            } else {
                self.preroll.push_back(frame);
                if self.preroll.len() > PREROLL_FRAMES {
                    self.preroll.pop_front();
                }
            }
            return;
        }

        let mut cut: Option<usize> = None;
        {
            let cur = self.cur.as_mut().unwrap();
            cur.frames.extend_from_slice(&frame);
            cur.rms.push(level);
            if speech {
                cur.speech_frames += 1;
                cur.silence_run = 0;
                self.hang = HANG_FRAMES;
            } else if self.hang > 0 {
                self.hang -= 1;
            } else {
                cur.silence_run += 1;
            }
            let secs = cur.frames.len() / TARGET_RATE as usize;
            let need_silence = if secs < 8 { 35 } else if secs < SOFT_SECS { 22 } else { 12 }; // 700 / 440 / 240 ms
            if cur.silence_run >= need_silence {
                cut = Some(cur.frames.len());
            } else if secs >= MAX_SECS {
                cut = Some(quietest_cut(&cur.rms));
            }
        }
        if let Some(at) = cut {
            self.cut(at);
        }
    }

    /// Ends the current segment at sample `at` (frame aligned). A cut before the end keeps the rest (with overlap).
    fn cut(&mut self, at_samples: usize) {
        let Some(mut cur) = self.cur.take() else { return };
        let total = cur.frames.len();
        let forced = at_samples < total || cur.silence_run == 0;
        let overlap_keep = (OVERLAP_MS as usize * TARGET_RATE as usize / 1000).min(at_samples);
        let mut end = at_samples.min(total);
        if !forced {
            // Natural end: drop the trailing silence but keep a short tail.
            let tail = cur.silence_run.saturating_sub(TRAIL_KEEP_FRAMES) * FRAME;
            end = end.saturating_sub(tail);
        }
        let speech_frames = cur.speech_frames;
        let chunk_samples = cur.frames[..end].to_vec();
        let start_sample = cur.start_sample;
        let overlap_ms = (cur.overlap_samples * 1000 / TARGET_RATE as usize) as u32;
        if speech_frames >= MIN_SPEECH_FRAMES && !chunk_samples.is_empty() {
            let seq = self.next_seq;
            self.next_seq += 1;
            let start_ms = self.ms_of(start_sample);
            let end_ms = self.ms_of(start_sample + end as u64);
            self.out.push(SpeechChunk { source: self.source, seq, start_ms, end_ms, overlap_ms, samples: chunk_samples });
        }
        if at_samples < total {
            // Forced cut in the middle of speech: continue from `overlap` before the cut.
            let from = at_samples - overlap_keep;
            let rest = cur.frames.split_off(from);
            let rms_rest = cur.rms.split_off(from / FRAME);
            self.cur = Some(Cur { frames: rest, start_sample: start_sample + from as u64, speech_frames: rms_rest.iter().filter(|r| **r > ABS_FLOOR_RMS).count().max(1), silence_run: 0, overlap_samples: overlap_keep, rms: rms_rest });
            self.hang = HANG_FRAMES;
        } else {
            self.preroll.clear();
        }
    }

    /// Call once when the stream ends: emits whatever speech is still pending.
    pub fn finish(&mut self) -> Vec<SpeechChunk> {
        if !self.carry.is_empty() {
            let mut f = std::mem::take(&mut self.carry);
            f.resize(FRAME, 0.0);
            self.frame(f);
        }
        if let Some(cur) = self.cur.as_ref() {
            let n = cur.frames.len();
            self.cut(n);
        }
        std::mem::take(&mut self.out)
    }

    pub fn pending_ms(&self) -> u64 {
        self.cur.as_ref().map(|c| c.frames.len() as u64 * 1000 / TARGET_RATE as u64).unwrap_or(0)
    }
}

/// Sample index (frame aligned) of the quietest 3-frame window in the last 5 s of a long segment.
fn quietest_cut(rms_per_frame: &[f32]) -> usize {
    let n = rms_per_frame.len();
    let lo = n.saturating_sub(5 * 1000 / FRAME_MS as usize).max(4);
    let mut best = (f32::MAX, n);
    let mut i = lo;
    while i + 3 <= n {
        let m = rms_per_frame[i..i + 3].iter().sum::<f32>() / 3.0;
        if m < best.0 {
            best = (m, i + 2);
        }
        i += 1;
    }
    (best.1 * FRAME).max(FRAME * 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(secs: f32, amp: f32) -> Vec<f32> {
        // amplitude-modulated so the energy changes like speech
        (0..(16_000.0 * secs) as usize).map(|i| (i as f32 / 16_000.0 * 200.0 * std::f32::consts::TAU).sin() * amp * (0.6 + 0.4 * (i as f32 / 1600.0).sin().abs())).collect()
    }
    fn silence(secs: f32) -> Vec<f32> {
        vec![0.0; (16_000.0 * secs) as usize]
    }
    fn run(c: &mut Chunker, parts: &[Vec<f32>]) -> Vec<SpeechChunk> {
        let mut v = vec![];
        for p in parts {
            for piece in p.chunks(1000) {
                v.extend(c.push(piece));
            }
        }
        v.extend(c.finish());
        v
    }

    #[test]
    fn silence_makes_no_chunks() {
        let mut c = Chunker::new(Source::Mic, 0);
        assert!(run(&mut c, &[silence(5.0)]).is_empty());
    }

    #[test]
    fn short_blips_are_dropped() {
        let mut c = Chunker::new(Source::Mic, 0);
        assert!(run(&mut c, &[silence(1.0), tone(0.1, 0.3), silence(2.0)]).is_empty());
    }

    #[test]
    fn two_utterances_split_on_the_pause() {
        let mut c = Chunker::new(Source::System, 500);
        let ch = run(&mut c, &[silence(1.0), tone(2.0, 0.3), silence(1.5), tone(3.0, 0.3), silence(2.0)]);
        assert_eq!(ch.len(), 2, "{:?}", ch.iter().map(|c| (c.start_ms, c.end_ms)).collect::<Vec<_>>());
        assert_eq!(ch[0].seq, 0);
        assert_eq!(ch[1].seq, 1);
        // First starts ~1 s in (minus preroll) plus the 500 ms base offset.
        assert!((1_000..1_800).contains(&ch[0].start_ms), "{}", ch[0].start_ms);
        assert!(ch[0].end_ms > ch[0].start_ms + 2_000 && ch[0].end_ms < ch[0].start_ms + 3_200);
        assert!(ch.iter().all(|c| c.overlap_ms == 0));
        assert!(ch[1].start_ms > ch[0].end_ms);
    }

    #[test]
    fn long_speech_is_force_cut_with_overlap() {
        let mut c = Chunker::new(Source::Mic, 0);
        let ch = run(&mut c, &[tone(60.0, 0.3), silence(2.0)]);
        assert!(ch.len() >= 3, "{}", ch.len());
        for c in &ch {
            assert!(c.duration_ms() <= 26_500, "{}", c.duration_ms());
        }
        assert_eq!(ch[0].overlap_ms, 0);
        assert!(ch[1..].iter().all(|c| c.overlap_ms == OVERLAP_MS), "{:?}", ch.iter().map(|c| c.overlap_ms).collect::<Vec<_>>());
        // Consecutive chunks overlap by about a second on the timeline.
        let gap = ch[0].end_ms as i64 - ch[1].start_ms as i64;
        assert!((900..=1_100).contains(&gap), "{gap}");
    }

    #[test]
    fn stream_end_flushes_pending_speech() {
        let mut c = Chunker::new(Source::Mic, 0);
        let ch = run(&mut c, &[tone(2.0, 0.3)]);
        assert_eq!(ch.len(), 1);
    }

    #[test]
    fn quiet_noise_is_not_speech() {
        let mut c = Chunker::new(Source::Mic, 0);
        assert!(run(&mut c, &[tone(5.0, 0.004)]).is_empty());
    }
}
