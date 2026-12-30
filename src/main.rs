#![cfg_attr(not(test), windows_subsystem = "windows")]
//! Enstantane: a small native screenshot and recording tool for Windows.
mod app;
mod cap;
mod cfg;
mod edit;
mod gfx;
mod hist;
mod img;
mod lang;
mod marks;
mod ocr;
mod out;
mod pin;
mod preview;
mod prefs;
mod rec;
mod recbar;
mod scroll;
mod select;
mod sys;
#[cfg(test)]
mod tests;
mod ui;

use sys::*;
use windows::core::{w, PCSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Ask uxtheme for dark popup menus (what Explorer itself uses).
fn dark_menus() {
    unsafe {
        if let Ok(m) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) {
            if let Some(f) = GetProcAddress(m, PCSTR(135 as _)) {
                let f: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
                f(2);
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let raw: Vec<_> = std::env::args_os().skip(1).collect();
    if raw.first().is_some_and(|a| a == "--rec-worker") {
        std::process::exit(rec::worker(&raw[1..]));
    }
    unsafe {
        let _ = OleInitialize(None);
    }
    cfg::load();
    lang::init();

    let first = args.first().map(String::as_str).unwrap_or("");
    let act = app::ACTS.iter().position(|a| first == format!("--{}", a.2)).or(match first {
        "--settings" => Some(100),
        "--quit" => Some(101),
        _ => None,
    });
    let file = (!first.is_empty() && !first.starts_with("--")).then(|| std::path::absolute(first).unwrap_or_default());

    // Already running: pass the request on and leave.
    unsafe {
        if let Ok(h) = FindWindowW(w!("EnstantaneWin"), w!("EnstantaneMain")) {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            if let Some(f) = &file {
                let p = wide(&f.to_string_lossy());
                let d = COPYDATASTRUCT { dwData: 1, cbData: p.len() as u32 * 2, lpData: p.as_ptr() as _ };
                SendMessageW(h, WM_COPYDATA, None, Some(LPARAM(&d as *const _ as isize)));
            } else if first != "--tray" {
                let _ = PostMessageW(Some(h), app::WM_APP_RUN, WPARAM(act.unwrap_or(100)), LPARAM(0));
            }
            return;
        }
    }
    if first == "--quit" {
        return;
    }

    dark_menus();
    register_classes();
    let h = app::start();
    out::clean_temp(true);
    if let Some(f) = file {
        app::open_file(&f);
    } else if let Some(a) = act {
        unsafe {
            let _ = PostMessageW(Some(h), app::WM_APP_RUN, WPARAM(a), LPARAM(0));
        }
    } else if cfg::read(|c| c.first_run) && first != "--tray" {
        app::open_prefs();
    }
    if cfg::read(|c| c.first_run) {
        cfg::set(|c| c.first_run = false);
    }
    unsafe {
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}
