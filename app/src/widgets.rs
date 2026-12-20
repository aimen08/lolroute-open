//! Reusable drawing pieces: asset loading, the ping chart, number formatting.
use gpui::{
    AssetSource, Bounds, Hsla, PathBuilder, Pixels, Point, Result, SharedString, canvas,
    point, prelude::*, px, quad, rgb, rgba, size,
};
use std::{path::PathBuf, time::Instant};

pub const HISTORY: usize = 90;
pub const GREEN: u32 = 0x1fe074;
pub const CYAN: u32 = 0x2cb7ff;
pub const GRID: u32 = 0x1b2733;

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
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("assets")));
    // An assets folder beside the exe (your own banner) wins; else the copy unpacked from the exe.
    match beside_exe {
        Some(p) if p.exists() => p,
        _ => crate::bundle::dir().join("assets"),
    }
}


pub fn chart(direct: Vec<Option<u32>>, route: Vec<Option<u32>>, max: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let (x0, y0) = (bounds.origin.x, bounds.origin.y);
            let (w, h) = (bounds.size.width, bounds.size.height);
            for i in 0..4 {
                let y = y0 + h * (i as f32 / 3.0);
                window.paint_quad(quad(
                    Bounds { origin: point(x0, y), size: size(w, px(1.)) },
                    px(0.),
                    Hsla::from(rgb(GRID)),
                    px(0.),
                    gpui::transparent_black(),
                    Default::default(),
                ));
            }
            let place = |i: usize, len: usize, v: u32| -> Point<Pixels> {
                let slot = (HISTORY - len + i) as f32 / (HISTORY - 1) as f32;
                let frac = 1.0 - (v as f32 / max).min(1.0);
                point(x0 + w * slot, y0 + h * frac)
            };
            let mut draw = |data: &[Option<u32>], color: u32, fill: bool| {
                let mut segment: Vec<Point<Pixels>> = Vec::new();
                let mut segments = Vec::new();
                for (i, v) in data.iter().enumerate() {
                    match v {
                        Some(v) => segment.push(place(i, data.len(), *v)),
                        None => segments.push(std::mem::take(&mut segment)),
                    }
                }
                segments.push(segment);
                for seg in segments.iter().filter(|s| s.len() > 1) {
                    if fill {
                        let mut b = PathBuilder::fill();
                        b.move_to(point(seg[0].x, y0 + h));
                        for p in seg {
                            b.line_to(*p);
                        }
                        b.line_to(point(seg[seg.len() - 1].x, y0 + h));
                        b.close();
                        if let Ok(path) = b.build() {
                            window.paint_path(path, Hsla::from(rgba((color << 8) | 0x20)));
                        }
                    }
                    let mut b = PathBuilder::stroke(px(2.));
                    b.move_to(seg[0]);
                    for p in &seg[1..] {
                        b.line_to(*p);
                    }
                    if let Ok(path) = b.build() {
                        window.paint_path(path, Hsla::from(rgb(color)));
                    }
                }
                if let Some(last) = segments.last().and_then(|s| s.last()) {
                    window.paint_quad(quad(
                        Bounds {
                            origin: point(last.x - px(4.), last.y - px(4.)),
                            size: size(px(8.), px(8.)),
                        },
                        px(4.),
                        Hsla::from(rgb(color)),
                        px(0.),
                        gpui::transparent_black(),
                        Default::default(),
                    ));
                }
            };
            draw(&direct, CYAN, false);
            draw(&route, GREEN, true);
        },
    )
    .size_full()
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
    format!("{:02}H {:02}M {:02}S", secs / 3600, secs / 60 % 60, secs % 60)
}

