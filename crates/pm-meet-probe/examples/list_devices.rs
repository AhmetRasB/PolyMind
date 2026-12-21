use cpal::traits::{DeviceTrait, HostTrait};

fn name(d: &cpal::Device) -> String {
    d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "?".into())
}

fn main() {
    let host = cpal::default_host();
    println!("cpal host: {:?}", host.id());
    let din = host.default_input_device().map(|d| name(&d));
    let dout = host.default_output_device().map(|d| name(&d));
    println!("\n== inputs (microphones) ==");
    for d in host.input_devices().into_iter().flatten() {
        let n = name(&d);
        println!("{} {n}", if din.as_deref() == Some(&n) { "*" } else { " " });
    }
    println!("\n== outputs (render; loopback candidates) ==");
    for d in host.output_devices().into_iter().flatten() {
        let n = name(&d);
        println!("{} {n}", if dout.as_deref() == Some(&n) { "*" } else { " " });
    }
    #[cfg(target_os = "windows")]
    wasapi_render();
}

#[cfg(target_os = "windows")]
fn wasapi_render() {
    use wasapi::{initialize_mta, DeviceEnumerator, Direction};
    let _ = initialize_mta();
    let Ok(en) = DeviceEnumerator::new() else { return println!("wasapi enumerator failed") };
    println!("\n== WASAPI render endpoints (loopback-capable, same API anarlog uses) ==");
    if let Ok(c) = en.get_device_collection(&Direction::Render) {
        for d in c.into_iter().flatten() {
            let n = d.get_friendlyname().unwrap_or_else(|_| "?".into());
            let sessions = d
                .get_iaudiosessionmanager()
                .and_then(|m| m.get_audiosessionenumerator())
                .and_then(|s| s.get_count())
                .unwrap_or(0);
            println!("  {n}  (audio sessions: {sessions})");
        }
    }
}
