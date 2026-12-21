//! Manual probe: `cargo run -p pm-audio-capture --example probe -- [--record SECONDS]`
//! Without arguments: lists devices and permission states (no stream is opened, no OS dialog appears).
//! With `--record N`: records the microphone and the system audio for N seconds into the temp folder and prints
//! the speech chunks (this triggers the OS permission dialogs on macOS the first time).
use pm_audio_capture::*;

fn main() {
    let mode = BackendMode::from_env();
    println!("{}", serde_json_like(&list_devices(mode)));
    println!("{:#?}", permission::check(mode));
    let args: Vec<String> = std::env::args().collect();
    let Some(i) = args.iter().position(|a| a == "--record") else { return };
    let secs: u64 = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(5);
    let dir = std::env::temp_dir().join("pm-audio-probe");
    let opts = CaptureOptions::new("probe", &dir, vec![Source::Mic, Source::System]);
    match CaptureSession::start(opts) {
        Err(e) => println!("start failed: {e}"),
        Ok(StartOutcome { session, mut chunks, problems }) => {
            for p in &problems {
                println!("problem: {p:?}");
            }
            for _ in 0..secs * 4 {
                std::thread::sleep(std::time::Duration::from_millis(250));
                println!("{:?}", session.levels());
            }
            let sum = session.stop();
            while let Ok(c) = chunks.try_recv() {
                println!("chunk {:?} #{} {}..{} ms", c.source, c.seq, c.start_ms, c.end_ms);
            }
            println!("files: {:?} ({} ms)", sum.files, sum.duration_ms);
        }
    }
}

fn serde_json_like(d: &DeviceList) -> String {
    format!("{d:#?}")
}
