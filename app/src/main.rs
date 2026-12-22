#![windows_subsystem = "windows"]
//! LoL Route: set up your own VPS as a game relay, then connect through it.
mod backend;
mod bundle;
mod dup;
mod net;
mod places;
mod tray;
mod widgets;

use backend::{Shared, State};
use gpui::{
    App, Application, Bounds, ClickEvent, ClipboardItem, Context, Div, FocusHandle, FontWeight, KeyDownEvent, ObjectFit,
    PathPromptOptions, SharedString, Stateful, TitlebarOptions, Window, WindowBounds, WindowControlArea, WindowOptions, div, img,
    prelude::*, px, relative, rgb, size, svg,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
    thread,
    time::Duration,
};
use widgets::{DARK, GOOD, GROUND, LIME, LOST, PANEL, PAPER, RULE, SOFT, WAIT, alpha, fmt_bytes, fmt_elapsed, graph};

/// The boxes on the VPS screen.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    Ip,
    User,
}

/// What can go through the VPS: id, name, what it means. Each has a picture and a banner in assets.
const CHOICES: [(&str, &str, &str); 2] = [("all", "All games", "Everything on this PC"), ("lol", "League only", "The rest stays on your normal route")];

// ---------------------------------------------------------------- small UI pieces

fn icon(name: &str, size_px: f32, color: u32) -> impl IntoElement {
    svg().path(format!("icons/{name}.svg")).size(px(size_px)).flex_none().text_color(rgb(color))
}

fn text(size_px: f32, weight: FontWeight, color: u32, s: impl Into<SharedString>) -> Div {
    div().text_size(px(size_px)).font_weight(weight).text_color(rgb(color)).child(s.into())
}

fn small(s: impl Into<SharedString>) -> Div {
    text(13., FontWeight::NORMAL, SOFT, s)
}

/// The round button. Solid lime = the one thing to press on a screen; outlined = the way out of it.
fn button(id: &'static str, icon_name: &str, label: &str, solid: bool, on: bool) -> Stateful<Div> {
    let ink = if !on { SOFT } else if solid { DARK } else { PAPER };
    div()
        .id(id)
        .flex_none()
        .h(px(56.))
        .px(px(27.))
        .rounded(px(28.))
        .flex()
        .items_center()
        .gap(px(12.))
        .border_2()
        .border_color(rgb(if !on { RULE } else if solid { LIME } else { PAPER }))
        .when(solid && on, |d| d.bg(rgb(LIME)))
        .when(on, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
        .child(icon(icon_name, 21., ink))
        .child(text(17., FontWeight::SEMIBOLD, ink, label.to_string()))
}

fn pill(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(15.))
        .py(px(6.))
        .rounded(px(17.))
        .border_1()
        .border_color(rgb(if active { LIME } else { RULE }))
        .when(active, |d| d.bg(alpha(LIME, 0x22)))
        .cursor_pointer()
        .hover(|s| s.opacity(0.8))
        .child(text(14., FontWeight::SEMIBOLD, if active { LIME } else { PAPER }, label))
}

/// A picture that fills its frame, cropped where the shapes differ. The ring in the ground colour
/// rounds the corners: a cropped picture has square ones.
fn framed(picture: PathBuf, inset: f32) -> Div {
    let around = |d: Div, by: f32| d.absolute().left(px(by)).right(px(by)).top(px(by)).bottom(px(by));
    around(div(), inset)
        .child(around(div(), 0.).overflow_hidden().child(img(picture).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Cover)))
        .child(around(div(), -8.).border_8().border_color(rgb(GROUND)).rounded(px(24.)))
}

fn named(pic: &str, label: &str) -> Div {
    div().flex().items_center().gap(px(9.)).child(icon(pic, 18., SOFT)).child(text(15., FontWeight::SEMIBOLD, SOFT, label.to_string()).line_height(px(20.)))
}

/// "Not connected (B): no answer." as "No answer. (Error B)": the title above already says the rest.
fn plain(msg: &str) -> String {
    match msg.strip_prefix("Not connected (").and_then(|m| m.split_once("): ")) {
        Some((code, why)) => format!("{}{} (Error {code})", why[..1].to_uppercase(), &why[1..]),
        None => msg.to_string(),
    }
}

/// A message about setting up: amber when something needs attention.
fn note(msg: &str, working: bool) -> Div {
    let color = if msg.starts_with("Done") { GOOD } else if working { PAPER } else { WAIT };
    text(15., FontWeight::SEMIBOLD, color, msg.to_string()).line_height(px(21.))
}

// ---------------------------------------------------------------- view

struct Dashboard {
    state: State,
    /// The VPS screen was opened by hand, to change the VPS.
    show_setup: bool,
    show_places: bool,
    /// Loss statistics from the packet copier (present once a VPS is set up).
    dup: Option<Arc<dup::Stats>>,
    ip_focus: FocusHandle,
    user_focus: FocusHandle,
}

impl Dashboard {
    fn new(cx: &mut Context<Self>) -> Self {
        let relay = backend::Relay::load();
        let dup = relay.as_ref().and_then(|r| r.start_duplicator());
        let state: State = Arc::new(Mutex::new(Shared { settings: backend::Settings::load(), pinned: relay, ..Default::default() }));
        let s = state.clone();
        thread::spawn(move || backend::monitor(s));
        tray::start(state.clone());
        // Twice a second: carry out tray requests, repaint with what the background threads measured.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                if this.update(cx, |d, cx| { d.tick(cx); cx.notify() }).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { state, show_setup: false, show_places: false, dup, ip_focus: cx.focus_handle(), user_focus: cx.focus_handle() }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        // A VPS was just set up: start its packet copier and leave the setup screen.
        if self.dup.is_none() {
            let relay = self.state.lock().unwrap().pinned.clone();
            if let Some(d) = relay.and_then(|r| r.start_duplicator()) {
                self.dup = Some(d);
                self.show_setup = false;
            }
        }
        let cmds = std::mem::take(&mut *tray::CMDS.lock().unwrap());
        for cmd in cmds {
            match cmd {
                tray::Cmd::Toggle => self.toggle(cx),
                tray::Cmd::Game(g) => self.set_game(g, cx),
            }
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.state.lock().unwrap().pinned.is_none() || !backend::has_wireguard() {
            tray::show_main(); // the first steps are on screen there
        } else {
            backend::toggle(self.state.clone());
        }
        cx.notify();
    }

    /// Change a setting, save it, repaint.
    fn set(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut backend::Settings)) {
        let mut s = self.state.lock().unwrap();
        change(&mut s.settings);
        s.settings.save();
        drop(s);
        cx.notify();
    }

    /// Choose what goes through the relay (only while disconnected).
    fn set_game(&mut self, game: &'static str, cx: &mut Context<Self>) {
        {
            let mut s = self.state.lock().unwrap();
            if s.connected || s.busy.is_some() {
                s.message = "Disconnect before switching".into();
                return;
            }
            s.message.clear();
        }
        self.set(cx, |st| st.game = game.into());
    }

    // ---- window chrome

    fn header(&self) -> Div {
        let control = |id: &'static str, icon_name: &'static str, danger: bool| {
            div()
                .id(id)
                .w(px(46.))
                .h(px(45.))
                .flex()
                .items_center()
                .justify_center()
                .hover(move |st| st.bg(if danger { rgb(0xcc263c) } else { alpha(PAPER, 0x1c) }))
                .child(icon(icon_name, 14., PAPER))
        };
        div()
            .h(px(71.))
            .flex_none()
            .flex()
            .items_center()
            .pr(px(13.))
            .border_b_1()
            .border_color(rgb(RULE))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .pl(px(34.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(img(widgets::assets_dir().join("logo.png")).size(px(42.)).flex_none())
                    .child(text(23., FontWeight::BOLD, PAPER, "LoL Route"))
                    .child(div().ml(px(3.)).px(px(10.)).py(px(2.)).rounded(px(11.)).border_1().border_color(rgb(RULE)).child(small("Open source"))),
            )
            // Native hit-test areas: Windows itself minimizes, maximizes/restores and closes.
            .child(control("win-min", "minus", false).window_control_area(WindowControlArea::Min))
            .child(control("win-max", "square", false).window_control_area(WindowControlArea::Max))
            .child(control("win-close", "close", true).window_control_area(WindowControlArea::Close))
    }

    fn footer() -> Div {
        let link = |id: &'static str, label: &'static str, url: &'static str| {
            div().id(id).flex_none().cursor_pointer().hover(|st| st.opacity(0.75)).child(small(label).underline()).on_click(move |_, _, cx| cx.open_url(url))
        };
        div()
            .flex_none()
            .h(px(54.))
            .mx(px(34.))
            .border_t_1()
            .border_color(rgb(RULE))
            .flex()
            .items_center()
            .gap(px(20.))
            .child(small(format!("Version {}", backend::VERSION)))
            .child(link("source", "Source code", "https://github.com/aimen08/lolroute-open"))
            .child(link("made-by", "Made by aymenhamza.com", "https://aymenhamza.com"))
            .child(div().flex_1())
            .child(small("Not made or endorsed by Riot Games"))
    }

    // ---- first steps: one thing at a time

    /// The left side while setting up: the three steps, with the finished ones ticked.
    fn steps(now: usize) -> Div {
        let list = [("Install WireGuard", "Free, and only needed once"), ("Set up your VPS", "Your own server on a better route"), ("Connect", "Then start your game")];
        div()
            .w(relative(0.32))
            .min_w(px(326.))
            .max_w(px(440.))
            .flex_none()
            .flex()
            .flex_col()
            .rounded(px(21.))
            .border_1()
            .border_color(rgb(RULE))
            .p(px(28.))
            .gap(px(26.))
            .children(list.into_iter().enumerate().map(|(i, (name, what))| {
                let (done, active) = (i + 1 < now, i + 1 == now);
                div()
                    .flex_none()
                    .flex()
                    .gap(px(15.))
                    .child(
                        div()
                            .size(px(36.))
                            .flex_none()
                            .rounded(px(18.))
                            .border_2()
                            .border_color(rgb(if done || active { LIME } else { RULE }))
                            .when(active, |d| d.bg(rgb(LIME)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if done { icon("tick", 19., LIME).into_any_element() } else { text(16., FontWeight::BOLD, if active { DARK } else { SOFT }, (i + 1).to_string()).into_any_element() }),
                    )
                    .child(div().min_w_0().child(text(18., FontWeight::BOLD, if active { PAPER } else { SOFT }, name).line_height(px(24.))).child(small(what).line_height(px(18.))))
            }))
            .child(div().flex_1().min_h_0().relative().child(img(widgets::assets_dir().join("relay.png")).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Contain)))
    }

    fn install_screen(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
        let working = s.busy.is_some();
        div().size_full().flex().gap(px(48.)).child(Self::steps(1)).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(22.))
                .child(text(40., FontWeight::BOLD, PAPER, "Install WireGuard").line_height(px(48.)))
                .child(div().max_w(px(520.)).child(text(18., FontWeight::NORMAL, SOFT, "LoL Route needs this free program to connect. Press the button, then press Yes when Windows asks.").line_height(px(27.))))
                .child(div().flex().child(button("step-install", "power", if working { "Installing..." } else { "Install WireGuard" }, true, !working).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                    backend::install_wireguard(t.state.clone());
                    cx.notify();
                }))))
                .child(div().min_h(px(44.)).max_w(px(560.)).child(note(&s.setup_msg, working))),
        )
    }

    /// One key press in a text box.
    fn type_in(&mut self, field: Field, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let typed = match k.key.as_str() {
            "tab" => return window.focus(if field == Field::Ip { &self.user_focus } else { &self.ip_focus }),
            "enter" => return backend::setup_vps(self.state.clone()),
            "backspace" => None,
            "v" if k.modifiers.control && !k.modifiers.alt => cx.read_from_clipboard().and_then(|c| c.text()).filter(|t| t.trim().len() <= 32),
            // Ctrl+Alt is how Windows reports AltGr, which types letters
            _ if k.modifiers.control != k.modifiers.alt => return,
            _ => Some(k.key_char.clone().unwrap_or_default()),
        };
        let mut s = self.state.lock().unwrap();
        let into = if field == Field::Ip { &mut s.settings.vps.ip } else { &mut s.settings.vps.user };
        match typed {
            None => {
                into.pop();
            }
            Some(t) => {
                let room = 32usize.saturating_sub(into.len());
                into.extend(t.chars().filter(|c| if field == Field::Ip { c.is_ascii_digit() || *c == '.' } else { c.is_ascii_alphanumeric() || "_.-".contains(*c) }).take(room));
            }
        }
        drop(s);
        cx.notify();
    }

    fn text_box(&self, field: Field, label: &str, hint: &str, value: &str, window: &Window, cx: &mut Context<Self>) -> Div {
        let (id, focus) = if field == Field::Ip { ("box-ip", &self.ip_focus) } else { ("box-user", &self.user_focus) };
        let focused = focus.is_focused(window);
        div().flex_1().min_w_0().flex().flex_col().gap(px(8.)).child(text(15., FontWeight::SEMIBOLD, PAPER, label.to_string())).child(
            div()
                .id(id)
                .track_focus(focus)
                .on_key_down(cx.listener(move |t, e: &KeyDownEvent, window, cx| t.type_in(field, e, window, cx)))
                .on_click(cx.listener(move |t, _: &ClickEvent, window, cx| {
                    window.focus(if field == Field::Ip { &t.ip_focus } else { &t.user_focus });
                    cx.notify();
                }))
                .h(px(50.))
                .flex()
                .items_center()
                .px(px(16.))
                .rounded(px(12.))
                .border_2()
                .border_color(rgb(if focused { LIME } else { RULE }))
                .bg(rgb(PANEL))
                .cursor_text()
                .child(if value.is_empty() && !focused { text(17., FontWeight::NORMAL, SOFT, hint.to_string()) } else { text(17., FontWeight::SEMIBOLD, PAPER, value.to_string()) })
                .when(focused, |d| d.child(div().w(px(2.)).h(px(22.)).ml(px(1.)).bg(rgb(LIME)))),
        )
    }

    fn pick_key_file(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(files))) = picked.await {
                if let Some(f) = files.first() {
                    let file = f.to_string_lossy().into_owned();
                    let _ = this.update(cx, |t, cx| t.set(cx, |st| st.vps.key_file = file));
                }
            }
        })
        .detach();
    }

    fn vps_screen(&self, s: &Shared, window: &Window, cx: &mut Context<Self>) -> Div {
        let working = s.busy.is_some();
        let vps = &s.settings.vps;
        let key_name = std::path::Path::new(&vps.key_file).file_name().map(|n| n.to_string_lossy().into_owned());
        let with_key = key_name.is_some();
        let boxes = div()
            .flex()
            .gap(px(16.))
            .child(self.text_box(Field::Ip, "IP address", "203.0.113.5", &vps.ip, window, cx))
            .child(self.text_box(Field::User, "User", "root", &vps.user, window, cx));
        let login = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(pill("login-password", "Password", !with_key).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.set(cx, |st| st.vps.key_file.clear()))))
            .child(pill("login-key", key_name.map(|n| format!("Key file: {n}")).unwrap_or_else(|| "Key file...".into()), with_key).max_w(px(330.)).overflow_hidden().on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.pick_key_file(cx))))
            .child(small(if with_key { "The file your provider gave you" } else { "You type it in the window that opens" }));
        let press = div()
            .flex()
            .gap(px(14.))
            .child(button("step-vps", "power", if working { "Setting up..." } else { "Set up my VPS" }, true, !working).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                backend::setup_vps(t.state.clone());
                cx.notify();
            })))
            .when(self.show_setup && s.pinned.is_some() && !working, |d| {
                d.child(button("step-back", "close", "Keep my current VPS", false, true).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                    t.show_setup = false;
                    cx.notify();
                })))
            });
        let more = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .pt(px(18.))
            .border_t_1()
            .border_color(rgb(RULE))
            .child(div().flex().items_center().gap(px(10.)).child(div().w(px(120.)).flex_none().child(small("No VPS yet?"))).child(pill("find-place", "Find the best place to get one", true).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                t.show_places = true;
                cx.notify();
            }))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().w(px(120.)).flex_none().child(small("Can't use SSH?")))
                    .child(pill("copy-command", "1. Copy setup command", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                        if let Some(c) = backend::setup_command(&t.state) {
                            cx.write_to_clipboard(ClipboardItem::new_string(c));
                        }
                        cx.notify();
                    })))
                    .child(pill("paste-key", "2. Paste key", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                        let clip = cx.read_from_clipboard().and_then(|item| item.text());
                        backend::import_key(t.state.clone(), clip);
                        cx.notify();
                    }))),
            );
        div().size_full().flex().gap(px(48.)).child(Self::steps(2)).child(
            div()
                .flex_1()
                .min_w_0()
                .max_w(px(760.))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(18.))
                .child(text(36., FontWeight::BOLD, PAPER, "Set up your VPS").line_height(px(44.)))
                .child(text(16., FontWeight::NORMAL, SOFT, "Any VPS with Ubuntu or Debian works. LoL Route logs in once, installs the relay and saves the key on this PC.").line_height(px(24.)))
                .child(boxes)
                .child(login)
                .child(press)
                .child(div().min_h(px(42.)).child(note(&s.setup_msg, working)))
                .child(more),
        )
    }

    /// Where to get a VPS: the data centres of several providers, timed from this PC.
    fn places_screen(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
        let testing = s.busy == Some("TESTING");
        let target = s.settings.target();
        let ranked = s.places.as_ref().map(|l| places::rank(l, target));
        let list = ranked.as_deref().unwrap_or_default();
        let (advice, good) = match &ranked {
            _ if testing => ("Testing 32 data centres. This takes about 15 seconds...".to_string(), true),
            None => ("Run this at the time you usually lag. During the day every place can look good.".to_string(), false),
            Some(l) => places::advice(l, target),
        };
        let age = s.places_at.filter(|_| !testing).map(|t| match t.elapsed().as_secs() / 60 {
            0 => "Tested just now".to_string(),
            m if m < 60 => format!("Tested {m} min ago"),
            m => format!("Tested {} h ago", m / 60),
        });
        const WIDTHS: [f32; 5] = [44., 130., 90., 170., 100.];
        let cell = |i: usize, child: Div| div().w(px(WIDTHS[i])).flex_none().child(child);
        let row = |first: Div, name: Div, rest: [Div; 4]| {
            let [a, b, c, d] = rest;
            div().flex_none().flex().items_center().px(px(16.)).child(cell(0, first)).child(div().flex_1().min_w_0().child(name)).child(cell(1, a)).child(cell(2, b)).child(cell(3, c)).child(cell(4, d))
        };
        let peak = list.iter().map(|p| p.total(target)).max().unwrap_or(1).max(1);
        let rows = list.iter().enumerate().map(|(i, p)| {
            let top = i == 0 && good;
            let strong = |s: String, color: u32| text(15., FontWeight::SEMIBOLD, color, s);
            row(
                strong((i + 1).to_string(), SOFT),
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(div().w(px(230.)).flex_none().child(text(16., FontWeight::BOLD, if top { LIME } else { PAPER }, format!("{}, {}", p.provider, p.city)).truncate()))
                    // the total as a bar, so the good ones can be seen at a glance
                    .child(div().flex_1().h(px(6.)).mr(px(24.)).child(div().h_full().rounded(px(3.)).w(relative(p.total(target) as f32 / peak as f32)).bg(if i < 3 { rgb(LIME) } else { alpha(LIME, 0x55) }))),
                [strong(format!("{} ms", p.ping), PAPER), strong(format!("{} %", p.loss), if p.loss > 5 { LOST } else { PAPER }), strong(format!("+ about {} ms", p.onward(target)), SOFT), strong(format!("{} ms", p.total(target)), LIME)],
            )
            .h(px(42.))
            .border_b_1()
            .border_color(rgb(RULE))
            .when(top, |d| d.bg(alpha(LIME, 0x18)))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(15.))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(text(34., FontWeight::BOLD, PAPER, "Best place for a VPS").line_height(px(44.)))
                    .child(div().flex_1())
                    .children(age.map(small))
                    .child(button("places-back", "close", "Back", false, true).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                        t.show_places = false;
                        cx.notify();
                    })))
                    .child(button("places-test", "clock", if testing { "Testing..." } else if s.places.is_some() { "Test again" } else { "Start test" }, true, !testing).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                        backend::test_places(t.state.clone());
                        cx.notify();
                    }))),
            )
            .child(div().flex_none().flex().items_center().gap(px(9.)).child(text(15., FontWeight::SEMIBOLD, PAPER, "Your game's servers are in")).children(places::TARGETS.iter().map(|&c| {
                pill(c, c, c == target).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set(cx, |st| st.target = c.into())))
            })).child(div().flex_1()).child(small("League EUW is in Amsterdam")))
            .child(text(16., FontWeight::SEMIBOLD, if testing { PAPER } else if good { GOOD } else { WAIT }, advice).flex_none().line_height(px(23.)))
            .when(!list.is_empty(), |d| d.child(row(small(""), small("Provider and city"), [small("Ping from you"), small("Lost"), small("From there to game"), small("Total")])))
            .child(div().id("places").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().children(rows))
            .child(small("Ping is measured to a public server in the same data centre. The way from there to the game is a rough guess from the distance. Check prices and regions with the provider.").flex_none().line_height(px(18.)))
    }

    // ---- connect

    /// Is the VPS faster than the normal route? Shown before connecting, so a bad VPS is easy to spot.
    fn verdict(s: &Shared) -> (String, u32) {
        let port = s.pinned.as_ref().map(|p| p.port).unwrap_or(0);
        match (backend::typical(&s.relay), backend::typical(&s.direct)) {
            (None, _) if s.relay.len() >= 8 => (format!("Your VPS does not answer. Allow UDP port {port} in your provider's firewall."), WAIT),
            (None, _) => ("Measuring the ping to your VPS...".into(), SOFT),
            (Some(r), None) => (format!("To your VPS: {r} ms"), PAPER),
            (Some(r), Some(d)) if r + 10 < d => (format!("To your VPS: {r} ms. Normal route to Amsterdam: {d} ms."), GOOD),
            (Some(r), Some(d)) => (format!("To your VPS: {r} ms. Normal route to Amsterdam: {d} ms. Right now this VPS may only help with packet loss."), WAIT),
        }
    }

    /// The choice in use as a tall picture, the other one as a banner below it.
    fn choices(s: &Shared, cx: &mut Context<Self>) -> Div {
        let pick = usize::from(!s.settings.all_traffic());
        let assets = widgets::assets_dir();
        div().w(relative(0.32)).min_w(px(326.)).max_w(px(600.)).flex_none().flex().flex_col().gap(px(12.)).children([pick, 1 - pick].into_iter().map(|i| {
            let (id, name, what) = CHOICES[i];
            let card = div().id(id).relative().cursor_pointer().on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set_game(id, cx)));
            if i == pick {
                card.flex_1()
                    .min_h_0()
                    .child(framed(assets.join(format!("{id}.png")), 5.))
                    .child(div().absolute().top_0().left_0().size_full().border_2().border_color(rgb(LIME)).rounded(px(21.)))
                    .child(div().absolute().right(px(25.)).top(px(26.)).size(px(33.)).rounded(px(17.)).border_2().border_color(rgb(DARK)).bg(rgb(LIME)).flex().items_center().justify_center().child(icon("tick", 19., DARK)))
                    .child(div().absolute().left(px(26.)).right(px(20.)).bottom(px(24.)).child(text(29., FontWeight::BOLD, PAPER, name).line_height(px(36.))).child(text(15., FontWeight::NORMAL, SOFT, what).line_height(px(20.))))
            } else {
                card.flex_none()
                    .h(px(114.))
                    .mx(px(5.))
                    .child(framed(assets.join(format!("{id}-banner.png")), 0.))
                    .child(div().absolute().left(px(22.)).top_0().h_full().flex().items_center().child(text(19., FontWeight::SEMIBOLD, PAPER, name)))
                    .hover(|st| st.opacity(0.85))
            }
        }))
    }

    /// The state, one button and the live numbers.
    fn console(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
        let (live, busy) = (backend::is_live(s), s.busy.is_some());
        let all = s.settings.all_traffic();
        let (title, color) = match s.busy {
            Some("DISCONNECTING") => ("Disconnecting", WAIT),
            Some(_) => ("Connecting", WAIT),
            None if live => ("Connected", GOOD),
            None => ("Disconnected", PAPER),
        };
        // what went wrong, or what the app is doing right now; "all fine" needs no words
        let news = if ["Connected", "Disconnected", "Your VPS is ready"].iter().any(|m| s.message.starts_with(m)) { "" } else { s.message.as_str() };
        let light = if color == PAPER { 0x9aa09c } else { color };
        let state = div()
            .flex()
            .items_center()
            .gap(px(13.))
            .child(div().size(px(24.)).flex_none().rounded(px(12.)).bg(alpha(light, 0x40)).flex().items_center().justify_center().child(div().size(px(14.)).rounded(px(7.)).bg(rgb(light))))
            .child(text(34., FontWeight::BOLD, color, title).line_height(px(44.)));
        let hidden = s.settings.hide_ip;
        let address = s.pinned.as_ref().map(|p| p.server.to_string()).unwrap_or_default();
        let link = |id: &'static str, label: &'static str| div().id(id).flex_none().cursor_pointer().hover(|st| st.opacity(0.75)).child(text(14., FontWeight::SEMIBOLD, PAPER, label).underline());
        let under = if live && !news.is_empty() {
            div().child(text(15., FontWeight::SEMIBOLD, WAIT, news.to_string()).line_height(px(20.)))
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(text(15., FontWeight::SEMIBOLD, SOFT, if hidden { "Your VPS".to_string() } else { format!("Your VPS, {address}") }).line_height(px(20.)))
                .child(link("hide-ip", if hidden { "Show IP" } else { "Hide IP" }).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set(cx, |st| st.hide_ip = !hidden))))
                .children((!s.connected && !busy).then(|| {
                    link("change-vps", "Change VPS").on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                        t.show_setup = true;
                        t.state.lock().unwrap().setup_msg.clear();
                        cx.notify();
                    }))
                }))
        };
        let label = if busy { "Please wait" } else if live { "Disconnect" } else { "Connect" };
        let top = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(20.))
            .pb(px(26.))
            .border_b_1()
            .border_color(rgb(RULE))
            .child(div().min_w_0().flex().flex_col().gap(px(9.)).child(state).child(under))
            .child(button("connect", "power", label, !live, !busy).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.toggle(cx))));
        let page = div().flex_1().min_w_0().h_full().flex().flex_col().child(top);
        if !live {
            let (head, body, tint) = if busy {
                ("Press Yes when Windows asks", if news.is_empty() { "This can take up to a minute.".to_string() } else { news.to_string() }, if news.is_empty() { SOFT } else { WAIT })
            } else if !news.is_empty() {
                ("Not connected", plain(news), WAIT)
            } else {
                let (v, c) = Self::verdict(s);
                ("3 copies per packet", v, c)
            };
            return page.child(div().flex_1().min_h_0().mt(px(16.)).relative().child(img(widgets::assets_dir().join("relay.png")).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Contain))).child(
                div()
                    .flex_none()
                    .min_h(px(104.))
                    .pt(px(10.))
                    .pb(px(6.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .child(text(26., FontWeight::BOLD, PAPER, head).line_height(px(34.)))
                    .child(div().max_w(px(560.)).child(text(16., FontWeight::SEMIBOLD, tint, body).line_height(px(23.)).text_center())),
            );
        }

        let route: Vec<Option<u32>> = s.relay.iter().copied().collect();
        // meaningless while everything goes through the VPS, so it is left out then
        let direct: Vec<Option<u32>> = if all { vec![] } else { s.direct.iter().copied().collect() };
        let ping = route.last().copied().flatten();
        let loss = self.dup.as_ref().map(|d| (d.raw.load(Relaxed), d.repaired.load(Relaxed))).filter(|l| l.0 != dup::NONE).map(|(raw, left)| (raw as f32 / 10., left as f32 / 10.));
        let fact = |pic: &str, label: &str, value: String, extra: Option<String>, first: bool| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(5.))
                .when(!first, |d| d.border_l_1().border_color(rgb(RULE)).pl(px(26.)))
                .child(named(pic, label))
                .child(div().flex().items_end().gap(px(9.)).child(text(27., FontWeight::SEMIBOLD, PAPER, value).line_height(px(36.))).children(extra.map(|e| small(e).pb(px(6.)))))
        };
        let key = |mark: Div, label: &str| div().flex().items_center().gap(px(7.)).child(mark).child(text(13., FontWeight::SEMIBOLD, SOFT, label.to_string()));
        page.child(
            div()
                .flex_none()
                .pt(px(20.))
                .flex()
                .items_end()
                .justify_between()
                .child(
                    div()
                        .child(div().flex().items_center().gap(px(10.)).child(named("bars", "Ping to your VPS")).child(small("Your in-game ping is higher")))
                        .child(
                            div()
                                .flex()
                                .items_end()
                                .gap(px(11.))
                                .child(text(98., FontWeight::BOLD, PAPER, ping.map(|p| p.to_string()).unwrap_or_else(|| "--".into())).font_family("Arial").line_height(px(100.)))
                                .child(div().pb(px(12.)).child(text(33., FontWeight::SEMIBOLD, PAPER, "ms").line_height(px(40.)))),
                        ),
                )
                .child(
                    div()
                        .pr(px(9.))
                        .pb(px(14.))
                        .flex()
                        .gap(px(18.))
                        .children((!all).then(|| key(div().w(px(16.)).h(px(2.)).bg(rgb(SOFT)), "Normal route to Amsterdam")))
                        .child(key(div().child(icon("cross", 13., LOST)), "Packet lost")),
                ),
        )
        .child(graph(route, direct))
        .child(
            div()
                .flex_none()
                .flex()
                .mt(px(18.))
                .pt(px(18.))
                .border_t_1()
                .border_color(rgb(RULE))
                .child(fact("packet", "Packet loss", loss.map(|l| format!("{:.1} %", l.1)).unwrap_or_else(|| "--".into()), loss.filter(|l| l.0 > l.1).map(|l| format!("was {:.0} %", l.0)), true))
                .child(fact("data", "Data used", fmt_bytes(s.bytes), None, false))
                .child(fact("clock", "Time connected", fmt_elapsed(s.since), None, false)),
        )
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.lock().unwrap().clone();
        let page = if !s.connected && !backend::has_wireguard() {
            self.install_screen(&s, cx)
        } else if !s.connected && (s.pinned.is_none() || self.show_setup) {
            if self.show_places { self.places_screen(&s, cx) } else { self.vps_screen(&s, window, cx) }
        } else {
            div().size_full().flex().gap(px(36.)).child(Self::choices(&s, cx)).child(self.console(&s, cx))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(GROUND))
            .text_color(rgb(PAPER))
            .font_family("Segoe UI")
            .child(self.header())
            .child(div().flex_1().min_h_0().pl(px(29.)).pr(px(34.)).pt(px(24.)).pb(px(20.)).child(page))
            .child(Self::footer())
    }
}

fn main() {
    // A second launch just brings the running copy's window forward.
    if !tray::single_instance() {
        return;
    }
    // Write the artwork and scripts baked into the exe to disk (only when this build is new).
    bundle::unpack();
    // `--tray` (used by Start with Windows): start hidden, with only the tray icon.
    let hidden = std::env::args().any(|a| a == "--tray");
    Application::new()
        .with_assets(widgets::Assets { base: widgets::assets_dir() })
        .run(move |cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(1100.), px(760.)), cx);
            let handle = cx
                .open_window(
                    WindowOptions {
                        window_min_size: Some(size(px(1000.), px(700.))),
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        titlebar: Some(TitlebarOptions {
                            title: Some("LoL Route".into()),
                            appears_transparent: true,
                            ..Default::default()
                        }),
                        show: !hidden,
                        focus: !hidden,
                        ..Default::default()
                    },
                    |_, cx| cx.new(Dashboard::new),
                )
                .unwrap();
            // Closing the window hides it to the tray; Quit lives in the tray menu.
            handle
                .update(cx, |_, window, cx| {
                    window.on_window_should_close(cx, |_, _| {
                        tray::hide_main();
                        false
                    })
                })
                .ok();
            if !hidden {
                cx.activate(true);
            }
        });
}
