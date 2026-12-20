//! Everything the app needs (artwork, tray icons, scripts) is baked into the .exe, so the
//! exe runs on its own. On start the files are written to %USERPROFILE%\.lolroute-open\app, once per
//! build: PowerShell and the tray need real files on disk.
use std::path::PathBuf;

include!(concat!(env!("OUT_DIR"), "/bundled.rs"));

pub fn dir() -> PathBuf {
    crate::backend::home().join("app")
}

fn stamp() -> String {
    // FNV-1a over every bundled file: changes whenever a new build changes any of them.
    let mut h: u64 = 0xcbf29ce484222325;
    for (name, data) in FILES {
        for b in name.bytes().chain(data.iter().copied()) {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
    }
    format!("{h:016x}")
}

pub fn unpack() {
    let dir = dir();
    let stamp_file = dir.join(".stamp");
    let want = stamp();
    let all_there = FILES.iter().all(|(n, _)| dir.join(n).exists());
    if all_there && std::fs::read_to_string(&stamp_file).ok().as_deref() == Some(want.as_str()) {
        return;
    }
    for (name, data) in FILES {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, data);
    }
    let _ = std::fs::write(stamp_file, want);
}
