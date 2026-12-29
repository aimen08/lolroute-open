//! A line for every match: how long, where, and how the ping was. Only kept on this PC.
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

/// A match that is silent for this long is over.
const OVER: Duration = Duration::from_secs(45);
/// Shorter ones are not worth a line.
const SHORT: u64 = 120;
const KEEP: usize = 200;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Row {
    /// In words, local time: "28 Dec, 21:14".
    pub when: String,
    pub game: String,
    /// City of the match server; empty = not known.
    pub server: String,
    pub secs: u64,
    pub usual: u32,
    /// The slowest tenth began here.
    pub slow: u32,
    pub lost: f32,
    /// Went through the relay (most of the time).
    pub relay: bool,
    /// What the ping is: "game" = the whole way, "relay" = only to the relay.
    pub kind: String,
}

struct Now {
    when: String,
    game: String,
    server: String,
    began: Instant,
    last: Instant,
    pings: Vec<u32>,
    asked: usize,
    relay: usize,
    whole: usize,
}

/// What is going on this second.
pub struct Second {
    pub game: String,
    pub server: Option<String>,
    /// None = lost.
    pub ping: Option<u32>,
    pub relay: bool,
    pub whole: bool,
}

pub struct Recorder {
    file: PathBuf,
    now: Option<Now>,
}

impl Recorder {
    pub fn new(file: PathBuf) -> Self {
        Self { file, now: None }
    }

    /// Once a second. True when a match was written down.
    pub fn tick(&mut self, playing: Option<Second>) -> bool {
        self.tick_at(playing, Instant::now())
    }

    fn tick_at(&mut self, playing: Option<Second>, at: Instant) -> bool {
        let another = self.now.as_ref().is_some_and(|n| playing.as_ref().is_some_and(|p| p.game != n.game || (!n.server.is_empty() && p.server.as_ref().is_some_and(|s| *s != n.server))));
        let over = self.now.as_ref().is_some_and(|n| at - n.last > OVER);
        let written = (another || over) && self.finish();
        if let Some(p) = playing {
            let n = self.now.get_or_insert_with(|| Now { when: local_time(), game: p.game, server: String::new(), began: at, last: at, pings: vec![], asked: 0, relay: 0, whole: 0 });
            n.last = at;
            if let Some(s) = p.server {
                n.server = s;
            }
            n.asked += 1;
            n.relay += p.relay as usize;
            n.whole += p.whole as usize;
            n.pings.extend(p.ping);
        }
        written
    }

    fn finish(&mut self) -> bool {
        let Some(mut n) = self.now.take() else { return false };
        let secs = (n.last - n.began).as_secs();
        if secs < SHORT || n.pings.len() < 30 {
            return false;
        }
        n.pings.sort();
        let len = n.pings.len();
        let row = Row {
            when: n.when,
            game: n.game,
            server: n.server,
            secs,
            usual: n.pings[len / 2],
            slow: n.pings[len * 9 / 10],
            lost: 100. * (n.asked - len) as f32 / n.asked as f32,
            relay: n.relay * 2 > n.asked,
            kind: if n.whole * 2 > n.asked { "game" } else { "relay" }.into(),
        };
        let mut rows = load(&self.file);
        rows.insert(0, row);
        rows.truncate(KEEP);
        save(&self.file, &rows)
    }
}

/// Newest first.
pub fn load(file: &PathBuf) -> Vec<Row> {
    std::fs::read_to_string(file).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn save(file: &PathBuf, rows: &[Row]) -> bool {
    let new = file.with_extension("new");
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&new)?;
        for r in rows {
            writeln!(f, "{}", serde_json::to_string(r)?)?;
        }
        drop(f);
        std::fs::rename(&new, file) // so a crash cannot leave half a list
    };
    write().is_ok()
}

fn local_time() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        format!("{} {}, {:02}:{:02}", t.wDay, MONTHS[(t.wMonth as usize).clamp(1, 12) - 1], t.wHour, t.wMinute)
    }
}

pub fn length(secs: u64) -> String {
    let min = (secs + 30) / 60;
    if min >= 60 { format!("{} h {:02}", min / 60, min % 60) } else { format!("{min} min") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_line_for_each_real_match() {
        let file = std::env::temp_dir().join(format!("matches-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut r = Recorder::new(file.clone());
        let start = Instant::now();
        let mut s = 0;
        let mut play = |r: &mut Recorder, n: u64, what: Option<(&str, Option<&str>)>| {
            let mut written = 0;
            for i in 0..n {
                let second = what.map(|(g, c)| Second { game: g.into(), server: c.map(Into::into), ping: (i % 20 != 3).then_some(if i % 8 == 0 { 90 } else { 50 }), relay: true, whole: false });
                written += r.tick_at(second, start + Duration::from_secs(s)) as u32;
                s += 1;
            }
            written
        };
        assert_eq!(play(&mut r, 60, Some(("FC", None))), 0); // too short
        assert_eq!(play(&mut r, 60, None), 0);
        assert_eq!(play(&mut r, 300, Some(("FC", None))), 0);
        assert_eq!(play(&mut r, 20, None), 0); // a short silence is still the same match
        assert_eq!(play(&mut r, 280, Some(("FC", Some("Frankfurt")))), 0);
        assert_eq!(play(&mut r, 200, Some(("FC", Some("Paris")))), 1); // the next one begins at once
        assert_eq!(play(&mut r, 60, None), 1);
        let rows = load(&file);
        println!("{rows:?}");
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[1].secs, rows[1].usual, rows[1].slow, rows[1].server.as_str()), (599, 50, 90, "Frankfurt"));
        assert!((4.5..5.5).contains(&rows[1].lost) && rows[1].kind == "relay" && rows[0].server == "Paris");
        assert_eq!((length(599), length(3700)), ("10 min".into(), "1 h 02".into()));
        std::fs::remove_file(&file).unwrap();
    }
}
