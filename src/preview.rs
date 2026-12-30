//! Small floating windows: the after-capture preview, toasts, recognised text, countdown.
use crate::app::{self, Shot};
use crate::cfg;
use crate::gfx::*;
use crate::img::Img;
use crate::lang::t;
use crate::out;
use crate::sys::*;
use crate::ui::*;
use std::path::PathBuf;
use std::sync::Arc;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::*;

const POP: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0);

fn popup(at: RECT, activate: bool, win: Box<dyn Win>) -> HWND {
    let ex = if activate { POP } else { POP | WS_EX_NOACTIVATE };
    let h = create(Spec { title: "Enstantane", style: WS_POPUP, ex, rect: at, owner: None }, win);
    dress(h, false);
    hide_from_capture(h, true);
    unsafe {
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
    }
    if activate {
        focus(h);
    }
    h
}

// ---- preview ----

pub struct Preview {
    ui: Ui,
    shot: Shot,
    thumb: Img,
    secs: u32,
    saved: Option<PathBuf>,
    film: Option<String>, // a recording: length and size
    qr: Vec<String>,
    press: Option<POINT>,
    hovering: bool,
    menu: bool,
}
const T_CLOSE: usize = 1;
const JOB_QR: usize = 1;

pub fn open(shot: Shot, saved: Option<PathBuf>, secs: u32) -> HWND {
    build(shot, saved, secs, None)
}
/// A finished recording. `shot` is its first picture.
pub fn open_film(shot: Shot, path: PathBuf, len: u32) -> HWND {
    let kb = path.metadata().map_or(0.0, |m| m.len() as f64 / 1024.0);
    let size = if kb < 1000.0 { format!("{kb:.0} KB") } else { format!("{:.1} MB", kb / 1024.0) };
    let tag = format!("{} · {size}", crate::recbar::clock(len as u64));
    build(shot, Some(path), 12, Some(tag))
}
fn build(shot: Shot, saved: Option<PathBuf>, secs: u32, film: Option<String>) -> HWND {
    let c = cfg::get();
    let m = mon_of_rect(&shot.at);
    let k = m.scale;
    let (w, h) = ((350.0 * k) as i32, (214.0 * k) as i32);
    let (wk, a) = (m.work, shot.at);
    let i = (16.0 * k) as i32;
    let pos = if c.preview_pos == 0 && c.action != 0 { 4 } else { c.preview_pos };
    let (x, y) = match pos {
        1 => (wk.left + i, wk.top + i),
        2 => (wk.right - w - i, wk.top + i),
        3 => (wk.left + i, wk.bottom - h - i),
        4 => (wk.right - w - i, wk.bottom - h - i),
        _ => {
            let g = (14.0 * k) as i32;
            let p = cursor();
            let cy = (a.top + a.bottom - h) / 2;
            if a.right + g + w <= wk.right - 10 {
                (a.right + g, cy)
            } else if a.left - g - w >= wk.left + 10 {
                (a.left - g - w, cy)
            } else if a.bottom + g + h <= wk.bottom - 10 {
                ((a.left + a.right - w) / 2, a.bottom + g)
            } else if a.top - g - h >= wk.top + 10 {
                ((a.left + a.right - w) / 2, a.top - g - h)
            } else {
                (p.x + g, p.y + g)
            }
        }
    };
    let x = x.clamp(wk.left + 10, (wk.right - w - 10).max(wk.left + 10));
    let y = y.clamp(wk.top + 10, (wk.bottom - h - 10).max(wk.top + 10));
    let thumb = shot.img.thumb((322.0 * k) as i32, (138.0 * k) as i32);
    let scan = c.read_qr && film.is_none();
    // A recording can end by itself while you type elsewhere, so its preview never takes the keyboard.
    let focus = c.preview_focus && secs > 0 && film.is_none();
    let mut p = Preview { ui: Ui::new(k), thumb, secs, saved, film, qr: vec![], press: None, hovering: false, menu: false, shot };
    p.ui.surface(w, h);
    let img = p.shot.img.clone();
    let hw = popup(rc(x, y, x + w, y + h), focus, Box::new(p));
    if secs > 0 {
        timer(hw, T_CLOSE, secs * 1000);
    }
    if scan {
        let t = hw.0 as isize;
        worker(move || post_box(t, JOB_QR, crate::ocr::qr(&img)));
    }
    hw
}

impl Preview {
    fn frame(&mut self, h: HWND) {
        let k = self.ui.k;
        let (w, hg) = (self.ui.g().w as f32, self.ui.g().h as f32);
        self.ui.start();
        self.ui.g().clear(PANEL);
        let area = r(14.0 * k, 14.0 * k, w - 28.0 * k, 140.0 * k);
        let g = self.ui.g();
        g.fill_rr(area, 8.0 * k, C(0x000000, 0.25));
        let (tw, th) = (self.thumb.w as f32, self.thumb.h as f32);
        let q = r((area.cx() - tw / 2.0).round(), (area.cy() - th / 2.0).round(), tw, th);
        if let Some(b) = g.bitmap(&self.thumb) {
            g.clip_rr(q, 4.0 * k, || g.image(&b, q, None, 1.0, false));
        }
        if self.film.is_some() {
            g.circle((area.cx(), area.cy()), 21.0 * k, C(0x16171A, 0.8));
            g.icon(0xE768, r(area.cx() - 19.0 * k, area.cy() - 20.0 * k, 40.0 * k, 40.0 * k), 17.0 * k, INK);
        }
        self.ui.hit(1, area);
        let mut act = 0;
        // Tools sit on the picture and only show up when the pointer does.
        let over = self.hovering;
        if over {
            let icons = [(11, 0xE72D, t("Share")), (10, 0xE8D2, t("Copy text")), (12, 0xE718, t("Pin to screen"))];
            let icons = &icons[..if self.film.is_some() { 1 } else { 3 }];
            let n = icons.len() as f32;
            let bw = 32.0 * k;
            let bar = r(area.right() - 6.0 * k - n * bw, area.y + 6.0 * k, n * bw, 30.0 * k);
            self.ui.g().fill_rr(bar, 7.0 * k, C(0x16171A, 0.88));
            for (i, &(id, ic, tip)) in icons.iter().enumerate() {
                if self.ui.icon_btn(id, r(bar.x + i as f32 * bw, bar.y, bw, bar.h), ic, tip, false, true) {
                    act = id;
                }
            }
        }
        if over || self.secs == 0 {
            let x = r(area.x + 6.0 * k, area.y + 6.0 * k, 30.0 * k, 30.0 * k);
            self.ui.g().fill_rr(x, 7.0 * k, C(0x16171A, 0.88));
            if self.ui.icon_btn(13, x, 0xE711, t("Close"), false, true) {
                act = 13;
            }
        }
        let g = self.ui.g();
        let s = self.film.clone().unwrap_or_else(|| format!("{} × {}", self.shot.img.w, self.shot.img.h));
        let l = layout(&s, 11.0 * k, REG, 0.0);
        let tag = r(area.x + 6.0 * k, area.bottom() - 24.0 * k, l.w + 14.0 * k, 18.0 * k);
        g.fill_rr(tag, 5.0 * k, C(0x16171A, 0.8));
        g.draw_text(&l, (tag.x + 7.0 * k, tag.y + (tag.h - l.h) / 2.0), INK);
        let y = hg - 46.0 * k;
        let b = |x: f32, w: f32| r(x * k, y, w * k, 32.0 * k);
        if self.ui.icon_btn(20, b(14.0, 34.0), 0xE74D, t("Discard"), false, true) {
            act = 20;
        }
        let mut x = 52.0;
        if !self.qr.is_empty() {
            if self.ui.icon_btn(21, b(x, 34.0), 0xED14, t("QR code found"), true, true) {
                act = 21;
            }
            x += 38.0;
        }
        let right = 336.0;
        if self.ui.primary(24, b(right - 82.0, 82.0), if self.film.is_some() { t("Play") } else { t("Edit") }) {
            act = 24;
        }
        if self.ui.btn(23, b(right - 82.0 - 84.0, 78.0), t("Copy"), false, true) {
            act = 23;
        }
        if self.ui.btn(22, b((right - 82.0 - 84.0 - 82.0).max(x), 76.0), if self.saved.is_some() { t("Show") } else { t("Save") }, false, true) {
            act = 22;
        }
        self.ui.finish();
        self.ui.present(h);
        if act != 0 {
            self.act(h, act);
        }
    }

    fn act(&mut self, h: HWND, a: u32) {
        let s = self.shot.clone();
        if let (true, Some(p)) = (self.film.is_some(), self.saved.clone()) {
            match a {
                11 => {
                    kill_timer(h, T_CLOSE);
                    self.secs = 0;
                    if let Err(e) = out::share(h, &p) {
                        toast(&e.message(), None);
                    }
                    return;
                }
                23 => {
                    if out::copy_file(h, &p) {
                        toast(t("Recording copied"), None);
                        close(h);
                    } else {
                        beep();
                    }
                    return;
                }
                24 => {
                    close(h);
                    return out::open(&p.to_string_lossy());
                }
                10 | 12 => return,
                _ => {}
            }
        }
        match a {
            10 => {
                close(h);
                app::captured(app::Tool::Text, s);
            }
            11 => {
                if let Some(p) = out::temp_file(&out::default_name(), "png", &s.img.png(s.scale, true)) {
                    kill_timer(h, T_CLOSE);
                    self.secs = 0;
                    if let Err(e) = out::share(h, &p) {
                        toast(&e.message(), None);
                    }
                }
            }
            12 => {
                close(h);
                crate::pin::open(s.img, s.scale, s.at);
            }
            13 => close(h),
            20 => {
                if let Some(p) = &self.saved {
                    out::recycle(p);
                }
                app::forget_latest(&s);
                close(h);
            }
            21 => {
                let q = self.qr.join("\n");
                close(h);
                text_card(t("QR code"), &q, true, false);
            }
            22 => {
                if let Some(p) = &self.saved {
                    out::reveal(p);
                    close(h);
                } else if app::save(&s).is_some() {
                    close(h);
                }
            }
            23 => {
                if out::copy_image(h, &s.img, s.scale) {
                    toast(t("Screenshot copied"), None);
                    close(h);
                } else {
                    beep();
                }
            }
            24 => {
                close(h);
                crate::edit::open(s);
            }
            _ => {}
        }
    }
}

impl Win for Preview {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match m {
            WM_PAINT => self.frame(h),
            WM_ERASEBKGND => return Some(1),
            WM_MOUSEMOVE => {
                if !self.hovering {
                    self.hovering = true;
                    kill_timer(h, T_CLOSE);
                    redraw(h);
                }
                if let Some(p) = self.press {
                    let (x, y) = lparam_xy(l);
                    if (x - p.x).abs() + (y - p.y).abs() > 6 {
                        self.press = None;
                        self.ui.input(h, WM_LBUTTONUP, w, LPARAM(-1));
                        self.ui.reset();
                        let s = &self.shot;
                        let p = match &self.saved {
                            Some(p) if self.film.is_some() => Some(p.clone()),
                            _ => out::temp_file(&out::default_name(), "png", &s.img.png(s.scale, true)),
                        };
                        if let Some(p) = p {
                            if out::drag_file(h, &p) {
                                close(h);
                            }
                        }
                        return Some(0);
                    }
                }
                if self.ui.input(h, m, w, l) {
                    redraw(h);
                }
            }
            WM_MOUSELEAVE => {
                self.hovering = false;
                if self.secs > 0 && !self.menu {
                    timer(h, T_CLOSE, self.secs * 1000);
                }
                self.ui.input(h, m, w, l);
                redraw(h);
            }
            WM_LBUTTONDOWN => {
                self.ui.input(h, m, w, l);
                if self.ui.hot == 1 {
                    let (x, y) = lparam_xy(l);
                    self.press = Some(POINT { x, y });
                }
                redraw(h);
            }
            WM_LBUTTONUP => {
                let click = self.press.take().is_some() && self.ui.hot == 1;
                self.ui.input(h, m, w, l);
                if click {
                    self.act(h, 24);
                } else {
                    redraw(h);
                }
            }
            WM_KEYDOWN => {
                let a = match (VIRTUAL_KEY(w.0 as u16), ctrl()) {
                    (VK_ESCAPE, _) | (VIRTUAL_KEY(0x57), true) => 13,
                    (VK_RETURN, _) | (VIRTUAL_KEY(0x45), _) => 24,
                    (VK_DELETE, _) | (VK_BACK, _) => 20,
                    (VIRTUAL_KEY(0x43), true) => 23,
                    (VIRTUAL_KEY(0x53), true) => 22,
                    (VIRTUAL_KEY(0x50), true) => 12,
                    _ => 0,
                };
                if a != 0 && l.0 & (1 << 30) == 0 {
                    self.act(h, a);
                }
            }
            WM_TIMER if w.0 == T_CLOSE => close(h),
            WM_APP_DONE => {
                self.qr = unsafe { take(l) };
                redraw(h);
            }
            WM_DESTROY => app::preview_closed(h),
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

// ---- toast ----

struct Toast {
    ui: Ui,
    s: String,
    swatch: Option<u32>,
}
pub fn toast(s: &str, swatch: Option<u32>) {
    app::close_toast();
    let m = mon_at(cursor());
    let k = m.scale;
    let l = layout(s, 13.0 * k, SEMI, 0.0);
    let w = ((l.w + (36.0 + if swatch.is_some() { 24.0 } else { 0.0 }) * k) as i32).min(rw(&m.work) - 40);
    let hg = (38.0 * k) as i32;
    let x = (m.work.left + m.work.right - w) / 2;
    let y = m.work.bottom - hg - (40.0 * k) as i32;
    let mut t = Toast { ui: Ui::new(k), s: s.to_string(), swatch };
    t.ui.surface(w, hg);
    let h = popup(rc(x, y, x + w, y + hg), false, Box::new(t));
    timer(h, 1, 1900);
    app::toast_opened(h);
}
impl Win for Toast {
    fn msg(&mut self, h: HWND, m: u32, _: WPARAM, _: LPARAM) -> Option<isize> {
        match m {
            WM_PAINT => {
                let k = self.ui.k;
                let (w, hg) = (self.ui.g().w as f32, self.ui.g().h as f32);
                self.ui.start();
                let g = self.ui.g();
                g.clear(PANEL);
                let mut x = 18.0 * k;
                if let Some(c) = self.swatch {
                    g.fill_rr(r(x, hg / 2.0 - 8.0 * k, 16.0 * k, 16.0 * k), 4.0 * k, C(c, 1.0));
                    g.stroke_rr(r(x, hg / 2.0 - 8.0 * k, 16.0 * k, 16.0 * k), 4.0 * k, 1.0, C(0xFFFFFF, 0.3));
                    x += 24.0 * k;
                }
                g.text(&self.s, r(x, 0.0, w - x - 8.0 * k, hg), 13.0 * k, SEMI, INK, Al::L);
                self.ui.finish();
                self.ui.present(h);
            }
            WM_TIMER | WM_LBUTTONDOWN => close(h),
            WM_DESTROY => app::toast_closed(h),
            _ => return None,
        }
        Some(0)
    }
}

// ---- recognised text / QR payload ----

struct Card {
    ui: Ui,
    title: String,
    body: String,
    scroll: f32,
    qr: bool,
    copied: bool,
}
pub fn text_card(title: &str, body: &str, qr: bool, copied: bool) {
    let m = mon_at(cursor());
    let k = m.scale;
    let l = layout(body, 13.0 * k, REG, 328.0 * k);
    let (w, hg) = ((360.0 * k) as i32, ((l.h + 104.0 * k).min(340.0 * k)) as i32);
    let p = cursor();
    let x = (p.x + 12).clamp(m.work.left + 12, m.work.right - w - 12);
    let y = (p.y + (18.0 * k) as i32).clamp(m.work.top + 12, m.work.bottom - hg - 12);
    let mut c = Card { ui: Ui::new(k), title: title.into(), body: body.into(), scroll: 0.0, qr, copied };
    c.ui.surface(w, hg);
    let h = popup(rc(x, y, x + w, y + hg), qr, Box::new(c));
    if !qr {
        timer(h, T_CLOSE, 5000);
    }
}
impl Win for Card {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match m {
            WM_PAINT => {
                let k = self.ui.k;
                let (wd, hg) = (self.ui.g().w as f32, self.ui.g().h as f32);
                self.ui.start();
                let g = self.ui.g();
                g.clear(PANEL);
                g.text(&self.title, r(16.0 * k, 10.0 * k, wd - 60.0 * k, 24.0 * k), 13.5 * k, SEMI, INK, Al::L);
                let view = r(16.0 * k, 40.0 * k, wd - 32.0 * k, hg - 92.0 * k);
                let t2 = layout(&self.body, 13.0 * k, REG, view.w);
                self.scroll = self.scroll.clamp(0.0, (t2.h - view.h).max(0.0));
                g.clip(view);
                g.draw_text(&t2, (view.x, view.y - self.scroll), DIM);
                g.unclip();
                let mut a = 0;
                if self.ui.icon_btn(1, r(wd - 40.0 * k, 8.0 * k, 30.0 * k, 28.0 * k), 0xE711, t("Close"), false, true) {
                    a = 1;
                }
                let y = hg - 42.0 * k;
                let url = crate::ocr::is_url(&self.body);
                if self.ui.btn(2, r(wd - 106.0 * k, y, 90.0 * k, 30.0 * k), t("Copy"), false, true) {
                    a = 2;
                }
                if url && self.ui.primary(3, r(wd - 216.0 * k, y, 104.0 * k, 30.0 * k), t("Open link")) {
                    a = 3;
                }
                if self.copied {
                    self.ui.g().text(t("Copied to the clipboard"), r(16.0 * k, y, 200.0 * k, 30.0 * k), 11.5 * k, REG, C(0x7ED492, 1.0), Al::L);
                }
                self.ui.finish();
                self.ui.present(h);
                match a {
                    1 => close(h),
                    2 => {
                        if out::copy_text(h, &self.body) {
                            close(h);
                        } else {
                            toast(t("The clipboard is busy, try again"), None);
                        }
                    }
                    3 => {
                        out::open(&self.body);
                        close(h);
                    }
                    _ => {}
                }
            }
            WM_MOUSEWHEEL => {
                self.scroll -= (w.0 >> 16) as i16 as f32 * 0.4;
                redraw(h);
            }
            WM_TIMER if w.0 == T_CLOSE => close(h),
            WM_KEYDOWN if w.0 as u16 == VK_ESCAPE.0 => close(h),
            WM_ACTIVATE if self.qr && w.0 & 0xffff == 0 => unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            _ => {
                if m == WM_MOUSEMOVE {
                    kill_timer(h, T_CLOSE);
                } else if m == WM_MOUSELEAVE && !self.qr {
                    timer(h, T_CLOSE, 5000);
                }
                if self.ui.input(h, m, w, l) {
                    redraw(h);
                }
                return None;
            }
        }
        Some(0)
    }
}

// ---- countdown ----

struct Count {
    ui: Ui,
    left: u32,
    all: u32,
}
/// Posts `WM_APP_DONE`-free callback through `app::countdown_done` when it reaches zero.
pub fn countdown(secs: u32) -> HWND {
    let m = mon_at(cursor());
    let k = m.scale;
    let s = (84.0 * k) as i32;
    let x = (m.work.left + m.work.right - s) / 2;
    let y = m.work.top + (36.0 * k) as i32;
    let mut c = Count { ui: Ui::new(k), left: secs, all: secs };
    c.ui.surface(s, s);
    let h = popup(rc(x, y, x + s, y + s), false, Box::new(c));
    timer(h, 1, 1000);
    h
}
impl Win for Count {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match m {
            WM_PAINT => {
                let k = self.ui.k;
                let s = self.ui.g().w as f32;
                self.ui.start();
                let g = self.ui.g();
                g.clear(PANEL);
                let f = self.left as f32 / self.all as f32;
                let n = 60;
                let pts: Vec<P> = (0..=(n as f32 * f) as i32)
                    .map(|i| {
                        let a = -std::f32::consts::FRAC_PI_2 + i as f32 / n as f32 * std::f32::consts::TAU;
                        (s / 2.0 + a.cos() * 32.0 * k, s / 2.0 + a.sin() * 32.0 * k)
                    })
                    .collect();
                g.ellipse(r(s / 2.0 - 32.0 * k, s / 2.0 - 32.0 * k, 64.0 * k, 64.0 * k), 4.0 * k, C(0xFFFFFF, 0.12));
                g.draw_path(&path(|p| p.poly(&pts, false)), 4.0 * k, C(ACCENT, 1.0));
                let full = r(0.0, 0.0, s, s);
                if self.ui.is_hot(1) {
                    self.ui.g().icon(0xE711, full, 22.0 * k, INK);
                } else {
                    self.ui.g().text(&self.left.to_string(), full, 28.0 * k, SEMI, INK, Al::C);
                }
                let c = self.ui.hit(1, full);
                self.ui.finish();
                self.ui.present(h);
                if c {
                    close(h);
                }
            }
            WM_TIMER if w.0 == 1 => {
                self.left -= 1;
                if self.left == 0 {
                    close(h);
                    app::countdown_done();
                } else {
                    redraw(h);
                }
            }
            WM_DESTROY => app::countdown_closed(),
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

#[allow(dead_code)]
fn _keep(_: Arc<Img>) {}
