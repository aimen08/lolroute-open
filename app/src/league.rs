//! The ping League itself shows. The app can only time the way to the relay; the rest of the way (relay to the
//! game server and League's own share) is learned from the network log League writes during every match.
//! Only that text file is read. The game itself is never touched.
use std::{
    collections::VecDeque,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// The normal line, on top of the ping to Amsterdam, until the first match without a relay: League showed 68
/// with 40 to Amsterdam on 2026-12-23.
pub const NORMAL: f32 = 28.0;
/// A difference outside of this is not the rest of the way (e.g. League was not going through the relay).
const POSSIBLE: std::ops::RangeInclusive<f32> = -5.0..=60.0;
/// League's number is an average that takes about 30 seconds to settle after connecting in the middle of a
/// match. It only counts once two in a row are this close together.
const SETTLED: f32 = 12.0;
/// A match is only remembered after this many good numbers (one comes every 10 seconds, so about 3 minutes)...
const ENOUGH: usize = 18;
/// ...when at least this share of its numbers was good, and most of them were this close together.
const GOOD: f32 = 0.75;
const STEADY: f32 = 12.0;
/// The same for a relay, which may be close to here and far from the game.
const POSSIBLE_NEAR: std::ops::RangeInclusive<f32> = -5.0..=120.0;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Source {
    /// Not known for this relay yet: the ping to the relay is all there is.
    #[default]
    Unknown,
    Guess,
    /// Learned from an earlier match.
    Learned,
    /// League's own numbers are coming in right now.
    Live,
}

pub struct Tracker {
    logs: PathBuf,
    saved: PathBuf,
    /// Which relay this is about.
    pub relay: String,
    rest: f32,
    /// What long, steady matches showed, and where that came from. Kept for the next start.
    kept: (f32, Source),
    /// The rest of the way at every good number of this match, and how many numbers there were on this road.
    seen: Vec<f32>,
    rows: usize,
    possible: std::ops::RangeInclusive<f32>,
    pub source: Source,
    file: Option<PathBuf>,
    /// Start of the last line read, in ms of game time.
    at: u64,
    /// Ping to the relay, one a second: since the match began.
    mine: VecDeque<f32>,
    /// Seconds since League's last number came in.
    quiet: u32,
    finished: bool,
    first: bool,
}

/// Where League is installed, as its launcher noted it.
pub fn logs() -> PathBuf {
    let note = PathBuf::from(std::env::var("ProgramData").unwrap_or_default())
        .join(r"Riot Games\Metadata\league_of_legends.live\league_of_legends.live.product_settings.yaml");
    let text = std::fs::read_to_string(note).unwrap_or_default();
    let dir = text.lines().find_map(|l| l.trim().strip_prefix("product_install_full_path:")).map(|v| v.trim().trim_matches('"').to_string());
    PathBuf::from(dir.unwrap_or_else(|| r"C:\Riot Games\League of Legends".into())).join(r"Logs\GameLogs")
}

/// Every (game time, ping) in the log, and whether the match is over. Only the end of the file unless `all`.
fn read(file: &Path, all: bool) -> Option<(Vec<(u64, f32)>, bool)> {
    let mut f = File::open(file).ok()?;
    if !all {
        let len = f.seek(SeekFrom::End(0)).ok()?;
        f.seek(SeekFrom::Start(len.saturating_sub(1500))).ok()?;
    }
    let mut raw = Vec::new();
    f.take(4 << 20).read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw);
    let whole = &text[..text.rfind('\n').map_or(0, |i| i + 1)]; // the last line may be half written
    let rows = whole.lines().filter_map(|l| {
        let c: Vec<&str> = l.split(',').collect();
        let ping: f32 = c.get(8)?.parse().ok()?;
        (c.len() > 12 && ping > 0.0).then_some((c[0].parse().ok()?, ping))
    });
    // reading from the middle: the first line may be cut, its time is then too small, which does no harm at the end
    Some((rows.collect(), whole.contains("logfile stopped")))
}

fn middle(v: impl Iterator<Item = f32>) -> Option<f32> {
    let mut v: Vec<f32> = v.collect();
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied()
}

/// The middle, if there are enough numbers and all but the outer fifths are close together.
fn steady(mut v: Vec<f32>) -> Option<f32> {
    v.sort_by(f32::total_cmp);
    let n = v.len();
    (n >= ENOUGH && v[n - 1 - n / 5] - v[n / 5] <= STEADY).then(|| v[n / 2])
}

impl Tracker {
    /// The rest of the way differs per relay, so it is remembered per relay. `guess`: until it is known.
    pub fn new(logs: PathBuf, home: &Path, relay: &str, guess: Option<f32>) -> Self {
        let saved = home.join(format!("league-rest-{relay}.txt"));
        let possible = if guess.is_none_or(|g| g > 30.0) { POSSIBLE_NEAR } else { POSSIBLE };
        let known = std::fs::read_to_string(&saved).ok().and_then(|t| t.trim().parse().ok()).filter(|r| possible.contains(r));
        let rest = known.or(guess).unwrap_or(0.0);
        let source = if known.is_some() { Source::Learned } else if guess.is_some() { Source::Guess } else { Source::Unknown };
        Self {
            possible, logs, saved, relay: relay.into(), rest, source, kept: (rest, source), seen: Vec::new(), rows: 0,
            file: None, at: 0, mine: VecDeque::new(), quiet: 0, finished: true, first: true,
        }
    }

    fn learn(&mut self, rest: f32) {
        self.kept = (rest, Source::Learned);
        let _ = std::fs::write(&self.saved, format!("{rest:.1}"));
    }

    /// The match is over or silent: back to what is known from steady matches.
    fn settle(&mut self) {
        (self.rest, self.source) = self.kept;
    }

    /// Once a second, with the ping to the relay (None = not connected or lost). Gives League's ping.
    pub fn tick(&mut self, relay: Option<u32>) -> Option<u32> {
        self.quiet = self.quiet.saturating_add(1);
        if let Some(ms) = relay {
            self.mine.push_back(ms as f32);
            if self.mine.len() > 5400 {
                self.mine.pop_front();
            }
        }
        let newest = std::fs::read_dir(&self.logs).ok().and_then(|d| d.flatten().map(|e| e.path()).max());
        let newest = newest.map(|d| d.join(format!("{}_netlog.txt", d.file_name().unwrap_or_default().to_string_lossy())));
        if newest != self.file {
            // a match that was already over when the app started says nothing about this relay
            self.finished = self.first && newest.as_deref().and_then(|f| read(f, false)).is_some_and(|r| r.1);
            self.first = false;
            self.file = newest;
            self.at = 0;
            self.quiet = u32::MAX;
            self.mine.clear();
            self.seen.clear();
            self.rows = 0;
            self.settle();
        }
        if let Some((rows, over)) = self.file.as_deref().filter(|_| !self.finished).and_then(|f| read(f, false)) {
            if over {
                self.finished = true;
                // League kept its numbers to itself during the match: compare the whole match now
                if self.rows == 0 && self.mine.len() >= ENOUGH * 10 {
                    let theirs = self.file.as_deref().and_then(|f| read(f, true)).and_then(|(r, _)| steady(r.into_iter().map(|r| r.1).collect()));
                    if let Some(rest) = theirs.zip(middle(self.mine.iter().copied())).map(|(t, m)| t - m).filter(|r| self.possible.contains(r)) {
                        self.learn(rest);
                    }
                }
                self.settle();
            } else if let Some(&(at, ping)) = rows.last().filter(|r| r.0 > self.at) {
                self.at = at;
                self.rows += relay.is_some() as usize; // the part of a match on another road does not count
                // League's number is about the last 10 seconds, so compare it with the same time
                let same = middle(self.mine.iter().rev().take(10).copied()).filter(|_| relay.is_some() && self.mine.len() >= 10);
                let settled = rows.len() > 1 && (rows[rows.len() - 2].1 - ping).abs() <= SETTLED;
                if let Some(rest) = same.map(|m| ping - m).filter(|r| settled && self.possible.contains(r)) {
                    self.rest = if self.source == Source::Live { (self.rest + rest) / 2.0 } else { rest };
                    self.source = Source::Live;
                    self.seen.push(rest);
                    if self.seen.len() as f32 >= GOOD * self.rows as f32 {
                        if let Some(rest) = steady(self.seen.clone()) {
                            self.learn(rest);
                        }
                    }
                    self.quiet = 0;
                }
            }
        }
        if self.source == Source::Live && self.quiet > 40 {
            self.settle();
        }
        self.whole(relay)
    }

    /// What League would show with this ping to the relay. Learns nothing.
    pub fn whole(&self, relay: Option<u32>) -> Option<u32> {
        relay.map(|ms| (ms as f32 + self.rest).round().max(1.0) as u32)
    }
}

// Run on its own with:  rustc --edition 2024 --test src/league.rs
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn dirs(name: &str) -> (PathBuf, PathBuf) {
        let d = std::env::temp_dir().join(format!("league-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("logs")).unwrap();
        (d.join("logs"), d)
    }
    fn begin(logs: &Path, name: &str) -> File {
        std::fs::create_dir_all(logs.join(name)).unwrap();
        let mut f = File::create(logs.join(name).join(format!("{name}_netlog.txt"))).unwrap();
        writeln!(f, "2026-12-20T20-04-51: LogOut_File: : logfile started\nping = how long, it takes, a, b, c, d, e, f, g, h, i, j").unwrap();
        f
    }
    fn row(f: &mut File, t: u64, ping: u32) {
        writeln!(f, "{t},X.X.X.X,26765418,4553002,24563,159887,0,59982,{ping},0,0,0,0,0,64,0.000000,4,64,64,64,64,59977,59977,0").unwrap();
    }

    #[test]
    fn follows_league_during_a_match() {
        let (logs, home) = dirs("live");
        let mut old = begin(&logs, "2026-12-19T10-00-00");
        row(&mut old, 10000, 200);
        writeln!(old, "x: LogOut_File: : logfile stopped").unwrap();
        let mut t = Tracker::new(logs.clone(), &home, "a", Some(8.0));
        assert_eq!((t.tick(Some(40)), t.source), (Some(48), Source::Guess)); // an old match changes nothing
        let mut f = begin(&logs, "2026-12-21T10-00-00");
        for s in 1..=200u64 {
            if s % 10 == 0 { row(&mut f, s * 1000, 53); }
            t.tick(Some(40));
        }
        assert_eq!((t.tick(Some(40)), t.source), (Some(53), Source::Live));
        assert_eq!(t.tick(Some(90)), Some(103)); // a spike shows at once, not only with League's next line
        assert_eq!(t.tick(None), None);
        write!(f, "210000,X.X.X.X,1,1,1,1,1,1,9").unwrap(); // half a line
        assert_eq!(t.tick(Some(40)), Some(53));
        for _ in 0..45 { t.tick(Some(40)); }
        assert_eq!(t.source, Source::Learned);
        let mut again = Tracker::new(logs.clone(), &home, "a", None); // remembered after a restart
        assert_eq!((again.tick(Some(40)), again.source), (Some(53), Source::Learned));
        let mut other = Tracker::new(logs, &home, "b", None); // another relay knows nothing of it
        assert_eq!((other.tick(Some(40)), other.source), (Some(40), Source::Unknown));
        std::fs::remove_dir_all(home).unwrap();
    }

    /// The match of 2026-12-22, 21:23: connected in the middle, the old line still in League's average.
    #[test]
    fn waits_until_the_average_has_settled() {
        let (logs, home) = dirs("settle");
        let mut t = Tracker::new(logs.clone(), &home, "a", Some(50.0));
        t.tick(Some(4));
        let mut f = begin(&logs, "2026-12-22T21-22-44");
        let mut shown = Vec::new();
        for (i, ping) in [272, 102, 166, 306, 176, 81, 68, 66, 67].into_iter().enumerate() {
            for _ in 0..10 { t.tick(Some(4)); }
            row(&mut f, (i as u64 + 1) * 10000, ping);
            shown.push(t.tick(Some(4)).unwrap());
        }
        assert!(shown[..6].iter().all(|p| *p == 54), "{shown:?}");
        assert!(shown[7..].iter().all(|p| (64..=73).contains(p)), "{shown:?}");
        std::fs::remove_dir_all(home).unwrap();
    }

    /// The rest of the way after a match with these pings (relay 37 ms), and what is remembered after a restart.
    fn after(name: &str, pings: &[u32]) -> (Option<u32>, Option<u32>) {
        let (logs, home) = dirs(name);
        std::fs::write(home.join("league-rest-a.txt"), "27.0").unwrap();
        let mut t = Tracker::new(logs.clone(), &home, "a", Some(8.0));
        t.tick(Some(37));
        let mut f = begin(&logs, "2026-12-22T21-22-44");
        for (i, ping) in pings.iter().enumerate() {
            for _ in 0..10 { t.tick(Some(37)); }
            row(&mut f, (i as u64 + 1) * 10000, *ping);
            t.tick(Some(37));
        }
        writeln!(f, "x: LogOut_File: : logfile stopped").unwrap();
        let end = t.tick(Some(37));
        assert_eq!(t.source, Source::Learned);
        let again = Tracker::new(logs, &home, "a", None).whole(Some(37));
        std::fs::remove_dir_all(home).unwrap();
        (end, again)
    }

    #[test]
    fn a_short_or_jumpy_match_is_not_remembered() {
        // the real match of 2026-12-22, 21:22, which had left 31 behind
        let real = [272, 102, 166, 306, 176, 81, 68, 74, 307, 311, 311, 310, 311, 336, 302, 310, 311, 314, 311, 308, 71, 65, 68, 246];
        assert_eq!(after("jumpy", &real), (Some(64), Some(64)));
        assert_eq!(after("short", &[70; 12]), (Some(64), Some(64)));
        let swinging: Vec<u32> = (0..60).map(|i| 55 + (i / 5 % 2) * 30).collect();
        assert_eq!(after("swinging", &swinging), (Some(64), Some(64)));
        // a normal one: 47 at first, then steady with a spike now and then
        let normal: Vec<u32> = (0..120).map(|i| if i == 0 { 47 } else if i % 40 == 9 { 140 } else { 66 + i % 3 }).collect();
        assert_eq!(after("normal", &normal), (Some(67), Some(67)));
    }

    #[test]
    fn learns_nothing_while_disconnected() {
        let (logs, home) = dirs("off");
        let mut t = Tracker::new(logs.clone(), &home, "a", Some(8.0));
        for _ in 0..20 { t.tick(Some(40)); }
        let mut f = begin(&logs, "2026-12-21T10-00-00");
        for _ in 0..20 { t.tick(Some(40)); }
        for s in 1..=300u64 { if s % 10 == 0 { row(&mut f, s * 1000, 80); } t.tick(None); }
        assert_eq!((t.tick(Some(40)), t.source), (Some(48), Source::Guess));
        std::fs::remove_dir_all(home).unwrap();
    }

    /// Connecting in the middle of a match: each road only learns from its own part of it.
    #[test]
    fn two_roads_in_one_match() {
        let (logs, home) = dirs("two");
        let mut normal = Tracker::new(logs.clone(), &home, "normal", Some(28.0));
        let mut relay = Tracker::new(logs.clone(), &home, "a", Some(8.0));
        normal.tick(Some(40));
        relay.tick(None);
        let mut f = begin(&logs, "2026-12-23T17-35-10");
        for s in 1..=900u64 {
            let on = s > 250;
            if s % 10 == 0 { row(&mut f, s * 1000, if on { 65 } else { 70 }); }
            normal.tick((!on).then_some(40));
            relay.tick(on.then_some(36));
        }
        writeln!(f, "x: LogOut_File: : logfile stopped").unwrap();
        normal.tick(None);
        relay.tick(Some(36));
        assert_eq!((normal.whole(Some(40)), relay.whole(Some(36))), (Some(70), Some(65)));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn learns_after_the_match_when_the_log_comes_late() {
        let (logs, home) = dirs("late");
        let mut t = Tracker::new(logs.clone(), &home, "a", Some(8.0));
        t.tick(Some(40));
        std::fs::create_dir_all(logs.join("2026-12-21T10-00-00")).unwrap();
        File::create(logs.join("2026-12-21T10-00-00").join("2026-12-21T10-00-00_netlog.txt")).unwrap();
        for _ in 0..300 { t.tick(Some(40)); }
        assert_eq!(t.source, Source::Guess);
        let mut f = begin(&logs, "2026-12-21T10-00-00");
        for s in 1..=30u64 { row(&mut f, s * 10000, 51); }
        writeln!(f, "x: LogOut_File: : logfile stopped").unwrap();
        assert_eq!((t.tick(Some(40)), t.source), (Some(51), Source::Learned));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn ignores_a_match_outside_the_relay() {
        let (logs, home) = dirs("outside");
        let mut t = Tracker::new(logs.clone(), &home, "a", Some(8.0));
        t.tick(Some(40));
        let mut f = begin(&logs, "2026-12-21T10-00-00");
        for s in 1..=60u64 { if s % 10 == 0 { row(&mut f, s * 1000, 250); } t.tick(Some(40)); }
        assert_eq!((t.tick(Some(40)), t.source), (Some(48), Source::Guess));
        std::fs::remove_dir_all(home).unwrap();
    }

    /// League's real logs on this PC, if there are any.
    #[test]
    fn reads_real_logs() {
        let file = |d: std::path::PathBuf| d.join(format!("{}_netlog.txt", d.file_name().unwrap().to_string_lossy()));
        let long = |f: &std::path::PathBuf| std::fs::metadata(f).is_ok_and(|m| m.len() > 10_000); // not one that was left at once
        let Some(f) = std::fs::read_dir(logs()).ok().and_then(|d| d.flatten().map(|e| file(e.path())).filter(long).max()) else { return };
        let (rows, over) = read(&f, true).unwrap();
        println!("newest real match: {} numbers, middle {:?}, over: {over}", rows.len(), middle(rows.iter().map(|r| r.1)));
        assert!(rows.len() > 3 && rows.windows(2).all(|w| w[0].0 < w[1].0));
    }
}