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

/// Cities where many European game servers are; the first one is the default (League EUW is there).
pub const TARGETS: [&str; 5] = ["Amsterdam", "Frankfurt", "London", "Paris", "Madrid"];

/// Where the data centres and targets are: latitude, longitude.
fn location(city: &str) -> (f64, f64) {
    match city {
        "Netherlands" => (53.4, 6.8), // Eemshaven
        "Belgium" => (50.5, 3.9),     // St. Ghislain
        "Frankfurt" => (50.1, 8.7),
        "London" => (51.5, -0.1),
        "Paris" => (48.9, 2.4),
        "Milan" => (45.5, 9.2),
        "Madrid" => (40.4, -3.7),
        "Marseille" => (43.3, 5.4),
        "Spain" => (41.6, -0.9), // Aragon
        "Nuremberg" => (49.5, 11.1),
        "Falkenstein" => (50.5, 12.4),
        "Helsinki" => (60.2, 24.9),
        "Gravelines" => (51.0, 2.1),
        _ => (52.4, 4.9), // Amsterdam
    }
}

/// Rough round trip between two cities in ms: 1, plus 2 for every 100 km.
fn round_trip(a: &str, b: &str) -> u32 {
    let ((la, oa), (lb, ob)) = (location(a), location(b));
    let (la, lb, o) = (la.to_radians(), lb.to_radians(), (oa - ob).to_radians());
    let km = 6371.0 * (la.sin() * lb.sin() + la.cos() * lb.cos() * o.cos()).clamp(-1.0, 1.0).acos();
    (1.0 + km * 0.02).round() as u32
}

/// provider, city, a server there
const PLACES: &[(&str, &str, &str)] = &[
    ("Google Cloud", "Netherlands", "run.europe-west4.rep.googleapis.com"),
    ("Google Cloud", "Belgium", "run.europe-west1.rep.googleapis.com"),
    ("Google Cloud", "Frankfurt", "run.europe-west3.rep.googleapis.com"),
    ("Google Cloud", "London", "run.europe-west2.rep.googleapis.com"),
    ("Google Cloud", "Paris", "run.europe-west9.rep.googleapis.com"),
    ("Google Cloud", "Milan", "run.europe-west8.rep.googleapis.com"),
    ("Google Cloud", "Madrid", "run.europe-southwest1.rep.googleapis.com"),
    ("Oracle Cloud", "Amsterdam", "objectstorage.eu-amsterdam-1.oraclecloud.com"),
    ("Oracle Cloud", "Frankfurt", "objectstorage.eu-frankfurt-1.oraclecloud.com"),
    ("Oracle Cloud", "London", "objectstorage.uk-london-1.oraclecloud.com"),
    ("Oracle Cloud", "Paris", "objectstorage.eu-paris-1.oraclecloud.com"),
    ("Oracle Cloud", "Milan", "objectstorage.eu-milan-1.oraclecloud.com"),
    ("Oracle Cloud", "Marseille", "objectstorage.eu-marseille-1.oraclecloud.com"),
    ("Oracle Cloud", "Madrid", "objectstorage.eu-madrid-1.oraclecloud.com"),
    ("AWS", "Frankfurt", "ec2.eu-central-1.amazonaws.com"),
    ("AWS", "London", "ec2.eu-west-2.amazonaws.com"),
    ("AWS", "Paris", "ec2.eu-west-3.amazonaws.com"),
    ("AWS", "Milan", "ec2.eu-south-1.amazonaws.com"),
    ("AWS", "Spain", "ec2.eu-south-2.amazonaws.com"),
    ("Hetzner", "Nuremberg", "nbg1-speed.hetzner.com"),
    ("Hetzner", "Falkenstein", "fsn1-speed.hetzner.com"),
    ("Hetzner", "Helsinki", "hel1-speed.hetzner.com"),
    ("OVH", "Gravelines", "gra.proof.ovh.net"),
    ("OVH", "Frankfurt", "s3.de.io.cloud.ovh.net"),
    ("Vultr", "Amsterdam", "ams-nl-ping.vultr.com"),
    ("Vultr", "Frankfurt", "fra-de-ping.vultr.com"),
    ("Vultr", "London", "lon-gb-ping.vultr.com"),
    ("Vultr", "Paris", "par-fr-ping.vultr.com"),
    ("Vultr", "Madrid", "mad-es-ping.vultr.com"),
    ("DigitalOcean", "Amsterdam", "ams3.digitaloceanspaces.com"),
    ("DigitalOcean", "Frankfurt", "fra1.digitaloceanspaces.com"),
    ("DigitalOcean", "London", "lon1.digitaloceanspaces.com"),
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
}

impl Place {
    /// Rough round trip from there to the game servers.
    pub fn onward(&self, target: &str) -> u32 {
        round_trip(self.city, target)
    }
    pub fn total(&self, target: &str) -> u32 {
        self.ping + self.onward(target)
    }
    /// Lost packets count as delay. The relay repairs most loss, so they do not count for much.
    fn score(&self, target: &str) -> u32 {
        self.total(target) + self.loss
    }
}

/// None when nothing (or almost nothing) got through.
fn judge(provider: &'static str, city: &'static str, tries: &[Option<u32>]) -> Option<Place> {
    let mut ok: Vec<u32> = tries.iter().flatten().copied().collect();
    ok.sort_unstable();
    (ok.len() >= 3).then(|| Place { provider, city, ping: ok[ok.len() / 4], typical: ok[ok.len() / 2], loss: (100 * (tries.len() - ok.len()) / tries.len()) as u32 })
}

/// Best first, for a game whose servers are in this city.
pub fn rank(list: &[Place], target: &str) -> Vec<Place> {
    let mut list = list.to_vec();
    list.sort_by_key(|p| p.score(target));
    list
}

fn time_one(to: &SocketAddr) -> Option<u32> {
    let t = Instant::now();
    TcpStream::connect_timeout(to, LOST).ok()?;
    Some(t.elapsed().as_millis() as u32)
}

/// Test every place at the same time. Takes about 15 seconds.
pub fn test() -> Vec<Place> {
    let jobs: Vec<_> = PLACES
        .iter()
        .enumerate()
        .map(|(i, &(provider, city, host))| {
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
                judge(provider, city, &tries)
            })
        })
        .collect();
    jobs.into_iter().filter_map(|j| j.join().ok().flatten()).collect()
}

/// The normal route: an ordinary connection to the city of the game servers.
pub fn normal(list: &[Place], target: &str) -> Option<u32> {
    list.iter().find(|p| p.provider == "Vultr" && p.city == target).map(|p| p.typical)
}

/// What a ranked result means, and whether a VPS is worth it right now.
pub fn advice(list: &[Place], target: &str) -> (String, bool) {
    let Some(best) = list.first() else { return ("Nothing answered. Check your internet connection and try again.".into(), false) };
    let (name, total) = (format!("{} {}", best.provider, best.city), best.total(target));
    match normal(list, target) {
        Some(n) if total + 20 < n => (format!("Best place now: {name}. About {total} ms to the game, instead of {n} ms."), true),
        Some(n) => (format!("Your normal route to {target} is fine right now ({n} ms), so this cannot show the best place yet. Run it again when you lag."), false),
        None => (format!("Best place now: {name}. Your normal route to {target} did not answer."), true),
    }
}

// Run on its own with:  rustc --edition 2024 --test app/src/places.rs
#[cfg(test)]
mod tests {
    use super::*;

    fn place(p: &'static str, c: &'static str, fast: u32, slow: u32, lost: usize) -> Place {
        let tries: Vec<_> = (0..12).map(|i| if i < lost { None } else if i % 2 == 0 { Some(fast) } else { Some(slow) }).collect();
        judge(p, c, &tries).unwrap()
    }

    fn evening() -> Vec<Place> {
        vec![
            place("Vultr", "Amsterdam", 235, 250, 2),
            place("Vultr", "Madrid", 225, 240, 2),
            place("Google Cloud", "Madrid", 38, 50, 0),
            place("Google Cloud", "Belgium", 40, 180, 0),
            place("Hetzner", "Nuremberg", 230, 260, 1),
        ]
    }

    #[test]
    fn picks_the_fast_route_when_the_rest_is_jammed() {
        let best = rank(&evening(), "Amsterdam");
        assert_eq!((best[0].provider, best[0].city, best[0].ping), ("Google Cloud", "Belgium", 40));
        let (text, worth) = advice(&best, "Amsterdam");
        assert!(worth && text.contains("Google Cloud Belgium"), "{text}");
    }

    #[test]
    fn another_game_can_need_another_place() {
        let best = rank(&evening(), "Madrid");
        assert_eq!((best[0].provider, best[0].city), ("Google Cloud", "Madrid"));
        assert!(advice(&best, "Madrid").1);
    }

    #[test]
    fn distances_make_sense_and_every_target_has_a_normal_route() {
        assert_eq!(round_trip("Paris", "Paris"), 1);
        assert!((6..=10).contains(&round_trip("Frankfurt", "Amsterdam")));
        assert!((25..=35).contains(&round_trip("Madrid", "Amsterdam")));
        for t in TARGETS {
            assert!(PLACES.iter().any(|p| p.0 == "Vultr" && p.1 == t), "{t}");
        }
        for p in PLACES {
            assert!(p.1 == "Amsterdam" || location(p.1) != location("Amsterdam"), "no location for {}", p.1);
        }
    }

    #[test]
    fn does_not_sell_a_vps_when_nothing_is_wrong() {
        let day = rank(&[place("Vultr", "Amsterdam", 47, 51, 0), place("AWS", "Paris", 30, 31, 0)], "Amsterdam");
        assert!(!advice(&day, "Amsterdam").1);
        assert!(!advice(&[], "Amsterdam").1);
        assert!(judge("x", "y", &[None, None, Some(5), None]).is_none());
    }

    #[test]
    #[ignore = "uses the internet"]
    fn live() {
        let list = test();
        for t in TARGETS {
            let l = rank(&list, t);
            println!("{t:10} 1. {} {} ~{} ms  2. {} {}  / {}", l[0].provider, l[0].city, l[0].total(t), l[1].provider, l[1].city, advice(&l, t).0);
        }
        assert!(list.len() > 25);
    }
}
