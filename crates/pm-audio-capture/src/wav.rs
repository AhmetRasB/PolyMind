//! Crash-safe WAV writer: 16-bit PCM mono. The header is rewritten with the real sizes at every flush, so a file
//! left behind by a crash or power loss plays up to the last flush (at most a few seconds are lost).

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub struct WavWriter {
    file: File,
    path: PathBuf,
    rate: u32,
    data_bytes: u64,
    buf: Vec<u8>,
    /// Set once the file was closed on purpose; otherwise `Drop` saves what is buffered (a panicking pipeline).
    done: bool,
}

fn header(rate: u32, data_bytes: u64) -> [u8; 44] {
    let data = data_bytes.min(u32::MAX as u64 - 36) as u32;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * 2).to_le_bytes());
    h[32..34].copy_from_slice(&2u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

pub fn to_i16(x: f32) -> i16 {
    (x.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

impl WavWriter {
    pub fn create(path: &Path, rate: u32) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = File::create(path)?;
        file.write_all(&header(rate, 0))?;
        file.sync_data().ok();
        Ok(Self { file, path: path.to_path_buf(), rate, data_bytes: 0, buf: Vec::with_capacity(64 * 1024), done: false })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn samples_written(&self) -> u64 {
        self.data_bytes / 2 + self.buf.len() as u64 / 2
    }

    pub fn write(&mut self, samples: &[f32]) -> std::io::Result<()> {
        for s in samples {
            self.buf.extend_from_slice(&to_i16(*s).to_le_bytes());
        }
        if self.buf.len() >= 256 * 1024 {
            self.flush()?;
        }
        Ok(())
    }

    /// Writes buffered samples and fixes the header so the file is valid right now.
    pub fn flush(&mut self) -> std::io::Result<()> {
        if !self.buf.is_empty() {
            self.file.seek(SeekFrom::Start(44 + self.data_bytes))?;
            self.file.write_all(&self.buf)?;
            self.data_bytes += self.buf.len() as u64;
            self.buf.clear();
        }
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&header(self.rate, self.data_bytes))?;
        self.file.flush()?;
        let _ = self.file.sync_data();
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<PathBuf> {
        self.done = true;
        self.flush()?;
        Ok(self.path.clone())
    }

    /// Closes the file even when the last write fails (disk full, drive removed): the buffered tail is dropped, the
    /// file is cut back to the last complete flush and its header patched, so what was saved stays playable.
    /// Returns the path and the number of samples the file holds.
    pub fn finish_saved(mut self) -> std::io::Result<(PathBuf, u64)> {
        self.done = true;
        if self.flush().is_ok() {
            return Ok((self.path.clone(), self.data_bytes / 2));
        }
        self.buf.clear();
        // A failed flush may have left part of a block after the last good one: cut it off.
        let _ = self.file.set_len(44 + self.data_bytes);
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&header(self.rate, self.data_bytes))?;
        self.file.flush()?;
        let _ = self.file.sync_data();
        Ok((self.path.clone(), self.data_bytes / 2))
    }
}

impl Drop for WavWriter {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.flush();
        }
    }
}

fn open_track(p: &Path) -> std::io::Result<File> {
    use std::io::Read;
    let mut f = File::open(p)?;
    let mut head = [0u8; 44];
    f.read_exact(&mut head)?;
    if &head[0..4] != b"RIFF" {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a WAV file"));
    }
    Ok(f)
}

/// A whole WAV (16-bit mono) in memory, for sending one chunk to a transcription model.
pub fn encode(samples: &[f32], rate: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(&header(rate, samples.len() as u64 * 2));
    for s in samples {
        out.extend_from_slice(&to_i16(*s).to_le_bytes());
    }
    out
}

/// Reads a 16-bit mono PCM WAV written by this module back to f32 (used to re-transcribe a finished recording).
pub fn read_mono16(path: &Path) -> std::io::Result<(Vec<f32>, u32)> {
    let bytes = std::fs::read(path)?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a WAV file"));
    }
    let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let declared = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
    let avail = bytes.len() - 44;
    let n = if declared == 0 || declared > avail { avail } else { declared } / 2;
    let samples = (0..n).map(|i| i16::from_le_bytes([bytes[44 + i * 2], bytes[45 + i * 2]]) as f32 / 32768.0).collect();
    Ok((samples, rate))
}

/// Streams a 16-bit mono WAV through `f` in blocks of about 64 K samples (never the whole file in memory).
pub fn for_each_block(path: &Path, mut f: impl FnMut(&[f32])) -> std::io::Result<u32> {
    use std::io::Read;
    let mut file = File::open(path)?;
    let mut head = [0u8; 44];
    file.read_exact(&mut head)?;
    if &head[0..4] != b"RIFF" {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a WAV file"));
    }
    let rate = u32::from_le_bytes([head[24], head[25], head[26], head[27]]);
    let mut buf = vec![0u8; 128 * 1024];
    let mut carry: Option<u8> = None;
    loop {
        let off = carry.take().map(|b| { buf[0] = b; 1 }).unwrap_or(0);
        let n = file.read(&mut buf[off..])?;
        if n == 0 {
            break;
        }
        let total = off + n;
        let even = total / 2 * 2;
        if total % 2 == 1 {
            carry = Some(buf[total - 1]);
        }
        let block: Vec<f32> = buf[..even].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
        if !block.is_empty() {
            f(&block);
        }
    }
    Ok(rate)
}

/// Mixes several 16 kHz mono WAV files (the "You" and "Others" tracks) into one, streaming so that a multi-hour
/// recording never has to fit in memory. Samples are summed and clamped. Returns the length in samples.
/// A track that cannot be read (a file cut short by a crash before its header was written) is left out, so the other
/// track is still saved; it fails only when no input is usable.
pub fn mix_files(inputs: &[PathBuf], out: &Path) -> std::io::Result<u64> {
    use std::io::Read;
    let mut readers: Vec<File> = vec![];
    let mut last_err: Option<std::io::Error> = None;
    for p in inputs {
        match open_track(p) {
            Ok(f) => readers.push(f),
            Err(e) => {
                tracing::warn!("leaving {} out of the mix: {e}", p.display());
                last_err = Some(e);
            }
        }
    }
    if readers.is_empty() {
        return Err(last_err.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no recording to mix")));
    }
    let mut w = WavWriter::create(out, crate::TARGET_RATE)?;
    let mut bufs: Vec<Vec<u8>> = readers.iter().map(|_| vec![0u8; 64 * 1024]).collect();
    loop {
        let mut mixed: Vec<f32> = Vec::new();
        let mut any = false;
        for (r, b) in readers.iter_mut().zip(bufs.iter_mut()) {
            let mut got = 0;
            while got < b.len() {
                let n = r.read(&mut b[got..])?;
                if n == 0 {
                    break;
                }
                got += n;
            }
            let n = got / 2;
            if n > 0 {
                any = true;
            }
            if mixed.len() < n {
                mixed.resize(n, 0.0);
            }
            for i in 0..n {
                mixed[i] += i16::from_le_bytes([b[i * 2], b[i * 2 + 1]]) as f32 / 32768.0;
            }
        }
        if !any {
            break;
        }
        w.write(&mixed)?;
    }
    let n = w.samples_written();
    w.finish()?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_is_patched_at_every_flush() {
        let dir = std::env::temp_dir().join(format!("pm-wav-{}", std::process::id()));
        let path = dir.join("a.wav");
        let mut w = WavWriter::create(&path, 16_000).unwrap();
        w.write(&vec![0.25; 1600]).unwrap();
        w.flush().unwrap();
        // Simulate a crash: the writer is never finished, yet the file is already a valid 0.1 s WAV.
        let (s, rate) = read_mono16(&path).unwrap();
        assert_eq!((s.len(), rate), (1600, 16_000));
        assert!((s[0] - 0.25).abs() < 0.001);
        w.write(&vec![0.5; 800]).unwrap();
        let p = w.finish().unwrap();
        assert_eq!(read_mono16(&p).unwrap().0.len(), 2400);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mixing_sums_tracks_and_keeps_the_longer_length() {
        let dir = std::env::temp_dir().join(format!("pm-mix-{}", std::process::id()));
        let (a, b, out) = (dir.join("a.wav"), dir.join("b.wav"), dir.join("m.wav"));
        let mut wa = WavWriter::create(&a, 16_000).unwrap();
        wa.write(&vec![0.25; 3000]).unwrap();
        wa.finish().unwrap();
        let mut wb = WavWriter::create(&b, 16_000).unwrap();
        wb.write(&vec![0.5; 1000]).unwrap();
        wb.finish().unwrap();
        assert_eq!(mix_files(&[a, b], &out).unwrap(), 3000);
        let (s, _) = read_mono16(&out).unwrap();
        assert!((s[10] - 0.75).abs() < 0.001 && (s[2000] - 0.25).abs() < 0.001);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn streaming_read_matches_whole_read() {
        let dir = std::env::temp_dir().join(format!("pm-wavblk-{}", std::process::id()));
        let path = dir.join("s.wav");
        let mut w = WavWriter::create(&path, 16_000).unwrap();
        let src: Vec<f32> = (0..200_001).map(|i| ((i % 2000) as f32 / 2000.0) - 0.5).collect();
        w.write(&src).unwrap();
        w.finish().unwrap();
        let mut streamed = vec![];
        assert_eq!(for_each_block(&path, |b| streamed.extend_from_slice(b)).unwrap(), 16_000);
        assert_eq!(streamed, read_mono16(&path).unwrap().0);
        assert_eq!(streamed.len(), src.len());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dropped_writer_keeps_buffered_audio() {
        let dir = std::env::temp_dir().join(format!("pm-wavdrop-{}", std::process::id()));
        let path = dir.join("d.wav");
        let mut w = WavWriter::create(&path, 16_000).unwrap();
        w.write(&vec![0.25; 4000]).unwrap();
        drop(w); // e.g. the pipeline thread panicked before `finish`
        assert_eq!(read_mono16(&path).unwrap().0.len(), 4000);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn finish_saved_reports_what_is_on_disk() {
        let dir = std::env::temp_dir().join(format!("pm-wavsaved-{}", std::process::id()));
        let path = dir.join("f.wav");
        let mut w = WavWriter::create(&path, 16_000).unwrap();
        w.write(&vec![0.1; 1234]).unwrap();
        let (p, n) = w.finish_saved().unwrap();
        assert_eq!(n, 1234);
        assert_eq!(read_mono16(&p).unwrap().0.len(), 1234);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mixing_skips_a_broken_track() {
        let dir = std::env::temp_dir().join(format!("pm-mixbad-{}", std::process::id()));
        let (a, bad, missing, out) = (dir.join("a.wav"), dir.join("bad.wav"), dir.join("none.wav"), dir.join("m.wav"));
        let mut wa = WavWriter::create(&a, 16_000).unwrap();
        wa.write(&vec![0.25; 2000]).unwrap();
        wa.finish().unwrap();
        std::fs::write(&bad, b"RIFF").unwrap(); // a crash right after the file was created
        assert_eq!(mix_files(&[bad.clone(), a, missing.clone()], &out).unwrap(), 2000);
        assert!(mix_files(&[bad, missing], &out).is_err());
        assert!(mix_files(&[], &out).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn encode_roundtrips() {
        let b = encode(&[0.0, 1.0, -1.0], 16_000);
        assert_eq!(b.len(), 44 + 6);
        assert_eq!(&b[0..4], b"RIFF");
        assert_eq!(i16::from_le_bytes([b[46], b[47]]), 32767);
    }
}
