//! The first steps, one thing at a time: WireGuard, the VPS, and the test that finds the best place for one.
use super::look::*;
use super::*;
use crate::places;
use gpui::{ClipboardItem, KeyDownEvent, PathPromptOptions};

/// The boxes on the VPS screen.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    Ip,
    User,
}

impl Dashboard {
    // ---- first steps: one thing at a time

    /// The left side while setting up: the three steps, with the finished ones ticked.
    fn steps(now: usize) -> Div {
        let list = [("Install WireGuard", "Free, and only needed once"), ("Set up your VPS", "Your own server on a better road"), ("Connect", "Then start your game")];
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

    pub(super) fn install_screen(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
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

    pub(super) fn vps_screen(&self, s: &Shared, window: &Window, cx: &mut Context<Self>) -> Div {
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
    pub(super) fn places_screen(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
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

    /// Is the VPS faster than the normal route? Shown before connecting, so a bad VPS is easy to spot.
    pub(super) fn verdict(s: &Shared) -> (String, u32) {
        let port = s.pinned.as_ref().map(|p| p.port).unwrap_or(0);
        match (backend::typical(&s.relay), backend::typical(&s.direct)) {
            (None, _) if s.relay.len() >= 8 => (format!("Your VPS does not answer. Allow UDP port {port} in your provider's firewall."), WAIT),
            (None, _) => ("Measuring the ping to your VPS...".into(), SOFT),
            (Some(r), None) => (format!("To your VPS: {r} ms"), PAPER),
            (Some(r), Some(d)) if r + 10 < d => (format!("To your VPS: {r} ms. Normal route to Amsterdam: {d} ms."), GOOD),
            (Some(r), Some(d)) => (format!("To your VPS: {r} ms. Normal route to Amsterdam: {d} ms. Right now this VPS may only help with packet loss."), WAIT),
        }
    }
}
