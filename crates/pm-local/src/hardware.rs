//! Hardware detection: CPU, RAM, GPUs (+ VRAM), free disk. No admin rights needed.
//!
//! * NVIDIA: `nvidia-smi --query-gpu=...` (Windows, Linux).
//! * Windows other GPUs: PowerShell reading the display class registry key (`HardwareInformation.qwMemorySize`,
//!   a 64-bit value, unlike `Win32_VideoController.AdapterRAM` which saturates at 4 GB).
//! * macOS: Apple Silicon = unified memory (the RAM size); Intel Macs via `system_profiler`.
//! * Linux AMD/Intel: `/sys/class/drm/card*/device/mem_info_vram_total`, names from `lspci`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::proc::{env_path, home_dir, run_capture};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Other,
}

impl GpuVendor {
    pub fn from_name(name: &str) -> Self {
        let l = name.to_ascii_lowercase();
        if l.contains("nvidia") || l.contains("geforce") || l.contains("quadro") || l.contains("tesla") || l.contains("rtx") {
            Self::Nvidia
        } else if l.contains("amd") || l.contains("radeon") || l.contains("advanced micro") || l.contains("ati ") {
            Self::Amd
        } else if l.contains("intel") || l.contains("arc ") || l.contains("iris") || l.contains("uhd") {
            Self::Intel
        } else if l.contains("apple") {
            Self::Apple
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub vendor: GpuVendor,
    pub name: String,
    /// Dedicated video memory (or the unified memory size on Apple Silicon), MiB. 0 = unknown.
    pub vram_mb: u64,
    /// Free VRAM right now, when the tool reports it.
    #[serde(default)]
    pub free_vram_mb: Option<u64>,
    /// Apple unified memory (shares the system RAM).
    #[serde(default)]
    pub unified: bool,
    #[serde(default)]
    pub driver: Option<String>,
    /// Where the numbers came from: nvidia-smi | registry | wmi | sysfs | system_profiler | sysctl.
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CpuInfo {
    pub brand: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub arch: String,
    pub avx2: bool,
    pub avx512: bool,
    pub neon: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RamInfo {
    pub total_mb: u64,
    pub free_mb: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    /// The folder the free space was measured for (the models folder or the home directory).
    pub path: String,
    pub free_gb: f64,
    pub total_gb: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HardwareInfo {
    /// windows | macos | linux
    pub os: String,
    pub cpu: CpuInfo,
    pub ram: RamInfo,
    pub gpus: Vec<GpuInfo>,
    pub disk: DiskInfo,
    pub apple_silicon: bool,
}

impl HardwareInfo {
    /// Hand-made profile (tests, "what if" estimates).
    pub fn profile(ram_mb: u64, gpus: Vec<GpuInfo>, disk_free_gb: f64) -> Self {
        let apple = gpus.iter().any(|g| g.unified);
        Self {
            os: if apple { "macos".into() } else { "windows".into() },
            cpu: CpuInfo { brand: "profile".into(), physical_cores: 8, logical_cores: 16, arch: if apple { "aarch64".into() } else { "x86_64".into() }, avx2: !apple, avx512: false, neon: apple },
            ram: RamInfo { total_mb: ram_mb, free_mb: ram_mb * 7 / 10 },
            gpus,
            disk: DiskInfo { path: "/".into(), free_gb: disk_free_gb, total_gb: disk_free_gb * 2.0 },
            apple_silicon: apple,
        }
    }
}

// ------------------------------------------------------------------ parsers

/// `nvidia-smi --query-gpu=name,memory.total,memory.free,driver_version --format=csv,noheader,nounits`
pub fn parse_nvidia_smi(out: &str) -> Vec<GpuInfo> {
    let mut v = Vec::new();
    for line in out.lines() {
        let cols: Vec<&str> = line.split(',').map(|c| c.trim()).collect();
        if cols.len() < 2 || cols[0].is_empty() {
            continue;
        }
        let num = |s: &str| s.trim_end_matches("MiB").trim().parse::<f64>().ok().map(|f| f as u64);
        let Some(total) = num(cols[1]) else { continue };
        v.push(GpuInfo {
            vendor: GpuVendor::Nvidia,
            name: cols[0].to_string(),
            vram_mb: total,
            free_vram_mb: cols.get(2).and_then(|c| num(c)),
            unified: false,
            driver: cols.get(3).filter(|d| !d.is_empty() && !d.starts_with('[')).map(|d| d.to_string()),
            source: "nvidia-smi".into(),
        });
    }
    v
}

fn skip_adapter(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.contains("basic display") || l.contains("basic render") || l.contains("remote") || l.contains("virtual") || l.contains("mirror") || l.contains("parsec") || l.contains("displaylink")
}

/// Output of the Windows PowerShell script ([`WINDOWS_GPU_SCRIPT`]): a JSON array (or single object) of
/// `{Name, AdapterRAM, QwMem, Driver}`.
pub fn parse_windows_gpus(json: &str) -> Vec<GpuInfo> {
    let Ok(v) = serde_json::from_str::<Value>(json.trim().trim_start_matches('\u{feff}')) else { return vec![] };
    let items: Vec<Value> = match v {
        Value::Array(a) => a,
        o @ Value::Object(_) => vec![o],
        _ => vec![],
    };
    let mut out = Vec::new();
    for it in items {
        let Some(name) = it.get("Name").and_then(|n| n.as_str()).map(str::trim).filter(|n| !n.is_empty()) else { continue };
        if skip_adapter(name) {
            continue;
        }
        let as_u64 = |k: &str| it.get(k).and_then(|x| x.as_u64().or_else(|| x.as_f64().map(|f| f as u64))).unwrap_or(0);
        let qw = as_u64("QwMem");
        let adapter = as_u64("AdapterRAM");
        let (bytes, source) = if qw > 0 { (qw, "registry") } else { (adapter, "wmi") };
        out.push(GpuInfo {
            vendor: GpuVendor::from_name(name),
            name: name.to_string(),
            vram_mb: bytes / (1024 * 1024),
            free_vram_mb: None,
            unified: false,
            driver: it.get("Driver").and_then(|d| d.as_str()).filter(|d| !d.is_empty()).map(|d| d.to_string()),
            source: source.into(),
        });
    }
    out
}

/// Merge GPU lists: nvidia-smi is authoritative for NVIDIA adapters, drop the generic duplicates.
pub fn merge_gpus(smi: Vec<GpuInfo>, other: Vec<GpuInfo>) -> Vec<GpuInfo> {
    let mut v = smi;
    let has_nv = !v.is_empty();
    for g in other {
        if g.vendor == GpuVendor::Nvidia && has_nv {
            continue;
        }
        v.push(g);
    }
    v
}

/// `system_profiler SPDisplaysDataType -json` (macOS).
pub fn parse_system_profiler(json: &str, ram_mb: u64, apple_silicon: bool) -> Vec<GpuInfo> {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return vec![] };
    let mut out = Vec::new();
    for it in v.get("SPDisplaysDataType").and_then(|a| a.as_array()).cloned().unwrap_or_default() {
        let name = it.get("sppci_model").or_else(|| it.get("_name")).and_then(|n| n.as_str()).unwrap_or("GPU").to_string();
        let vendor = GpuVendor::from_name(&name);
        let vendor = if apple_silicon { GpuVendor::Apple } else { vendor };
        let vram = if apple_silicon {
            ram_mb
        } else {
            let s = it.get("spdisplays_vram").or_else(|| it.get("spdisplays_vram_shared")).and_then(|x| x.as_str()).unwrap_or("");
            parse_size_mb(s)
        };
        out.push(GpuInfo { vendor, name, vram_mb: vram, free_vram_mb: None, unified: apple_silicon, driver: None, source: "system_profiler".into() });
    }
    out
}

/// "8 GB", "1536 MB", "16 GB", "8GB" -> MiB.
pub fn parse_size_mb(s: &str) -> u64 {
    let s = s.trim();
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let n: f64 = s[..split].parse().unwrap_or(0.0);
    let unit = s[split..].split_whitespace().next().map(|u| u.to_ascii_uppercase());
    match unit.as_deref() {
        Some("GB") | Some("GIB") => (n * 1024.0) as u64,
        Some("MB") | Some("MIB") => n as u64,
        _ => 0,
    }
}

/// One DRM card: PCI vendor id (`0x1002`), total VRAM bytes (`mem_info_vram_total`).
pub fn gpu_from_sysfs(vendor_id: &str, vram_bytes: u64) -> Option<GpuInfo> {
    let vendor = match vendor_id.trim().to_ascii_lowercase().as_str() {
        "0x1002" => GpuVendor::Amd,
        "0x8086" => GpuVendor::Intel,
        "0x10de" => GpuVendor::Nvidia,
        _ => return None,
    };
    Some(GpuInfo { vendor, name: format!("{vendor:?} GPU").replace("Amd", "AMD"), vram_mb: vram_bytes / (1024 * 1024), free_vram_mb: None, unified: false, driver: None, source: "sysfs".into() })
}

/// `lspci` lines: `0a:00.0 VGA compatible controller: Advanced Micro Devices, Inc. [AMD/ATI] Navi 21 [Radeon RX 6800]`
pub fn parse_lspci(out: &str) -> Vec<String> {
    out.lines()
        .filter(|l| l.contains("VGA compatible controller") || l.contains("3D controller") || l.contains("Display controller"))
        .filter_map(|l| l.splitn(3, ':').nth(2).map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .collect()
}

// ------------------------------------------------------------------ detection

pub const WINDOWS_GPU_SCRIPT: &str = r#"$ErrorActionPreference='SilentlyContinue';
$cls='HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}';
$out=@(); Get-ChildItem $cls | ForEach-Object { $p=Get-ItemProperty $_.PSPath; if($p.DriverDesc){ $out += [pscustomobject]@{Name=$p.DriverDesc; AdapterRAM=0; QwMem=$(if($p.'HardwareInformation.qwMemorySize'){[uint64]$p.'HardwareInformation.qwMemorySize'}else{0}); Driver=$p.DriverVersion} } };
ConvertTo-Json -InputObject @($out) -Compress"#;

fn nvidia_smi_candidates() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("nvidia-smi")];
    if cfg!(windows) {
        if let Some(sr) = env_path("SystemRoot") {
            v.push(sr.join("System32").join("nvidia-smi.exe"));
        }
        if let Some(pf) = env_path("ProgramFiles") {
            v.push(pf.join("NVIDIA Corporation").join("NVSMI").join("nvidia-smi.exe"));
        }
    }
    v
}

async fn detect_nvidia() -> Vec<GpuInfo> {
    for c in nvidia_smi_candidates() {
        if let Some(o) = run_capture(&c, &["--query-gpu=name,memory.total,memory.free,driver_version", "--format=csv,noheader,nounits"], Duration::from_secs(8)).await {
            if o.ok() {
                let v = parse_nvidia_smi(&o.stdout);
                if !v.is_empty() {
                    return v;
                }
            }
        }
    }
    vec![]
}

async fn detect_windows_gpus() -> Vec<GpuInfo> {
    let o = run_capture("powershell.exe", &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", WINDOWS_GPU_SCRIPT], Duration::from_secs(12)).await;
    o.filter(|o| o.ok()).map(|o| parse_windows_gpus(&o.stdout)).unwrap_or_default()
}

async fn detect_linux_gpus() -> Vec<GpuInfo> {
    let mut v = tokio::task::spawn_blocking(|| {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir("/sys/class/drm") else { return out };
        let mut cards: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("card") && !n.contains('-'))).collect();
        cards.sort();
        for c in cards {
            let dev = c.join("device");
            let vendor = std::fs::read_to_string(dev.join("vendor")).unwrap_or_default();
            let vram = std::fs::read_to_string(dev.join("mem_info_vram_total")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
            if let Some(g) = gpu_from_sysfs(&vendor, vram) {
                out.push(g);
            }
        }
        out
    })
    .await
    .unwrap_or_default();
    if let Some(o) = run_capture("lspci", &[], Duration::from_secs(5)).await {
        assign_lspci_names(&mut v, parse_lspci(&o.stdout));
    }
    v
}

/// Give sysfs GPUs their `lspci` names, matched by vendor (lspci also lists adapters sysfs skipped, e.g. a server's
/// BMC display chip, and its order need not match the DRM card order).
pub fn assign_lspci_names(gpus: &mut [GpuInfo], names: Vec<String>) {
    let mut names: Vec<Option<String>> = names.into_iter().map(Some).collect();
    for g in gpus.iter_mut() {
        let slot = names.iter_mut().find(|n| n.as_deref().is_some_and(|n| GpuVendor::from_name(n) == g.vendor));
        if let Some(n) = slot.and_then(Option::take) {
            g.name = n;
        }
    }
}

fn default_models_dir() -> Option<PathBuf> {
    env_path("OLLAMA_MODELS").or_else(|| home_dir().map(|h| h.join(".ollama").join("models")))
}

struct SysSnapshot {
    cpu: CpuInfo,
    ram: RamInfo,
    disk: DiskInfo,
}

fn disk_for(path: &Path) -> DiskInfo {
    let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() else {
        return DiskInfo { path: path.display().to_string(), free_gb: 0.0, total_gb: 0.0 };
    };
    // The folder may not exist yet: measure the closest existing ancestor.
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let probe = probe.canonicalize().unwrap_or(probe);
    let best = disks
        .iter()
        .filter(|d| {
            let m = d.mount_point();
            probe.starts_with(m) || strip_unc(&probe).starts_with(m)
        })
        .max_by_key(|d| d.mount_point().as_os_str().len());
    let (free, total) = best.map(|d| (d.available_space(), d.total_space())).unwrap_or((0, 0));
    DiskInfo { path: path.display().to_string(), free_gb: round1(free as f64 / 1e9), total_gb: round1(total as f64 / 1e9) }
}

fn strip_unc(p: &Path) -> PathBuf {
    let s = p.display().to_string();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
}

fn round1(f: f64) -> f64 {
    (f * 10.0).round() / 10.0
}

fn snapshot(models_dir: Option<PathBuf>) -> SysSnapshot {
    use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};
    let sys = System::new_with_specifics(RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()).with_cpu(CpuRefreshKind::everything())).ok();
    let cpus = sys.as_ref().map(|s| s.cpus()).unwrap_or(&[]);
    let brand = cpus.first().map(|c| c.brand().trim().to_string()).unwrap_or_default();
    let logical = cpus.len().max(std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1));
    let physical = System::physical_core_count().unwrap_or(logical);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    let (avx2, avx512, neon) = (std::is_x86_feature_detected!("avx2"), std::is_x86_feature_detected!("avx512f"), false);
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    let (avx2, avx512, neon) = (false, false, cfg!(target_arch = "aarch64"));
    let path = models_dir.or_else(default_models_dir).or_else(home_dir).unwrap_or_else(|| PathBuf::from("."));
    SysSnapshot {
        cpu: CpuInfo { brand, physical_cores: physical, logical_cores: logical, arch: std::env::consts::ARCH.to_string(), avx2, avx512, neon },
        ram: RamInfo { total_mb: sys.as_ref().map(|s| s.total_memory()).unwrap_or(0) / (1024 * 1024), free_mb: sys.as_ref().map(|s| s.available_memory()).unwrap_or(0) / (1024 * 1024) },
        disk: disk_for(&path),
    }
}

/// Detect this machine. `models_dir`: where models are stored (free disk is measured there); default: Ollama's.
pub async fn detect(models_dir: Option<PathBuf>) -> HardwareInfo {
    let snap = tokio::task::spawn_blocking(move || snapshot(models_dir)).await.unwrap_or_else(|_| SysSnapshot {
        cpu: CpuInfo { brand: String::new(), physical_cores: 1, logical_cores: 1, arch: std::env::consts::ARCH.into(), avx2: false, avx512: false, neon: false },
        ram: RamInfo { total_mb: 0, free_mb: 0 },
        disk: DiskInfo { path: String::new(), free_gb: 0.0, total_gb: 0.0 },
    });
    let os = std::env::consts::OS;
    let apple_silicon = os == "macos" && cfg!(target_arch = "aarch64");
    let gpus = if os == "macos" {
        if apple_silicon {
            let name = if snap.cpu.brand.is_empty() { "Apple Silicon".to_string() } else { snap.cpu.brand.clone() };
            vec![GpuInfo { vendor: GpuVendor::Apple, name, vram_mb: snap.ram.total_mb, free_vram_mb: None, unified: true, driver: None, source: "sysctl".into() }]
        } else {
            let o = run_capture("system_profiler", &["SPDisplaysDataType", "-json"], Duration::from_secs(15)).await;
            o.map(|o| parse_system_profiler(&o.stdout, snap.ram.total_mb, false)).unwrap_or_default()
        }
    } else {
        let (smi, other) = if os == "windows" { tokio::join!(detect_nvidia(), detect_windows_gpus()) } else { tokio::join!(detect_nvidia(), detect_linux_gpus()) };
        merge_gpus(smi, other)
    };
    HardwareInfo { os: os.to_string(), cpu: snap.cpu, ram: snap.ram, gpus, disk: snap.disk, apple_silicon }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_smi_csv() {
        let g = parse_nvidia_smi("NVIDIA GeForce RTX 3060, 12288, 11013, 560.94\nNVIDIA GeForce RTX 4090, 24564, 23000, 560.94\n");
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].name, "NVIDIA GeForce RTX 3060");
        assert_eq!(g[0].vram_mb, 12288);
        assert_eq!(g[0].free_vram_mb, Some(11013));
        assert_eq!(g[0].driver.as_deref(), Some("560.94"));
        assert_eq!(g[1].vram_mb, 24564);
        assert!(parse_nvidia_smi("").is_empty());
        assert!(parse_nvidia_smi("No devices were found").is_empty());
        let na = parse_nvidia_smi("Tesla T4, 15360 MiB, [N/A], [N/A]");
        assert_eq!(na[0].vram_mb, 15360);
        assert_eq!(na[0].free_vram_mb, None);
        assert_eq!(na[0].driver, None);
    }

    #[test]
    fn windows_gpu_json() {
        let j = r#"[{"Name":"AMD Radeon RX 7800 XT","AdapterRAM":4293918720,"QwMem":17163091968,"Driver":"31.0.1"},
                    {"Name":"Microsoft Basic Display Adapter","AdapterRAM":0,"QwMem":0,"Driver":"1"},
                    {"Name":"Intel(R) UHD Graphics 770","AdapterRAM":1073741824,"QwMem":0,"Driver":"2"}]"#;
        let g = parse_windows_gpus(j);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].vendor, GpuVendor::Amd);
        assert_eq!(g[0].vram_mb, 16368); // 64-bit value, not the 4 GB-capped AdapterRAM
        assert_eq!(g[0].source, "registry");
        assert_eq!(g[1].vendor, GpuVendor::Intel);
        assert_eq!(g[1].vram_mb, 1024);
        // single object (PowerShell unwraps one-element arrays without -InputObject)
        assert_eq!(parse_windows_gpus(r#"{"Name":"NVIDIA GeForce GTX 1650","AdapterRAM":4293918720,"QwMem":4294967296}"#).len(), 1);
        assert!(parse_windows_gpus("garbage").is_empty());
    }

    #[test]
    fn merge_prefers_smi() {
        let smi = parse_nvidia_smi("NVIDIA GeForce RTX 3060, 12288, 1, 1");
        let other = parse_windows_gpus(r#"[{"Name":"NVIDIA GeForce RTX 3060","AdapterRAM":4293918720,"QwMem":0},{"Name":"Intel(R) UHD Graphics","AdapterRAM":1073741824}]"#);
        let m = merge_gpus(smi, other);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].vram_mb, 12288);
        assert_eq!(m[1].vendor, GpuVendor::Intel);
    }

    #[test]
    fn macos_and_linux() {
        let j = r#"{"SPDisplaysDataType":[{"_name":"kHW_AppleM3ProItem","sppci_model":"Apple M3 Pro","sppci_cores":"18"}]}"#;
        let g = parse_system_profiler(j, 36864, true);
        assert_eq!(g[0].vendor, GpuVendor::Apple);
        assert!(g[0].unified);
        assert_eq!(g[0].vram_mb, 36864);
        let j2 = r#"{"SPDisplaysDataType":[{"sppci_model":"AMD Radeon Pro 5500M","spdisplays_vram":"8 GB"}]}"#;
        assert_eq!(parse_system_profiler(j2, 16384, false)[0].vram_mb, 8192);
        let s = gpu_from_sysfs("0x1002\n", 17163091968).unwrap();
        assert_eq!((s.vendor, s.vram_mb), (GpuVendor::Amd, 16368));
        assert!(gpu_from_sysfs("0x1234", 1).is_none());
        assert_eq!(parse_size_mb("1536 MB"), 1536);
        assert_eq!(parse_size_mb("8GB"), 8192);
        assert_eq!(parse_size_mb(""), 0);
        assert_eq!(parse_size_mb("lots"), 0);
        let l = parse_lspci("0a:00.0 VGA compatible controller: Advanced Micro Devices, Inc. [AMD/ATI] Navi 21 [Radeon RX 6800 XT]\n00:1f.3 Audio device: Intel\n");
        assert_eq!(l.len(), 1);
        assert!(l[0].contains("Radeon RX 6800"));
    }

    #[test]
    fn lspci_names_match_by_vendor() {
        let mut g = vec![gpu_from_sysfs("0x1002", 17163091968).unwrap(), gpu_from_sysfs("0x8086", 0).unwrap()];
        let names = parse_lspci(
            "02:00.0 VGA compatible controller: ASPEED Technology, Inc. ASPEED Graphics Family (rev 41)\n\
             00:02.0 VGA compatible controller: Intel Corporation Raptor Lake-S GT1 [UHD Graphics 770]\n\
             0a:00.0 VGA compatible controller: Advanced Micro Devices, Inc. [AMD/ATI] Navi 31 [Radeon RX 7900 XTX]\n",
        );
        assign_lspci_names(&mut g, names);
        assert!(g[0].name.contains("Radeon RX 7900"), "{}", g[0].name);
        assert!(g[1].name.contains("UHD Graphics 770"), "{}", g[1].name);
    }

    #[test]
    fn vendor_names() {
        assert_eq!(GpuVendor::from_name("NVIDIA GeForce RTX 4090"), GpuVendor::Nvidia);
        assert_eq!(GpuVendor::from_name("AMD Radeon RX 7800 XT"), GpuVendor::Amd);
        assert_eq!(GpuVendor::from_name("Intel(R) Arc(TM) A770"), GpuVendor::Intel);
    }
}
