//! Options page: the Windows settings that game boosters change. tune.ps1 reads and changes them, and keeps
//! the values from before the first change. Windows is asked every time, so the page never shows a guess.
use crate::backend::{self, State};
use serde::Deserialize;
use std::thread;

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Now {
    /// The network card in use; empty = none with internet.
    pub card: String,
    pub mtu: u32,
    /// auto, google, cloudflare, or the addresses.
    pub dns: String,
    pub plans: Vec<Plan>,
    pub gamemode: bool,
    pub priority: bool,
    pub network: bool,
    /// The values from before the first change are kept.
    pub saved: bool,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Plan {
    pub id: String,
    pub name: String,
    pub on: bool,
}

#[derive(Clone, Default)]
pub struct Windows {
    pub now: Option<Now>,
    pub busy: bool,
    pub message: String,
}

/// Look again, e.g. when the page is opened.
pub fn refresh(state: &State) {
    run(state, None);
}

/// `what` as tune.ps1 takes it: "dns=google", "priority=on", "all", "back".
pub fn set(state: &State, what: String) {
    run(state, Some(what));
}

fn run(state: &State, what: Option<String>) {
    {
        let mut s = state.lock().unwrap();
        if s.windows.busy {
            return;
        }
        s.windows.busy = true;
        s.windows.message = if what.is_some() { "Changing it. Windows may ask for permission..." } else { "" }.into();
    }
    let state = state.clone();
    thread::spawn(move || {
        let read = |args: &[&str]| {
            let text = backend::run_file(crate::bundle::dir().join("tune.ps1"), args, None)?;
            serde_json::from_str::<Now>(text.trim()).map_err(|_| "Windows' settings could not be read".to_string())
        };
        let (now, message) = match &what {
            None => match read(&["-Read"]) {
                Ok(now) => (Some(now), String::new()),
                Err(e) => (None, e),
            },
            Some(w) => match read(&["-Set", w]) {
                Ok(now) => {
                    let text = done(w, &now);
                    (Some(now), text)
                }
                // part of it may have been changed, so look again
                Err(e) => (read(&["-Read"]).ok(), e),
            },
        };
        let mut s = state.lock().unwrap();
        s.windows.busy = false;
        s.windows.message = message;
        if now.is_some() {
            s.windows.now = now;
        }
    });
}

/// What to say afterwards, from what Windows says is set now.
fn done(what: &str, now: &Now) -> String {
    let took = match what.split_once('=') {
        Some(("dns", v)) => now.dns == v,
        Some(("mtu", v)) => now.mtu.to_string() == v,
        Some(("power", v)) => now.plans.iter().any(|p| p.on && p.id == v),
        Some(("gamemode", v)) => now.gamemode == (v == "on"),
        Some(("priority", v)) => now.priority == (v == "on"),
        Some(("network", v)) => now.network == (v == "on"),
        _ => true,
    };
    let restart = matches!(what, "all" | "back") || what.starts_with("priority") || what.starts_with("network");
    match (took, restart) {
        (false, _) => "Windows did not take the change",
        (_, true) if what == "back" => "Everything is as it was before. Restart the PC to finish.",
        (_, true) => "Done. Restart the PC to finish.",
        _ => "Done",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_script_prints() {
        let now: Now = serde_json::from_str(r#"{"Card":"Ethernet","Mtu":1492,"Dns":"cloudflare","Plans":[{"Id":"a","Name":"AMD Ryzen™ Balanced","On":true}],"Gamemode":true,"Priority":false,"Network":true,"Saved":true}"#).unwrap();
        assert_eq!((now.mtu, now.plans.len(), now.priority), (1492, 1, false));
        assert_eq!(done("dns=cloudflare", &now), "Done");
        assert!(done("network=on", &now).contains("Restart"));
        assert!(done("priority=on", &now).contains("did not take"));
        assert!(done("mtu=1500", &now).contains("did not take"));
        assert!(done("back", &now).contains("as it was before"));
    }

    /// The words the page sends are the ones the script takes.
    #[test]
    fn the_script_knows_the_settings() {
        let script = include_str!("../../windows/tune.ps1");
        for w in ["'power' {", "'dns' {", "'mtu' {", "'gamemode', 'priority', 'network'", "'all' {", "'back' {", "auto|google|cloudflare"] {
            assert!(script.contains(w), "{w}");
        }
    }
}
