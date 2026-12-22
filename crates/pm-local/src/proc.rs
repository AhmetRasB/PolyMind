//! Small process helpers: run a command with a timeout and capture its output, find binaries on PATH.
//! No console windows pop up on Windows.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
pub(crate) const DETACHED_PROCESS: u32 = 0x0000_0008;

/// A `tokio` command that never opens a console window. On Unix it leads its own process group, so
/// [`kill_tree`] also stops the helpers it starts (brew's downloads, installer sub-processes).
pub(crate) fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    #[cfg(unix)]
    c.process_group(0);
    c.stdin(Stdio::null()).kill_on_drop(true);
    c
}

/// Stop a child started with [`command`] together with the processes it started.
pub(crate) async fn kill_tree(child: &mut Child) {
    if let Some(pid) = child.id() {
        #[cfg(unix)]
        {
            let _ = std::process::Command::new("kill").args(["-TERM", &format!("-{pid}")]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
    let _ = child.kill().await;
}

/// How long the output pipes may stay open after the process itself ended (a background process it started can
/// inherit them and keep them open for hours).
pub(crate) const PIPE_GRACE: Duration = Duration::from_millis(1500);

/// Read a pipe into a shared buffer in the background.
fn collect(stream: Option<impl AsyncRead + Unpin + Send + 'static>) -> (Arc<Mutex<Vec<u8>>>, Option<tokio::task::JoinHandle<()>>) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let handle = stream.map(|mut s| {
        let buf = buf.clone();
        tokio::spawn(async move {
            let mut b = [0u8; 4096];
            while let Ok(n) = s.read(&mut b).await {
                if n == 0 {
                    break;
                }
                buf.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&b[..n]);
            }
        })
    });
    (buf, handle)
}

/// Captured output of a finished command.
#[derive(Debug, Clone)]
pub struct Captured {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Captured {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

/// Run `program args...`, capture stdout/stderr. `None` when it cannot start or times out.
/// Returns once the process ended, even when a background process it started (`lms server start`) still holds
/// the output pipes: what arrived within [`PIPE_GRACE`] is kept.
pub async fn run_capture(program: impl AsRef<std::ffi::OsStr>, args: &[&str], timeout: Duration) -> Option<Captured> {
    let mut c = command(program);
    c.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().ok()?;
    let (out, h_out) = collect(child.stdout.take());
    let (err, h_err) = collect(child.stderr.take());
    let handles: Vec<_> = [h_out, h_err].into_iter().flatten().collect();
    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(s)) => s,
        _ => {
            kill_tree(&mut child).await;
            handles.iter().for_each(|h| h.abort());
            return None;
        }
    };
    let aborts: Vec<_> = handles.iter().map(|h| h.abort_handle()).collect();
    let _ = tokio::time::timeout(PIPE_GRACE, futures::future::join_all(handles)).await;
    aborts.iter().for_each(|h| h.abort());
    let text = |b: &Arc<Mutex<Vec<u8>>>| String::from_utf8_lossy(&b.lock().unwrap_or_else(|e| e.into_inner())).into_owned();
    Some(Captured { code: status.code(), stdout: text(&out), stderr: text(&err) })
}

/// Blocking PATH lookup (`which`), honouring PATHEXT on Windows.
pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .collect()
    } else {
        vec![]
    };
    for dir in std::env::split_paths(&path) {
        let base = dir.join(name);
        if is_file(&base) {
            return Some(base);
        }
        for e in &exts {
            let mut s = base.clone().into_os_string();
            s.push(e);
            let p = PathBuf::from(s);
            if is_file(&p) {
                return Some(p);
            }
        }
    }
    None
}

fn is_file(p: &Path) -> bool {
    // Windows app execution aliases (`%LOCALAPPDATA%\Microsoft\WindowsApps\winget.exe`) are reparse points that
    // cannot be opened for metadata, so `is_file` says no although they run fine.
    p.is_file() || (cfg!(windows) && std::fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir()))
}

/// Home directory (`USERPROFILE` / `HOME`).
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn capture_does_not_wait_for_a_background_process_holding_the_pipes() {
        let t = std::time::Instant::now();
        let o = run_capture("sh", &["-c", "echo hi; echo oops 1>&2; sleep 6 & exit 2"], Duration::from_secs(20)).await.unwrap();
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert_eq!((o.code, o.stdout.trim(), o.stderr.trim()), (Some(2), "hi", "oops"));
    }

    #[tokio::test]
    async fn capture_times_out_and_kills_the_group() {
        let t = std::time::Instant::now();
        assert!(run_capture("sh", &["-c", "sleep 30"], Duration::from_millis(300)).await.is_none());
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(run_capture("/no/such/program", &[], Duration::from_secs(1)).await.is_none());
    }
}
