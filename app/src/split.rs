//! Games without fixed servers through the Google server, without the rest of the PC.
//!
//! FC 27 and most others rent servers anywhere, so the whole PC goes into the tunnel. But a small
//! VPS chokes on downloads: some providers freeze it several times a second once its share of processor time is used
//! up, and then every port jumps by 150 ms (measured 2026-12-22). So the tunnel of this PC ends here. The chosen game (games.rs) goes on to the
//! server through a second tunnel, over the packet duplicator; everything else takes the normal line (direct.rs).
use crate::{
    games,
    packets::{for_relay, read_udp},
};
use boringtun::{
    noise::{Tunn, TunnResult},
    x25519::{PublicKey, StaticSecret},
};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

/// Where WireGuard finds this file (keep in step with $SplitPort in windows/relay.ps1).
pub const PORT: u16 = 51907;
/// WireGuard says something every 25 seconds while it is connected.
const IDLE: Duration = Duration::from_secs(60);

pub struct Keys {
    /// The tunnel inside this PC: our private key, WireGuard's public one.
    pub app: [u8; 32],
    pub pc: [u8; 32],
    /// The tunnel to the server: this PC's private key, the server's public one.
    pub mine: [u8; 32],
    pub relay: [u8; 32],
}

type GetKeys = Box<dyn Fn() -> Result<Keys, String> + Send + Sync>;

struct Tunnels {
    inner: Tunn,
    outer: Tunn,
}

struct Split {
    local: UdpSocket,
    /// To the packet duplicator, which takes this for WireGuard.
    relay: UdpSocket,
    tunnels: Mutex<Option<Tunnels>>,
    wireguard: Mutex<Option<SocketAddr>>,
    active: Mutex<Instant>,
    direct: OnceLock<crate::direct::Direct>,
    get_keys: GetKeys,
    wake: mpsc::Sender<()>,
}

static RUNNING: Mutex<Option<Arc<Split>>> = Mutex::new(None);

/// Use this server from now on, with keys that are at hand already. The tunnel inside this PC stays as it is, so
/// WireGuard notices nothing and does not have to begin anew. `duplicator` is the packet copier's local port.
pub fn aim(duplicator: u16, server: Ipv4Addr, keys: Keys, get_keys: GetKeys) -> Result<(), String> {
    let known = RUNNING.lock().unwrap().clone();
    let split = match known {
        Some(s) => {
            s.point(duplicator, server).map_err(|_| "The app could not switch servers. Restart it and try again.")?;
            s
        }
        None => start(PORT, duplicator, server, get_keys).map_err(|_| "The app could not open a port. Restart the PC and try again.")?,
    };
    split.put(keys);
    Ok(())
}

/// Forget the tunnels. The server knows this PC by one key, so ours must be silent before WireGuard uses it itself.
pub fn close() {
    if let Some(s) = RUNNING.lock().unwrap().as_ref() {
        *s.tunnels.lock().unwrap() = None;
    }
}

/// Listen, and load the keys only when WireGuard is heard: the app was started again while connected.
pub fn start_quietly(duplicator: u16, server: Ipv4Addr, get_keys: GetKeys) {
    let known = RUNNING.lock().unwrap().clone();
    let _ = match known {
        Some(s) => s.point(duplicator, server),
        None => start(PORT, duplicator, server, get_keys).map(|_| ()),
    };
}

fn start(port: u16, duplicator: u16, server: Ipv4Addr, get_keys: GetKeys) -> io::Result<Arc<Split>> {
    let local = UdpSocket::bind(("127.0.0.1", port))?;
    let relay = UdpSocket::bind("127.0.0.1:0")?;
    relay.connect(("127.0.0.1", duplicator))?;
    let (wake, woken) = mpsc::channel();
    let split = Arc::new(Split {
        local,
        relay,
        tunnels: Mutex::default(),
        wireguard: Mutex::default(),
        active: Mutex::new(Instant::now()),
        direct: OnceLock::new(),
        get_keys,
        wake,
    });
    let s = split.clone();
    let _ = split.direct.set(crate::direct::start(server, Arc::new(move |p: &[u8]| s.to_pc(p)))?);
    let s = split.clone();
    thread::spawn(move || {
        crate::dup::go_first();
        let mut buf = [0; 2048];
        loop {
            match s.local.recv_from(&mut buf) {
                Ok((n, from)) => s.from_wireguard(&buf[..n], from),
                Err(_) => thread::sleep(Duration::from_millis(1)),
            }
        }
    });
    let s = split.clone();
    thread::spawn(move || {
        crate::dup::go_first();
        let mut buf = [0; 2048];
        loop {
            match s.relay.recv(&mut buf) {
                Ok(n) => s.from_relay(&buf[..n]),
                Err(_) => thread::sleep(Duration::from_millis(1)),
            }
        }
    });
    let s = split.clone();
    thread::spawn(move || {
        let mut out = [0; 2048];
        loop {
            if woken.recv_timeout(Duration::from_millis(250)).is_ok() {
                while woken.try_recv().is_ok() {}
                if s.load().is_err() {
                    thread::sleep(Duration::from_secs(3));
                }
            }
            let mut tunnels = s.tunnels.lock().unwrap();
            let Some(t) = tunnels.as_mut() else { continue };
            if s.active.lock().unwrap().elapsed() > IDLE {
                *tunnels = None; // disconnected
                continue;
            }
            // WireGuard's own clocks: new keys every two minutes, signs of life
            if let TunnResult::WriteToNetwork(p) = t.inner.update_timers(&mut out) {
                s.to_wireguard(p);
            }
            if let TunnResult::WriteToNetwork(p) = t.outer.update_timers(&mut out) {
                let _ = s.relay.send(p);
            }
        }
    });
    *RUNNING.lock().unwrap() = Some(split.clone());
    Ok(split)
}

impl Split {
    /// Use this server from now on (another one was chosen; the tunnel is down).
    fn point(&self, duplicator: u16, server: Ipv4Addr) -> io::Result<()> {
        if let Some(d) = self.direct.get() {
            d.around(server);
        }
        self.relay.connect(("127.0.0.1", duplicator))
    }

    fn load(&self) -> Result<(), String> {
        if self.tunnels.lock().unwrap().is_some() {
            return Ok(());
        }
        self.put((self.get_keys)()?);
        Ok(())
    }

    fn put(&self, k: Keys) {
        let tunnel = |mine: [u8; 32], theirs: [u8; 32], alive, index| Tunn::new(StaticSecret::from(mine), PublicKey::from(theirs), None, alive, index, None);
        *self.active.lock().unwrap() = Instant::now();
        let mut now = self.tunnels.lock().unwrap();
        let inner = now.take().map_or_else(|| tunnel(k.app, k.pc, None, 1), |t| t.inner);
        *now = Some(Tunnels { inner, outer: tunnel(k.mine, k.relay, Some(25), 2) });
    }

    fn to_wireguard(&self, p: &[u8]) {
        if let Some(to) = *self.wireguard.lock().unwrap() {
            let _ = self.local.send_to(p, to);
        }
    }

    /// A whole packet for a program on this PC.
    fn to_pc(&self, packet: &[u8]) {
        let mut out = [0; 2048];
        if let Some(t) = self.tunnels.lock().unwrap().as_mut() {
            if let TunnResult::WriteToNetwork(p) = t.inner.encapsulate(packet, &mut out) {
                self.to_wireguard(p);
            }
        }
    }

    fn from_wireguard(&self, d: &[u8], from: SocketAddr) {
        *self.wireguard.lock().unwrap() = Some(from);
        *self.active.lock().unwrap() = Instant::now();
        let (mut out, mut more) = ([0; 2048], [0; 2048]);
        let mut tunnels = self.tunnels.lock().unwrap();
        let Some(t) = tunnels.as_mut() else {
            let _ = self.wake.send(());
            return;
        };
        let mut input = d;
        loop {
            match t.inner.decapsulate(Some(from.ip()), input, &mut out) {
                TunnResult::WriteToNetwork(p) => {
                    self.to_wireguard(p);
                    input = &[]; // there may be more waiting
                    // greet the server too, so a game does not have to wait for it
                    if t.outer.time_since_last_handshake().is_none() {
                        if let TunnResult::WriteToNetwork(p) = t.outer.format_handshake_initiation(&mut more, false) {
                            let _ = self.relay.send(p);
                        }
                    }
                }
                TunnResult::WriteToTunnelV4(p, _) => {
                    if !for_server(p) {
                        if let Some(d) = self.direct.get() {
                            d.give(p);
                        }
                        return;
                    }
                    if let Some((from, to, _)) = read_udp(p) {
                        games::sent(from.port(), to);
                    }
                    if let TunnResult::WriteToNetwork(p) = t.outer.encapsulate(p, &mut more) {
                        let _ = self.relay.send(p);
                    }
                    return;
                }
                _ => return,
            }
        }
    }

    fn from_relay(&self, d: &[u8]) {
        let (mut out, mut more) = ([0; 2048], [0; 2048]);
        let mut tunnels = self.tunnels.lock().unwrap();
        let Some(t) = tunnels.as_mut() else { return };
        let mut input = d;
        loop {
            match t.outer.decapsulate(None, input, &mut out) {
                TunnResult::WriteToNetwork(p) => {
                    let _ = self.relay.send(p);
                    input = &[];
                }
                TunnResult::WriteToTunnelV4(p, _) => {
                    if let Some((from, _, _)) = read_udp(p) {
                        games::received(from);
                    }
                    if let TunnResult::WriteToNetwork(p) = t.inner.encapsulate(p, &mut more) {
                        self.to_wireguard(p);
                    }
                    return;
                }
                _ => return,
            }
        }
    }
}

/// What the chosen game sends, in pieces or whole.
fn for_server(p: &[u8]) -> bool {
    if p.len() >= 20 && p[9] == 1 {
        // our own ping to the match server has to take the road the game takes
        return games::to_time().is_some_and(|ip| ip.octets() == p[16..20]);
    }
    let piece = p.len() >= 20 && p[9] == 17 && u16::from_be_bytes([p[6], p[7]]) & 0x3fff != 0;
    piece || read_udp(p).is_some_and(|(from, to, _)| for_relay(&to) && games::carries(from.port()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packets::write_udp;
    use std::{net::SocketAddrV4, sync::atomic::{AtomicUsize, Ordering::Relaxed}};

    fn public(k: [u8; 32]) -> [u8; 32] {
        PublicKey::from(&StaticSecret::from(k)).to_bytes()
    }
    fn tunn(mine: [u8; 32], theirs: [u8; 32]) -> Tunn {
        Tunn::new(StaticSecret::from(mine), PublicKey::from(public(theirs)), None, None, 9, None)
    }

    /// Another server is chosen while a thread waits for the old one.
    #[test]
    fn can_be_pointed_at_another_server() {
        let (old, new) = (UdpSocket::bind("127.0.0.1:0").unwrap(), UdpSocket::bind("127.0.0.1:0").unwrap());
        let port = |s: &UdpSocket| s.local_addr().unwrap().port();
        let free = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (woken, heard) = mpsc::channel();
        let keys: GetKeys = Box::new(move || {
            let _ = woken.send(());
            Err("no keys in this test".into())
        });
        let split = start(free, port(&old), Ipv4Addr::new(192, 0, 2, 1), keys).unwrap();
        thread::sleep(Duration::from_millis(100));
        split.point(port(&new), Ipv4Addr::new(192, 0, 2, 2)).unwrap();
        split.relay.send(b"hello").unwrap();
        let mut b = [0; 16];
        new.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let (n, from) = new.recv_from(&mut b).unwrap();
        assert_eq!(&b[..n], b"hello");
        old.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        assert!(old.recv_from(&mut b).is_err());
        // and the waiting thread hears the new one: take a second socket the same way
        let ear = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        ear.connect(("127.0.0.1", port(&old))).unwrap();
        ear.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let e = ear.clone();
        let waiting = thread::spawn(move || { let mut b = [0; 16]; e.recv(&mut b).map(|n| b[..n].to_vec()) });
        thread::sleep(Duration::from_millis(100));
        ear.connect(("127.0.0.1", port(&new))).unwrap();
        new.send_to(b"answer", ear.local_addr().unwrap()).unwrap();
        assert_eq!(waiting.join().unwrap().unwrap(), b"answer");
        drop((heard, from));
    }

    /// WireGuard on one side; on the other a server that answers every packet, and a web server beside it.
    #[test]
    fn games_to_the_server_and_the_rest_past_it() {
        let _one = games::tests::ONE.lock().unwrap_or_else(|e| e.into_inner());
        games::choose("all", true);
        let (app, pc, mine, server) = ([1u8; 32], [2u8; 32], [3u8; 32], [4u8; 32]);
        let relay = UdpSocket::bind("127.0.0.1:0").unwrap();
        let duplicator = relay.local_addr().unwrap().port();
        let through = Arc::new(AtomicUsize::new(0));
        let count = through.clone();
        thread::spawn(move || {
            let (mut t, mut buf, mut out, mut back) = (tunn(server, mine), [0; 2048], [0; 2048], [0; 2048]);
            while let Ok((n, from)) = relay.recv_from(&mut buf) {
                let mut input = &buf[..n];
                loop {
                    match t.decapsulate(None, input, &mut out) {
                        TunnResult::WriteToNetwork(p) => {
                            relay.send_to(p, from).unwrap();
                            input = &[];
                        }
                        TunnResult::WriteToTunnelV4(p, _) => {
                            count.fetch_add(1, Relaxed);
                            let (a, b, data) = read_udp(p).unwrap();
                            if let TunnResult::WriteToNetwork(p) = t.encapsulate(&write_udp(b, a, data), &mut back) {
                                relay.send_to(p, from).unwrap();
                            }
                            break;
                        }
                        _ => break,
                    }
                }
            }
        });
        let web = UdpSocket::bind("127.0.0.7:443").unwrap();
        thread::spawn(move || {
            let mut b = [0; 1500];
            while let Ok((n, from)) = web.recv_from(&mut b) {
                web.send_to(&b[..n], from).unwrap();
            }
        });

        let port = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let keys = move || Ok(Keys { app, pc: public(pc), mine, relay: public(server) });
        // keys are not loaded yet: the first packet has to bring that about, as after a restart of the app
        start(port, duplicator, Ipv4Addr::LOCALHOST, Box::new(keys)).unwrap();
        let wg = UdpSocket::bind("127.0.0.1:0").unwrap();
        wg.connect(("127.0.0.1", port)).unwrap();
        wg.set_read_timeout(Some(Duration::from_millis(15))).unwrap();
        let (mut t, mut out, mut buf) = (tunn(pc, app), [0; 2048], [0; 2048]);
        let me = SocketAddrV4::new(Ipv4Addr::new(10, 79, 80, 2), 50000);
        let game = SocketAddrV4::new(Ipv4Addr::new(9, 9, 9, 9), 7000);
        let page = SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 7), 443);
        let began = Instant::now();
        while t.time_since_last_handshake().is_none() && began.elapsed() < Duration::from_secs(5) {
            if let TunnResult::WriteToNetwork(p) = t.format_handshake_initiation(&mut out, true) {
                wg.send(p).unwrap();
            }
            if let Ok(n) = wg.recv(&mut buf) {
                if let TunnResult::WriteToNetwork(p) = t.decapsulate(None, &buf[..n], &mut out) {
                    wg.send(p).unwrap();
                }
            }
        }
        thread::sleep(Duration::from_millis(100));
        let (mut games, mut pages) = (0, 0);
        for i in 0..200u32 {
            let to = if i % 2 == 0 { game } else { page };
            let mut data = i.to_be_bytes().to_vec();
            data.resize(if i % 40 < 2 { 1372 } else { 60 }, 5);
            if let TunnResult::WriteToNetwork(p) = t.encapsulate(&write_udp(me, to, &data), &mut out) {
                wg.send(p).unwrap();
            }
            while let Ok(n) = wg.recv(&mut buf) {
                if let TunnResult::WriteToTunnelV4(p, _) = t.decapsulate(None, &buf[..n], &mut out) {
                    let (from, to, d) = read_udp(p).unwrap();
                    assert_eq!((to, d), (me, &data[..]));
                    if from == game { games += 1 } else { pages += 1 }
                    break;
                }
            }
        }
        println!("back: {games} of 100 game packets, {pages} of 100 others; the server saw {}", through.load(Relaxed));
        assert!(games >= 99 && pages >= 99);
        assert_eq!(through.load(Relaxed), 100); // none of the others
        close();
        games::choose("lol", true);
        assert!(RUNNING.lock().unwrap().as_ref().unwrap().tunnels.lock().unwrap().is_none());
    }

    /// Only the chosen game goes to the server; so does our ping to its match server, and no other ping.
    #[test]
    fn picks_the_game_by_its_program() {
        let _one = games::tests::ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mine = UdpSocket::bind("0.0.0.0:0").unwrap(); // this test program: not a game
        thread::sleep(Duration::from_millis(60)); // another test may just have looked; there is a pause between two looks
        let from = SocketAddrV4::new(Ipv4Addr::new(10, 79, 80, 2), mine.local_addr().unwrap().port());
        let p = write_udp(from, "9.9.9.9:7000".parse().unwrap(), b"x");
        let answers = ["lol", "all", "fc", "auto"].map(|g| {
            games::choose(g, true);
            for_server(&p)
        });
        games::choose("lol", true);
        assert_eq!(answers, [true, true, false, false]);
        let mut ping = vec![0u8; 28];
        (ping[0], ping[9], ping[20]) = (0x45, 1, 8);
        ping[16..20].copy_from_slice(&[9, 9, 9, 9]);
        assert!(!for_server(&ping));
    }
}
