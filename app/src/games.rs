//! The games, and which packets belong to them.
//!
//! League and Valorant run on Riot's own networks, so their tunnel takes those addresses and nothing else. Other
//! games rent servers all over the place. For them the tunnel takes everything, and Windows' own list of open
//! ports (the one netstat shows) says which program a packet comes from: the game's go to the server, the rest
//! leaves by the normal line (split.rs). No game is opened, read or changed for this.
use crate::widgets;
use std::{
    collections::{HashMap, HashSet},
    net::{Ipv4Addr, SocketAddrV4},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    NetworkManagement::IpHelper::*,
    Networking::WinSock::{AF_INET, AF_INET6},
    System::{Diagnostics::ToolHelp::*, Threading::*},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Road {
    /// Fixed networks, taken by WireGuard itself.
    Riot,
    /// By program.
    Program,
    /// Everything that is not a web page or a download, whatever the program.
    Any,
    /// Simply everything on this PC, web pages and downloads included.
    Whole,
}

pub struct Game {
    pub id: &'static str,
    pub name: &'static str,
    /// Two or three letters for the list.
    pub short: &'static str,
    pub color: u32,
    pub road: Road,
    /// Which pattern it has: its own, or that of its kind (make_patterns.py).
    pub scene: &'static str,
    /// Program names; a * at one end stands for anything.
    pub programs: &'static [&'static str],
}

const fn game(id: &'static str, name: &'static str, short: &'static str, color: u32, road: Road, programs: &'static [&'static str]) -> Game {
    Game { id, name, short, color, road, scene: id, programs }
}

/// Riot's games.
const fn riot(id: &'static str, name: &'static str, short: &'static str, scene: &'static str, color: u32, programs: &'static [&'static str]) -> Game {
    Game { id, name, short, color, road: Road::Riot, scene, programs }
}

const fn more(id: &'static str, name: &'static str, short: &'static str, scene: &'static str, color: u32, programs: &'static [&'static str]) -> Game {
    Game { id, name, short, color, road: Road::Program, scene, programs }
}

/// So many come first in the list; the others are found by search or further down.
pub const MAIN: usize = 14;

pub static GAMES: &[Game] = &[
    riot("lol", "League of Legends", "LoL", "moba", 0xe6c178, &["League of Legends.exe"]),
    riot("val", "Valorant", "VAL", "shoot", 0xff6170, &["VALORANT-Win64-Shipping.exe"]),
    more("fc", "EA SPORTS FC 27", "FC", "sport", 0x7fd8ff, &["FC27*", "FC26*", "FC25*", "FC24*"]),
    game("cs2", "Counter-Strike 2", "CS2", 0xeea43e, Road::Program, &["cs2.exe"]),
    game("fn", "Fortnite", "FN", 0x569cff, Road::Program, &["FortniteClient-Win64-Shipping*"]),
    game("cod", "Call of Duty", "COD", 0x9cc760, Road::Program, &["cod.exe", "*-cod.exe"]),
    game("rl", "Rocket League", "RL", 0x42aaff, Road::Program, &["RocketLeague.exe"]),
    game("apex", "Apex Legends", "APX", 0xf05246, Road::Program, &["r5apex*"]),
    game("ow", "Overwatch 2", "OW", 0xfa9e34, Road::Program, &["Overwatch.exe"]),
    game("r6", "Rainbow Six Siege", "R6", 0x78beff, Road::Program, &["RainbowSix*"]),
    game("fivem", "GTA Online and FiveM", "GTA", 0xf45a3c, Road::Program, &["FiveM*", "GTA5*"]),
    game("auto", "Automatic", "", 0xbbf64a, Road::Program, &[]),
    game("all", "Any other game", "ANY", 0x96aabe, Road::Any, &[]),
    Game { id: "pc", name: "Whole PC", short: "PC", color: 0x96aabe, road: Road::Whole, scene: "all", programs: &[] },
    // More well-known games, with the program names from Discord's public list of games. Guild Wars 2, Black Desert and
    // Minecraft's Java version are missing: they play over TCP, which only "Whole PC" sends to the server.
    more("7daystodie", "7 Days to Die", "7DD", "shoot", 0xf0a050, &["7daystodie*"]),
    more("ageofempiresii", "Age of Empires II", "AO2", "moba", 0xb79cff, &["aoe2de_s.exe"]),
    more("ageofempiresiv", "Age of Empires IV", "AO4", "moba", 0xb79cff, &["reliccardinal.exe"]),
    more("amongus", "Among Us", "AU", "party", 0xff93c4, &["among us.exe"]),
    more("arma3", "Arma 3", "A3", "shoot", 0xf0a050, &["arma3.exe", "arma3_x64.exe"]),
    more("armareforger", "Arma Reforger", "REF", "shoot", 0xf0a050, &["armareforger_be.exe", "armareforgersteam.exe", "armareforgersteam_experimental.exe"]),
    more("baldursgateiii", "Baldur's Gate III", "BG3", "quest", 0x79d6a8, &["bg3.exe", "bg3_dx11.exe"]),
    more("beamngdrive", "BeamNG.drive", "BNG", "drive", 0x7fc8ff, &["beamng.drive*"]),
    more("bloonstd6", "Bloons TD 6", "BTD", "moba", 0xb79cff, &["bloonstd6.exe"]),
    more("civilizationvi", "Civilization VI", "CV6", "moba", 0xb79cff, &["civilizationvi*"]),
    more("crusaderkingsiii", "Crusader Kings III", "CK3", "moba", 0xb79cff, &["ck3.exe"]),
    more("darktide", "Darktide", "DT", "shoot", 0xf0a050, &["darktide.exe"]),
    more("dayz", "DayZ", "DZ", "shoot", 0xf0a050, &["dayz.exe", "dayz_x64.exe"]),
    more("deadbydaylight", "Dead by Daylight", "DBD", "shoot", 0xf0a050, &["deadbydaylight*"]),
    more("destiny2", "Destiny 2", "DE2", "shoot", 0xf0a050, &["destiny2.exe"]),
    more("diabloiv", "Diablo IV", "D4", "quest", 0x79d6a8, &["diablo iv.exe"]),
    more("dota2", "Dota 2", "D2", "moba", 0xb79cff, &["dota2.exe"]),
    more("duneawakening", "Dune: Awakening", "DUN", "quest", 0x79d6a8, &["dunesandbox*"]),
    more("efootball", "eFootball", "EF", "sport", 0xf4db62, &["efootball.exe"]),
    more("eldenring", "Elden Ring", "ELD", "quest", 0x79d6a8, &["eldenring.exe"]),
    more("eldenringnightreign", "Elden Ring Nightreign", "ERN", "quest", 0x79d6a8, &["nightreign.exe"]),
    more("enshrouded", "Enshrouded", "ENS", "quest", 0x79d6a8, &["enshrouded.exe"]),
    more("eurotrucksimulator2", "Euro Truck Simulator 2", "ETS", "drive", 0x7fc8ff, &["eurotrucks2.exe"]),
    more("europauniversalisiv", "Europa Universalis IV", "EU4", "moba", 0xb79cff, &["eu4.exe"]),
    more("fallout76", "Fallout 76", "F76", "shoot", 0xf0a050, &["fallout76.exe"]),
    more("farmingsimulator25", "Farming Simulator 25", "F25", "drive", 0x7fc8ff, &["farmingsimulator2025game.exe"]),
    more("ghostoftsushima", "Ghost of Tsushima", "GOT", "quest", 0x79d6a8, &["ghostoftsushima.exe"]),
    more("grounded", "Grounded", "GRD", "quest", 0x79d6a8, &["maine-win64-shipping.exe"]),
    more("heartsofironiv", "Hearts of Iron IV", "HOI", "moba", 0xb79cff, &["hoi4.exe"]),
    more("ittakestwo", "It Takes Two", "ITT", "party", 0xff93c4, &["ittakestwo.exe"]),
    more("left4dead2", "Left 4 Dead 2", "L4D", "shoot", 0xf0a050, &["left4dead2.exe"]),
    more("marvelrivals", "Marvel Rivals", "MR", "shoot", 0xf0a050, &["marvel-win64*", "marvel.exe"]),
    more("minecraftbedrock", "Minecraft (Bedrock)", "MC", "quest", 0x79d6a8, &["minecraft.windows.exe"]),
    more("monsterhunterrise", "Monster Hunter Rise", "MHR", "quest", 0x79d6a8, &["monsterhunterrise.exe"]),
    more("monsterhunterwilds", "Monster Hunter Wilds", "MHW", "quest", 0x79d6a8, &["monsterhunterwilds.exe"]),
    more("monsterhunterworld", "Monster Hunter: World", "MHW", "quest", 0x79d6a8, &["monsterhunterworld.exe"]),
    more("mountbladeiibannerlord", "Mount & Blade II: Bannerlord", "MB2", "quest", 0x79d6a8, &["bannerlord.exe"]),
    more("narakabladepoint", "Naraka: Bladepoint", "NRK", "sport", 0xf4db62, &["narakabladepoint.exe"]),
    more("nomanssky", "No Man's Sky", "NMS", "quest", 0x79d6a8, &["nms.exe"]),
    more("payday2", "Payday 2", "PD2", "shoot", 0xf0a050, &["payday2_win32_release.exe"]),
    more("projectzomboid", "Project Zomboid", "PZ", "shoot", 0xf0a050, &["projectzomboid32.exe", "projectzomboid64.exe"]),
    more("pubg", "PUBG", "PUB", "shoot", 0xf0a050, &["tslgame*"]),
    more("repo", "R.E.P.O.", "RPO", "party", 0xff93c4, &["repo.exe"]),
    more("readyornot", "Ready or Not", "RON", "shoot", 0xf0a050, &["readyornot-win64-shipping.exe"]),
    more("reddeadredemption2", "Red Dead Redemption 2", "RDR", "quest", 0x79d6a8, &["rdr2.exe"]),
    more("roblox", "Roblox", "RBX", "party", 0xff93c4, &["roblox.exe", "robloxplayerbeta.exe"]),
    more("rust", "Rust", "RST", "shoot", 0xf0a050, &["rustclient.exe"]),
    more("schedulei", "Schedule I", "S1", "party", 0xff93c4, &["schedule i*"]),
    more("spacemarineii", "Space Marine II", "SM2", "shoot", 0xf0a050, &["warhammer 40000 space marine 2*"]),
    more("splitfiction", "Split Fiction", "SPL", "party", 0xff93c4, &["splitfiction.exe"]),
    more("streetfighter6", "Street Fighter 6", "SF6", "sport", 0xf4db62, &["streetfighter6.exe"]),
    more("teamfortress2", "Team Fortress 2", "TF2", "shoot", 0xf0a050, &["hl2.exe", "hl2tf.exe", "tf_win64.exe"]),
    more("tekken8", "Tekken 8", "TK8", "sport", 0xf4db62, &["polaris-win64-shipping.exe"]),
    more("unturned", "Unturned", "UNT", "shoot", 0xf0a050, &["unturned*"]),
    more("vrchat", "VRChat", "VRC", "party", 0xff93c4, &["vrchat.exe"]),
    more("warthunder", "War Thunder", "WT", "shoot", 0xf0a050, &["aces.exe"]),
    more("warframe", "Warframe", "WF", "shoot", 0xf0a050, &["warframe*"]),
    more("worldoftanks", "World of Tanks", "WOT", "shoot", 0xf0a050, &["worldoftanks.exe"]),
    more("worldofwarships", "World of Warships", "WOW", "shoot", 0xf0a050, &["worldofwarships.exe"]),
    more("thefinals", "The Finals", "FIN", "shoot", 0xf0a050, &["discovery.exe", "discovery-d.exe", "discovery-e.exe"]),
];

/// So many real games are in the list.
pub fn count() -> usize {
    GAMES.iter().filter(|g| !g.programs.is_empty()).count()
}

const VOICE: &[&str] = &["Discord.exe", "DiscordPTB.exe", "DiscordCanary.exe"];

pub fn index(id: &str) -> usize {
    GAMES.iter().position(|g| g.id == id).unwrap_or(0)
}

pub fn by_id(id: &str) -> &'static Game {
    &GAMES[index(id)]
}

/// Does choosing `chosen` take care of `other` as well?
pub fn covers(chosen: &str, other: &str) -> bool {
    chosen == other || matches!(chosen, "auto" | "all" | "pc") || (by_id(chosen).road == Road::Riot && by_id(other).road == Road::Riot)
}

/// Letters and digits only, so that "pay day" finds Payday and "repo" finds R.E.P.O.
fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The games for what was typed in the search box, best first.
pub fn search(typed: &str) -> Vec<&'static Game> {
    let q = plain(typed);
    let rank = |g: &Game| {
        let name = plain(g.name);
        if plain(g.short) == q || name.starts_with(&q) {
            Some(0)
        } else if name.contains(&q) {
            Some(1)
        } else {
            g.programs.iter().any(|p| q.len() > 2 && plain(p.trim_end_matches(".exe")).contains(&q)).then_some(2)
        }
    };
    let mut found: Vec<_> = GAMES.iter().filter_map(|g| Some((rank(g)?, g))).collect();
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|f| f.1).collect()
}

fn fits(program: &str, pattern: &str) -> bool {
    if let Some(end) = pattern.strip_prefix('*') {
        return program.len().checked_sub(end.len()).and_then(|i| program.get(i..)).is_some_and(|p| p.eq_ignore_ascii_case(end));
    }
    match pattern.strip_suffix('*') {
        Some(start) => program.get(..start.len()).is_some_and(|p| p.eq_ignore_ascii_case(start)),
        None => program.eq_ignore_ascii_case(pattern),
    }
}

// ---------------------------------------------------------------- what a port belongs to

const NOBODY: u8 = 0;
const OTHER: u8 = 1;
const TALK: u8 = 2;
/// Game number n is FIRST + n.
const FIRST: u8 = 3;

/// The chosen game, as its place in the list.
static CHOSEN: AtomicUsize = AtomicUsize::new(0);
static WITH_VOICE: AtomicBool = AtomicBool::new(true);
static OWNERS: [AtomicU8; 65536] = [const { AtomicU8::new(NOBODY) }; 65536];
/// Which games are open right now.
static OPEN: [AtomicBool; 128] = [const { AtomicBool::new(false) }; 128];
/// When a packet was last judged, so that nothing is looked up while there is no tunnel.
static JUDGED: Mutex<Option<Instant>> = Mutex::new(None);
static LOOKED: Mutex<Option<Instant>> = Mutex::new(None);

pub fn choose(id: &str, voice: bool) {
    CHOSEN.store(index(id), Relaxed);
    WITH_VOICE.store(voice, Relaxed);
}

fn kind(program: &str) -> u8 {
    if let Some(i) = GAMES.iter().position(|g| g.programs.iter().any(|p| fits(program, p))) {
        return FIRST + i as u8;
    }
    if VOICE.iter().any(|p| fits(program, p)) { TALK } else { OTHER }
}

/// Every running program: its number and what it is.
fn programs() -> HashMap<u32, u8> {
    let mut found = HashMap::new();
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if all == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut p: PROCESSENTRY32W = std::mem::zeroed();
        p.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(all, &mut p) != 0;
        while more {
            let n = p.szExeFile.iter().position(|c| *c == 0).unwrap_or(p.szExeFile.len());
            found.insert(p.th32ProcessID, kind(&String::from_utf16_lossy(&p.szExeFile[..n])));
            more = Process32NextW(all, &mut p) != 0;
        }
        CloseHandle(all);
    }
    found
}

/// Windows' list of open UDP ports: (port, program number). Programs that use IPv6 sockets for both are in the second list.
fn ports() -> Vec<(u16, u32)> {
    let mut list = vec![];
    for family in [AF_INET, AF_INET6] {
        unsafe {
            let mut size = 64 * 1024u32;
            for _ in 0..4 {
                let mut buf = vec![0u32; size as usize / 4 + 1];
                match GetExtendedUdpTable(buf.as_mut_ptr() as _, &mut size, 0, family as u32, UDP_TABLE_OWNER_PID, 0) {
                    ERROR_INSUFFICIENT_BUFFER => size += 4096,
                    0 => {
                        let port = |p: u32| u16::from_be(p as u16);
                        if family == AF_INET {
                            let t = buf.as_ptr() as *const MIB_UDPTABLE_OWNER_PID;
                            list.extend(std::slice::from_raw_parts(&raw const (*t).table as *const MIB_UDPROW_OWNER_PID, (*t).dwNumEntries as usize).iter().map(|r| (port(r.dwLocalPort), r.dwOwningPid)));
                        } else {
                            let t = buf.as_ptr() as *const MIB_UDP6TABLE_OWNER_PID;
                            list.extend(std::slice::from_raw_parts(&raw const (*t).table as *const MIB_UDP6ROW_OWNER_PID, (*t).dwNumEntries as usize).iter().map(|r| (port(r.dwLocalPort), r.dwOwningPid)));
                        }
                        break;
                    }
                    _ => break,
                }
            }
        }
    }
    list
}

/// What each running program is, from the last look at all of them. That one is slow (45 ms on this PC), so it
/// never happens while a packet waits.
static RUNNING: OnceLock<Mutex<HashMap<u32, u8>>> = OnceLock::new();

fn running() -> std::sync::MutexGuard<'static, HashMap<u32, u8>> {
    RUNNING.get_or_init(Default::default).lock().unwrap()
}

/// One program that was started since then.
fn program(id: u32) -> u8 {
    let mut name = [0u16; 1024];
    let mut len = name.len() as u32;
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if p.is_null() {
            return OTHER;
        }
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, name.as_mut_ptr(), &mut len);
        CloseHandle(p);
        if ok == 0 {
            return OTHER;
        }
    }
    let path = String::from_utf16_lossy(&name[..len as usize]);
    kind(path.rsplit('\\').next().unwrap_or(&path))
}

/// Who owns which port. Quick enough to do while a packet waits.
fn look() {
    let mut running = running();
    let mut now = vec![NOBODY; 65536];
    for (port, program) in ports() {
        let k = *running.entry(program).or_insert_with(|| self::program(program));
        now[port as usize] = now[port as usize].max(k); // two on one port: the game counts
    }
    OWNERS.iter().zip(&now).for_each(|(o, n)| o.store(*n, Relaxed));
}

fn owner(port: u16) -> u8 {
    let k = OWNERS[port as usize].load(Relaxed);
    if k != NOBODY {
        return k;
    }
    // new since the last look; a program that opens many ports at once must not hold up the game
    let mut last = LOOKED.lock().unwrap();
    if last.is_none_or(|t| t.elapsed() > Duration::from_millis(40)) {
        look();
        *last = Some(Instant::now());
    }
    OWNERS[port as usize].load(Relaxed)
}

/// Should what comes from this port go to the server? A port nobody owns does: better a stray packet too many
/// there than a game on the jammed road.
pub fn carries(port: u16) -> bool {
    let chosen = CHOSEN.load(Relaxed);
    if matches!(GAMES[chosen].road, Road::Riot | Road::Whole) {
        return true;
    }
    *JUDGED.lock().unwrap() = Some(Instant::now());
    if GAMES[chosen].road == Road::Any {
        return true;
    }
    match owner(port) {
        NOBODY => true,
        OTHER => false,
        TALK => WITH_VOICE.load(Relaxed),
        k => GAMES[chosen].id == "auto" || (k - FIRST) as usize == chosen,
    }
}

/// Keeps an eye on which games are open and which ports they use.
pub fn watch() {
    thread::spawn(|| {
        loop {
            let all = programs();
            let open: HashSet<usize> = all.values().filter(|k| **k >= FIRST).map(|k| (k - FIRST) as usize).collect();
            OPEN.iter().enumerate().for_each(|(i, o)| o.store(open.contains(&i), Relaxed));
            *running() = all;
            crate::direct::set_pace(!open.is_empty());
            for _ in 0..2 {
                if JUDGED.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
                    look();
                }
                thread::sleep(Duration::from_secs(1));
            }
        }
    });
    // one packet every two seconds to the server the game is playing on
    thread::spawn(|| {
        let mut missed = 0;
        loop {
            if let Some(ip) = to_time() {
                let ms = crate::net::ping(ip, 1000);
                missed = if ms.is_some() { 0 } else { missed + 1 };
                if ms.is_some() || missed > 4 {
                    WHOLE_WAY.store(ms.unwrap_or(u32::MAX), Relaxed);
                }
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
}

pub fn is_open(id: &str) -> bool {
    OPEN[index(id)].load(Relaxed)
}

/// The first game of the list that is open.
pub fn open_game() -> Option<&'static Game> {
    GAMES.iter().find(|g| is_open(g.id))
}

// ---------------------------------------------------------------- the server of the match

struct Flow {
    game: u8,
    out: u32,
    back: u32,
    used: Instant,
}

#[derive(Clone, Copy)]
pub struct Match {
    pub at: SocketAddrV4,
    pub game: &'static Game,
    pub city: Option<&'static str>,
}

static FLOWS: OnceLock<Mutex<HashMap<SocketAddrV4, Flow>>> = OnceLock::new();
static MATCH: Mutex<Option<Match>> = Mutex::new(None);
/// Ping all the way to the match server; u32::MAX = it has not answered.
static WHOLE_WAY: AtomicU32 = AtomicU32::new(u32::MAX);

fn flows() -> std::sync::MutexGuard<'static, HashMap<SocketAddrV4, Flow>> {
    FLOWS.get_or_init(Default::default).lock().unwrap()
}

/// A packet on its way to the server.
pub fn sent(from: u16, to: SocketAddrV4) {
    let game = OWNERS[from as usize].load(Relaxed);
    if game < FIRST {
        return;
    }
    let mut all = flows();
    if all.len() > 300 {
        all.retain(|_, f| f.used.elapsed() < Duration::from_secs(20));
    }
    let f = all.entry(to).or_insert(Flow { game, out: 0, back: 0, used: Instant::now() });
    f.out += 1;
    f.used = Instant::now();
}

pub fn received(from: SocketAddrV4) {
    if let Some(f) = flows().get_mut(&from) {
        f.back += 1;
    }
}

/// Once a second: the address a game talks with all the time. Menus and voice stay well below that.
pub fn find_match() -> Option<Match> {
    let mut all = flows();
    let mut m = MATCH.lock().unwrap();
    let busy = |f: &Flow, least: u32| f.out.min(f.back) >= least;
    let stays = m.is_some_and(|m| all.get(&m.at).is_some_and(|f| busy(f, 3)));
    if !stays {
        let best = all.iter().filter(|(_, f)| busy(f, 10)).max_by_key(|(_, f)| f.back);
        let new = best.map(|(to, f)| Match { at: *to, game: &GAMES[(f.game - FIRST) as usize], city: city(*to.ip()) });
        if new.map(|n| n.at) != m.map(|m| m.at) {
            WHOLE_WAY.store(u32::MAX, Relaxed);
        }
        *m = new;
    }
    for f in all.values_mut() {
        (f.out, f.back) = (0, 0);
    }
    all.retain(|_, f| f.used.elapsed() < Duration::from_secs(60));
    *m
}

/// Whom to time: only servers in a data centre. The other end of a match can also be another player's home.
pub fn to_time() -> Option<Ipv4Addr> {
    MATCH.lock().unwrap().filter(|m| m.city.is_some()).map(|m| *m.at.ip())
}

pub fn whole_way() -> Option<u32> {
    Some(WHOLE_WAY.load(Relaxed)).filter(|ms| *ms != u32::MAX)
}

// ---------------------------------------------------------------- where an address stands

fn read_cities(text: &'static str) -> Vec<(u32, u32, &'static str)> {
    let mut all: Vec<_> = text
        .lines()
        .filter_map(|l| l.split_once('|'))
        .flat_map(|(city, nets)| {
            nets.split_whitespace().filter_map(move |n| {
                let (ip, bits) = n.split_once('/')?;
                let (first, bits) = (u32::from(ip.parse::<Ipv4Addr>().ok()?), bits.parse::<u32>().ok()?);
                Some((first, first | u32::MAX.checked_shr(bits).unwrap_or(0), city))
            })
        })
        .collect();
    all.sort();
    all
}

/// The city of a rented server at Amazon or Google, from the lists they publish (make_regions.py).
pub fn city(ip: Ipv4Addr) -> Option<&'static str> {
    static CITIES: OnceLock<Vec<(u32, u32, &'static str)>> = OnceLock::new();
    let all = CITIES.get_or_init(|| {
        let text = std::fs::read_to_string(widgets::assets_dir().join("look/regions.txt")).unwrap_or_default();
        read_cities(Box::leak(text.into_boxed_str()))
    });
    find_city(all, ip)
}

fn find_city(all: &[(u32, u32, &'static str)], ip: Ipv4Addr) -> Option<&'static str> {
    let ip = u32::from(ip);
    let i = all.partition_point(|n| n.0 <= ip);
    // networks of the two companies can lie inside each other, so look a few back
    all[..i].iter().rev().take(8).find(|n| ip <= n.1).map(|n| n.2)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::net::UdpSocket;

    /// The tests share the choice and the list of ports.
    pub static ONE: Mutex<()> = Mutex::new(());

    #[test]
    fn names_of_programs() {
        assert_eq!(GAMES[(kind("fc27.EXE") - FIRST) as usize].id, "fc");
        assert_eq!(GAMES[(kind("FC27_Trial.exe") - FIRST) as usize].id, "fc");
        assert_eq!(GAMES[(kind("FiveM_b3258_GTAProcess.exe") - FIRST) as usize].id, "fivem");
        assert_eq!(GAMES[(kind("League of Legends.exe") - FIRST) as usize].id, "lol");
        // names seen on this PC, in the makers' file lists or in players' reports (checked 2026-12-28)
        for (program, id) in [
            ("VALORANT-Win64-Shipping.exe", "val"), ("FC27_Showcase.exe", "fc"), ("cs2.exe", "cs2"), ("FortniteClient-Win64-Shipping.exe", "fn"),
            ("cod.exe", "cod"), ("cod22-cod.exe", "cod"), ("mp24-cod.exe", "cod"), ("RocketLeague.exe", "rl"), ("r5apex.exe", "apex"), ("r5apex_dx12.exe", "apex"),
            ("Overwatch.exe", "ow"), ("RainbowSix.exe", "r6"), ("RainbowSix_Vulkan.exe", "r6"), ("GTA5.exe", "fivem"), ("GTA5_Enhanced.exe", "fivem"),
        ] {
            assert_eq!(GAMES[(kind(program) - FIRST) as usize].id, id, "{program}");
        }
        assert_eq!((kind("barcod.exe"), kind("EAAntiCheat.GameServiceLauncher.exe")), (OTHER, OTHER));
        assert_eq!((kind("LeagueClient.exe"), kind("chrome.exe"), kind("é.exe"), kind("Discord.exe")), (OTHER, OTHER, OTHER, TALK));
        assert!(covers("lol", "val") && covers("auto", "cs2") && covers("all", "lol") && !covers("fc", "cs2") && !covers("lol", "fc"));
        assert!(count() == 71 && GAMES.len() < 128 && GAMES[MAIN - 1].id == "pc" && GAMES.iter().enumerate().all(|(i, g)| index(g.id) == i));
    }

    /// No two games may claim the same program, and every game can be found by its own name.
    #[test]
    fn every_profile_is_its_own() {
        for (i, g) in GAMES.iter().enumerate() {
            assert!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/look/").parse::<std::path::PathBuf>().unwrap().join(format!("{}-hero.jpg", g.scene)).exists(), "{} has no picture", g.name);
            for p in g.programs {
                assert_eq!(kind(&p.replace('*', "")), FIRST + i as u8, "{} {p}", g.name);
            }
            assert_eq!(search(g.name).iter().any(|f| f.id == g.id), true, "{}", g.name);
        }
        let first = |q: &str| search(q).first().map(|g| g.id);
        println!("{} games", count());
        assert_eq!((first("warth"), first("pay day"), first("REPO"), first("gta"), first("tslgame"), first("cs2"), first("the finals"), first("zzz")), (Some("warthunder"), Some("payday2"), Some("repo"), Some("fivem"), Some("pubg"), Some("cs2"), Some("thefinals"), None));
        // helpers that come with games, and programs of everyday use
        for p in ["start_protected_game.exe", "javaw.exe", "launcher.exe", "steam.exe", "explorer.exe", "msedge.exe", "MarvelRivals_Launcher.exe"] {
            assert_eq!(kind(p), OTHER, "{p}");
        }
    }

    /// This test program is no game, so its ports take the normal line, IPv4 or IPv6.
    #[test]
    fn finds_the_owner_of_a_port() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (four, six) = (UdpSocket::bind("0.0.0.0:0").unwrap(), UdpSocket::bind("[::]:0").unwrap());
        let free = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let port = |s: &UdpSocket| s.local_addr().unwrap().port();
        *running() = programs();
        running().remove(&std::process::id()); // as if this program was started a moment ago
        look();
        assert_eq!(running()[&std::process::id()], OTHER);
        let began = Instant::now();
        look();
        println!("one look took {:.1} ms, {} open ports", began.elapsed().as_secs_f32() * 1000., ports().len());
        assert_eq!((owner(port(&four)), owner(port(&six))), (OTHER, OTHER));
        choose("fc", true);
        assert!(!carries(port(&four)) && !carries(port(&six)));
        thread::sleep(Duration::from_millis(50));
        assert!(carries(free)); // nobody's
        OWNERS[port(&four) as usize].store(FIRST + index("cs2") as u8, Relaxed);
        assert!(!carries(port(&four))); // a game, but not the chosen one
        choose("cs2", true);
        assert!(carries(port(&four)));
        choose("auto", true);
        assert!(carries(port(&four)));
        OWNERS[port(&four) as usize].store(TALK, Relaxed);
        assert!(carries(port(&four)));
        choose("auto", false);
        assert!(!carries(port(&four)));
        choose("lol", true);
        assert!(carries(port(&four)) && carries(port(&six)));
    }

    #[test]
    fn finds_the_match_server() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (server, menu): (SocketAddrV4, SocketAddrV4) = ("3.120.0.9:9000".parse().unwrap(), "9.9.9.9:5000".parse().unwrap());
        OWNERS[60001].store(FIRST + index("fc") as u8, Relaxed);
        let second = |n: u32| {
            for _ in 0..n {
                sent(60001, server);
                received(server);
            }
            sent(60001, menu);
            received(menu);
            find_match()
        };
        assert!(second(2).is_none());
        let m = second(40).unwrap();
        assert_eq!((m.at, m.game.id), (server, "fc"));
        assert!(second(5).is_some()); // a quiet moment is not the end
        assert!(second(0).is_none());
        OWNERS[60001].store(NOBODY, Relaxed);
        sent(60001, server);
        assert!(find_match().is_none());
    }

    #[test]
    fn knows_the_cities() {
        let all = read_cities(include_str!("../assets/look/regions.txt"));
        let at = |ip: &str| find_city(&all, ip.parse().unwrap());
        println!("{} networks; 3.120.0.9 {:?}, 35.180.1.1 {:?}, 34.77.0.1 {:?}", all.len(), at("3.120.0.9"), at("35.180.1.1"), at("34.77.0.1"));
        assert_eq!((at("3.120.0.9"), at("35.180.1.1"), at("34.77.0.1")), (Some("Frankfurt"), Some("Paris"), Some("Belgium")));
        assert_eq!((at("192.168.1.2"), at("162.249.72.5"), at("0.0.0.0"), at("255.255.255.255")), (None, None, None, None));
    }
}
