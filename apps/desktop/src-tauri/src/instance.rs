//! One Polymind per data folder. A second launch (double-clicking the app again on Windows or Linux while the first one
//! sits in the tray) would otherwise open the same database twice, run every channel bot and automation twice and
//! fight over the remote link. Instead it asks the running copy to show its window and quits.
//!
//! The running copy listens on a loopback port written to `instance.port` in the data folder; the handshake is a
//! fixed line each way, so a stale file that points at some other program is simply ignored.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

const PORT_FILE: &str = "instance.port";
const HELLO: &[u8] = b"polymind-show\n";
const ACK: &[u8] = b"polymind-ok\n";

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
