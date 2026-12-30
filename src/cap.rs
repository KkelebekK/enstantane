//! Getting pixels: the desktop, one window, the pointer.
use crate::gfx::bmi;
use crate::img::Img;
use crate::sys::*;
use std::ffi::c_void;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::*;

/// A top-down 32-bit DIB selected into its own DC.
pub struct Dib {
    pub dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    pub bits: *mut u32,
    pub w: i32,
    pub h: i32,
}
impl Dib {
    pub fn new(w: i32, h: i32) -> Option<Dib> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut p: *mut c_void = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &bmi(w, h), DIB_RGB_COLORS, &mut p, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, HGDIOBJ(bmp.0));
            Some(Dib { dc, bmp, old, bits: p as *mut u32, w, h })
        }
    }
    pub fn px(&mut self) -> &mut [u32] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize)
        }
    }
    fn opaque_img(mut self) -> Img {
        let px = self.px().iter().map(|p| p | 0xff00_0000).collect();
        Img { w: self.w, h: self.h, px }
    }
}
impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Copy a rectangle of the virtual desktop into an existing DIB (no allocation: used while scrolling).
pub fn grab_into(d: &mut Dib, x: i32, y: i32) -> bool {
    #[cfg(feature = "fake-screen")]
    return fake(d, x, y);
    #[cfg(not(feature = "fake-screen"))]
    unsafe {
        let s = GetDC(None);
        let ok = BitBlt(d.dc, 0, 0, d.w, d.h, Some(s), x, y, SRCCOPY | CAPTUREBLT).is_ok();
        ReleaseDC(None, s);
        ok
    }
}

/// Test builds read the "screen" from fake.png, so the flow can be driven on a locked desktop.
/// Scrolling is faked through fake.txt (vertical offset in pixels).
#[cfg(feature = "fake-screen")]
fn fake(d: &mut Dib, x: i32, y: i32) -> bool {
    thread_local!(static F: Option<Img> = Img::load(std::path::Path::new("fake.png"), 0).ok().map(|x| x.0));
    let off: i32 = std::fs::read_to_string("fake.txt").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let w = d.w;
    F.with(|f| {
        let Some(f) = f else {
            // No picture: a cheap pattern, so memory measurements stay honest.
            d.px().iter_mut().enumerate().for_each(|(i, p)| *p = 0xff40_4040 + (i as u32 / 97 % 64) * 0x01_02_01);
            return true;
        };
        for (i, p) in d.px().iter_mut().enumerate() {
            let (px, py) = (i as i32 % w + x + 1920, i as i32 / w + y + off);
            *p = if px >= 0 && py >= 0 && px < f.w && py < f.h { f.at(px, py) } else { 0xff20_2020 };
        }
        true
    })
}

pub fn screen(q: &RECT, pointer: bool) -> Option<Img> {
    let mut d = Dib::new(rw(q), rh(q))?;
    if !grab_into(&mut d, q.left, q.top) {
        return None;
    }
    if pointer {
        unsafe {
            let mut ci = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
            if GetCursorInfo(&mut ci).is_ok() && ci.flags == CURSOR_SHOWING {
                let mut ii = ICONINFO::default();
                if GetIconInfo(HICON(ci.hCursor.0), &mut ii).is_ok() {
                    let (x, y) = (ci.ptScreenPos.x - ii.xHotspot as i32 - q.left, ci.ptScreenPos.y - ii.yHotspot as i32 - q.top);
                    let _ = DrawIconEx(d.dc, x, y, HICON(ci.hCursor.0), 0, 0, 0, None, DI_NORMAL);
                    let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
                    let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
                }
            }
        }
    }
    Some(d.opaque_img())
}

#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub hwnd: isize,
    pub rect: RECT,
}

pub fn frame(h: HWND) -> RECT {
    let mut q = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut q as *mut _ as _, size_of::<RECT>() as u32).is_err() {
            q = win_rect(h);
        }
    }
    q
}

/// Pickable top-level windows, front to back.
pub fn targets(own: bool) -> Vec<Target> {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> windows::core::BOOL {
        unsafe {
            let (out, own) = &mut *(l.0 as *mut (Vec<Target>, bool));
            if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
                return true.into();
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
            if cloaked != 0 || ex & WS_EX_TRANSPARENT.0 != 0 {
                return true.into();
            }
            if ex & WS_EX_LAYERED.0 != 0 {
                let (mut a, mut f) = (255u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
                if GetLayeredWindowAttributes(h, None, Some(&mut a), Some(&mut f)).is_ok() && f.contains(LWA_ALPHA) && a < 8 {
                    return true.into();
                }
            }
            let mut c = [0u16; 64];
            GetClassNameW(h, &mut c);
            let class = from_wide(&c);
            if ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "#32768"].contains(&class.as_str()) {
                return true.into();
            }
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == GetCurrentProcessId() && !*own {
                return true.into(); // not in the picture either
            }
            // Untitled helper frames (screen borders, overlays) are not something people want to shoot.
            if GetWindowTextLengthW(h) == 0 && (ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0) && pid != GetCurrentProcessId() {
                return true.into();
            }
            let q = frame(h);
            if rw(&q) >= 40 && rh(&q) >= 40 {
                out.push(Target { hwnd: h.0 as isize, rect: q });
            }
            true.into()
        }
    }
    let mut v: (Vec<Target>, bool) = (vec![], own);
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v.0
}

/// The window's own pixels, even when covered. Falls back to `None` when it refuses to paint.
pub fn window(h: HWND) -> Option<Img> {
    unsafe {
        if IsHungAppWindow(h).as_bool() {
            return None; // PrintWindow would wait for it
        }
        let (full, vis) = (win_rect(h), frame(h));
        let mon = mon_of_rect(&vis);
        // DWM stretches DPI-unaware windows; their own bitmap is smaller than what is on screen.
        if (win_scale(h) - mon.scale).abs() > 0.01 || rw(&full) <= 0 {
            return None;
        }
        let d = Dib::new(rw(&full), rh(&full))?;
        if !PrintWindow(h, d.dc, PRINT_WINDOW_FLAGS(2)).as_bool() {
            return None;
        }
        let i = d.opaque_img();
        let q = rc(vis.left - full.left, vis.top - full.top, vis.right - full.left, vis.bottom - full.top);
        // Maximised windows hang over the monitor edge.
        let zoomed = IsZoomed(h).as_bool();
        let q = if zoomed {
            let m = inter(&vis, &mon.rect);
            inter(&q, &rc(m.left - full.left, m.top - full.top, m.right - full.left, m.bottom - full.top))
        } else {
            q
        };
        let mut i = i.crop(&q);
        let first = *i.px.first()?;
        if i.px.iter().step_by(97).all(|p| *p == first) {
            return None;
        }
        if !zoomed && win11() {
            let mut pref = 0i32;
            let _ = DwmGetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &mut pref as *mut _ as _, 4);
            if pref != DWMWCP_DONOTROUND.0 {
                let r = if pref == DWMWCP_ROUNDSMALL.0 { 4.0 } else { 8.0 };
                i.round_corners(r * mon.scale);
            }
        }
        Some(i)
    }
}

pub fn win11() -> bool {
    use windows::Win32::System::Registry::*;
    let mut b = [0u16; 16];
    let mut n = 32u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows::core::w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            windows::core::w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(b.as_mut_ptr() as _),
            Some(&mut n),
        );
    }
    from_wide(&b).parse::<u32>().unwrap_or(0) >= 22000
}
