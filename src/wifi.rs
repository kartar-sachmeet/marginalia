//! Wi-Fi, through the tablet's own wpa_supplicant: the same one the stock app
//! drives, talked to over D-Bus with `busctl` (which the tablet has; no D-Bus
//! library needed).
//!
//! Everything slow (scanning takes seconds, connecting up to twenty) happens on
//! a worker thread. The settings panel sends it [`Command`]s and redraws when
//! [`Wifi::state`] changes.
//!
//! Networks added here are kept in `<data>/wifi-networks.json` (readable by
//! root only) and given back to wpa_supplicant whenever Marginalia starts,
//! because wpa_supplicant on the tablet keeps networks in memory only.
//!
//! The laptop build (the emulator) gets a pretend backend: it must never
//! touch the laptop's own Wi-Fi, which runs the same wpa_supplicant.

use serde::{Deserialize, Serialize};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Signal strength, in dBm, at which a network shows each number of bars.
const SIGNAL_BAR_THRESHOLDS_DBM: [i16; 4] = [-85, -75, -67, -55];
pub const SIGNAL_BARS: u8 = SIGNAL_BAR_THRESHOLDS_DBM.len() as u8;
/// The most networks a scan lists, strongest first.
const MAX_NETWORKS: usize = 8;
const SAVED_NETWORKS_FILE: &str = "wifi-networks.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connection {
    /// Wi-Fi is switched off.
    Off,
    Disconnected,
    Connecting(String),
    Connected { ssid: String, address: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub ssid: String,
    pub signal_dbm: i16,
    /// Needs a password.
    pub secured: bool,
    /// wpa_supplicant knows it already (no password to type).
    pub saved: bool,
}

impl Network {
    pub fn bars(&self) -> u8 {
        SIGNAL_BAR_THRESHOLDS_DBM.iter().filter(|&&threshold| self.signal_dbm >= threshold).count() as u8
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WifiState {
    pub connection: Connection,
    pub networks: Vec<Network>,
    pub scanning: bool,
    /// Something went wrong, for the panel to say.
    pub problem: Option<String>,
}

pub enum Command {
    /// Read the connection again.
    Refresh,
    Scan,
    Connect { ssid: String, password: Option<String> },
    SetEnabled(bool),
}

pub struct Wifi {
    state: Arc<Mutex<WifiState>>,
    commands: Sender<Command>,
}

impl Wifi {
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(WifiState { connection: Connection::Disconnected, networks: Vec::new(), scanning: false, problem: None }));
        let (commands, receiver) = channel();
        let worker = Worker { state: state.clone(), backend: backend() };
        let spawned = std::thread::Builder::new().name("wifi".into()).spawn(move || worker.run(receiver));
        if let Err(error) = spawned {
            eprintln!("marginalia: could not start the Wi-Fi worker: {error}");
        }
        let wifi = Self { state, commands };
        wifi.send(Command::Refresh);
        wifi
    }

    pub fn send(&self, command: Command) {
        // Only fails if the worker is gone, which is already logged.
        let _ = self.commands.send(command);
    }

    pub fn state(&self) -> WifiState {
        self.state.lock().map(|state| state.clone()).unwrap_or_else(|poisoned| poisoned.into_inner().clone())
    }

}

/// How long to wait for a connection before calling it failed.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(25);
const CONNECT_POLL: Duration = Duration::from_millis(700);

struct Worker {
    state: Arc<Mutex<WifiState>>,
    backend: Box<dyn Backend>,
}

impl Worker {
    fn run(mut self, commands: Receiver<Command>) {
        if let Err(error) = self.backend.restore_saved(&load_saved()) {
            eprintln!("marginalia: could not hand saved Wi-Fi networks back: {error:#}");
        }
        for command in commands {
            let result = match command {
                Command::Refresh => Ok(()),
                Command::Scan => self.scan(),
                Command::Connect { ssid, password } => self.connect(&ssid, password.as_deref()),
                Command::SetEnabled(on) => self.backend.set_enabled(on),
            };
            self.update(|state| state.problem = result.as_ref().err().map(|error| format!("{error:#}")));
            if let Err(error) = result {
                eprintln!("marginalia: Wi-Fi: {error:#}");
            }
            self.refresh_connection();
        }
    }

    fn update(&self, change: impl FnOnce(&mut WifiState)) {
        if let Ok(mut state) = self.state.lock() {
            change(&mut state);
        }
    }

    fn refresh_connection(&mut self) {
        let connection = self.backend.connection().unwrap_or_else(|error| {
            eprintln!("marginalia: could not read the Wi-Fi state: {error:#}");
            Connection::Disconnected
        });
        self.update(|state| state.connection = connection);
    }

    fn scan(&mut self) -> anyhow::Result<()> {
        self.update(|state| state.scanning = true);
        let found = self.backend.scan();
        self.update(|state| {
            state.scanning = false;
            if let Ok(networks) = &found {
                state.networks = networks.clone();
            }
        });
        found.map(|_| ())
    }

    fn connect(&mut self, ssid: &str, password: Option<&str>) -> anyhow::Result<()> {
        self.update(|state| state.connection = Connection::Connecting(ssid.to_owned()));
        self.backend.connect(ssid, password)?;
        let started = std::time::Instant::now();
        while started.elapsed() < CONNECT_TIMEOUT {
            std::thread::sleep(CONNECT_POLL);
            if let Ok(Connection::Connected { ssid: joined, .. }) = self.backend.connection() {
                if joined == ssid {
                    if let Some(password) = password {
                        remember(ssid, password);
                    }
                    self.update(|state| state.networks.iter_mut().filter(|n| n.ssid == ssid).for_each(|n| n.saved = true));
                    return Ok(());
                }
            }
        }
        if password.is_some() {
            // A wrong password would otherwise be retried forever.
            self.backend.forget(ssid)?;
        }
        anyhow::bail!("Couldn't join {ssid}. Check the password and try again.")
    }
}

/// What the worker needs from the system's Wi-Fi.
trait Backend: Send {
    fn connection(&mut self) -> anyhow::Result<Connection>;
    /// Strongest first, one entry per name.
    fn scan(&mut self) -> anyhow::Result<Vec<Network>>;
    /// Starts joining `ssid` (with `password` for a network it doesn't know yet).
    fn connect(&mut self, ssid: &str, password: Option<&str>) -> anyhow::Result<()>;
    fn forget(&mut self, ssid: &str) -> anyhow::Result<()>;
    fn set_enabled(&mut self, on: bool) -> anyhow::Result<()>;
    /// Gives wpa_supplicant the networks added in Marginalia that it lacks.
    fn restore_saved(&mut self, saved: &[SavedNetwork]) -> anyhow::Result<()>;
}

#[cfg(feature = "emulator")]
fn backend() -> Box<dyn Backend> {
    Box::new(pretend::Pretend::default())
}

#[cfg(not(feature = "emulator"))]
fn backend() -> Box<dyn Backend> {
    Box::new(supplicant::Supplicant::default())
}

/// A network Marginalia added, kept so it survives a restart.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedNetwork {
    ssid: String,
    password: String,
}

fn saved_path() -> std::path::PathBuf {
    crate::config::data_dir().join(SAVED_NETWORKS_FILE)
}

fn load_saved() -> Vec<SavedNetwork> {
    std::fs::read_to_string(saved_path()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn remember(ssid: &str, password: &str) {
    let mut saved = load_saved();
    saved.retain(|network| network.ssid != ssid);
    saved.push(SavedNetwork { ssid: ssid.to_owned(), password: password.to_owned() });
    if let Err(error) = write_private(&saved_path(), &saved) {
        eprintln!("marginalia: could not remember the Wi-Fi network: {error:#}");
    }
}

/// Writes `value` as JSON that only the owner can read (it holds passwords).
fn write_private(path: &std::path::Path, value: &impl Serialize) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    const OWNER_ONLY: u32 = 0o600;
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(OWNER_ONLY).open(path)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    Ok(())
}

/// Keeps the strongest entry per name, strongest first.
fn strongest_first(mut networks: Vec<Network>) -> Vec<Network> {
    networks.retain(|network| !network.ssid.is_empty());
    networks.sort_by(|a, b| b.signal_dbm.cmp(&a.signal_dbm));
    let mut seen = std::collections::HashSet::new();
    networks.retain(|network| seen.insert(network.ssid.clone()));
    networks.truncate(MAX_NETWORKS);
    networks
}

#[cfg(not(feature = "emulator"))]
mod supplicant {
    //! wpa_supplicant's D-Bus interface, through `busctl --json=short`.
    use super::*;
    use anyhow::Context;
    use serde_json::Value;
    use std::process::Command as Process;

    const SERVICE: &str = "fi.w1.wpa_supplicant1";
    const ROOT_PATH: &str = "/fi/w1/wpa_supplicant1";
    const ROOT_INTERFACE: &str = "fi.w1.wpa_supplicant1";
    const INTERFACE: &str = "fi.w1.wpa_supplicant1.Interface";
    const BSS: &str = "fi.w1.wpa_supplicant1.BSS";
    const NETWORK: &str = "fi.w1.wpa_supplicant1.Network";
    const DEVICE: &str = "wlan0";
    const NO_OBJECT: &str = "/";
    const COMPLETED_STATE: &str = "completed";
    /// States on the way to a connection.
    const JOINING_STATES: [&str; 4] = ["authenticating", "associating", "associated", "4way_handshake"];
    const SCAN_POLL: Duration = Duration::from_millis(400);
    const SCAN_TIMEOUT: Duration = Duration::from_secs(10);
    const PASSWORD_KEY_MANAGEMENT: &str = "WPA-PSK";
    const OPEN_KEY_MANAGEMENT: &str = "NONE";

    #[derive(Default)]
    pub struct Supplicant {
        interface: Option<String>,
    }

    impl Backend for Supplicant {
        fn connection(&mut self) -> anyhow::Result<Connection> {
            if !link_is_up() {
                return Ok(Connection::Off);
            }
            let interface = self.interface()?;
            let state = string(&get(&interface, INTERFACE, "State")?);
            let bss = string(&get(&interface, INTERFACE, "CurrentBSS")?);
            let ssid = if bss == NO_OBJECT { String::new() } else { ssid_of(&get(&bss, BSS, "SSID")?) };
            Ok(match state.as_str() {
                COMPLETED_STATE => Connection::Connected { ssid, address: address() },
                joining if JOINING_STATES.contains(&joining) => Connection::Connecting(ssid),
                _ => Connection::Disconnected,
            })
        }

        fn scan(&mut self) -> anyhow::Result<Vec<Network>> {
            let interface = self.interface()?;
            call(&interface, INTERFACE, "Scan", &["a{sv}", "1", "Type", "s", "active"])?;
            let started = std::time::Instant::now();
            // The scan starts asynchronously: wait for it to begin, then to end.
            std::thread::sleep(SCAN_POLL);
            while started.elapsed() < SCAN_TIMEOUT && get(&interface, INTERFACE, "Scanning")?.as_bool() == Some(true) {
                std::thread::sleep(SCAN_POLL);
            }
            let saved: Vec<String> = self.saved_networks()?.into_iter().map(|(ssid, _)| ssid).collect();
            let mut networks = Vec::new();
            for bss in objects(&get(&interface, INTERFACE, "BSSs")?) {
                let values = get_many(&bss, BSS, &["SSID", "Signal", "Privacy"])?;
                let [ssid, signal, privacy] = values.as_slice() else { continue };
                let ssid = ssid_of(ssid);
                let saved = saved.contains(&ssid);
                networks.push(Network { ssid, signal_dbm: signal.as_i64().unwrap_or(i64::from(i16::MIN)) as i16, secured: privacy.as_bool().unwrap_or(true), saved });
            }
            Ok(strongest_first(networks))
        }

        fn connect(&mut self, ssid: &str, password: Option<&str>) -> anyhow::Result<()> {
            let interface = self.interface()?;
            let known = self.saved_networks()?.into_iter().find(|(saved, _)| saved == ssid).map(|(_, path)| path);
            let network = match (known, password) {
                (Some(path), None) => path,
                (known, password) => {
                    if let Some(old) = known {
                        // A new password replaces the old entry.
                        call(&interface, INTERFACE, "RemoveNetwork", &["o", &old])?;
                    }
                    add_network(&interface, ssid, password)?
                }
            };
            call(&interface, INTERFACE, "SelectNetwork", &["o", &network])?;
            Ok(())
        }

        fn forget(&mut self, ssid: &str) -> anyhow::Result<()> {
            let interface = self.interface()?;
            for (_, path) in self.saved_networks()?.into_iter().filter(|(saved, _)| saved == ssid) {
                call(&interface, INTERFACE, "RemoveNetwork", &["o", &path])?;
            }
            Ok(())
        }

        fn set_enabled(&mut self, on: bool) -> anyhow::Result<()> {
            if on {
                run("ip", &["link", "set", DEVICE, "up"])?;
                call(&self.interface()?, INTERFACE, "Reconnect", &[])?;
            } else {
                if let Ok(interface) = self.interface() {
                    call(&interface, INTERFACE, "Disconnect", &[])?;
                }
                run("ip", &["link", "set", DEVICE, "down"])?;
            }
            Ok(())
        }

        fn restore_saved(&mut self, saved: &[SavedNetwork]) -> anyhow::Result<()> {
            if saved.is_empty() {
                return Ok(());
            }
            let interface = self.interface()?;
            let known: Vec<String> = self.saved_networks()?.into_iter().map(|(ssid, _)| ssid).collect();
            for network in saved.iter().filter(|network| !known.contains(&network.ssid)) {
                let path = add_network(&interface, &network.ssid, Some(&network.password))?;
                // Enabled, so wpa_supplicant joins it by itself when it's in range.
                busctl(&["set-property", SERVICE, &path, NETWORK, "Enabled", "b", "true"])?;
            }
            Ok(())
        }
    }

    impl Supplicant {
        /// wpa_supplicant's object for wlan0, registering wlan0 if the stock app hasn't.
        fn interface(&mut self) -> anyhow::Result<String> {
            if let Some(interface) = &self.interface {
                if get(interface, INTERFACE, "Ifname").is_ok() {
                    return Ok(interface.clone());
                }
            }
            let mut found = None;
            for path in objects(&get(ROOT_PATH, ROOT_INTERFACE, "Interfaces")?) {
                if string(&get(&path, INTERFACE, "Ifname")?) == DEVICE {
                    found = Some(path);
                    break;
                }
            }
            let interface = match found {
                Some(path) => path,
                None => {
                    let created = call(ROOT_PATH, ROOT_INTERFACE, "CreateInterface", &["a{sv}", "1", "Ifname", "s", DEVICE])?;
                    created.first().map(string).context("wpa_supplicant made no interface for wlan0")?
                }
            };
            self.interface = Some(interface.clone());
            Ok(interface)
        }

        /// The networks wpa_supplicant knows, by name, with their objects.
        fn saved_networks(&mut self) -> anyhow::Result<Vec<(String, String)>> {
            let interface = self.interface()?;
            let mut saved = Vec::new();
            for path in objects(&get(&interface, INTERFACE, "Networks")?) {
                let properties = get(&path, NETWORK, "Properties")?;
                if let Some(ssid) = properties.get("ssid").and_then(|entry| entry.get("data")).and_then(Value::as_str) {
                    saved.push((ssid.trim_matches('"').to_owned(), path));
                }
            }
            Ok(saved)
        }
    }

    fn add_network(interface: &str, ssid: &str, password: Option<&str>) -> anyhow::Result<String> {
        let added = match password {
            Some(password) => call(interface, INTERFACE, "AddNetwork", &["a{sv}", "3", "ssid", "s", ssid, "psk", "s", password, "key_mgmt", "s", PASSWORD_KEY_MANAGEMENT])?,
            None => call(interface, INTERFACE, "AddNetwork", &["a{sv}", "2", "ssid", "s", ssid, "key_mgmt", "s", OPEN_KEY_MANAGEMENT])?,
        };
        added.first().map(string).context("wpa_supplicant did not add the network")
    }

    fn link_is_up() -> bool {
        const UP_FLAG: u32 = 0x1;
        std::fs::read_to_string(format!("/sys/class/net/{DEVICE}/flags"))
            .ok()
            .and_then(|flags| u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).ok())
            .is_some_and(|flags| flags & UP_FLAG != 0)
    }

    /// wlan0's IPv4 address, from `ip -4 -o addr show wlan0`.
    fn address() -> Option<String> {
        let output = Process::new("ip").args(["-4", "-o", "addr", "show", DEVICE]).output().ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        let after = text.split_once(" inet ")?.1;
        Some(after.split(['/', ' ']).next()?.to_owned())
    }

    fn get(path: &str, interface: &str, property: &str) -> anyhow::Result<Value> {
        get_many(path, interface, &[property])?.into_iter().next().context("busctl returned nothing")
    }

    /// Several properties of one object; busctl prints one JSON line each.
    fn get_many(path: &str, interface: &str, properties: &[&str]) -> anyhow::Result<Vec<Value>> {
        let mut args = vec!["get-property", SERVICE, path, interface];
        args.extend_from_slice(properties);
        Ok(busctl(&args)?.into_iter().map(|line| line.get("data").cloned().unwrap_or(Value::Null)).collect())
    }

    fn call(path: &str, interface: &str, method: &str, signature_and_args: &[&str]) -> anyhow::Result<Vec<Value>> {
        let mut args = vec!["call", SERVICE, path, interface, method];
        args.extend_from_slice(signature_and_args);
        let lines = busctl(&args)?;
        Ok(lines.into_iter().filter_map(|line| line.get("data").cloned()).flat_map(|data| data.as_array().cloned().unwrap_or_default()).collect())
    }

    fn busctl(args: &[&str]) -> anyhow::Result<Vec<Value>> {
        let output = Process::new("busctl").args(["--system", "--json=short"]).args(args).output().context("could not run busctl")?;
        if !output.status.success() {
            // The arguments can hold a Wi-Fi password, so only the method is named.
            anyhow::bail!("{} failed: {}", args.iter().take(5).last().unwrap_or(&""), String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| serde_json::from_str(line).ok()).collect())
    }

    fn run(program: &str, args: &[&str]) -> anyhow::Result<()> {
        let status = Process::new(program).args(args).status().with_context(|| format!("could not run {program}"))?;
        anyhow::ensure!(status.success(), "{program} {} failed", args.join(" "));
        Ok(())
    }

    fn string(value: &Value) -> String {
        value.as_str().unwrap_or_default().to_owned()
    }

    fn objects(value: &Value) -> Vec<String> {
        value.as_array().map(|items| items.iter().map(string).collect()).unwrap_or_default()
    }

    /// An SSID arrives as an array of bytes.
    fn ssid_of(value: &Value) -> String {
        let bytes: Vec<u8> = value.as_array().map(|items| items.iter().filter_map(|byte| byte.as_u64()).map(|byte| byte as u8).collect()).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[cfg(feature = "emulator")]
mod pretend {
    //! Pretend Wi-Fi for the laptop window: a few made-up networks; the
    //! password "marginalia" works.
    use super::*;

    const WORKING_PASSWORD: &str = "marginalia";

    pub struct Pretend {
        on: bool,
        joined: Option<String>,
        known: Vec<String>,
    }

    impl Default for Pretend {
        fn default() -> Self {
            Self { on: true, joined: Some("Home".into()), known: vec!["Home".into()] }
        }
    }

    impl Backend for Pretend {
        fn connection(&mut self) -> anyhow::Result<Connection> {
            Ok(match (&self.joined, self.on) {
                (_, false) => Connection::Off,
                (Some(ssid), true) => Connection::Connected { ssid: ssid.clone(), address: Some("192.168.1.23".into()) },
                (None, true) => Connection::Disconnected,
            })
        }

        fn scan(&mut self) -> anyhow::Result<Vec<Network>> {
            let network = |ssid: &str, signal_dbm, secured| Network { ssid: ssid.into(), signal_dbm, secured, saved: self.known.iter().any(|known| known == ssid) };
            Ok(strongest_first(vec![network("Home", -48, true), network("Library", -70, true), network("Café", -78, false), network("Neighbour", -88, true)]))
        }

        fn connect(&mut self, ssid: &str, password: Option<&str>) -> anyhow::Result<()> {
            let known = self.known.iter().any(|known| known == ssid);
            if known || password.is_none_or(|password| password == WORKING_PASSWORD) {
                self.joined = Some(ssid.to_owned());
                self.known.push(ssid.to_owned());
            }
            Ok(())
        }

        fn forget(&mut self, ssid: &str) -> anyhow::Result<()> {
            self.known.retain(|known| known != ssid);
            Ok(())
        }

        fn set_enabled(&mut self, on: bool) -> anyhow::Result<()> {
            self.on = on;
            Ok(())
        }

        fn restore_saved(&mut self, _saved: &[SavedNetwork]) -> anyhow::Result<()> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_bars_and_dedup() {
        let network = |ssid: &str, signal_dbm| Network { ssid: ssid.into(), signal_dbm, secured: true, saved: false };
        assert_eq!([-90, -85, -70, -60, -40].map(|dbm| network("x", dbm).bars()), [0, 1, 2, 3, 4]);
        let listed = strongest_first(vec![network("a", -80), network("", -30), network("b", -50), network("a", -60)]);
        assert_eq!(listed.iter().map(|n| (n.ssid.as_str(), n.signal_dbm)).collect::<Vec<_>>(), [("b", -50), ("a", -60)], "hidden names dropped, best of each kept");
    }
}
