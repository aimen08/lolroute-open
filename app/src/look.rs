//! The pieces the pages are made of.
use super::*;
use gpui::Stateful;

pub(super) fn small(s: impl Into<SharedString>) -> Div {
    text(13., FontWeight::NORMAL, SOFT, s).line_height(px(18.))
}

pub(super) fn strong(size_px: f32, color: u32, s: impl Into<SharedString>) -> Div {
    text(size_px, FontWeight::SEMIBOLD, color, s)
}

/// The round button. Solid lime = the one thing to press on a screen; outlined = the way out of it.
pub(super) fn button(id: impl Into<gpui::ElementId>, icon_name: &str, label: impl Into<SharedString>, solid: bool, on: bool) -> Stateful<Div> {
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
        .child(strong(17., ink, label))
}

/// The same, for the pages with more on them.
pub(super) fn low_button(id: impl Into<gpui::ElementId>, icon_name: &str, label: impl Into<SharedString>, solid: bool, on: bool) -> Stateful<Div> {
    let ink = if !on { SOFT } else if solid { DARK } else { PAPER };
    div()
        .id(id)
        .flex_none()
        .h(px(42.))
        .px(px(20.))
        .rounded(px(21.))
        .flex()
        .items_center()
        .gap(px(9.))
        .border_1()
        .border_color(rgb(if solid && on { LIME } else { RULE }))
        .when(solid && on, |d| d.bg(rgb(LIME)))
        .when(on, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
        .child(icon(icon_name, 16., ink))
        .child(strong(15., ink, label))
}

pub(super) fn pill(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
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
        .child(strong(14., if active { LIME } else { PAPER }, label))
}

pub(super) fn link(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    div().id(id).flex_none().cursor_pointer().hover(|st| st.opacity(0.75)).child(strong(14., PAPER, label).underline())
}

/// A text box: the hint while it is empty, and a caret while it is being typed in.
pub(super) fn typed(id: impl Into<gpui::ElementId>, focus: &FocusHandle, value: &str, hint: String, tall: f32, window: &Window) -> Stateful<Div> {
    let focused = focus.is_focused(window);
    div()
        .id(id)
        .track_focus(focus)
        .flex_1()
        .min_w_0()
        .h(px(tall))
        .flex()
        .items_center()
        .px(px(16.))
        .rounded(px(12.))
        .border_2()
        .border_color(rgb(if focused { LIME } else { RULE }))
        .bg(rgb(PANEL))
        .cursor_text()
        .when(!value.is_empty(), |d| d.child(strong(15., PAPER, value.to_string())))
        .when(focused, |d| d.child(div().w(px(2.)).h(px(19.)).ml(px(1.)).bg(rgb(LIME))))
        .when(value.is_empty(), |d| d.child(div().min_w_0().child(text(15., FontWeight::NORMAL, SOFT, hint).truncate())))
}

/// "Not connected (B): no answer." as "No answer. (Error B)": the title above already says the rest.
pub(super) fn plain(msg: &str) -> String {
    match msg.strip_prefix("Not connected (").and_then(|m| m.split_once("): ")) {
        Some((code, why)) if !why.is_empty() => {
            let mut c = why.chars();
            format!("{}{} (Error {code})", c.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default(), c.as_str())
        }
        _ => msg.to_string(),
    }
}

pub(super) fn title(s: &str) -> Div {
    text(32., FontWeight::BOLD, PAPER, s.to_string()).line_height(px(42.))
}

/// One line of the Options page: what it is on the left, the choices on the right.
pub(super) fn setting(name: &str, hint: &str, choices: Div) -> Div {
    div()
        .flex_none()
        .flex()
        .gap(px(40.))
        .py(px(20.))
        .border_b_1()
        .border_color(rgb(RULE))
        .child(div().w(px(330.)).flex_none().flex().flex_col().gap(px(4.)).child(text(17., FontWeight::BOLD, PAPER, name.to_string())).child(small(hint.to_string())))
        .child(choices.flex_1().min_w_0().flex().flex_wrap().items_center().gap(px(9.)))
}

pub(super) fn switch(id: &'static str, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(52.))
        .h(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .px(px(4.))
        .rounded(px(14.))
        .cursor_pointer()
        .bg(rgb(if on { LIME } else { RULE }))
        .when(on, |d| d.justify_end())
        .child(div().size(px(20.)).rounded(px(10.)).bg(rgb(if on { DARK } else { SOFT })))
}

pub(super) fn word(on: bool) -> Div {
    strong(15., SOFT, if on { "On" } else { "Off" })
}

/// A message about setting up: amber when something needs attention.
pub(super) fn note(msg: &str, working: bool) -> Div {
    let color = if msg.starts_with("Done") { GOOD } else if working { PAPER } else { WAIT };
    text(15., FontWeight::SEMIBOLD, color, msg.to_string()).line_height(px(21.))
}
