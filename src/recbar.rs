//! The small bar that is on screen while a recording runs. The work happens in another process, see `rec`.
use crate::app::{self, Shot};
use crate::cfg;
use crate::gfx::*;
use crate::img::Img;
use crate::lang::t;
use crate::out;
use crate::preview::toast;
use crate::rec::{self, Job};
use crate::sys::*;
use crate::ui::Ui;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const RED: u32 = 0xF0483E;
const T_TICK: usize = 1;
const HK_ESC: i32 = 903;
/// Let go of the drawing surface; the next frame makes a new one.
pub const WM_APP_FRESH: u32 = WM_APP + 9;
const LINE: usize = 0;
const GONE: usize = 1;

enum State {
    Count(u32), // seconds left; 0 = as soon as the worker is ready
    Live(Instant),
    Saving(Instant),
}
struct Bar {
    ui: Ui,
    at: RECT,
    scale: f32,
    job: Job,
    child: Child,
    pipe: Option<ChildStdin>,
    state: State,
    ready: bool,
    over: bool, // the worker has reported how it ended
    note: Option<&'static str>, // why it ended by itself
    mute: [bool; 2], // sound, microphone: asked for but not available
    ring: Vec<HWND>,
}

/// `hwnd` 0 records an area (or a whole screen).
pub fn open(hwnd: isize, at: RECT) {
    if app::recording() {
        return;
    }
    let m = mon_of_rect(&at);
    let at = if hwnd == 0 { inter(&at, &m.rect) } else { at };
    if rw(&at) < 32 || rh(&at) < 32 {
        return toast(t("Choose a larger area"), None);
    }
    let c = cfg::get();
    let path = match out::film_path() {
        Ok(p) => p,
        Err(e) => {
            beep();
            return toast(&e.to_string(), None);
        }
    };
    let bit = |on: bool, b: u32| if on { b } else { 0 };
    let job = Job {
        thumb: out::temp_name("film", "jpg"),
        out: path,
        hwnd,
        at,
        fps: if c.rec_60 { 60 } else { 30 },
        flags: bit(c.rec_sound, rec::SOUND) | bit(c.rec_mic, rec::MIC) | bit(c.rec_pointer, rec::POINTER),
    };
    let exe = std::env::current_exe().unwrap_or_default();
    let run = Command::new(exe).args(job.args()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x0800_0000).spawn();
    let mut child = match run {
        Ok(c) => c,
        Err(e) => {
            beep();
            return toast(&e.to_string(), None);
        }
    };
    let (pipe, lines) = (child.stdin.take(), child.stdout.take());

    let k = m.scale;
    let (w, h) = ((264.0 * k) as i32, (46.0 * k) as i32);
    let gap = (14.0 * k) as i32;
    let whole = at == m.rect;
    let x = ((at.left + at.right - w) / 2).clamp(m.work.left + 8, (m.work.right - w - 8).max(m.work.left + 8));
    let y = if !whole && at.bottom + gap + h <= m.work.bottom - 4 {
        at.bottom + gap
    } else if !whole && at.top - gap - h >= m.work.top + 4 {
        at.top - gap - h
    } else {
        m.work.bottom - h - gap
    };
    let ring = if whole || hwnd != 0 { vec![] } else { ring(&at, &m) };
    let mut b = Bar {
        ui: Ui::new(k), at, scale: k, job, child, pipe, state: State::Count(c.rec_count.min(10) as u32), ready: false, over: false, note: None, mute: [false; 2], ring,
    };
    b.ui.surface(w, h);
    let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let hw = create(Spec { title: "Enstantane", style: WS_POPUP, ex, rect: rc(x, y, x + w, y + h), owner: None }, Box::new(b));
    dress(hw, false);
    hide_from_capture(hw, true);
    app::rec_opened(hw);
    unsafe {
        let _ = RegisterHotKey(Some(hw), HK_ESC, HOT_KEY_MODIFIERS(0), VK_ESCAPE.0 as u32);
        let _ = ShowWindow(hw, SW_SHOWNOACTIVATE);
    }
    timer(hw, T_TICK, 1000);
    let to = hw.0 as isize;
    std::thread::spawn(move || {
        if let Some(l) = lines {
            for s in BufReader::new(l).lines().map_while(Result::ok) {
                post_box(to, LINE, s);
            }
        }
        post_box(to, GONE, String::new());
    });
}

struct Edge;
impl Win for Edge {
    fn msg(&mut self, h: HWND, m: u32, _: WPARAM, _: LPARAM) -> Option<isize> {
        match m {
            WM_NCHITTEST => Some(HTTRANSPARENT as isize),
            WM_PAINT => unsafe {
                let mut p = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut p);
                let b = CreateSolidBrush(COLORREF((RED & 0xff) << 16 | (RED & 0xff00) | RED >> 16));
                FillRect(dc, &client(h), b);
                let _ = DeleteObject(HGDIOBJ(b.0));
                let _ = EndPaint(h, &p);
                Some(0)
            },
            _ => None,
        }
    }
}
/// Four thin windows around the area. One big window with a hole would keep a picture of the whole area in memory.
fn ring(q: &RECT, m: &Mon) -> Vec<HWND> {
    let n = (2.0 * m.scale).round() as i32;
    [
        rc(q.left - n, q.top - n, q.right + n, q.top),
        rc(q.left - n, q.bottom, q.right + n, q.bottom + n),
        rc(q.left - n, q.top, q.left, q.bottom),
        rc(q.right, q.top, q.right + n, q.bottom),
    ]
    .iter()
    .map(|e| inter(e, &m.rect))
    .filter(|e| rw(e) > 0)
    .map(|e| {
        let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED;
        let h = create(Spec { title: "", style: WS_POPUP, ex, rect: e, owner: None }, Box::new(Edge));
        unsafe {
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
        }
        hide_from_capture(h, true);
        unsafe {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        h
    })
    .collect()
}

pub fn clock(s: u64) -> String {
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

impl Bar {
    fn tell(&mut self, s: &str) {
        if let Some(p) = &mut self.pipe {
            let _ = writeln!(p, "{s}").and_then(|_| p.flush());
        }
    }
    fn go(&mut self, h: HWND) {
        if self.ready && matches!(self.state, State::Count(0)) {
            self.tell("go");
            redraw(h);
        }
    }
    /// Stop a running recording, or call off one that has not begun.
    fn stop(&mut self, h: HWND) {
        match self.state {
            State::Count(_) => {
                self.tell("drop");
                self.over = true;
                close(h);
            }
            State::Live(_) => {
                self.tell("stop");
                self.state = State::Saving(Instant::now());
                timer(h, T_TICK, 1000);
                redraw(h);
            }
            State::Saving(_) => {}
        }
    }
    fn line(&mut self, h: HWND, s: &str) {
        let (word, rest) = s.split_once(' ').unwrap_or((s, ""));
        match word {
            "ready" => {
                self.ready = true;
                self.go(h);
            }
            "live" => {
                self.state = State::Live(Instant::now());
                timer(h, T_TICK, 1000);
                unsafe {
                    let _ = UnregisterHotKey(Some(h), HK_ESC); // Esc belongs to whatever is being recorded
                }
                redraw(h);
            }
            "no-sound" => {
                self.mute[0] = true;
                toast(t("Computer sound cannot be recorded right now"), None);
            }
            "no-mic" => {
                self.mute[1] = true;
                toast(t("No microphone. Check Windows Settings › Privacy › Microphone"), None);
            }
            "full" => self.note = Some("Stopped: the disk is almost full"),
            "big" => self.note = Some("Stopped: this drive cannot hold files over 4 GB"),
            "slept" => self.note = Some("Stopped when the computer went to sleep"),
            "cut" => self.note = Some("Stopped early by a graphics error. Everything up to there is saved"),
            "kept" => {
                self.over = true;
                close(h);
                beep();
                toast(&format!("{} {rest}", t("Saved, but it could not be renamed:")), None);
            }
            "done" => {
                self.over = true;
                self.done(h, rest.parse().unwrap_or(0));
            }
            "fail" => {
                self.over = true;
                close(h);
                beep();
                toast(&format!("{} {rest}", t("The recording failed.")), None);
            }
            _ => {}
        }
    }
    fn done(&mut self, h: HWND, ms: u64) {
        let thumb = Img::load(&self.job.thumb, 0).map(|x| x.0).ok();
        let _ = std::fs::remove_file(&self.job.thumb);
        close(h);
        if ms == 0 {
            return;
        }
        let shot = Shot { img: Arc::new(thumb.unwrap_or(Img::new(320, 180))), scale: self.scale, at: self.at };
        app::filmed(shot, self.job.out.clone(), (ms / 1000) as u32);
        if let Some(n) = self.note {
            beep();
            toast(t(n), None);
        }
    }
}

impl Win for Bar {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match m {
            WM_PAINT => {
                let c = client(h);
                self.ui.surface(rw(&c), rh(&c));
                let (k, wd, hg) = (self.ui.k, self.ui.g().w as f32, self.ui.g().h as f32);
                self.ui.start();
                let g = self.ui.g();
                g.clear(PANEL);
                let live = matches!(self.state, State::Live(_));
                g.circle((22.0 * k, hg / 2.0), 6.0 * k, if live { C(RED, 1.0) } else { C(0xFFFFFF, 0.25) });
                let s = match &self.state {
                    State::Count(0) => t("Starting…").to_string(),
                    State::Count(n) => n.to_string(),
                    State::Live(t0) => clock(t0.elapsed().as_secs()),
                    State::Saving(_) => t("Saving…").to_string(),
                };
                let big = !matches!(self.state, State::Count(0) | State::Saving(_));
                g.text(&s, r(38.0 * k, 0.0, 90.0 * k, hg), if big { 17.0 } else { 13.0 } * k, SEMI, INK, Al::L);
                let mut x = 116.0 * k;
                for (i, (bit, ic)) in [(rec::SOUND, 0xE767), (rec::MIC, 0xE720)].into_iter().enumerate() {
                    if self.job.flags & bit != 0 {
                        g.icon(ic, r(x, 0.0, 20.0 * k, hg), 14.0 * k, if self.mute[i] { C(0xFFC36B, 1.0) } else { DIM });
                        x += 24.0 * k;
                    }
                }
                let q = r(wd - 96.0 * k, 8.0 * k, 88.0 * k, hg - 16.0 * k);
                let hit = match self.state {
                    State::Count(_) => self.ui.btn(1, q, t("Cancel"), false, true),
                    State::Live(_) => self.ui.primary(1, q, t("Stop")),
                    State::Saving(_) => false,
                };
                self.ui.finish();
                self.ui.present(h);
                if hit {
                    self.stop(h);
                }
            }
            WM_APP_FRESH => {
                self.ui.g = None;
                redraw(h);
            }
            WM_ERASEBKGND => return Some(1),
            WM_TIMER if w.0 == T_TICK => {
                match &mut self.state {
                    State::Count(n) if *n > 0 => {
                        *n -= 1;
                        self.go(h);
                    }
                    State::Live(t0) => {
                        // Wake right after the second changes, once a second.
                        let ms = t0.elapsed().subsec_millis();
                        timer(h, T_TICK, 1010 - ms.min(1000));
                    }
                    State::Saving(since) if since.elapsed() > Duration::from_secs(90) => {
                        let _ = self.child.kill();
                    }
                    _ => {}
                }
                redraw(h);
            }
            WM_APP_DONE => {
                let s: String = unsafe { take(l) };
                if w.0 == LINE {
                    self.line(h, &s);
                } else if !self.over {
                    self.over = true;
                    let _ = std::fs::remove_file(self.job.out.with_extension("mp4.part"));
                    let _ = std::fs::remove_file(&self.job.thumb);
                    close(h);
                    beep();
                    toast(t("The recording failed."), None);
                }
            }
            WM_HOTKEY | WM_CLOSE => self.stop(h),
            WM_ENDSESSION if w.0 != 0 => {
                // Windows is shutting down: let the worker close the file.
                self.tell("stop");
                self.pipe = None;
                for _ in 0..80 {
                    if !matches!(self.child.try_wait(), Ok(None)) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            WM_LBUTTONDOWN => {
                self.ui.input(h, m, w, l);
                if self.ui.hot == 0 {
                    unsafe {
                        let _ = ReleaseCapture();
                        SendMessageW(h, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), None); // move it out of the way
                    }
                    self.ui.reset();
                }
                redraw(h);
            }
            WM_MOUSEACTIVATE => return Some(MA_NOACTIVATE as isize),
            WM_DESTROY => {
                unsafe {
                    let _ = UnregisterHotKey(Some(h), HK_ESC);
                }
                self.ring.drain(..).for_each(close);
                app::rec_closed();
            }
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
