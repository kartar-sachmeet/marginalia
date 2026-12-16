//! The clock and battery shown in the status readout at the top of every screen.
//!
//! Both come from the system: local time through the C library, so `TZ` and
//! `/etc/localtime` apply, and the battery from `/sys/class/power_supply`, which
//! has the same layout on the tablet (max77818) and on a Linux laptop.

use std::path::Path;

const POWER_SUPPLY_DIR: &str = "/sys/class/power_supply";
const BATTERY_TYPE: &str = "Battery";
const SECONDS_PER_MINUTE: i64 = 60;
const MINUTES_PER_HOUR: i64 = 60;
const HOURS_PER_DAY: i64 = 24;
const HOURS_ON_A_CLOCK_FACE: u8 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceStatus {
    /// Local time, 0–23 and 0–59.
    pub hour: u8,
    pub minute: u8,
    /// None when the system reports no battery.
    pub battery: Option<Battery>,
    /// The tablet is on a Wi-Fi network.
    pub wifi: bool,
}

impl DeviceStatus {
    pub fn read() -> Self {
        let (hour, minute) = local_time();
        Self { hour, minute, battery: read_battery(Path::new(POWER_SUPPLY_DIR)), wifi: wifi_connected() }
    }

    /// "9:05", on a twelve-hour clock like the laptop's.
    pub fn clock_label(&self) -> String {
        let hour = match self.hour % HOURS_ON_A_CLOCK_FACE {
            0 => HOURS_ON_A_CLOCK_FACE,
            other => other,
        };
        format!("{hour}:{:02}", self.minute)
    }
}

/// "9:05" for a moment given in seconds since 1970, in local time.
pub fn clock_label_at(seconds: u64) -> String {
    let (hour, minute) = local_time_at(seconds as libc::time_t);
    DeviceStatus { hour, minute, battery: None, wifi: false }.clock_label()
}

fn local_time() -> (u8, u8) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as libc::time_t)
        .unwrap_or(0);
    local_time_at(now)
}

fn local_time_at(now: libc::time_t) -> (u8, u8) {
    // SAFETY: localtime_r only writes into the struct we hand it.
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&now, &mut parts) }.is_null() {
        // No zone information at all: show UTC rather than nothing.
        let minutes = now as i64 / SECONDS_PER_MINUTE;
        return (((minutes / MINUTES_PER_HOUR) % HOURS_PER_DAY) as u8, (minutes % MINUTES_PER_HOUR) as u8);
    }
    (parts.tm_hour as u8, parts.tm_min as u8)
}

/// The tablet's Wi-Fi is up and joined to a network. (A laptop names its
/// Wi-Fi differently, so the emulator shows none.)
fn wifi_connected() -> bool {
    const WIFI_OPERSTATE: &str = "/sys/class/net/wlan0/operstate";
    read_trimmed(Path::new(WIFI_OPERSTATE)).as_deref() == Some("up")
}

/// The first power supply of type "Battery", as the kernel reports it.
fn read_battery(power_supplies: &Path) -> Option<Battery> {
    let mut entries: Vec<_> = std::fs::read_dir(power_supplies).ok()?.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    entries.iter().find(|dir| read_trimmed(&dir.join("type")).as_deref() == Some(BATTERY_TYPE)).and_then(|dir| {
        let percent = read_trimmed(&dir.join("capacity"))?.parse::<u8>().ok()?.min(100);
        // "Full" while plugged in still counts: the cable is in.
        let charging = matches!(read_trimmed(&dir.join("status")).as_deref(), Some("Charging" | "Full"));
        Some(Battery { percent, charging })
    })
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|text| text.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supply(root: &Path, name: &str, kind: &str, capacity: &str, status: &str) {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("type"), format!("{kind}\n")).unwrap();
        std::fs::write(dir.join("capacity"), format!("{capacity}\n")).unwrap();
        std::fs::write(dir.join("status"), format!("{status}\n")).unwrap();
    }

    #[test]
    fn finds_the_battery_among_power_supplies() {
        let root = std::env::temp_dir().join(format!("marginalia-power-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        supply(&root, "max77818-charger", "USB", "0", "Charging");
        supply(&root, "max77818_battery", BATTERY_TYPE, "73", "Discharging");
        assert_eq!(read_battery(&root), Some(Battery { percent: 73, charging: false }));
        supply(&root, "max77818_battery", BATTERY_TYPE, "100", "Full");
        assert_eq!(read_battery(&root), Some(Battery { percent: 100, charging: true }));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn no_battery_directory_means_no_battery() {
        assert_eq!(read_battery(Path::new("/nonexistent/power_supply")), None);
    }

    #[test]
    fn clock_uses_twelve_hours() {
        let at = |hour, minute| DeviceStatus { hour, minute, battery: None, wifi: false }.clock_label();
        assert_eq!(at(0, 5), "12:05");
        assert_eq!(at(9, 30), "9:30");
        assert_eq!(at(12, 0), "12:00");
        assert_eq!(at(23, 59), "11:59");
    }
}
