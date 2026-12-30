//! Thin window plumbing over Win32: one trait per window, no framework.
use std::cell::{Cell, UnsafeCell};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_APP_DONE: u32 = WM_APP + 1;

pub trait Win {
    /// Return `None` to fall through to `DefWindowProc`.
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize>;
}

struct Holder {
    busy: Cell<bool>,
    dead: Cell<bool>,
    repaint: Cell<bool>,
    win: UnsafeCell<Box<dyn Win>>,
    later: std::cell::RefCell<Vec<(u32, WPARAM, LPARAM)>>,
}

pub fn hinst() -> HINSTANCE {
    unsafe { GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or_default() }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn from_wide(s: &[u16]) -> String {
    let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..n])
}

pub fn register_classes() {
    unsafe {
        let icon = app_icon(32);
        for (name, style) in [(w!("EnstantaneWin"), CS_DBLCLKS), (w!("EnstantaneShadow"), CS_DBLCLKS | CS_DROPSHADOW)] {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst(),
                hIcon: icon,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: name,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
    }
}

pub fn app_icon(size: i32) -> HICON {
    unsafe {
        LoadImageW(Some(hinst()), PCWSTR(1 as _), IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
            .map(|h| HICON(h.0))
            .unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
    }
}

pub struct Spec<'a> {
    pub title: &'a str,
    pub style: WINDOW_STYLE,
    pub ex: WINDOW_EX_STYLE,
    pub rect: RECT,
    pub owner: Option<HWND>,
}

pub fn create(spec: Spec, win: Box<dyn Win>) -> HWND {
    let holder = Box::into_raw(Box::new(Holder {
        busy: Cell::new(false),
        dead: Cell::new(false),
        repaint: Cell::new(false),
        later: Default::default(),
        win: UnsafeCell::new(win),
    }));
    let r = spec.rect;
    unsafe {
        CreateWindowExW(
            spec.ex,
            w!("EnstantaneWin"),
            &HSTRING::from(spec.title),
            spec.style,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            spec.owner,
            None,
            Some(hinst()),
            Some(holder as _),
        )
        .unwrap_or_default()
    }
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if m == WM_NCCREATE {
            let cs = &*(l.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(h, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(h, m, w, l);
        }
        let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Holder;
        if p.is_null() {
            return DefWindowProcW(h, m, w, l);
        }
        let hold = &*p;
        if m == WM_NCDESTROY {
            SetWindowLongPtrW(h, GWLP_USERDATA, 0);
            if hold.busy.get() {
                hold.dead.set(true);
            } else {
                drop(Box::from_raw(p as *mut Holder));
            }
            return DefWindowProcW(h, m, w, l);
        }
        if hold.busy.get() {
            // Re-entered from inside our own handler (menus, dialogs, SetWindowPos).
            if m == WM_PAINT {
                hold.repaint.set(true);
                let _ = ValidateRect(Some(h), None);
                return LRESULT(0);
            }
            if m == WM_ERASEBKGND {
                return LRESULT(1);
            }
            if m == WM_CLOSE || m == WM_HOTKEY || (WM_APP..0xC000).contains(&m) {
                // Results, commands and "may I close?" wait until the handler is done.
                hold.later.borrow_mut().push((m, w, l));
                return LRESULT(0);
            }
            return DefWindowProcW(h, m, w, l);
        }
        hold.busy.set(true);
        let r = (*hold.win.get()).msg(h, m, w, l);
        hold.busy.set(false);
        if hold.dead.get() {
            // It closed itself, so WM_DESTROY arrived while the handler was busy. Deliver it now.
            (*hold.win.get()).msg(h, WM_DESTROY, WPARAM(0), LPARAM(0));
            drop(Box::from_raw(p as *mut Holder));
            return LRESULT(r.unwrap_or(0));
        }
        for (m, w, l) in hold.later.take() {
            let _ = PostMessageW(Some(h), m, w, l);
        }
        if hold.repaint.replace(false) {
            let _ = InvalidateRect(Some(h), None, false);
        }
        match r {
            Some(v) => LRESULT(v),
            None => DefWindowProcW(h, m, w, l),
        }
    }
}

// ---- geometry ----

pub fn rc(l: i32, t: i32, r: i32, b: i32) -> RECT {
    RECT { left: l, top: t, right: r, bottom: b }
}
pub fn rw(r: &RECT) -> i32 {
    r.right - r.left
}
pub fn rh(r: &RECT) -> i32 {
    r.bottom - r.top
}
pub fn inter(a: &RECT, b: &RECT) -> RECT {
    let r = rc(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom));
    if r.right <= r.left || r.bottom <= r.top { RECT::default() } else { r }
}
pub fn union(a: &RECT, b: &RECT) -> RECT {
    if rw(a) <= 0 {
        return *b;
    }
    if rw(b) <= 0 {
        return *a;
    }
    rc(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom))
}
pub fn inside(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

pub fn cursor() -> POINT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}

#[derive(Clone, Copy, Debug)]
pub struct Mon {
    pub rect: RECT,
    pub work: RECT,
    pub scale: f32,
}

fn mon_info(m: HMONITOR) -> Mon {
    unsafe {
        let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(m, &mut i);
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        Mon { rect: i.rcMonitor, work: i.rcWork, scale: x as f32 / 96.0 }
    }
}
pub fn mon_at(p: POINT) -> Mon {
    unsafe { mon_info(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST)) }
}
pub fn mon_of_rect(r: &RECT) -> Mon {
    unsafe { mon_info(MonitorFromRect(r, MONITOR_DEFAULTTONEAREST)) }
}
pub fn monitors() -> Vec<Mon> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> windows::core::BOOL {
        unsafe { (*(l.0 as *mut Vec<Mon>)).push(mon_info(m)) };
        true.into()
    }
    let mut v: Vec<Mon> = vec![];
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}
pub fn virtual_screen() -> RECT {
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        rc(x, y, x + GetSystemMetrics(SM_CXVIRTUALSCREEN), y + GetSystemMetrics(SM_CYVIRTUALSCREEN))
    }
}
pub fn win_scale(h: HWND) -> f32 {
    unsafe { GetDpiForWindow(h).max(96) as f32 / 96.0 }
}
pub fn client(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(h, &mut r);
    }
    r
}
pub fn win_rect(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    r
}

// ---- small helpers ----

pub fn lparam_xy(l: LPARAM) -> (i32, i32) {
    ((l.0 & 0xffff) as i16 as i32, ((l.0 >> 16) & 0xffff) as i16 as i32)
}
pub fn key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}
pub fn ctrl() -> bool {
    key_down(VK_CONTROL)
}
pub fn shift() -> bool {
    key_down(VK_SHIFT)
}
pub fn alt() -> bool {
    key_down(VK_MENU)
}
pub fn redraw(h: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(h), None, false);
    }
}
pub fn set_cursor(id: PCWSTR) {
    unsafe {
        SetCursor(LoadCursorW(None, id).ok());
    }
}
pub fn close(h: HWND) {
    unsafe {
        let _ = DestroyWindow(h);
    }
}
pub fn timer(h: HWND, id: usize, ms: u32) {
    unsafe {
        SetTimer(Some(h), id, ms, None);
    }
}
pub fn kill_timer(h: HWND, id: usize) {
    unsafe {
        let _ = KillTimer(Some(h), id);
    }
}
pub fn beep() {
    unsafe {
        let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(MB_ICONWARNING);
    }
}

/// Dark title bar, rounded corners, no show/hide animation when `chrome` is false.
pub fn dress(h: HWND, chrome: bool) {
    unsafe {
        let on: i32 = 1;
        let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
        let round = DWMWCP_ROUND.0;
        let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4);
        if chrome {
            let color: u32 = 0x00201C1B;
            let _ = DwmSetWindowAttribute(h, DWMWA_CAPTION_COLOR, &color as *const _ as _, 4);
        } else {
            let _ = DwmSetWindowAttribute(h, DWMWA_TRANSITIONS_FORCEDISABLED, &on as *const _ as _, 4);
        }
    }
}

/// Keep one of our own windows out of every capture (Windows 10 2004+).
pub fn hide_from_capture(h: HWND, hide: bool) {
    let hide = hide && !cfg!(feature = "fake-screen");
    unsafe {
        let _ = SetWindowDisplayAffinity(h, if hide { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE });
    }
}

/// Bring to the front even when another process owns the foreground.
pub fn focus(h: HWND) {
    unsafe {
        if SetForegroundWindow(h).as_bool() && GetForegroundWindow() == h {
            return;
        }
        // An injected no-op key makes this process the last input owner.
        let mut k = INPUT { r#type: INPUT_KEYBOARD, ..Default::default() };
        k.Anonymous.ki = KEYBDINPUT { wVk: VIRTUAL_KEY(0xE8), ..Default::default() };
        let mut up = k;
        up.Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
        SendInput(&[k, up], size_of::<INPUT>() as i32);
        let _ = SetForegroundWindow(h);
    }
}

/// Move a value to a window from another thread; the receiver gets it with `take`.
pub fn post_box<T: Send>(h: isize, tag: usize, v: T) {
    unsafe {
        let p = Box::into_raw(Box::new(v));
        if PostMessageW(Some(HWND(h as _)), WM_APP_DONE, WPARAM(tag), LPARAM(p as isize)).is_err() {
            drop(Box::from_raw(p));
        }
    }
}
/// # Safety: `l` must come from `post_box` with the same `T`.
pub unsafe fn take<T>(l: LPARAM) -> T {
    unsafe { *Box::from_raw(l.0 as *mut T) }
}

pub fn com<T: Interface>(clsid: &windows::core::GUID) -> windows::core::Result<T> {
    unsafe { windows::Win32::System::Com::CoCreateInstance(clsid, None, windows::Win32::System::Com::CLSCTX_INPROC_SERVER) }
}

/// Run `f` on its own low-priority thread with COM ready.
pub fn worker(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || unsafe {
        use windows::Win32::System::Com::*;
        use windows::Win32::System::Threading::*;
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        f();
    });
}
