//! The capture selector: one overlay across every monitor, painted by dirty rectangle.
use crate::app::{self, Shot, Tool};
use crate::cap::{self, Dib, Target};
use crate::cfg;
use crate::gfx::*;
use crate::img::{scale_px, Img};
use crate::lang::t;
use crate::sys::*;
use crate::ui::Ui;
use std::sync::Arc;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const BLUE: u32 = 0x3D8BFF;
const T_FLASH: usize = 1;

pub struct Sel {
    ui: Ui,
    vs: RECT,
    img: Img,
    live: bool,
    dib: Option<Dib>,
    tool: Tool,
    palette: bool,
    scroll: bool,
    mons: Vec<Mon>,
    wins: Vec<Target>,
    mon: Mon,
    m: POINT, // pointer in overlay coordinates
    drag: Option<(POINT, POINT)>,
    moving: Option<POINT>, // Space held
    hover: Option<RECT>,
    loupe: bool,
    zoom: f32,
    flash: Option<String>,
    last: Vec<RECT>,
    seen: RECT, // what was dirty, for the first paint
    prev: HWND,
    c: cfg::Cfg,
}

/// Photograph first, build the overlay second, show it last: no flash, nothing of ours in the shot.
pub fn open(tool: Tool, palette: bool) -> Option<HWND> {
    let c = cfg::get();
    let vs = virtual_screen();
    let prev = unsafe { GetForegroundWindow() };
    app::hide_own(true);
    let img = cap::screen(&vs, c.pointer && tool == Tool::Shot);
    app::hide_own(false);
    let img = img?;
    let live = !c.freeze && tool == Tool::Shot;
    let off = |q: &RECT| rc(q.left - vs.left, q.top - vs.top, q.right - vs.left, q.bottom - vs.top);
    let mut mons = monitors();
    for m in &mut mons {
        m.rect = off(&m.rect);
        m.work = off(&m.work);
    }
    let mut wins = cap::targets(!c.hide_own);
    for w in &mut wins {
        w.rect = off(&w.rect);
    }
    let p = cursor();
    let m = POINT { x: p.x - vs.left, y: p.y - vs.top };
    let mon = *mons.iter().find(|q| inside(&q.rect, m.x, m.y)).or(mons.first())?;
    let mut s = Sel {
        ui: Ui::new(mon.scale),
        vs, img, live, tool, palette, mons, wins, mon, m,
        dib: if live { Dib::new(rw(&vs), rh(&vs)) } else { None },
        scroll: tool == Tool::Scroll,
        drag: None, moving: None, hover: None,
        loupe: c.loupe || tool == Tool::Color,
        zoom: c.loupe_zoom.clamp(0.5, 4.33),
        flash: None, last: vec![], seen: RECT::default(), prev, c,
    };
    s.ui.surface(rw(&vs), rh(&vs));
    s.track();
    s.paint(&rc(0, 0, rw(&vs), rh(&vs)));
    let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | if live { WS_EX_LAYERED } else { WINDOW_EX_STYLE(0) };
    let h = create(Spec { title: "Enstantane", style: WS_POPUP, ex, rect: vs, owner: None }, Box::new(s));
    dress(h, false);
    if app::recording() {
        hide_from_capture(h, true);
    }
    unsafe {
        let none = 1i32; // DWMWCP_DONOTROUND
        let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(h, windows::Win32::Graphics::Dwm::DWMWA_WINDOW_CORNER_PREFERENCE, &none as *const _ as _, 4);
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), vs.left, vs.top, rw(&vs), rh(&vs), SWP_NOACTIVATE);
        SendMessageW(h, WM_APP, None, None); // layered first frame
        let _ = ShowWindow(h, SW_SHOW);
        focus(h);
        let _ = UpdateWindow(h);
    }
    Some(h)
}

pub fn color_text(c: u32, fmt: u8, bare: bool) -> String {
    let (r, g, b) = (c >> 16 & 255, c >> 8 & 255, c & 255);
    let f = |v: u32| v as f32 / 255.0;
    match fmt {
        1 => format!("rgb({r}, {g}, {b})"),
        2 => {
            let (r, g, b) = (f(r), f(g), f(b));
            let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
            let (l, d) = ((mx + mn) / 2.0, mx - mn);
            let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
            let h = if d == 0.0 { 0.0 } else if mx == r { ((g - b) / d).rem_euclid(6.0) } else if mx == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
            format!("hsl({}, {}%, {}%)", (h * 60.0).round() as u32 % 360, (s * 100.0).round(), (l * 100.0).round())
        }
        3 => format!("new Color({:.3}f, {:.3}f, {:.3}f)", f(r), f(g), f(b)),
        _ => format!("{}{:06X}", if bare { "" } else { "#" }, c & 0xffffff),
    }
}

impl Sel {
    fn rect(&self) -> Option<RECT> {
        let (a, mut b) = self.drag?;
        let mut a = a;
        let m = &self.mon.rect;
        let (mut dx, mut dy) = (b.x - a.x, b.y - a.y);
        if shift() {
            let d = dx.abs().max(dy.abs());
            dx = d * if dx < 0 { -1 } else { 1 };
            dy = d * if dy < 0 { -1 } else { 1 };
            b = POINT { x: a.x + dx, y: a.y + dy };
        }
        if alt() {
            a = POINT { x: a.x - dx, y: a.y - dy };
        }
        Some(inter(&rc(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x) + 1, a.y.max(b.y) + 1), m))
    }
    fn dragging(&self) -> bool {
        self.drag.is_some_and(|(a, b)| (a.x - b.x).abs() >= 4 || (a.y - b.y).abs() >= 4)
    }
    fn picks_windows(&self) -> bool {
        self.tool != Tool::Color
    }
    /// Refresh monitor and window under the pointer.
    fn track(&mut self) {
        if self.drag.is_none() {
            if let Some(m) = self.mons.iter().find(|q| inside(&q.rect, self.m.x, self.m.y)) {
                self.mon = *m;
                self.ui.k = m.scale;
            }
        }
        self.hover = None;
        if self.drag.is_none() && self.picks_windows() && self.ui.hot == 0 {
            self.hover = self.wins.iter().find(|w| inside(&w.rect, self.m.x, self.m.y)).map(|w| inter(&w.rect, &rc(0, 0, self.img.w, self.img.h)));
        }
    }
    fn hole(&self) -> RECT {
        if self.dragging() {
            return self.rect().unwrap_or_default();
        }
        self.hover.filter(|_| self.c.highlight).unwrap_or_default()
    }
    fn loupe_on(&self) -> bool {
        self.loupe && self.moving.is_none() && (self.ui.hot == 0 || self.tool == Tool::Color)
    }
    fn loupe_box(&self) -> RECT {
        if !self.loupe_on() {
            return RECT::default();
        }
        let k = self.mon.scale;
        let (s, bar, gap) = ((132.0 * k) as i32, (26.0 * k) as i32, (18.0 * k) as i32);
        let m = &self.mon.rect;
        let mut x = self.m.x + gap;
        let mut y = self.m.y - gap - s - bar;
        if x + s > m.right - 8 {
            x = self.m.x - gap - s;
        }
        if y < m.top + 8 {
            y = self.m.y + gap;
        }
        rc(x, y, x + s, y + s + bar)
    }
    fn tools(&self) -> Vec<(Tool, u32, &'static str)> {
        let mut v = vec![
            (Tool::Shot, 0xE722, t("Screenshot")),
            (Tool::Text, 0xE8D2, t("Copy text")),
            (Tool::Color, 0xEF3C, t("Colour")),
            (Tool::Scroll, 0xE74B, t("Scrolling")),
            (Tool::Qr, 0xED14, t("QR code")),
        ];
        if !app::recording() {
            v.insert(1, (Tool::Rec, 0xE714, t("Record")));
        }
        v
    }
    fn pal_box(&self) -> RECT {
        if self.drag.is_some() {
            return RECT::default();
        }
        let k = self.mon.scale;
        let w = if self.palette { self.tools().len() as f32 * 92.0 + 24.0 } else { 440.0 };
        let h = if self.palette { 104.0 } else { 40.0 };
        let (w, h) = ((w * k) as i32, (h * k) as i32);
        let m = &self.mon.rect;
        let x = (m.left + m.right - w) / 2;
        let y = self.mon.work.bottom.min(m.bottom) - h - (24.0 * k) as i32;
        rc(x, y, x + w, y + h)
    }
    fn pill_box(&self) -> RECT {
        let rec = self.tool == Tool::Rec;
        if self.drag.is_some() || !(rec || (self.tool == Tool::Shot && self.palette)) {
            return RECT::default();
        }
        let k = self.mon.scale;
        let (w, h) = ((if rec { 150.0 + 2.0 * 168.0 } else { 150.0 } * k) as i32, (32.0 * k) as i32);
        let m = &self.mon.work;
        let x = (m.left + m.right - w) / 2;
        rc(x, m.top + (14.0 * k) as i32, x + w, m.top + (14.0 * k) as i32 + h)
    }
    fn ghost(&self) -> RECT {
        if !self.c.last_outline || self.dragging() || self.tool == Tool::Color {
            return RECT::default();
        }
        app::last_area().map(|q| rc(q.left - self.vs.left, q.top - self.vs.top, q.right - self.vs.left, q.bottom - self.vs.top)).unwrap_or_default()
    }
    fn badge_box(&self) -> RECT {
        let q = if self.dragging() { self.rect().unwrap_or_default() } else { return RECT::default() };
        let k = self.mon.scale;
        let (w, h) = ((110.0 * k) as i32, (24.0 * k) as i32);
        let m = &self.mon.rect;
        let x = ((q.left + q.right - w) / 2).clamp(m.left + 4, m.right - w - 4);
        let mut y = q.bottom + (10.0 * k) as i32;
        if y + h > m.bottom - 4 {
            y = (q.bottom - h - (10.0 * k) as i32).max(m.top + 4);
        }
        rc(x, y, x + w, y + h)
    }
    fn boxes(&self) -> Vec<RECT> {
        vec![self.hole(), self.badge_box(), self.loupe_box(), self.pal_box(), self.pill_box(), self.ghost()]
    }

    /// Work out what changed since the last frame and repaint only that.
    fn update(&mut self, h: HWND, ui_changed: bool) {
        let now = self.boxes();
        let mut d = RECT::default();
        for (i, b) in now.iter().enumerate() {
            let old = self.last.get(i).copied().unwrap_or_default();
            if *b != old || (ui_changed && (i == 3 || i == 4)) || (i == 2 && rw(b) > 0) {
                d = union(&d, &union(&old, b));
            }
        }
        if rw(&d) <= 0 {
            return;
        }
        let g = (14.0 * self.mon.scale) as i32;
        let d = inter(&rc(d.left - g, d.top - g, d.right + g, d.bottom + g), &rc(0, 0, self.img.w, self.img.h));
        self.paint(&d);
        self.show(h, &d);
    }
    fn show(&mut self, h: HWND, d: &RECT) {
        if let Some(dib) = &mut self.dib {
            let g = self.ui.g.as_ref().unwrap();
            let w = dib.w as usize;
            let out = dib.px();
            g.lock(|px, st| {
                for y in d.top as usize..d.bottom as usize {
                    let (a, b) = (d.left as usize, d.right as usize);
                    out[y * w + a..y * w + b].copy_from_slice(&px[y * st + a..y * st + b]);
                }
            });
            unsafe {
                let (sz, src, dst) = (SIZE { cx: dib.w, cy: dib.h }, POINT::default(), POINT { x: self.vs.left, y: self.vs.top });
                let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                let i = UPDATELAYEREDWINDOWINFO {
                    cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                    pptDst: &dst, psize: &sz, hdcSrc: dib.dc, pptSrc: &src, pblend: &bf, dwFlags: ULW_ALPHA, prcDirty: d,
                    ..Default::default()
                };
                let _ = UpdateLayeredWindowIndirect(h, &i);
            }
        } else {
            unsafe {
                let dc = GetDC(Some(h));
                self.ui.g().blit(dc, d);
                ReleaseDC(Some(h), dc);
            }
        }
    }

    fn paint(&mut self, d: &RECT) {
        self.last = self.boxes();
        self.seen = *d;
        let hole = inter(&self.hole(), d);
        let (img, live, clear) = (&self.img, self.live, self.tool == Tool::Color);
        self.ui.g().lock(|px, st| {
            for y in d.top..d.bottom {
                let o = &mut px[y as usize * st + d.left as usize..y as usize * st + d.right as usize];
                if live {
                    o.fill(0x2E00_0000);
                } else {
                    let s = &img.row(y)[d.left as usize..d.right as usize];
                    if clear {
                        o.copy_from_slice(s);
                    } else {
                        for (o, s) in o.iter_mut().zip(s) {
                            *o = scale_px(*s, 198) | 0xff00_0000;
                        }
                    }
                }
                if y >= hole.top && y < hole.bottom {
                    let (a, b) = ((hole.left - d.left) as usize, (hole.right - d.left) as usize);
                    if live {
                        o[a..b].fill(0x0100_0000);
                    } else {
                        o[a..b].copy_from_slice(&img.row(y)[hole.left as usize..hole.right as usize]);
                    }
                }
            }
        });
        let f = |q: &RECT| r(q.left as f32, q.top as f32, rw(q) as f32, rh(q) as f32);
        let k = self.mon.scale;
        self.ui.start();
        self.ui.g().clip(f(d));
        let g = self.ui.g();
        let gh = self.ghost();
        if rw(&gh) > 0 {
            g.stroke_dash(f(&gh).grow(0.5), 1.0 * k, C(0xFFFFFF, 0.65));
        }
        let hole = self.hole();
        if rw(&hole) > 0 {
            let q = f(&hole);
            if self.dragging() {
                for i in 1..=4 {
                    g.stroke(q.grow(i as f32 * 1.5 * k), 1.5 * k, C(BLUE, 0.16 / i as f32));
                }
                g.stroke(q.grow(0.75 * k), 1.5 * k, C(BLUE, 1.0));
            } else {
                g.fill(q, C(BLUE, 0.12));
                g.stroke(q.grow(-1.0 * k), 2.0 * k, C(BLUE, 1.0));
            }
        }
        let b = self.badge_box();
        if rw(&b) > 0 {
            let s = self.rect().unwrap_or_default();
            g.fill_rr(f(&b), 6.0 * k, C(0x0B0C0E, 0.8));
            g.text(&format!("{} × {}", rw(&s), rh(&s)), f(&b), 12.0 * k, SEMI, INK, Al::C);
        }
        self.draw_loupe();
        self.draw_bars();
        self.ui.g().unclip();
        self.ui.finish();
    }

    fn draw_loupe(&self) {
        let q = self.loupe_box();
        if rw(&q) <= 0 {
            return;
        }
        let (g, k) = (self.ui.g(), self.mon.scale);
        let s = rw(&q);
        let n = (((13.0 / self.zoom).round() as i32) | 1).max(3);
        let hf = n / 2;
        let mut part = Img::new(n, n);
        for y in 0..n {
            for x in 0..n {
                let (px, py) = (self.m.x - hf + x, self.m.y - hf + y);
                part.px[(y * n + x) as usize] = if inside(&self.img.rect(), px, py) { self.img.at(px, py) } else { 0xff101010 };
            }
        }
        let box_ = r(q.left as f32, q.top as f32, s as f32, rh(&q) as f32);
        let view = r(box_.x, box_.y, s as f32, s as f32);
        g.fill_rr(box_.grow(1.5 * k), 10.0 * k, C(0x0B0C0E, 0.95));
        let cell = s as f32 / n as f32;
        if let Some(b) = g.bitmap(&part) {
            g.clip_rr(view, 8.0 * k, || g.image(&b, view, None, 1.0, false));
        }
        if cell >= 6.0 * k {
            for i in 1..n {
                let d = (i as f32 * cell).round();
                g.fill(r(view.x + d, view.y, 1.0, view.h), C(0, 0.13));
                g.fill(r(view.x, view.y + d, view.w, 1.0), C(0, 0.13));
            }
        }
        let c = r(view.x + hf as f32 * cell, view.y + hf as f32 * cell, cell, cell);
        g.stroke(c.grow(1.0), 1.0, C(0, 0.7));
        g.stroke(c, 1.5 * k, C(0xFFFFFF, 1.0));
        let col = self.img.at(self.m.x, self.m.y);
        let bar = r(box_.x, view.bottom(), box_.w, box_.h - view.h);
        g.fill_rr(r(bar.x + 7.0 * k, bar.cy() - 6.0 * k, 12.0 * k, 12.0 * k), 3.0 * k, C(col & 0xffffff, 1.0));
        let s = self.flash.clone().unwrap_or_else(|| color_text(col, self.c.color_fmt.min(2), self.c.bare_hex));
        g.text(&s, r(bar.x + 25.0 * k, bar.y, bar.w - 30.0 * k, bar.h), 11.5 * k, MONO, INK, Al::L);
    }

    fn draw_bars(&mut self) {
        let k = self.mon.scale;
        let p = self.pill_box();
        if rw(&p) > 0 {
            if self.tool == Tool::Rec {
                let c = cfg::get();
                for (i, (on, ic, name)) in [(c.rec_sound, 0xE767, t("Computer sound")), (c.rec_mic, 0xE720, t("Microphone"))].into_iter().enumerate() {
                    let q = r(p.left as f32 + (158.0 + i as f32 * 168.0) * k, p.top as f32, 160.0 * k, rh(&p) as f32);
                    let id = 51 + i as u32;
                    let hot = self.ui.is_hot(id);
                    let g = self.ui.g();
                    let ink = if on { INK } else { C(0xFFFFFF, 0.55) };
                    g.fill_rr(q, q.h / 2.0, C(if hot { 0x34373E } else { 0x1D1F23 }, 0.94));
                    if on {
                        g.fill_rr(q, q.h / 2.0, C(BLUE, 0.4));
                    }
                    g.stroke_rr(q.grow(-0.5), q.h / 2.0, 1.0, C(0xFFFFFF, 0.14));
                    let l = layout(&format!("{name}: {}", if on { t("on") } else { t("off") }), 12.0 * k, SEMI, 0.0);
                    let x = q.cx() - (l.w + 22.0 * k) / 2.0;
                    g.icon(ic, r(x, q.y, 16.0 * k, q.h), 13.0 * k, ink);
                    g.draw_text(&l, (x + 22.0 * k, q.cy() - l.h / 2.0), ink);
                    self.ui.hit(id, q);
                }
            }
            let q = r(p.left as f32, p.top as f32, 150.0 * k, rh(&p) as f32);
            let hot = self.ui.is_hot(50);
            let g = self.ui.g();
            g.fill_rr(q, q.h / 2.0, C(if hot { 0x34373E } else { 0x1D1F23 }, 0.94));
            g.stroke_rr(q.grow(-0.5), q.h / 2.0, 1.0, C(0xFFFFFF, 0.14));
            let l = layout(t("Full screen"), 12.5 * k, SEMI, 0.0);
            let x = q.cx() - (l.w + 24.0 * k) / 2.0;
            g.icon(0xE740, r(x, q.y, 16.0 * k, q.h), 13.0 * k, INK);
            g.draw_text(&l, (x + 24.0 * k, q.cy() - l.h / 2.0), INK);
            self.ui.hit(50, q);
        }
        let p = self.pal_box();
        if rw(&p) <= 0 {
            return;
        }
        let q = r(p.left as f32, p.top as f32, rw(&p) as f32, rh(&p) as f32);
        let g = self.ui.g();
        g.fill_rr(q, 14.0 * k, C(0x1D1F23, 0.95));
        g.stroke_rr(q.grow(-0.5), 14.0 * k, 1.0, C(0xFFFFFF, 0.12));
        self.ui.block(49, q);
        let hint = match (self.tool, self.live) {
            (Tool::Shot, false) => t("Drag an area · Click a window · Enter: whole screen"),
            (Tool::Shot, true) => t("Live screen: drag an area · Click a window"),
            (Tool::Text, _) => t("Drag over the text to copy it"),
            (Tool::Color, _) => t("Click copies the colour · C copies and stays"),
            (Tool::Scroll, _) => t("Drag only the part of the page that moves"),
            (Tool::Qr, _) => t("Drag over a QR code"),
            (Tool::Rec, _) => t("Record: drag an area · Click a window · Enter: whole screen"),
        };
        if self.palette {
            for (i, (tool, icon, name)) in self.tools().into_iter().enumerate() {
                let b = r(q.x + 12.0 * k + i as f32 * 92.0 * k, q.y + 10.0 * k, 88.0 * k, 54.0 * k);
                let id = 60 + i as u32;
                let (on, hot) = (tool == self.tool, self.ui.is_hot(id));
                let g = self.ui.g();
                if on || hot {
                    g.fill_rr(b, 9.0 * k, if on { C(BLUE, 0.32) } else { HOVER });
                }
                g.icon(icon, r(b.x, b.y + 6.0 * k, b.w, 22.0 * k), 17.0 * k, INK);
                g.text(name, r(b.x + 2.0 * k, b.y + 30.0 * k, b.w - 4.0 * k, 18.0 * k), 11.5 * k, REG, if on { INK } else { DIM }, Al::C);
                g.text(&(i + 1).to_string(), r(b.x + 6.0 * k, b.y + 3.0 * k, 12.0 * k, 14.0 * k), 10.0 * k, REG, C(0xFFFFFF, 0.45), Al::L);
                self.ui.hit(id, b);
            }
        }
        let y = if self.palette { q.y + 70.0 * k } else { q.y + 6.0 * k };
        let extra = format!("  ·  Z {}  ·  Esc", t("magnifier"));
        let g = self.ui.g();
        g.text(&format!("{hint}{extra}"), r(q.x + 10.0 * k, y, q.w - 20.0 * k, 26.0 * k), 11.5 * k, REG, DIM, Al::C);
    }

    fn set_tool(&mut self, h: HWND, tool: Tool) {
        if !self.palette || self.tool == tool {
            return;
        }
        self.tool = tool;
        self.scroll = tool == Tool::Scroll;
        self.loupe = self.c.loupe || tool == Tool::Color;
        self.drag = None;
        self.track();
        self.full(h);
    }
    fn sound(&mut self, h: HWND, mic: bool) {
        cfg::set(|c| {
            let v = if mic { &mut c.rec_mic } else { &mut c.rec_sound };
            *v = !*v;
        });
        self.update(h, true);
    }
    fn full(&mut self, h: HWND) {
        let d = rc(0, 0, self.img.w, self.img.h);
        self.paint(&d);
        self.show(h, &d);
    }

    fn to_screen(&self, q: &RECT) -> RECT {
        rc(q.left + self.vs.left, q.top + self.vs.top, q.right + self.vs.left, q.bottom + self.vs.top)
    }
    fn leave(&self, h: HWND) {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
            if !self.prev.is_invalid() {
                let _ = SetForegroundWindow(self.prev);
            }
        }
        close(h);
    }

    fn take_area(&mut self, h: HWND, q: RECT) {
        let at = self.to_screen(&q);
        if self.tool == Tool::Scroll {
            app::remember_area(at);
            self.leave(h);
            return crate::scroll::open(at);
        }
        if self.tool == Tool::Rec {
            app::remember_area(at);
            self.leave(h);
            return crate::recbar::open(0, at);
        }
        let img = if self.live {
            self.leave(h);
            unsafe {
                let _ = DwmFlush();
                let _ = DwmFlush();
            }
            app::hide_own(true);
            let i = cap::screen(&at, self.c.pointer);
            app::hide_own(false);
            i.unwrap_or_else(|| self.img.crop(&q))
        } else {
            let i = self.img.crop(&q);
            self.leave(h);
            i
        };
        self.done(img, at);
    }
    fn take_window(&mut self, h: HWND, w: Target) {
        let at = self.to_screen(&inter(&w.rect, &rc(0, 0, self.img.w, self.img.h)));
        if self.tool == Tool::Scroll {
            self.leave(h);
            return crate::scroll::open(at);
        }
        if self.tool == Tool::Rec {
            self.leave(h);
            return crate::recbar::open(w.hwnd, at);
        }
        let flat = self.img.crop(&inter(&w.rect, &rc(0, 0, self.img.w, self.img.h)));
        self.leave(h);
        let img = cap::window(HWND(w.hwnd as _)).unwrap_or(flat);
        self.done(img, at);
    }
    fn done(&mut self, img: Img, at: RECT) {
        self.img = Img::new(1, 1); // free the big one before post-processing
        if self.tool == Tool::Shot {
            app::remember_area(at);
        }
        app::captured(self.tool, Shot { img: Arc::new(img), scale: self.mon.scale, at });
    }
    fn pick_color(&mut self, h: HWND, stay: bool) {
        let c = self.img.at(self.m.x, self.m.y) & 0xffffff;
        let s = color_text(c, self.c.color_fmt, self.c.bare_hex);
        let ok = crate::out::copy_text(h, &s);
        if !ok {
            beep();
        }
        if stay {
            self.flash = Some(if ok { format!("✓ {s}") } else { t("The clipboard is busy, try again").into() });
            timer(h, T_FLASH, 1400);
            self.update(h, true);
        } else {
            self.leave(h);
            let s = if ok { format!("{s}  {}", t("copied")) } else { format!("{s}  {}", t("The clipboard is busy, try again")) };
            crate::preview::toast(&s, Some(c));
        }
    }
    fn whole(&mut self, h: HWND) {
        let q = self.mon.rect;
        let keep = app::last_area();
        self.take_area(h, q);
        app::set_last_area(keep);
    }
}

impl Win for Sel {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match m {
            WM_APP => {
                if self.live {
                    let d = rc(0, 0, self.img.w, self.img.h);
                    self.show(h, &d);
                }
            }
            WM_PAINT => {
                if self.live {
                    return None;
                }
                self.ui.present(h);
            }
            WM_ERASEBKGND => return Some(1),
            WM_SETCURSOR => {
                set_cursor(if self.ui.hot >= 49 && self.tool != Tool::Color { IDC_ARROW } else { IDC_CROSS });
                return Some(1);
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_xy(l);
                let p = POINT { x, y };
                if p == self.m {
                    return Some(0);
                }
                let ch = if self.drag.is_none() { self.ui.input(h, m, w, l) } else { false };
                if let (Some(o), Some((a, b))) = (self.moving, &mut self.drag) {
                    let (dx, dy) = (x - o.x, y - o.y);
                    let q = rc(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y));
                    let (r_, m) = (rc(0, 0, self.img.w, self.img.h), q);
                    let dx = dx.clamp((r_.left - m.left).min(0), (r_.right - 1 - m.right).max(0));
                    let dy = dy.clamp((r_.top - m.top).min(0), (r_.bottom - 1 - m.bottom).max(0));
                    a.x += dx;
                    b.x += dx;
                    a.y += dy;
                    b.y += dy;
                    self.moving = Some(p);
                } else if let Some((_, b)) = &mut self.drag {
                    *b = p;
                }
                self.m = p;
                self.track();
                self.update(h, ch);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                self.ui.input(h, WM_LBUTTONDOWN, w, l);
                if self.ui.hot == 0 {
                    let (x, y) = lparam_xy(l);
                    self.m = POINT { x, y };
                    if self.tool != Tool::Color {
                        self.drag = Some((self.m, self.m));
                    }
                    unsafe { SetCapture(h) };
                }
                self.update(h, true);
            }
            WM_LBUTTONUP => {
                unsafe {
                    let _ = ReleaseCapture();
                }
                let was = self.ui.active;
                self.ui.input(h, m, w, l);
                self.ui.reset();
                if was != 0 {
                    if was == self.ui.hot {
                        match was {
                            50 => self.whole(h),
                            51 | 52 => self.sound(h, was == 52),
                            60..=65 => {
                                if let Some(t) = self.tools().get(was as usize - 60) {
                                    self.set_tool(h, t.0);
                                }
                            }
                            _ => {}
                        }
                    }
                    return Some(0);
                }
                if self.tool == Tool::Color {
                    self.pick_color(h, false);
                    return Some(0);
                }
                let (drag, q) = (self.dragging(), self.rect());
                let had = self.drag.take().is_some();
                self.moving = None;
                if drag {
                    match q.filter(|q| rw(q) >= 2 && rh(q) >= 2) {
                        Some(q) => self.take_area(h, q),
                        None => self.update(h, true),
                    }
                } else if had {
                    self.track();
                    match self.wins.iter().find(|w| inside(&w.rect, self.m.x, self.m.y)).copied() {
                        Some(w) => self.take_window(h, w),
                        None => self.update(h, true),
                    }
                }
            }
            WM_RBUTTONUP => {
                if self.drag.take().is_some() {
                    self.track();
                    self.update(h, true);
                } else {
                    self.leave(h);
                }
            }
            WM_MOUSEWHEEL if self.loupe => {
                let d = (w.0 >> 16) as i16 as f32 / 120.0;
                self.zoom = (self.zoom * 1.25f32.powf(d)).clamp(0.5, 4.33);
                cfg::poke(|c| c.loupe_zoom = self.zoom);
                self.update(h, false);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = VIRTUAL_KEY(w.0 as u16);
                let again = l.0 & (1 << 30) != 0;
                match vk {
                    VK_ESCAPE => self.leave(h),
                    VK_RETURN if !again => {
                        if self.tool == Tool::Color {
                            self.pick_color(h, false)
                        } else {
                            self.whole(h)
                        }
                    }
                    VK_SPACE => {
                        if self.drag.is_some() && self.moving.is_none() {
                            self.moving = Some(self.m);
                            self.update(h, false);
                        }
                    }
                    VK_SHIFT | VK_MENU => {
                        self.update(h, false);
                        return Some(0);
                    }
                    VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => {
                        let n = if shift() { 10 } else { 1 };
                        let p = cursor();
                        let (dx, dy) = match vk {
                            VK_LEFT => (-n, 0),
                            VK_RIGHT => (n, 0),
                            VK_UP => (0, -n),
                            _ => (0, n),
                        };
                        unsafe {
                            let _ = SetCursorPos(p.x + dx, p.y + dy);
                        }
                    }
                    VIRTUAL_KEY(k @ 0x31..=0x36) if !again => {
                        if let Some(t) = self.tools().get((k - 0x31) as usize) {
                            self.set_tool(h, t.0);
                        }
                    }
                    VIRTUAL_KEY(k @ (0x41 | 0x4D)) if !again && self.tool == Tool::Rec => self.sound(h, k == 0x4D),
                    VIRTUAL_KEY(0x53) if !again && self.palette => {
                        let tool = if self.tool == Tool::Scroll { Tool::Shot } else { Tool::Scroll };
                        self.set_tool(h, tool);
                    }
                    VIRTUAL_KEY(0x5A) if !again && self.tool != Tool::Color => {
                        self.loupe = !self.loupe;
                        self.update(h, false);
                    }
                    VIRTUAL_KEY(0x43) if !again && self.loupe => self.pick_color(h, true),
                    VIRTUAL_KEY(0x52) if !again => {
                        if let Some(a) = app::last_area() {
                            let q = rc(a.left - self.vs.left, a.top - self.vs.top, a.right - self.vs.left, a.bottom - self.vs.top);
                            let q = inter(&q, &rc(0, 0, self.img.w, self.img.h));
                            if rw(&q) > 1 && self.tool != Tool::Color {
                                self.mon = mon_of_rect(&a);
                                self.take_area(h, q);
                            }
                        }
                    }
                    _ => {}
                }
                return Some(0);
            }
            WM_KEYUP | WM_SYSKEYUP => {
                if w.0 as u16 == VK_SPACE.0 {
                    self.moving = None;
                }
                self.update(h, false);
                return Some(0);
            }
            WM_TIMER if w.0 == T_FLASH => {
                kill_timer(h, T_FLASH);
                self.flash = None;
                self.update(h, true);
            }
            WM_ACTIVATE if w.0 & 0xffff == 0 => {
                // Something else took the keyboard; do not leave a dead overlay behind.
                unsafe {
                    let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            WM_CLOSE => close(h),
            WM_DISPLAYCHANGE => self.leave(h),
            WM_DESTROY => app::selector_closed(),
            _ => return None,
        }
        Some(0)
    }
}
