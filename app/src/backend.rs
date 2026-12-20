//! Everything that is not drawing: shared state, settings, background probes, and the calls
//! into windows/relay.ps1 (VPS setup, WireGuard install, tunnel up/down).
use crate::{dup, net, places, widgets::HISTORY};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    io::Write,
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const TUNNEL: &str = "lolroute-open";
/// "Normal route" reference: a host in Amsterdam, the city of the EUW game servers
/// (Riot's own servers do not answer ping).
const DIRECT_HOST: &str = "ams-nl-ping.vultr.com";
const DIRECT_FALLBACK: Ipv4Addr = Ipv4Addr::new(108, 61, 198, 102);
/// Seconds without any answer from the relay before the game goes back to its normal route.
const GIVE_UP: u32 = 20;

const CREATE_NEW_CONSOLE: u32 = 0x10;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// "lol" = only League's servers go through the relay; anything else = everything does, which
    /// works for every game.
    pub game: String,
    /// City of the game servers, for the location test; empty = Amsterdam.
    pub target: String,
    /// Leave IP addresses out of the window, for screenshots.
    pub hide_ip: bool,
    /// What was typed on the VPS screen, for the next time.
    pub vps: Vps,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Vps {
    pub ip: String,
    pub user: String,
    /// SSH key file; empty = log in with a password (or the keys SSH finds by itself).
    pub key_file: String,
}

impl Default for Vps {
    fn default() -> Self {
        Self { ip: String::new(), user: "root".into(), key_file: String::new() }
    }
}

impl Settings {
    pub fn all_traffic(&self) -> bool {
        self.game != "lol"
    }
    pub fn target(&self) -> &str {
        if self.target.is_empty() { places::TARGETS[0] } else { &self.target }
    }
    fn path() -> PathBuf {
        home().join("settings.json")
    }
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        let _ = std::fs::create_dir_all(home());
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(Self::path(), text);
        }
    }
}

/// The VPS in use, as relay.ps1 wrote it to relay.json. The private key is kept apart, encrypted.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Relay {
    pub server: Ipv4Addr,
    pub port: u16,
    pub local_port: u16,
    token: String,
}

impl Relay {
    fn file() -> PathBuf {
        home().join("relay.json")
    }
    pub fn load() -> Option<Self> {
        serde_json::from_str(&std::fs::read_to_string(Self::file()).ok()?).ok()
    }
    /// Start the packet copier, which is what WireGuard on this PC talks to.
    pub fn start_duplicator(&self) -> Option<Arc<dup::Stats>> {
        let token = u64::from_str_radix(&self.token, 16).ok().filter(|_| self.token.len() == 16)?.to_be_bytes();
        let server = SocketAddr::new(self.server.into(), self.port);
        // Windows or another program may hold our port: take another one and save it, because the
        // script points WireGuard at the saved port.
        let any = UdpSocket::bind(("127.0.0.1", 0)).and_then(|s| s.local_addr()).map(|a| a.port()).unwrap_or(0);
        [self.local_port, 41898, 31898, 21898, any].into_iter().find_map(|port| {
            let stats = dup::start(server, port, token).ok()?;
            if port != self.local_port {
                let mut cfg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(Self::file()).ok()?).ok()?;
                cfg["LocalPort"] = port.into();
                std::fs::write(Self::file(), cfg.to_string()).ok()?;
            }
            Some(stats)
        })
    }
}

#[derive(Clone, Default)]
pub struct Shared {
    pub settings: Settings,
    /// None until a VPS is set up.
    pub pinned: Option<Relay>,
    pub direct: VecDeque<Option<u32>>,
    pub relay: VecDeque<Option<u32>>,
    pub connected: bool,
    pub base_bytes: u64,
    pub bytes: u64,
    pub since: Option<Instant>,
    pub busy: Option<&'static str>,
    pub message: String,
    pub setup_msg: String,
    /// Result of the location test, best first; None = not run yet.
    pub places: Option<Vec<places::Place>>,
    pub places_at: Option<Instant>,
}

pub type State = Arc<Mutex<Shared>>;

/// Connected and already checked: not while a new tunnel is still being tried.
pub fn is_live(s: &Shared) -> bool {
    s.connected && s.busy != Some("CONNECTING")
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join(".lolroute-open")
}

/// Middle value of the recent pings; None when fewer than 3 were answered.
pub fn typical(hist: &VecDeque<Option<u32>>) -> Option<u32> {
    let mut ok: Vec<u32> = hist.iter().rev().take(15).flatten().copied().collect();
    ok.sort_unstable();
    (ok.len() >= 3).then(|| ok[ok.len() / 2])
}

fn powershell(flags: u32, args: &[&str]) -> Command {
    let mut c = Command::new("powershell");
    c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(crate::bundle::dir().join("relay.ps1")).args(args).creation_flags(flags);
    // Started from PowerShell 7, its module folders would be picked up by Windows PowerShell and break it.
    c.env_remove("PSModulePath");
    c
}

/// Runs relay.ps1 with no window. `stdin` (if any) is how a key is handed over without appearing
/// on a command line.
fn run_script(args: &[&str], stdin: Option<&str>) -> Result<String, String> {
    let mut child = powershell(CREATE_NO_WINDOW, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start PowerShell: {e}"))?;
    if let (Some(mut pipe), Some(text)) = (child.stdin.take(), stdin) {
        let _ = writeln!(pipe, "{text}");
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().find(|l| !l.trim().is_empty()).unwrap_or("script failed").trim().to_string())
    }
}

fn push(hist: &mut VecDeque<Option<u32>>, v: Option<u32>) {
    hist.push_back(v);
    while hist.len() > HISTORY {
        hist.pop_front();
    }
}

/// Why the script stopped, in its own words.
fn last_error() -> Option<String> {
    let text = std::fs::read_to_string(home().join("last-error.log")).ok()?;
    Some(text.split_once(" : ")?.1.trim().to_string())
}

/// Background loop: time both routes once a second and watch the tunnel adapter.
pub fn monitor(state: State) {
    let direct_ip = (DIRECT_HOST, 0)
        .to_socket_addrs()
        .ok()
        .and_then(|mut addrs| {
            addrs.find_map(|a| match a.ip() {
                IpAddr::V4(v4) => Some(v4),
                _ => None,
            })
        })
        .unwrap_or(DIRECT_FALLBACK);
    let mut lost = 0;
    loop {
        let started = Instant::now();
        let relay_ip = state.lock().unwrap().pinned.as_ref().map(|r| r.server);
        let direct = net::ping(direct_ip, 1200);
        // The path the game packets take. A plain ping may travel over another link, so it is not used.
        let relay = relay_ip.and_then(|ip| dup::path_ping(ip.into()));
        let bytes = net::adapter_bytes(TUNNEL);
        {
            let mut s = state.lock().unwrap();
            // In all-traffic mode this ping would go through the relay too, so it says nothing.
            if !(s.connected && s.settings.all_traffic()) {
                push(&mut s.direct, direct);
            }
            if let Some(r) = relay {
                push(&mut s.relay, r);
            }
            lost = if s.connected && relay == Some(None) { lost + 1 } else { 0 };
            if lost == GIVE_UP {
                // The script that watches the tunnel sees this file and switches the tunnel off.
                let _ = std::fs::write(home().join("give-up"), "");
            }
            if s.connected && bytes.is_none() && s.busy.is_none() {
                if let Some(why) = last_error() {
                    s.message = why;
                }
            }
            match bytes {
                Some(b) => {
                    if !s.connected {
                        s.connected = true;
                        s.since = Some(Instant::now());
                        s.base_bytes = b;
                        // the graph starts when the connection does
                        s.direct.clear();
                        s.relay.clear();
                    }
                    s.bytes = b.saturating_sub(s.base_bytes);
                }
                None => {
                    s.connected = false;
                    s.since = None;
                    s.bytes = 0;
                }
            }
        }
        thread::sleep(Duration::from_secs(1).saturating_sub(started.elapsed()));
    }
}

// ---------------------------------------------------------------- connect / disconnect

/// Bring the tunnel up or down (Windows asks for admin).
pub fn toggle(state: State) {
    let connected = {
        let mut s = state.lock().unwrap();
        if s.busy.is_some() || s.pinned.is_none() {
            return;
        }
        s.busy = Some(if s.connected { "DISCONNECTING" } else { "CONNECTING" });
        s.message = "Approve the Windows admin prompt...".into();
        s.connected
    };
    thread::spawn(move || {
        if connected {
            let gone = disconnect_blocking(&state);
            state.lock().unwrap().message =
                if gone { "Disconnected: back on your normal route" } else { "Still connected. Was the admin prompt declined?" }.into();
        } else {
            let message = connect_checked(&state);
            let mut s = state.lock().unwrap();
            s.busy = None;
            s.message = message;
        }
    });
}

/// A tunnel that does not work would cut the game off, so the relay has to answer before we
/// connect, and the script removes the tunnel again if nothing comes through it.
fn connect_checked(state: &State) -> String {
    let (relay, all) = {
        let s = state.lock().unwrap();
        let Some(r) = s.pinned.clone() else { return "Set up your VPS first.".into() };
        (r, s.settings.all_traffic())
    };
    let server = IpAddr::V4(relay.server);
    let say = |text: &str| state.lock().unwrap().message = text.into();
    let wait = |secs: u64, ok: &dyn Fn() -> bool| {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) {
            if ok() {
                return true;
            }
            thread::sleep(Duration::from_millis(200));
        }
        false
    };
    say("Checking your VPS...");
    if !wait(15, &|| matches!(dup::path_ping(server), Some(Some(_)))) {
        return if dup::heard(server).is_none() {
            "Not connected (A): the app could not open a port. Restart the PC and try again.".into()
        } else {
            format!("Not connected (B): no answer from your VPS. Allow UDP port {} in your VPS provider's firewall.", relay.port)
        };
    }
    let before = dup::heard(server).unwrap_or(0);
    let _ = std::fs::remove_file(home().join("last-error.log"));
    let _ = std::fs::remove_file(home().join("give-up"));
    let up = ["up", "-Scope", if all { "all" } else { "lol" }];
    say("Approve the Windows admin prompt...");
    if run_script(&up, None).is_err() {
        say("Windows needs your OK. Press Yes this time...");
        if let Err(e) = run_script(&up, None) {
            return format!("Not connected (C): {e}");
        }
    }
    if !wait(60, &|| net::adapter_bytes(TUNNEL).is_some() || last_error().is_some()) {
        return "Not connected (D): WireGuard did not start. Was the admin prompt declined?".into();
    }
    say("Checking that your game can get through...");
    if wait(75, &|| dup::heard(server).unwrap_or(0) > before || last_error().is_some()) && last_error().is_none() {
        return if all { "Connected: all traffic now goes through your VPS" } else { "Connected: League now goes through your VPS" }.into();
    }
    // give the script time to take the tunnel down again and write down why
    wait(15, &|| last_error().is_some());
    format!("Not connected (E): {}", last_error().unwrap_or_else(|| "the tunnel does not work. Press DISCONNECT.".into()))
}

/// Bring the tunnel down and wait until it is gone.
/// False when it is still up, e.g. the admin prompt was declined.
pub fn disconnect_blocking(state: &State) -> bool {
    state.lock().unwrap().busy = Some("DISCONNECTING");
    let mut gone = false;
    if run_script(&["down"], None).is_ok() {
        for _ in 0..60 {
            thread::sleep(Duration::from_secs(1));
            if net::adapter_bytes(TUNNEL).is_none() {
                gone = true;
                break;
            }
        }
    }
    let mut s = state.lock().unwrap();
    s.busy = None;
    if gone {
        s.connected = false;
    }
    gone
}

// ---------------------------------------------------------------- setup

/// Is WireGuard, the only other program needed, on this PC?
pub fn has_wireguard() -> bool {
    PathBuf::from(std::env::var("ProgramFiles").unwrap_or_default()).join("WireGuard\\wireguard.exe").exists()
}

/// Mark a setup job as started; false when something else is going on.
fn begin(state: &State, busy: &'static str, msg: &str) -> bool {
    let mut s = state.lock().unwrap();
    if s.busy.is_some() {
        return false;
    }
    if s.connected {
        s.setup_msg = "Disconnect first.".into();
        return false;
    }
    s.busy = Some(busy);
    s.setup_msg = msg.into();
    true
}

/// Run a setup job and show how it ended. `Ok` holds the message.
fn finish(state: State, job: impl FnOnce() -> Result<String, String> + Send + 'static) {
    thread::spawn(move || {
        let result = job();
        let mut s = state.lock().unwrap();
        s.busy = None;
        s.setup_msg = result.unwrap_or_else(|e| e);
    });
}

/// Time data centres of several providers, to find the best place for a VPS.
pub fn test_places(state: State) {
    if !begin(&state, "TESTING", "") {
        return;
    }
    thread::spawn(move || {
        let list = places::test();
        let mut s = state.lock().unwrap();
        s.busy = None;
        s.places = Some(list);
        s.places_at = Some(Instant::now());
    });
}

/// One-click install of WireGuard.
pub fn install_wireguard(state: State) {
    if begin(&state, "INSTALLING", "Downloading and installing. This takes about a minute. Press Yes when Windows asks...") {
        finish(state, || run_script(&["install"], None).map(|_| "Done. WireGuard is installed.".into()));
    }
}

/// Use the key that was just saved. With another VPS already in use, its packet copier is still
/// running, so start the app fresh.
fn adopt_key(state: &State) -> Result<String, String> {
    if state.lock().unwrap().pinned.is_some() {
        crate::tray::restart();
    }
    let relay = Relay::load().ok_or("The key could not be saved.")?;
    let mut s = state.lock().unwrap();
    s.relay.clear();
    s.pinned = Some(relay); // the window starts the packet copier for it
    s.message = "Your VPS is ready".into();
    Ok("Done. Your VPS is ready.".into())
}

/// Set the VPS up over SSH. This opens a window, where SSH itself asks for the password if it needs
/// one; this app never sees it.
pub fn setup_vps(state: State) {
    let vps = {
        let mut s = state.lock().unwrap();
        s.settings.vps.ip = s.settings.vps.ip.trim().to_string();
        if s.settings.vps.ip.parse::<Ipv4Addr>().is_err() {
            s.setup_msg = "Type the IP address of your VPS first. It looks like 203.0.113.5".into();
            return;
        }
        if s.settings.vps.user.trim().is_empty() {
            s.settings.vps.user = "root".into();
        }
        s.settings.save();
        s.settings.vps.clone()
    };
    if !begin(&state, "SETTING UP", "Look at the window that just opened. Setting up takes 1 to 2 minutes.") {
        return;
    }
    let st = state.clone();
    finish(state, move || {
        let _ = std::fs::remove_file(home().join("last-error.log"));
        let mut args = vec!["vps", "-Server", &vps.ip, "-User", &vps.user];
        if !vps.key_file.is_empty() {
            args.extend(["-KeyPath", vps.key_file.as_str()]);
        }
        let status = powershell(CREATE_NEW_CONSOLE, &args).status().map_err(|e| format!("cannot start PowerShell: {e}"))?;
        if !status.success() {
            return Err(last_error().unwrap_or_else(|| "Setup was stopped before it finished.".into()));
        }
        adopt_key(&st)
    });
}

/// The same setup as one command to paste in the VPS's own console (it is put on the clipboard).
pub fn setup_command(state: &State) -> Option<String> {
    let result = run_script(&["command"], None);
    let mut s = state.lock().unwrap();
    match result {
        Ok(c) => {
            s.setup_msg = "Done. Paste it in the console of your VPS, copy the RELAYKEY1: line it prints, then press PASTE KEY.".into();
            Some(c.trim().to_string())
        }
        Err(e) => {
            s.setup_msg = e;
            None
        }
    }
}

/// Save the key the user copied. It holds a private key, so it only travels over the script's
/// standard input and is stored encrypted.
pub fn import_key(state: State, clipboard: Option<String>) {
    // a terminal may have wrapped the key over several lines
    let key: String = clipboard.unwrap_or_default().split_whitespace().collect();
    if !key.starts_with("RELAYKEY1:") {
        state.lock().unwrap().setup_msg = "That is not a relay key. Copy the whole line that starts with RELAYKEY1: and press PASTE KEY again.".into();
        return;
    }
    if begin(&state, "SAVING", "Saving your key...") {
        let st = state.clone();
        finish(state, move || run_script(&["import"], Some(&key)).and_then(|_| adopt_key(&st)));
    }
}
