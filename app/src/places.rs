//! "Where should I get a VPS?" Times a public server in each provider's data centres from this PC.
//!
//! Only the time to open a connection is measured (one round trip); nothing is downloaded. Every try
//! uses a new port, so it may take another of the provider's links, just like the relay does later.
use std::{
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    thread,
    time::{Duration, Instant},
};

const TRIES: usize = 12;
const GAP: Duration = Duration::from_millis(700);
/// Windows repeats a lost connection request after 1 s or later, so slower than this means "lost".
const LOST: Duration = Duration::from_millis(950);

/// provider, city, rough round trip from there to the EUW servers in Amsterdam (ms), a server there
const PLACES: &[(&str, &str, u32, &str)] = &[
    ("Google Cloud", "Netherlands", 4, "run.europe-west4.rep.googleapis.com"),
    ("Google Cloud", "Belgium", 5, "run.europe-west1.rep.googleapis.com"),
    ("Google Cloud", "Frankfurt", 8, "run.europe-west3.rep.googleapis.com"),
    ("Google Cloud", "London", 8, "run.europe-west2.rep.googleapis.com"),
    ("Google Cloud", "Paris", 11, "run.europe-west9.rep.googleapis.com"),
    ("Google Cloud", "Milan", 18, "run.europe-west8.rep.googleapis.com"),
    ("Google Cloud", "Madrid", 28, "run.europe-southwest1.rep.googleapis.com"),
    ("Oracle Cloud", "Amsterdam", 1, "objectstorage.eu-amsterdam-1.oraclecloud.com"),
    ("Oracle Cloud", "Frankfurt", 8, "objectstorage.eu-frankfurt-1.oraclecloud.com"),
    ("Oracle Cloud", "London", 8, "objectstorage.uk-london-1.oraclecloud.com"),
    ("Oracle Cloud", "Paris", 11, "objectstorage.eu-paris-1.oraclecloud.com"),
    ("Oracle Cloud", "Milan", 18, "objectstorage.eu-milan-1.oraclecloud.com"),
    ("Oracle Cloud", "Marseille", 20, "objectstorage.eu-marseille-1.oraclecloud.com"),
    ("Oracle Cloud", "Madrid", 28, "objectstorage.eu-madrid-1.oraclecloud.com"),
    ("AWS", "Frankfurt", 8, "ec2.eu-central-1.amazonaws.com"),
    ("AWS", "London", 8, "ec2.eu-west-2.amazonaws.com"),
    ("AWS", "Paris", 11, "ec2.eu-west-3.amazonaws.com"),
    ("AWS", "Milan", 18, "ec2.eu-south-1.amazonaws.com"),
    ("AWS", "Spain", 28, "ec2.eu-south-2.amazonaws.com"),
    ("Hetzner", "Nuremberg", 12, "nbg1-speed.hetzner.com"),
    ("Hetzner", "Falkenstein", 13, "fsn1-speed.hetzner.com"),
    ("Hetzner", "Helsinki", 28, "hel1-speed.hetzner.com"),
    ("OVH", "Gravelines", 6, "gra.proof.ovh.net"),
    ("OVH", "Frankfurt", 8, "s3.de.io.cloud.ovh.net"),
    ("Vultr", "Amsterdam", 1, "ams-nl-ping.vultr.com"),
    ("Vultr", "Frankfurt", 8, "fra-de-ping.vultr.com"),
    ("Vultr", "London", 8, "lon-gb-ping.vultr.com"),
    ("Vultr", "Paris", 11, "par-fr-ping.vultr.com"),
    ("Vultr", "Madrid", 28, "mad-es-ping.vultr.com"),
    ("DigitalOcean", "Amsterdam", 1, "ams3.digitaloceanspaces.com"),
    ("DigitalOcean", "Frankfurt", 8, "fra1.digitaloceanspaces.com"),
    ("DigitalOcean", "London", 8, "lon1.digitaloceanspaces.com"),
];

#[derive(Clone, Debug)]
pub struct Place {
    pub provider: &'static str,
    pub city: &'static str,
    /// Ping the relay would use: it picks the fastest ports, so the fast end of the tries.
    pub ping: u32,
    /// What one ordinary connection gets: the middle of the tries.
    pub typical: u32,
    /// Share of tries that were lost, in percent.
    pub loss: u32,
    /// Rough round trip from there to the game servers.
    pub onward: u32,
}

impl Place {
    pub fn total(&self) -> u32 {
        self.ping + self.onward
    }
    /// Lost packets count as delay. The relay repairs most loss, so they do not count for much.
    fn score(&self) -> u32 {
        self.total() + self.loss
    }
}

/// None when nothing (or almost nothing) got through.
fn judge(provider: &'static str, city: &'static str, onward: u32, tries: &[Option<u32>]) -> Option<Place> {
    let mut ok: Vec<u32> = tries.iter().flatten().copied().collect();
    ok.sort_unstable();
    (ok.len() >= 3).then(|| Place { provider, city, ping: ok[ok.len() / 4], typical: ok[ok.len() / 2], loss: (100 * (tries.len() - ok.len()) / tries.len()) as u32, onward })
}

fn rank(mut list: Vec<Place>) -> Vec<Place> {
    list.sort_by_key(|p| p.score());
    list
}

fn time_one(to: &SocketAddr) -> Option<u32> {
    let t = Instant::now();
    TcpStream::connect_timeout(to, LOST).ok()?;
    Some(t.elapsed().as_millis() as u32)
}

/// Test every place at the same time, best first. Takes about 15 seconds.
pub fn test() -> Vec<Place> {
    let jobs: Vec<_> = PLACES
        .iter()
        .enumerate()
        .map(|(i, &(provider, city, onward, host))| {
            thread::spawn(move || {
                let to = (host, 443).to_socket_addrs().ok()?.find(|a| a.is_ipv4())?;
                // spread out, so the tests do not disturb each other
                thread::sleep(GAP * i as u32 / PLACES.len() as u32);
                let tries: Vec<_> = (0..TRIES)
                    .map(|_| {
                        let r = time_one(&to);
                        thread::sleep(GAP);
                        r
                    })
                    .collect();
                judge(provider, city, onward, &tries)
            })
        })
        .collect();
    rank(jobs.into_iter().filter_map(|j| j.join().ok().flatten()).collect())
}

/// The normal route: an ordinary connection to Amsterdam, where the EUW servers are.
pub fn normal(list: &[Place]) -> Option<u32> {
    list.iter().find(|p| p.provider == "Vultr" && p.city == "Amsterdam").map(|p| p.typical)
}

/// What the result means, and whether a VPS is worth it right now.
pub fn advice(list: &[Place]) -> (String, bool) {
    let Some(best) = list.first() else { return ("Nothing answered. Check your internet connection and try again.".into(), false) };
    let name = format!("{} {}", best.provider, best.city);
    match normal(list) {
        Some(n) if best.total() + 20 < n => (format!("Best place now: {name}. About {} ms to the game, instead of {n} ms.", best.total()), true),
        Some(n) => (format!("Your normal route is fine right now ({n} ms), so this cannot show the best place yet. Run it again when you lag."), false),
        None => (format!("Best place now: {name}. Your normal route to Amsterdam did not answer."), true),
    }
}

// Run on its own with:  rustc --edition 2024 --test app/src/places.rs
#[cfg(test)]
mod tests {
    use super::*;

    fn place(p: &'static str, c: &'static str, onward: u32, fast: u32, slow: u32, lost: usize) -> Place {
        let tries: Vec<_> = (0..12).map(|i| if i < lost { None } else if i % 2 == 0 { Some(fast) } else { Some(slow) }).collect();
        judge(p, c, onward, &tries).unwrap()
    }

    #[test]
    fn picks_the_fast_route_when_the_rest_is_jammed() {
        let evening = rank(vec![
            place("Vultr", "Amsterdam", 1, 235, 250, 2),
            place("Google Cloud", "Madrid", 28, 38, 50, 0),
            place("Google Cloud", "Belgium", 5, 40, 180, 0),
            place("Hetzner", "Nuremberg", 12, 230, 260, 1),
        ]);
        assert_eq!((evening[0].provider, evening[0].city, evening[0].ping), ("Google Cloud", "Belgium", 40));
        let (text, worth) = advice(&evening);
        assert!(worth && text.contains("Google Cloud Belgium") && text.contains("45 ms"), "{text}");
    }

    #[test]
    fn does_not_sell_a_vps_when_nothing_is_wrong() {
        let day = rank(vec![place("Vultr", "Amsterdam", 1, 47, 51, 0), place("AWS", "Paris", 11, 30, 31, 0)]);
        assert!(!advice(&day).1);
        assert!(!advice(&[]).1);
        assert!(judge("x", "y", 1, &[None, None, Some(5), None]).is_none());
    }

    #[test]
    #[ignore = "uses the internet"]
    fn live() {
        let t = Instant::now();
        let list = test();
        for p in &list {
            println!("{:13} {:12} ping {:3} typical {:3} loss {:2}% total ~{}", p.provider, p.city, p.ping, p.typical, p.loss, p.total());
        }
        println!("{} places in {:.0} s. {}", list.len(), t.elapsed().as_secs_f32(), advice(&list).0);
        assert!(list.len() > 25);
    }
}
