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
    App, Application, Bounds, BoxShadow, ClickEvent, ClipboardItem, Context, Div, FocusHandle, FontWeight, Hsla, KeyDownEvent,
    ObjectFit, PathPromptOptions, SharedString, Stateful, TitlebarOptions, Window, WindowBounds, WindowControlArea,
    WindowOptions, div, img, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba, size, svg,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
    thread,
    time::Duration,
};
use widgets::{CYAN, GREEN, chart, fmt_bytes, fmt_elapsed};

const BG: u32 = 0x070b10;
const SURFACE: u32 = 0xffffff0a; // rgba
const SURFACE_HI: u32 = 0xffffff14; // rgba
const TEXT: u32 = 0xeef3f7;
const MUTED: u32 = 0x8493a5;
const ORANGE: u32 = 0xf0a030;
const RED: u32 = 0xff5a5a;
const INK: u32 = 0x06130c; // text on green

/// The boxes on the VPS screen.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    Ip,
    User,
}

// ---------------------------------------------------------------- small UI pieces

fn icon(name: &str, size_px: f32, color: u32) -> impl IntoElement {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(size_px))
        .flex_none()
        .text_color(rgb(color))
}

fn text(size_px: f32, weight: FontWeight, color: u32, s: impl Into<SharedString>) -> Div {
    div().text_size(px(size_px)).font_weight(weight).text_color(rgb(color)).child(s.into())
}

fn caption(s: impl Into<SharedString>) -> Div {
    text(11., FontWeight::SEMIBOLD, MUTED, s)
}

fn card() -> Div {
    div().bg(rgba(SURFACE)).rounded(px(12.))
}

fn glow(color: u32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: Hsla::from(rgba((color << 8) | 0x55)),
        offset: point(px(0.), px(4.)),
        blur_radius: px(18.),
        spread_radius: px(0.),
    }]
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Soft,
}

fn button(id: impl Into<gpui::ElementId>, icon_name: &str, label: impl Into<SharedString>, kind: Kind) -> Stateful<Div> {
    let (bg, fg) = match kind {
        Kind::Primary => (rgba((GREEN << 8) | 0xff), INK),
        Kind::Soft => (rgba(SURFACE_HI), TEXT),
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(42.))
        .px(px(20.))
        .rounded(px(10.))
        .bg(bg)
        .when(kind == Kind::Primary, |d| d.shadow(glow(GREEN)))
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .child(icon(icon_name, 17., fg))
        .child(text(13., FontWeight::BOLD, fg, label))
}

/// The one thing to press on a screen.
fn big_button(id: &'static str, icon_name: &str, label: &str, on: bool) -> Stateful<Div> {
    let fg = if on { INK } else { MUTED };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(14.))
        .h(px(76.))
        .w(px(400.))
        .rounded(px(18.))
        .bg(if on { rgba((GREEN << 8) | 0xff) } else { rgba(SURFACE_HI) })
        .when(on, |d| d.shadow(glow(GREEN)).cursor_pointer().hover(|s| s.opacity(0.88)))
        .child(icon(icon_name, 28., fg))
        .child(text(25., FontWeight::BOLD, fg, label.to_string()))
}

fn tile(icon_name: &str, label: &str, value: String, value_color: u32, sub: String) -> Div {
    card()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(icon_name, 15., GREEN))
                .child(text(11., FontWeight::BOLD, MUTED, label.to_string())),
        )
        .child(text(28., FontWeight::BOLD, value_color, value))
        .child(caption(sub))
}

fn legend(color: u32, label: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(div().size(px(8.)).rounded(px(4.)).bg(rgb(color)))
        .child(text(11., FontWeight::BOLD, color, label.to_string()))
}

fn pill(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(14.))
        .py(px(7.))
        .rounded(px(8.))
        .cursor_pointer()
        .bg(if active { rgba((GREEN << 8) | 0x2e) } else { rgba(SURFACE_HI) })
        .hover(|s| s.opacity(0.8))
        .child(text(12., FontWeight::BOLD, if active { GREEN } else { MUTED }, label))
}

// ---------------------------------------------------------------- view

struct Dashboard {
    state: State,
    banner: PathBuf,
    logo: PathBuf,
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
        let assets = widgets::assets_dir();
        // Your own picture wins: put an "assets" folder with banner.jpg or banner.png next to the .exe.
        let banner = ["banner.jpg", "banner.png"].iter().map(|f| assets.join(f)).find(|p| p.exists()).unwrap_or_else(|| bundle::dir().join("assets/banner.png"));
        Self { state, banner, logo: assets.join("logo.png"), show_setup: false, show_places: false, dup, ip_focus: cx.focus_handle(), user_focus: cx.focus_handle() }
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

    fn titlebar(&self, s: &Shared) -> Div {
        let control = |id: &'static str, icon_name: &'static str, danger: bool| {
            div()
                .id(id)
                .w(px(46.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .hover(move |st| st.bg(if danger { rgba(0xe5484dff) } else { rgba(SURFACE_HI) }))
                .child(icon(icon_name, 14., MUTED))
        };
        div()
            .h(px(40.))
            .flex_none()
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .pl(px(16.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(img(self.logo.clone()).size(px(20.)).flex_none())
                    .child(text(12., FontWeight::BOLD, TEXT, "LOL ROUTE"))
                    .child(caption(s.busy.unwrap_or("").to_string()).text_color(rgb(CYAN))),
            )
            // Native hit-test areas: Windows itself minimizes, maximizes/restores and closes.
            .child(control("win-min", "minus", false).window_control_area(WindowControlArea::Min))
            .child(control("win-max", "square", false).window_control_area(WindowControlArea::Max))
            .child(control("win-close", "close", true).window_control_area(WindowControlArea::Close))
    }

    fn header(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
        let all = s.settings.all_traffic();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(text(20., FontWeight::BOLD, TEXT, "CONNECT"))
            .child(div().flex_1())
            .child(pill("game-all", "ALL GAMES", all).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.set_game("all", cx))))
            .child(pill("game-lol", "LEAGUE ONLY", !all).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.set_game("lol", cx))))
            .children((!s.connected && s.busy.is_none()).then(|| {
                pill("change-vps", "CHANGE VPS", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                    t.show_setup = true;
                    t.state.lock().unwrap().setup_msg.clear();
                    cx.notify();
                }))
            }))
    }

    fn banner(&self, s: &Shared) -> Div {
        let all = s.settings.all_traffic();
        div()
            .relative()
            .h(px(150.))
            .flex_none()
            .rounded(px(16.))
            .overflow_hidden()
            .child(img(self.banner.clone()).absolute().top_0().left_0().w_full().h(px(150.)).rounded(px(16.)).object_fit(ObjectFit::Cover))
            .child(
                div()
                    .relative()
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(6.))
                    .px(px(28.))
                    .child(text(12., FontWeight::BOLD, CYAN, "THROUGH YOUR VPS"))
                    .child(text(38., FontWeight::BOLD, TEXT, if all { "ALL GAMES" } else { "LEAGUE OF LEGENDS" }).line_height(px(42.)))
                    .child(text(13., FontWeight::SEMIBOLD, TEXT, if all { "Works with every game. Pause big downloads: they use your VPS too" } else { "Only League uses your VPS. Everything else stays on your normal route" })),
            )
    }

    // ---- first steps: one thing at a time

    /// INSTALL > VPS > CONNECT, with the finished steps ticked.
    fn steps(now: usize) -> Div {
        div().flex().items_center().justify_center().gap(px(12.)).children(["INSTALL", "VPS", "CONNECT"].into_iter().enumerate().map(|(i, name)| {
            let (done, active) = (i + 1 < now, i + 1 == now);
            let color = if done || active { GREEN } else { MUTED };
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .when(i > 0, |d| d.child(div().w(px(44.)).h(px(2.)).bg(if done || active { rgb(GREEN) } else { rgba(SURFACE_HI) })))
                .child(
                    div()
                        .size(px(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(15.))
                        .bg(if active { rgba((GREEN << 8) | 0xff) } else { rgba((color << 8) | 0x26) })
                        .child(if done { icon("check", 16., GREEN).into_any_element() } else { text(13., FontWeight::BOLD, if active { INK } else { MUTED }, (i + 1).to_string()).into_any_element() }),
                )
                .child(text(13., FontWeight::BOLD, if active { TEXT } else { color }, name))
        }))
    }

    /// A message under the big button: orange when something needs attention.
    fn note(msg: &str, working: bool) -> Div {
        let good = msg.starts_with("Done") || msg.starts_with("Your VPS is ready") || msg.starts_with("Disconnected");
        div().min_h(px(44.)).max_w(px(680.)).text_center().child(text(14., FontWeight::SEMIBOLD, if good { GREEN } else if working { CYAN } else { ORANGE }, msg.to_string()))
    }

    fn install_screen(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
        let working = s.busy.is_some();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(26.))
            .child(Self::steps(1))
            .child(div().mt(px(18.)).size(px(96.)).flex().items_center().justify_center().rounded(px(28.)).bg(rgba((GREEN << 8) | 0x26)).child(icon("shield", 46., GREEN)))
            .child(text(38., FontWeight::BOLD, TEXT, "INSTALL WIREGUARD"))
            .child(div().max_w(px(600.)).text_center().child(text(16., FontWeight::NORMAL, MUTED, "LoL Route needs this free program to connect. Press the button, then press Yes when Windows asks.")))
            .child(big_button("step-install", "shield", if working { "INSTALLING..." } else { "INSTALL" }, !working).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                backend::install_wireguard(t.state.clone());
                cx.notify();
            })))
            .child(Self::note(&s.setup_msg, working))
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
        div().flex_1().min_w_0().flex().flex_col().gap(px(6.)).child(caption(label.to_string())).child(
            div()
                .id(id)
                .track_focus(focus)
                .on_key_down(cx.listener(move |t, e: &KeyDownEvent, window, cx| t.type_in(field, e, window, cx)))
                .on_click(cx.listener(move |t, _: &ClickEvent, window, cx| {
                    window.focus(if field == Field::Ip { &t.ip_focus } else { &t.user_focus });
                    cx.notify();
                }))
                .h(px(48.))
                .flex()
                .items_center()
                .px(px(14.))
                .rounded(px(10.))
                .border_1()
                .border_color(if focused { rgb(GREEN) } else { rgba(SURFACE_HI) })
                .bg(rgba(SURFACE))
                .cursor_text()
                .child(if value.is_empty() && !focused { text(16., FontWeight::NORMAL, MUTED, hint.to_string()) } else { text(16., FontWeight::BOLD, TEXT, value.to_string()) })
                .when(focused, |d| d.child(div().w(px(2.)).h(px(20.)).ml(px(1.)).bg(rgb(GREEN)))),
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
            0 => "TESTED JUST NOW".to_string(),
            m if m < 60 => format!("TESTED {m} MIN AGO"),
            m => format!("TESTED {} H AGO", m / 60),
        });
        let cell = |w: f32, t: String, color: u32| div().w(px(w)).flex_none().child(text(13., FontWeight::SEMIBOLD, color, t));
        let rows = list.iter().enumerate().map(|(i, p)| {
            let top = i == 0 && good;
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(42.))
                .px(px(16.))
                .rounded(px(10.))
                .bg(if top { rgba((GREEN << 8) | 0x26) } else { rgba(SURFACE) })
                .child(cell(44., (i + 1).to_string(), MUTED))
                .child(div().flex_1().min_w_0().child(text(14., FontWeight::BOLD, if top { GREEN } else { TEXT }, format!("{}  /  {}", p.provider, p.city))))
                .child(cell(130., format!("{} ms", p.ping), CYAN))
                .child(cell(110., format!("{} %", p.loss), if p.loss > 5 { RED } else { TEXT }))
                .child(cell(150., format!("+ ~{} ms", p.onward(target)), MUTED))
                .child(cell(110., format!("~{} ms", p.total(target)), GREEN))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(text(20., FontWeight::BOLD, TEXT, "BEST PLACE FOR A VPS"))
                    .child(div().flex_1())
                    .children(age.map(caption))
                    .child(button("places-back", "close", "BACK", Kind::Soft).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                        t.show_places = false;
                        cx.notify();
                    })))
                    .child(button("places-test", "refresh", if testing { "TESTING..." } else if s.places.is_some() { "TEST AGAIN" } else { "START TEST" }, if testing { Kind::Soft } else { Kind::Primary }).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                        backend::test_places(t.state.clone());
                        cx.notify();
                    }))),
            )
            .child(div().flex().items_center().gap(px(8.)).child(caption("YOUR GAME'S SERVERS ARE IN")).children(places::TARGETS.iter().map(|&c| {
                pill(c, c.to_uppercase(), c == target).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set(cx, |st| st.target = c.into())))
            })).child(div().flex_1()).child(caption("LEAGUE EUW: AMSTERDAM")))
            .child(text(16., FontWeight::BOLD, if testing { CYAN } else if good { GREEN } else { ORANGE }, advice))
            .when(!list.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .px(px(16.))
                        .child(div().w(px(44.)).flex_none())
                        .child(div().flex_1().child(caption("PROVIDER AND CITY")))
                        .child(div().w(px(130.)).flex_none().child(caption("PING FROM YOU")))
                        .child(div().w(px(110.)).flex_none().child(caption("LOST")))
                        .child(div().w(px(150.)).flex_none().child(caption("FROM THERE TO GAME")))
                        .child(div().w(px(110.)).flex_none().child(caption("TOTAL"))),
                )
            })
            .child(div().id("places").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(6.)).children(rows))
            .child(caption("PING IS MEASURED TO A PUBLIC SERVER IN THE SAME DATA CENTRE. THE WAY FROM THERE TO THE GAME IS A ROUGH GUESS FROM THE DISTANCE. CHECK PRICES AND REGIONS WITH THE PROVIDER."))
    }

    fn vps_screen(&self, s: &Shared, window: &Window, cx: &mut Context<Self>) -> Div {
        let working = s.busy.is_some();
        let vps = &s.settings.vps;
        let key_name = std::path::Path::new(&vps.key_file).file_name().map(|n| n.to_string_lossy().into_owned());
        let login = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(caption("LOGIN"))
            .child(pill("login-password", "PASSWORD", key_name.is_none()).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.set(cx, |st| st.vps.key_file.clear()))))
            .child(pill("login-key", key_name.as_ref().map(|n| format!("KEY FILE: {n}")).unwrap_or_else(|| "KEY FILE...".into()), key_name.is_some()).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.pick_key_file(cx))))
            .child(div().flex_1())
            .child(caption(if key_name.is_some() { "The file your provider gave you" } else { "You type it in the window that opens" }));
        let form = card()
            .w(px(720.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(22.))
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .child(self.text_box(Field::Ip, "IP ADDRESS OF YOUR VPS", "203.0.113.5", &vps.ip, window, cx))
                    .child(self.text_box(Field::User, "USER (ROOT, UBUNTU, ...)", "root", &vps.user, window, cx)),
            )
            .child(login);
        let other = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(caption("NO SSH? USE YOUR PROVIDER'S CONSOLE:"))
            .child(pill("copy-command", "1. COPY SETUP COMMAND", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                if let Some(c) = backend::setup_command(&t.state) {
                    cx.write_to_clipboard(ClipboardItem::new_string(c));
                }
                cx.notify();
            })))
            .child(pill("paste-key", "2. PASTE KEY", false).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                let clip = cx.read_from_clipboard().and_then(|item| item.text());
                backend::import_key(t.state.clone(), clip);
                cx.notify();
            })));
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(20.))
            .child(Self::steps(2))
            .child(text(38., FontWeight::BOLD, TEXT, "CONNECT YOUR VPS").mt(px(10.)))
            .child(div().max_w(px(660.)).text_center().child(text(16., FontWeight::NORMAL, MUTED, "Use any VPS with Ubuntu or Debian. LoL Route logs in once, installs the relay and saves the key on this PC.")))
            .child(form)
            .child(big_button("step-vps", "bolt", if working { "SETTING UP..." } else { "SET UP MY VPS" }, !working).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                backend::setup_vps(t.state.clone());
                cx.notify();
            })))
            .child(Self::note(&s.setup_msg, working))
            .child(
                div().flex().items_center().gap(px(10.)).child(caption("NO VPS YET?")).child(pill("find-place", "FIND THE BEST PLACE TO GET ONE", true).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                    t.show_places = true;
                    cx.notify();
                }))),
            )
            .child(other)
            .when(self.show_setup && s.pinned.is_some() && !working, |d| {
                d.child(button("step-back", "close", "KEEP MY CURRENT VPS", Kind::Soft).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                    t.show_setup = false;
                    cx.notify();
                })))
            })
    }

    // ---- connect

    /// Is the VPS faster than the normal route? Shown before connecting, so a bad VPS is easy to spot.
    fn verdict(s: &Shared) -> (String, u32) {
        let port = s.pinned.as_ref().map(|p| p.port).unwrap_or(0);
        match (backend::typical(&s.relay), backend::typical(&s.direct)) {
            (None, _) if s.relay.len() >= 8 => (format!("YOUR VPS DOES NOT ANSWER. ALLOW UDP PORT {port} IN YOUR PROVIDER'S FIREWALL."), ORANGE),
            (None, _) => ("MEASURING...".into(), MUTED),
            (Some(r), None) => (format!("TO YOUR VPS: {r} MS"), CYAN),
            (Some(r), Some(d)) if r + 10 < d => (format!("TO YOUR VPS: {r} MS  /  NORMAL ROUTE TO AMSTERDAM: {d} MS"), GREEN),
            (Some(r), Some(d)) => (format!("TO YOUR VPS: {r} MS  /  NORMAL ROUTE TO AMSTERDAM: {d} MS. THIS VPS MAY ONLY HELP WITH PACKET LOSS."), ORANGE),
        }
    }

    /// Nothing but the Connect button until the connection works.
    fn connect_screen(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
        let working = s.busy.is_some();
        let (title, color) = match s.busy {
            Some("DISCONNECTING") => ("DISCONNECTING...", CYAN),
            Some(_) => ("CONNECTING...", CYAN),
            None => ("NOT CONNECTED", ORANGE),
        };
        let (verdict, verdict_color) = Self::verdict(s);
        div().size_full().flex().flex_col().gap(px(14.)).child(self.header(s, cx)).child(self.banner(s)).child(
            card()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(18.))
                .child(Self::steps(3))
                .child(div().mt(px(10.)).size(px(84.)).flex().items_center().justify_center().rounded(px(26.)).bg(rgba((color << 8) | 0x26)).child(icon("shield", 42., color)))
                .child(text(40., FontWeight::BOLD, color, title))
                .child(text(16., FontWeight::NORMAL, MUTED, if working { "This can take up to a minute. Press Yes when Windows asks." } else { "You are on your normal internet route. Press CONNECT before you play." }))
                .child(big_button("connect", "bolt", if working { "PLEASE WAIT" } else { "CONNECT" }, !working).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.toggle(cx))))
                .child(text(13., FontWeight::BOLD, verdict_color, verdict))
                .child(Self::note(&s.message, working)),
        )
    }

    fn connected_screen(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
        let all = s.settings.all_traffic();
        let route: Vec<Option<u32>> = s.relay.iter().copied().collect();
        // meaningless while everything goes through the VPS, so it is left out then
        let direct: Vec<Option<u32>> = if all { vec![] } else { s.direct.iter().copied().collect() };
        let now = route.last().copied().flatten();
        let recent: Vec<u32> = route.iter().rev().take(12).flatten().copied().collect();
        let spiking = recent.len() > 3 && recent.iter().max().unwrap() - recent.iter().min().unwrap() > 25;
        let loss = self.dup.as_ref().map(|d| (d.raw.load(Relaxed), d.repaired.load(Relaxed))).filter(|l| l.0 != dup::NONE).map(|(raw, left)| (raw as f32 / 10., left as f32 / 10.));
        let busy = s.busy.is_some();

        let status = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(div().size(px(44.)).flex_none().flex().items_center().justify_center().rounded(px(12.)).bg(rgba((GREEN << 8) | 0x26)).child(icon("shield", 22., GREEN)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(if busy { text(26., FontWeight::BOLD, CYAN, "DISCONNECTING...") } else { text(26., FontWeight::BOLD, GREEN, "CONNECTED") })
                    .child(caption(s.message.to_uppercase()).truncate()),
            )
            .child(button("disconnect", "bolt", if busy { "PLEASE WAIT" } else { "DISCONNECT" }, Kind::Soft).h(px(56.)).min_w(px(230.)).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.toggle(cx))));

        let tiles = div()
            .flex()
            .gap(px(12.))
            .child(tile(
                "signal",
                "PING TO VPS",
                now.map(|v| format!("{v} MS")).unwrap_or_else(|| "-- MS".into()),
                CYAN,
                if spiking { "SPIKING / NOT YOUR IN-GAME PING" } else { "STABLE / NOT YOUR IN-GAME PING" }.into(),
            ))
            .child(match loss {
                Some((raw, left)) => tile("shield", "PACKET LOSS", format!("{left:.1} %"), if left > 2.0 { RED } else { GREEN }, format!("AFTER REPAIR / LINE LOSES {raw:.0} %")),
                None => tile("shield", "PACKET LOSS", "-- %".into(), TEXT, "APPEARS WHILE YOU PLAY".into()),
            })
            .child(tile("gamepad", if all { "ALL TRAFFIC" } else { "GAME TRAFFIC" }, fmt_bytes(s.bytes), TEXT, "THROUGH YOUR VPS".into()))
            .child(tile("timer", "CONNECTED FOR", fmt_elapsed(s.since), TEXT, "THIS SESSION".into()));

        let peak = direct.iter().chain(route.iter()).flatten().copied().max().unwrap_or(0);
        let max = ((peak as f32 * 1.25 / 50.0).ceil() * 50.0).max(150.0);
        let hidden = s.settings.hide_ip;
        let address = s.pinned.as_ref().map(|p| p.server.to_string()).unwrap_or_default();
        let chart_card = card()
            .flex_1()
            .min_h(px(150.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(text(12., FontWeight::BOLD, MUTED, "PING, LIVE"))
                    .child(text(13., FontWeight::BOLD, CYAN, if hidden { "IP HIDDEN".to_string() } else { address }))
                    .child(pill("hide-ip", if hidden { "SHOW IP" } else { "HIDE IP" }, hidden).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set(cx, |st| st.hide_ip = !hidden))))
                    .child(div().flex_1())
                    .children((!all).then(|| legend(CYAN, "NORMAL ROUTE TO AMSTERDAM")))
                    .child(legend(GREEN, "TO YOUR VPS")),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .gap(px(8.))
                    .child(div().w(px(48.)).flex_none().flex().flex_col().justify_between().children((0..4).map(|i| caption(format!("{:.0}MS", max * (3 - i) as f32 / 3.0)))))
                    .child(div().flex_1().h_full().child(chart(direct, route, max))),
            );
        div().size_full().flex().flex_col().gap(px(14.)).child(self.header(s, cx)).child(self.banner(s)).child(status).child(tiles).child(chart_card)
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.lock().unwrap().clone();
        let page = if backend::is_live(&s) {
            self.connected_screen(&s, cx)
        } else if !s.connected && !backend::has_wireguard() {
            self.install_screen(&s, cx)
        } else if !s.connected && (s.pinned.is_none() || self.show_setup) {
            if self.show_places { self.places_screen(&s, cx) } else { self.vps_screen(&s, window, cx) }
        } else {
            self.connect_screen(&s, cx)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(linear_gradient(160., linear_color_stop(rgb(0x0b141c), 0.), linear_color_stop(rgb(BG), 1.)))
            .text_color(rgb(TEXT))
            .font_family("Bahnschrift")
            .child(self.titlebar(&s))
            .child(div().flex_1().min_h_0().px(px(22.)).py(px(4.)).child(page))
            .child(
                div()
                    .h(px(26.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .child(text(11., FontWeight::NORMAL, MUTED, format!("Version {}  /  Open source, not made or endorsed by Riot Games  /  Made by", backend::VERSION)))
                    .child(
                        div()
                            .id("made-by")
                            .cursor_pointer()
                            .hover(|st| st.opacity(0.8))
                            .child(text(11., FontWeight::BOLD, GREEN, "aymenhamza.com"))
                            .on_click(|_, _, cx| cx.open_url("https://aymenhamza.com")),
                    ),
            )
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
            let bounds = Bounds::centered(None, size(px(1120.), px(840.)), cx);
            let handle = cx
                .open_window(
                    WindowOptions {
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
