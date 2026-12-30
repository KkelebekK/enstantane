//! Annotations: data, hit-testing and drawing. The same code paints the live canvas and the export.
use crate::gfx::*;
use crate::img::{blur_mask, Img};
use crate::ocr::Word;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

pub const COLORS: [u32; 8] = [0xED4236, 0xFF9400, 0xFFCC00, 0x33C759, 0x0A85FF, 0xB052DE, 0x17171C, 0xFFFFFF];
pub const WIDTHS: [f32; 3] = [2.0, 4.0, 7.0];
pub const STICKERS: [&str; 12] = ["✅", "❌", "⭐", "❤️", "👍", "👎", "😀", "😂", "🎉", "🔥", "⚠️", "👀"];
pub const FONTS: [f32; 12] = [10.0, 12.0, 14.0, 16.0, 19.0, 24.0, 28.0, 36.0, 48.0, 64.0, 72.0, 96.0];
const LEVELS: [f32; 5] = [0.4, 0.65, 1.0, 1.5, 2.2];

#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    Arrow { style: u8, seed: u32 },
    Line,
    Rect,
    Ellipse,
    Pen(Vec<P>),
    High,
    Solid,
    Blur { style: u8, level: u8, text: bool },
    Spot,
    Text { s: String, size: f32 },
    Num(u32),
    Sticker(u8),
    Pic(Pic),
}
#[derive(Clone)]
pub struct Pic(pub Arc<Img>);
impl std::fmt::Debug for Pic {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{:p}", Arc::as_ptr(&self.0))
    }
}
impl PartialEq for Pic {
    fn eq(&self, o: &Pic) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Mark {
    pub id: u32,
    pub kind: Kind,
    pub a: P,
    pub b: P,
    pub color: u8,
    pub width: f32, // image px
}

pub fn norm(a: P, b: P) -> R {
    r(a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs())
}
fn dist(p: P, q: P) -> f32 {
    (p.0 - q.0).hypot(p.1 - q.1)
}
fn seg_dist(p: P, a: P, b: P) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = dx * dx + dy * dy;
    let t = if l == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l).clamp(0.0, 1.0) };
    dist(p, (a.0 + dx * t, a.1 + dy * t))
}

impl Mark {
    pub fn boxy(&self) -> bool {
        matches!(self.kind, Kind::Rect | Kind::Ellipse | Kind::High | Kind::Solid | Kind::Blur { .. } | Kind::Spot | Kind::Sticker(_) | Kind::Pic(_))
    }
    pub fn liney(&self) -> bool {
        matches!(self.kind, Kind::Arrow { .. } | Kind::Line)
    }
    pub fn bounds(&self) -> R {
        match &self.kind {
            Kind::Pen(p) => {
                let f = |g: fn(f32, f32) -> f32, i: f32, s: fn(&P) -> f32| p.iter().map(s).fold(i, g);
                let (x0, y0) = (f(f32::min, 1e9, |p| p.0), f(f32::min, 1e9, |p| p.1));
                r(x0, y0, f(f32::max, -1e9, |p| p.0) - x0, f(f32::max, -1e9, |p| p.1) - y0).grow(self.width / 2.0)
            }
            Kind::Text { s, size } => {
                let t = layout(s, *size, SEMI, 0.0);
                r(self.a.0, self.a.1, t.w.max(4.0), t.h)
            }
            Kind::Num(_) => r(self.a.0 - self.width / 2.0, self.a.1 - self.width / 2.0, self.width, self.width),
            Kind::Arrow { .. } | Kind::Line => norm(self.a, self.b).grow(self.width),
            _ => norm(self.a, self.b),
        }
    }
    /// `tol` in image px. `ring`: rectangles only react near their edge.
    pub fn hit(&self, p: P, tol: f32, ring: bool) -> bool {
        match &self.kind {
            Kind::Arrow { .. } | Kind::Line => seg_dist(p, self.a, self.b) <= tol + self.width / 2.0,
            Kind::Pen(v) => v.windows(2).any(|s| seg_dist(p, s[0], s[1]) <= tol + self.width / 2.0) || v.first().is_some_and(|q| dist(*q, p) <= tol),
            Kind::Num(_) => dist(p, self.a) <= self.width / 2.0 + tol / 2.0,
            Kind::Text { .. } => self.bounds().grow(tol / 2.0).has(p.0, p.1),
            _ => {
                let b = self.bounds();
                let hollow = ring && !matches!(self.kind, Kind::Sticker(_) | Kind::Pic(_));
                b.grow(tol * 0.6).has(p.0, p.1) && !(hollow && b.w > 2.0 * tol && b.h > 2.0 * tol && b.grow(-tol).has(p.0, p.1))
            }
        }
    }
    pub fn shift(&mut self, dx: f32, dy: f32) {
        for p in [&mut self.a, &mut self.b] {
            p.0 += dx;
            p.1 += dy;
        }
        if let Kind::Pen(v) = &mut self.kind {
            v.iter_mut().for_each(|p| {
                p.0 += dx;
                p.1 += dy;
            });
        }
    }
    /// Handle positions: 8 around boxes, 2 on lines.
    pub fn handles(&self) -> Vec<P> {
        if self.liney() {
            vec![self.a, self.b]
        } else if self.boxy() {
            box_handles(&self.bounds())
        } else {
            vec![]
        }
    }
    pub fn drag_handle(&mut self, i: usize, from: &Mark, p: P, square: bool) {
        if self.liney() {
            if i == 0 {
                self.a = if square { snap45(self.b, p) } else { p }
            } else {
                self.b = if square { snap45(self.a, p) } else { p }
            }
            return;
        }
        let q = from.bounds();
        let (mut x0, mut y0, mut x1, mut y1) = (q.x, q.y, q.right(), q.bottom());
        if [0, 6, 7].contains(&i) {
            x0 = p.0
        }
        if [2, 3, 4].contains(&i) {
            x1 = p.0
        }
        if [0, 1, 2].contains(&i) {
            y0 = p.1
        }
        if [4, 5, 6].contains(&i) {
            y1 = p.1
        }
        if (matches!(self.kind, Kind::Pic(_)) != square) && i % 2 == 0 && q.w > 0.0 && q.h > 0.0 {
            let k = ((x1 - x0) / q.w).abs().max(((y1 - y0) / q.h).abs()).max(0.02);
            let (w, h) = (q.w * k, q.h * k);
            if [0, 6].contains(&i) { x0 = x1 - w } else { x1 = x0 + w }
            if [0, 2].contains(&i) { y0 = y1 - h } else { y1 = y0 + h }
        }
        self.a = (x0.min(x1), y0.min(y1));
        self.b = (x0.max(x1), y0.max(y1));
    }
}
pub fn box_handles(b: &R) -> Vec<P> {
    vec![(b.x, b.y), (b.cx(), b.y), (b.right(), b.y), (b.right(), b.cy()), (b.right(), b.bottom()), (b.cx(), b.bottom()), (b.x, b.bottom()), (b.x, b.cy())]
}
pub fn snap45(o: P, p: P) -> P {
    let (dx, dy) = (p.0 - o.0, p.1 - o.1);
    let (l, a) = (dx.hypot(dy), dy.atan2(dx));
    let s = std::f32::consts::FRAC_PI_4;
    let a = (a / s).round() * s;
    (o.0 + l * a.cos(), o.1 + l * a.sin())
}
/// Square corner for Shift-drags.
pub fn snap_sq(o: P, p: P) -> P {
    let d = (p.0 - o.0).abs().max((p.1 - o.1).abs());
    (o.0 + d.copysign(p.0 - o.0), o.1 + d.copysign(p.1 - o.1))
}

struct Rng(u32);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// Small cached bitmaps for blurred areas, plus uploaded pictures. Keyed by content, so dragging
/// a neighbour never recomputes anything.
#[derive(Default)]
pub struct Cache {
    blur: RefCell<HashMap<(i32, i32, i32, i32, u8, u8, u64), Arc<Img>>>,
    pub words: Option<Arc<Vec<Word>>>,
}

pub struct Paint<'a> {
    pub g: &'a Gfx,
    pub base: &'a Img,
    pub cache: &'a Cache,
    pub shadows: bool,
    pub s: f32, // capture scale
    pub spot: f32,
    /// view transform: image px -> surface px
    pub k: f32,
    pub off: P,
}

fn block(short: f32, level: u8) -> f32 {
    (10.0f32.max(short / 55.0) * LEVELS[level.min(4) as usize]).round().max(8.0)
}

/// Produce the replacement for `q`: returns a (possibly tiny) image to stretch over it.
fn blurred(base: &Img, q: (i32, i32, i32, i32), short: i32, style: u8, level: u8) -> Img {
    let (x, y, w, h) = q;
    if style == 2 {
        return erased(base, q);
    }
    let bs = block(short as f32, level);
    let cell = if style == 0 { bs } else { (bs / 2.0).max(6.0) };
    let (nw, nh) = (((w as f32 / cell).ceil() as i32).max(1), ((h as f32 / cell).ceil() as i32).max(1));
    let src = base.crop(&crate::sys::rc(x, y, x + w, y + h));
    let mut t = src.resize(nw, nh);
    // Noise makes the mosaic useless for guessing the text back.
    use std::hash::{BuildHasher, Hasher};
    let mut rng = Rng(std::collections::hash_map::RandomState::new().build_hasher().finish() as u32 | 1);
    for p in &mut t.px {
        let n = (rng.next() * 9.0) as i32;
        let f = |s: u32| (((*p >> s & 255) as i32 + n).clamp(0, 255) as u32) << s;
        *p = 0xff00_0000 | f(16) | f(8) | f(0);
    }
    if style == 0 {
        return t;
    }
    // Soft: blur the small version, then let the stretch interpolate.
    let mut ch: Vec<Vec<u8>> = (0..3).map(|c| t.px.iter().map(|p| (p >> (c * 8)) as u8).collect()).collect();
    let one = vec![255u8; t.px.len()];
    let mut wt = one.clone();
    blur_mask(&mut wt, nw as usize, nh as usize, 1);
    for c in &mut ch {
        blur_mask(c, nw as usize, nh as usize, 1);
    }
    for (i, p) in t.px.iter_mut().enumerate() {
        let f = |c: usize| ((ch[c][i] as u32 * 255) / (wt[i] as u32).max(1)).min(255) << (c * 8);
        *p = 0xff00_0000 | f(0) | f(1) | f(2);
    }
    t
}

/// Rebuild an area from the colours just outside its four edges.
fn erased(base: &Img, (x, y, w, h): (i32, i32, i32, i32)) -> Img {
    const N: i32 = 24;
    let t = (w.min(h) / 12).clamp(2, 8);
    let med = |x0: i32, y0: i32, x1: i32, y1: i32| -> Option<[f32; 3]> {
        let (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(base.w), y1.min(base.h));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let mut c: [Vec<u8>; 3] = Default::default();
        for yy in y0..y1 {
            for xx in x0..x1 {
                let p = base.at(xx, yy);
                for (i, v) in c.iter_mut().enumerate() {
                    v.push((p >> (i * 8)) as u8);
                }
            }
        }
        Some(c.map(|mut v| {
            let m = v.len() / 2;
            *v.select_nth_unstable(m).1 as f32
        }))
    };
    let (cw, ch) = (w as f32 / N as f32, h as f32 / N as f32);
    let sx = |i: i32| (x + (i as f32 * cw) as i32 - 2, x + ((i + 1) as f32 * cw).ceil() as i32 + 2);
    let sy = |i: i32| (y + (i as f32 * ch) as i32 - 2, y + ((i + 1) as f32 * ch).ceil() as i32 + 2);
    let top: Vec<_> = (0..N).map(|i| med(sx(i).0, y - t, sx(i).1, y)).collect();
    let bot: Vec<_> = (0..N).map(|i| med(sx(i).0, y + h, sx(i).1, y + h + t)).collect();
    let lef: Vec<_> = (0..N).map(|i| med(x - t, sy(i).0, x, sy(i).1)).collect();
    let rig: Vec<_> = (0..N).map(|i| med(x + w, sy(i).0, x + w + t, sy(i).1)).collect();
    let mut o = Img::new(N, N);
    for j in 0..N {
        for i in 0..N {
            let (u, v) = ((i as f32 + 0.5) / N as f32, (j as f32 + 0.5) / N as f32);
            // Interpolate along each axis, then weight the axis whose border is closer.
            let axis = |a: Option<[f32; 3]>, b: Option<[f32; 3]>, t: f32| match (a, b) {
                (Some(a), Some(b)) => Some([0, 1, 2].map(|k| a[k] * (1.0 - t) + b[k] * t)),
                (a, b) => a.or(b),
            };
            let vert = axis(top[i as usize], bot[i as usize], v);
            let hor = axis(lef[j as usize], rig[j as usize], u);
            let (dv, dh) = (v.min(1.0 - v) * h as f32 + 0.5, u.min(1.0 - u) * w as f32 + 0.5);
            let c = match (vert, hor) {
                (Some(a), Some(b)) => {
                    let (wa, wb) = (1.0 / dv, 1.0 / dh);
                    [0, 1, 2].map(|k| (a[k] * wa + b[k] * wb) / (wa + wb))
                }
                (a, b) => a.or(b).unwrap_or([128.0; 3]),
            };
            o.px[(j * N + i) as usize] = 0xff00_0000 | (c[2] as u32) << 16 | (c[1] as u32) << 8 | c[0] as u32;
        }
    }
    o
}

impl Paint<'_> {
    fn view(&self) {
        self.g.xform(self.k, self.off.0, self.off.1);
    }
    pub fn all(&self, ms: &[Mark]) {
        let last_spot = ms.iter().rposition(|m| m.kind == Kind::Spot);
        for (i, m) in ms.iter().enumerate() {
            self.one(m, &ms[..i]);
            if Some(i) == last_spot {
                self.dim(ms);
            }
        }
        self.g.xform(1.0, 0.0, 0.0);
    }
    /// Darken everything outside the union of the spotlight regions.
    fn dim(&self, ms: &[Mark]) {
        let img = r(0.0, 0.0, self.base.w as f32, self.base.h as f32);
        let rs: Vec<R> = ms
            .iter()
            .filter(|m| m.kind == Kind::Spot)
            .filter_map(|m| {
                let b = m.bounds();
                let (x, y) = (b.x.max(0.0), b.y.max(0.0));
                let (x1, y1) = (b.right().min(img.w), b.bottom().min(img.h));
                (x1 > x && y1 > y).then(|| r(x, y, x1 - x, y1 - y))
            })
            .collect();
        if rs.is_empty() {
            return;
        }
        // Slice into horizontal strips between all edges, fill the gaps.
        let mut ys: Vec<f32> = rs.iter().flat_map(|q| [q.y, q.bottom()]).chain([0.0, img.h]).collect();
        ys.sort_by(f32::total_cmp);
        ys.dedup();
        self.view();
        for y in ys.windows(2) {
            let mut on: Vec<(f32, f32)> = rs.iter().filter(|q| q.y < y[1] && q.bottom() > y[0]).map(|q| (q.x, q.right())).collect();
            on.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut x = 0.0;
            for (a, b) in on.into_iter().chain([(img.w, img.w)]) {
                if a > x {
                    self.g.clip(r(x, y[0], a - x, y[1] - y[0]));
                    self.g.fill(img, C(0, self.spot));
                    self.g.unclip();
                }
                x = x.max(b);
            }
        }
    }

    /// Cheap soft shadow: the same stroke, wider and fainter, a hair lower.
    fn shadow(&self, f: impl Fn(f32, C)) {
        if self.shadows {
            self.g.xform(self.k, self.off.0, self.off.1 + self.s * self.k);
            for i in (0..4).rev() {
                f(i as f32 * 1.6 * self.s, C(0, 0.11));
            }
            self.view();
        }
    }

    fn one(&self, m: &Mark, below: &[Mark]) {
        self.view();
        let g = self.g;
        let col = C(COLORS[m.color as usize & 7], 1.0);
        let w = m.width;
        match &m.kind {
            Kind::Line => {
                self.shadow(|e, c| g.line(m.a, m.b, w + e, c));
                g.line(m.a, m.b, w, col);
            }
            Kind::Rect => {
                let q = m.bounds();
                self.shadow(|e, c| g.stroke(q, w + e, c));
                g.stroke(q, w, col);
            }
            Kind::Ellipse => {
                let q = m.bounds();
                self.shadow(|e, c| g.ellipse(q, w + e, c));
                g.ellipse(q, w, col);
            }
            Kind::Pen(p) => {
                let g2 = path(|s| pen(s, p));
                self.shadow(|e, c| g.draw_path(&g2, w + e, c));
                g.draw_path(&g2, w, col);
            }
            Kind::Arrow { style, seed } => self.arrow(m, *style, *seed, col),
            Kind::High => {
                // white mixed with 42% colour, combined per channel with what is below
                let c = COLORS[m.color as usize & 7];
                let dark = self.is_dark(m.bounds());
                let mix = |s: u32| {
                    let v = (c >> s & 255) as f32;
                    (if dark { 0.5 * v } else { 255.0 - 0.42 * (255.0 - v) }) as u32
                };
                let c = mix(16) << 16 | mix(8) << 8 | mix(0);
                let f = || g.fill(m.bounds(), C(c, 1.0));
                if dark { g.lighten(f) } else { g.darken(f) }
            }
            Kind::Solid => g.fill(m.bounds(), col),
            Kind::Blur { style, level, text } => self.blur(m, *style, *level, *text, below),
            Kind::Spot => {}
            Kind::Text { s, size } => {
                let t = layout(s, *size, SEMI, 0.0);
                if self.shadows {
                    for (dx, dy) in [(0.0, 0.6), (0.0, 1.6), (-0.8, 1.0), (0.8, 1.0)] {
                        g.draw_text(&t, (m.a.0 + dx * self.s, m.a.1 + dy * self.s), C(0, 0.2));
                    }
                }
                g.draw_text(&t, m.a, col);
            }
            Kind::Num(n) => {
                let d = w;
                self.shadow(|e, c| g.circle(m.a, d / 2.0 + e / 2.0, c));
                g.circle(m.a, d / 2.0, C(0xFFFFFF, 0.92));
                g.circle(m.a, d / 2.0 - d * 0.05, col);
                let s = n.to_string();
                let size = d * if s.len() > 2 { 0.4 } else { 0.52 };
                let ink = if m.color == 7 { C(0x17171C, 1.0) } else { C(0xFFFFFF, 1.0) };
                g.text(&s, r(m.a.0 - d, m.a.1 - d * 1.02, 2.0 * d, 2.0 * d), size, BOLD, ink, Al::C);
            }
            Kind::Sticker(i) => {
                let q = m.bounds();
                let size = q.w.min(q.h) * 0.72;
                g.text(STICKERS[*i as usize % 12], q, size, EMOJI, C(0xFFFFFF, 1.0), Al::C);
            }
            Kind::Pic(p) => {
                if let Some(b) = g.bitmap(&p.0) {
                    g.image(&b, m.bounds(), None, 1.0, true);
                }
            }
        }
    }

    /// Is most of this area dark? Darkening would not show there.
    fn is_dark(&self, q: R) -> bool {
        const N: i32 = 24;
        let (mut dark, mut all) = (0, 0);
        for j in 0..N {
            for i in 0..N {
                let (x, y) = ((q.x + (i as f32 + 0.5) / N as f32 * q.w) as i32, (q.y + (j as f32 + 0.5) / N as f32 * q.h) as i32);
                if x >= 0 && y >= 0 && x < self.base.w && y < self.base.h {
                    let p = self.base.at(x, y);
                    all += 1;
                    dark += (((p >> 16 & 255) * 77 + (p >> 8 & 255) * 150 + (p & 255) * 29) >> 8 < 110) as i32;
                }
            }
        }
        dark * 2 > all
    }
    fn arrow(&self, m: &Mark, style: u8, seed: u32, col: C) {
        let (g, w) = (self.g, m.width);
        let (dx, dy) = (m.b.0 - m.a.0, m.b.1 - m.a.1);
        let len = dx.hypot(dy);
        if len < 0.5 {
            return;
        }
        let (ux, uy) = (dx / len, dy / len);
        let head = (4.2 * w).max(12.0).min(len * 0.72);
        let ang = 25.7f32.to_radians();
        let wing = |tip: P, sx: f32, sy: f32, side: f32| {
            let (s, c) = (ang * side).sin_cos();
            (tip.0 + (sx * c - sy * s) * head, tip.1 + (sx * s + sy * c) * head)
        };
        let (l, rr) = (wing(m.b, -ux, -uy, 1.0), wing(m.b, -ux, -uy, -1.0));
        let neck = (m.b.0 - ux * head * ang.cos(), m.b.1 - uy * head * ang.cos());
        match style {
            0 => {
                let (nx, ny) = (-uy * w / 2.0, ux * w / 2.0);
                let body = path(|s| {
                    s.start((m.a.0 - nx, m.a.1 - ny), true);
                    s.to((neck.0 - nx, neck.1 - ny));
                    let (p, q) = if (l.0 - neck.0) * nx + (l.1 - neck.1) * ny < 0.0 { (l, rr) } else { (rr, l) };
                    s.to(p);
                    s.to(m.b);
                    s.to(q);
                    s.to((neck.0 + nx, neck.1 + ny));
                    s.to((m.a.0 + nx, m.a.1 + ny));
                    s.arc((m.a.0 - nx, m.a.1 - ny), w / 2.0);
                    s.stop(true);
                });
                self.shadow(|e, c| {
                    g.fill_path(&body, c);
                    if e > 0.0 {
                        g.draw_path(&body, e, c)
                    }
                });
                g.fill_path(&body, col);
                g.draw_path(&body, (w * 0.18).min(2.0), col); // softens the corners
            }
            1 => {
                let p = path(|s| {
                    s.poly(&[m.a, neck], false);
                    s.poly(&[l, m.b, rr], true);
                });
                self.shadow(|e, c| g.draw_path(&p, w + e, c));
                g.draw_path(&p, w, col);
            }
            2 | 3 => {
                let p = path(|s| {
                    s.poly(&[m.a, m.b], false);
                    s.poly(&[l, m.b, rr], false);
                    if style == 3 {
                        s.poly(&[wing(m.a, ux, uy, 1.0), m.a, wing(m.a, ux, uy, -1.0)], false);
                    }
                });
                self.shadow(|e, c| g.draw_path(&p, w + e, c));
                g.draw_path(&p, w, col);
            }
            _ => {
                let mut rng = Rng(seed | 1);
                let mut wob = |a: P, b: P, n: usize, amp: f32| -> Vec<P> {
                    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                    let l = dx.hypot(dy).max(0.01);
                    (0..=n)
                        .map(|i| {
                            let t = i as f32 / n as f32;
                            let j = rng.next() * amp * (t * std::f32::consts::PI).sin();
                            (a.0 + dx * t - dy / l * j, a.1 + dy * t + dx / l * j)
                        })
                        .collect()
                };
                let n = ((len / (3.0 * w)) as usize).clamp(4, 24);
                let a1 = (0.35 * w).max(len * 0.012).min(len * 0.025);
                let a2 = (0.22 * w).min(head * 0.08);
                let (s1, s2, s3) = (wob(m.a, m.b, n, a1), wob(m.b, l, 3, a2), wob(m.b, rr, 3, a2));
                let p = path(|s| {
                    for v in [&s1, &s2, &s3] {
                        pen(s, v);
                    }
                });
                self.shadow(|e, c| g.draw_path(&p, w + e, c));
                g.draw_path(&p, w, col);
            }
        }
    }

    fn blur(&self, m: &Mark, style: u8, level: u8, text: bool, below: &[Mark]) {
        let q = m.bounds();
        let clamp = |q: &R| {
            let (x, y) = (q.x.floor().max(0.0) as i32, q.y.floor().max(0.0) as i32);
            let (x1, y1) = ((q.right().ceil() as i32).min(self.base.w), (q.bottom().ceil() as i32).min(self.base.h));
            (x, y, x1 - x, y1 - y)
        };
        let mut areas = vec![q];
        if let (true, Some(ws)) = (text, &self.cache.words) {
            areas.clear();
            let mut run: Option<(R, u32)> = None;
            let mut push = |q: R| {
                let (px, py) = (q.h * 0.6, q.h * 0.3);
                areas.push(r(q.x - px, q.y - py, q.w + 2.0 * px, q.h + 2.0 * py));
            };
            for w in ws.iter().filter(|w| w.q.x < q.right() && w.q.right() > q.x && w.q.y < q.bottom() && w.q.bottom() > q.y) {
                run = Some(match run {
                    Some((a, l)) if l == w.line && w.q.x - a.right() <= 1.5 * a.h => {
                        let (y0, y1) = (a.y.min(w.q.y), a.bottom().max(w.q.bottom()));
                        (r(a.x, y0, w.q.right() - a.x, y1 - y0), l)
                    }
                    Some((a, _)) => {
                        push(a);
                        (w.q, w.line)
                    }
                    None => (w.q, w.line),
                });
            }
            if let Some((a, _)) = run {
                push(a);
            }
        }
        if areas.is_empty() {
            areas.push(q); // no text recognised here: cover everything rather than nothing
        }
        for a in areas {
            let c = clamp(&a);
            if c.2 < 1 || c.3 < 1 {
                continue;
            }
            // Whatever lies under the area is part of what gets blurred, or it would shine through again.
            let near = a.grow(40.0);
            let over: Vec<usize> = (0..below.len())
                .filter(|i| {
                    let b = below[*i].bounds();
                    b.x < near.right() && b.right() > near.x && b.y < near.bottom() && b.bottom() > near.y
                })
                .collect();
            let tag = if over.is_empty() {
                0
            } else {
                use std::hash::{DefaultHasher, Hash, Hasher};
                let mut s = DefaultHasher::new();
                (self.shadows, self.cache.words.is_some()).hash(&mut s);
                over.iter().for_each(|i| format!("{:?}", below[*i]).hash(&mut s));
                s.finish()
            };
            let key = (c.0, c.1, c.2, c.3, style, if style == 2 { 0 } else { level }, tag);
            let hit = self.cache.blur.borrow().get(&key).cloned();
            let small = hit.unwrap_or_else(|| {
                let short = self.base.w.min(self.base.h);
                let made = if over.is_empty() {
                    blurred(self.base, c, short, style, level)
                } else {
                    let (ox, oy) = ((c.0 - 12).max(0), (c.1 - 12).max(0));
                    let part = self.base.crop(&crate::sys::rc(ox, oy, (c.0 + c.2 + 12).min(self.base.w), (c.1 + c.3 + 12).min(self.base.h)));
                    let s = Gfx::new(part.w, part.h);
                    s.lock(|px, st| {
                        for y in 0..part.h as usize {
                            px[y * st..y * st + part.w as usize].copy_from_slice(part.row(y as i32));
                        }
                    });
                    s.begin();
                    let sub = Paint { g: &s, base: self.base, cache: self.cache, shadows: self.shadows, s: self.s, spot: self.spot, k: 1.0, off: (-ox as f32, -oy as f32) };
                    over.iter().for_each(|i| sub.one(&below[*i], &below[..*i]));
                    s.xform(1.0, 0.0, 0.0);
                    s.end();
                    blurred(&s.to_img(), (c.0 - ox, c.1 - oy, c.2, c.3), short, style, level)
                };
                let made = Arc::new(made);
                let mut b = self.cache.blur.borrow_mut();
                if b.len() > 128 {
                    b.clear();
                }
                b.insert(key, made.clone());
                made
            });
            let Some(b) = self.g.bitmap(&small) else { continue };
            let dst = r(c.0 as f32, c.1 as f32, c.2 as f32, c.3 as f32);
            // Opaque underlay first: bilinear edges must never let the original through.
            self.g.image(&b, dst, None, 1.0, false);
            if style != 0 {
                self.g.image(&b, dst, None, 1.0, true);
            }
        }
    }
}

fn pen(s: &Sink, p: &[P]) {
    if p.is_empty() {
        return;
    }
    s.start(p[0], false);
    if p.len() < 3 {
        s.to(*p.last().unwrap());
    } else {
        for i in 1..p.len() - 1 {
            let m = ((p[i].0 + p[i + 1].0) / 2.0, (p[i].1 + p[i + 1].1) / 2.0);
            s.quad(p[i], m);
        }
        s.to(p[p.len() - 1]);
    }
    s.stop(false);
}

// ---- background, watermark, export ----

use crate::cfg::Cfg;

pub struct Deco {
    pub pad: f32,
    pub radius: f32,
    pub size: (i32, i32),
}
/// Canvas size once the background margin is added.
pub fn deco(c: &Cfg, w: i32, h: i32) -> Deco {
    let short = w.min(h) as f32;
    let pad = if c.back.kind == 0 { 0.0 } else { (short * (0.035 + 0.14 * c.margin)).max(24.0).round() };
    Deco { pad, radius: c.corners * 0.2 * short, size: (w + 2 * pad as i32, h + 2 * pad as i32) }
}

#[derive(Default)]
pub struct DecoCache {
    key: String,
    img: Option<Arc<Img>>,
    wm: Option<(String, Arc<Img>)>,
}
impl DecoCache {
    /// Background with the card shadow baked in, at up to `max` px on the long side.
    pub fn back(&mut self, c: &Cfg, w: i32, h: i32, s: f32, max: i32) -> Arc<Img> {
        let d = deco(c, w, h);
        let k = (max as f32 / d.size.0.max(d.size.1) as f32).min(1.0);
        let key = format!("{:?}{}x{}{}{}{}{}", c.back, w, h, c.margin, c.corners, c.back_blur, max);
        if let Some(i) = self.img.as_ref().filter(|_| key == self.key) {
            return i.clone();
        }
        let (bw, bh) = (((d.size.0 as f32 * k) as i32).max(1), ((d.size.1 as f32 * k) as i32).max(1));
        let g = Gfx::new(bw, bh);
        let full = r(0.0, 0.0, bw as f32, bh as f32);
        let pic = if c.back.kind == 3 { Img::load(std::path::Path::new(&c.back.path), 4096).ok() } else { None };
        g.begin();
        match (c.back.kind, &pic) {
            (1, _) => g.fill(full, C(c.back.a, 1.0)),
            (3, Some((p, _))) => {
                let k = (full.w / p.w as f32).max(full.h / p.h as f32);
                let (w, h) = (p.w as f32 * k, p.h as f32 * k);
                if let Some(b) = g.bitmap(p) {
                    g.image(&b, r((full.w - w) / 2.0, (full.h - h) / 2.0, w, h), None, 1.0, true);
                }
            }
            (3, None) => g.fill(full, C(0x3B404F, 1.0)),
            _ => g.gradient(full, c.back.a, c.back.b),
        }
        g.end();
        let mut o = g.to_img();
        let rad = c.back_blur * 0.035 * bw.min(bh) as f32;
        if rad >= 1.0 {
            o = soft(&o, rad);
        }
        // Card shadow: black 40%, 6 pt down, 22 pt blur.
        let sh = 4.0; // computed at quarter size, it is all low frequencies
        let (mw, mh) = ((bw as f32 / sh).ceil() as usize, (bh as f32 / sh).ceil() as usize);
        let mg = Gfx::new(mw as i32, mh as i32);
        let q = k / sh;
        mg.begin();
        mg.clear(C(0, 0.0));
        mg.fill_rr(r(d.pad * q, (d.pad + 6.0 * s) * q, w as f32 * q, h as f32 * q), d.radius * q, C(0xFFFFFF, 1.0));
        mg.end();
        let mut m: Vec<u8> = mg.to_img().px.iter().map(|p| (p >> 24) as u8).collect();
        blur_mask(&mut m, mw, mh, ((22.0 * s * q / 1.7) as usize).max(1));
        let at = |x: usize, y: usize| m[y.min(mh - 1) * mw + x.min(mw - 1)] as f32;
        for y in 0..bh as usize {
            let fy = (y as f32 / sh).max(0.0);
            let (y0, ty) = (fy as usize, fy.fract());
            for x in 0..bw as usize {
                let fx = x as f32 / sh;
                let (x0, tx) = (fx as usize, fx.fract());
                let a = (at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx) * (1.0 - ty) + (at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx) * ty;
                let p = &mut o.px[y * bw as usize + x];
                *p = crate::img::scale_px(*p, 256 - (a * 0.4) as u32) | 0xff00_0000;
            }
        }
        let o = Arc::new(o);
        self.key = key;
        self.img = Some(o.clone());
        o
    }

    /// Watermark, drawn in image coordinates on top of everything.
    pub fn mark(&mut self, g: &Gfx, c: &Cfg, w: i32, h: i32, s: f32, k: f32, off: P) {
        if c.wm == 0 || (c.wm == 1 && c.wm_text.trim().is_empty()) {
            return;
        }
        let short = w.min(h) as f32;
        // Rasterise once upright, then draw rotated.
        let key = format!("{}{}{}{}{}{}x{}{}", c.wm, c.wm_text, c.wm_path, c.wm_color, c.wm_size, w, h, c.shadows);
        if self.wm.as_ref().is_none_or(|m| m.0 != key) {
            let made = if c.wm == 1 {
                let size = (short * (0.02 + 0.14 * c.wm_size)).max(8.0);
                let t = layout(c.wm_text.trim(), size, SEMI, 0.0);
                let g = Gfx::new(t.w.ceil() as i32 + 8, t.h.ceil() as i32 + 8);
                g.begin();
                g.clear(C(0, 0.0));
                if c.shadows {
                    for (dx, dy) in [(0.0, 0.6), (0.0, 1.6), (-0.8, 1.0), (0.8, 1.0)] {
                        g.draw_text(&t, (4.0 + dx * s, 4.0 + dy * s), C(0, 0.2));
                    }
                }
                g.draw_text(&t, (4.0, 4.0), C(COLORS[c.wm_color as usize & 7], 1.0));
                g.end();
                Some(g.to_img())
            } else {
                Img::load(std::path::Path::new(&c.wm_path), 4096).ok().map(|(i, _)| {
                    let tw = w as f32 * (0.05 + 0.45 * c.wm_size);
                    i.resize(tw as i32, (tw * i.h as f32 / i.w as f32) as i32)
                })
            };
            let Some(i) = made else { return };
            self.wm = Some((key, Arc::new(i)));
        }
        let i = self.wm.as_ref().unwrap().1.clone();
        let (sn, cs) = c.wm_rot.to_radians().sin_cos();
        let (iw, ih) = (i.w as f32, i.h as f32);
        let (rw, rh) = (iw * cs.abs() + ih * sn.abs(), iw * sn.abs() + ih * cs.abs());
        let m = (short * 0.05).max(c.corners * 0.2 * short * 0.35);
        let fit = ((w as f32 - 2.0 * m) / rw).min((h as f32 - 2.0 * m) / rh).min(1.0);
        let (iw, ih, rw, rh) = (iw * fit, ih * fit, rw * fit, rh * fit);
        let pos = |i: u8, len: f32, sz: f32| match i { 0 => m + sz / 2.0, 1 => len / 2.0, _ => len - m - sz / 2.0 };
        let (cx, cy) = (pos(c.wm_pos % 3, w as f32, rw), pos(c.wm_pos / 3, h as f32, rh));
        let (vx, vy) = (off.0 + cx * k, off.1 + cy * k);
        if let Some(b) = g.bitmap(&i) {
            g.rotate_about(-c.wm_rot, (vx, vy));
            g.image(&b, r(vx - iw * k / 2.0, vy - ih * k / 2.0, iw * k, ih * k), None, c.wm_opacity.clamp(0.05, 1.0), true);
            g.xform(1.0, 0.0, 0.0);
        }
    }
}

fn soft(i: &Img, rad: f32) -> Img {
    // Shrink, box-blur, let bilinear bring it back.
    let k = (rad / 4.0).max(1.0);
    let (w, h) = (((i.w as f32 / k) as i32).max(2), ((i.h as f32 / k) as i32).max(2));
    let mut t = i.resize(w, h);
    let mut wt = vec![255u8; t.px.len()];
    let n = (rad / k).round().max(1.0) as usize;
    blur_mask(&mut wt, w as usize, h as usize, n);
    let ch: Vec<Vec<u8>> = (0..3)
        .map(|c| {
            let mut v: Vec<u8> = t.px.iter().map(|p| (p >> (c * 8)) as u8).collect();
            blur_mask(&mut v, w as usize, h as usize, n);
            v
        })
        .collect();
    for (j, p) in t.px.iter_mut().enumerate() {
        let f = |c: usize| ((ch[c][j] as u32 * 255) / (wt[j] as u32).max(1)).min(255) << (c * 8);
        *p = 0xff00_0000 | f(0) | f(1) | f(2);
    }
    t.resize(i.w, i.h)
}

/// Flatten everything into the final image.
pub fn flatten(base: &Img, ms: &[Mark], cache: &Cache, dc: &mut DecoCache, c: &Cfg, s: f32, with_back: bool) -> Img {
    let plain = c.back.kind == 0 || !with_back;
    if ms.is_empty() && plain && c.corners <= 0.0 && c.wm == 0 {
        return base.clone();
    }
    let g = Gfx::new(base.w, base.h);
    g.lock(|px, st| {
        for y in 0..base.h as usize {
            px[y * st..y * st + base.w as usize].copy_from_slice(base.row(y as i32));
        }
    });
    g.begin();
    Paint { g: &g, base, cache, shadows: c.shadows, s, spot: c.spot, k: 1.0, off: (0.0, 0.0) }.all(ms);
    dc.mark(&g, c, base.w, base.h, s, 1.0, (0.0, 0.0));
    g.end();
    let mut o = g.to_img();
    drop(g);
    // Dimming must not add opacity to transparent parts of a window capture.
    for (p, b) in o.px.iter_mut().zip(&base.px) {
        if b >> 24 == 0 && ms.iter().all(|m| m.kind == Kind::Spot) {
            *p = 0;
        }
    }
    let d = deco(c, base.w, base.h);
    if d.radius > 0.0 {
        o.round_corners(d.radius);
    }
    if plain {
        return o;
    }
    let mut b = (*dc.back(c, base.w, base.h, s, i32::MAX)).clone();
    let pad = d.pad as i32;
    for y in 0..o.h {
        let i = ((y + pad) * b.w + pad) as usize;
        for (t, p) in b.px[i..i + o.w as usize].iter_mut().zip(o.row(y)) {
            let a = p >> 24;
            *t = if a == 255 { *p } else { p + crate::img::scale_px(*t, 256 - a - (a >> 7)) };
        }
    }
    b
}
