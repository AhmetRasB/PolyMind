//! One Polymind per data folder. A second launch (double-clicking the app again on Windows or Linux while the first one
//! sits in the tray) would otherwise open the same database twice, run every channel bot and automation twice and
//! fight over the remote link. Instead it asks the running copy to show its window and quits.
//!
//! Who owns the folder is decided by an OS file lock on `instance.lock`: it is atomic (two launches a split second
//! apart cannot both win) and the OS drops it when the process ends, even after a crash, so it never goes stale.
//! The running copy listens on a loopback port written to `instance.port` in the data folder; the handshake is a
//! fixed line each way, so a stale file that points at some other program is simply ignored.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

const LOCK_FILE: &str = "instance.lock";
const PORT_FILE: &str = "instance.port";
const HELLO: &[u8] = b"polymind-show\n";
const ACK: &[u8] = b"polymind-ok\n";

/// Keeps the data folder claimed for as long as it lives (the app keeps it until it exits).
pub struct InstanceLock(#[allow(dead_code)] Option<File>);

pub enum Claim {
    /// This process owns the folder.
    Mine(InstanceLock),
    /// Another Polymind holds it.
    Taken,
}

/// Claim `data_dir` for this process. Where file locks do not work (some network drives) it falls back to the
/// loopback handshake alone.
// File::try_lock is newer than the workspace's rust-version, but Tauri itself already needs a newer compiler.
#[allow(clippy::incompatible_msrv)]
pub fn claim(data_dir: &Path) -> Claim {
    let locked = std::fs::create_dir_all(data_dir)
        .and_then(|()| OpenOptions::new().create(true).truncate(false).write(true).open(data_dir.join(LOCK_FILE)))
        .map_err(TryLockError::Error)
        .and_then(|f| f.try_lock().map(|()| f));
    match locked {
        Ok(f) => Claim::Mine(InstanceLock(Some(f))),
        Err(TryLockError::WouldBlock) => Claim::Taken,
        Err(TryLockError::Error(e)) => {
            tracing::warn!("could not lock the data folder ({e}); relying on the running copy to answer");
            if signal_running(data_dir) {
                Claim::Taken
            } else {
                Claim::Mine(InstanceLock(None))
            }
        }
    }
}

/// Ask the copy that holds the folder to show its window. It may have only just started and not be listening yet,
/// so this retries until `wait` is over. Returns whether it answered.
pub fn wake_running(data_dir: &Path, wait: Duration) -> bool {
    let until = Instant::now() + wait;
    loop {
        if signal_running(data_dir) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// If a Polymind already runs on `data_dir`, asks it to show its window and returns true.
pub fn signal_running(data_dir: &Path) -> bool {
    let Some(port) = std::fs::read_to_string(data_dir.join(PORT_FILE)).ok().and_then(|t| t.trim().parse::<u16>().ok()) else {
        return false;
    };
    if port == 0 {
        return false;
    }
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
    if s.write_all(HELLO).is_err() {
        return false;
    }
    let mut buf = [0u8; ACK.len()];
    s.read_exact(&mut buf).is_ok() && buf == ACK
}

/// Answers later launches from a background thread; `on_show` runs once per launch.
pub fn listen(data_dir: &Path, on_show: impl Fn() + Send + 'static) -> std::io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    std::fs::create_dir_all(data_dir)?;
    std::fs::write(data_dir.join(PORT_FILE), port.to_string())?;
    std::thread::Builder::new().name("polymind-instance".into()).spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { continue };
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; HELLO.len()];
            if s.read_exact(&mut buf).is_ok() && buf == HELLO {
                let _ = s.write_all(ACK);
                on_show();
            }
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("polymind-instance-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn first_launch_finds_nobody() {
        let d = temp_dir("none");
        assert!(!signal_running(&d));
        std::fs::write(d.join(PORT_FILE), "not a port").unwrap();
        assert!(!signal_running(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn second_launch_wakes_the_first() {
        let d = temp_dir("wake");
        let shown = Arc::new(AtomicUsize::new(0));
        let s = shown.clone();
        listen(&d, move || {
            s.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        assert!(signal_running(&d));
        assert!(signal_running(&d));
        // The callback runs right after the reply is written; give the thread a moment.
        for _ in 0..50 {
            if shown.load(Ordering::SeqCst) == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(shown.load(Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_one_launch_owns_the_folder() {
        let d = temp_dir("lock");
        let Claim::Mine(first) = claim(&d) else { panic!("the first launch must own the folder") };
        // A second launch (a separate open of the lock file, as another process would make) loses.
        assert!(matches!(claim(&d), Claim::Taken));
        assert!(matches!(claim(&d), Claim::Taken));
        // Once the owner is gone (the OS also frees the lock when a process dies), the next launch wins.
        drop(first);
        // Other tests spawn processes; a child between fork and exec briefly shares every open file, the lock too.
        let until = Instant::now() + Duration::from_secs(2);
        let again = loop {
            match claim(&d) {
                Claim::Mine(l) => break Some(l),
                Claim::Taken if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
                Claim::Taken => break None,
            }
        };
        assert!(again.is_some(), "the folder must be free again");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn waking_waits_for_a_copy_that_is_still_starting() {
        let d = temp_dir("late");
        assert!(!wake_running(&d, Duration::from_millis(300)), "nobody answers");
        let d2 = d.clone();
        let late = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            listen(&d2, || {}).unwrap();
        });
        let started = Instant::now();
        assert!(wake_running(&d, Duration::from_secs(5)));
        assert!(started.elapsed() < Duration::from_secs(4));
        late.join().unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn stale_port_of_another_program_is_ignored() {
        let d = temp_dir("stale");
        // Something else listens on the recorded port but does not speak the handshake.
        let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        std::fs::write(d.join(PORT_FILE), other.local_addr().unwrap().port().to_string()).unwrap();
        std::thread::spawn(move || {
            if let Ok((mut c, _)) = other.accept() {
                let _ = c.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            }
        });
        assert!(!signal_running(&d));
        let _ = std::fs::remove_dir_all(&d);
    }
}
