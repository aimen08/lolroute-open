//! The Options page.
use super::look::*;
use super::*;

impl Dashboard {
    pub(super) fn options_page(&self, s: &Shared, cx: &mut Context<Self>) -> Div {
        let (follows, voice) = (s.settings.follow, s.settings.voice);
        let follow = div().child(switch("opt-follow", follows).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.set(cx, |st| st.follow = !follows)))).child(word(follows));
        let talk = div().child(switch("opt-voice", voice).on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
            t.set(cx, |st| st.voice = !voice);
            games::choose(&t.state.lock().unwrap().settings.game, !voice);
        }))).child(word(voice));
        let free = !s.connected && s.busy.is_none();
        let vps = div()
            .child(low_button("opt-vps", "globe", "Change VPS", false, free).when(free, |d| d.on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.open_setup(false, cx)))))
            .child(low_button("opt-places", "clock", "Find the best place", false, free).when(free, |d| d.on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.open_setup(true, cx)))));
        let look = low_button("opt-look", "refresh", "Read again", false, !s.windows.busy).on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
            tune::refresh(&t.state);
            cx.notify();
        }));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_none().flex().items_center().gap(px(18.)).pb(px(14.)).border_b_1().border_color(rgb(RULE)).child(title("Options")).child(div().flex_1().min_w_0().child(strong(15., WAIT, s.windows.message.clone()).truncate())).child(look))
            .child(
                div()
                    .id("options")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .child(setting("Choose the game I open", "When you open a game from the list, it is chosen for you. If the connection would drop for that, the Play page asks first.", follow))
                    .child(setting("Discord with the game", "Voice takes the same road as your game. Not used for League and Valorant, where only Riot's servers use the VPS.", talk))
                    .child(setting("Your VPS", if free { "Use another one, or time the data centres of several providers from this PC." } else { "Disconnect first to change it." }, vps))
                    .children(Self::windows_rows(&s.windows, cx)),
            )
    }

    /// Windows' own settings: what is set now, and a way back.
    fn windows_rows(w: &crate::tune::Windows, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(now) = &w.now else {
            return vec![setting("Windows settings", if w.busy { "Reading them..." } else { "They could not be read." }, div())];
        };
        let free = !w.busy;
        let send = |what: String| {
            cx.listener(move |t: &mut Self, _: &ClickEvent, _, cx: &mut Context<Self>| {
                crate::tune::set(&t.state, what.clone());
                cx.notify();
            })
        };
        let choice = |id: (&'static str, usize), label: String, on: bool, what: String| pill(id, label, on).when(free && !on, |d| d.on_click(send(what)));
        let toggle = |id: &'static str, on: bool, what: &str| div().child(switch(id, on).when(free, |d| d.on_click(send(format!("{what}={}", if on { "off" } else { "on" }))))).child(word(on));
        let all = low_button("win-all", "check", "Use them all", false, free).when(free, |d| d.on_click(send("all".into())));
        let back = low_button("win-back", "refresh", "Put all back", false, free && now.saved).when(free && now.saved, |d| d.on_click(send("back".into())));
        let plans = div().children(now.plans.iter().enumerate().map(|(i, p)| choice(("win-plan", i), p.name.clone(), p.on, format!("power={}", p.id))));
        let mut rows = vec![
            setting("Windows settings", "Your values from before the first change are kept, so everything can be put back. Windows asks for permission.", div().child(all).child(back)),
            setting("Power plan", "High performance keeps the processor awake. It uses more electricity.", plans),
        ];
        if !now.card.is_empty() {
            let known = ["auto", "google", "cloudflare"];
            let mut dns = div().children(known.iter().zip(["Automatic", "Google", "Cloudflare"]).enumerate().map(|(i, (id, name))| choice(("win-dns", i), name.into(), now.dns == *id, format!("dns={id}"))));
            if !known.contains(&now.dns.as_str()) {
                dns = dns.child(choice(("win-dns", 9), now.dns.replace(',', ", "), true, String::new()));
            }
            let mut sizes = vec![1500, 1492];
            if !sizes.contains(&now.mtu) {
                sizes.push(now.mtu);
            }
            let mtu = div().children(sizes.into_iter().map(|n| choice(("win-mtu", n as usize), if n == 1500 { "1500, normal".into() } else { n.to_string() }, now.mtu == n, format!("mtu={n}"))));
            rows.push(setting("DNS", "Finds the address of a server. It does not change your ping in a match.", dns));
            rows.push(setting("Network packet size", "1492 suits lines that use PPPoE, as many DSL lines do. Game packets are far smaller.", mtu));
        }
        rows.push(setting("Windows Game Mode", "Windows has it on by itself.", toggle("win-mode", now.gamemode, "gamemode")));
        rows.push(setting("Game priority", "Games go before background work. Needs a restart of the PC.", toggle("win-prio", now.priority, "priority")));
        rows.push(setting("Network settings for games", "No packet limit while sound plays, and faster TCP answers. Most matches use UDP, so expect little. Needs a restart.", toggle("win-net", now.network, "network")));
        rows
    }
}
