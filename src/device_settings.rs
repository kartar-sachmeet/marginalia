//! Settings that belong to the tablet itself (not the library), changed in the
//! settings panel and kept in `<data>/settings.json`.

use serde::{Deserialize, Serialize};
use std::time::Duration;

const SETTINGS_FILE: &str = "settings.json";
const SECONDS_PER_MINUTE: u64 = 60;
/// The choices for "Sleep after", in minutes; None is never.
pub const SLEEP_CHOICES: [Option<u32>; 6] = [Some(5), Some(10), Some(20), Some(30), Some(60), None];
const DEFAULT_SLEEP_MINUTES: u32 = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceSettings {
    /// With no pen, touch or button input for this many minutes, the tablet
    /// locks and sleeps; None never.
    #[serde(default = "default_sleep_minutes")]
    pub sleep_after_minutes: Option<u32>,
    /// Set while the page for files from a computer is switched on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_page: Option<crate::web::Access>,
}

fn default_sleep_minutes() -> Option<u32> {
    Some(DEFAULT_SLEEP_MINUTES)
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self { sleep_after_minutes: default_sleep_minutes(), files_page: None }
    }
}

impl DeviceSettings {
    pub fn load() -> Self {
        std::fs::read_to_string(crate::config::data_dir().join(SETTINGS_FILE)).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let result = serde_json::to_vec_pretty(self).map_err(anyhow::Error::from).and_then(|json| Ok(std::fs::write(crate::config::data_dir().join(SETTINGS_FILE), json)?));
        if let Err(error) = result {
            eprintln!("marginalia: could not save the settings: {error}");
        }
    }

    pub fn sleep_after(&self) -> Option<Duration> {
        self.sleep_after_minutes.map(|minutes| Duration::from_secs(u64::from(minutes) * SECONDS_PER_MINUTE))
    }
}

/// "20 min", "1 h", "Never".
pub fn sleep_label(minutes: Option<u32>) -> String {
    const MINUTES_PER_HOUR: u32 = 60;
    match minutes {
        None => "Never".into(),
        Some(minutes) if minutes % MINUTES_PER_HOUR == 0 => format!("{} h", minutes / MINUTES_PER_HOUR),
        Some(minutes) => format!("{minutes} min"),
    }
}
