//! Settings window.
use crate::app::{self, ACTS, ORDER};
use crate::cfg::{self, Cfg};
use crate::gfx::*;
use crate::lang::{self, t};
use crate::out;
use crate::sys::*;
use crate::ui::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

struct Prefs {
    ui: Ui,
    page: u8,
    rec: Option<usize>, // shortcut being recorded
    auto: bool,
    snip: bool, // as it was when the window opened, so the row does not vanish under the pointer
    y: f32,
    id: Id,
}
const W: f32 = 720.0;
const H: f32 = 624.0;

pub fn open() -> HWND {
    let m = mon_at(cursor());
    let k = m.scale;
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let mut q = rc(0, 0, (W * k) as i32, (H * k) as i32);
    unsafe {
        let _ = windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut q, style, false, WINDOW_EX_STYLE(0), (96.0 * k) as u32);
    }
    let (w, h) = (rw(&q), rh(&q));
    let (x, y) = ((m.work.left + m.work.right - w) / 2, (m.work.top + m.work.bottom - h) / 2);
    let p = Prefs { ui: Ui::new(k), page: 0, rec: None, auto: app::autostart(), snip: app::snipping(), y: 0.0, id: 0 };
    let hw = create(Spec { title: &format!("Enstantane · {}", t("Settings")), style, ex: WINDOW_EX_STYLE(0), rect: rc(x, y, x + w, y + h), owner: None }, Box::new(p));
    dress(hw, true);
    unsafe {
        let _ = ShowWindow(hw, SW_SHOWNORMAL);
    }
    focus(hw);
    hw
}

impl Prefs {
    fn row(&mut self, name: &str, note: &str) -> (Id, R) {
        let k = self.ui.k;
        let h = if note.is_empty() { 38.0 } else { 52.0 } * k;
        let q = r(196.0 * k, self.y, (W - 220.0) * k, h);
        self.y += h;
        self.id += 10;
        let g = self.ui.g();
        g.fill(r(q.x, q.bottom() - 1.0, q.w, 1.0), C(0xFFFFFF, 0.05));
        if note.is_empty() {
            g.text(name, r(q.x, q.y, q.w * 0.62, q.h), 13.0 * k, REG, INK, Al::L);
        } else {
            g.text(name, r(q.x, q.y + 6.0 * k, q.w * 0.62, 20.0 * k), 13.0 * k, REG, INK, Al::L);
            g.text(note, r(q.x, q.y + 27.0 * k, q.w - 60.0 * k, 16.0 * k), 11.0 * k, REG, DIM, Al::L);
        }
        (self.id, q)
    }
    fn prtsc(&mut self, h: HWND) {
        if let Some(v) = self.toggle(t("PrtSc opens Enstantane"), t("Turns off the Windows Snipping Tool on this key. May need signing out once."), !app::snipping()) {
            app::set_snipping(!v);
            redraw(h);
        }
    }
    fn toggle(&mut self, name: &str, note: &str, on: bool) -> Option<bool> {
        let (id, q) = self.row(name, note);
        self.ui.toggle(id, q, on).then_some(!on)
    }
    fn choice(&mut self, h: HWND, name: &str, note: &str, opts: &[&str], cur: usize) -> Option<usize> {
        let (id, q) = self.row(name, note);
        let k = self.ui.k;
        let b = r(q.right() - 190.0 * k, q.cy() - 14.0 * k, 190.0 * k, 28.0 * k);
        if self.ui.btn(id, b, &format!("{}  ▾", opts.get(cur).unwrap_or(&"")), false, true) {
            self.ui.reset();
            let v: Vec<(&str, bool, bool)> = opts.iter().enumerate().map(|(i, s)| (*s, i == cur, true)).collect();
            return menu(h, &v, None);
        }
        None
    }
    fn text(&mut self, name: &str, note: &str, v: &str, hint: &str) -> Option<String> {
        let (id, q) = self.row(name, note);
        let k = self.ui.k;
        self.ui.field(id, r(q.right() - 230.0 * k, q.y + 5.0 * k, 230.0 * k, 27.0 * k), v, hint, 200)
    }

    fn frame(&mut self, h: HWND) {
        let k = win_scale(h);
        self.ui.k = k;
        let cl = client(h);
        self.ui.surface(rw(&cl), rh(&cl));
        let mut c = cfg::get();
        let old = format!("{:?}", c.lang);
        self.ui.start();
        self.ui.g().clear(BACK);
        self.ui.g().fill(r(0.0, 0.0, 176.0 * k, H * k), C(0x212328, 1.0));
        let pages = [
            (0xE713, t("General")),
            (0xE722, t("Capture")),
            (0xE714, t("Recording")),
            (0xE73E, t("After capture")),
            (0xE74E, t("Saving")),
            (0xE765, t("Shortcuts")),
            (0xE8D2, t("Text and colour")),
            (0xE946, t("About")),
        ];
        for (i, (ic, n)) in pages.iter().enumerate() {
            let q = r(10.0 * k, (14.0 + i as f32 * 38.0) * k, 156.0 * k, 34.0 * k);
            let id = 1 + i as u32;
            let on = self.page == i as u8;
            if on || self.ui.is_hot(id) {
                self.ui.g().fill_rr(q, 7.0 * k, if on { C(ACCENT, 0.28) } else { HOVER });
            }
            self.ui.g().icon(*ic, r(q.x + 8.0 * k, q.y, 22.0 * k, q.h), 14.0 * k, INK);
            self.ui.g().text(n, r(q.x + 38.0 * k, q.y, q.w - 42.0 * k, q.h), 13.0 * k, REG, INK, Al::L);
            if self.ui.hit(id, q) {
                self.page = i as u8;
                self.rec = None;
                self.ui.focus = 0;
                app::register_keys();
                redraw(h);
            }
        }
        self.y = 58.0 * k;
        self.id = 100 + self.page as u32 * 1000;
        self.ui.g().text(pages[self.page as usize].1, r(196.0 * k, 14.0 * k, 400.0 * k, 34.0 * k), 18.0 * k, SEMI, INK, Al::L);
        let mut ch = false;
        macro_rules! tog { ($n:expr, $s:expr, $f:ident) => { if let Some(v) = self.toggle($n, $s, c.$f) { c.$f = v; ch = true; } } }
        macro_rules! pick { ($n:expr, $s:expr, $o:expr, $cur:expr, $set:expr) => { if let Some(i) = self.choice(h, $n, $s, $o, $cur) { #[allow(clippy::redundant_closure_call)] ($set)(&mut c, i); ch = true; } } }
        match self.page {
            0 => {
                if self.snip {
                    self.prtsc(h); // worth asking on the first page until it is settled
                }
                if let Some(v) = self.toggle(t("Start with Windows"), "", self.auto) {
                    app::set_autostart(v);
                    self.auto = app::autostart();
                    redraw(h);
                }
                pick!(t("Language"), "", &[t("System"), "English", "Türkçe"], c.lang as usize, |c: &mut Cfg, i| c.lang = i as u8);
                tog!(t("Keep recent captures"), t("The last 12, on this computer only"), history);
                tog!(t("Hide Enstantane windows from captures"), t("Editors and pins stay out of the picture"), hide_own);
            }
            1 => {
                tog!(t("Freeze the screen while selecting"), t("Menus and videos stand still until you are done"), freeze);
                tog!(t("Show the tool bar"), "", palette);
                pick!(t("Delay"), "", &[t("Off"), "3", "5", "10"], [0, 3, 5, 10].iter().position(|d| *d == c.delay).unwrap_or(0), |c: &mut Cfg, i: usize| c.delay = [0, 3, 5, 10][i]);
                tog!(t("Include the pointer"), "", pointer);
                tog!(t("Highlight the window under the pointer"), "", highlight);
                tog!(t("Show the last area's outline"), t("Press R in the selector to take it again"), last_outline);
                tog!(t("Start with the magnifier on"), t("Z switches it, the wheel zooms"), loupe);
                tog!(t("Scroll automatically in scrolling captures"), "", auto_scroll);
            }
            2 => {
                tog!(t("Record computer sound"), "", rec_sound);
                tog!(t("Record the microphone"), "", rec_mic);
                tog!(t("Show the pointer in recordings"), "", rec_pointer);
                pick!(t("Frames per second"), t("60 is smoother, 30 is lighter and makes smaller files"), &["30", "60"], c.rec_60 as usize, |c: &mut Cfg, i| c.rec_60 = i == 1);
                pick!(t("Countdown"), "", &[t("Off"), "3", "5", "10"], [0, 3, 5, 10].iter().position(|d| *d == c.rec_count).unwrap_or(1), |c: &mut Cfg, i: usize| c.rec_count = [0, 3, 5, 10][i]);
                let (id, q) = self.row(t("Recordings folder"), &out::film_folder().to_string_lossy());
                if self.ui.btn(id, r(q.right() - 96.0 * k, q.cy() - 14.0 * k, 96.0 * k, 28.0 * k), t("Show"), false, true) {
                    out::open(&out::film_folder().to_string_lossy());
                }
            }
            3 => {
                let acts = [t("Ask each time"), t("Save"), t("Save and copy"), t("Copy"), t("Open the editor")];
                pick!(t("Do this right away"), "", &acts, c.action as usize, |c: &mut Cfg, i| c.action = i as u8);
                tog!(t("Always copy to the clipboard too"), "", auto_copy);
                tog!(t("Copy as image only"), t("Leaves out the file, for apps that paste a file instead of a picture"), image_only);
                tog!(t("Show the preview"), t("After saving or copying automatically"), confirm);
                let secs = [1u8, 2, 3, 5, 10, 0];
                pick!(t("Keep the preview for"), "", &["1 s", "2 s", "3 s", "5 s", "10 s", t("Until closed")], secs.iter().position(|s| *s == c.confirm_secs).unwrap_or(2), |c: &mut Cfg, i: usize| c.confirm_secs = secs[i]);
                let pos = [t("Automatic"), t("Top left"), t("Top right"), t("Bottom left"), t("Bottom right")];
                pick!(t("Preview position"), "", &pos, c.preview_pos as usize, |c: &mut Cfg, i| c.preview_pos = i as u8);
                tog!(t("Give the preview the keyboard"), t("Enter edits, Ctrl+C copies, Ctrl+S saves, Del discards"), preview_focus);
            }
            4 => {
                let (id, q) = self.row(t("Folder"), &out::folder().to_string_lossy());
                if self.ui.btn(id, r(q.right() - 96.0 * k, q.cy() - 14.0 * k, 96.0 * k, 28.0 * k), t("Choose…"), false, true) {
                    self.ui.reset();
                    if let Some(p) = out::open_dialog(h, true) {
                        c.folder = p.to_string_lossy().into_owned();
                        ch = true;
                    }
                }
                if let Some(v) = self.text(t("Subfolder"), "", &c.subfolder.clone(), "%year/%mo") {
                    c.subfolder = v;
                    ch = true;
                }
                if let Some(v) = self.text(t("File name"), "", &c.name.clone(), &format!("{} %year-%mo-%d %h.%mi.%s", t("Screenshot"))) {
                    c.name = v;
                    ch = true;
                }
                self.row(&format!("→ {}.{}", out::default_name(), if c.jpeg { "jpg" } else { "png" }), "%year %y %mo %month %d %h %mi %s   ·   %# %## %###");
                if c.name.contains("%#") {
                    let (id, q) = self.row(&format!("{}: {}", t("Next number"), c.number), "");
                    if self.ui.btn(id, r(q.right() - 96.0 * k, q.cy() - 14.0 * k, 96.0 * k, 28.0 * k), t("Reset"), false, true) {
                        c.number = 1;
                        ch = true;
                    }
                }
                pick!(t("Format"), "", &["PNG", "JPEG"], c.jpeg as usize, |c: &mut Cfg, i| c.jpeg = i == 1);
                tog!(t("Save at 100% size"), t("Shrinks captures from scaled displays to their on-screen size"), downscale);
            }
            5 => {
                self.prtsc(h);
                let bad = app::failed_keys();
                for (i, a) in ORDER.map(|i| (i, &ACTS[i])) {
                    let warn = bad.contains(&i) && self.rec.is_none();
                    let (id, q) = self.row(t(a.1), if warn { t("Another program is using this shortcut") } else { "" });
                    let on = self.rec == Some(i);
                    let s = if on { t("Press the keys…").to_string() } else { app::key_name(c.keys[i]) };
                    if self.ui.btn(id, r(q.right() - 210.0 * k, q.cy() - 14.0 * k, 176.0 * k, 28.0 * k), &s, on, true) {
                        self.rec = if on { None } else { Some(i) };
                        if self.rec.is_some() { app::unregister_keys() } else { app::register_keys() }
                        redraw(h);
                    }
                    if self.ui.icon_btn(id + 1, r(q.right() - 30.0 * k, q.cy() - 14.0 * k, 28.0 * k, 28.0 * k), 0xE711, t("Clear"), false, c.keys[i].1 != 0) {
                        c.keys[i] = (0, 0);
                        self.rec = None;
                        ch = true;
                    }
                }
            }
            6 => {
                tog!(t("Join lines into one paragraph"), "", join_lines);
                tog!(t("Show the text after copying"), "", text_popup);
                tog!(t("Look for QR codes too"), t("In text captures, the preview and the editor"), read_qr);
                pick!(t("Colour format"), "", &["HEX  #5B8CFF", "RGB  rgb(91, 140, 255)", "HSL  hsl(222, 100%, 68%)", "C#  new Color(…)"], c.color_fmt as usize, |c: &mut Cfg, i| c.color_fmt = i as u8);
                tog!(t("Leave out the # sign"), "", bare_hex);
                let langs = crate::ocr::languages();
                self.row(&format!("{}: {}", t("Text recognition languages"), if langs.is_empty() { "—".into() } else { langs.join(", ") }), t("Add more under Windows Settings › Time & language › Language"));
            }
            _ => {
                let g = self.ui.g();
                g.text(concat!("Enstantane ", env!("CARGO_PKG_VERSION")), r(196.0 * k, 62.0 * k, 400.0 * k, 24.0 * k), 14.0 * k, SEMI, INK, Al::L);
                let s = t("A small native screenshot and recording tool for Windows. Everything stays on this computer: no account, no telemetry, no network access.\n\nInspired by the screenshot tools of Vorssaint for macOS. Independent project, own code, MIT licence.");
                let l = layout(s, 13.0 * k, REG, (W - 230.0) * k);
                g.draw_text(&l, (196.0 * k, 94.0 * k), DIM);
                if self.ui.btn(8001, r(196.0 * k, 110.0 * k + l.h, 120.0 * k, 30.0 * k), "GitHub", false, true) {
                    out::open("https://github.com/KkelebekK/enstantane");
                }
            }
        }
        self.ui.finish();
        self.ui.present(h);
        if ch {
            cfg::set(|g| *g = c);
            if old != format!("{:?}", cfg::read(|c| c.lang)) {
                lang::init();
            }
            if self.rec.is_none() {
                app::register_keys();
            }
            redraw(h);
        }
    }

    fn record(&mut self, h: HWND, vk: u32) {
        let Some(i) = self.rec else { return };
        let v = VIRTUAL_KEY(vk as u16);
        if [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN].contains(&v) {
            return;
        }
        if v != VK_ESCAPE {
            let m = (alt() as u32) | (ctrl() as u32) << 1 | (shift() as u32) << 2 | ((key_down(VK_LWIN) || key_down(VK_RWIN)) as u32) << 3;
            let free = m & !4 != 0 || (0x70..=0x87).contains(&vk) || vk == 0x2C || vk == 0x13;
            if !free {
                return beep(); // a bare letter would swallow normal typing
            }
            cfg::set(|c| {
                for (j, k) in c.keys.iter_mut().enumerate() {
                    if j != i && *k == (m, vk) {
                        *k = (0, 0);
                    }
                }
                c.keys[i] = (m, vk);
            });
        }
        self.rec = None;
        app::register_keys();
        redraw(h);
    }
}

impl Win for Prefs {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match m {
            WM_PAINT => self.frame(h),
            WM_ERASEBKGND => return Some(1),
            WM_KEYDOWN | WM_SYSKEYDOWN if self.rec.is_some() => self.record(h, w.0 as u32),
            WM_KEYUP | WM_SYSKEYUP if self.rec.is_some() && w.0 == 0x2C => self.record(h, 0x2C),
            WM_KEYDOWN if self.ui.focus == 0 && w.0 as u16 == VK_ESCAPE.0 => close(h),
            WM_LBUTTONDOWN => {
                self.ui.input(h, m, w, l);
                self.ui.focus = 0;
                redraw(h);
            }
            WM_DPICHANGED => {
                let q = unsafe { *(l.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(h, None, q.left, q.top, rw(&q), rh(&q), SWP_NOZORDER | SWP_NOACTIVATE);
                }
                redraw(h);
            }
            WM_DESTROY => app::prefs_closed(),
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
