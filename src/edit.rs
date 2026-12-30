//! The editor window.
use crate::app::{self, Shot};
use crate::cfg::{self, Back};
use crate::gfx::*;
use crate::img::Img;
use crate::lang::t;
use crate::marks::*;
use crate::ocr::Word;
use crate::out;
use crate::sys::*;
use crate::ui::*;
use std::sync::Arc;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum T {
    Select, Arrow, Blur, Crop, Text, Sticker, Rect, High, Pen, Line, Oval, Num, Solid, Spot, Expand,
}
use T::*;
/// tool, label, key
const TOOLS: [(T, &str, &str); 15] = [
    (Select, "Select", "1"), (Arrow, "Arrow", "2"), (Blur, "Blur", "3"), (Crop, "Crop", "4"), (Text, "Text", "5"),
    (Sticker, "Sticker", "6"), (Rect, "Rectangle", "7"), (High, "Highlighter", "8"), (Pen, "Pen", "9"), (Line, "Line", "L"),
    (Oval, "Ellipse", "O"), (Num, "Number", "N"), (Solid, "Solid block", "B"), (Spot, "Spotlight", "S"), (Expand, "Expand canvas", "E"),
];
const GRADS: [(u32, u32); 5] = [(0x3378F5, 0x73D4FA), (0xFC5C6B, 0xFFBF59), (0x128F6E, 0x9EDE80), (0xA852F2, 0xFC8FA6), (0x3B404F, 0x8C99B3)];
const PALETTE: [u32; 20] = [
    0xF54236, 0xFF9400, 0xFFCC00, 0x8CDB40, 0x33C759, 0x1ABD9C, 0x26C7D9, 0x0A85FF, 0x5957D6, 0xB052DE,
    0xFF73A8, 0xE81F63, 0x8C634A, 0x1C2952, 0x0D0D0F, 0x404047, 0x8C8C94, 0xD9D9DE, 0xFFFFFF, 0xFCEDD9,
];

#[derive(Clone)]
struct Snap {
    img: Arc<Img>,
    marks: Vec<Mark>,
}

enum Drag {
    None,
    New { from: P, moved: bool },
    Move { last: P, before: Snap },
    Handle { i: usize, from: Mark, before: Snap },
    Crop { i: usize, from: R, start: P },
    Expand { side: (i32, i32), start: P },
    Words { from: P },
    Pan { last: P },
}

#[derive(PartialEq, Clone, Copy)]
enum Pop {
    None,
    Back,
    Water,
    More,
}

const JOB_WORDS: usize = 2;
const JOB_QR: usize = 3;
const T_CARET: usize = 5;

pub struct Edit {
    ui: Ui,
    shot: Shot,
    s: f32,
    img: Arc<Img>,
    gen: u32,
    asked: Option<u32>, // generation whose text was requested
    marks: Vec<Mark>,
    next: u32,
    sel: Option<u32>,
    tool: T,
    c: cfg::Cfg,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    clean: (Snap, String),
    drag: Drag,
    zoom: Option<f32>, // None = fit
    pan: P,
    pop: Pop,
    cache: Cache,
    deco: DecoCache,
    picked: Vec<usize>, // OCR words
    qr: Vec<String>,
    crop: R,
    grow: [i32; 4],
    fill: u8,
    typing: Option<(u32, Snap)>, // caption being edited
    caret_on: bool,
    view: Option<(u32, i32, i32, windows::Win32::Graphics::Direct2D::ID2D1Bitmap)>,
    down: P,
    area: R,
}

pub fn open(shot: Shot) {
    let m = mon_of_rect(&shot.at);
    let k = m.scale;
    let c = cfg::get();
    let (ww, wh) = (rw(&m.work) as f32, rh(&m.work) as f32);
    let minw = (780.0 * k).min(ww);
    let w = (shot.img.w as f32 + 150.0 * k).clamp(minw, (ww * 0.9).max(minw));
    let h = (shot.img.h as f32 + 190.0 * k).clamp((590.0 * k).min(wh), (wh * 0.9).max((590.0 * k).min(wh)));
    let (x, y) = (m.work.left + ((ww - w) / 2.0) as i32, m.work.top + ((wh - h) / 2.0) as i32);
    let first = Snap { img: shot.img.clone(), marks: vec![] };
    let mut e = Edit {
        ui: Ui::new(k), s: shot.scale, img: shot.img.clone(), gen: 0, asked: None, marks: vec![], next: 1, sel: None,
        tool: TOOLS.get(c.tool as usize).map(|x| x.0).filter(|x| ![Select, Crop, Expand].contains(x)).unwrap_or(Arrow),
        undo: vec![], redo: vec![], clean: (first, String::new()), drag: Drag::None, zoom: None, pan: (0.0, 0.0), pop: Pop::None,
        cache: Cache::default(), deco: DecoCache::default(), picked: vec![], qr: vec![], crop: R::default(), grow: [0; 4], fill: 0,
        typing: None, caret_on: true, view: None, down: (0.0, 0.0), area: R::default(), shot, c,
    };
    e.c.blur_level = e.c.blur_level.max(2);
    e.clean.1 = e.look();
    let hw = create(
        Spec { title: "Enstantane", style: WS_OVERLAPPEDWINDOW, ex: WINDOW_EX_STYLE(0), rect: rc(x, y, x + w as i32, y + h as i32), owner: None },
        Box::new(e),
    );
    dress(hw, true);
    app::editor_opened(hw);
    unsafe {
        let _ = PostMessageW(Some(hw), WM_APP, WPARAM(0), LPARAM(0)); // start OCR once visible
        let _ = ShowWindow(hw, SW_SHOWNORMAL);
    }
    focus(hw);
}

impl Edit {
    // ---- state ----
    fn look(&self) -> String {
        let c = &self.c;
        format!("{:?}{}{}{}{}{}{}{}{}{}{}{}{}", c.back, c.margin, c.corners, c.back_blur, c.wm, c.wm_text, c.wm_path, c.wm_color, c.wm_pos, c.wm_size, c.wm_opacity, c.wm_rot, c.shadows)
    }
    fn snap(&self) -> Snap {
        Snap { img: self.img.clone(), marks: self.marks.clone() }
    }
    fn push(&mut self, s: Snap) {
        self.undo.push(s);
        self.redo.clear();
        self.trim();
    }
    /// 60 steps, 256 MB of distinct bitmaps.
    fn trim(&mut self) {
        loop {
            let mut seen: Vec<*const Img> = vec![];
            let mut bytes = 0;
            for i in self.undo.iter().chain(&self.redo).flat_map(|s| std::iter::once(&s.img).chain(s.marks.iter().filter_map(|m| if let Kind::Pic(p) = &m.kind { Some(&p.0) } else { None }))) {
                if !seen.contains(&Arc::as_ptr(i)) {
                    seen.push(Arc::as_ptr(i));
                    bytes += i.px.len() * 4;
                }
            }
            if self.undo.len() > 60 || (bytes > 256 << 20 && self.undo.len() > 1) {
                self.undo.remove(0);
            } else {
                break;
            }
        }
    }
    fn restore(&mut self, h: HWND, s: Snap) {
        let img = !Arc::ptr_eq(&s.img, &self.img);
        self.marks = s.marks;
        self.sel = None;
        if img {
            self.set_img(h, s.img);
        }
    }
    fn set_img(&mut self, h: HWND, i: Arc<Img>) {
        self.img = i;
        self.gen += 1;
        self.view = None;
        self.cache = Cache::default();
        self.picked.clear();
        self.qr.clear();
        self.scan(h);
    }
    fn step(&mut self, h: HWND, back: bool) {
        self.commit(h);
        let Some(s) = (if back { self.undo.pop() } else { self.redo.pop() }) else { return };
        let now = self.snap();
        if back { self.redo.push(now) } else { self.undo.push(now) }
        self.restore(h, s);
        if self.tool == Crop {
            self.crop = self.full();
        }
    }
    fn dirty(&self) -> bool {
        !Arc::ptr_eq(&self.img, &self.clean.0.img) || self.marks != self.clean.0.marks || self.look() != self.clean.1
    }
    fn mark_clean(&mut self) {
        self.clean = (self.snap(), self.look());
    }
    fn full(&self) -> R {
        r(0.0, 0.0, self.img.w as f32, self.img.h as f32)
    }
    fn selected(&self) -> Option<usize> {
        self.sel.and_then(|id| self.marks.iter().position(|m| m.id == id))
    }
    fn renumber(&mut self) {
        let mut n = 0;
        for m in &mut self.marks {
            if let Kind::Num(k) = &mut m.kind {
                n += 1;
                *k = n;
            }
        }
    }
    fn scan(&self, h: HWND) {
        if self.c.read_qr {
            let (img, gen, t) = (self.img.clone(), self.gen, h.0 as isize);
            worker(move || post_box(t, JOB_QR, (gen, crate::ocr::qr(&img))));
        }
    }
    /// Text recognition is the most expensive thing here, so it only runs once something needs it.
    fn want_words(&mut self, h: HWND) {
        let need = self.tool == Select || (self.tool == Blur && self.c.blur_text) || self.marks.iter().any(|m| matches!(m.kind, Kind::Blur { text: true, .. }));
        if need && self.cache.words.is_none() && self.asked != Some(self.gen) {
            self.asked = Some(self.gen);
            let (img, gen, t) = (self.img.clone(), self.gen, h.0 as isize);
            worker(move || post_box(t, JOB_WORDS, (gen, crate::ocr::words(&img))));
        }
    }
    fn keep(&mut self) {
        let c = self.c.clone();
        cfg::set(|g| g.take_editor(&c));
    }

    // ---- geometry ----
    fn margins(&self) -> [f32; 4] {
        // left, top, right, bottom of extra canvas around the image, in image px
        if self.tool == Expand {
            return self.grow.map(|v| v as f32);
        }
        if self.tool == Crop {
            return [0.0; 4];
        }
        [deco(&self.c, self.img.w, self.img.h).pad; 4]
    }
    fn fit(&self) -> f32 {
        let m = if self.tool == Expand { [0.0; 4] } else { self.margins() };
        let (w, h) = (self.img.w as f32 + m[0] + m[2], self.img.h as f32 + m[1] + m[3]);
        let k = if self.tool == Expand { 0.8 } else { 1.0 };
        (self.area.w * k / w).min(self.area.h * k / h).min(1.0)
    }
    fn k(&self) -> f32 {
        self.zoom.unwrap_or_else(|| self.fit())
    }
    /// Top-left of the image on the surface.
    fn off(&self) -> P {
        let (k, a) = (self.k(), self.area);
        let (w, h) = (self.img.w as f32 * k, self.img.h as f32 * k);
        ((a.cx() - w / 2.0 + self.pan.0).round(), (a.cy() - h / 2.0 + self.pan.1).round())
    }
    fn to_img(&self, x: f32, y: f32) -> P {
        let (k, o) = (self.k(), self.off());
        ((x - o.0) / k, (y - o.1) / k)
    }
    fn clamp_pan(&mut self) {
        let k = self.k();
        let p = self.margins()[0];
        let (w, h) = ((self.img.w as f32 + 2.0 * p) * k, (self.img.h as f32 + 2.0 * p) * k);
        let (mx, my) = (((w - self.area.w) / 2.0).max(0.0), ((h - self.area.h) / 2.0).max(0.0));
        self.pan = (self.pan.0.clamp(-mx, mx), self.pan.1.clamp(-my, my));
    }
    fn zoom_at(&mut self, x: f32, y: f32, f: f32) {
        let p = self.to_img(x, y);
        self.zoom = Some((self.k() * f).clamp(0.05, 8.0));
        let q = self.off();
        let k = self.k();
        self.pan.0 += x - (q.0 + p.0 * k);
        self.pan.1 += y - (q.1 + p.1 * k);
        self.clamp_pan();
    }

    // ---- drawing ----
    fn frame(&mut self, h: HWND) {
        let cl = client(h);
        if rw(&cl) <= 0 || rh(&cl) <= 0 {
            return;
        }
        self.ui.k = win_scale(h);
        let had = self.ui.g.is_some();
        self.ui.surface(rw(&cl), rh(&cl));
        if !had {
            self.view = None;
        }
        let k = self.ui.k;
        let (w, hg) = (rw(&cl) as f32, rh(&cl) as f32);
        self.area = r(66.0 * k, 58.0 * k, w - 80.0 * k, hg - 58.0 * k - 62.0 * k);
        if self.view.as_ref().is_some_and(|v| v.0 != self.gen) {
            self.view = None;
        }
        self.ui.start();
        self.ui.g().clear(BACK);
        self.canvas();
        self.rail(h, hg);
        self.top(h, w);
        self.bottom(h, w, hg);
        match self.pop {
            Pop::Back => self.back_pop(h, w, hg),
            Pop::Water => self.water_pop(h, w, hg),
            _ => {}
        }
        self.ui.finish();
        self.ui.present(h);
    }

    fn canvas(&mut self) {
        let (z, o, a, k) = (self.k(), self.off(), self.area, self.ui.k);
        let (iw, ih) = (self.img.w as f32 * z, self.img.h as f32 * z);
        let q = r(o.0, o.1, iw, ih);
        let m = self.margins();
        self.ui.g().clip(a.grow(6.0 * k));
        // Backdrop
        if self.tool != Expand && self.tool != Crop && self.c.back.kind != 0 {
            let b = self.deco.back(&self.c, self.img.w, self.img.h, self.s, 1600);
            let g = self.ui.g();
            if let Some(b) = g.bitmap(&b) {
                g.image(&b, r(q.x - m[0] * z, q.y - m[1] * z, iw + 2.0 * m[0] * z, ih + 2.0 * m[1] * z), None, 1.0, true);
            }
        } else {
            let g = self.ui.g();
            if self.tool == Expand {
                let e = r(q.x - m[0] * z, q.y - m[1] * z, iw + (m[0] + m[2]) * z, ih + (m[1] + m[3]) * z);
                if self.fill == 0 { g.fill(e, C(0xFFFFFF, 1.0)) } else { g.checker(e, 8.0 * k) }
                g.stroke(e, 1.5 * k, C(ACCENT, 1.0));
            } else {
                g.checker(q, 8.0 * k);
            }
        }
        // The picture: scaled once per zoom level when shrunk, drawn straight when 1:1 or larger.
        let small = z < 0.999;
        let (vw, vh) = if small { ((iw.round() as i32).max(1), (ih.round() as i32).max(1)) } else { (self.img.w, self.img.h) };
        if self.view.as_ref().is_none_or(|v| v.1 != vw || v.2 != vh) {
            self.view = None;
            let g = self.ui.g();
            let b = if small { g.bitmap(&self.img.resize(vw, vh)) } else { g.bitmap(&self.img) };
            self.view = b.map(|b| (self.gen, vw, vh, b));
        }
        let rad = if self.tool == Expand || self.tool == Crop { 0.0 } else { deco(&self.c, self.img.w, self.img.h).radius * z };
        let g = self.ui.g.as_ref().unwrap();
        let (cache, img, marks, c) = (&self.cache, &self.img, &self.marks, &self.c);
        let editing = self.typing.as_ref().map(|t| t.0);
        let dc = &mut self.deco;
        let s = self.s;
        let view = &self.view;
        let mut body = || {
            if let Some(v) = view {
                g.image(&v.3, q, None, 1.0, z > 1.0 && z < 2.0);
            }
            let p = Paint { g, base: img, cache, shadows: c.shadows, s, spot: c.spot, k: z, off: o };
            if editing.is_some() {
                let ms: Vec<Mark> = marks.iter().filter(|m| Some(m.id) != editing).cloned().collect();
                p.all(&ms);
            } else {
                p.all(marks);
            }
            dc.mark(g, c, img.w, img.h, s, z, o);
        };
        if rad > 0.5 {
            g.clip_rr(q, rad, body);
        } else {
            g.clip(q);
            body();
            g.unclip();
        }
        self.overlay(q, z, o);
        self.ui.g().unclip();
    }

    fn overlay(&mut self, q: R, z: f32, o: P) {
        let k = self.ui.k;
        let v = |p: P| (o.0 + p.0 * z, o.1 + p.1 * z);
        let g = self.ui.g();
        if let Some(ws) = &self.cache.words {
            for &i in &self.picked {
                if let Some(w) = ws.get(i) {
                    let p = v((w.q.x, w.q.y));
                    g.fill(r(p.0 - 1.0, p.1 - 1.0, w.q.w * z + 2.0, w.q.h * z + 2.0), C(ACCENT, 0.32));
                }
            }
        }
        let dot = |p: P| {
            g.circle(p, 5.0 * k, C(0, 0.35));
            g.circle(p, 4.0 * k, C(0xFFFFFF, 1.0));
        };
        if self.typing.is_none() && self.tool != Crop && self.tool != Expand {
            if let Some(i) = self.selected() {
                let m = &self.marks[i];
                if !m.liney() {
                    let b = m.bounds();
                    let p = v((b.x, b.y));
                    g.stroke_dash(r(p.0, p.1, b.w * z, b.h * z).grow(3.0 * k), 1.5 * k, C(ACCENT, 1.0));
                }
                m.handles().into_iter().for_each(|p| dot(v(p)));
            }
            if self.tool == Spot {
                for m in self.marks.iter().filter(|m| m.kind == Kind::Spot && Some(m.id) != self.sel) {
                    let b = m.bounds();
                    let p = v((b.x, b.y));
                    g.stroke_dash(r(p.0, p.1, b.w * z, b.h * z), 1.0 * k, C(0xFFFFFF, 0.6));
                }
            }
        }
        if let Some((id, _)) = &self.typing {
            if let Some(m) = self.marks.iter().find(|m| m.id == *id) {
                if let Kind::Text { s, size } = &m.kind {
                    let l = layout(if s.is_empty() { t("Text") } else { s }, size * z, SEMI, 0.0);
                    let p = v(m.a);
                    let b = r(p.0, p.1, l.w.max(20.0 * k), l.h).grow(5.0 * k);
                    g.fill_rr(b, 5.0 * k, C(0, 0.25));
                    g.stroke_rr(b, 5.0 * k, 1.5 * k, C(ACCENT, 1.0));
                    g.draw_text(&l, p, C(COLORS[m.color as usize & 7], if s.is_empty() { 0.45 } else { 1.0 }));
                    if self.caret_on {
                        let x = if s.is_empty() { 0.0 } else { caret_x(&l, self.ui.caret) };
                        g.fill(r(p.0 + x, p.1 + 2.0, 1.5 * k, l.h - 4.0), C(0xFFFFFF, 1.0));
                    }
                }
            }
        }
        if self.tool == Crop {
            let c = self.crop;
            let p = v((c.x, c.y));
            let f = r(p.0, p.1, c.w * z, c.h * z);
            for s in [
                r(q.x, q.y, q.w, f.y - q.y),
                r(q.x, f.bottom(), q.w, q.bottom() - f.bottom()),
                r(q.x, f.y, f.x - q.x, f.h),
                r(f.right(), f.y, q.right() - f.right(), f.h),
            ] {
                if s.w > 0.0 && s.h > 0.0 {
                    g.fill(s, C(0, 0.5));
                }
            }
            for i in 1..3 {
                let (x, y) = (f.x + f.w * i as f32 / 3.0, f.y + f.h * i as f32 / 3.0);
                g.fill(r(x, f.y, 1.0, f.h), C(0xFFFFFF, 0.18));
                g.fill(r(f.x, y, f.w, 1.0), C(0xFFFFFF, 0.18));
            }
            g.stroke(f, 1.5 * k, C(0xFFFFFF, 1.0));
            box_handles(&f).into_iter().for_each(dot);
        }
        if self.tool == Expand {
            let m = self.grow.map(|v| v as f32 * z);
            let e = r(q.x - m[0], q.y - m[1], q.w + m[0] + m[2], q.h + m[1] + m[3]);
            box_handles(&e).into_iter().for_each(dot);
        }
    }

    fn rail(&mut self, h: HWND, hg: f32) {
        let k = self.ui.k;
        let room = hg - 58.0 * k - 14.0 * k;
        let bh = ((room - 12.0 * k) / 15.0).clamp(24.0 * k, 37.0 * k);
        let fits = (((room - 12.0 * k) / bh) as usize).min(15);
        let n = if fits < 15 { fits.max(4) - 1 } else { 15 };
        let q = r(12.0 * k, 52.0 * k, 44.0 * k, bh * (if n < 15 { n + 1 } else { 15 }) as f32 + 10.0 * k);
        let g = self.ui.g();
        g.fill_rr(q, 11.0 * k, PANEL);
        g.stroke_rr(q.grow(-0.5), 11.0 * k, 1.0, EDGE);
        self.ui.block(1, q);
        let mut pick = None;
        for (i, (tool, name, key)) in TOOLS.iter().take(n).enumerate() {
            let b = r(q.x + 5.0 * k, q.y + 5.0 * k + i as f32 * bh, 34.0 * k, bh - 2.0 * k);
            let id = 100 + i as u32;
            let on = *tool == self.tool;
            if self.ui.icon_btn(id, b, 0x20, &format!("{}  {key}", t(name)), on, true) {
                pick = Some(*tool);
            }
            glyph(self.ui.g(), *tool, (b.cx(), b.cy()), k * (bh / (37.0 * k)).clamp(0.8, 1.0), if on { C(0xA9C4FF, 1.0) } else { INK });
            self.ui.g().text(key, r(b.x, b.y, b.w - 3.0 * k, 11.0 * k), 7.5 * k, REG, C(0xFFFFFF, 0.38), Al::R);
        }
        if n < 15 {
            let b = r(q.x + 5.0 * k, q.y + 5.0 * k + n as f32 * bh, 34.0 * k, bh - 2.0 * k);
            let on = TOOLS[n..].iter().any(|x| x.0 == self.tool);
            if self.ui.icon_btn(140, b, 0xE712, t("More tools"), on, true) {
                self.pop = Pop::More;
            }
        }
        if let Some(p) = pick {
            self.set_tool(h, p);
        }
        if self.pop == Pop::More {
            self.pop = Pop::None;
            unsafe {
                let _ = PostMessageW(Some(h), WM_APP, WPARAM(2), LPARAM(n as isize));
            }
        }
    }

    fn top(&mut self, h: HWND, w: f32) {
        let k = self.ui.k;
        let y = 12.0 * k;
        let b = 32.0 * k;
        let mut x = w - 14.0 * k;
        let mut post = 0;
        x -= 92.0 * k;
        if self.ui.primary(200, r(x, y, 92.0 * k, b), t("Copy")) {
            post = 1;
        }
        self.ui.tip(200, format!("{}  Enter", t("Copy")));
        x -= 92.0 * k;
        if self.ui.btn(201, r(x, y, 84.0 * k, b), t("Save"), false, true) {
            post = 2;
        }
        self.ui.tip(201, "Ctrl+S");
        let icons = [
            (202, 0xE792, t("Save as…  Ctrl+Shift+S"), true),
            (203, 0xE72D, t("Share"), true),
            (204, 0xE718, t("Pin to screen  Ctrl+P"), true),
            (205, 0xED14, t("QR code found"), !self.qr.is_empty()),
        ];
        x -= 6.0 * k;
        for (id, ic, tip, show) in icons {
            if !show {
                continue;
            }
            x -= 36.0 * k;
            if self.ui.icon_btn(id, r(x, y, 34.0 * k, b), ic, tip, false, true) {
                post = id - 199;
            }
        }
        // left side
        let mut x = 12.0 * k;
        let (un, re) = (!self.undo.is_empty() || self.typing.is_some(), !self.redo.is_empty());
        for (id, ic, tip, en, a) in [
            (210, 0xE74D, t("Discard  Ctrl+Del"), true, 20),
            (211, 0xE7A7, t("Undo  Ctrl+Z"), un, 21),
            (212, 0xE7A6, t("Redo  Ctrl+Y"), re, 22),
            (213, 0xE81C, t("Recent captures"), true, 23),
        ] {
            if self.ui.icon_btn(id, r(x, y, 34.0 * k, b), ic, tip, false, en) {
                post = a;
            }
            x += 37.0 * k;
        }
        x += 8.0 * k;
        let on = self.pop == Pop::Back;
        if self.ui.btn(214, r(x, y, 104.0 * k, b), t("Background"), on || self.c.back.kind != 0, true) {
            self.pop = if on { Pop::None } else { Pop::Back };
            redraw(h);
        }
        x += 110.0 * k;
        let on = self.pop == Pop::Water;
        if self.ui.btn(215, r(x, y, 96.0 * k, b), t("Watermark"), on || self.c.wm != 0, true) {
            self.pop = if on { Pop::None } else { Pop::Water };
            redraw(h);
        }
        if post != 0 {
            unsafe {
                let _ = PostMessageW(Some(h), WM_APP, WPARAM(1), LPARAM(post as isize));
            }
        }
    }

    fn bottom(&mut self, h: HWND, w: f32, hg: f32) {
        let k = self.ui.k;
        let y = hg - 48.0 * k;
        let bh = 34.0 * k;
        // info chip: also the drag handle
        let d = deco(&self.c, self.img.w, self.img.h);
        let s = format!("{} × {}", d.size.0, d.size.1);
        let q = r(66.0 * k, y, 128.0 * k, bh);
        let hot = self.ui.is_hot(300);
        let g = self.ui.g();
        g.fill_rr(q, 9.0 * k, if hot { C(0x31343A, 1.0) } else { PANEL });
        g.stroke_rr(q.grow(-0.5), 9.0 * k, 1.0, EDGE);
        g.icon(0xE7C2, r(q.x + 6.0 * k, q.y, 22.0 * k, q.h), 13.0 * k, DIM);
        g.text(&s, r(q.x + 30.0 * k, q.y, q.w - 36.0 * k, q.h), 12.0 * k, REG, INK, Al::L);
        self.ui.hit(300, q);
        self.ui.tip(300, t("Drag this into another app"));
        // zoom chip
        let z = (self.k() * 100.0).round();
        let q = r(w - 14.0 * k - 178.0 * k, y, 178.0 * k, bh);
        let g = self.ui.g();
        g.fill_rr(q, 9.0 * k, PANEL);
        g.stroke_rr(q.grow(-0.5), 9.0 * k, 1.0, EDGE);
        self.ui.block(2, q);
        if self.ui.icon_btn(301, r(q.x + 3.0 * k, y + 3.0 * k, 28.0 * k, 28.0 * k), 0xE738, "Ctrl+-", false, true) {
            self.zoom_at(self.area.cx(), self.area.cy(), 0.8);
            redraw(h);
        }
        self.ui.g().text(&format!("{z}%"), r(q.x + 31.0 * k, y, 46.0 * k, bh), 12.0 * k, REG, INK, Al::C);
        if self.ui.icon_btn(302, r(q.x + 77.0 * k, y + 3.0 * k, 28.0 * k, 28.0 * k), 0xE710, "Ctrl++", false, true) {
            self.zoom_at(self.area.cx(), self.area.cy(), 1.25);
            redraw(h);
        }
        if self.ui.btn(303, r(q.x + 109.0 * k, y + 4.0 * k, 32.0 * k, 26.0 * k), t("Fit"), self.zoom.is_none(), true) {
            self.zoom = None;
            self.pan = (0.0, 0.0);
            redraw(h);
        }
        if self.ui.btn(304, r(q.x + 143.0 * k, y + 4.0 * k, 32.0 * k, 26.0 * k), "1:1", self.zoom == Some(1.0), true) {
            self.zoom = Some(1.0);
            self.clamp_pan();
            redraw(h);
        }
        self.style_bar(h, r(202.0 * k, y, w - 202.0 * k - 200.0 * k, bh));
    }

    /// The kind whose settings are on show: the selected mark, else the active tool.
    fn styled(&self) -> T {
        if let Some(i) = self.selected() {
            return match self.marks[i].kind {
                Kind::Arrow { .. } => Arrow,
                Kind::Line => Line,
                Kind::Rect => Rect,
                Kind::Ellipse => Oval,
                Kind::Pen(_) => Pen,
                Kind::High => High,
                Kind::Solid => Solid,
                Kind::Blur { .. } => Blur,
                Kind::Spot => Spot,
                Kind::Text { .. } => Text,
                Kind::Num(_) => Num,
                Kind::Sticker(_) => Sticker,
                Kind::Pic(_) => Select,
            };
        }
        self.tool
    }
    fn restyle(&mut self, h: HWND, f: impl FnOnce(&mut Mark, &cfg::Cfg)) {
        if let Some(i) = self.selected() {
            let before = self.snap();
            f(&mut self.marks[i], &self.c);
            if self.marks != before.marks && self.typing.is_none() {
                self.push(before);
            }
        }
        self.keep();
        redraw(h);
    }

    fn style_bar(&mut self, h: HWND, a: R) {
        let k = self.ui.k;
        let tool = self.styled();
        let colored = matches!(tool, Arrow | Line | Rect | Oval | Pen | High | Solid | Text | Num);
        let wide = matches!(tool, Arrow | Line | Rect | Oval | Pen);
        let order = self.selected().is_some() && self.marks.len() > 1;
        // measure
        let mut w = 16.0;
        if colored { w += 8.0 * 23.0 + 6.0 }
        if wide { w += 3.0 * 30.0 + 6.0 }
        w += match tool {
            Arrow => 92.0,
            Blur => 3.0 * 76.0 + 100.0 + 86.0,
            Text => 100.0,
            Sticker => 12.0 * 27.0,
            Spot => 170.0,
            Crop => 170.0,
            Expand => 180.0,
            _ => 0.0,
        };
        let shade = colored && !matches!(tool, High | Solid);
        if shade { w += 34.0 }
        if order { w += 64.0 }
        if w < 20.0 {
            return;
        }
        let q = r((a.cx() - w * k / 2.0).max(a.x), a.y, w * k, a.h);
        // Too narrow: float above the chips.
        let q = if q.w > a.w { r(66.0 * k, a.y - 42.0 * k, q.w, q.h) } else { q };
        self.ui.g().panel(q, 9.0 * k, k * 0.6);
        self.ui.block(3, q);
        let mut x = q.x + 8.0 * k;
        let cy = q.cy();
        if colored {
            let cur = self.selected().map_or(self.c.color, |i| self.marks[i].color);
            for (i, c) in COLORS.iter().enumerate() {
                if self.ui.dot(310 + i as u32, (x + 11.0 * k, cy), 7.5 * k, *c, cur == i as u8) {
                    self.c.color = i as u8;
                    self.restyle(h, |m, c| m.color = c.color);
                }
                x += 23.0 * k;
            }
            x += 6.0 * k;
        }
        if wide {
            for (i, v) in WIDTHS.iter().enumerate() {
                let b = r(x, q.y + 4.0 * k, 28.0 * k, 26.0 * k);
                if self.ui.icon_btn(320 + i as u32, b, 0x20, t("Thickness"), self.c.width == i as u8, true) {
                    self.c.width = i as u8;
                    let s = self.s;
                    self.restyle(h, move |m, c| m.width = WIDTHS[c.width as usize] * s);
                }
                self.ui.g().line((b.x + 7.0 * k, b.bottom() - 7.0 * k), (b.right() - 7.0 * k, b.y + 7.0 * k), v * 0.8 * k, INK);
                x += 30.0 * k;
            }
            x += 6.0 * k;
        }
        match tool {
            Arrow => {
                let names = [t("Solid"), t("Outline"), t("Open"), t("Double"), t("Sketchy")];
                if self.ui.btn(330, r(x, q.y + 4.0 * k, 86.0 * k, 26.0 * k), &format!("{} ▾", names[self.c.arrow as usize]), false, true) {
                    self.ui.reset();
                    if let Some(i) = menu(h, &names.map(|n| (n, n == names[self.c.arrow as usize], true)), None) {
                        self.c.arrow = i as u8;
                        let seed = self.seed();
                        self.restyle(h, move |m, c| m.kind = Kind::Arrow { style: c.arrow, seed });
                    }
                }
                x += 92.0 * k;
            }
            Blur => {
                for (i, n) in [t("Pixelate"), t("Soft"), t("Erase")].into_iter().enumerate() {
                    if self.ui.btn(331 + i as u32, r(x, q.y + 4.0 * k, 72.0 * k, 26.0 * k), n, self.c.blur == i as u8, true) {
                        self.c.blur = i as u8;
                        self.restyle(h, set_blur);
                    }
                    x += 76.0 * k;
                }
                let v = self.c.blur_level as f32 / 4.0;
                if let Some(v) = self.ui.slider(334, r(x, q.y + 4.0 * k, 92.0 * k, 26.0 * k), v, self.c.blur != 2) {
                    let l = (v * 4.0).round() as u8;
                    if l != self.c.blur_level {
                        self.c.blur_level = l;
                        self.restyle(h, set_blur);
                    }
                }
                self.ui.tip(334, t("Blur strength"));
                x += 100.0 * k;
                if self.ui.btn(335, r(x, q.y + 4.0 * k, 80.0 * k, 26.0 * k), t("Text only"), self.c.blur_text, true) {
                    self.c.blur_text = !self.c.blur_text;
                    self.restyle(h, set_blur);
                }
                x += 86.0 * k;
            }
            Text => {
                let cur = self.selected().and_then(|i| if let Kind::Text { size, .. } = self.marks[i].kind { Some(size / self.s) } else { None }).unwrap_or(self.c.font);
                let at = FONTS.iter().position(|f| *f >= cur - 0.5).unwrap_or(11);
                let mut to = None;
                if self.ui.icon_btn(340, r(x, q.y + 3.0 * k, 28.0 * k, 28.0 * k), 0xE738, t("Smaller"), false, at > 0) {
                    to = Some(FONTS[at - 1]);
                }
                if self.ui.btn(341, r(x + 29.0 * k, q.y + 4.0 * k, 36.0 * k, 26.0 * k), &format!("{}", cur.round()), false, true) {
                    self.ui.reset();
                    let names: Vec<String> = FONTS.iter().map(|f| f.to_string()).collect();
                    let items: Vec<(&str, bool, bool)> = names.iter().enumerate().map(|(i, n)| (n.as_str(), i == at, true)).collect();
                    to = menu(h, &items, None).map(|i| FONTS[i]);
                }
                if self.ui.icon_btn(342, r(x + 67.0 * k, q.y + 3.0 * k, 28.0 * k, 28.0 * k), 0xE710, t("Larger"), false, at < 11) {
                    to = Some(FONTS[at + 1]);
                }
                if let Some(f) = to {
                    self.c.font = f;
                    let s = self.s;
                    self.restyle(h, move |m, c| if let Kind::Text { size, .. } = &mut m.kind { *size = c.font * s });
                }
                x += 100.0 * k;
            }
            Sticker => {
                for (i, s) in STICKERS.iter().enumerate() {
                    let b = r(x, q.y + 4.0 * k, 26.0 * k, 26.0 * k);
                    if self.ui.icon_btn(350 + i as u32, b, 0x20, t("Sticker"), self.c.sticker == i as u8, true) {
                        self.c.sticker = i as u8;
                        self.restyle(h, |m, c| m.kind = Kind::Sticker(c.sticker));
                    }
                    self.ui.g().text(s, b, 14.0 * k, EMOJI, C(0xFFFFFF, 1.0), Al::C);
                    x += 27.0 * k;
                }
            }
            Spot => {
                self.ui.g().text(t("Dim"), r(x, q.y, 50.0 * k, q.h), 12.0 * k, REG, DIM, Al::L);
                if let Some(v) = self.ui.slider(336, r(x + 48.0 * k, q.y + 4.0 * k, 114.0 * k, 26.0 * k), self.c.spot, true) {
                    self.c.spot = (v * 20.0).round() / 20.0;
                    self.keep();
                    redraw(h);
                }
                x += 170.0 * k;
            }
            Crop => {
                if self.ui.btn(337, r(x, q.y + 4.0 * k, 76.0 * k, 26.0 * k), t("Cancel"), false, true) {
                    self.set_tool(h, Select);
                }
                if self.ui.primary(338, r(x + 82.0 * k, q.y + 4.0 * k, 76.0 * k, 26.0 * k), t("Crop")) {
                    self.apply_crop(h);
                }
                x += 170.0 * k;
            }
            Expand => {
                for (i, n) in [t("White"), t("Transparent")].into_iter().enumerate() {
                    if self.ui.btn(339 + 30 * i as u32, r(x, q.y + 4.0 * k, 84.0 * k, 26.0 * k), n, self.fill == i as u8, true) {
                        self.fill = i as u8;
                        redraw(h);
                    }
                    x += 88.0 * k;
                }
                x += 4.0 * k;
            }
            _ => {}
        }
        if shade {
            if self.ui.icon_btn(344, r(x, q.y + 3.0 * k, 28.0 * k, 28.0 * k), 0xE706, t("Shadows"), self.c.shadows, true) {
                self.c.shadows = !self.c.shadows;
                self.keep();
                redraw(h);
            }
            x += 34.0 * k;
        }
        if order {
            let i = self.selected().unwrap();
            let n = self.marks.len();
            for (id, ic, tip, en, d) in [(345, 0xE74B, t("Send backward"), i > 0, -1i32), (346, 0xE74A, t("Bring forward"), i + 1 < n, 1)] {
                if self.ui.icon_btn(id, r(x, q.y + 3.0 * k, 28.0 * k, 28.0 * k), ic, tip, false, en) {
                    let s = self.snap();
                    self.marks.swap(i, (i as i32 + d) as usize);
                    self.renumber();
                    self.push(s);
                    redraw(h);
                }
                x += 31.0 * k;
            }
        }
    }

    fn slide(&mut self, id: Id, name: &str, y: f32, x: f32, w: f32, v: f32, en: bool) -> Option<f32> {
        let k = self.ui.k;
        self.ui.g().text(name, r(x, y, 74.0 * k, 24.0 * k), 12.0 * k, REG, if en { DIM } else { C(0xFFFFFF, 0.3) }, Al::L);
        self.ui.slider(id, r(x + 76.0 * k, y, w - 76.0 * k, 24.0 * k), v, en)
    }

    fn back_pop(&mut self, h: HWND, w: f32, _hg: f32) {
        let k = self.ui.k;
        let q = r((172.0 * k).min(w - 320.0 * k), 50.0 * k, 306.0 * k, 292.0 * k);
        self.ui.g().panel(q, 12.0 * k, k);
        self.ui.block(4, q);
        let (x0, iw) = (q.x + 14.0 * k, q.w - 28.0 * k);
        let mut set: Option<Back> = None;
        // row 1: none, gradients, wallpaper, image
        let cell = 34.0 * k;
        let mut x = x0;
        let y = q.y + 14.0 * k;
        let sw = |ui: &mut Ui, id: Id, b: R, bk: &Back, on: bool| -> bool {
            let g = ui.g();
            g.clip_rr(b, 7.0 * k, || match bk.kind {
                0 => {
                    g.fill(b, C(0x33363D, 1.0));
                    g.line((b.x + 7.0 * k, b.bottom() - 7.0 * k), (b.right() - 7.0 * k, b.y + 7.0 * k), 2.0 * k, C(0xED4236, 1.0));
                }
                2 => g.gradient(b, bk.a, bk.b),
                1 => g.fill(b, C(bk.a, 1.0)),
                _ => g.gradient(b, 0x5B6275, 0x2B2F3A),
            });
            if on || ui.is_hot(id) {
                ui.g().stroke_rr(b.grow(1.5 * k), 8.0 * k, 1.8 * k, C(0xFFFFFF, if on { 0.95 } else { 0.35 }));
            }
            ui.hit(id, b)
        };
        let mut opts = vec![Back::default()];
        opts.extend(GRADS.iter().map(|g| Back { kind: 2, a: g.0, b: g.1, path: String::new() }));
        for (i, o) in opts.iter().enumerate() {
            if sw(&mut self.ui, 400 + i as u32, r(x, y, cell - 4.0 * k, 28.0 * k), o, self.c.back == *o) {
                set = Some(o.clone());
            }
            x += cell + 1.0 * k;
        }
        let bw = (iw - 6.0 * k) / 2.0;
        let y = y + 38.0 * k;
        if self.ui.btn(410, r(x0, y, bw, 28.0 * k), t("Wallpaper"), false, true) {
            if let Some(p) = wallpaper() {
                set = Some(Back { kind: 3, a: 0, b: 0, path: p });
            }
        }
        let img_on = self.c.back.kind == 3;
        if self.ui.btn(411, r(x0 + bw + 6.0 * k, y, bw, 28.0 * k), t("Image…"), img_on, true) {
            self.ui.reset();
            if let Some(p) = out::open_dialog(h, false) {
                set = Some(Back { kind: 3, a: 0, b: 0, path: p.to_string_lossy().into_owned() });
            }
        }
        // palette: click = solid, Shift+click = second gradient colour
        let y = y + 38.0 * k;
        for (i, c) in PALETTE.iter().enumerate() {
            let (cx, cy) = (x0 + (i % 10) as f32 * 27.8 * k + 12.0 * k, y + (i / 10) as f32 * 27.0 * k + 12.0 * k);
            let on = (self.c.back.kind == 1 && self.c.back.a == *c) || (self.c.back.kind == 2 && (self.c.back.a == *c || self.c.back.b == *c));
            if self.ui.dot(420 + i as u32, (cx, cy), 9.0 * k, *c, on) {
                let b = &self.c.back;
                set = Some(if shift() && (b.kind == 1 || b.kind == 2) {
                    Back { kind: 2, a: b.a, b: *c, path: String::new() }
                } else {
                    Back { kind: 1, a: *c, b: 0, path: String::new() }
                });
            }
        }
        let y = y + 56.0 * k;
        self.ui.g().text(t("Shift+click a second colour for a gradient"), r(x0, y, iw, 16.0 * k), 10.5 * k, REG, C(0xFFFFFF, 0.4), Al::L);
        // saved
        let y = y + 20.0 * k;
        let saved = self.c.backs.clone();
        let mut x = x0;
        for (i, b) in saved.iter().enumerate().take(10) {
            if sw(&mut self.ui, 450 + i as u32, r(x, y, 22.0 * k, 22.0 * k), b, self.c.back == *b) {
                if ctrl() {
                    self.c.backs.remove(i);
                    self.keep();
                    redraw(h);
                } else {
                    set = Some(b.clone());
                }
            }
            self.ui.tip(450 + i as u32, t("Ctrl+click removes"));
            x += 25.0 * k;
        }
        let can = self.c.back.kind != 0 && saved.len() < 10 && !saved.contains(&self.c.back);
        if self.ui.icon_btn(449, r(x, y, 24.0 * k, 22.0 * k), 0xE710, t("Save this background"), false, can) {
            self.c.backs.push(self.c.back.clone());
            self.keep();
            redraw(h);
        }
        let on = self.c.back.kind != 0;
        let y = y + 32.0 * k;
        let mut ch = false;
        if let Some(v) = self.slide(441, t("Margin"), y, x0, iw, self.c.margin, on) {
            ch |= std::mem::replace(&mut self.c.margin, v) != v;
        }
        if let Some(v) = self.slide(442, t("Corners"), y + 26.0 * k, x0, iw, self.c.corners, true) {
            ch |= std::mem::replace(&mut self.c.corners, v) != v;
        }
        if let Some(v) = self.slide(443, t("Blur"), y + 52.0 * k, x0, iw, self.c.back_blur, on) {
            ch |= std::mem::replace(&mut self.c.back_blur, v) != v;
        }
        if let Some(b) = set {
            self.c.back = b;
            ch = true;
        }
        if ch {
            self.clamp_pan();
            redraw(h);
        }
    }

    fn water_pop(&mut self, h: HWND, w: f32, _hg: f32) {
        let k = self.ui.k;
        let q = r((282.0 * k).min(w - 320.0 * k), 50.0 * k, 306.0 * k, 300.0 * k);
        self.ui.g().panel(q, 12.0 * k, k);
        self.ui.block(5, q);
        let (x0, iw) = (q.x + 14.0 * k, q.w - 28.0 * k);
        let mut y = q.y + 14.0 * k;
        let bw = (iw - 12.0 * k) / 3.0;
        let mut ch = false;
        for (i, n) in [t("None"), t("Text"), t("Image")].into_iter().enumerate() {
            if self.ui.btn(500 + i as u32, r(x0 + i as f32 * (bw + 6.0 * k), y, bw, 28.0 * k), n, self.c.wm == i as u8, true) {
                self.c.wm = i as u8;
                ch = true;
                if i == 2 && self.c.wm_path.is_empty() {
                    self.pick_wm(h);
                }
            }
        }
        y += 40.0 * k;
        let on = self.c.wm != 0;
        if self.c.wm == 2 {
            let name = std::path::Path::new(&self.c.wm_path).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if self.ui.btn(510, r(x0, y, iw, 28.0 * k), if name.is_empty() { t("Image…") } else { &name }, false, true) {
                self.pick_wm(h);
                ch = true;
            }
        } else {
            let v = self.c.wm_text.clone();
            if let Some(s) = self.ui.field(511, r(x0, y, iw, 28.0 * k), &v, t("Watermark text"), 120) {
                self.c.wm_text = s;
                self.c.wm = 1;
                ch = true;
            }
        }
        y += 38.0 * k;
        if self.c.wm != 2 {
            for (i, c) in COLORS.iter().enumerate() {
                if self.ui.dot(520 + i as u32, (x0 + 12.0 * k + i as f32 * 30.0 * k, y + 10.0 * k), 9.0 * k, *c, self.c.wm_color == i as u8) {
                    self.c.wm_color = i as u8;
                    ch = true;
                }
            }
        }
        y += 32.0 * k;
        // 3 x 3 position grid
        self.ui.g().text(t("Position"), r(x0, y, 74.0 * k, 66.0 * k), 12.0 * k, REG, DIM, Al::L);
        for i in 0..9u8 {
            let b = r(x0 + 76.0 * k + (i % 3) as f32 * 34.0 * k, y + (i / 3) as f32 * 22.0 * k, 31.0 * k, 19.0 * k);
            if self.ui.btn(530 + i as u32, b, "", self.c.wm_pos == i, on) {
                self.c.wm_pos = i;
                ch = true;
            }
        }
        y += 78.0 * k;
        if let Some(v) = self.slide(541, t("Size"), y, x0, iw, self.c.wm_size, on) {
            ch |= std::mem::replace(&mut self.c.wm_size, v) != v;
        }
        if let Some(v) = self.slide(542, t("Opacity"), y + 26.0 * k, x0, iw, (self.c.wm_opacity - 0.05) / 0.95, on) {
            ch |= std::mem::replace(&mut self.c.wm_opacity, 0.05 + 0.95 * v) != v;
        }
        let rot = (self.c.wm_rot + 90.0) / 180.0;
        if let Some(v) = self.slide(543, &format!("{} {}°", t("Rotation"), self.c.wm_rot), y + 52.0 * k, x0, iw, rot, on) {
            let mut d = (v * 180.0 - 90.0).round();
            if d.abs() < 3.0 {
                d = 0.0;
            }
            ch |= std::mem::replace(&mut self.c.wm_rot, d) != d;
        }
        if ch {
            redraw(h);
        }
    }
    fn pick_wm(&mut self, h: HWND) {
        self.ui.reset();
        match out::open_dialog(h, false) {
            Some(p) => self.c.wm_path = p.to_string_lossy().into_owned(),
            None if self.c.wm_path.is_empty() => self.c.wm = 0,
            None => {}
        }
    }

    // ---- actions ----
    fn seed(&self) -> u32 {
        unsafe { windows::Win32::System::SystemInformation::GetTickCount() ^ self.next.wrapping_mul(2654435761) }
    }
    fn set_tool(&mut self, h: HWND, tool: T) {
        self.commit(h);
        if self.tool == Expand {
            self.grow = [0; 4];
        }
        self.tool = tool;
        self.sel = None;
        self.picked.clear();
        self.crop = self.full();
        if ![Crop, Expand, Select].contains(&tool) {
            self.c.tool = TOOLS.iter().position(|x| x.0 == tool).unwrap_or(1) as u8;
            self.keep();
        }
        if matches!(tool, Crop | Expand) {
            self.zoom = None;
            self.pan = (0.0, 0.0);
            self.pop = Pop::None;
        }
        redraw(h);
    }
    fn commit(&mut self, h: HWND) {
        let Some((id, before)) = self.typing.take() else { return };
        kill_timer(h, T_CARET);
        self.ui.focus = 0;
        if let Some(i) = self.marks.iter().position(|m| m.id == id) {
            if let Kind::Text { s, .. } = &mut self.marks[i].kind {
                *s = s.trim().to_string();
                if s.is_empty() {
                    self.marks.remove(i);
                    self.sel = None;
                }
            }
        }
        if self.marks != before.marks {
            self.push(before);
        }
        redraw(h);
    }
    fn type_into(&mut self, h: HWND, id: u32, before: Snap) {
        let Some(m) = self.marks.iter().find(|m| m.id == id) else { return };
        let Kind::Text { s, .. } = &m.kind else { return };
        self.ui.caret = s.encode_utf16().count();
        self.ui.edit = s.clone();
        self.ui.focus = 9999;
        self.sel = Some(id);
        self.typing = Some((id, before));
        self.caret_on = true;
        timer(h, T_CARET, 530);
        redraw(h);
    }
    fn shift_all(&mut self, dx: f32, dy: f32) {
        self.marks.iter_mut().for_each(|m| m.shift(dx, dy));
    }
    fn apply_crop(&mut self, h: HWND) {
        let c = self.crop;
        let q = rc(c.x.round() as i32, c.y.round() as i32, c.right().round() as i32, c.bottom().round() as i32);
        if rw(&q) >= 8 && rh(&q) >= 8 && q != self.img.rect() {
            let s = self.snap();
            let i = self.img.crop(&q);
            self.shift_all(-q.left as f32, -q.top as f32);
            self.set_img(h, Arc::new(i));
            self.push(s);
        }
        self.set_tool(h, Select);
    }
    fn apply_grow(&mut self, h: HWND) {
        let g = std::mem::take(&mut self.grow);
        if g == [0; 4] {
            return;
        }
        let (w, ht) = (self.img.w + g[0] + g[2], self.img.h + g[1] + g[3]);
        if w as i64 * ht as i64 > 60_000_000 {
            beep();
            return;
        }
        let s = self.snap();
        let old = self.full();
        for m in self.marks.iter_mut().filter(|m| m.kind == Kind::Spot) {
            let b = m.bounds();
            m.a = (b.x.clamp(0.0, old.w), b.y.clamp(0.0, old.h));
            m.b = (b.right().clamp(0.0, old.w), b.bottom().clamp(0.0, old.h));
        }
        let fill = if self.fill == 0 { 0xffff_ffff } else { 0 };
        let mut o = Img { w, h: ht, px: vec![fill; (w * ht) as usize] };
        for y in 0..self.img.h {
            let i = ((y + g[1]) * w + g[0]) as usize;
            o.px[i..i + self.img.w as usize].copy_from_slice(self.img.row(y));
        }
        self.shift_all(g[0] as f32, g[1] as f32);
        self.set_img(h, Arc::new(o));
        self.push(s);
        self.crop = self.full();
    }
    fn render(&mut self, back: bool) -> Img {
        flatten(&self.img, &self.marks, &self.cache, &mut self.deco, &self.c, self.s, back)
    }
    fn paste(&mut self, h: HWND) {
        self.commit(h);
        let Some((i, _)) = out::clipboard_image() else { return beep() };
        let (w, ht) = (self.img.w as f32, self.img.h as f32);
        let k = (w / i.w as f32).min(ht / i.h as f32).min(1.0);
        let (iw, ih) = ((i.w as f32 * k).round(), (i.h as f32 * k).round());
        let a = (((w - iw) / 2.0).round(), ((ht - ih) / 2.0).round());
        let before = self.snap();
        let id = self.add(Kind::Pic(Pic(Arc::new(i))), a, (a.0 + iw, a.1 + ih));
        self.push(before);
        self.set_tool(h, Select);
        self.sel = Some(id);
        redraw(h);
    }
    fn add(&mut self, kind: Kind, a: P, b: P) -> u32 {
        let id = self.next;
        self.next += 1;
        let short = self.img.w.min(self.img.h) as f32;
        let width = if matches!(kind, Kind::Num(_)) { (short / 24.0).max(22.0 * self.s.max(1.0) * 0.9) } else { WIDTHS[self.c.width as usize] * self.s };
        self.marks.push(Mark { id, kind, a, b, color: self.c.color, width });
        id
    }
    fn remove(&mut self, h: HWND) {
        if let Some(i) = self.selected() {
            let s = self.snap();
            self.marks.remove(i);
            self.renumber();
            self.sel = None;
            self.push(s);
            redraw(h);
        }
    }

    fn action(&mut self, h: HWND, a: u32) {
        self.commit(h);
        match a {
            1 => {
                let i = self.render(true);
                if out::copy_image(h, &i, self.s) {
                    crate::preview::toast(t("Screenshot copied"), None);
                    self.mark_clean();
                    close(h);
                } else {
                    beep();
                }
            }
            2 => {
                let i = self.render(true);
                let s = Shot { img: Arc::new(i), ..self.shot.clone() };
                if app::save(&s).is_some() {
                    self.mark_clean();
                    close(h);
                }
            }
            3 => {
                if let Some(p) = out::save_dialog(h) {
                    let i = self.render(true);
                    match out::save_to(&i, self.s, &p) {
                        Ok(_) => {
                            crate::preview::toast(&format!("{} {}", t("Saved to"), p.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy()), None);
                            self.mark_clean();
                            close(h);
                        }
                        Err(e) => crate::preview::toast(&e.to_string(), None),
                    }
                }
            }
            4 => {
                let i = self.render(true);
                if let Some(p) = out::temp_file(&out::default_name(), "png", &i.png(self.s, true)) {
                    match out::share(h, &p) {
                        Ok(_) => {} // the sheet can still be cancelled
                        Err(e) => crate::preview::toast(&e.message(), None),
                    }
                }
            }
            5 => {
                let i = self.render(false);
                let at = win_rect(h);
                crate::pin::open(Arc::new(i), self.s, at);
                self.mark_clean();
            }
            6 => crate::preview::text_card(t("QR code"), &self.qr.join("\n"), true, false),
            20 => {
                crate::hist::forget(&self.shot.img);
                self.mark_clean();
                close(h);
            }
            21 => self.step(h, true),
            22 => self.step(h, false),
            23 => app::run(app::Act::History),
            _ => {}
        }
        redraw(h);
    }

    // ---- pointer ----
    fn hit_mark(&self, p: P, ring: bool) -> Option<usize> {
        let tol = (9.0 * self.ui.k / self.k()).max(2.0);
        self.marks.iter().rposition(|m| m.hit(p, tol, ring))
    }
    fn hit_handle(&self, x: f32, y: f32) -> Option<usize> {
        let i = self.selected()?;
        let (k, o) = (self.k(), self.off());
        let tol = 11.0 * self.ui.k;
        self.marks[i].handles().iter().position(|p| (o.0 + p.0 * k - x).hypot(o.1 + p.1 * k - y) <= tol)
    }
    fn word_at(&self, p: P) -> bool {
        self.cache.words.as_ref().is_some_and(|w| w.iter().any(|w| w.q.grow(2.0).has(p.0, p.1)))
    }

    fn press(&mut self, h: HWND, x: f32, y: f32) {
        self.commit(h);
        self.pop = Pop::None;
        self.down = (x, y);
        let p = self.to_img(x, y);
        let tol = 14.0 * self.ui.k / self.k();
        match self.tool {
            Crop => {
                let c = self.crop;
                let near = box_handles(&c).iter().position(|q| (q.0 - p.0).abs() < tol && (q.1 - p.1).abs() < tol);
                let i = match near {
                    Some(i) => i,
                    None if c != self.full() && c.has(p.0, p.1) => 8, // move
                    None => 9,                                       // new frame
                };
                self.drag = Drag::Crop { i, from: c, start: p };
            }
            Expand => {
                let f = self.full();
                let e = tol * 1.4;
                let sx = if p.0 < e { -1 } else if p.0 > f.w - e { 1 } else { 0 };
                let sy = if p.1 < e { -1 } else if p.1 > f.h - e { 1 } else { 0 };
                if (sx, sy) != (0, 0) {
                    self.drag = Drag::Expand { side: (sx, sy), start: p };
                }
            }
            // Strokes often start on or next to the last one: always a new one. A click still picks a mark.
            High | Pen => {
                self.sel = None;
                self.drag = Drag::New { from: p, moved: false };
            }
            _ => {
                if let Some(i) = self.hit_handle(x, y) {
                    let m = self.marks[self.selected().unwrap()].clone();
                    self.drag = Drag::Handle { i, from: m, before: self.snap() };
                    return;
                }
                if let Some(i) = self.selected() {
                    let body = self.tool != Spot || self.marks[i].kind != Kind::Spot;
                    let tl = 9.0 * self.ui.k / self.k();
                    if self.marks[i].hit(p, tl, !body || self.tool != Select) {
                        self.drag = Drag::Move { last: p, before: self.snap() };
                        return;
                    }
                }
                if self.tool == Select {
                    self.picked.clear();
                    if let Some(i) = self.hit_mark(p, false) {
                        self.sel = Some(self.marks[i].id);
                        self.adopt(i);
                        self.drag = Drag::Move { last: p, before: self.snap() };
                    } else {
                        self.sel = None;
                        self.drag = if self.word_at(p) { Drag::Words { from: p } } else { Drag::Pan { last: (x, y) } };
                    }
                } else {
                    self.sel = None;
                    self.drag = Drag::New { from: p, moved: false };
                }
            }
        }
    }
    /// Load a mark's style into the controls.
    fn adopt(&mut self, i: usize) {
        let m = &self.marks[i];
        if !matches!(m.kind, Kind::Blur { .. } | Kind::Spot | Kind::Sticker(_) | Kind::Pic(_)) {
            self.c.color = m.color;
        }
        if matches!(m.kind, Kind::Arrow { .. } | Kind::Line | Kind::Rect | Kind::Ellipse | Kind::Pen(_)) {
            if let Some(w) = WIDTHS.iter().position(|w| (w * self.s - m.width).abs() < 0.1) {
                self.c.width = w as u8;
            }
        }
        match &m.kind {
            Kind::Arrow { style, .. } => self.c.arrow = *style,
            Kind::Blur { style, level, text } => (self.c.blur, self.c.blur_level, self.c.blur_text) = (*style, *level, *text),
            Kind::Text { size, .. } => self.c.font = size / self.s,
            Kind::Sticker(i) => self.c.sticker = *i,
            _ => {}
        }
    }

    fn drag_to(&mut self, h: HWND, x: f32, y: f32) {
        let p = self.to_img(x, y);
        let sq = shift();
        let far = (x - self.down.0).hypot(y - self.down.1) > 5.0 * self.ui.k;
        match &mut self.drag {
            Drag::None => return,
            Drag::New { from, moved } => {
                let from = *from;
                let thick = 18.0 * self.s;
                if !*moved {
                    if !far || matches!(self.tool, Text | Num | Sticker) {
                        return;
                    }
                    *moved = true;
                    let c = &self.c;
                    let kind = match self.tool {
                        Arrow => Kind::Arrow { style: c.arrow, seed: self.seed() },
                        Line => Kind::Line,
                        Rect => Kind::Rect,
                        Oval => Kind::Ellipse,
                        Pen => Kind::Pen(vec![from]),
                        High => Kind::High,
                        Solid => Kind::Solid,
                        Blur => Kind::Blur { style: c.blur, level: c.blur_level, text: c.blur_text },
                        _ => Kind::Spot,
                    };
                    let s = self.snap();
                    self.add(kind, from, p);
                    self.push(s);
                }
                if let Some(m) = self.marks.last_mut() {
                    if let Kind::Pen(v) = &mut m.kind {
                        if v.last().is_none_or(|q| (q.0 - p.0).hypot(q.1 - p.1) >= 1.5) {
                            v.push(p);
                        }
                    } else {
                        m.b = if !sq { p } else if m.liney() { snap45(from, p) } else { snap_sq(from, p) };
                        if m.kind == Kind::High {
                            // A straight swipe works like a real marker, in any direction: never thinner than a line of text.
                            let f = |a: f32, b: f32| ((a + b - (a - b).abs().max(thick)) / 2.0, (a + b + (a - b).abs().max(thick)) / 2.0);
                            let ((x0, x1), (y0, y1)) = (f(from.0, m.b.0), f(from.1, m.b.1));
                            (m.a, m.b) = ((x0, y0), (x1, y1));
                        }
                    }
                }
            }
            Drag::Move { last, .. } => {
                if !far && *last == self.down {
                    return;
                }
                let (mut dx, mut dy) = (p.0 - last.0, p.1 - last.1);
                let i = self.sel.and_then(|id| self.marks.iter().position(|m| m.id == id));
                if let Some(i) = i {
                    if matches!(self.marks[i].kind, Kind::Pic(_)) {
                        (dx, dy) = (dx.round(), dy.round());
                    }
                    last.0 += dx;
                    last.1 += dy;
                    self.marks[i].shift(dx, dy);
                }
            }
            Drag::Handle { i, from, .. } => {
                if let Some(m) = self.marks.iter_mut().find(|m| m.id == from.id) {
                    m.drag_handle(*i, from, p, sq);
                }
            }
            Drag::Crop { i, from, start } => {
                let f = r(0.0, 0.0, self.img.w as f32, self.img.h as f32);
                let c = |p: P| (p.0.round().clamp(0.0, f.w), p.1.round().clamp(0.0, f.h));
                let q = c(p);
                self.crop = match *i {
                    8 => {
                        let (dx, dy) = ((p.0 - start.0).round(), (p.1 - start.1).round());
                        r((from.x + dx).clamp(0.0, f.w - from.w), (from.y + dy).clamp(0.0, f.h - from.h), from.w, from.h)
                    }
                    9 => {
                        let s = c(*start);
                        norm(s, if sq { c(snap_sq(s, q)) } else { q })
                    }
                    i => {
                        let mut m = Mark { id: 0, kind: Kind::Rect, a: (from.x, from.y), b: (from.right(), from.bottom()), color: 0, width: 1.0 };
                        let o = m.clone();
                        m.drag_handle(i, &o, q, sq);
                        let (a, b) = (c(m.a), c(m.b));
                        norm(a, b)
                    }
                };
            }
            Drag::Expand { side, start } => {
                let (dx, dy) = ((p.0 - start.0).round() as i32, (p.1 - start.1).round() as i32);
                self.grow = [
                    if side.0 < 0 { (-dx).max(0) } else { 0 },
                    if side.1 < 0 { (-dy).max(0) } else { 0 },
                    if side.0 > 0 { dx.max(0) } else { 0 },
                    if side.1 > 0 { dy.max(0) } else { 0 },
                ];
            }
            Drag::Words { from } => {
                let q = norm(*from, p).grow(1.0);
                if let Some(ws) = &self.cache.words {
                    self.picked = ws.iter().enumerate().filter(|(_, w)| w.q.x < q.right() && w.q.right() > q.x && w.q.y < q.bottom() && w.q.bottom() > q.y).map(|w| w.0).collect();
                }
            }
            Drag::Pan { last } => {
                self.pan.0 += x - last.0;
                self.pan.1 += y - last.1;
                *last = (x, y);
                self.clamp_pan();
            }
        }
        redraw(h);
    }

    fn release(&mut self, h: HWND, x: f32, y: f32) {
        let p = self.to_img(x, y);
        let click = (x - self.down.0).hypot(y - self.down.1) <= 5.0 * self.ui.k;
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::New { from, moved } => {
                if moved {
                    let last = self.marks.last().map(|m| (m.id, m.bounds(), m.boxy()));
                    if let Some((id, b, boxy)) = last {
                        if boxy && (b.w < 2.0 || b.h < 2.0) {
                            self.marks.pop();
                            self.undo.pop();
                        } else {
                            self.sel = Some(id).filter(|_| !matches!(self.tool, High | Pen));
                        }
                    }
                } else {
                    // A click: pick an existing mark, or stamp.
                    if let Some(i) = self.hit_mark(from, true) {
                        let id = self.marks[i].id;
                        self.adopt(i);
                        if matches!(self.marks[i].kind, Kind::Text { .. }) {
                            let s = self.snap();
                            self.type_into(h, id, s);
                        } else {
                            self.set_tool(h, Select);
                            self.sel = Some(id);
                        }
                    } else if self.full().has(p.0, p.1) {
                        self.stamp(h, p);
                    }
                }
            }
            Drag::Move { before, .. } => {
                if self.marks != before.marks {
                    self.push(before);
                } else if click {
                    if let Some(i) = self.selected() {
                        if matches!(self.marks[i].kind, Kind::Text { .. }) && (self.tool == Text || self.tool == Select) {
                            let id = self.marks[i].id;
                            self.type_into(h, id, before);
                        }
                    }
                }
            }
            Drag::Handle { before, .. } => {
                if self.marks != before.marks {
                    self.push(before);
                }
            }
            Drag::Crop { from, .. } => {
                if click || self.crop.w < 8.0 || self.crop.h < 8.0 {
                    self.crop = from;
                }
            }
            Drag::Expand { .. } => self.apply_grow(h),
            _ => {}
        }
        redraw(h);
    }
    fn stamp(&mut self, h: HWND, p: P) {
        let s = self.snap();
        let short = self.img.w.min(self.img.h) as f32;
        match self.tool {
            Text => {
                let size = self.c.font * self.s;
                let id = self.add(Kind::Text { s: String::new(), size }, (p.0, p.1 - size * 0.7), p);
                self.type_into(h, id, s);
            }
            Num => {
                let id = self.add(Kind::Num(0), p, p);
                self.renumber();
                self.sel = Some(id);
                self.push(s);
            }
            Sticker => {
                let side = (short * 0.16).max((52.0 * self.s).min(short * 0.45)).min(128.0 * self.s);
                let c = (p.0.clamp(side / 2.0, (self.img.w as f32 - side / 2.0).max(side / 2.0)), p.1.clamp(side / 2.0, (self.img.h as f32 - side / 2.0).max(side / 2.0)));
                let id = self.add(Kind::Sticker(self.c.sticker), (c.0 - side / 2.0, c.1 - side / 2.0), (c.0 + side / 2.0, c.1 + side / 2.0));
                self.sel = Some(id);
                self.push(s);
            }
            _ => {}
        }
    }

    fn key(&mut self, h: HWND, vk: VIRTUAL_KEY, again: bool) {
        let c = ctrl() && !alt(); // AltGr arrives as Ctrl+Alt and only types letters
        if c && (self.ui.focus != 0 || self.typing.is_some()) && ![0x0D, 0x53, 0x56, 0x57, 0x59, 0x5A].contains(&vk.0) {
            return; // while writing, only Enter, S, V, W, Y and Z keep their meaning
        }
        if self.ui.focus != 0 && self.typing.is_none() {
            if !c {
                return; // a text field in a popover
            }
        }
        if let (true, Some((id, _))) = (!c || vk == VIRTUAL_KEY(0x56), &self.typing) {
            let id = *id;
            if vk == VK_RETURN || vk == VK_ESCAPE {
                return self.commit(h);
            }
            self.write(id, &[], &[vk.0]);
            return redraw(h);
        }
        match (vk, c) {
            (VK_ESCAPE, _) => {
                if self.pop != Pop::None {
                    self.pop = Pop::None;
                } else if matches!(self.tool, Crop | Expand) {
                    self.drag = Drag::None;
                    self.set_tool(h, Select);
                } else if !self.picked.is_empty() {
                    self.picked.clear();
                } else if self.sel.is_some() {
                    self.sel = None;
                } else {
                    unsafe {
                        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
            (VK_RETURN, _) if !again => {
                if self.tool == Crop {
                    self.apply_crop(h)
                } else {
                    self.action(h, 1)
                }
            }
            (VK_DELETE, true) => self.action(h, 20),
            (VK_DELETE | VK_BACK, false) => self.remove(h),
            (VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN, false) => {
                if let Some(i) = self.selected() {
                    let n = if shift() { 10.0 } else { 1.0 };
                    let (dx, dy) = match vk {
                        VK_LEFT => (-n, 0.0),
                        VK_RIGHT => (n, 0.0),
                        VK_UP => (0.0, -n),
                        _ => (0.0, n),
                    };
                    if !again {
                        let s = self.snap();
                        self.push(s);
                    }
                    self.marks[i].shift(dx, dy);
                }
            }
            (VIRTUAL_KEY(0x43), true) if !again => {
                if self.picked.is_empty() {
                    return self.action(h, 1);
                }
                if let Some(ws) = &self.cache.words {
                    let v: Vec<Word> = self.picked.iter().filter_map(|i| ws.get(*i).cloned()).collect();
                    let ok = out::copy_text(h, &crate::ocr::join(&v, false));
                    crate::preview::toast(if ok { t("Text copied") } else { t("The clipboard is busy, try again") }, None);
                }
            }
            (VIRTUAL_KEY(0x44), true) => {
                if let Some(i) = self.selected() {
                    let s = self.snap();
                    let mut m = self.marks[i].clone();
                    m.id = self.next;
                    self.next += 1;
                    m.shift(14.0 * self.s, 14.0 * self.s);
                    self.sel = Some(m.id);
                    self.marks.push(m);
                    self.renumber();
                    self.push(s);
                }
            }
            (VIRTUAL_KEY(0x56), true) if !again => self.paste(h),
            (VIRTUAL_KEY(0x53), true) if !again => self.action(h, if shift() { 3 } else { 2 }),
            (VIRTUAL_KEY(0x5A), true) => self.step(h, !shift()),
            (VIRTUAL_KEY(0x59), true) => self.step(h, false),
            (VIRTUAL_KEY(0x50), true) if !again => self.action(h, 5),
            (VIRTUAL_KEY(0x57), true) => unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            (VIRTUAL_KEY(0x30) | VK_NUMPAD0, true) => {
                self.zoom = None;
                self.pan = (0.0, 0.0);
            }
            (VIRTUAL_KEY(0x31), true) => {
                self.zoom = Some(1.0);
                self.clamp_pan();
            }
            (VK_OEM_PLUS | VK_ADD, true) => self.zoom_at(self.area.cx(), self.area.cy(), 1.25),
            (VK_OEM_MINUS | VK_SUBTRACT, true) => self.zoom_at(self.area.cx(), self.area.cy(), 0.8),
            _ => return,
        }
        redraw(h);
    }
    fn write(&mut self, id: u32, typed: &[char], keys: &[u16]) {
        let (mut s, mut c) = (self.ui.edit.clone(), self.ui.caret);
        edit_text(&mut s, &mut c, typed, keys, 400);
        self.ui.caret = c;
        self.ui.edit = s.clone();
        self.caret_on = true;
        if let Some(Kind::Text { s: t, .. }) = self.marks.iter_mut().find(|m| m.id == id).map(|m| &mut m.kind) {
            *t = s;
        }
    }
}

fn set_blur(m: &mut Mark, c: &cfg::Cfg) {
    m.kind = Kind::Blur { style: c.blur, level: c.blur_level, text: c.blur_text };
}

fn wallpaper() -> Option<String> {
    let mut b = [0u16; 520];
    unsafe {
        SystemParametersInfoW(SPI_GETDESKWALLPAPER, b.len() as u32, Some(b.as_mut_ptr() as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).ok()?;
    }
    Some(from_wide(&b)).filter(|s| !s.is_empty())
}

/// Tool icons, drawn so they match what the tools make.
fn glyph(g: &Gfx, tool: T, c: P, k: f32, col: C) {
    let p = |x: f32, y: f32| (c.0 + x * k, c.1 + y * k);
    let q = |x: f32, y: f32, w: f32, h: f32| r(c.0 + x * k, c.1 + y * k, w * k, h * k);
    let w = 1.6 * k;
    match tool {
        Select => g.poly(&[p(-5.0, -7.5), p(-5.0, 6.0), p(-1.7, 3.0), p(0.7, 8.0), p(3.0, 7.0), p(0.7, 2.0), p(5.0, 1.6)], col),
        Arrow => {
            g.line(p(-6.5, 6.5), p(6.0, -6.0), 1.9 * k, col);
            g.line(p(6.0, -6.0), p(-0.5, -6.0), 1.9 * k, col);
            g.line(p(6.0, -6.0), p(6.0, 0.5), 1.9 * k, col);
        }
        Blur => {
            for y in 0..3 {
                for x in 0..3 {
                    let a = [1.0, 0.45, 0.75, 0.35, 0.9, 0.5, 0.7, 0.4, 1.0][y * 3 + x];
                    g.fill(q(-7.0 + x as f32 * 4.9, -7.0 + y as f32 * 4.9, 4.2, 4.2), C(col.0, a));
                }
            }
        }
        Crop => {
            g.line(p(-4.0, -8.0), p(-4.0, 4.0), w, col);
            g.line(p(-4.0, 4.0), p(8.0, 4.0), w, col);
            g.line(p(-8.0, -4.0), p(4.0, -4.0), w, col);
            g.line(p(4.0, -4.0), p(4.0, 8.0), w, col);
        }
        Text => g.text("T", q(-10.0, -11.0, 20.0, 22.0), 17.0 * k, SEMI, col, Al::C),
        Sticker => {
            g.ellipse(q(-7.0, -7.0, 14.0, 14.0), w, col);
            g.circle(p(-2.6, -2.0), 1.1 * k, col);
            g.circle(p(2.6, -2.0), 1.1 * k, col);
            g.draw_path(&path(|s| { s.start(p(-3.4, 1.8), false); s.quad(p(0.0, 5.4), p(3.4, 1.8)); s.stop(false) }), w, col);
        }
        Rect => g.stroke_rr(q(-7.0, -5.5, 14.0, 11.0), 1.5 * k, w, col),
        High => {
            g.fill_rr(q(-8.0, 1.0, 16.0, 6.0), 1.5 * k, C(0xFFCC00, 0.8));
            g.line(p(-4.0, 2.0), p(4.5, -7.0), 3.4 * k, col);
        }
        Pen => g.draw_path(&path(|s| { s.start(p(-7.0, 4.0), false); s.quad(p(-3.0, -9.0), p(0.0, 0.0)); s.quad(p(2.5, 8.0), p(7.0, -4.5)); s.stop(false) }), 1.8 * k, col),
        Line => g.line(p(-6.5, 6.5), p(6.5, -6.5), 1.9 * k, col),
        Oval => g.ellipse(q(-7.5, -5.5, 15.0, 11.0), w, col),
        Num => {
            g.circle(p(0.0, 0.0), 7.8 * k, col);
            g.text("1", q(-8.0, -8.3, 16.0, 16.0), 11.0 * k, BOLD, PANEL, Al::C);
        }
        Solid => g.fill_rr(q(-7.5, -5.0, 15.0, 10.0), 1.5 * k, col),
        Spot => {
            g.fill_rr(q(-8.0, -7.0, 16.0, 14.0), 2.0 * k, C(col.0, 0.35));
            g.circle(p(0.0, 0.0), 4.2 * k, col);
        }
        Expand => {
            g.stroke_dash(q(-7.5, -7.5, 15.0, 15.0), 1.2 * k, col);
            g.fill_rr(q(-3.5, -3.5, 7.0, 7.0), 1.0 * k, col);
        }
    }
}

impl Win for Edit {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match m {
            WM_PAINT => {
                let act = self.ui.fired();
                self.frame(h);
                self.want_words(h);
                unsafe {
                    let _ = ValidateRect(Some(h), None);
                }
                if act {
                    redraw(h); // the picture was drawn before the click took effect
                }
            }
            WM_ERASEBKGND => return Some(1),
            WM_SIZE => {
                self.clamp_pan();
                redraw(h);
            }
            WM_GETMINMAXINFO => {
                let i = unsafe { &mut *(l.0 as *mut MINMAXINFO) };
                let k = win_scale(h);
                i.ptMinTrackSize = POINT { x: (700.0 * k) as i32, y: (430.0 * k) as i32 };
            }
            WM_DPICHANGED => {
                let q = unsafe { *(l.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(h, None, q.left, q.top, rw(&q), rh(&q), SWP_NOZORDER | SWP_NOACTIVATE);
                }
                redraw(h);
            }
            WM_APP => match w.0 {
                0 => self.scan(h),
                1 => self.action(h, l.0 as u32),
                _ => {
                    let n = l.0 as usize;
                    let items: Vec<(&str, bool, bool)> = TOOLS[n..].iter().map(|x| (t(x.1), x.0 == self.tool, true)).collect();
                    if let Some(i) = menu(h, &items, None) {
                        self.set_tool(h, TOOLS[n + i].0);
                    }
                }
            },
            WM_APP_DONE => {
                if w.0 == JOB_WORDS {
                    let (g, v): (u32, Vec<Word>) = unsafe { take(l) };
                    if g == self.gen {
                        self.cache.words = Some(Arc::new(v));
                        if self.marks.iter().any(|m| matches!(m.kind, Kind::Blur { text: true, .. })) {
                            redraw(h);
                        }
                    }
                } else {
                    let (g, v): (u32, Vec<String>) = unsafe { take(l) };
                    if g == self.gen && !v.is_empty() {
                        self.qr = v;
                        redraw(h);
                    }
                }
            }
            WM_SETCURSOR if l.0 & 0xffff == HTCLIENT as isize => {
                let p = self.to_img(self.ui.mx, self.ui.my);
                let on = self.area.has(self.ui.mx, self.ui.my) && self.ui.hot == 0;
                set_cursor(if !on {
                    IDC_ARROW
                } else if matches!(self.drag, Drag::Move { .. }) || self.hit_handle(self.ui.mx, self.ui.my).is_some() {
                    IDC_SIZEALL
                } else if self.tool == Select {
                    if self.hit_mark(p, false).is_some() { IDC_SIZEALL } else if self.word_at(p) { IDC_IBEAM } else { IDC_ARROW }
                } else if self.tool == Text {
                    IDC_IBEAM
                } else {
                    IDC_CROSS
                });
                return Some(1);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                self.ui.input(h, m, w, l);
                if self.ui.hot == 0 {
                    if self.typing.is_none() {
                        self.ui.focus = 0;
                    }
                    unsafe { SetCapture(h) };
                    self.press(h, self.ui.mx, self.ui.my);
                } else if self.typing.is_some() && !(310..=346).contains(&self.ui.hot) {
                    self.commit(h);
                }
                redraw(h);
            }
            WM_MOUSEMOVE => {
                if self.ui.active == 300 {
                    // info chip dragged out: hand over a file
                    let (x, y) = lparam_xy(l);
                    if (x as f32 - self.ui.mx).abs() + (y as f32 - self.ui.my).abs() > 2.0 {
                        self.ui.reset();
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        let i = self.render(true);
                        if let Some(p) = out::temp_file(&out::default_name(), "png", &i.png(self.s, true)) {
                            if out::drag_file(h, &p) {
                                self.mark_clean();
                            }
                        }
                        redraw(h);
                    }
                    return Some(0);
                }
                if self.ui.input(h, m, w, l) {
                    redraw(h);
                }
                if !matches!(self.drag, Drag::None) {
                    self.drag_to(h, self.ui.mx, self.ui.my);
                }
            }
            WM_LBUTTONUP => {
                if !matches!(self.drag, Drag::None) {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let (x, y) = lparam_xy(l);
                    self.release(h, x as f32, y as f32);
                }
                let slid = (440..=443).contains(&self.ui.active) || (540..=543).contains(&self.ui.active) || self.pop != Pop::None;
                if self.ui.input(h, m, w, l) {
                    redraw(h);
                }
                if slid {
                    // popover values are saved once, on release
                    unsafe {
                        let _ = PostMessageW(Some(h), WM_APP + 7, WPARAM(0), LPARAM(0));
                    }
                }
            }
            x if x == WM_APP + 7 => self.keep(),
            WM_CAPTURECHANGED => {
                if l.0 != h.0 as isize {
                    self.ui.reset();
                }
            }
            WM_MBUTTONDOWN => {
                let (x, y) = lparam_xy(l);
                unsafe { SetCapture(h) };
                self.drag = Drag::Pan { last: (x as f32, y as f32) };
            }
            WM_MBUTTONUP => {
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.drag = Drag::None;
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let d = (w.0 >> 16) as i16 as f32 / 120.0;
                if ctrl() {
                    self.zoom_at(self.ui.mx, self.ui.my, 1.15f32.powf(d));
                } else {
                    let s = d * 60.0 * self.ui.k;
                    if m == WM_MOUSEHWHEEL { self.pan.0 -= s } else if shift() { self.pan.0 += s } else { self.pan.1 += s }
                    self.clamp_pan();
                }
                redraw(h);
            }
            WM_KEYDOWN => {
                let vk = VIRTUAL_KEY(w.0 as u16);
                if self.typing.is_none() && self.ui.focus != 0 {
                    self.ui.input(h, m, w, l);
                    redraw(h);
                }
                self.key(h, vk, l.0 & (1 << 30) != 0);
            }
            WM_CHAR => {
                let ch = char::from_u32(w.0 as u32).filter(|c| !c.is_control());
                if let Some((id, _)) = &self.typing {
                    let id = *id;
                    if let Some(c) = ch {
                        self.write(id, &[c], &[]);
                        redraw(h);
                    }
                } else if self.ui.focus != 0 {
                    self.ui.input(h, m, w, l);
                    redraw(h);
                    unsafe {
                        let _ = PostMessageW(Some(h), WM_APP + 7, WPARAM(0), LPARAM(0));
                    }
                } else if let Some(c) = ch {
                    let s = c.to_uppercase().to_string();
                    if let Some(x) = TOOLS.iter().find(|x| x.2 == s) {
                        self.set_tool(h, x.0);
                    }
                }
            }
            WM_TIMER if w.0 == T_CARET => {
                self.caret_on = !self.caret_on;
                redraw(h);
            }
            WM_CLOSE => {
                self.commit(h);
                if self.dirty() {
                    let ok = unsafe {
                        MessageBoxW(
                            Some(h),
                            &windows::core::HSTRING::from(t("It has not been copied or saved yet.")),
                            &windows::core::HSTRING::from(t("Discard this screenshot?")),
                            MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
                        ) == IDOK
                    };
                    if !ok {
                        app::stay();
                        return Some(0);
                    }
                }
                close(h);
            }
            WM_DESTROY => app::editor_closed(h),
            _ => {
                if self.ui.input(h, m, w, l) {
                    redraw(h);
                }
                return None;
            }
        }
        Some(0)
    }
}

/// Off-screen render of the whole editor, for the test harness and the README pictures.
#[cfg(test)]
pub fn demo(img: Arc<Img>, c: cfg::Cfg, marks: Vec<Mark>, tool: u8, w: i32, h: i32, k: f32, pop: u8) -> Img {
    let shot = Shot { img: img.clone(), scale: k, at: rc(0, 0, img.w, img.h) };
    let first = Snap { img: img.clone(), marks: vec![] };
    let mut e = Edit {
        ui: Ui::new(k), s: k, img, gen: 0, asked: None, next: 100, sel: marks.last().map(|m| m.id).filter(|_| tool != 3 && tool != 1), marks,
        tool: TOOLS[tool as usize % 15].0, undo: vec![first.clone()], redo: vec![], clean: (first, String::new()), drag: Drag::None, zoom: None, pan: (0.0, 0.0),
        pop: match pop { 1 => Pop::Back, 2 => Pop::Water, _ => Pop::None },
        cache: Cache::default(), deco: DecoCache::default(), picked: vec![], qr: vec![], crop: R::default(), grow: [0; 4], fill: 0,
        typing: None, caret_on: true, view: None, down: (0.0, 0.0), area: R::default(), shot, c,
    };
    e.crop = e.full().grow(-60.0);
    e.ui.surface(w, h);
    let (wf, hf) = (w as f32, h as f32);
    e.area = r(66.0 * k, 58.0 * k, wf - 80.0 * k, hf - 120.0 * k);
    e.ui.start();
    e.ui.g().clear(BACK);
    e.canvas();
    let nul = HWND::default();
    e.rail(nul, hf);
    e.top(nul, wf);
    e.bottom(nul, wf, hf);
    match e.pop {
        Pop::Back => e.back_pop(nul, wf, hf),
        Pop::Water => e.water_pop(nul, wf, hf),
        _ => {}
    }
    e.ui.finish();
    e.ui.g().to_img()
}
