//! The Play page: every game in a list on the left, the chosen one on a wide pattern with the one button on it, and
//! the live numbers below. And the Matches page.
use super::look::*;
use super::*;
use crate::{
    games::{self, Game, Road},
    league, matches,
};
use gpui::KeyDownEvent;

fn tile(g: &Game) -> Div {
    let d = div().size(px(38.)).flex_none().rounded(px(10.)).bg(alpha(g.color, 0x2c)).flex().items_center().justify_center();
    if g.short.is_empty() { d.child(icon("bolt", 19., g.color)) } else { d.child(text(12.5, FontWeight::BOLD, g.color, g.short)) }
}

/// What happens to the rest of the PC.
fn what(g: &Game) -> &'static str {
    match g.road {
        Road::Riot => "Only Riot's game servers go through your VPS",
        Road::Any => "Every game and voice chat, but not web and downloads",
        Road::Whole => "Everything goes through your VPS, downloads too",
        Road::Program if g.id == "auto" => "Whichever game of this list you open",
        Road::Program => "Only this game goes through your VPS",
    }
}

/// One number above the graph.
fn cell(label: &str, value: String, extra: Option<String>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .border_l_1()
        .border_color(rgb(RULE))
        .pl(px(18.))
        .child(small(label.to_string()))
        .child(strong(22., PAPER, value).line_height(px(29.)).truncate())
        .child(small(extra.unwrap_or_default()).min_h(px(18.)).truncate())
}

impl Dashboard {
    // ---- the list

    fn game_list(&self, s: &Shared, window: &Window, cx: &mut Context<Self>) -> Div {
        let (main, more) = games::GAMES.split_at(games::MAIN);
        // a game from further down comes to the top while it is chosen or open
        let up = |g: &&Game| s.settings.game == g.id || games::is_open(g.id);
        let looking = !self.search.trim().is_empty();
        let found = if looking { games::search(&self.search) } else { vec![] };
        let none = looking && found.is_empty();
        let near: Vec<&'static Game> = match (looking, none) {
            (true, true) => vec![games::by_id("all")],
            (true, _) => found,
            _ => std::iter::once(games::by_id("auto")).chain(more.iter().filter(up)).chain(main.iter().filter(|g| g.id != "auto")).collect(),
        };
        let mut far: Vec<&'static Game> = if looking { vec![] } else { more.iter().filter(|g| !up(g)).collect() };
        far.sort_by_key(|g| g.name.to_lowercase());
        let mut row = |g: &'static Game| {
            let chosen = s.settings.game == g.id;
            let open = games::is_open(g.id);
            let (note, color) = match (chosen, open) {
                (true, _) if s.connected && s.busy.is_none() => ("Through your VPS", LIME),
                (_, true) => ("Open now", GOOD),
                (true, _) => ("Chosen", SOFT),
                _ => ("", SOFT),
            };
            div()
                .id(g.id)
                .flex_none()
                .h(px(48.))
                .px(px(7.))
                .rounded(px(13.))
                .flex()
                .items_center()
                .gap(px(12.))
                .border_1()
                .border_color(if chosen { rgb(LIME) } else { alpha(LIME, 0) })
                .when(chosen, |d| d.bg(alpha(LIME, 0x16)))
                .when(!chosen, |d| d.cursor_pointer().hover(|st| st.bg(rgb(PANEL))))
                .child(tile(g))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(strong(14.5, PAPER, g.name).line_height(px(19.)).truncate())
                        .children((!note.is_empty()).then(|| text(12., FontWeight::NORMAL, color, note).line_height(px(15.)))),
                )
                .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                    t.search.clear();
                    t.set_game(g.id, cx);
                }))
        };
        let near: Vec<_> = near.into_iter().map(&mut row).collect();
        let far: Vec<_> = far.into_iter().map(&mut row).collect();
        let field = typed("game-search", &self.search_focus, &self.search, format!("Search {} games", games::count()), 42., window)
            .on_key_down(cx.listener(|t, e: &KeyDownEvent, window, cx| t.type_search(e, window, cx)))
            .on_click(cx.listener(|t, _: &ClickEvent, window, cx| {
                window.focus(&t.search_focus);
                cx.notify();
            }));
        let head = |t: String| div().flex_none().px(px(8.)).pt(px(14.)).pb(px(6.)).child(small(t));
        div()
            .w(px(252.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().flex_none().flex().child(field))
            .child(
                div()
                    .id("games")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(none.then(|| head("No such game here. This one works for nearly every game:".into())))
                    .children(near)
                    .children((!far.is_empty()).then(|| head(format!("{} more games", far.len()))))
                    .children(far),
            )
    }

    fn type_search(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "enter" => {
                let first = games::search(&self.search).first().map(|g| g.id);
                if let Some(id) = first.filter(|_| !self.search.trim().is_empty()) {
                    self.search.clear();
                    window.blur();
                    self.set_game(id, cx);
                }
            }
            "escape" => {
                self.search.clear();
                window.blur();
            }
            _ => Self::edit_text(&mut self.search, e, cx),
        }
        cx.notify();
    }

    // ---- the picture with the button

    fn hero(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
        let g = games::by_id(&s.settings.game);
        let busy = s.busy.is_some();
        let (head, color) = match s.busy {
            Some("DISCONNECTING") => ("Disconnecting", WAIT),
            Some("SWITCHING") => ("Switching", WAIT),
            Some(_) => ("Connecting", WAIT),
            None if s.connected => ("Connected", GOOD),
            None => ("Not connected", PAPER),
        };
        let label = match (busy, s.connected) {
            (true, _) => "Please wait",
            (_, true) => "Disconnect",
            _ => "Connect",
        };
        let light = if color == PAPER { 0x9aa09c } else { color };
        let state = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(div().size(px(20.)).flex_none().rounded(px(10.)).bg(alpha(light, 0x40)).flex().items_center().justify_center().child(div().size(px(11.)).rounded(px(6.)).bg(rgb(light))))
            .child(text(20., FontWeight::BOLD, color, head).line_height(px(26.)));
        div()
            .flex_none()
            .h(px(184.))
            .relative()
            // the picture fades to this colour on its left, so in a wide window it stays on the right, uncropped
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .overflow_hidden()
                    .bg(rgb(0x14171a))
                    .child(img(widgets::assets_dir().join(format!("look/{}-hero.jpg", g.scene))).absolute().top_0().right_0().h_full().w_full().max_w(px(860.)).object_fit(ObjectFit::Cover)),
            )
            .child(div().absolute().left(px(-8.)).right(px(-8.)).top(px(-8.)).bottom(px(-8.)).border_8().border_color(rgb(GROUND)).rounded(px(24.)))
            .child(div().absolute().top_0().left_0().size_full().rounded(px(19.)).border_1().border_color(rgb(if s.connected { LIME } else { RULE })))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(relative(0.68))
                    .pl(px(28.))
                    .py(px(18.))
                    .flex()
                    .flex_col()
                    .child(text(if g.name.len() > 21 { 27. } else { 36. }, FontWeight::BOLD, PAPER, g.name).line_height(px(44.)).truncate())
                    .child(div().max_w(px(400.)).child(text(15., FontWeight::NORMAL, 0xd6d9d6, what(g)).line_height(px(20.))))
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(20.))
                            .child(button("toggle", "power", label, !s.connected, !busy).on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.toggle(cx))))
                            .child(state),
                    ),
            )
    }

    /// A game is open that does not go through the VPS right now.
    fn offer(&self, s: &Shared, cx: &mut Context<Self>) -> Option<Div> {
        let open = games::open_game().filter(|g| s.busy.is_none() && !games::covers(&s.settings.game, g.id))?;
        let note = if s.connected && backend::road(open.id) != s.settings.road() { "Not during a match: the connection drops for a few seconds." } else { "" };
        Some(
            div()
                .flex_none()
                .mt(px(12.))
                .px(px(16.))
                .py(px(9.))
                .rounded(px(14.))
                .bg(alpha(LIME, 0x1c))
                .flex()
                .items_center()
                .gap(px(14.))
                .child(div().flex_1().min_w_0().child(strong(15., PAPER, format!("{} is open but not going through your VPS", open.name)).line_height(px(20.))).children((!note.is_empty()).then(|| small(note))))
                .child(pill("offer", "Switch to it", true).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set_game(open.id, cx)))),
        )
    }

    // ---- the numbers

    pub(super) fn play_page(&self, s: &Shared, window: &Window, cx: &mut Context<Self>) -> Div {
        // what went wrong, or what the app is doing right now; "all fine" needs no words
        let quiet = ["Connected", "Disconnected", "Your VPS is ready"].iter().any(|m| s.message.starts_with(m));
        let news = if quiet { "" } else { s.message.as_str() };
        let calm = s.busy.is_some();
        // League's own number, or only the way to the relay
        let whole = s.ping_source != league::Source::Unknown;
        // both lines mean the same: League's own delay is in the VPS's line, so it has to be in this one too
        let rest = s.direct_rest.filter(|_| whole);
        // with a game that has no fixed servers, Amsterdam says nothing about the match
        let direct: Vec<Option<u32>> = if s.settings.road() != "lol" { vec![] } else { s.direct.iter().map(|p| p.map(|p| p + rest.unwrap_or(0))).collect() };
        let with_direct = !direct.is_empty();
        let ping = s.shown.back().copied().flatten();
        let label = if whole { "In-game ping" } else { "Ping to your VPS" };
        let note = if whole { "From League itself" } else { "Your in-game ping is higher" };
        let big = div()
            .w(px(258.))
            .flex_none()
            .child(small(label))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(8.))
                    .child(text(66., FontWeight::BOLD, PAPER, ping.map(|p| p.to_string()).unwrap_or_else(|| "--".into())).font_family("Arial").line_height(px(66.)))
                    .child(strong(24., PAPER, "ms").line_height(px(40.))),
            )
            .child(small(note));

        let repaired = self.dup.as_ref().filter(|_| s.connected).map(|d| (d.raw.load(Relaxed), d.repaired.load(Relaxed))).filter(|l| l.0 != dup::NONE).map(|(raw, left)| (raw as f32 / 10., left as f32 / 10.));
        let last50: Vec<&Option<u32>> = s.relay.iter().rev().take(50).collect();
        let line_loss = (last50.len() >= 10).then(|| 100. * last50.iter().filter(|v| v.is_none()).count() as f32 / last50.len() as f32);
        let loss = match repaired {
            Some((raw, left)) => cell("Packet loss", format!("{left:.1} %"), Some(if raw > left { format!("was {raw:.0} % before repair") } else { "nothing to repair".into() })),
            None => cell("Packet loss", line_loss.map(|l| format!("{l:.0} %")).unwrap_or_else(|| "--".into()), Some("to your VPS".into())),
        };
        let time = cell("Time connected", fmt_elapsed(s.since), Some(format!("{} used", fmt_bytes(s.bytes))));
        // only the split tunnel sees where a game's packets go
        let cells = if s.settings.road() == "split" && !games::is_open("lol") {
            let server = match s.matched {
                Some(m) => cell("Match server", m.city.unwrap_or("Found").into(), Some(s.whole_way.map(|w| format!("{w} ms all the way")).unwrap_or_else(|| "does not answer pings".into()))),
                None => cell("Match server", "Waiting".into(), Some("for your match".into())),
            };
            vec![loss, server, time]
        } else {
            vec![loss, time]
        };
        let numbers = div().flex_none().pt(px(14.)).flex().items_start().gap(px(10.)).child(big).child(div().flex_1().min_w_0().pt(px(2.)).flex().gap(px(12.)).children(cells));

        // ---- the legend, one line above the graph
        let key = |mark: Div, label: &str| div().flex_none().flex().items_center().gap(px(7.)).child(mark).child(strong(13., SOFT, label.to_string()));
        let road = div()
            .flex_none()
            .mt(px(12.))
            .pt(px(10.))
            .pb(px(8.))
            .border_t_1()
            .border_color(rgb(RULE))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .child(strong(14., SOFT, "3 copies per packet, the fastest one counts").line_height(px(19.)))
            .child(div().flex_1())
            .children(with_direct.then(|| key(div().w(px(16.)).h(px(2.)).bg(rgb(SOFT)), if rest.is_some() { "Normal route (estimate)" } else { "Normal route to Amsterdam" })))
            .child(key(div().child(icon("cross", 13., LOST)), "Lost"));

        let route: Vec<Option<u32>> = s.shown.iter().copied().collect();
        let right = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.hero(s, cx))
            .child(self.vps_line(s, cx))
            .children(self.offer(s, cx))
            .children((!news.is_empty()).then(|| div().flex_none().pt(px(12.)).child(strong(15., if calm { PAPER } else { WAIT }, plain(news)).line_height(px(21.)))))
            // no moving graph before it is connected: people took that for a connection
            .map(|d| {
                if !backend::is_live(s) {
                    return d.child(Self::idle(s));
                }
                d.child(numbers).child(road).child(div().flex_1().min_h(px(90.)).relative().flex().flex_col().child(graph(route, direct)).children(self.port_button(s, cx)))
            });
        div().size_full().flex().gap(px(26.)).child(self.game_list(s, window, cx)).child(right)
    }

    /// The VPS in use, with its ping.
    fn vps_line(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
        let hidden = s.settings.hide_ip;
        let address = s.pinned.as_ref().filter(|_| !hidden).map(|p| strong(14., SOFT, p.server.to_string()).line_height(px(19.)));
        let ping = match s.relay.back() {
            Some(Some(ms)) => format!("{ms} ms"),
            Some(None) => "No reply".into(),
            None => "...".into(),
        };
        let change = (!s.connected && s.busy.is_none()).then(|| {
            link("change-vps", "Change VPS").on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.open_setup(false, cx)))
        });
        div()
            .flex_none()
            .mt(px(12.))
            .h(px(48.))
            .px(px(16.))
            .rounded(px(13.))
            .border_1()
            .border_color(rgb(RULE))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(icon("globe", 19., SOFT))
            .child(strong(15., PAPER, "Your VPS").line_height(px(20.)))
            .children(address)
            .child(link("hide-ip", if hidden { "Show IP" } else { "Hide IP" }).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set(cx, |st| st.hide_ip = !hidden))))
            .children(change)
            .child(div().flex_1())
            .child(small("Ping to it"))
            .child(strong(15., LIME, ping).line_height(px(20.)))
    }

    /// Below the button while there is no connection: is the VPS any good, or what the app does.
    fn idle(s: &Shared) -> Div {
        let (head, body, color) = match s.busy {
            Some("DISCONNECTING") => ("Press Yes when Windows asks", String::new(), SOFT),
            Some("SWITCHING") => ("Changing the tunnel", "This takes a few seconds.".into(), SOFT),
            Some(_) => ("Press Yes when Windows asks", "This can take up to a minute.".into(), SOFT),
            _ => {
                let (body, color) = Self::verdict(s);
                ("3 copies per packet", body, color)
            }
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().mt(px(14.)).relative().child(img(widgets::assets_dir().join("relay.png")).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Contain)))
            .child(
                div()
                    .flex_none()
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(text(24., FontWeight::BOLD, PAPER, head).line_height(px(32.)))
                    .child(div().max_w(px(600.)).child(strong(15.5, color, body).line_height(px(22.)).text_center())),
            )
    }

    /// In the corner of the graph: move the game to other ports.
    fn port_button(&self, s: &Shared, cx: &mut Context<Self>) -> Option<Div> {
        let stats = self.dup.clone().filter(|_| s.connected)?;
        let now = *stats.switch.lock().unwrap();
        let testing = matches!(now, dup::Switch::Asked | dup::Switch::Testing);
        let result = match now {
            dup::Switch::Done { at, .. } if at.elapsed().as_secs() >= 20 => None,
            dup::Switch::Done { from: dup::LOST.., moved: false, .. } => Some("No port answers right now".to_string()),
            dup::Switch::Done { moved: false, .. } => Some("Already on the fastest port".to_string()),
            dup::Switch::Done { from, to, .. } if from < dup::LOST => Some(format!("Switched, way to your VPS {from} to {to} ms")),
            dup::Switch::Done { to, .. } => Some(format!("Switched, way to your VPS {to} ms")),
            _ => None,
        };
        let press = div()
            .id("switch-port")
            .flex_none()
            .h(px(32.))
            .px(px(13.))
            .rounded(px(16.))
            .border_1()
            .border_color(rgb(RULE))
            .bg(rgb(PANEL))
            .flex()
            .items_center()
            .gap(px(7.))
            .when(!testing, |d| d.cursor_pointer().hover(|st| st.border_color(rgb(LIME))))
            .child(icon("refresh", 14., if testing { SOFT } else { LIME }))
            .child(strong(13., if testing { SOFT } else { PAPER }, if testing { "Testing ports..." } else { "Switch port" }))
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                stats.switch_port();
                cx.notify();
            }));
        Some(div().absolute().left(px(42.)).top(px(14.)).flex().items_center().gap(px(10.)).child(press).children(result.map(|r| div().px(px(8.)).py(px(3.)).rounded(px(8.)).bg(rgb(PANEL)).child(strong(13., LIME, r)))))
    }

    pub(super) fn matches_page(&self, s: &Shared) -> Div {
        const WIDTHS: [f32; 6] = [150., 90., 100., 115., 80., 120.];
        let row = |first: Div, rest: [Div; 6]| {
            div().flex_none().flex().items_center().px(px(14.)).child(div().flex_1().min_w_0().child(first)).children(rest.into_iter().enumerate().map(|(i, c)| div().w(px(WIDTHS[i])).flex_none().child(c)))
        };
        let rows = s.matches.iter().map(|m| {
            let g = games::GAMES.iter().find(|g| g.name == m.game);
            let to_relay = m.kind == "relay";
            row(
                div()
                    .flex()
                    .items_center()
                    .gap(px(13.))
                    .children(g.map(tile))
                    .child(div().min_w_0().child(strong(15., PAPER, m.game.clone()).line_height(px(20.)).truncate()).child(small(m.when.clone()))),
                [
                    strong(15., SOFT, if m.server.is_empty() { "Not known".into() } else { m.server.clone() }),
                    strong(15., SOFT, matches::length(m.secs)),
                    div().child(strong(16., PAPER, format!("{} ms", m.usual))).children(to_relay.then(|| small("to your VPS"))),
                    strong(15., if m.slow > m.usual + 30 { WAIT } else { PAPER }, format!("{} ms", m.slow)),
                    strong(15., if m.lost >= 1. { LOST } else { PAPER }, format!("{:.1} %", m.lost)),
                    strong(15., if m.relay { LIME } else { SOFT }, if m.relay { "Your VPS" } else { "Normal line" }),
                ],
            )
            .h(px(58.))
            .border_b_1()
            .border_color(rgb(RULE))
        });
        let empty = s.matches.is_empty();
        let lines: Vec<Div> = [("Through your VPS", true), ("On the normal line", false)]
            .into_iter()
            .filter_map(|(name, relay)| {
                // League only: the one game whose number means the same on both roads
                let mut v: Vec<u32> = s.matches.iter().filter(|m| m.game == games::GAMES[0].name && m.relay == relay && m.kind == "game").map(|m| m.usual).collect();
                v.sort();
                (!v.is_empty()).then(|| div().flex().items_end().gap(px(9.)).child(strong(24., if relay { LIME } else { PAPER }, format!("{} ms", v[v.len() / 2])).line_height(px(30.))).child(small(format!("{name}, {} League {}", v.len(), if v.len() == 1 { "match" } else { "matches" })).pb(px(3.))))
            })
            .collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(div().flex_none().flex().items_center().gap(px(30.)).child(title("Matches")).children(lines))
            .child(text(15., FontWeight::NORMAL, SOFT, "One line for every match of two minutes or more while this app is open. Only kept on this PC. Valorant is only seen when Automatic is chosen; with Whole PC only League is seen.").flex_none().line_height(px(22.)))
            .when(!empty, |d| d.child(row(small("Game"), [small("Server"), small("Length"), small("Usual ping"), small("Slowest 10 %"), small("Lost"), small("Road")])))
            .child(div().id("match-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().when(empty, |d| d.child(strong(16., SOFT, "No match yet. Play one and it shows up here.").py(px(16.)))).children(rows))
    }
}
