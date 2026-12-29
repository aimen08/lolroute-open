//! The normal line, for everything that is not the chosen game.
//!
//! With FC 27 and most others the whole PC goes into the tunnel, but only the game goes to the server. So web pages, downloads and
//! logins (TCP), DNS, QUIC and pings are taken out of the tunnel here and leave through the normal
//! network adapter, as if there were no tunnel. TCP is ended here by a small TCP stack (smoltcp) and
//! continued on an ordinary socket. One thread does it all, apart from the game packets.
//!
//! While a game is open, downloads are held to an even pace. At full speed a burst of Chrome's fills the home
//! router for a moment, and the game's packets wait in the same queue: measured 2026-12-24 on a 650 Mbit/s line,
//! the router itself went from 1 to 155 ms and the relay from 40 to 149 ms; at 32 Mbit/s neither did.
use crate::packets::{checksum, read_udp, write_udp};
use smoltcp::{
    iface::{Config, Interface, SocketHandle, SocketSet},
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    socket::tcp::{self, State},
    time::{Duration as Span, Instant as Moment},
    wire::{HardwareAddress, IpAddress, IpCidr, IpListenEndpoint},
};
use std::{
    collections::{HashMap, VecDeque, hash_map::RandomState},
    hash::{BuildHasher, Hasher},
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpStream, UdpSocket},
    os::windows::io::{AsRawSocket, FromRawSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Networking::WinSock::*;

/// Hands a finished packet back to WireGuard.
type Out = Arc<dyn Fn(&[u8]) + Send + Sync>;

/// Same as the tunnel's.
const MTU: usize = 1400;
/// The other end of each buffer is on this PC or read at once, so small ones do not slow anything down.
const BUFFER: usize = 128 * 1024;
const MAX_TCP: usize = 1000;
const MAX_UDP: usize = 500;
const MAX_PINGS: usize = 32;
const UDP_IDLE: Duration = Duration::from_secs(90);
/// Downloads while a game is open, in bytes a second.
const GAME_PACE: u32 = 4_000_000;
/// As much as may come at once after a quiet moment.
const BURST: f64 = 64.0 * 1024.0;
/// What one connection may have on its way to us: small, or a burst comes no matter how slowly it is read.
const GAME_ROOM: i32 = 64 * 1024;
const USUAL_ROOM: i32 = 1024 * 1024;
/// A UDP conversation that brings more than this a second is a download (QUIC), not DNS.
const HEAVY: usize = 100_000;

/// The pace now; 0 = as fast as it goes.
static PACE: AtomicU32 = AtomicU32::new(0);

/// While a game is open (games.rs looks), downloads keep an even pace.
pub fn set_pace(game: bool) {
    PACE.store(if game { GAME_PACE } else { 0 }, Relaxed);
}

/// How much may still be read right now.
struct Budget {
    rate: u32,
    left: f64,
    at: Instant,
}

impl Budget {
    fn refill(&mut self) {
        self.left = (self.left + self.at.elapsed().as_secs_f64() * self.rate as f64).min(BURST);
        self.at = Instant::now();
    }
    fn open(&self) -> bool {
        self.rate == 0 || self.left > 0.0
    }
    fn spend(&mut self, n: usize) {
        self.left -= n as f64;
    }
}

fn set_room(s: &impl AsRawSocket, size: i32) {
    unsafe { setsockopt(s.as_raw_socket() as SOCKET, SOL_SOCKET, SO_RCVBUF, &size as *const i32 as *const u8, 4) };
}

pub struct Direct {
    queue: SyncSender<Vec<u8>>,
    bell: UdpSocket,
    rung: Arc<AtomicBool>,
    server: Arc<AtomicU32>,
}

impl Direct {
    /// Another server is in use: its address shows which adapter is the normal line.
    pub fn around(&self, server: Ipv4Addr) {
        self.server.store(server.into(), Relaxed);
    }
    /// A packet out of the tunnel. Never waits.
    pub fn give(&self, packet: &[u8]) {
        if self.queue.try_send(packet.to_vec()).is_ok() && !self.rung.swap(true, AcqRel) {
            let _ = self.bell.send(&[0]);
        }
    }
}

/// `server` is an address that never goes into the tunnel; the adapter used for it is the normal line.
pub fn start(server: Ipv4Addr, out: Out) -> io::Result<Direct> {
    start_paced(server, out, &PACE)
}

fn start_paced(server: Ipv4Addr, out: Out, pace: &'static AtomicU32) -> io::Result<Direct> {
    let ear = UdpSocket::bind("127.0.0.1:0")?;
    let bell = UdpSocket::bind("127.0.0.1:0")?;
    bell.connect(ear.local_addr()?)?;
    ear.connect(bell.local_addr()?)?;
    ear.set_nonblocking(true)?;
    let (queue, packets) = sync_channel(8192);
    let rung = Arc::new(AtomicBool::new(false));
    let r = rung.clone();
    let server = Arc::new(AtomicU32::new(server.into()));
    let s = server.clone();
    thread::spawn(move || Worker::new(s, out, pace).run(ear, packets, r));
    Ok(Direct { queue, bell, rung, server })
}

// ---------------------------------------------------------------- the tunnel, as smoltcp sees it

struct Cable {
    incoming: VecDeque<Vec<u8>>,
    out: Out,
}
struct Rx(Vec<u8>);
struct Tx<'a>(&'a Out);

impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}
impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut p = vec![0; len];
        let r = f(&mut p);
        (self.0)(&p);
        r
    }
}
impl Device for Cable {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;
    fn receive(&mut self, _: Moment) -> Option<(Rx, Tx<'_>)> {
        Some((Rx(self.incoming.pop_front()?), Tx(&self.out)))
    }
    fn transmit(&mut self, _: Moment) -> Option<Tx<'_>> {
        Some(Tx(&self.out))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ip;
        c.max_transmission_unit = MTU;
        c
    }
}

// ---------------------------------------------------------------- sockets on the normal line

/// Keep this socket on one network adapter, whatever the routes say.
pub fn pin(s: &impl AsRawSocket, way: u32) -> io::Result<()> {
    let v = way.to_be_bytes();
    match unsafe { setsockopt(s.as_raw_socket() as SOCKET, IPPROTO_IP, IP_UNICAST_IF, v.as_ptr(), 4) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Begin a TCP connection without waiting for it.
fn dial(to: SocketAddrV4, way: u32, gently: bool) -> io::Result<TcpStream> {
    unsafe {
        let raw = socket(AF_INET as i32, SOCK_STREAM, 0);
        if raw == INVALID_SOCKET {
            return Err(io::Error::last_os_error());
        }
        let s = TcpStream::from_raw_socket(raw as u64);
        s.set_nonblocking(true)?;
        s.set_nodelay(true)?;
        pin(&s, way)?;
        if gently {
            set_room(&s, GAME_ROOM); // counts from the first packet only when set before
        }
        let mut a: SOCKADDR_IN = std::mem::zeroed();
        a.sin_family = AF_INET;
        a.sin_port = to.port().to_be();
        a.sin_addr.S_un.S_addr = u32::from_ne_bytes(to.ip().octets());
        if connect(raw, &a as *const _ as *const SOCKADDR, size_of::<SOCKADDR_IN>() as i32) != 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(WSAEWOULDBLOCK) {
                return Err(e);
            }
        }
        Ok(s)
    }
}

enum Stage {
    /// The program's first packet waits until the other side has really answered.
    Dialling(Vec<u8>),
    Open(SocketHandle),
    Failed,
}

struct Conn {
    from: SocketAddrV4,
    to: SocketAddrV4,
    line: TcpStream,
    stage: Stage,
    /// The server / the program has nothing more to say.
    server_done: bool,
    program_done: bool,
}

struct Flow {
    line: UdpSocket,
    used: Instant,
    /// Bytes that came in this second, and in the one before.
    came: [usize; 2],
}

impl Flow {
    fn heavy(&self) -> bool {
        self.came[0].max(self.came[1]) > HEAVY
    }
}

struct Worker {
    server: Arc<AtomicU32>,
    /// The one `way` was found with.
    asked: u32,
    out: Out,
    cable: Cable,
    iface: Interface,
    sockets: SocketSet<'static>,
    conns: Vec<Conn>,
    flows: HashMap<SocketAddrV4, Flow>,
    pings: Arc<AtomicUsize>,
    way: Option<u32>,
    way_found: Instant,
    began: Instant,
    pace: &'static AtomicU32,
    budget: Budget,
}

fn poll_fd(s: &impl AsRawSocket, events: i16) -> WSAPOLLFD {
    // Windows skips an entry without a socket; one without events would still report a closed line, forever
    WSAPOLLFD { fd: if events == 0 { INVALID_SOCKET } else { s.as_raw_socket() as SOCKET }, events, revents: 0 }
}

impl Worker {
    fn new(server: Arc<AtomicU32>, out: Out, pace: &'static AtomicU32) -> Self {
        let mut cable = Cable { incoming: VecDeque::new(), out: out.clone() };
        let mut config = Config::new(HardwareAddress::Ip);
        config.random_seed = RandomState::new().build_hasher().finish();
        let mut iface = Interface::new(config, &mut cable, Moment::ZERO);
        // it answers for every address on the internet
        let me = Ipv4Addr::new(10, 79, 79, 1);
        iface.update_ip_addrs(|a| {
            let _ = a.push(IpCidr::new(IpAddress::Ipv4(me), 32));
        });
        let _ = iface.routes_mut().add_default_ipv4_route(me);
        iface.set_any_ip(true);
        let asked = server.load(Relaxed);
        let way = crate::net::way_out(asked.into());
        Self { server, asked, out, cable, iface, sockets: SocketSet::new(vec![]), conns: vec![], flows: HashMap::new(), pings: Arc::default(), way, way_found: Instant::now(), began: Instant::now(), pace, budget: Budget { rate: 0, left: 0.0, at: Instant::now() } }
    }

    fn run(mut self, ear: UdpSocket, packets: Receiver<Vec<u8>>, rung: Arc<AtomicBool>) {
        let mut second = Instant::now();
        loop {
            let rate = self.pace.load(Relaxed);
            if rate != self.budget.rate {
                self.budget = Budget { rate, left: BURST, at: Instant::now() };
                self.conns.iter().for_each(|c| set_room(&c.line, if rate > 0 { GAME_ROOM } else { USUAL_ROOM }));
            }
            self.budget.refill();
            if second.elapsed().as_secs() >= 1 {
                second = Instant::now();
                self.flows.values_mut().for_each(|f| f.came = [0, f.came[0]]);
            }
            let open = self.budget.open();
            let now = Moment::from_micros(self.began.elapsed().as_micros() as i64);
            let idle = if self.conns.is_empty() && self.flows.is_empty() { 1000 } else { 200 };
            let wait = self.iface.poll_delay(now, &self.sockets).map_or(idle, |d| (d.total_micros().div_ceil(1000)).min(idle));
            let wait = if open { wait } else { wait.min(5) };
            let mut fds = vec![poll_fd(&ear, POLLRDNORM)];
            fds.extend(self.flows.values().map(|f| poll_fd(&f.line, if open || !f.heavy() { POLLRDNORM } else { 0 })));
            fds.extend(self.conns.iter().map(|c| {
                let events = match c.stage {
                    Stage::Dialling(_) => POLLWRNORM,
                    Stage::Failed => 0,
                    Stage::Open(h) => {
                        let s = self.sockets.get::<tcp::Socket>(h);
                        (if open && !c.server_done && s.can_send() { POLLRDNORM } else { 0 }) | if s.can_recv() { POLLWRNORM } else { 0 }
                    }
                };
                poll_fd(&c.line, events)
            }));
            if unsafe { WSAPoll(fds.as_mut_ptr(), fds.len() as u32, wait as i32) } < 0 {
                thread::sleep(Duration::from_millis(5));
            }
            let mut buf = [0; 2048];
            while ear.recv(&mut buf).is_ok() {}
            rung.store(false, Release);

            let (udp, tcp) = fds[1..].split_at(self.flows.len());
            for ((program, f), fd) in self.flows.iter_mut().zip(udp) {
                for _ in 0..if fd.revents != 0 { 64 } else { 0 } {
                    if f.heavy() && !self.budget.open() {
                        break;
                    }
                    match f.line.recv_from(&mut buf) {
                        Ok((n, SocketAddr::V4(from))) if n <= 1500 => {
                            f.used = Instant::now();
                            f.came[0] += n;
                            self.budget.spend(n);
                            (self.out)(&write_udp(from, *program, &buf[..n]));
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {} // an earlier packet found nobody
                        Err(_) => break,
                    }
                }
            }
            for (c, fd) in self.conns.iter_mut().zip(tcp) {
                if fd.revents == 0 {
                    continue;
                }
                match &mut c.stage {
                    Stage::Dialling(first) => {
                        let first = std::mem::take(first);
                        if fd.revents & (POLLERR | POLLHUP | POLLNVAL) != 0 {
                            c.stage = Stage::Failed; // nobody listens for it below, so the program is refused
                        } else {
                            let buffer = || tcp::SocketBuffer::new(vec![0; BUFFER]);
                            let mut s = tcp::Socket::new(buffer(), buffer());
                            s.set_nagle_enabled(false);
                            s.set_ack_delay(None);
                            s.set_keep_alive(Some(Span::from_secs(45)));
                            s.set_timeout(Some(Span::from_secs(120)));
                            let _ = s.listen(IpListenEndpoint { addr: Some(IpAddress::Ipv4(*c.to.ip())), port: c.to.port() });
                            c.stage = Stage::Open(self.sockets.add(s));
                        }
                        self.cable.incoming.push_back(first);
                        // one at a time, so that each first packet meets its own socket
                        self.iface.poll(now, &mut self.cable, &mut self.sockets);
                    }
                    Stage::Open(h) => {
                        let s = self.sockets.get_mut::<tcp::Socket>(*h);
                        while !c.server_done && s.can_send() && self.budget.open() {
                            let most = if self.budget.rate > 0 { 16 * 1024 } else { BUFFER };
                            let got = s.send(|b| {
                                let n = b.len().min(most);
                                let b = &mut b[..n];
                                let r = c.line.read(b);
                                (*r.as_ref().unwrap_or(&0), r)
                            });
                            match got {
                                Ok(Ok(0)) => {
                                    c.server_done = true;
                                    s.close();
                                }
                                Ok(Ok(n)) => self.budget.spend(n),
                                Ok(Err(e)) if e.kind() == io::ErrorKind::WouldBlock => break,
                                _ => {
                                    c.server_done = true;
                                    s.abort();
                                }
                            }
                        }
                    }
                    Stage::Failed => {}
                }
            }

            let server = self.server.load(Relaxed);
            if server != self.asked || self.way_found.elapsed() > Duration::from_secs(5) {
                (self.way_found, self.asked) = (Instant::now(), server);
                self.way = crate::net::way_out(server.into());
                self.flows.retain(|_, f| f.used.elapsed() < UDP_IDLE);
            }
            while let Ok(p) = packets.try_recv() {
                self.take(p);
            }
            let now = Moment::from_micros(self.began.elapsed().as_micros() as i64);
            self.iface.poll(now, &mut self.cable, &mut self.sockets);
            for c in &mut self.conns {
                let Stage::Open(h) = c.stage else { continue };
                let s = self.sockets.get_mut::<tcp::Socket>(h);
                while s.can_recv() {
                    let sent = s.recv(|b| {
                        let r = c.line.write(b);
                        (*r.as_ref().unwrap_or(&0), r)
                    });
                    match sent {
                        Ok(Ok(_)) => {}
                        Ok(Err(e)) if e.kind() == io::ErrorKind::WouldBlock => break,
                        _ => {
                            s.abort();
                            break;
                        }
                    }
                }
                if !c.program_done && !s.can_recv() && matches!(s.state(), State::CloseWait | State::LastAck | State::Closing | State::TimeWait) {
                    c.program_done = true;
                    let _ = c.line.shutdown(Shutdown::Write);
                }
            }
            self.iface.poll(now, &mut self.cable, &mut self.sockets);
            self.conns.retain(|c| match c.stage {
                Stage::Dialling(_) => true,
                Stage::Failed => false,
                Stage::Open(h) => {
                    let gone = matches!(self.sockets.get::<tcp::Socket>(h).state(), State::Closed | State::Listen);
                    if gone {
                        self.sockets.remove(h);
                    }
                    !gone
                }
            });
            if self.budget.rate > 0 && !self.conns.is_empty() {
                self.conns.rotate_left(1); // everybody gets a turn at being first
            }
        }
    }

    fn take(&mut self, p: Vec<u8>) {
        if p.len() < 20 || p[0] >> 4 != 4 {
            return;
        }
        let to = Ipv4Addr::new(p[16], p[17], p[18], p[19]);
        if to.is_multicast() || to.is_broadcast() || to.is_unspecified() {
            return;
        }
        match p[9] {
            1 => self.ping(p),
            6 => self.tcp(p),
            17 => self.udp(&p),
            _ => {}
        }
    }

    fn tcp(&mut self, p: Vec<u8>) {
        let head = (p[0] & 15) as usize * 4;
        let Some(t) = p.get(head..head + 20) else { return };
        let end = |ip: usize, port: usize| SocketAddrV4::new(Ipv4Addr::new(p[ip], p[ip + 1], p[ip + 2], p[ip + 3]), u16::from_be_bytes([t[port], t[port + 1]]));
        let (from, to, flags) = (end(12, 0), end(16, 2), t[13]);
        let (reset, first) = (flags & 4 != 0, flags & 0x12 == 2);
        if first || reset {
            let known = self.conns.iter().position(|c| c.from == from && c.to == to);
            match known.map(|i| (i, matches!(self.conns[i].stage, Stage::Dialling(_)))) {
                Some((i, true)) => {
                    if reset {
                        self.conns.swap_remove(i); // the program gave up waiting
                    }
                    return;
                }
                None if first && self.conns.len() < MAX_TCP => {
                    if let Some(line) = self.way.and_then(|way| dial(to, way, self.budget.rate > 0).ok()) {
                        self.conns.push(Conn { from, to, line, stage: Stage::Dialling(p), server_done: false, program_done: false });
                        return;
                    }
                }
                _ => {}
            }
        }
        self.cable.incoming.push_back(p);
    }

    fn udp(&mut self, p: &[u8]) {
        let (Some((from, to, data)), Some(way)) = (read_udp(p), self.way) else { return };
        if !self.flows.contains_key(&from) {
            if self.flows.len() >= MAX_UDP {
                let oldest = self.flows.iter().min_by_key(|f| f.1.used).map(|f| *f.0);
                oldest.map(|o| self.flows.remove(&o));
            }
            let Ok(line) = UdpSocket::bind("0.0.0.0:0") else { return };
            if line.set_nonblocking(true).is_err() || pin(&line, way).is_err() {
                return;
            }
            self.flows.insert(from, Flow { line, used: Instant::now(), came: [0; 2] });
        }
        let f = self.flows.get_mut(&from).unwrap();
        f.used = Instant::now();
        let _ = f.line.send_to(data, to);
    }

    fn ping(&mut self, mut p: Vec<u8>) {
        let head = (p[0] & 15) as usize * 4;
        if p.len() < head + 8 || p[head] != 8 || self.pings.load(Relaxed) >= MAX_PINGS {
            return;
        }
        let Some(way) = self.way else { return };
        let (out, pings) = (self.out.clone(), self.pings.clone());
        pings.fetch_add(1, Relaxed);
        thread::spawn(move || {
            let to = Ipv4Addr::new(p[16], p[17], p[18], p[19]);
            // the address of the normal adapter; Windows then sends from there
            let from = UdpSocket::bind("0.0.0.0:0").ok().filter(|s| pin(s, way).is_ok() && s.connect((to, 9)).is_ok()).and_then(|s| s.local_addr().ok());
            if let Some(SocketAddr::V4(from)) = from {
                if crate::net::ping_from(*from.ip(), to, 3000).is_some() {
                    let (a, b) = p[12..20].split_at_mut(4);
                    a.swap_with_slice(b);
                    (p[8], p[10], p[11]) = (64, 0, 0);
                    let sum = checksum(&[&p[..head]]);
                    p[10..12].copy_from_slice(&sum.to_be_bytes());
                    (p[head], p[head + 2], p[head + 3]) = (0, 0, 0);
                    let sum = checksum(&[&p[head..]]);
                    p[head + 2..head + 4].copy_from_slice(&sum.to_be_bytes());
                    out(&p);
                }
            }
            pings.fetch_sub(1, Relaxed);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, sync::mpsc};

    const PC: Ipv4Addr = Ipv4Addr::new(10, 79, 79, 2);

    /// A PC behind the tunnel: every connection sends its text, says it is done, and reads to the end.
    /// Gives back what came, or None when it was refused.
    fn visit(server: Ipv4Addr, jobs: Vec<(SocketAddrV4, Vec<u8>)>, limit: Duration) -> Vec<Option<Vec<u8>>> {
        visit_paced(server, jobs, limit, &PACE)
    }
    fn visit_paced(server: Ipv4Addr, jobs: Vec<(SocketAddrV4, Vec<u8>)>, limit: Duration, pace: &'static AtomicU32) -> Vec<Option<Vec<u8>>> {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let direct = start_paced(server, Arc::new(move |p: &[u8]| drop(tx.send(p.to_vec()))), pace).unwrap();
        let mut cable = Cable { incoming: VecDeque::new(), out: Arc::new(move |p: &[u8]| direct.give(p)) };
        let mut iface = Interface::new(Config::new(HardwareAddress::Ip), &mut cable, Moment::ZERO);
        iface.update_ip_addrs(|a| a.push(IpCidr::new(IpAddress::Ipv4(PC), 24)).unwrap());
        iface.routes_mut().add_default_ipv4_route(Ipv4Addr::new(10, 79, 79, 1)).unwrap();
        let mut set = SocketSet::new(vec![]);
        let mut all: Vec<_> = jobs
            .into_iter()
            .enumerate()
            .map(|(i, (to, text))| {
                let mut s = tcp::Socket::new(tcp::SocketBuffer::new(vec![0; 65535]), tcp::SocketBuffer::new(vec![0; 65535]));
                s.connect(iface.context(), (IpAddress::Ipv4(*to.ip()), to.port()), 40000 + i as u16).unwrap();
                (set.add(s), text, 0, Vec::new(), false, false) // sent, got, was open, finished
            })
            .collect();
        let began = Instant::now();
        while all.iter().any(|a| !a.5) && began.elapsed() < limit {
            if let Ok(p) = rx.recv_timeout(Duration::from_millis(1)) {
                cable.incoming.push_back(p);
                cable.incoming.extend(rx.try_iter());
            }
            let now = Moment::from_micros(began.elapsed().as_micros() as i64);
            iface.poll(now, &mut cable, &mut set);
            for (h, text, sent, got, opened, done) in &mut all {
                let s = set.get_mut::<tcp::Socket>(*h);
                *opened |= s.may_send();
                if s.can_send() && *sent < text.len() {
                    *sent += s.send_slice(&text[*sent..]).unwrap();
                    if *sent == text.len() {
                        s.close();
                    }
                }
                while s.can_recv() {
                    s.recv(|b| (b.len(), got.extend_from_slice(b))).unwrap();
                }
                *done |= matches!(s.state(), State::Closed | State::TimeWait);
            }
            iface.poll(now, &mut cable, &mut set);
        }
        println!("{} of {} finished in {:.2} s", all.iter().filter(|a| a.5).count(), all.len(), began.elapsed().as_secs_f32());
        all.into_iter().map(|a| (a.4 && a.5).then_some(a.3)).collect()
    }

    /// Echoes everything after the visitor is done sending, turned around.
    fn mirror() -> SocketAddrV4 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let SocketAddr::V4(addr) = l.local_addr().unwrap() else { unreachable!() };
        thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                thread::spawn(move || {
                    let mut all = Vec::new();
                    s.read_to_end(&mut all).unwrap();
                    all.reverse();
                    s.write_all(&all).unwrap();
                });
            }
        });
        addr
    }

    fn text(n: usize, seed: usize) -> Vec<u8> {
        (0..n).map(|i| ((i * 31 + seed * 7) ^ (i >> 8)) as u8).collect()
    }

    #[test]
    fn carries_big_and_many_connections() {
        let web = mirror();
        let mut jobs = vec![(web, text(20_000_000, 1))];
        jobs.extend((0..150).map(|i| (web, text(1 + i * 97, i))));
        let want: Vec<Vec<u8>> = jobs.iter().map(|j| j.1.iter().rev().copied().collect()).collect();
        let got = visit(Ipv4Addr::LOCALHOST, jobs, Duration::from_secs(40));
        let good = got.iter().zip(&want).filter(|(g, w)| g.as_ref() == Some(w)).count();
        assert_eq!(good, want.len());
    }

    /// While a game is open: everything still arrives whole, but evenly, and small pages do not wait for the big one.
    #[test]
    fn keeps_the_pace_during_a_game() {
        static GAME: AtomicU32 = AtomicU32::new(GAME_PACE);
        let web = mirror();
        let mut jobs = vec![(web, text(8_000_000, 1))];
        jobs.extend((0..40).map(|i| (web, text(1 + i * 97, i))));
        let want: Vec<Vec<u8>> = jobs.iter().map(|j| j.1.iter().rev().copied().collect()).collect();
        let began = Instant::now();
        let got = visit_paced(Ipv4Addr::LOCALHOST, jobs, Duration::from_secs(20), &GAME);
        let took = began.elapsed().as_secs_f32();
        assert!(got.iter().zip(&want).all(|(g, w)| g.as_ref() == Some(w)));
        assert!((1.9..6.0).contains(&took), "{took}"); // 8 MB at 4 MB/s
    }

    /// A download over UDP (QUIC) much faster than the pace: cut down to it, while a small conversation goes on.
    #[test]
    fn holds_back_heavy_udp_only() {
        static GAME: AtomicU32 = AtomicU32::new(GAME_PACE);
        let (big, small) = (UdpSocket::bind("127.0.0.1:0").unwrap(), UdpSocket::bind("127.0.0.1:0").unwrap());
        let at = |s: &UdpSocket| match s.local_addr().unwrap() { SocketAddr::V4(a) => a, _ => unreachable!() };
        let (big_at, small_at) = (at(&big), at(&small));
        thread::spawn(move || {
            let mut b = [0; 1300];
            let (_, to) = big.recv_from(&mut b).unwrap();
            let began = Instant::now();
            let mut sent = 0;
            while began.elapsed().as_secs() < 3 {
                while (sent as f32) < began.elapsed().as_secs_f32() * 16e6 {
                    let _ = big.send_to(&[1; 1300], to);
                    sent += 1300;
                }
                thread::sleep(Duration::from_millis(1));
            }
        });
        thread::spawn(move || {
            let mut b = [0; 100];
            while let Ok((n, from)) = small.recv_from(&mut b) {
                let _ = small.send_to(&b[..n], from);
            }
        });
        let (tx, rx) = mpsc::channel::<(Instant, Vec<u8>)>();
        let direct = start_paced(Ipv4Addr::LOCALHOST, Arc::new(move |p: &[u8]| drop(tx.send((Instant::now(), p.to_vec())))), &GAME).unwrap();
        direct.give(&write_udp(SocketAddrV4::new(PC, 1000), big_at, b"go"));
        thread::sleep(Duration::from_millis(700));
        let mut asked = vec![];
        for i in 0..40u32 {
            asked.push(Instant::now());
            direct.give(&write_udp(SocketAddrV4::new(PC, 2000), small_at, &i.to_be_bytes()));
            thread::sleep(Duration::from_millis(50));
        }
        let (mut bytes, mut waits) = (0, vec![]);
        for (when, p) in rx.try_iter() {
            let (from, _, d) = read_udp(&p).unwrap();
            if from == small_at {
                waits.push((when - asked[u32::from_be_bytes(d.try_into().unwrap()) as usize]).as_millis());
            } else if when > asked[0] {
                bytes += d.len();
            }
        }
        let rate = bytes as f32 / asked[0].elapsed().as_secs_f32();
        println!("heavy one at {:.1} MB/s of 16, small one {} of 40 back, slowest {:?} ms", rate / 1e6, waits.len(), waits.iter().max());
        assert!((2.5e6..5e6).contains(&rate));
        assert!(waits.len() == 40 && *waits.iter().max().unwrap() < 40);
    }

    #[test]
    fn refuses_when_the_server_does() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let got = visit(Ipv4Addr::LOCALHOST, vec![(SocketAddrV4::new(Ipv4Addr::LOCALHOST, free), b"x".to_vec())], Duration::from_secs(10));
        assert_eq!(got, [None]);
    }

    fn ask(server: Ipv4Addr, packet: Vec<u8>) -> Option<Vec<u8>> {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let direct = start(server, Arc::new(move |p: &[u8]| drop(tx.send(p.to_vec())))).unwrap();
        direct.give(&[0x45; 7]); // rubbish does no harm
        direct.give(&packet);
        rx.recv_timeout(Duration::from_secs(4)).ok()
    }

    #[test]
    fn carries_udp() {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let SocketAddr::V4(to) = s.local_addr().unwrap() else { unreachable!() };
        thread::spawn(move || {
            let mut b = [0; 100];
            let (n, from) = s.recv_from(&mut b).unwrap();
            s.send_to(&b[..n], from).unwrap();
        });
        let me = SocketAddrV4::new(PC, 5353);
        let back = ask(Ipv4Addr::LOCALHOST, write_udp(me, to, b"hello")).unwrap();
        assert_eq!(read_udp(&back).unwrap(), (to, me, &b"hello"[..]));
    }

    /// The real internet: run by hand with `--ignored`.
    #[test]
    #[ignore]
    fn reaches_the_internet() {
        let one = Ipv4Addr::new(1, 1, 1, 1);
        let got = visit(one, vec![(SocketAddrV4::new(one, 80), b"GET / HTTP/1.1\r\nHost: 1.1.1.1\r\nConnection: close\r\n\r\n".to_vec())], Duration::from_secs(15));
        assert!(got[0].as_ref().unwrap().starts_with(b"HTTP/1.1"));
        let question = b"\x12\x34\x01\0\0\x01\0\0\0\0\0\0\x07example\x03com\0\0\x01\0\x01";
        let me = SocketAddrV4::new(PC, 5353);
        let dns = ask(one, write_udp(me, SocketAddrV4::new(one, 53), question)).unwrap();
        assert_eq!(read_udp(&dns).unwrap().2[..2], [0x12, 0x34]);
        let mut ping = write_udp(me, SocketAddrV4::new(one, 0), &[7; 24]);
        ping[9] = 1;
        ping[20..28].copy_from_slice(&[8, 0, 0, 0, 0, 1, 0, 9]);
        let pong = ask(one, ping).unwrap();
        assert_eq!((pong[20], checksum(&[&pong[..20]]), checksum(&[&pong[20..]])), (0, 0, 0));
        assert_eq!((&pong[12..16], &pong[16..20], &pong[24..28]), (&[1, 1, 1, 1][..], &PC.octets()[..], &[0, 1, 0, 9][..]));
    }
}
