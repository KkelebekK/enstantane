//! Immediate-mode widgets. A frame both draws and reports what happened;
//! hit areas from the last frame decide whether a mouse move needs a new one,
//! so an idle window costs nothing.
use crate::gfx::*;
use crate::sys::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::*;

pub type Id = u32;

#[derive(Default)]
pub struct Ui {
    pub g: Option<Gfx>,
    pub k: f32,
    pub mx: f32,
    pub my: f32,
    pub hot: Id,
    pub active: Id,
    clicked: Id,
    hits: Vec<(Id, R)>,
    tips: Vec<(Id, String)>,
    pub tip_on: bool,
    pub focus: Id,
    pub edit: String,
    pub caret: usize,
    pub typed: Vec<char>,
    pub keys: Vec<u16>,
}

impl Ui {
    pub fn new(k: f32) -> Ui {
        Ui { k, ..Default::default() }
    }
    pub fn surface(&mut self, w: i32, h: i32) {
        if self.g.as_ref().is_none_or(|g| g.w != w || g.h != h) {
            self.g = None;
            self.g = Some(Gfx::new(w, h));
        }
    }
    pub fn g(&self) -> &Gfx {
        self.g.as_ref().unwrap()
    }
    fn at(&self, x: f32, y: f32) -> Id {
        self.hits.iter().rev().find(|(_, q)| q.has(x, y)).map_or(0, |h| h.0)
    }

    /// Feed input. Returns true when the window should repaint.
    pub fn input(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> bool {
        match m {
            WM_MOUSEMOVE => {
                let (x, y) = lparam_xy(l);
                (self.mx, self.my) = (x as f32, y as f32);
                let hot = self.at(self.mx, self.my);
                let ch = hot != self.hot || self.active != 0;
                if hot != self.hot {
                    self.hot = hot;
                    self.tip_on = false;
                    if self.tips.iter().any(|t| t.0 == hot) {
                        timer(h, TIP_TIMER, 450);
                    } else {
                        kill_timer(h, TIP_TIMER);
                    }
                }
                unsafe {
                    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut t);
                }
                ch
            }
            WM_MOUSELEAVE => {
                (self.mx, self.my) = (-1e4, -1e4);
                kill_timer(h, TIP_TIMER);
                self.tip_on = false;
                std::mem::take(&mut self.hot) != 0
            }
            WM_TIMER if w.0 == TIP_TIMER => {
                kill_timer(h, TIP_TIMER);
                self.tip_on = self.active == 0;
                true
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (x, y) = lparam_xy(l);
                (self.mx, self.my) = (x as f32, y as f32);
                self.hot = self.at(self.mx, self.my);
                self.active = self.hot;
                self.tip_on = false;
                if self.active != 0 {
                    unsafe { SetCapture(h) };
                }
                true
            }
            WM_LBUTTONUP => {
                if self.active != 0 {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if self.at(self.mx, self.my) == self.active {
                        self.clicked = self.active;
                    }
                    self.active = 0;
                    return true;
                }
                false
            }
            WM_CHAR if self.focus != 0 => {
                if let Some(c) = char::from_u32(w.0 as u32).filter(|c| !c.is_control()) {
                    self.typed.push(c);
                }
                true
            }
            WM_KEYDOWN if self.focus != 0 => {
                self.keys.push(w.0 as u16);
                true
            }
            _ => false,
        }
    }

    pub fn start(&mut self) {
        self.hits.clear();
        self.tips.clear();
        self.g().begin();
    }
    /// Finish the frame: tooltip last, then forget one-shot events.
    pub fn finish(&mut self) {
        if self.tip_on {
            if let Some(t) = self.tips.iter().find(|t| t.0 == self.hot) {
                let k = self.k;
                let l = layout(&t.1, 12.0 * k, REG, 0.0);
                let g = self.g();
                let (w, h) = (l.w + 16.0 * k, l.h + 8.0 * k);
                let x = (self.mx + 12.0 * k).min(g.w as f32 - w - 4.0).max(4.0);
                let mut y = self.my + 20.0 * k;
                if y + h > g.h as f32 {
                    y = self.my - h - 8.0 * k;
                }
                g.fill_rr(r(x, y, w, h), 6.0 * k, C(0x0E0F12, 0.96));
                g.stroke_rr(r(x, y, w, h).grow(-0.5), 6.0 * k, 1.0, EDGE);
                g.draw_text(&l, (x + 8.0 * k, y + 4.0 * k), INK);
            }
        }
        self.g().end();
        self.clicked = 0;
        self.typed.clear();
        self.keys.clear();
        let hot = self.at(self.mx, self.my);
        self.hot = hot;
    }
    pub fn present(&self, h: HWND) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            self.g().blit(dc, &ps.rcPaint);
            let _ = EndPaint(h, &ps);
        }
    }
    /// Drop frame leftovers after a click opened something modal.
    pub fn reset(&mut self) {
        self.active = 0;
        self.clicked = 0;
    }

    /// Will the next frame act on a click or a key?
    pub fn fired(&self) -> bool {
        self.clicked != 0 || !self.keys.is_empty() || !self.typed.is_empty()
    }

    // ---- widgets ----

    pub fn hit(&mut self, id: Id, q: R) -> bool {
        self.hits.push((id, q));
        self.clicked == id
    }
    pub fn tip(&mut self, id: Id, s: impl Into<String>) {
        self.tips.push((id, s.into()));
    }
    /// Swallow clicks for everything drawn before this area.
    pub fn block(&mut self, id: Id, q: R) {
        self.hits.push((id, q));
    }
    pub fn is_hot(&self, id: Id) -> bool {
        self.hot == id && (self.active == 0 || self.active == id)
    }
    fn back(&self, id: Id, q: R, rad: f32, on: bool, enabled: bool) {
        let g = self.g();
        if on {
            g.fill_rr(q, rad, C(ACCENT, 0.28));
        }
        if enabled && self.is_hot(id) {
            g.fill_rr(q, rad, if self.active == id { C(0xFFFFFF, 0.14) } else { HOVER });
        }
    }
    pub fn icon_btn(&mut self, id: Id, q: R, icon: u32, tip: &str, on: bool, enabled: bool) -> bool {
        self.back(id, q, 7.0 * self.k, on, enabled);
        let c = if !enabled { C(0xFFFFFF, 0.25) } else if on { C(0xA9C4FF, 1.0) } else { INK };
        self.g().icon(icon, q, 15.0 * self.k, c);
        self.tip(id, tip);
        self.hit(id, q) && enabled
    }
    pub fn btn(&mut self, id: Id, q: R, s: &str, on: bool, enabled: bool) -> bool {
        let k = self.k;
        self.g().fill_rr(q, 7.0 * k, C(0xFFFFFF, 0.06));
        self.back(id, q, 7.0 * k, on, enabled);
        self.g().text(s, q.grow(-4.0 * k), 12.5 * k, REG, if enabled { INK } else { C(0xFFFFFF, 0.3) }, Al::C);
        self.hit(id, q) && enabled
    }
    pub fn primary(&mut self, id: Id, q: R, s: &str) -> bool {
        let k = self.k;
        self.g().fill_rr(q, 7.0 * k, C(if self.is_hot(id) { 0x7AA2FF } else { ACCENT }, 1.0));
        self.g().text(s, q, 12.5 * k, SEMI, C(0xFFFFFF, 1.0), Al::C);
        self.hit(id, q)
    }
    pub fn toggle(&mut self, id: Id, q: R, on: bool) -> bool {
        let k = self.k;
        let t = r(q.right() - 36.0 * k, q.cy() - 10.0 * k, 36.0 * k, 20.0 * k);
        let g = self.g();
        g.fill_rr(t, t.h / 2.0, if on { C(ACCENT, 1.0) } else { C(0xFFFFFF, if self.is_hot(id) { 0.24 } else { 0.16 }) });
        g.circle((if on { t.right() - 10.0 * k } else { t.x + 10.0 * k }, t.cy()), 7.0 * k, C(0xFFFFFF, 1.0));
        self.hit(id, q)
    }
    /// Returns the new value while dragging.
    pub fn slider(&mut self, id: Id, q: R, v: f32, enabled: bool) -> Option<f32> {
        let k = self.k;
        let (x0, x1) = (q.x + 7.0 * k, q.right() - 7.0 * k);
        let mut v = v.clamp(0.0, 1.0);
        let mut out = None;
        if enabled && self.active == id {
            v = ((self.mx - x0) / (x1 - x0)).clamp(0.0, 1.0);
            out = Some(v);
        }
        let a = if enabled { 1.0 } else { 0.35 };
        let g = self.g();
        g.fill_rr(r(x0, q.cy() - 2.0 * k, x1 - x0, 4.0 * k), 2.0 * k, C(0xFFFFFF, 0.16 * a));
        g.fill_rr(r(x0, q.cy() - 2.0 * k, (x1 - x0) * v, 4.0 * k), 2.0 * k, C(ACCENT, a));
        g.circle((x0 + (x1 - x0) * v, q.cy()), 7.0 * k, C(if enabled { 0xFFFFFF } else { 0x777777 }, 1.0));
        self.hit(id, q);
        out
    }
    pub fn dot(&mut self, id: Id, c: P, rad: f32, col: u32, on: bool) -> bool {
        let k = self.k;
        let g = self.g();
        g.circle(c, rad, C(col, 1.0));
        g.ellipse(r(c.0 - rad, c.1 - rad, 2.0 * rad, 2.0 * rad), 1.0, C(0xFFFFFF, 0.25));
        if on {
            let q = rad + 2.5 * k;
            g.ellipse(r(c.0 - q, c.1 - q, 2.0 * q, 2.0 * q), 1.8 * k, C(0xFFFFFF, 0.95));
        } else if self.is_hot(id) {
            let q = rad + 2.0 * k;
            g.ellipse(r(c.0 - q, c.1 - q, 2.0 * q, 2.0 * q), 1.2 * k, C(0xFFFFFF, 0.4));
        }
        let q = rad + 3.0 * k;
        self.hit(id, r(c.0 - q, c.1 - q, 2.0 * q, 2.0 * q))
    }
    /// Single-line text box. Returns the text after an edit.
    pub fn field(&mut self, id: Id, q: R, val: &str, hint: &str, max: usize) -> Option<String> {
        let k = self.k;
        let clicked = self.hit(id, q);
        if clicked && self.focus != id {
            self.focus = id;
            self.edit = val.to_string();
            self.caret = self.edit.encode_utf16().count();
        }
        let on = self.focus == id;
        let mut out = None;
        if on {
            if edit_text(&mut self.edit, &mut self.caret, &self.typed, &self.keys, max) {
                out = Some(self.edit.clone());
            }
            if self.keys.iter().any(|&c| c == VK_RETURN.0 || c == VK_ESCAPE.0) {
                self.focus = 0;
            }
        }
        let s = if on { self.edit.clone() } else { val.to_string() };
        let g = self.g();
        g.fill_rr(q, 6.0 * k, C(0x000000, 0.28));
        g.stroke_rr(q.grow(-0.5), 6.0 * k, 1.0, if on { C(ACCENT, 1.0) } else { EDGE });
        let t = layout(if s.is_empty() { hint } else { &s }, 12.5 * k, REG, 0.0);
        let room = q.w - 16.0 * k;
        let cx = if on { caret_x(&layout(&s, 12.5 * k, REG, 0.0), self.caret) } else { 0.0 };
        let off = (cx - room).max(0.0);
        g.clip(r(q.x + 7.0 * k, q.y, room + 3.0 * k, q.h));
        g.draw_text(&t, (q.x + 8.0 * k - off, q.y + (q.h - t.h) / 2.0), if s.is_empty() { C(0xFFFFFF, 0.35) } else { INK });
        if on {
            g.fill(r(q.x + 8.0 * k - off + cx, q.y + 6.0 * k, 1.5 * k, q.h - 12.0 * k), INK);
        }
        g.unclip();
        out
    }
}

pub const TIP_TIMER: usize = 9001;

/// Shared caret editing for text boxes and captions. `caret` counts UTF-16 units.
pub fn edit_text(s: &mut String, caret: &mut usize, typed: &[char], keys: &[u16], max: usize) -> bool {
    let mut u: Vec<u16> = s.encode_utf16().collect();
    let mut ch = false;
    *caret = (*caret).min(u.len());
    let low = |c: u16| (0xDC00..0xE000).contains(&c);
    for &key in keys {
        match VIRTUAL_KEY(key) {
            VK_LEFT if *caret > 0 => {
                *caret -= 1;
                if low(u[*caret]) && *caret > 0 {
                    *caret -= 1;
                }
            }
            VK_RIGHT if *caret < u.len() => {
                *caret += 1;
                if *caret < u.len() && low(u[*caret]) {
                    *caret += 1;
                }
            }
            VK_HOME => *caret = 0,
            VK_END => *caret = u.len(),
            VK_BACK if *caret > 0 => {
                loop {
                    *caret -= 1;
                    if !low(u.remove(*caret)) || *caret == 0 {
                        break;
                    }
                }
                ch = true;
            }
            VK_DELETE if *caret < u.len() => {
                u.remove(*caret);
                if *caret < u.len() && low(u[*caret]) {
                    u.remove(*caret);
                }
                ch = true;
            }
            VIRTUAL_KEY(0x56) if ctrl() => {
                if let Some(t) = crate::out::clipboard_text() {
                    for c in t.chars().filter(|c| !c.is_control()) {
                        let mut b = [0; 2];
                        for w in c.encode_utf16(&mut b) {
                            u.insert(*caret, *w);
                            *caret += 1;
                        }
                    }
                    ch = true;
                }
            }
            _ => {}
        }
    }
    for c in typed {
        let mut b = [0; 2];
        for w in c.encode_utf16(&mut b) {
            u.insert(*caret, *w);
            *caret += 1;
        }
        ch = true;
    }
    if ch {
        u.truncate(max);
        *caret = (*caret).min(u.len());
        *s = String::from_utf16_lossy(&u);
    }
    ch
}

/// Native popup menu; returns the picked index. (label, checked, enabled); "-" is a separator.
pub fn menu(h: HWND, items: &[(&str, bool, bool)], at: Option<POINT>) -> Option<usize> {
    unsafe {
        let m = CreatePopupMenu().ok()?;
        for (i, (s, on, en)) in items.iter().enumerate() {
            let mut f = MF_STRING;
            if *s == "-" {
                f = MF_SEPARATOR;
            }
            if *on {
                f |= MF_CHECKED;
            }
            if !*en {
                f |= MF_GRAYED;
            }
            let _ = AppendMenuW(m, f, i + 1, &windows::core::HSTRING::from(*s));
        }
        let p = at.unwrap_or_else(cursor);
        let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, None, h, None).0;
        let _ = DestroyMenu(m);
        (id > 0).then(|| id as usize - 1)
    }
}
