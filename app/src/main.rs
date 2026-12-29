#![windows_subsystem = "windows"]
//! LoL Route: set up your own VPS as a game relay, then connect through it.
mod backend;
mod bundle;
mod direct;
mod dup;
mod games;
mod league;
mod look;
mod matches;
mod net;
mod options;
mod packets;
mod places;
mod play;
mod setup;
mod split;
mod tray;
mod tune;
mod widgets;

use backend::{Shared, State};
use gpui::{
    App, Application, Bounds, ClickEvent, Context, Div, FocusHandle, FontWeight, KeyDownEvent, ObjectFit, SharedString, TitlebarOptions,
    Window, WindowBounds, WindowControlArea, WindowOptions, div, img, prelude::*, px, relative, rgb, size, svg,
};
use look::{small, strong};
use std::{
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
    thread,
    time::Duration,
};
use widgets::{DARK, GOOD, GROUND, LIME, LOST, PANEL, PAPER, RULE, SOFT, WAIT, alpha, fmt_bytes, fmt_elapsed, graph};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Play,
    Matches,
    Options,
}

// ---------------------------------------------------------------- small UI pieces

fn icon(name: &str, size_px: f32, color: u32) -> impl IntoElement {
    svg().path(format!("icons/{name}.svg")).size(px(size_px)).flex_none().text_color(rgb(color))
}

fn text(size_px: f32, weight: FontWeight, color: u32, s: impl Into<SharedString>) -> Div {
    div().text_size(px(size_px)).font_weight(weight).text_color(rgb(color)).child(s.into())
}

// ---------------------------------------------------------------- view

struct Dashboard {
    state: State,
    page: Page,
    /// The VPS screen was opened by hand, to change the VPS.
    show_setup: bool,
    show_places: bool,
    /// Loss statistics from the packet copier (present once a VPS is set up).
    dup: Option<Arc<dup::Stats>>,
    ip_focus: FocusHandle,
    user_focus: FocusHandle,
    /// The game that was open at the last look, to notice a new one.
    opened: Option<&'static str>,
    /// Play page: what is typed in the search box.
    search: String,
    search_focus: FocusHandle,
}

impl Dashboard {
    fn new(cx: &mut Context<Self>) -> Self {
        let settings = backend::Settings::load();
        let relay = backend::Relay::load();
        let dup = relay.as_ref().and_then(|r| r.start_duplicator());
        games::choose(&settings.game, settings.voice);
        games::watch();
        if settings.road() == "split" {
            backend::split_wait();
        }
        let state: State = Arc::new(Mutex::new(Shared { settings, pinned: relay, ..Default::default() }));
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
        Self { state, page: Page::Play, opened: None, search: String::new(), search_focus: cx.focus_handle(), show_setup: false, show_places: false, dup, ip_focus: cx.focus_handle(), user_focus: cx.focus_handle() }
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
        self.follow_game(cx);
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

    /// A game was opened: choose it, unless the connection would drop for that in the middle of its start.
    fn follow_game(&mut self, cx: &mut Context<Self>) {
        let now = games::open_game().map(|g| g.id);
        if now == self.opened {
            return;
        }
        self.opened = now;
        let Some(id) = now else { return };
        let (chosen, follow, free, on) = {
            let s = self.state.lock().unwrap();
            (s.settings.game.clone(), s.settings.follow, s.busy.is_none(), s.connected)
        };
        if follow && free && !games::covers(&chosen, id) && (!on || backend::road(&chosen) == backend::road(id)) {
            self.set_game(id, cx);
        }
    }

    fn set_game(&mut self, id: &'static str, cx: &mut Context<Self>) {
        backend::change(&self.state, id);
        cx.notify();
    }

    /// The VPS screen, or the location test in front of it.
    fn open_setup(&mut self, places: bool, cx: &mut Context<Self>) {
        (self.show_setup, self.show_places) = (true, places);
        self.state.lock().unwrap().setup_msg.clear();
        cx.notify();
    }

    /// One key press in a text box: any letters and spaces, up to 24.
    fn edit_text(into: &mut String, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let typed = match k.key.as_str() {
            "backspace" => {
                into.pop();
                String::new()
            }
            "v" if k.modifiers.control && !k.modifiers.alt => cx.read_from_clipboard().and_then(|c| c.text()).filter(|t| t.chars().count() <= 24).unwrap_or_default(),
            // Ctrl+Alt is how Windows reports AltGr, which types letters
            _ if k.modifiers.control != k.modifiers.alt => String::new(),
            "space" => " ".into(),
            _ => k.key_char.clone().unwrap_or_default(),
        };
        let room = 24usize.saturating_sub(into.chars().count());
        into.extend(typed.chars().filter(|c| !c.is_control()).take(room));
        cx.notify();
    }

    // ---- window chrome

    fn header(&self, tabs: bool, cx: &mut Context<Self>) -> Div {
        let pages = if tabs { &[(Page::Play, "tab-play", "Play"), (Page::Matches, "tab-matches", "Matches"), (Page::Options, "tab-options", "Options")][..] } else { &[] };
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
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .px(px(34.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(img(widgets::assets_dir().join("logo.png")).size(px(42.)).flex_none())
                    .child(text(23., FontWeight::BOLD, PAPER, "LoL Route"))
                    .child(div().ml(px(3.)).px(px(10.)).py(px(2.)).rounded(px(11.)).border_1().border_color(rgb(RULE)).child(small("Open source"))),
            )
            .children(pages.iter().map(|&(page, id, name)| {
                let here = self.page == page;
                div()
                    .id(id)
                    .h_full()
                    .px(px(17.))
                    .flex()
                    .items_center()
                    .relative()
                    .cursor_pointer()
                    .child(strong(16., if here { PAPER } else { SOFT }, name))
                    .when(here, |d| d.child(div().absolute().left(px(17.)).right(px(17.)).bottom_0().h(px(3.)).bg(rgb(LIME))))
                    .hover(|st| st.opacity(0.8))
                    .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                        t.page = page;
                        if page == Page::Options {
                            tune::refresh(&t.state);
                        }
                        cx.notify();
                    }))
            }))
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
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
            .child(small("Not made or endorsed by any game's maker"))
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.lock().unwrap().clone();
        // first steps before anything else
        let install = !s.connected && !backend::has_wireguard();
        let setup = !s.connected && (s.pinned.is_none() || self.show_setup);
        let page = if install {
            self.install_screen(&s, cx)
        } else if setup {
            if self.show_places { self.places_screen(&s, cx) } else { self.vps_screen(&s, window, cx) }
        } else {
            match self.page {
                Page::Play => self.play_page(&s, window, cx),
                Page::Matches => self.matches_page(&s),
                Page::Options => self.options_page(&s, cx),
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(GROUND))
            .text_color(rgb(PAPER))
            .font_family("Segoe UI")
            .child(self.header(!install && !setup, cx))
            .child(div().flex_1().min_h_0().px(px(34.)).pt(px(24.)).pb(px(18.)).child(page))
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
            let bounds = Bounds::centered(None, size(px(1200.), px(820.)), cx);
            let handle = cx
                .open_window(
                    WindowOptions {
                        window_min_size: Some(size(px(1080.), px(740.))),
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
