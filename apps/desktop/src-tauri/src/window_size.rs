//! Remembers the main window's size between runs (roadmap S2-106). The last size is kept in memory while the window
//! is resized and written to `window-size` in the app data folder when the window closes or the app quits.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Size used on the first run and when the saved file cannot be read.
pub const DEFAULT: (f64, f64) = (1360.0, 880.0);
/// The window's minimum size; a saved size below it is raised to it.
pub const MIN: (f64, f64) = (900.0, 600.0);
/// Anything larger than this in the file is treated as broken.
const MAX_SIDE: f64 = 16_384.0;

/// The size from the file's text (`"<width> <height>"`, logical pixels), raised to the minimum. `None` when the
/// text is not two finite numbers in range.
pub fn parse(text: &str) -> Option<(f64, f64)> {
    let mut it = text.split_whitespace().map(|p| p.parse::<f64>().ok());
    let (w, h) = (it.next()??, it.next()??);
    if it.next().is_some() || !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 || w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    Some((w.max(MIN.0).round(), h.max(MIN.1).round()))
}

pub fn format((w, h): (f64, f64)) -> String {
    format!("{} {}", w.round(), h.round())
}

pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("window-size")
}

/// The saved size, or the default.
pub fn load(data_dir: &Path) -> (f64, f64) {
    std::fs::read_to_string(file(data_dir)).ok().and_then(|t| parse(&t)).unwrap_or(DEFAULT)
}

/// The latest size of the main window, set on every resize and written on close and quit.
#[derive(Default)]
pub struct Latest(Mutex<Option<(f64, f64)>>);

impl Latest {
    pub fn set(&self, size: (f64, f64)) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(size);
    }

    /// Writes the latest size, if the window was resized this run. Errors are only logged: a read-only data folder
    /// must not stop the app from closing.
    pub fn save(&self, data_dir: &Path) {
        let Some(size) = *self.0.lock().unwrap_or_else(|e| e.into_inner()) else { return };
        if let Err(e) = std::fs::write(file(data_dir), format(size)) {
            tracing::warn!("could not remember the window size: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_sizes_are_read_back_and_kept_in_range() {
        assert_eq!(parse("1440 900"), Some((1440.0, 900.0)));
        assert_eq!(parse(" 1200.4\n800.6 "), Some((1200.0, 801.0)));
        assert_eq!(parse("500 300"), Some(MIN), "raised to the minimum");
        for bad in ["", "1200", "a b", "1200 800 3", "-1 800", "0 800", "NaN 800", "inf 800", "99999 800"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
        assert_eq!(parse(&format((1500.2, 950.7))), Some((1500.0, 951.0)));
    }

    #[test]
    fn the_last_size_is_written_on_save_and_loaded_on_the_next_start() {
        // No tempfile dev-dependency in this crate: a unique folder under the OS temp dir, removed at the end.
        let dir = std::env::temp_dir().join(format!("polymind-window-size-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        struct D(PathBuf);
        impl D {
            fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for D {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let d = D(dir);
        assert_eq!(load(d.path()), DEFAULT, "first run");
        let latest = Latest::default();
        latest.save(d.path());
        assert!(!file(d.path()).exists(), "nothing written when the window was never resized");
        latest.set((1000.0, 700.0));
        latest.set((1280.0, 820.0));
        latest.save(d.path());
        assert_eq!(load(d.path()), (1280.0, 820.0));
        std::fs::write(file(d.path()), "garbage").unwrap();
        assert_eq!(load(d.path()), DEFAULT, "a broken file falls back to the default");
    }
}
