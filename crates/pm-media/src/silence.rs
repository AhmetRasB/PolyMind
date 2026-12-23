//! Finds WAV files that hold only silence, so a transcription is refused before the audio is sent anywhere
//! (cloud models answer silence with made-up text such as "Thanks for watching!").
//!
//! Only plain WAV is read (PCM 8/16/24/32-bit and 32-bit float). Other formats are compressed and are left to the
//! model. Reading stops at the first loud sample, so a file with speech is only read up to its first sound.

use std::io::{BufReader, Read};
use std::path::Path;

/// Peak level under which a recording counts as silent: about -50 dBFS. Even quiet speech peaks far above it.
const SILENT_PEAK: f64 = 0.003;
/// Larger files are not scanned (a silent one this big is unlikely, and the scan would take long).
const MAX_SCAN_BYTES: u64 = 256 * 1024 * 1024;
/// Shorter audio is not judged: too little to tell.
const MIN_SAMPLES: u64 = 1600;

#[derive(Clone, Copy)]
enum Format {
    Pcm(u16),
    Float32,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

fn format_of(fmt: &[u8]) -> Option<Format> {
    let mut tag = u16_at(fmt, 0)?;
    let bits = u16_at(fmt, 14)?;
    if tag == 0xFFFE {
        // WAVE_FORMAT_EXTENSIBLE: the real format is the first two bytes of the sub-format GUID
        tag = u16_at(fmt, 24)?;
    }
    match (tag, bits) {
        (1, 8 | 16 | 24 | 32) => Some(Format::Pcm(bits)),
        (3, 32) => Some(Format::Float32),
        _ => None,
    }
}

/// Level of one sample, 0.0 to about 1.0.
fn level(f: Format, s: &[u8]) -> f64 {
    match f {
        Format::Pcm(8) => (f64::from(s[0]) - 128.0).abs() / 128.0,
        Format::Pcm(16) => f64::from(i16::from_le_bytes([s[0], s[1]])).abs() / 32768.0,
        Format::Pcm(24) => f64::from(i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8).abs() / 8_388_608.0,
        Format::Pcm(_) => f64::from(i32::from_le_bytes([s[0], s[1], s[2], s[3]])).abs() / 2_147_483_648.0,
        Format::Float32 => {
            let v = f64::from(f32::from_le_bytes([s[0], s[1], s[2], s[3]]));
            if v.is_finite() {
                v.abs()
            } else {
                1.0
            }
        }
    }
}

/// `Some(true)` when `path` is a WAV file whose samples are all near zero; `Some(false)` when it has sound;
/// `None` when it is not a WAV this reader understands, too short to judge, or too large to scan.
pub fn wav_is_silent(path: &Path) -> Option<bool> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_SCAN_BYTES {
        return None;
    }
    let mut r = BufReader::with_capacity(64 * 1024, file);
    let mut head = [0u8; 12];
    r.read_exact(&mut head).ok()?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return None;
    }
    let mut format = None;
    let mut block_align = 0usize;
    loop {
        let mut ch = [0u8; 8];
        r.read_exact(&mut ch).ok()?;
        let size = u32_at(&ch, 4)? as usize;
        match &ch[0..4] {
            b"fmt " => {
                let mut fmt = vec![0u8; size.min(64)];
                r.read_exact(&mut fmt).ok()?;
                if size > fmt.len() {
                    std::io::copy(&mut (&mut r).take((size - fmt.len()) as u64), &mut std::io::sink()).ok()?;
                }
                if size % 2 == 1 {
                    std::io::copy(&mut (&mut r).take(1), &mut std::io::sink()).ok()?;
                }
                format = format_of(&fmt);
                block_align = usize::from(u16_at(&fmt, 12)?);
            }
            b"data" => {
                let f = format?;
                let width = match f {
                    Format::Pcm(bits) => usize::from(bits / 8),
                    Format::Float32 => 4,
                };
                if block_align == 0 || block_align / width * width != block_align {
                    return None;
                }
                return scan(&mut r.take(size as u64), f, width);
            }
            _ => {
                // skip LIST, fact and other chunks (padded to an even size)
                let skip = size as u64 + (size as u64 & 1);
                let n = std::io::copy(&mut (&mut r).take(skip), &mut std::io::sink()).ok()?;
                if n < skip {
                    return None;
                }
            }
        }
    }
}

fn scan(r: &mut impl Read, f: Format, width: usize) -> Option<bool> {
    let mut buf = vec![0u8; 64 * 1024 - (64 * 1024) % (width * 6)];
    let mut carry = 0usize;
    let mut samples = 0u64;
    loop {
        let n = r.read(&mut buf[carry..]).ok()?;
        if n == 0 {
            break;
        }
        let have = carry + n;
        let whole = have - have % width;
        for s in buf[..whole].chunks_exact(width) {
            if level(f, s) > SILENT_PEAK {
                return Some(false);
            }
            samples += 1;
        }
        buf.copy_within(whole..have, 0);
        carry = have - whole;
    }
    (samples >= MIN_SAMPLES).then_some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav16(samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut v = b"RIFF".to_vec();
        v.extend_from_slice(&(36 + data.len() as u32 + 12).to_le_bytes());
        v.extend_from_slice(b"WAVE");
        v.extend_from_slice(b"fmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // PCM
        v.extend_from_slice(&1u16.to_le_bytes()); // mono
        v.extend_from_slice(&16_000u32.to_le_bytes());
        v.extend_from_slice(&32_000u32.to_le_bytes());
        v.extend_from_slice(&2u16.to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        // an extra chunk before the data, as many recorders write
        v.extend_from_slice(b"LIST");
        v.extend_from_slice(&3u32.to_le_bytes());
        v.extend_from_slice(b"abc\0");
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(data.len() as u32).to_le_bytes());
        v.extend_from_slice(&data);
        v
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn silent_and_spoken_wav() {
        let d = tempfile::tempdir().unwrap();
        // one second of digital silence with a little noise
        let quiet: Vec<i16> = (0..16_000).map(|i| if i % 7 == 0 { 20 } else { -3 }).collect();
        assert_eq!(wav_is_silent(&write(d.path(), "q.wav", &wav16(&quiet))), Some(true));
        // a tone in the middle of the file
        let mut tone = vec![0i16; 16_000];
        for (i, s) in tone.iter_mut().enumerate().skip(8000).take(800) {
            *s = ((i as f64 * 0.1).sin() * 6000.0) as i16;
        }
        assert_eq!(wav_is_silent(&write(d.path(), "t.wav", &wav16(&tone))), Some(false));
        // too short to judge
        assert_eq!(wav_is_silent(&write(d.path(), "s.wav", &wav16(&[0; 100]))), None);
    }

    #[test]
    fn other_files_are_not_judged() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(wav_is_silent(&write(d.path(), "a.wav", b"hello, this is text and not audio at all")), None);
        assert_eq!(wav_is_silent(&write(d.path(), "b.wav", b"RIFF")), None);
        assert_eq!(wav_is_silent(&d.path().join("missing.wav")), None);
        // a WAVE header with a compressed format (tag 2, ADPCM)
        let mut v = wav16(&[0; 4000]);
        v[20] = 2;
        assert_eq!(wav_is_silent(&write(d.path(), "c.wav", &v)), None);
    }
}
