//! Scrolling capture: watch a fixed region while the user (or a synthetic wheel) scrolls it, and
//! append only the rows that were not there before.
use crate::app::{self, Shot, Tool};
use crate::cap::{grab_into, Dib};
use crate::cfg;
use crate::gfx::*;
use crate::img::Img;
use crate::lang::t;
use crate::sys::*;
use crate::ui::Ui;
use std::sync::Arc;
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const COLS: usize = 48;
const MAX_PX: usize = 60_000_000;

/// Row fingerprints: each row reduced to 48 average brightness values.
#[derive(Clone)]
pub struct Sig {
    v: Vec<u8>,
}
impl Sig {
    pub fn new(px: &[u32], w: usize, h: usize) -> Sig {
        let mut v = Vec::with_capacity(h * COLS);
        for y in 0..h {
            let row = &px[y * w..(y + 1) * w];
            for c in 0..COLS {
                let (a, b) = (c * w / COLS, ((c + 1) * w / COLS).max(c * w / COLS + 1).min(w));
                let s: u32 = row[a..b].iter().map(|p| (p >> 16 & 255) + 2 * (p >> 8 & 255) + (p & 255)).sum();
                v.push((s / (4 * (b - a) as u32)) as u8);
            }
        }
        Sig { v }
    }
    fn row(&self, y: usize) -> &[u8] {
        &self.v[y * COLS..(y + 1) * COLS]
    }
}
fn row_diff(a: &[u8], b: &[u8], mask: &[u8; COLS]) -> u32 {
    let mut s = 0u32;
    for i in 0..COLS {
        s += (a[i].abs_diff(b[i]) & mask[i]).min(24) as u32;
    }
    s
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Same,
    Lost,
    Moved(i32),
}

pub struct Stitch {
    w: usize,
    h: usize,
    prev: Sig,
    pub out: Vec<u32>,
    pos: i32,
    foot: Option<usize>,
    tail: Vec<u32>,
    hint: i32,
    deepest: i32,
}
impl Stitch {
    pub fn new(px: &[u32], w: usize, h: usize) -> Stitch {
        Stitch { w, h, prev: Sig::new(px, w, h), out: px.to_vec(), pos: 0, foot: None, tail: vec![], hint: 0, deepest: 0 }
    }
    pub fn rows(&self) -> usize {
        self.out.len() / self.w + self.tail.len() / self.w
    }
    pub fn push(&mut self, px: &[u32]) -> Step {
        let cur = Sig::new(px, self.w, self.h);
        let h = self.h;
        // Which columns move at all? Side bars and fixed menus must not vote.
        let mut mask = [0u8; COLS];
        let mut moving = 0;
        for (c, m) in mask.iter_mut().enumerate() {
            let d: u32 = (0..h).map(|y| self.prev.v[y * COLS + c].abs_diff(cur.v[y * COLS + c]) as u32).sum();
            if d as f32 / h as f32 > 0.6 {
                *m = 255;
                moving += 1;
            }
        }
        if moving < 3 {
            // a caret or a small spinner, not a scroll
            return Step::Same;
        }
        let same = |y: usize| row_diff(self.prev.row(y), cur.row(y), &mask) <= moving as u32 / 2;
        let head = (0..h).take_while(|&y| same(y)).count().min(h * 2 / 5);
        let foot = self.foot.unwrap_or_else(|| (0..h).take_while(|&y| same(h - 1 - y)).count().min(h * 2 / 5));
        let (lo, hi) = (head, h - foot);
        let span = hi - lo;
        let min_over = (span / 10).max(12);
        if span <= min_over + 2 {
            return Step::Lost;
        }
        // cost(d): average difference when the page moved up by d rows (negative = scrolled back)
        let cost = |d: i32| -> (f32, u32) {
            let (a, b, n) = if d >= 0 { (lo + d as usize, lo, span - d as usize) } else { (lo, lo + (-d) as usize, span - (-d) as usize) };
            let (mut s, mut detail) = (0u32, 0u32);
            for i in 0..n {
                let rb = cur.row(b + i);
                s += row_diff(self.prev.row(a + i), rb, &mask);
                if i > 0 {
                    detail += row_diff(cur.row(b + i - 1), rb, &mask);
                }
            }
            let k = (n * moving) as f32;
            (s as f32 / k, (detail as f32 / k * 100.0) as u32)
        };
        let still = cost(0).0;
        let max = (span - min_over) as i32;
        let all: Vec<(i32, f32, u32)> = (-max..=max).filter(|d| *d != 0).map(|d| { let c = cost(d); (d, c.0, c.1) }).collect();
        let Some(best) = all.iter().copied().min_by(|a, b| a.1.total_cmp(&b.1)) else { return Step::Lost };
        if still <= best.1 {
            return Step::Same; // a video or banner plays, the page itself stands
        }
        if best.1 > 3.0 || best.2 < 20 {
            // Nothing fits, but most rows with something on them did not change: something plays on a page that stands still.
            let busy = |r: &[u8]| {
                let on = || r.iter().zip(&mask).filter(|x| *x.1 != 0).map(|x| *x.0);
                on().max().unwrap_or(0) - on().min().unwrap_or(0) > 8
            };
            let rows: Vec<usize> = (0..h).filter(|&y| busy(self.prev.row(y)) || busy(cur.row(y))).collect();
            return if rows.iter().filter(|&&y| same(y)).count() * 2 >= rows.len() { Step::Same } else { Step::Lost };
        }
        // Repeating content (tables, blank gaps) can fit in several places: trust the usual step, else wait.
        let rivals: Vec<i32> = all.iter().filter(|c| (c.0 - best.0).abs() > 2 && c.1 <= best.1 * 1.3 + 0.25).map(|c| c.0).collect();
        let d = if rivals.is_empty() {
            best.0
        } else if self.hint != 0 {
            let near = rivals.iter().copied().chain([best.0]).min_by_key(|d| (d - self.hint).abs()).unwrap();
            if (near - self.hint).abs() > 3 {
                return Step::Lost;
            }
            near
        } else {
            return Step::Lost;
        };
        if self.foot.is_none() {
            self.foot = Some(foot);
            self.out.truncate((h - foot) * self.w);
        }
        self.pos += d;
        self.hint = d;
        let have = (self.out.len() / self.w) as i32;
        let bottom = self.pos + (h - foot) as i32;
        if bottom > have {
            let from = (have - self.pos).max(0) as usize;
            self.out.extend_from_slice(&px[from * self.w..(h - foot) * self.w]);
        }
        if self.pos >= self.deepest {
            self.deepest = self.pos;
            self.tail = px[(h - foot) * self.w..].to_vec();
        }
        self.prev = cur;
        Step::Moved(d)
    }
    pub fn finish(mut self) -> Img {
        self.out.append(&mut self.tail);
        let h = self.out.len() / self.w;
        self.out.iter_mut().for_each(|p| *p |= 0xff00_0000);
        Img { w: self.w as i32, h: h as i32, px: self.out }
    }
}

struct Hud {
    ui: Ui,
    at: RECT,
    scale: f32,
    dib: Dib,
    st: Stitch,
    frame: HWND,
    started: Instant,
    changed: Instant,
    stepped: Instant,
    last_rows: usize,
    idle_steps: u32,
    lost: bool,
    auto: bool,
    home: POINT,
}

const T_POLL: usize = 1;
const HK_ENTER: i32 = 901;
const HK_ESC: i32 = 902;

pub fn open(at: RECT) {
    let m = mon_of_rect(&at);
    app::hide_own(true); // until the capture ends
    unsafe {
        let _ = windows::Win32::Graphics::Dwm::DwmFlush();
        let _ = windows::Win32::Graphics::Dwm::DwmFlush();
    }
    let Some(mut dib) = Dib::new(rw(&at), rh(&at)) else { return app::hide_own(false) };
    if rh(&at) < 60 || rw(&at) < COLS as i32 || !grab_into(&mut dib, at.left, at.top) {
        app::hide_own(false);
        crate::preview::toast(t("Choose a larger area"), None);
        return;
    }
    let (w, h) = (dib.w as usize, dib.h as usize);
    let st = Stitch::new(dib.px(), w, h);
    let frame = outline(&at, m.scale);
    let k = m.scale;
    let (hw, hh) = ((520.0 * k) as i32, (52.0 * k) as i32);
    let x = (m.work.left + m.work.right - hw) / 2;
    let mut y = m.work.top + (20.0 * k) as i32;
    if at.top < y + hh && at.bottom < m.work.bottom - hh - (30.0 * k) as i32 {
        y = m.work.bottom - hh - (20.0 * k) as i32;
    }
    let now = Instant::now();
    let auto = cfg::read(|c| c.auto_scroll);
    let mut hud = Hud {
        ui: Ui::new(k), at, scale: k, dib, st, frame, started: now, changed: now, stepped: now,
        last_rows: h, idle_steps: 0, lost: false, auto, home: cursor(),
    };
    hud.ui.surface(hw, hh);
    let h = create(
        Spec { title: "Enstantane", style: WS_POPUP, ex: WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, rect: rc(x, y, x + hw, y + hh), owner: None },
        Box::new(hud),
    );
    dress(h, false);
    hide_from_capture(h, true);
    unsafe {
        let _ = RegisterHotKey(Some(h), HK_ENTER, HOT_KEY_MODIFIERS(0), VK_RETURN.0 as u32);
        let _ = RegisterHotKey(Some(h), HK_ESC, HOT_KEY_MODIFIERS(0), VK_ESCAPE.0 as u32);
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        if auto {
            let _ = SetCursorPos((at.left + at.right) / 2, (at.top + at.bottom) / 2);
        }
    }
    timer(h, T_POLL, 60);
    app::scroll_opened(h);
}

struct Plain;
impl Win for Plain {
    fn msg(&mut self, _: HWND, m: u32, _: WPARAM, _: LPARAM) -> Option<isize> {
        (m == WM_NCHITTEST).then_some(HTTRANSPARENT as isize)
    }
}
/// Click-through dim with a hole, drawn once.
fn outline(at: &RECT, k: f32) -> HWND {
    let m = mon_of_rect(at).rect;
    let (w, h) = (rw(&m), rh(&m));
    let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED;
    let hw = create(Spec { title: "", style: WS_POPUP, ex, rect: m, owner: None }, Box::new(Plain));
    if let Some(mut d) = Dib::new(w, h) {
        let g = Gfx::new(w, h);
        g.begin();
        g.clear(C(0, 0.3));
        let q = r((at.left - m.left) as f32, (at.top - m.top) as f32, rw(at) as f32, rh(at) as f32);
        g.copying(|| g.fill(q, C(0, 0.0)));
        g.stroke(q.grow(1.5 * k), 2.0 * k, C(0x3D8BFF, 1.0));
        g.end();
        d.px().copy_from_slice(&g.to_img().px);
        unsafe {
            let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(hw, None, Some(&POINT { x: m.left, y: m.top }), Some(&SIZE { cx: w, cy: h }), Some(d.dc), Some(&POINT::default()), COLORREF(0), Some(&bf), ULW_ALPHA);
            hide_from_capture(hw, true);
            let _ = ShowWindow(hw, SW_SHOWNOACTIVATE);
        }
    }
    hw
}

impl Hud {
    fn step(&mut self, h: HWND) {
        if !grab_into(&mut self.dib, self.at.left, self.at.top) {
            return;
        }
        let s = self.st.push(self.dib.px());
        match s {
            Step::Same => {}
            Step::Moved(_) => {
                self.lost = false;
                self.changed = Instant::now();
            }
            Step::Lost => {
                self.lost = true;
            }
        }
        let rows = self.st.rows();
        if rows * self.at_w() > MAX_PX || self.started.elapsed().as_secs() > 180 {
            crate::preview::toast(t("Stopped at the size limit"), None);
            return self.done(h);
        }
        if self.auto && self.changed.elapsed().as_millis() > 160 && self.stepped.elapsed().as_millis() > if self.lost { 900 } else { 260 } {
            if rows == self.last_rows {
                self.idle_steps += 1;
                if self.idle_steps > 3 {
                    return self.done(h);
                }
            } else {
                self.idle_steps = 0;
                self.last_rows = rows;
            }
            self.stepped = Instant::now();
            wheel(-120);
        }
        redraw(h);
    }
    fn at_w(&self) -> usize {
        rw(&self.at) as usize
    }
    fn done(&mut self, h: HWND) {
        let _ = grab_into(&mut self.dib, self.at.left, self.at.top) && self.st.push(self.dib.px()) == Step::Same;
        let n = self.at_w();
        let st = std::mem::replace(&mut self.st, Stitch::new(&vec![0u32; n], n, 1));
        let shot = Shot { img: Arc::new(st.finish()), scale: self.scale, at: self.at };
        close(h);
        app::captured(Tool::Shot, shot);
    }
}
pub fn wheel(d: i32) {
    let mut i = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
    i.Anonymous.mi = MOUSEINPUT { mouseData: d as u32, dwFlags: MOUSEEVENTF_WHEEL, ..Default::default() };
    unsafe {
        SendInput(&[i], size_of::<INPUT>() as i32);
    }
}

impl Win for Hud {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match m {
            WM_PAINT => {
                let (k, wd, hg) = (self.ui.k, self.ui.g().w as f32, self.ui.g().h as f32);
                self.ui.start();
                self.ui.g().clear(PANEL);
                let s = if self.lost {
                    t("Lost track: scroll back a little")
                } else if self.auto {
                    t("Scrolling by itself, stops at the bottom")
                } else {
                    t("Scroll the page slowly, then press Enter")
                };
                let g = self.ui.g();
                g.icon(0xE74B, r(12.0 * k, 0.0, 24.0 * k, hg), 15.0 * k, C(ACCENT, 1.0));
                g.text(s, r(42.0 * k, 7.0 * k, wd - 230.0 * k, 20.0 * k), 12.5 * k, SEMI, if self.lost { C(0xFFC36B, 1.0) } else { INK }, Al::L);
                g.text(&format!("{} × {} px", self.at_w(), self.st.rows()), r(42.0 * k, 26.0 * k, wd - 230.0 * k, 18.0 * k), 11.5 * k, REG, DIM, Al::L);
                let esc = self.ui.btn(1, r(wd - 180.0 * k, 11.0 * k, 78.0 * k, 30.0 * k), t("Cancel"), false, true);
                let ok = self.ui.primary(2, r(wd - 94.0 * k, 11.0 * k, 82.0 * k, 30.0 * k), t("Done"));
                self.ui.finish();
                self.ui.present(h);
                if esc {
                    close(h);
                } else if ok {
                    self.done(h);
                }
            }
            WM_TIMER if w.0 == T_POLL => self.step(h),
            WM_HOTKEY => {
                if w.0 as i32 == HK_ENTER {
                    self.done(h)
                } else {
                    close(h)
                }
            }
            WM_CLOSE => self.done(h),
            WM_DESTROY => {
                unsafe {
                    let _ = UnregisterHotKey(Some(h), HK_ENTER);
                    let _ = UnregisterHotKey(Some(h), HK_ESC);
                    if self.auto {
                        let _ = SetCursorPos(self.home.x, self.home.y);
                    }
                }
                kill_timer(h, T_POLL);
                close(self.frame);
                app::hide_own(false);
                app::scroll_closed();
            }
            WM_MOUSEACTIVATE => return Some(MA_NOACTIVATE as isize),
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

#[cfg(test)]
mod tests {
    use super::*;
    /// A tall fake page: "text" lines of random blocks, with blank gaps.
    fn page(w: usize, h: usize, seed: u32) -> Vec<u32> {
        let mut s = seed;
        let mut rnd = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        };
        let mut p = vec![0xffffffffu32; w * h];
        let mut y = 10;
        while y + 14 < h {
            let mut x = 20;
            while x + 40 < w {
                let n = 8 + (rnd() % 50) as usize;
                let c = 0xff000000 | (rnd() % 100) * 0x010101;
                for yy in y..y + 12 {
                    for xx in x..(x + n).min(w) {
                        p[yy * w + xx] = c;
                    }
                }
                x += n + 6;
            }
            y += 20 + (rnd() % 30) as usize;
        }
        p
    }
    fn view(p: &[u32], w: usize, top: usize, h: usize, head: usize, foot: usize) -> Vec<u32> {
        let mut v = p[top * w..(top + h) * w].to_vec();
        for y in 0..head {
            for x in 0..w {
                v[y * w + x] = if (x / 9 + y / 7) % 2 == 0 { 0xff224466 } else { 0xffddeeff };
            }
        }
        for y in h - foot..h {
            for x in 0..w {
                v[y * w + x] = if (x / 11 + y / 5) % 3 == 0 { 0xff662244 } else { 0xffffeedd };
            }
        }
        v
    }
    #[test]
    fn plain_page_is_rebuilt_exactly() {
        let (w, h) = (600, 400);
        let p = page(w, 3000, 7);
        let mut s = Stitch::new(&view(&p, w, 0, h, 0, 0), w, h);
        let mut top = 0;
        for d in [37, 120, 5, 260, 1, 88, 200, 90, 310, 77] {
            top += d;
            assert_eq!(s.push(&view(&p, w, top, h, 0, 0)), Step::Moved(d as i32));
        }
        let o = s.finish();
        assert_eq!(o.h as usize, top + h);
        assert!(o.px == p[..(top + h) * w]);
    }
    #[test]
    fn sticky_bars_appear_once_and_back_scroll_adds_nothing() {
        let (w, h) = (500, 420);
        let p = page(w, 2500, 99);
        let mut s = Stitch::new(&view(&p, w, 0, h, 40, 30), w, h);
        for top in [60, 150, 90, 150, 300, 300, 420] {
            assert_ne!(s.push(&view(&p, w, top, h, 40, 30)), Step::Lost);
        }
        let o = s.finish();
        assert_eq!(o.h as usize, 420 + h);
        let body = 40 * w..(420 + h - 30) * w;
        assert!(o.px[body.clone()] == p[body]);
    }
    #[test]
    fn unrelated_frame_is_rejected() {
        let (w, h) = (500, 400);
        let (a, b) = (page(w, 900, 3), page(w, 900, 1234));
        let mut s = Stitch::new(&view(&a, w, 0, h, 0, 0), w, h);
        assert_eq!(s.push(&view(&b, w, 200, h, 0, 0)), Step::Lost);
        assert_eq!(s.push(&view(&a, w, 0, h, 0, 0)), Step::Same);
        assert_eq!(s.push(&view(&a, w, 100, h, 0, 0)), Step::Moved(100));
    }
}
