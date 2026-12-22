//! Reusable drawing pieces: asset loading, the colours, the ping graph, number formatting.
use gpui::{
    AssetSource, Bounds, Div, Hsla, PathBuilder, Pixels, Result, SharedString, canvas, linear_color_stop, linear_gradient,
    point, prelude::*, div, px, quad, relative, rgb, rgba, size,
};
use std::{path::PathBuf, time::Instant};

pub const HISTORY: usize = 90;
pub const GROUND: u32 = 0x17191c;
pub const PAPER: u32 = 0xf4f5f0;
pub const SOFT: u32 = 0xa9aeab;
pub const RULE: u32 = 0x34383b;
pub const PANEL: u32 = 0x202427;
pub const LIME: u32 = 0xbbf64a;
/// Text on lime.
pub const DARK: u32 = 0x141814;
pub const WAIT: u32 = 0xffc46b;
pub const GOOD: u32 = 0x6fe79f;
pub const LOST: u32 = 0xff7d62;

pub fn alpha(color: u32, a: u32) -> gpui::Rgba {
    rgba((color << 8) | a)
}

pub struct Assets {
    pub base: PathBuf,
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        std::fs::read(self.base.join(path))
            .map(|data| Some(std::borrow::Cow::Owned(data)))
            .map_err(Into::into)
    }
    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

pub fn assets_dir() -> PathBuf {
    crate::bundle::dir().join("assets")
}

/// The lowest line of the ping graph, the distance between lines, and how many steps there are.
fn scale(data: &[Option<u32>], other: &[Option<u32>]) -> (u32, u32, u32) {
    let low = data.iter().chain(other).flatten().min().copied().unwrap_or(20);
    let high = data.iter().chain(other).flatten().max().copied().unwrap_or(60);
    let step = [10, 20, 50, 100, 200, 500].into_iter().find(|s| (high + s / 2).div_ceil(*s) - low.saturating_sub(s / 2) / s <= 5).unwrap_or(1000);
    let first = low.saturating_sub(step / 2) / step;
    (first * step, step, ((high + step / 2).div_ceil(step) - first).max(4))
}

/// The last minute and a half of ping. A cross marks a second in which a packet was lost.
/// `other` is a second, thinner line: the normal route.
fn trace(data: Vec<Option<u32>>, other: Vec<Option<u32>>) -> impl IntoElement {
    let (base, step, steps) = scale(&data, &other);
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            let (x, y, w, h) = (b.origin.x, b.origin.y, b.size.width, b.size.height);
            // the grid, as one path of short dashes
            let mut grid = PathBuilder::stroke(px(1.));
            let (wide, tall) = (f32::from(w), f32::from(h));
            for i in 0..=steps {
                let yy = y + h * (i as f32 / steps as f32);
                let mut at = 0.;
                while at < wide {
                    grid.move_to(point(x + px(at), yy));
                    grid.line_to(point(x + px((at + 3.).min(wide)), yy));
                    at += 7.;
                }
            }
            for i in 0..=6 {
                let xx = x + w * (i as f32 / 6.);
                let mut at = 0.;
                while at < tall {
                    grid.move_to(point(xx, y + px(at)));
                    grid.line_to(point(xx, y + px((at + 2.).min(tall))));
                    at += 6.;
                }
            }
            if let Ok(path) = grid.build() {
                window.paint_path(path, Hsla::from(alpha(PAPER, 0x2b)));
            }

            let n = HISTORY;
            let at = |i: usize, v: u32| {
                let f = ((v as f32 - base as f32) / (step * steps) as f32).clamp(0., 1.);
                point(x + w * ((n - data.len() + i) as f32 / (n - 1) as f32), y + h * (1. - f))
            };
            // the normal route, behind the other line
            let mut second = PathBuilder::stroke(px(1.8));
            let mut pen = false;
            for (i, v) in other.iter().enumerate() {
                let Some(v) = v else { pen = false; continue };
                let f = ((*v as f32 - base as f32) / (step * steps) as f32).clamp(0., 1.);
                let p = point(x + w * ((n - other.len() + i) as f32 / (n - 1) as f32), y + h * (1. - f));
                if pen { second.line_to(p) } else { second.move_to(p) }
                pen = true;
            }
            if other.iter().flatten().count() > 1 {
                if let Ok(path) = second.build() {
                    window.paint_path(path, Hsla::from(rgb(SOFT)));
                }
            }
            // runs of samples without a gap
            let mut from = 0;
            while from < data.len() {
                let Some(len) = data[from..].iter().position(|v| v.is_none()).or(Some(data.len() - from)) else { break };
                if len >= 2 {
                    let run: Vec<_> = (from..from + len).map(|i| at(i, data[i].unwrap_or(0))).collect();
                    let mut under = PathBuilder::fill();
                    under.move_to(point(run[0].x, y + h));
                    let mut line = PathBuilder::stroke(px(2.6));
                    line.move_to(run[0]);
                    for (i, p) in run.iter().enumerate() {
                        under.line_to(*p);
                        if i > 0 {
                            line.line_to(*p);
                        }
                    }
                    under.line_to(point(run[run.len() - 1].x, y + h));
                    under.close();
                    if let Ok(path) = under.build() {
                        window.paint_path(path, linear_gradient(180., linear_color_stop(Hsla::from(alpha(LIME, 0x58)), 0.), linear_color_stop(Hsla::from(alpha(LIME, 0x06)), 1.)));
                    }
                    if let Ok(path) = line.build() {
                        window.paint_path(path, Hsla::from(rgb(LIME)));
                    }
                }
                from += len + 1;
            }
            let mut lost = PathBuilder::stroke(px(1.));
            let mut cross = PathBuilder::stroke(px(3.5));
            let mut any = false;
            for i in (0..data.len()).filter(|i| data[*i].is_none()) {
                // on the line, at the height of the last answer before it (or the first one after)
                let Some(v) = data[..i].iter().rev().flatten().next().or_else(|| data[i..].iter().flatten().next()) else { continue };
                let c = at(i, *v);
                any = true;
                let mut yy = f32::from(c.y - y);
                while yy < tall {
                    lost.move_to(point(c.x, y + px(yy)));
                    lost.line_to(point(c.x, y + px((yy + 3.).min(tall))));
                    yy += 6.;
                }
                let d = px(5.);
                cross.move_to(point(c.x - d, c.y - d));
                cross.line_to(point(c.x + d, c.y + d));
                cross.move_to(point(c.x + d, c.y - d));
                cross.line_to(point(c.x - d, c.y + d));
            }
            if any {
                for path in [lost.build(), cross.build()].into_iter().flatten() {
                    window.paint_path(path, Hsla::from(rgb(LOST)));
                }
            }
            if let Some(Some(v)) = data.last() {
                let c = at(data.len() - 1, *v);
                for (r, a) in [(6., 0x50), (3.5, 0xff)] {
                    window.paint_quad(quad(Bounds { origin: point(c.x - px(r), c.y - px(r)), size: size(px(2. * r), px(2. * r)) }, px(r), Hsla::from(alpha(LIME, a)), px(0.), gpui::transparent_black(), Default::default()));
                }
            }
        },
    )
    .size_full()
}

/// The graph with its numbers: ms on the left, seconds below.
pub fn graph(data: Vec<Option<u32>>, other: Vec<Option<u32>>) -> Div {
    let (base, step, steps) = scale(&data, &other);
    let small = |s: String| div().text_size(px(12.)).text_color(rgb(SOFT)).child(s).line_height(px(16.));
    div()
        .flex_1()
        .min_h(px(90.))
        .relative()
        .child(div().absolute().left(px(32.)).right(px(9.)).top(px(9.)).bottom(px(28.)).child(trace(data, other)))
        .child(
            div().absolute().left_0().w(px(24.)).top(px(1.)).bottom(px(36.)).children((0..=steps).map(|i| {
                div().absolute().right_0().top(relative(i as f32 / steps as f32)).child(small((base + step * (steps - i)).to_string()))
            })),
        )
        .child(
            div().absolute().left(px(32.)).right(px(9.)).bottom_0().h(px(16.)).children(["90s ago", "75s", "60s", "45s", "30s", "15s", "Now"].into_iter().enumerate().map(|(i, s)| {
                let label = div().absolute().w(px(60.)).flex();
                match i {
                    0 => label.left_0(),
                    6 => label.right_0().justify_end(),
                    _ => label.left(relative(i as f32 / 6.)).ml(px(-30.)).justify_center(),
                }
                .child(small(s.into()))
            })),
        )
}

pub fn fmt_bytes(b: u64) -> String {
    match b {
        0..=1023 => format!("{b} B"),
        1024..=1_048_575 => format!("{:.1} KB", b as f64 / 1024.0),
        _ => format!("{:.1} MB", b as f64 / 1_048_576.0),
    }
}

pub fn fmt_elapsed(since: Option<Instant>) -> String {
    let secs = since.map(|t| t.elapsed().as_secs()).unwrap_or(0);
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

