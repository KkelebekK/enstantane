//! Captures that float above everything.
use crate::app;
use crate::gfx::*;
use crate::img::Img;
use crate::lang::t;
use crate::out;
use crate::sys::*;
use crate::ui::menu;
use std::sync::Arc;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

struct Pin {
    img: Arc<Img>,
    scale: f32,
    view: Option<Gfx>,
    alpha: u8,
}

/// Opens exactly over the captured spot, so a pin looks like the screen simply stayed there.
pub fn open(img: Arc<Img>, scale: f32, at: RECT) {
    let m = mon_of_rect(&at);
    let lim = 0.8 * rw(&m.work).min(rh(&m.work)) as f32;
    let k = (lim / img.w.max(img.h) as f32).min(1.0);
    let (w, h) = (((img.w as f32 * k) as i32).max(48), ((img.h as f32 * k) as i32).max(32));
    let n = app::pins().len() as i32 % 5;
    let same = k >= 1.0 && rw(&at) == img.w && rh(&at) == img.h;
    let (x, y) = if same {
        (at.left, at.top)
    } else {
        ((m.work.left + m.work.right - w) / 2 + n * 26, (m.work.top + m.work.bottom - h) / 2 + n * 26)
    };
    let h = create(
        Spec {
            title: "Enstantane pin",
            style: WS_POPUP | WS_THICKFRAME,
            ex: WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            rect: rc(x, y, x + w, y + h),
            owner: None,
        },
        Box::new(Pin { img, scale, view: None, alpha: 255 }),
    );
    dress(h, false);
    unsafe {
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
    }
    app::pin_opened(h);
}

pub fn set_through(h: HWND, on: bool) {
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let bit = WS_EX_TRANSPARENT.0 as isize;
        SetWindowLongPtrW(h, GWL_EXSTYLE, if on { ex | bit } else { ex & !bit });
    }
}

impl Win for Pin {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match m {
            WM_NCCALCSIZE => {} // no visible frame, but keep native resizing
            WM_NCACTIVATE => return Some(1),
            WM_ERASEBKGND => return Some(1),
            WM_NCHITTEST => {
                let (x, y) = lparam_xy(l);
                let q = win_rect(h);
                let e = (7.0 * win_scale(h)) as i32;
                let (l, r, t, b) = (x < q.left + e, x >= q.right - e, y < q.top + e, y >= q.bottom - e);
                return Some(match (l, r, t, b) {
                    (true, _, true, _) => HTTOPLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, true, _, true) => HTBOTTOMRIGHT,
                    (true, ..) => HTLEFT,
                    (_, true, ..) => HTRIGHT,
                    (_, _, true, _) => HTTOP,
                    (_, _, _, true) => HTBOTTOM,
                    _ => HTCAPTION,
                } as isize);
            }
            WM_SIZING => {
                // Fixed aspect ratio.
                let q = unsafe { &mut *(l.0 as *mut RECT) };
                let a = self.img.w as f32 / self.img.h as f32;
                let e = w.0 as u32;
                if e == WMSZ_TOP || e == WMSZ_BOTTOM {
                    q.right = q.left + (rh(q) as f32 * a) as i32;
                } else {
                    let nh = (rw(q) as f32 / a) as i32;
                    if e == WMSZ_TOPLEFT || e == WMSZ_TOPRIGHT { q.top = q.bottom - nh } else { q.bottom = q.top + nh }
                }
                return Some(1);
            }
            WM_GETMINMAXINFO => {
                let i = unsafe { &mut *(l.0 as *mut MINMAXINFO) };
                i.ptMinTrackSize = POINT { x: 48, y: 24 };
                i.ptMaxTrackSize = POINT { x: 16000, y: 16000 };
            }
            WM_SIZE => {
                self.view = None;
                redraw(h);
            }
            WM_PAINT => {
                let c = client(h);
                if self.view.as_ref().is_none_or(|v| v.w != rw(&c) || v.h != rh(&c)) && rw(&c) > 0 && rh(&c) > 0 {
                    let i = self.img.resize(rw(&c), rh(&c));
                    let g = Gfx::new(i.w, i.h);
                    let q = r(0.0, 0.0, i.w as f32, i.h as f32);
                    g.begin();
                    if !i.opaque() {
                        g.checker(q, 8.0);
                    }
                    if let Some(b) = g.bitmap(&i) {
                        g.image(&b, q, None, 1.0, false);
                    }
                    g.stroke(q.grow(-0.5), 1.0, C(0x808080, 0.55));
                    g.end();
                    self.view = Some(g);
                }
                unsafe {
                    let mut ps = PAINTSTRUCT::default();
                    let dc = BeginPaint(h, &mut ps);
                    if let Some(v) = &self.view {
                        v.blit(dc, &ps.rcPaint);
                    }
                    let _ = EndPaint(h, &ps);
                }
            }
            WM_NCLBUTTONDBLCLK => close(h),
            WM_MOUSEWHEEL => {
                // Wheel: size. Ctrl+wheel: opacity.
                let d = (w.0 >> 16) as i16 as f32 / 120.0;
                if ctrl() {
                    self.alpha = (self.alpha as f32 + d * 20.0).clamp(50.0, 255.0) as u8;
                    unsafe {
                        let _ = SetLayeredWindowAttributes(h, COLORREF(0), self.alpha, LWA_ALPHA);
                    }
                } else {
                    let q = win_rect(h);
                    let k = 1.08f32.powf(d);
                    let nw = (rw(&q) as f32 * k).clamp(60.0, 6000.0);
                    let nh = nw * self.img.h as f32 / self.img.w as f32;
                    let (cx, cy) = ((q.left + q.right) / 2, (q.top + q.bottom) / 2);
                    unsafe {
                        let _ = SetWindowPos(h, None, cx - (nw / 2.0) as i32, cy - (nh / 2.0) as i32, nw as i32, nh as i32, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                    self.view = None;
                    redraw(h);
                }
            }
            WM_KEYDOWN => {
                let n = if shift() { 12 } else { 1 };
                let mv = |dx: i32, dy: i32| unsafe {
                    let q = win_rect(h);
                    let _ = SetWindowPos(h, None, q.left + dx, q.top + dy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                };
                match VIRTUAL_KEY(w.0 as u16) {
                    VK_ESCAPE => close(h),
                    VK_LEFT => mv(-n, 0),
                    VK_RIGHT => mv(n, 0),
                    VK_UP => mv(0, -n),
                    VK_DOWN => mv(0, n),
                    VIRTUAL_KEY(0x43) if ctrl() => self.copy(h),
                    VIRTUAL_KEY(0x57) if ctrl() => close(h),
                    VIRTUAL_KEY(0x53) if ctrl() => self.save(h),
                    _ => {}
                }
            }
            WM_NCRBUTTONUP => {
                let a = |v: u8| self.alpha.abs_diff(v) < 6;
                let items = [
                    (t("Copy"), false, true),
                    (t("Save as…"), false, true),
                    (t("Edit"), false, true),
                    ("-", false, true),
                    ("100%", a(255), true),
                    ("85%", a(217), true),
                    ("70%", a(178), true),
                    ("50%", a(128), true),
                    ("-", false, true),
                    (t("Ignore clicks (undo from the tray)"), false, true),
                    (t("Close"), false, true),
                    (t("Close all pins"), false, true),
                ];
                match menu(h, &items, None) {
                    Some(0) => self.copy(h),
                    Some(1) => self.save(h),
                    Some(2) => crate::edit::open(app::Shot { img: self.img.clone(), scale: self.scale, at: win_rect(h) }),
                    Some(i @ 4..=7) => {
                        self.alpha = [255, 217, 178, 128][i - 4];
                        unsafe {
                            let _ = SetLayeredWindowAttributes(h, COLORREF(0), self.alpha, LWA_ALPHA);
                        }
                    }
                    Some(9) => set_through(h, true),
                    Some(10) => close(h),
                    Some(11) => app::pins().into_iter().for_each(|p| unsafe {
                        let _ = PostMessageW(Some(p), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }),
                    _ => {}
                }
            }
            WM_DESTROY => app::pin_closed(h),
            _ => return None,
        }
        Some(0)
    }
}
impl Pin {
    fn copy(&self, h: HWND) {
        if out::copy_image(h, &self.img, self.scale) {
            crate::preview::toast(t("Screenshot copied"), None);
        }
    }
    fn save(&self, h: HWND) {
        if let Some(p) = out::save_dialog(h) {
            if out::save_to(&self.img, self.scale, &p).is_err() {
                beep();
            }
        }
    }
}
