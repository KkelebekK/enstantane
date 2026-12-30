//! Glue: hotkeys and tray in, captures out, and which window is open.
use crate::cfg;
use crate::img::Img;
use crate::lang::t;
use crate::ocr;
use crate::out;
use crate::preview;
use crate::sys::*;
use std::cell::RefCell;
use std::sync::Arc;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Shot,
    Text,
    Color,
    Scroll,
    Qr,
    Rec,
}

#[derive(Clone)]
pub struct Shot {
    pub img: Arc<Img>,
    pub scale: f32,
    pub at: RECT, // where it was on screen
}

/// Order matches `cfg.keys`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Area,
    Scroll,
    Full,
    Text,
    Qr,
    Color,
    EditLast,
    EditClip,
    History,
    Rec,
}
pub const ACTS: [(Act, &str, &str); 10] = [
    (Act::Area, "Screenshot", "area"),
    (Act::Scroll, "Scrolling capture", "scroll"),
    (Act::Full, "Full screen", "full"),
    (Act::Text, "Copy text from screen", "text"),
    (Act::Qr, "Scan QR code", "qr"),
    (Act::Color, "Pick a colour", "color"),
    (Act::EditLast, "Edit latest screenshot", "edit-last"),
    (Act::EditClip, "Edit clipboard image", "edit-clipboard"),
    (Act::History, "Recent captures", "history"),
    (Act::Rec, "Screen recording", "record"),
];
/// The order people see.
pub const ORDER: [usize; 10] = [0, 9, 1, 2, 3, 4, 5, 6, 7, 8];

#[derive(Default)]
struct App {
    main: HWND,
    sel: HWND,
    count: HWND,
    pending: Option<Act>,
    scroll: HWND,
    rec: HWND,
    preview: HWND,
    toast: HWND,
    prefs: HWND,
    hist: HWND,
    pins: Vec<HWND>,
    editors: Vec<HWND>,
    last: Option<RECT>,
    menu: bool,
    dialog: bool,
    quitting: bool,
    tries: u32,
    failed: Vec<usize>, // hotkeys another program owns
}
thread_local!(static APP: RefCell<App> = RefCell::new(App::default()));
fn app<T>(f: impl FnOnce(&mut App) -> T) -> T {
    APP.with(|a| f(&mut a.borrow_mut()))
}

pub fn main_window() -> HWND {
    app(|a| a.main)
}
pub fn last_area() -> Option<RECT> {
    app(|a| a.last)
}
pub fn set_last_area(r: Option<RECT>) {
    app(|a| a.last = r)
}
pub fn remember_area(r: RECT) {
    set_last_area(Some(r))
}
pub fn pins() -> Vec<HWND> {
    app(|a| a.pins.clone())
}
pub fn failed_keys() -> Vec<usize> {
    app(|a| a.failed.clone())
}

// ---- window bookkeeping ----

const T_TRIM: usize = 1;
const T_KEYS: usize = 2;
fn settle() {
    timer(main_window(), T_TRIM, 1500);
}
pub fn selector_closed() {
    app(|a| a.sel = HWND::default());
    settle();
}
pub fn scroll_opened(h: HWND) {
    app(|a| a.scroll = h)
}
pub fn scroll_closed() {
    app(|a| a.scroll = HWND::default());
    settle();
}
pub fn recording() -> bool {
    app(|a| !a.rec.is_invalid())
}
pub fn rec_opened(h: HWND) {
    app(|a| a.rec = h);
    hide_own(true); // until the recording ends
}
pub fn rec_closed() {
    let quitting = app(|a| {
        a.rec = HWND::default();
        a.quitting
    });
    hide_own(false);
    settle();
    if quitting {
        quit();
    }
}
/// A finished recording: remember it and offer what to do next.
pub fn filmed(s: Shot, path: std::path::PathBuf, secs: u32) {
    crate::hist::add_film(&s, &path, secs);
    if app(|a| a.quitting) {
        return;
    }
    let p = app(|a| std::mem::take(&mut a.preview));
    if !p.is_invalid() {
        close(p);
    }
    let h = preview::open_film(s, path, secs);
    app(|a| a.preview = h);
}
pub fn preview_closed(h: HWND) {
    app(|a| if a.preview == h { a.preview = HWND::default() });
    settle();
}
pub fn toast_opened(h: HWND) {
    app(|a| a.toast = h)
}
pub fn toast_closed(h: HWND) {
    app(|a| if a.toast == h { a.toast = HWND::default() });
    settle();
}
pub fn close_toast() {
    let h = app(|a| std::mem::take(&mut a.toast));
    if !h.is_invalid() {
        close(h);
    }
}
pub fn pin_opened(h: HWND) {
    app(|a| a.pins.push(h));
    keep_out(h);
}
/// A window opened in the middle of a recording stays out of it, like the others.
fn keep_out(h: HWND) {
    if recording() && cfg::read(|c| c.hide_own) {
        hide_from_capture(h, true);
    }
}
pub fn pin_closed(h: HWND) {
    app(|a| a.pins.retain(|p| *p != h));
    settle();
}
pub fn editor_opened(h: HWND) {
    app(|a| a.editors.push(h));
    keep_out(h);
}
pub fn editor_closed(h: HWND) {
    let more = app(|a| {
        a.editors.retain(|p| *p != h);
        a.quitting
    });
    settle();
    if more {
        quit(); // on to the next editor, or out
    }
}
pub fn prefs_closed() {
    app(|a| a.prefs = HWND::default());
    register_keys();
    settle();
}
pub fn hist_closed() {
    app(|a| a.hist = HWND::default());
    settle();
}

/// Keep editors, pins and settings out of the next capture. Costs nothing when none are open.
pub fn hide_own(on: bool) {
    // The setting may have been switched off since: showing them again always works.
    if on && !cfg::read(|c| c.hide_own) {
        return;
    }
    let v: Vec<HWND> = app(|a| a.pins.iter().chain(&a.editors).chain([&a.prefs, &a.hist]).copied().filter(|h| !h.is_invalid()).collect());
    if v.is_empty() {
        return;
    }
    let on = on || recording();
    v.iter().for_each(|h| hide_from_capture(*h, on));
    if on {
        unsafe {
            let _ = DwmFlush();
            let _ = DwmFlush();
        }
    }
}

/// Hand memory back once nothing is on screen.
fn trim() {
    let rec = app(|a| a.rec);
    let busy = app(|a| [a.sel, a.count, a.scroll, a.preview, a.toast, a.prefs, a.hist].iter().any(|h| !h.is_invalid()) || !a.pins.is_empty() || !a.editors.is_empty());
    if busy {
        return; // closing the last window asks again
    }
    if !rec.is_invalid() {
        unsafe { SendMessageW(rec, crate::recbar::WM_APP_FRESH, None, None) }; // its picture belongs to what goes next
    }
    crate::gfx::release_all();
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

// ---- actions ----

pub fn run(act: Act) {
    let (sel, count, scroll, rec) = app(|a| (a.sel, a.count, a.scroll, a.rec));
    if act == Act::Rec && !rec.is_invalid() {
        unsafe {
            let _ = PostMessageW(Some(rec), WM_CLOSE, WPARAM(0), LPARAM(0)); // the same shortcut stops it
        }
        return;
    }
    if !sel.is_invalid() {
        return;
    }
    if !count.is_invalid() {
        close(count); // pressing again cancels the countdown
        return;
    }
    if !scroll.is_invalid() {
        if act == Act::Scroll {
            unsafe {
                let _ = PostMessageW(Some(scroll), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    match act {
        Act::Area | Act::Scroll | Act::Full => {
            let d = cfg::read(|c| c.delay) as u32;
            if d > 0 {
                app(|a| a.pending = Some(act));
                let h = preview::countdown(d);
                app(|a| a.count = h);
            } else {
                go(act);
            }
        }
        Act::EditLast => match crate::hist::latest() {
            Some(s) => crate::edit::open(s),
            None => preview::toast(t("Take a screenshot first"), None),
        },
        Act::EditClip => match out::clipboard_image() {
            Some((i, scale)) => edit_image(i, scale),
            None => preview::toast(t("There is no image on the clipboard"), None),
        },
        Act::History => {
            let h = app(|a| a.hist);
            if h.is_invalid() {
                let h = crate::hist::open();
                app(|a| a.hist = h);
                keep_out(h);
            } else {
                close(h);
            }
        }
        _ => go(act),
    }
}
pub fn edit_image(i: Img, scale: f32) {
    let m = mon_at(cursor());
    crate::edit::open(Shot { img: Arc::new(i), scale, at: m.rect });
}
pub fn countdown_closed() {
    app(|a| a.count = HWND::default());
}
pub fn countdown_done() {
    if let Some(a) = app(|a| a.pending.take()) {
        unsafe {
            let _ = PostMessageW(Some(main_window()), WM_APP_GO, WPARAM(a as usize), LPARAM(0));
        }
    }
}

fn go(act: Act) {
    // The previous preview would only be in the way.
    let p = app(|a| std::mem::take(&mut a.preview));
    if !p.is_invalid() {
        close(p);
    }
    close_toast();
    if act == Act::Full {
        let m = mon_at(cursor());
        hide_own(true);
        let i = crate::cap::screen(&m.rect, cfg::read(|c| c.pointer));
        hide_own(false);
        match i {
            Some(i) => captured(Tool::Shot, Shot { img: Arc::new(i), scale: m.scale, at: m.rect }),
            None => preview::toast(t("The screen could not be captured"), None),
        }
        return;
    }
    let (tool, palette) = match act {
        Act::Scroll => (Tool::Scroll, cfg::read(|c| c.palette)),
        Act::Rec => (Tool::Rec, cfg::read(|c| c.palette)),
        Act::Text => (Tool::Text, false),
        Act::Qr => (Tool::Qr, false),
        Act::Color => (Tool::Color, false),
        _ => (Tool::Shot, cfg::read(|c| c.palette)),
    };
    match crate::select::open(tool, palette) {
        Some(h) => app(|a| a.sel = h),
        None => preview::toast(t("The screen could not be captured"), None),
    }
}

/// Everything the selector produces lands here.
pub fn captured(tool: Tool, s: Shot) {
    match tool {
        Tool::Text | Tool::Qr => {
            let (main, qr, join, img) = (main_window().0 as isize, cfg::read(|c| c.read_qr) || tool == Tool::Qr, cfg::read(|c| c.join_lines), s.img);
            worker(move || {
                let codes = if qr { ocr::qr(&img) } else { vec![] };
                let (code, text) = if !codes.is_empty() {
                    (true, codes.join("\n"))
                } else if tool == Tool::Text {
                    (false, ocr::join(&ocr::words(&img), join))
                } else {
                    (true, String::new())
                };
                post_box(main, 0, (code, text));
            });
        }
        _ => {
            crate::hist::add(&s);
            let c = cfg::get();
            if c.action == 4 {
                return crate::edit::open(s);
            }
            let mut saved = None;
            let mut said = String::new();
            let (mut bad, mut moved) = (false, false);
            if c.action == 1 || c.action == 2 {
                match out::save(&s.img, s.scale) {
                    Ok(p) => {
                        said = format!("{} {}", t("Saved to"), p.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy());
                        // The chosen folder is out of reach (unplugged drive): say where it went instead.
                        moved = !c.folder.is_empty() && !p.starts_with(&c.folder);
                        saved = Some(p);
                    }
                    Err(e) => {
                        said = e.to_string();
                        bad = true;
                    }
                }
            }
            if c.action == 2 || c.action == 3 || c.auto_copy {
                let ok = out::copy_image(main_window(), &s.img, s.scale);
                if !ok && !bad {
                    said = t("The clipboard is busy, try again").into();
                    bad = true;
                } else if said.is_empty() {
                    said = t("Screenshot copied").into();
                }
            }
            if c.action == 0 || c.confirm || bad {
                // After a failure the preview stays until it is dealt with.
                let secs = if bad { 0 } else if c.action == 0 { 12 } else { c.confirm_secs as u32 };
                let h = preview::open(s, saved, secs);
                app(|a| a.preview = h);
                if bad || moved {
                    beep();
                    preview::toast(&said, None);
                }
            } else if !said.is_empty() {
                preview::toast(&said, None);
            }
        }
    }
}
fn text_ready(code: bool, s: String) {
    if s.trim().is_empty() {
        return preview::toast(if code { t("No QR code found") } else { t("No text found") }, None);
    }
    let ok = out::copy_text(main_window(), &s);
    if code || !ok || cfg::read(|c| c.text_popup) {
        preview::text_card(if code { t("QR code") } else { t("Text") }, &s, code && ocr::is_url(&s), ok);
    } else {
        preview::toast(t("Text copied"), None);
    }
}
pub fn save(s: &Shot) -> Option<std::path::PathBuf> {
    match out::save(&s.img, s.scale) {
        Ok(p) => {
            preview::toast(&format!("{} {}", t("Saved to"), p.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy()), None);
            Some(p)
        }
        Err(e) => {
            beep();
            preview::toast(&e.to_string(), None);
            None
        }
    }
}
pub fn forget_latest(s: &Shot) {
    crate::hist::forget(&s.img);
}
pub fn open_prefs() {
    let h = app(|a| a.prefs);
    if h.is_invalid() {
        let h = crate::prefs::open();
        app(|a| a.prefs = h);
        keep_out(h);
    } else {
        focus(h);
    }
}

// ---- hotkeys ----

/// Whoever held a shortcut may let go a moment later (Windows does with PrtSc): try for a few seconds.
fn chase_keys() {
    if app(|a| {
        a.tries = 15;
        !a.failed.is_empty()
    }) {
        timer(main_window(), T_KEYS, 400);
    }
}
fn retry_keys() {
    let h = main_window();
    let keys = cfg::read(|c| c.keys);
    let before = failed_keys();
    let mut bad = before.clone();
    bad.retain(|&i| unsafe { RegisterHotKey(Some(h), i as i32 + 1, HOT_KEY_MODIFIERS(keys[i].0) | MOD_NOREPEAT, keys[i].1) }.is_err());
    let (done, prefs) = app(|a| {
        a.tries = a.tries.saturating_sub(1);
        a.failed = bad.clone();
        (a.tries == 0 || bad.is_empty(), a.prefs)
    });
    if done {
        kill_timer(h, T_KEYS);
    }
    if bad != before && !prefs.is_invalid() {
        redraw(prefs);
    }
}
pub fn unregister_keys() {
    kill_timer(main_window(), T_KEYS);
    let h = main_window();
    for i in 0..ACTS.len() {
        unsafe {
            let _ = UnregisterHotKey(Some(h), i as i32 + 1);
        }
    }
}
pub fn register_keys() {
    unregister_keys();
    let h = main_window();
    let keys = cfg::read(|c| c.keys);
    let mut bad = vec![];
    for (i, (m, vk)) in keys.into_iter().enumerate() {
        if vk != 0 && unsafe { RegisterHotKey(Some(h), i as i32 + 1, HOT_KEY_MODIFIERS(m) | MOD_NOREPEAT, vk) }.is_err() {
            bad.push(i);
        }
    }
    app(|a| a.failed = bad);
}
pub fn key_name((m, vk): cfg::Key) -> String {
    if vk == 0 {
        return "—".into();
    }
    let mut s = String::new();
    for (b, n) in [(2, "Ctrl+"), (1, "Alt+"), (4, "Shift+"), (8, "Win+")] {
        if m & b != 0 {
            s += n;
        }
    }
    if vk == 0x2C {
        return s + "PrtSc";
    }
    unsafe {
        let ext = [0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2D, 0x2E, 0x6F].contains(&vk);
        let sc = MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) << 16 | (ext as u32) << 24;
        let mut b = [0u16; 32];
        let n = GetKeyNameTextW(sc as i32, &mut b);
        s + &if n > 0 { from_wide(&b) } else { format!("#{vk:X}") }
    }
}

// ---- autostart ----

const RUN: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
pub fn autostart() -> bool {
    use windows::Win32::System::Registry::*;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, w!("Enstantane"), RRF_RT_REG_SZ, None, None, None).is_ok() }
}
pub fn set_autostart(on: bool) {
    use windows::Win32::System::Registry::*;
    unsafe {
        if on {
            let v = wide(&format!("\"{}\" --tray", std::env::current_exe().unwrap_or_default().display()));
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, w!("Enstantane"), REG_SZ.0, Some(v.as_ptr() as _), v.len() as u32 * 2);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("Enstantane"));
        }
    }
}

// ---- PrtSc: ours or the Snipping Tool's ----

const KEYBOARD: windows::core::PCWSTR = w!("Control Panel\\Keyboard");
const SNIP: windows::core::PCWSTR = w!("PrintScreenKeyForSnippingEnabled");
/// Does Windows open its own tool on PrtSc? Without a stored choice, Windows 11 does.
pub fn snipping() -> bool {
    use windows::Win32::System::Registry::*;
    let (mut v, mut n) = (0u32, 4u32);
    let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, KEYBOARD, SNIP, RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as _), Some(&mut n)).is_ok() };
    if ok { v != 0 } else { crate::cap::win11() }
}
/// The same switch as in Windows Settings › Accessibility › Keyboard.
pub fn set_snipping(on: bool) {
    use windows::Win32::System::Registry::*;
    let v = on as u32;
    unsafe {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, KEYBOARD, SNIP, REG_DWORD.0, Some(&v as *const _ as _), 4);
        let _ = SendNotifyMessageW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(KEYBOARD.0 as isize));
    }
    register_keys();
    chase_keys();
}

// ---- the hidden main window ----

pub const WM_APP_GO: u32 = WM_APP + 2;
pub const WM_APP_RUN: u32 = WM_APP + 3;
const WM_TRAY: u32 = WM_APP + 4;

pub struct Main {
    taskbar: u32,
}

fn tray(h: HWND, msg: NOTIFY_ICON_MESSAGE) {
    unsafe {
        let mut n = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: h,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY,
            hIcon: app_icon(GetSystemMetrics(SM_CXSMICON)),
            ..Default::default()
        };
        for (d, s) in n.szTip.iter_mut().zip(wide("Enstantane")) {
            *d = s;
        }
        let _ = Shell_NotifyIconW(msg, &n);
    }
}

pub fn start() -> HWND {
    let h = create(
        Spec { title: "EnstantaneMain", style: WS_POPUP, ex: WS_EX_TOOLWINDOW, rect: rc(0, 0, 0, 0), owner: None },
        Box::new(Main { taskbar: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) } }),
    );
    app(|a| a.main = h);
    tray(h, NIM_ADD);
    register_keys();
    settle();
    h
}

fn menu(h: HWND) {
    let keys = cfg::read(|c| c.keys);
    let label = |i: usize| {
        let n = if ACTS[i].0 == Act::Rec && recording() { t("Stop recording") } else { t(ACTS[i].1) };
        if keys[i].1 == 0 { n.to_string() } else { format!("{n}\t{}", key_name(keys[i])) }
    };
    let now = cfg::read(|c| c.delay);
    let pins = !pins().is_empty();
    // (what to do, label, checked, enabled); the first ten are `ACTS`
    let mut v: Vec<(usize, String, bool, bool)> = vec![];
    let line = || (99, "-".to_string(), false, true);
    for i in ORDER {
        if i == 6 {
            v.push(line());
        }
        v.push((i, label(i), false, true));
    }
    v.push((20, t("Open image…").into(), false, true));
    v.push((21, t("Open the screenshots folder").into(), false, true));
    v.push((22, t("Open the recordings folder").into(), false, true));
    v.push(line());
    for n in [3u8, 5, 10] {
        v.push((30 + n as usize, format!("{}: {n} {}", t("Delay"), t("s")), now == n, true));
    }
    v.push(line());
    v.push((23, t("Make pins clickable again").into(), false, pins));
    v.push((24, t("Close all pins").into(), false, pins));
    v.push(line());
    v.push((25, t("Settings…").into(), false, true));
    v.push((26, t("Quit").into(), false, true));
    unsafe {
        let _ = SetForegroundWindow(h);
    }
    let items: Vec<(&str, bool, bool)> = v.iter().map(|x| (x.1.as_str(), x.2, x.3)).collect();
    let Some(i) = crate::ui::menu(h, &items, None) else { return };
    match v[i].0 {
        i @ (6..=8) => run(ACTS[i].0),
        i @ (0..=5 | 9) => unsafe {
            // give the menu a moment to disappear from the screen
            std::thread::sleep(std::time::Duration::from_millis(120));
            let _ = PostMessageW(Some(main_window()), WM_APP_RUN, WPARAM(i), LPARAM(0));
        },
        20 => aside(1),
        21 => out::open(&out::folder().to_string_lossy()),
        22 => out::open(&out::film_folder().to_string_lossy()),
        n @ 33..=40 => {
            let n = n as u8 - 30;
            cfg::set(|c| c.delay = if c.delay == n { 0 } else { n });
        }
        23 => crate::app::pins().into_iter().for_each(|p| crate::pin::set_through(p, false)),
        24 => crate::app::pins().into_iter().for_each(close),
        25 => open_prefs(),
        26 => quit(),
        _ => {}
    }
}
/// A window that only exists while a menu or file dialog is up, so the main one keeps answering.
struct Aside;
fn aside(job: usize) {
    if app(|a| std::mem::replace(if job == 0 { &mut a.menu } else { &mut a.dialog }, true)) {
        return;
    }
    let h = create(Spec { title: "", style: WS_POPUP, ex: WS_EX_TOOLWINDOW, rect: rc(0, 0, 0, 0), owner: None }, Box::new(Aside));
    unsafe {
        let _ = PostMessageW(Some(h), WM_APP, WPARAM(job), LPARAM(0));
    }
}
impl Win for Aside {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, _: LPARAM) -> Option<isize> {
        if m != WM_APP {
            return None;
        }
        if w.0 == 0 {
            menu(h);
            app(|a| a.menu = false);
        } else {
            let p = out::open_dialog(h, false);
            app(|a| a.dialog = false);
            if let Some(p) = p {
                open_file(&p);
            }
        }
        close(h);
        Some(0)
    }
}
pub fn open_file(p: &std::path::Path) {
    match Img::load(p, crate::img::OPEN) {
        Ok((i, s)) => edit_image(i, s),
        Err(e) => preview::toast(&e.message(), None),
    }
}

/// Someone chose to keep their work: stop quitting.
pub fn stay() {
    app(|a| a.quitting = false);
}
pub fn quit() {
    app(|a| a.quitting = true);
    let editors = app(|a| a.editors.clone());
    let rec = app(|a| a.rec);
    if !rec.is_invalid() {
        unsafe {
            let _ = PostMessageW(Some(rec), WM_CLOSE, WPARAM(0), LPARAM(0)); // finish the file, then come back here
        }
        return;
    }
    if let Some(e) = editors.first() {
        // let the editor ask about unsaved work instead of dropping it
        focus(*e);
        unsafe {
            let _ = PostMessageW(Some(*e), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        return;
    }
    unsafe {
        let _ = PostMessageW(Some(main_window()), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

impl Win for Main {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match m {
            WM_HOTKEY => {
                if let Some(a) = ACTS.get((w.0 as usize).wrapping_sub(1)) {
                    run(a.0);
                }
            }
            WM_APP_RUN => {
                if w.0 == 100 {
                    open_prefs();
                } else if w.0 == 101 {
                    quit();
                } else if let Some(a) = ACTS.get(w.0) {
                    run(a.0);
                }
            }
            WM_APP_GO => {
                if let Some(a) = ACTS.get(w.0) {
                    go(a.0);
                }
            }
            WM_APP_DONE => {
                let (code, s): (bool, String) = unsafe { take(l) };
                text_ready(code, s);
            }
            WM_COPYDATA => {
                let d = unsafe { &*(l.0 as *const windows::Win32::System::DataExchange::COPYDATASTRUCT) };
                let v = unsafe { std::slice::from_raw_parts(d.lpData as *const u16, d.cbData as usize / 2) };
                open_file(std::path::Path::new(&from_wide(v)));
                return Some(1);
            }
            WM_TRAY => match l.0 as u32 {
                WM_LBUTTONUP => run(if recording() { Act::Rec } else { Act::Area }),
                WM_RBUTTONUP => aside(0),
                WM_MBUTTONUP => run(Act::History),
                _ => {}
            },
            WM_TIMER if w.0 == T_KEYS => retry_keys(),
            WM_SETTINGCHANGE => {
                chase_keys(); // perhaps PrtSc was just given up in Windows Settings
                return None;
            }
            WM_TIMER if w.0 == T_TRIM => {
                kill_timer(h, T_TRIM);
                trim();
            }
            WM_DESTROY => {
                tray(h, NIM_DELETE);
                unregister_keys();
                unsafe { PostQuitMessage(0) };
            }
            _ if m == self.taskbar => tray(h, NIM_ADD),
            _ => return None,
        }
        Some(0)
    }
}
