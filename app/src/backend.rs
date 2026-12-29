//! Everything that is not drawing: shared state, settings, background probes, and the calls
//! into windows/relay.ps1 (VPS setup, WireGuard install, tunnel up/down).
use crate::{
    dup,
    games::{self, Road},
    league, matches, net, places, split,
    widgets::HISTORY,
};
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

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The game the VPS is for: an id from games.rs.
    pub game: String,
    /// Discord takes the same road as the game.
    pub voice: bool,
    /// Choose a game by itself when it is opened.
    pub follow: bool,
    /// City of the game servers, for the location test; empty = Amsterdam.
    pub target: String,
    /// Leave IP addresses out of the window, for screenshots.
    pub hide_ip: bool,
    /// What was typed on the VPS screen, for the next time.
    pub vps: Vps,
}

impl Default for Settings {
    fn default() -> Self {
        Self { game: "auto".into(), voice: true, follow: true, target: String::new(), hide_ip: false, vps: Vps::default() }
    }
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
    /// The kind of tunnel the chosen game needs.
    pub fn road(&self) -> &'static str {
        road(&self.game)
    }
    pub fn target(&self) -> &str {
        if self.target.is_empty() { places::TARGETS[0] } else { &self.target }
    }
    fn path() -> PathBuf {
        home().join("settings.json")
    }
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|t| Self::read(&t)).unwrap_or_default()
    }
    fn read(text: &str) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        let old = v["edition"].is_null();
        let mut s: Self = serde_json::from_value(v).ok()?;
        if old && s.game != "lol" {
            s.game = "all".into(); // up to 0.3 there were two choices: League, or everything
        }
        s.game = games::by_id(&s.game).id.into();
        Some(s)
    }
    pub fn save(&self) {
        let _ = std::fs::create_dir_all(home());
        let mut all = serde_json::to_value(self).unwrap_or_default();
        all["edition"] = 4.into();
        if let Ok(text) = serde_json::to_string_pretty(&all) {
            let _ = std::fs::write(Self::path(), text);
        }
    }
}

/// The kind of tunnel a game needs, in relay.ps1's words: "lol" = Riot's networks, "split" = by program (split.rs),
/// "all" = the whole PC.
pub fn road(game: &str) -> &'static str {
    match games::by_id(game).road {
        Road::Riot => "lol",
        Road::Program | Road::Any => "split",
        Road::Whole => "all",
    }
}

/// Who uses the VPS, for messages.
pub fn who(game: &str) -> &'static str {
    match game {
        "auto" => "every game",
        "all" => "all games and voice",
        "pc" => "the whole PC",
        id => games::by_id(id).name,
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
            let stats = dup::start(server, port, token, true).ok()?;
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
    /// Ping to the VPS, one a second.
    pub relay: VecDeque<Option<u32>>,
    /// The number on the screen: League's own ping while it tells one (league.rs), else the way to the VPS.
    pub shown: VecDeque<Option<u32>>,
    pub ping_source: league::Source,
    /// What League shows on the normal line on top of the ping to Amsterdam (an estimate).
    pub direct_rest: Option<u32>,
    /// The server the game is playing on, the ping all the way there, and the last matches.
    pub matched: Option<games::Match>,
    pub whole_way: Option<u32>,
    pub matches: Vec<matches::Row>,
    /// Options page: Windows' own settings, see tune.rs.
    pub windows: crate::tune::Windows,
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

fn powershell(script: PathBuf, flags: u32, args: &[&str]) -> Command {
    let mut c = Command::new("powershell");
    c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(script).args(args).creation_flags(flags);
    // Started from PowerShell 7, its module folders would be picked up by Windows PowerShell and break it.
    c.env_remove("PSModulePath");
    c
}

/// Runs relay.ps1 with no window. `stdin` (if any) is how a key is handed over without appearing
/// on a command line.
fn run_script(args: &[&str], stdin: Option<&str>) -> Result<String, String> {
    run_file(relay_script(), args, stdin)
}

fn relay_script() -> PathBuf {
    crate::bundle::dir().join("relay.ps1")
}

pub fn run_file(script: PathBuf, args: &[&str], stdin: Option<&str>) -> Result<String, String> {
    let mut child = powershell(script, CREATE_NO_WINDOW, args)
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
    // League's own ping, as its log tells it: one for the VPS, one for the normal line
    let mut by_vps: Option<league::Tracker> = None;
    let mut normal = league::Tracker::new(league::logs(), &home(), "normal", Some(league::NORMAL));
    let match_file = home().join("matches.jsonl");
    let mut recorder = matches::Recorder::new(match_file.clone());
    state.lock().unwrap().matches = matches::load(&match_file);
    loop {
        let started = Instant::now();
        let relay_ip = state.lock().unwrap().pinned.as_ref().map(|r| r.server);
        let direct = net::ping(direct_ip, 1200);
        // The path the game packets take. A plain ping may travel over another link, so it is not used.
        let relay = relay_ip.and_then(|ip| dup::path_ping(ip.into()));
        let bytes = net::adapter_bytes(TUNNEL);
        let on = bytes.is_some();
        let game = state.lock().unwrap().settings.game.clone();
        let by_league = on && games::covers(&game, "lol") && (game == "lol" || games::is_open("lol"));
        if let Some(ip) = relay_ip.map(|ip| ip.to_string()).filter(|ip| by_vps.as_ref().is_none_or(|l| l.relay != *ip)) {
            by_vps = Some(league::Tracker::new(league::logs(), &home(), &ip, None));
        }
        let whole = by_vps.as_mut().and_then(|l| {
            let ms = l.tick(relay.flatten().filter(|_| by_league));
            (by_league && l.source == league::Source::Live).then_some(ms)
        });
        normal.tick(direct.filter(|_| !on));
        let (matched, far) = (games::find_match(), games::whole_way());
        let now = if games::is_open("lol") {
            let ping = if by_league { whole.unwrap_or(relay.flatten()) } else { direct.and_then(|d| normal.whole(Some(d))) };
            Some(matches::Second { game: games::by_id("lol").name.into(), server: None, ping, relay: by_league, whole: !by_league || whole.is_some() })
        } else {
            matched.map(|m| matches::Second { game: m.game.name.into(), server: m.city.map(Into::into), ping: relay.flatten().map(|n| far.unwrap_or(n).max(n)), relay: true, whole: far.is_some() })
        };
        let written = recorder.tick(now);
        {
            let mut s = state.lock().unwrap();
            (s.matched, s.whole_way) = (matched, far);
            if written {
                s.matches = matches::load(&match_file);
            }
            s.direct_rest = by_league.then(|| normal.whole(Some(0))).flatten();
            let source = if whole.is_some() { league::Source::Live } else { league::Source::Unknown };
            if s.ping_source != source {
                s.shown.clear(); // never two kinds of numbers in one graph
            }
            s.ping_source = source;
            // With the whole PC in the tunnel this ping would go through the VPS too, so it says nothing.
            if !(s.connected && s.settings.road() == "all") {
                push(&mut s.direct, direct);
            }
            if let Some(r) = relay {
                push(&mut s.relay, r);
                push(&mut s.shown, whole.unwrap_or(r));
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
                        s.shown.clear();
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
    let (relay, game) = {
        let s = state.lock().unwrap();
        let Some(r) = s.pinned.clone() else { return "Set up your VPS first.".into() };
        (r, s.settings.game.clone())
    };
    let kind = road(&game);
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
    split::close();
    if kind == "split" {
        if let Err(e) = split_keys().and_then(split_aim) {
            return format!("Not connected (K): {e}");
        }
    }
    let before = dup::heard(server).unwrap_or(0);
    let _ = std::fs::remove_file(home().join("last-error.log"));
    let _ = std::fs::remove_file(home().join("give-up"));
    let up = ["up", "-Scope", kind];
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
        return format!("Connected: {} now through your VPS", who(&game));
    }
    if kind == "split" && last_error().is_none() {
        // the script only sees the tunnel inside this PC, so it has to be told
        let _ = std::fs::write(home().join("give-up"), "");
    }
    // give the script time to take the tunnel down again and write down why
    wait(15, &|| last_error().is_some());
    format!("Not connected (E): {}", last_error().unwrap_or_else(|| "the tunnel does not work. Press Disconnect.".into()))
}

/// Another game. While connected the script that watches the tunnel changes it over when the new one needs another
/// kind of tunnel, so Windows does not ask again; the old one comes back when the new one does not start.
pub fn change(state: &State, game: &'static str) {
    let old = {
        let mut s = state.lock().unwrap();
        let old = games::by_id(&s.settings.game).id;
        if s.busy.is_some() || old == game {
            return;
        }
        if !s.connected || road(old) == road(game) {
            s.settings.game = game.into();
            s.settings.save();
            games::choose(game, s.settings.voice);
            s.message.clear();
            return;
        }
        s.busy = Some("SWITCHING");
        s.message = format!("Changing to {}...", who(game));
        old
    };
    let state = state.clone();
    thread::spawn(move || {
        let end = |g: &'static str, why: String| {
            let mut s = state.lock().unwrap();
            s.settings.game = g.into();
            s.settings.save();
            games::choose(g, s.settings.voice);
            s.busy = None;
            s.message = why;
        };
        let wait = |secs: u64, ok: &dyn Fn() -> bool| {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(secs) {
                if ok() {
                    return true;
                }
                thread::sleep(Duration::from_millis(50));
            }
            false
        };
        // the keys are fetched before anything changes, so that the two tunnels follow each other at once
        let keys = |g: &str| if road(g) == "split" { split_keys().map(Some) } else { Ok(None) };
        let (next, back) = match (keys(game), keys(old)) {
            (Ok(n), Ok(b)) => (n, b),
            (Err(e), _) | (_, Err(e)) => return end(old, format!("Not changed: {e}")),
        };
        let aim = |k: Option<split::Keys>| match k {
            Some(k) => split_aim(k).is_ok(),
            None => {
                split::close();
                true
            }
        };
        let (ask, answer) = (home().join("switch"), home().join("switched"));
        let _ = std::fs::remove_file(&answer);
        let written = std::fs::write(ask.with_extension("new"), road(game)).and_then(|_| std::fs::rename(ask.with_extension("new"), &ask));
        // the script looks every second; when it does not, the request must not wait there for later
        if written.is_err() || (!wait(10, &|| !ask.exists()) && std::fs::remove_file(&ask).is_ok()) {
            return end(old, "Not changed: press Disconnect, then connect again.".into());
        }
        let server = Relay::load().map(|r| IpAddr::V4(r.server));
        let heard = || server.and_then(dup::heard).unwrap_or(0);
        {
            let mut s = state.lock().unwrap();
            s.settings.game = game.into();
            games::choose(game, s.settings.voice);
            s.message = "Switching. Your game waits a few seconds...".into();
        }
        let ready = aim(next);
        let before = heard();
        wait(120, &|| answer.exists() || last_error().is_some());
        thread::sleep(Duration::from_millis(100)); // the answer is written in one go, but not in no time
        let used = std::fs::read_to_string(&answer).unwrap_or_default().trim().to_string();
        let _ = std::fs::remove_file(&answer);
        if used == road(game) {
            // the tunnel "split" ends in this app, so only the VPS itself can tell that it works
            if ready && (used != "split" || wait(20, &|| heard() > before)) {
                end(game, format!("Connected: {} now through your VPS", who(game)))
            } else {
                end(game, "Your VPS gives no answer. Press Disconnect before you play.".into())
            }
        } else if used == road(old) {
            aim(back);
            end(old, "Not changed: the tunnel did not start.".into());
        } else {
            split::close();
            end(old, last_error().unwrap_or_else(|| "The change did not finish. Press Disconnect, then Connect.".into()));
        }
    });
}

/// The keys for split.rs, from the script. Works without internet.
fn split_keys() -> Result<split::Keys, String> {
    read_keys(&run_script(&["keys"], None)?).ok_or_else(|| "The saved keys are damaged.".into())
}

fn read_keys(text: &str) -> Option<split::Keys> {
    let v: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    let key = |name: &str| {
        let hex = v[name].as_str().filter(|h| h.len() == 64 && h.is_ascii())?;
        let bytes: Vec<u8> = (0..32).filter_map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()).collect();
        bytes.try_into().ok()
    };
    Some(split::Keys { app: key("App")?, pc: key("Pc")?, mine: key("Mine")?, relay: key("Relay")? })
}

/// Send games to the VPS from now on.
fn split_aim(keys: split::Keys) -> Result<(), String> {
    let r = Relay::load().ok_or("Set up your VPS first.")?;
    split::aim(r.local_port, r.server, keys, Box::new(split_keys))
}

/// The app was started again, maybe while connected: be there when WireGuard speaks.
pub fn split_wait() {
    if let Some(r) = Relay::load() {
        split::start_quietly(r.local_port, r.server, Box::new(split_keys));
    }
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
    if gone {
        split::close();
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
    s.shown.clear();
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
        let status = powershell(relay_script(), CREATE_NEW_CONSOLE, &args).status().map_err(|e| format!("cannot start PowerShell: {e}"))?;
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
            s.setup_msg = "Done. Paste it in the console of your VPS, copy the RELAYKEY1: line it prints, then press Paste key.".into();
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
        state.lock().unwrap().setup_msg = "That is not a relay key. Copy the whole line that starts with RELAYKEY1: and press Paste key again.".into();
        return;
    }
    if begin(&state, "SAVING", "Saving your key...") {
        let st = state.clone();
        finish(state, move || run_script(&["import"], Some(&key)).and_then(|_| adopt_key(&st)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_choice_of_older_versions() {
        let game = |text: &str| Settings::read(text).unwrap().game;
        assert_eq!((game(r#"{"game":"lol"}"#), game(r#"{"game":"all"}"#), game(r#"{"game":""}"#)), ("lol".into(), "all".into(), "all".into()));
        assert_eq!((game(r#"{"game":"pc","edition":4}"#), game(r#"{"game":"cs2","edition":4}"#)), ("pc".into(), "cs2".into()));
        let s = Settings::read(r#"{"game":"lol","vps":{"ip":"203.0.113.5","user":"ubuntu","key_file":""}}"#).unwrap();
        assert!(s.voice && s.follow && s.vps.user == "ubuntu");
        assert!(Settings::read("nonsense").is_none());
    }

    #[test]
    fn every_game_has_a_road() {
        assert_eq!(["lol", "val", "fc", "auto", "all", "pc"].map(road), ["lol", "lol", "split", "split", "split", "all"]);
        let script = include_str!("../../windows/relay.ps1");
        assert!(script.contains("[ValidateSet('lol', 'split', 'all')]") && script.contains(&format!("$SplitPort   = {}", split::PORT)));
    }

    #[test]
    fn reads_the_keys_of_the_script() {
        let hex = |n: u8| format!("{n:02X}").repeat(32);
        let text = format!(r#"{{"App":"{}","Pc":"{}","Mine":"{}","Relay":"{}"}}"#, hex(1), hex(2), hex(3), hex(255));
        let k = read_keys(&text).unwrap();
        assert_eq!((k.app, k.pc, k.mine, k.relay), ([1; 32], [2; 32], [3; 32], [255; 32]));
        assert!(read_keys(&text.replace(&hex(3), "03")).is_none() && read_keys("").is_none());
    }
}
