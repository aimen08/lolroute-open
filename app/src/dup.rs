//! Packet duplicator, PC side (the server side is server/install.sh).
//!
//! WireGuard is pointed at 127.0.0.1:<local port>. Every packet it sends is forwarded to the
//! server three times, a few milliseconds apart; packets coming back arrive three times and the
//! extra copies are dropped. A packet is only lost when all copies are lost.
//!
//! Fast paths: the provider spreads traffic over several links and picks the link from the packet's
//! addresses AND ports. In the evening some links are jammed (300 ms) while others are clear
//! (40 ms). So we open many sockets (= many source ports), keep timing each one against the
//! server, and send the copies through the three fastest. During a game the slowest of the three is
//! replaced, one at a time, when another has been clearly better and steadier for a while; the other two
//! carry the game meanwhile. All three are only left at once when the game has felt a big jam.
//!
//! Wire format: 8-byte shared token | 4-byte session id | 4-byte sequence number | WireGuard packet
//! Timing probe: same header with session "PING"; the server sends it straight back.
use std::{
    collections::{HashSet, VecDeque},
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const HDR: usize = 16;
/// How many times each packet is sent (keep in step with COPIES in server/install.sh).
const COPIES: usize = 3;
/// Only packets up to this size are repeated (keep in step with SMALL in server/install.sh). Game
/// packets are small; repeating downloads and video would clog the line and raise ping.
const SMALL: usize = 400;
const GAP: Duration = Duration::from_millis(5);
const WINDOW: usize = 4096;
const REPORT_EVERY: Duration = Duration::from_secs(20);
const PROBE: &[u8; 4] = b"PING";
/// Source ports tried against a server that answers probes.
const PATHS: usize = 24;
/// How often a path in use / a spare path is timed: during a game, and (to save traffic) when nothing is played.
const PROBE_GAME: [Duration; 2] = [Duration::from_millis(300), Duration::from_millis(1500)];
const PROBE_IDLE: [Duration; 2] = [Duration::from_millis(1000), Duration::from_millis(5000)];
/// All paths at the start, and as soon as the path in use turns bad, so the choice is made on fresh numbers.
const PROBE_HURRY: Duration = Duration::from_millis(500);
/// A probe without an answer for this long is lost. Until then it counts as "at least this slow".
const LOST_AFTER: Duration = Duration::from_millis(1000);
const TICK: Duration = Duration::from_millis(50);
/// More packets than this in the last second = a game is on.
const GAME_PPS: u32 = 10;
/// Timing results remembered per path.
const HIST: usize = 5;
/// Timings per path that say how steady it is. A path in use keeps as many seconds of them as a spare one.
const LONG: usize = 12;
const LONG_EVERY: Duration = Duration::from_millis(1400);
/// During a game the worst of the three makes room for a path that has been this much better (ms) for this long,
/// at most one per PAUSE.
const CLOSER: f32 = 10.0;
const SURE: Duration = Duration::from_secs(2);
const PAUSE: Duration = Duration::from_secs(2);
/// A path this much (ms) above its own good timings is jumping. When more than a third do at the same moment, it is the
/// server or the line at home, and another port does not help: then nothing is replaced for a while.
const WILD: f32 = 40.0;
const SHARED: Duration = Duration::from_secs(5);
/// A new path must be this much better (ms) to replace one in use, so we do not hop around.
const STICKY: f32 = 2.0;
/// During a game the paths are only changed when another choice has been this much better (ms) for this long.
const BIG: f32 = 30.0;
const LASTING: Duration = Duration::from_secs(3);
/// One of the three that is bad while the others still carry the game may wait longer.
const SPARE_BAD: Duration = Duration::from_secs(10);
/// Copies only use a second/third path that is at most this much slower than the best one.
const SPREAD: f32 = 40.0;
/// "Switch port": how long all ports are timed before choosing, how much slower than now the new ones may be (ms),
/// and how long the choice then stands while nothing is played.
const TEST: Duration = Duration::from_millis(4000);
const NO_WORSE: u32 = 3;
const HOLD: Duration = Duration::from_secs(30);
/// Value of a stat that has no fresh measurement.
pub const NONE: u32 = u32::MAX;
/// Value of `Stats::rtt` when the latest probe got no answer.
pub const LOST: u32 = u32::MAX - 1;

/// Loss on the download direction over the last ~20 s, in tenths of a percent, and path timing.
pub struct Stats {
    /// Share of individual copies that never arrived = what the line itself loses.
    pub raw: AtomicU32,
    /// Share of packets where all copies were lost = what the game still feels.
    pub repaired: AtomicU32,
    /// Round trip over the path in use, in ms (NONE = not timed, LOST = last probe unanswered).
    pub rtt: AtomicU32,
    /// Tunnel packets (not probes) received from the server: proof that the tunnel itself works.
    pub heard: AtomicU32,
    /// The "Switch port" button.
    pub switch: Mutex<Switch>,
}

#[derive(Clone, Copy, Default, Debug)]
pub enum Switch {
    #[default]
    Idle,
    Asked,
    Testing,
    /// Ping to the relay before and after. Not moved = the other ports were slower.
    Done { from: u32, to: u32, moved: bool, at: Instant },
}

impl Stats {
    /// Time all ports again and move to three others, unless those are slower.
        pub fn switch_port(&self) {
        let mut s = self.switch.lock().unwrap();
        if !matches!(*s, Switch::Asked | Switch::Testing) {
            *s = Switch::Asked;
        }
    }
}

/// Windows slows down programs without a visible window, and that is what this is during a game. Ask it not to.
#[cfg(windows)]
pub fn stay_fast() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetProcessInformation(process: isize, class: i32, info: *const u32, size: u32) -> i32;
    }
    // ProcessPowerThrottling: version 1; control execution speed (1) and timer resolution (4); both off
    let info: [u32; 3] = [1, 1 | 4, 0];
    unsafe { SetProcessInformation(GetCurrentProcess(), 4, info.as_ptr(), 12) };
}

/// The threads that carry game packets go before ordinary work of other programs. They do very little.
#[cfg(windows)]
pub fn go_first() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> isize;
        fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    }
    unsafe { SetThreadPriority(GetCurrentThread(), 2) }; // THREAD_PRIORITY_HIGHEST
}

/// Running duplicators by server address, so the dashboard can show the ping of the real path.
static RUNNING: Mutex<Vec<(IpAddr, Arc<Stats>)>> = Mutex::new(Vec::new());

/// Ping over the path the game packets really take: None = not known, Some(None) = lost.
pub fn path_ping(server: IpAddr) -> Option<Option<u32>> {
    let running = RUNNING.lock().unwrap();
    match running.iter().find(|r| r.0 == server)?.1.rtt.load(Ordering::Relaxed) {
        NONE => None,
        LOST => Some(None),
        ms => Some(Some(ms)),
    }
}

/// Tunnel packets received from this server so far; None = its duplicator is not running.
pub fn heard(server: IpAddr) -> Option<u32> {
    RUNNING.lock().unwrap().iter().find(|r| r.0 == server).map(|r| r.1.heard.load(Ordering::Relaxed))
}

#[derive(Default, Clone)]
struct Path {
    /// Probe on its way: number and time sent.
    waiting: Option<(u32, Instant)>,
    last: Option<Instant>,
    hist: VecDeque<Option<f32>>,
    /// One timing per LONG_EVERY and when it came, so that paths in use and spare ones are judged alike.
    long: VecDeque<(Instant, Option<f32>)>,
    /// Probes lost in a row. After HIST of them the path gets a new socket.
    dead: usize,
}

impl Path {
    fn note(&mut self, ms: Option<f32>) {
        self.dead = if ms.is_some() { 0 } else { self.dead + 1 };
        self.hist.push_back(ms);
        if self.hist.len() > HIST {
            self.hist.pop_front();
        }
        if self.long.back().is_none_or(|l| l.0.elapsed() >= LONG_EVERY) {
            self.long.push_back((Instant::now(), ms));
        }
        if self.long.len() > LONG {
            self.long.pop_front();
        }
    }
    /// What the path can be counted on for: 8 of 10 timings of the last quarter minute were at least this good. A few
    /// lost ones cost little, because the other copies make up for them.
    fn steady(&self) -> Option<f32> {
        let (_, high) = self.range()?;
        let lost = self.long.iter().filter(|l| l.1.is_none()).count() as f32 / self.long.len() as f32;
        Some(high + 50.0 * lost)
    }
    /// Is it far above its own good timings at this moment?
    fn jumping(&self) -> Option<bool> {
        Some(self.hist.back()?.unwrap_or(LOST_AFTER.as_millis() as f32) - self.range()?.0 > WILD)
    }
    /// The faster and the slower end of the timings, without the few that stand out.
    fn range(&self) -> Option<(f32, f32)> {
        let mut v: Vec<f32> = self.long.iter().filter_map(|l| l.1).collect();
        v.sort_by(f32::total_cmp);
        (v.len() >= 4).then(|| (v[v.len() / 5], v[v.len() * 4 / 5]))
    }
    /// How long the probe on its way has been out, if that is already clearly longer than usual.
    fn late(&self) -> Option<f32> {
        let out = self.waiting?.1.elapsed().as_secs_f32() * 1000.0;
        (out > self.usual()? + 25.0).then_some(out)
    }
    fn usual(&self) -> Option<f32> {
        middle(self.hist.iter().flatten().copied().collect())
    }
    /// The last few timings, a late one included; a lost one counts as very slow.
    fn recent(&self) -> Option<f32> {
        let known = self.hist.iter().rev().map(|m| m.unwrap_or(LOST_AFTER.as_millis() as f32));
        middle(self.late().into_iter().chain(known).take(3).collect())
    }
    /// Lower is better. Usual ping, or the last few timings when those are worse: leaving a path that
    /// turns bad takes two slow timings, coming back takes longer. One lost probe alone costs little.
    fn score(&self) -> f32 {
        let (Some(usual), Some(recent)) = (self.usual(), self.recent()) else { return f32::MAX };
        let lost = self.hist.iter().filter(|m| m.is_none()).count() as f32 / self.hist.len() as f32;
        usual.max(recent) + 100.0 * lost
    }
    /// The path in use is getting slow: time all the others now.
    fn trouble(&self) -> bool {
        self.late().is_some() || matches!((self.hist.back(), self.usual()), (Some(Some(l)), Some(u)) if *l > u + 25.0) || self.hist.back() == Some(&None)
    }
}

fn middle(mut v: Vec<f32>) -> Option<f32> {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied()
}

/// The ping the game gets: of the copies of a packet the first one to arrive counts.
fn felt(paths: &[Path], via: [usize; COPIES]) -> u32 {
    let first = via.iter().enumerate().filter(|(k, i)| !via[..*k].contains(i));
    let ms = first.filter_map(|(k, i)| paths[*i].recent().map(|ms| ms + if k == 2 { 2.0 * GAP.as_millis() as f32 } else { 0.0 }));
    match ms.min_by(f32::total_cmp) {
        None => NONE,
        Some(ms) if ms >= LOST_AFTER.as_millis() as f32 => LOST,
        Some(ms) => ms.round() as u32,
    }
}

/// The paths to use, best first. Repeats the best one when the others are much slower.
fn choose(paths: &[Path], current: [usize; COPIES]) -> [usize; COPIES] {
    let mut rank: Vec<(f32, usize)> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.score() - if current.contains(&i) { STICKY } else { 0.0 } - if current[0] == i { STICKY } else { 0.0 }, i))
        .collect();
    rank.sort_by(|a, b| a.0.total_cmp(&b.0));
    if rank[0].0 > 1e9 {
        return current; // nothing has answered (yet)
    }
    let best = rank[0].1;
    let limit = paths[best].score() + SPREAD;
    std::array::from_fn(|k| rank.get(k).filter(|r| paths[r.1].score() <= limit).map(|r| r.1).unwrap_or(best))
}

/// Keeps the paths of a game the same, short spikes or not.
#[derive(Default)]
struct Calm {
    slow: Option<Instant>,
    bad: [Option<Instant>; COPIES],
    /// Since when a spare path has been clearly better than the worst in use, and when the last one was replaced.
    closer: Option<Instant>,
    moved: Option<Instant>,
    /// When many paths jumped at the same moment.
    shared: Option<Instant>,
}

impl Calm {
    fn next(&mut self, paths: &[Path], via: [usize; COPIES], free: bool) -> [usize; COPIES] {
        let best = choose(paths, via);
        if free {
            *self = Self::default();
            return best;
        }
        let ms = |v| match felt(paths, v) {
            NONE | LOST => LOST_AFTER.as_millis() as f32,
            ms => ms as f32,
        };
        let since = |mark: &mut Option<Instant>, is: bool| if is { mark.get_or_insert_with(Instant::now).elapsed() } else { *mark = None; Duration::ZERO };
        if since(&mut self.slow, ms(via) > ms(best) + BIG) >= LASTING {
            *self = Self::default();
            return best;
        }
        let mut next = via;
        for k in 0..COPIES {
            if since(&mut self.bad[k], ms([via[k]; COPIES]) > ms(best) + BIG) >= SPARE_BAD {
                self.bad[k] = None;
                next[k] = best.into_iter().find(|b| !next.contains(b)).unwrap_or(best[0]);
            }
        }
        if next != via {
            return next;
        }
        let jumping: Vec<bool> = paths.iter().filter_map(Path::jumping).collect();
        if jumping.iter().filter(|j| **j).count() * 3 > jumping.len() {
            self.shared = Some(Instant::now());
        }
        let calm = self.shared.is_none_or(|t| t.elapsed() >= SHARED);
        let better = if calm { Self::closer(paths, via) } else { None };
        if since(&mut self.closer, better.is_some()) >= SURE && self.moved.is_none_or(|t| t.elapsed() >= PAUSE) {
            if let Some((k, i)) = better {
                next[k] = i;
                (self.closer, self.moved) = (None, Some(Instant::now()));
                // the best one first: its copy leaves first
                next.sort_by(|a, b| paths[*a].steady().unwrap_or(f32::MAX).total_cmp(&paths[*b].steady().unwrap_or(f32::MAX)));
            }
        }
        next
    }
    /// Which of the three to replace, and by which path.
    fn closer(paths: &[Path], via: [usize; COPIES]) -> Option<(usize, usize)> {
        // the same path twice (the others were much slower at the start) counts as a free place
        let worth = |k: usize| if via[..k].contains(&via[k]) { Some(f32::MAX) } else { paths[via[k]].steady() };
        let (worst, at) = (0..COPIES).filter_map(|k| Some((worth(k)?, k))).max_by(|a, b| a.0.total_cmp(&b.0))?;
        let (spare, i) = (0..paths.len()).filter(|i| !via.contains(i)).filter_map(|i| Some((paths[i].steady()?, i))).min_by(|a, b| a.0.total_cmp(&b.0))?;
        let first = via.iter().filter_map(|i| paths[*i].steady()).min_by(f32::total_cmp)?;
        // the usual timing has to be better as well: a few jumps that one path happened to meet prove nothing
        let usual = |i: usize| middle(paths[i].long.iter().rev().take(7).filter_map(|l| l.1).collect()).unwrap_or(f32::MAX);
        let good = if worst == f32::MAX { spare < first + SPREAD } else { spare + CLOSER < worst && usual(i) + CLOSER / 2.0 < usual(via[at]) };
        good.then_some((at, i))
    }
}

/// One way to the server: a socket with its own source port.
fn open(to: SocketAddr) -> io::Result<Arc<UdpSocket>> {
    let s = UdpSocket::bind(("0.0.0.0", 0))?;
    s.connect(to)?;
    s.set_read_timeout(Some(Duration::from_secs(1)))?;
    Ok(Arc::new(s))
}

fn current(socks: &[Mutex<Arc<UdpSocket>>], i: usize) -> Arc<UdpSocket> {
    socks[i].lock().unwrap().clone()
}

fn session_id() -> [u8; 4] {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() ^ d.as_secs() as u32)
        .unwrap_or(1);
    (n ^ std::process::id().rotate_left(16)).to_be_bytes()
}

/// `probe`: the server answers timing probes, so look for the fastest source ports.
pub fn start(server: SocketAddr, local_port: u16, token: [u8; 8], probe: bool) -> io::Result<Arc<Stats>> {
    #[cfg(windows)]
    stay_fast();
    let sent = Arc::new(AtomicU32::new(0));
    let local = Arc::new(UdpSocket::bind(("127.0.0.1", local_port))?);
    let to = vec![server; if probe { PATHS } else { 1 }];
    let socks = Arc::new(to.iter().map(|a| open(*a).map(Mutex::new)).collect::<io::Result<Vec<_>>>()?);
    let stats = Arc::new(Stats { raw: AtomicU32::new(NONE), repaired: AtomicU32::new(NONE), rtt: AtomicU32::new(NONE), heard: AtomicU32::new(0), switch: Mutex::default() });
    let wg_addr: Arc<Mutex<Option<SocketAddr>>> = Arc::new(Mutex::new(None));
    let active = Arc::new(Mutex::new([0usize; COPIES]));
    let paths = Arc::new(Mutex::new(vec![Path::default(); to.len()]));
    let (later, queue) = mpsc::channel::<(Instant, usize, Vec<u8>)>();
    let (arrived, incoming) = mpsc::channel::<Vec<u8>>();

    // PC -> server: send now over the fastest path, and queue the other copies
    {
        let (local, socks, wg_addr, active, sent) = (local.clone(), socks.clone(), wg_addr.clone(), active.clone(), sent.clone());
        let session = session_id();
        thread::spawn(move || {
            #[cfg(windows)]
            go_first();
            let mut buf = [0u8; 2048];
            let mut seq: u32 = 0;
            loop {
                let Ok((n, from)) = local.recv_from(&mut buf) else { continue };
                *wg_addr.lock().unwrap() = Some(from);
                let mut pkt = Vec::with_capacity(HDR + n);
                pkt.extend_from_slice(&token);
                pkt.extend_from_slice(&session);
                pkt.extend_from_slice(&seq.to_be_bytes());
                pkt.extend_from_slice(&buf[..n]);
                seq = seq.wrapping_add(1);
                let via = *active.lock().unwrap();
                sent.fetch_add(1, Ordering::Relaxed);
                let _ = current(&socks, via[0]).send(&pkt);
                for extra in 1..(if n <= SMALL { COPIES } else { 1 }) {
                    if extra == 1 && via[1] != via[0] {
                        // another path can not lose it for the same reason, so no need to wait
                        let _ = current(&socks, via[1]).send(&pkt);
                        continue;
                    }
                    let _ = later.send((Instant::now() + GAP * extra as u32, via[extra], pkt.clone()));
                }
            }
        });
    }
    // the delayed copies
    {
        let socks = socks.clone();
        thread::spawn(move || {
            #[cfg(windows)]
            go_first();
            for (due, via, pkt) in queue {
                thread::sleep(due.saturating_duration_since(Instant::now()));
                let _ = current(&socks, via).send(&pkt);
            }
        });
    }
    // one receiver per path: probe answers are timed here, everything else goes on to be sorted
    for i in 0..to.len() {
        let (socks, paths, arrived) = (socks.clone(), paths.clone(), arrived.clone());
        thread::Builder::new().stack_size(128 * 1024).spawn(move || {
            #[cfg(windows)]
            go_first();
            let mut buf = [0u8; 2048];
            loop {
                let n = match current(&socks, i).recv(&mut buf) {
                    Ok(n) => n,
                    Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => continue,
                    Err(_) => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                };
                if n <= HDR || buf[..8] != token {
                    continue;
                }
                if &buf[8..12] == PROBE {
                    let num = u32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]);
                    let p = &mut paths.lock().unwrap()[i];
                    if let Some((_, sent)) = p.waiting.filter(|w| w.0 == num) {
                        p.waiting = None;
                        p.note(Some(sent.elapsed().as_secs_f32() * 1000.0));
                    }
                } else if arrived.send(buf[..n].to_vec()).is_err() {
                    return;
                }
            }
        })?;
    }
    // time the paths and keep the fastest ones in use
    if probe {
        let (socks, paths, active, stats) = (socks.clone(), paths.clone(), active.clone(), stats.clone());
        thread::spawn(move || {
            let started = Instant::now();
            let mut calm = Calm::default();
            // "Switch port": since when the ports are being timed for it, and when the last choice was made
            let (mut test, mut chosen): (Option<Instant>, Option<Instant>) = (None, None);
            let mut num = 0u32;
            let (mut before, mut counted, mut game) = (0, Instant::now(), false);
            loop {
                if counted.elapsed().as_secs() >= 1 {
                    let now = sent.load(Ordering::Relaxed);
                    (game, before, counted) = (now.wrapping_sub(before) > GAME_PPS, now, Instant::now());
                }
                let via = *active.lock().unwrap();
                let mut due = Vec::new();
                let mut renew = Vec::new();
                let asked = matches!(*stats.switch.lock().unwrap(), Switch::Asked);
                {
                    let mut paths = paths.lock().unwrap();
                    if asked {
                        *stats.switch.lock().unwrap() = Switch::Testing;
                        test = Some(Instant::now());
                        // the slow ones that are not in use make room for new ports
                        let best = paths.iter().map(Path::score).fold(f32::MAX, f32::min);
                        for (i, p) in paths.iter_mut().enumerate().filter(|(i, _)| !via.contains(i)) {
                            if p.score() > best + 10.0 {
                                *p = Path { last: Some(Instant::now() + Duration::from_millis(1000)), ..Path::default() };
                                renew.push(i);
                            }
                        }
                    }
                    let hurry = started.elapsed().as_secs() < 5 || test.is_some() || paths[via[0]].trouble();
                    let [active, spare] = if game { PROBE_GAME } else { PROBE_IDLE };
                    for (i, p) in paths.iter_mut().enumerate() {
                        // all of them quickly at first, so a good path is found within seconds
                        let every = if hurry { spare.min(PROBE_HURRY) } else if via.contains(&i) { active } else { spare };
                        let out = p.waiting.is_some_and(|w| w.1.elapsed() < LOST_AFTER);
                        if out || p.last.is_some_and(|t| t.elapsed() < every) {
                            continue;
                        }
                        if p.waiting.take().is_some() {
                            p.note(None); // the previous probe never came back
                            if p.dead % HIST == 0 {
                                // Dead for a while, e.g. after changing Wi-Fi: start over with a new
                                // socket, and let its receiver switch over before timing it.
                                p.last = Some(Instant::now() + Duration::from_millis(1000));
                                renew.push(i);
                                continue;
                            }
                        }
                        num = num.wrapping_add(1);
                        p.last = Some(Instant::now());
                        p.waiting = Some((num, Instant::now()));
                        due.push((i, num));
                    }
                }
                for i in renew {
                    if let Ok(s) = open(to[i]) {
                        *socks[i].lock().unwrap() = s;
                    }
                }
                for (i, num) in due {
                    let mut pkt = Vec::with_capacity(HDR + 8);
                    pkt.extend_from_slice(&token);
                    pkt.extend_from_slice(PROBE);
                    pkt.extend_from_slice(&num.to_be_bytes());
                    pkt.extend_from_slice(&[0; 8]);
                    // restart the clock right before sending, so queueing here is not counted
                    if let Some(w) = paths.lock().unwrap()[i].waiting.as_mut() {
                        w.1 = Instant::now();
                    }
                    let _ = current(&socks, i).send(&pkt);
                }
                thread::sleep(TICK);
                let paths = paths.lock().unwrap();
                // nobody notices a change while nothing is played, so then the best ones are taken at once
                let next = match test {
                    Some(t) if t.elapsed() < TEST => via,
                    Some(_) => {
                        let mut others = paths.clone();
                        via.iter().for_each(|i| others[*i] = Path::default());
                        let new = choose(&others, via);
                        let (from, to) = (felt(&paths, via), felt(&paths, new));
                        let moved = new != via && to < LOST && to <= from.saturating_add(NO_WORSE);
                        *stats.switch.lock().unwrap() = Switch::Done { from, to, moved, at: Instant::now() };
                        (test, chosen, calm) = (None, Some(Instant::now()), Calm::default());
                        if moved { new } else { via }
                    }
                    None => {
                        let held = chosen.is_some_and(|t| t.elapsed() < HOLD);
                        calm.next(&paths, via, (!game && !held) || started.elapsed().as_secs() < 5)
                    }
                };
                *active.lock().unwrap() = next;
                stats.rtt.store(felt(&paths, next), Ordering::Relaxed);
            }
        });
    }
    // server -> PC: drop duplicates, keep loss statistics
    {
        let stats = stats.clone();
        thread::spawn(move || {
            #[cfg(windows)]
            go_first();
            let mut session = [0u8; 4];
            let mut seen: HashSet<u32> = HashSet::new();
            let mut order: VecDeque<u32> = VecDeque::new();
            // counters for the current reporting window
            let (mut copies, mut unique, mut lo, mut hi) = (0u64, 0u64, u32::MAX, 0u32);
            // `copies`/`unique` count repeated (small) packets only; `large` counts the single-copy ones
            let mut large = 0u64;
            let mut window_start = Instant::now();
            loop {
                if window_start.elapsed() >= REPORT_EVERY {
                    let expected = if unique + large > 0 { (hi - lo) as f64 + 1.0 } else { 0.0 };
                    if unique >= 50 {
                        // line loss, from how many of the repeated copies arrived
                        let raw = (1.0 - copies as f64 / (COPIES as f64 * unique as f64)).clamp(0.0, 0.9);
                        // of the packets sent, how many were repeated ones (large ones are lost at the raw rate)
                        let small_sent = (expected - large as f64 / (1.0 - raw)).max(unique as f64);
                        let repaired = (small_sent - unique as f64) / small_sent;
                        stats.raw.store((raw * 1000.0) as u32, Ordering::Relaxed);
                        stats.repaired.store((repaired * 1000.0) as u32, Ordering::Relaxed);
                    } else {
                        stats.raw.store(NONE, Ordering::Relaxed);
                        stats.repaired.store(NONE, Ordering::Relaxed);
                    }
                    large = 0;
                    (copies, unique, lo, hi) = (0, 0, u32::MAX, 0);
                    window_start = Instant::now();
                }
                let Ok(buf) = incoming.recv_timeout(Duration::from_secs(1)) else { continue };
                stats.heard.fetch_add(1, Ordering::Relaxed);
                if buf[8..12] != session {
                    session.copy_from_slice(&buf[8..12]);
                    seen.clear();
                    order.clear();
                    (copies, unique, lo, hi) = (0, 0, u32::MAX, 0);
                    large = 0;
                }
                let small = buf.len() - HDR <= SMALL;
                let seq = u32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]);
                if small {
                    copies += 1;
                }
                if !seen.insert(seq) {
                    continue;
                }
                order.push_back(seq);
                if order.len() > WINDOW {
                    if let Some(old) = order.pop_front() {
                        seen.remove(&old);
                    }
                }
                if small {
                    unique += 1;
                } else {
                    large += 1;
                }
                lo = lo.min(seq);
                hi = hi.max(seq);
                if let Some(addr) = *wg_addr.lock().unwrap() {
                    let _ = local.send_to(&buf[HDR..], addr);
                }
            }
        });
    }
    register(server.ip(), stats.clone());
    Ok(stats)
}

pub fn register(server: IpAddr, stats: Arc<Stats>) {
    RUNNING.lock().unwrap().push((server, stats));
}

// Run on its own with:  rustc --edition 2024 --test src/dup.rs
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Fake server whose reply time depends on the client's port, like the provider's links:
    /// most ports slow, every 4th one fast. Halfway through, the fast ones become the slow ones.
    #[test]
    fn finds_fast_ports_and_moves_when_they_jam() {
        let token = [7u8; 8];
        let srv = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let addr = srv.local_addr().unwrap();
        let t0 = Instant::now();
        let data_via: Arc<Mutex<Vec<(Duration, usize, u32)>>> = Default::default();
        let log = data_via.clone();
        thread::spawn(move || {
            let mut order: HashMap<u16, usize> = HashMap::new();
            let mut buf = [0u8; 2048];
            loop {
                let Ok((n, from)) = srv.recv_from(&mut buf) else { continue };
                let k = order.len();
                let i = *order.entry(from.port()).or_insert(k);
                let pkt = buf[..n].to_vec();
                if &pkt[8..12] != PROBE {
                    log.lock().unwrap().push((t0.elapsed(), i, u32::from_be_bytes(pkt[12..16].try_into().unwrap())));
                }
                let fast = if t0.elapsed() < Duration::from_secs(8) { i % 4 == 2 } else { i % 4 == 1 };
                let srv = srv.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(if fast { 30 } else { 200 }));
                    let _ = srv.send_to(&pkt, from);
                });
            }
        });
        let wg = UdpSocket::bind("127.0.0.1:0").unwrap();
        wg.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        let free = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let stats = start(addr, free, token, true).unwrap();
        let (mut sent, mut got, mut early) = (0, 0, 0);
        let mut buf = [0u8; 64];
        while t0.elapsed() < Duration::from_secs(24) {
            wg.send_to(b"game", ("127.0.0.1", free)).unwrap();
            sent += 1;
            thread::sleep(Duration::from_millis(40));
            while wg.recv(&mut buf).is_ok() { got += 1; }
            if early == 0 && t0.elapsed() > Duration::from_secs(6) { early = stats.rtt.load(Ordering::Relaxed); }
        }
        let late = stats.rtt.load(Ordering::Relaxed);
        println!("ping before jam {early} ms, after moving {late} ms, packets {got}/{sent}");
        assert!(early < 60 && late < 60);
        assert!(got <= sent && got >= sent - 8); // each packet delivered exactly once
        let v = data_via.lock().unwrap();
        let ports = |a: u64, b: u64| v.iter().filter(|x| x.0.as_secs() >= a && x.0.as_secs() < b).map(|x| x.1).collect::<HashSet<_>>();
        assert!(ports(5, 7).iter().all(|i| i % 4 == 2) && ports(5, 7).len() >= 2, "{:?}", ports(5, 7));
        assert!(ports(22, 24).iter().all(|i| i % 4 == 1), "{:?}", ports(22, 24));
        assert_eq!(path_ping(addr.ip()), Some(Some(late)));
        assert!(heard(addr.ip()).unwrap() >= got);
    }

    #[test]
    fn opens_new_ports_when_all_are_dead() {
        let srv = UdpSocket::bind("127.0.0.2:0").unwrap();
        let addr = srv.local_addr().unwrap();
        let t0 = Instant::now();
        thread::spawn(move || {
            let mut old: HashSet<u16> = HashSet::new();
            let mut buf = [0u8; 2048];
            loop {
                let Ok((n, from)) = srv.recv_from(&mut buf) else { continue };
                if t0.elapsed() < Duration::from_secs(5) {
                    old.insert(from.port());
                } else if old.contains(&from.port()) {
                    continue;
                }
                let _ = srv.send_to(&buf[..n], from);
            }
        });
        let free = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let stats = start(addr, free, [9u8; 8], true).unwrap();
        thread::sleep(Duration::from_secs(4));
        assert!(stats.rtt.load(Ordering::Relaxed) < 60);
        thread::sleep(Duration::from_secs(5));
        assert_eq!(stats.rtt.load(Ordering::Relaxed), LOST);
        thread::sleep(Duration::from_secs(12));
        let ms = stats.rtt.load(Ordering::Relaxed);
        println!("after all ports died and were replaced: {ms} ms");
        assert!(ms < 60);
        let wg = UdpSocket::bind("127.0.0.1:0").unwrap();
        wg.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        wg.send_to(b"game", ("127.0.0.1", free)).unwrap();
        assert_eq!(wg.recv(&mut [0u8; 64]).unwrap(), 4);
    }

    /// The paths in use jam (from 40 to 300 ms) in the middle of a game while others stay clear: how long does the game feel it?
    #[test]
    fn leaves_a_jammed_path_quickly() {
        let srv = Arc::new(UdpSocket::bind("127.0.0.3:0").unwrap());
        let addr = srv.local_addr().unwrap();
        let t0 = Instant::now();
        thread::spawn(move || {
            let mut slow: HashSet<u16> = HashSet::new(); // the ports that carried the game before the jam
            let mut buf = [0u8; 2048];
            loop {
                let Ok((n, from)) = srv.recv_from(&mut buf) else { continue };
                let pkt = buf[..n].to_vec();
                let at = t0.elapsed().as_secs_f32();
                if &pkt[8..12] != PROBE && (7.0..8.0).contains(&at) {
                    slow.insert(from.port());
                }
                let ms = if at >= 8.0 && slow.contains(&from.port()) { 300 } else { 40 };
                let srv = srv.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(ms));
                    let _ = srv.send_to(&pkt, from);
                });
            }
        });
        let wg = UdpSocket::bind("127.0.0.1:0").unwrap();
        wg.set_read_timeout(Some(Duration::from_millis(33))).unwrap();
        let free = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        start(addr, free, [5u8; 8], true).unwrap();
        let (mut at, mut worst, mut last_slow, mut buf) = (Vec::new(), 0.0f32, 0.0f32, [0u8; 64]);
        while t0.elapsed() < Duration::from_secs(16) {
            let tick = Instant::now();
            wg.send_to(&(at.len() as u32).to_be_bytes(), ("127.0.0.1", free)).unwrap();
            at.push(t0.elapsed().as_secs_f32());
            while tick.elapsed() < Duration::from_millis(33) {
                let Ok(4) = wg.recv(&mut buf) else { continue };
                let sent = at[u32::from_be_bytes(buf[..4].try_into().unwrap()) as usize];
                let ms = (t0.elapsed().as_secs_f32() - sent) * 1000.0;
                if sent > 6.0 {
                    worst = worst.max(ms);
                    if ms > 100.0 { last_slow = sent; }
                }
            }
        }
        println!("jam at 8.0 s: game packets were slow for {:.1} s, worst {worst:.0} ms", (last_slow - 8.0).max(0.0));
        assert!((9.0..13.0).contains(&last_slow)); // a big, lasting one: left, but not at once
    }

    /// As in the evening of 2026-12-31: the ports in use get 20 ms slower during a game and jump about, others stay
    /// clear. The game must move over by itself, one port at a time, without losing a packet or feeling the change.
    #[test]
    fn moves_over_one_by_one_when_others_are_steadier() {
        let srv = Arc::new(UdpSocket::bind("127.0.0.8:0").unwrap());
        let addr = srv.local_addr().unwrap();
        let t0 = Instant::now();
        let used: Arc<Mutex<Vec<(f32, u16)>>> = Default::default();
        let log = used.clone();
        thread::spawn(move || {
            let mut slow: HashSet<u16> = HashSet::new();
            let mut buf = [0u8; 2048];
            loop {
                let Ok((n, from)) = srv.recv_from(&mut buf) else { continue };
                let pkt = buf[..n].to_vec();
                let at = t0.elapsed().as_secs_f32();
                if &pkt[8..12] != PROBE {
                    log.lock().unwrap().push((at, from.port()));
                    if (7.0..8.0).contains(&at) { slow.insert(from.port()); }
                }
                let ms = if at >= 8.0 && slow.contains(&from.port()) { 60 + (at * 7.0) as u64 % 3 * 10 } else { 40 };
                let srv = srv.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(ms));
                    let _ = srv.send_to(&pkt, from);
                });
            }
        });
        let wg = UdpSocket::bind("127.0.0.1:0").unwrap();
        wg.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        let free = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let stats = start(addr, free, [8u8; 8], true).unwrap();
        let (mut sent, mut got, mut buf, mut jammed) = (0, 0, [0u8; 64], 0);
        while t0.elapsed() < Duration::from_secs(27) {
            wg.send_to(b"game", ("127.0.0.1", free)).unwrap();
            sent += 1;
            thread::sleep(Duration::from_millis(33));
            while wg.recv(&mut buf).is_ok() { got += 1; }
            if jammed == 0 && t0.elapsed().as_secs_f32() > 9.5 { jammed = stats.rtt.load(Ordering::Relaxed); }
        }
        let now = stats.rtt.load(Ordering::Relaxed);
        let v = used.lock().unwrap();
        let ports = |a: f32, b: f32| v.iter().filter(|x| x.0 >= a && x.0 < b).map(|x| x.1).collect::<HashSet<_>>();
        let (old, new) = (ports(7.0, 8.0), ports(26.0, 27.0));
        let first = v.iter().find(|x| x.0 > 8.0 && !old.contains(&x.1)).unwrap().0;
        println!("{jammed} ms in the jam, first new port after {:.1} s, then {now} ms, packets {got}/{sent}", first - 8.0);
        assert!(jammed >= 58 && now < 55);
        assert!(first > 9.5 && first < 18.0); // four of the last seven timings have to be slow, then 2 s to be sure
        assert!(ports(first - 0.1, first + 1.5).difference(&old).count() == 1); // one at a time
        assert!(old.is_disjoint(&new) && new.len() == COPIES);
        assert!(got <= sent && got >= sent - 8);
    }

    /// The ports in use get 25 ms slower in a game: the button moves at once, without waiting. Pressed
    /// again when all the others are slower, it stays.
    #[test]
    fn the_button_moves_to_a_faster_port() {
        let srv = Arc::new(UdpSocket::bind("127.0.0.5:0").unwrap());
        let addr = srv.local_addr().unwrap();
        let t0 = Instant::now();
        thread::spawn(move || {
            let (mut first, mut second): (HashSet<u16>, HashSet<u16>) = Default::default();
            let mut buf = [0u8; 2048];
            loop {
                let Ok((n, from)) = srv.recv_from(&mut buf) else { continue };
                let pkt = buf[..n].to_vec();
                let at = t0.elapsed().as_secs_f32();
                if &pkt[8..12] != PROBE {
                    if (6.0..7.0).contains(&at) { first.insert(from.port()); }
                    if (16.0..17.0).contains(&at) { second.insert(from.port()); }
                }
                let slow = (at > 7.0 && first.contains(&from.port())) || (at > 17.0 && !second.contains(&from.port()));
                let srv = srv.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(if slow { 65 } else { 40 }));
                    let _ = srv.send_to(&pkt, from);
                });
            }
        });
        let wg = UdpSocket::bind("127.0.0.1:0").unwrap();
        wg.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        let free = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let stats = start(addr, free, [4u8; 8], true).unwrap();
        let (mut sent, mut got, mut seen, mut buf) = (0, 0, Vec::new(), [0u8; 64]);
        for (until, press) in [(10.5, true), (16.0, false), (18.5, true), (24.0, false)] {
            while t0.elapsed().as_secs_f32() < until {
                wg.send_to(b"game", ("127.0.0.1", free)).unwrap();
                sent += 1;
                thread::sleep(Duration::from_millis(33));
                while wg.recv(&mut buf).is_ok() { got += 1; }
            }
            seen.push((stats.rtt.load(Ordering::Relaxed), *stats.switch.lock().unwrap()));
            if press { stats.switch_port(); }
        }
        println!("{seen:?}, packets {got}/{sent}");
        assert!(seen[0].0 >= 60 && matches!(seen[0].1, Switch::Idle)); // not moved by itself yet
        assert!(seen[1].0 < 55 && matches!(seen[1].1, Switch::Done { moved: true, from: 60.., to: ..55, .. }));
        assert!(seen[3].0 < 55 && matches!(seen[3].1, Switch::Done { moved: false, .. }));
        assert!(got <= sent && got >= sent - 8); // nothing lost by moving
    }

    /// The server freezes for a moment again and again, as on 2026-12-22: all ports jump, and changing them is useless.
    #[test]
    fn keeps_its_ports_through_short_spikes() {
        let srv = Arc::new(UdpSocket::bind("127.0.0.4:0").unwrap());
        let addr = srv.local_addr().unwrap();
        let t0 = Instant::now();
        let used: Arc<Mutex<HashSet<u16>>> = Default::default();
        let log = used.clone();
        thread::spawn(move || {
            let mut buf = [0u8; 2048];
            loop {
                let Ok((n, from)) = srv.recv_from(&mut buf) else { continue };
                let pkt = buf[..n].to_vec();
                let at = t0.elapsed().as_secs_f32();
                // (before the jumps begin at 7 s, one port may still make room for a faster one)
                if &pkt[8..12] != PROBE && at > 8.0 {
                    log.lock().unwrap().insert(from.port());
                }
                // a little different per port and moment, plus a jump of 150 ms for a second out of two
                let ms = 36 + (from.port() as u64 * 7 + (at * 20.0) as u64 * 13) % 15 + if at > 7.0 && at % 2.0 < 1.0 { 150 } else { 0 };
                let srv = srv.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(ms));
                    let _ = srv.send_to(&pkt, from);
                });
            }
        });
        let wg = UdpSocket::bind("127.0.0.1:0").unwrap();
        let free = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        start(addr, free, [6u8; 8], true).unwrap();
        while t0.elapsed() < Duration::from_secs(20) {
            wg.send_to(b"game", ("127.0.0.1", free)).unwrap();
            thread::sleep(Duration::from_millis(33));
        }
        let n = used.lock().unwrap().len();
        println!("ports used during 12 s of short spikes: {n}");
        assert!(n <= COPIES);
    }
}