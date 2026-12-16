//! Details for the settings panel: battery health, storage, Tailscale and
//! software versions. Read in the background when the panel opens, since
//! asking Tailscale takes a moment on the tablet.

use std::path::Path;

const POWER_SUPPLY_DIR: &str = "/sys/class/power_supply";
const BATTERY_TYPE: &str = "Battery";
const PERCENT: u64 = 100;
const BYTES_PER_GIGABYTE: f64 = 1_000_000_000.0;
/// Where tools/marginalia-tailscale installs Tailscale on the tablet.
const TAILSCALE: &str = "/home/root/.local/tailscale/tailscale";
const TAILSCALE_SOCKET: &str = "--socket=/run/tailscale/tailscaled.sock";
const TAILSCALE_RUNNING: &str = "Running";
const RELEASE_FILE: &str = "/usr/share/remarkable/update.conf";
const RELEASE_KEY: &str = "REMARKABLE_RELEASE_VERSION=";

#[derive(Debug, Clone, Default)]
pub struct SystemInfo {
    /// "82% · charging · health 88%".
    pub battery: String,
    /// "3.6 GB free of 6.6 GB".
    pub storage: String,
    /// "on · 100.101.102.103" or why not.
    pub tailscale: String,
    /// "Marginalia 0.1.0 · reMarkable 3.29.1.0".
    pub software: String,
}

impl SystemInfo {
    pub fn read() -> Self {
        Self { battery: battery(Path::new(POWER_SUPPLY_DIR)), storage: storage(&crate::config::data_dir()), tailscale: tailscale(), software: software() }
    }
}

fn battery(power_supplies: &Path) -> String {
    let Some(dir) = std::fs::read_dir(power_supplies).ok().and_then(|entries| {
        entries.flatten().map(|entry| entry.path()).find(|dir| read(&dir.join("type")).as_deref() == Some(BATTERY_TYPE))
    }) else {
        return "no battery".into();
    };
    let mut parts = Vec::new();
    if let Some(percent) = read(&dir.join("capacity")) {
        parts.push(format!("{percent}%"));
    }
    if let Some(status) = read(&dir.join("status")) {
        parts.push(status.to_lowercase());
    }
    let number = |name: &str| read(&dir.join(name)).and_then(|text| text.parse::<u64>().ok());
    if let (Some(full), Some(design)) = (number("charge_full"), number("charge_full_design")) {
        if design > 0 {
            parts.push(format!("health {}%", full * PERCENT / design));
        }
    }
    parts.join(" · ")
}

fn storage(dir: &Path) -> String {
    let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) else { return "unknown".into() };
    // SAFETY: statvfs only writes into the struct we hand it.
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stats) } != 0 {
        return "unknown".into();
    }
    let block = stats.f_frsize as f64;
    let gigabytes = |blocks: libc::fsblkcnt_t| blocks as f64 * block / BYTES_PER_GIGABYTE;
    format!("{:.1} GB free of {:.1} GB", gigabytes(stats.f_bavail), gigabytes(stats.f_blocks))
}

fn tailscale() -> String {
    if !Path::new(TAILSCALE).exists() {
        return "not installed".into();
    }
    let Ok(output) = std::process::Command::new(TAILSCALE).args([TAILSCALE_SOCKET, "status", "--json"]).output() else { return "not running".into() };
    let Ok(status) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else { return "not running".into() };
    let state = status.get("BackendState").and_then(|state| state.as_str()).unwrap_or("stopped");
    if state != TAILSCALE_RUNNING {
        return format!("off ({})", state.to_lowercase());
    }
    let address = status.pointer("/Self/TailscaleIPs/0").and_then(|address| address.as_str()).unwrap_or("no address yet");
    format!("on · {address}")
}

fn software() -> String {
    let marginalia = format!("Marginalia {}", env!("CARGO_PKG_VERSION"));
    let release = std::fs::read_to_string(RELEASE_FILE).ok().and_then(|text| text.lines().find_map(|line| line.strip_prefix(RELEASE_KEY).map(str::to_owned)));
    match release {
        Some(release) => format!("{marginalia} · reMarkable {release}"),
        None => marginalia,
    }
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|text| text.trim().to_owned())
}
