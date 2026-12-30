//! Recent captures: the last 12, as plain PNG files in the data folder.
use crate::app::{self, Shot};
use crate::cfg;
use crate::gfx::*;
use crate::img::Img;
use crate::lang::t;
use crate::out;
use crate::sys::*;
use crate::ui::*;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::*;

const MAX: usize = 12;
const MAX_BYTES: u64 = 256 << 20;

fn dir() -> PathBuf {
    cfg::dir().join("recent")
}
struct Item {
    path: PathBuf,
    at: SystemTime,
    scale: f32,
    film: Option<(PathBuf, u32)>, // a recording: where it is and how many seconds
}
/// Newest first. Names are `<unix ms>_<scale %>.png`, with `<same>.jpg` thumbnails.
/// Recordings stay where they were saved; their `.rec` file holds the length and the path.
fn list() -> Vec<Item> {
    let mut v: Vec<Item> = std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let n = path.file_stem()?.to_str()?.to_string();
            let (ms, sc) = n.split_once('_')?;
            let film = match path.extension()?.to_str()? {
                "png" => None,
                "rec" => {
                    let s = std::fs::read_to_string(&path).ok()?;
                    let (secs, p) = s.split_once('\n')?;
                    Some((p.into(), secs.parse().ok()?))
                }
                _ => return None,
            };
            Some(Item { film, at: UNIX_EPOCH + Duration::from_millis(ms.parse().ok()?), scale: sc.parse::<f32>().ok()? / 100.0, path })
        })
        .collect();
    v.sort_by(|a, b| b.at.cmp(&a.at));
    v
}
fn drop_item(i: &Item) {
    let _ = std::fs::remove_file(&i.path);
    let _ = std::fs::remove_file(i.path.with_extension("jpg"));
}

/// Encode and prune on a low-priority thread.
pub fn add(s: &Shot) {
    if !cfg::read(|c| c.history) {
        return;
    }
    let (s, d) = (s.clone(), dir());
    let p = fresh(s.scale, "png");
    let me = Arc::downgrade(&s.img);
    {
        let mut k = kept();
        k.retain(|x| x.0.strong_count() > 0);
        k.push((me.clone(), p.clone()));
    }
    worker(move || {
        let _ = std::fs::create_dir_all(&d);
        let _ = s.img.thumb(360, 240).jpeg(&p.with_extension("jpg"), 0.85);
        let tmp = p.with_extension("part");
        if std::fs::write(&tmp, s.img.png(s.scale, true)).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
        {
            // Discarded while this was being written?
            let k = kept();
            if !k.iter().any(|x| x.0.ptr_eq(&me)) {
                remove(&p);
                return;
            }
        }
        prune();
    });
}
fn fresh(scale: f32, ext: &str) -> PathBuf {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    dir().join(format!("{ms}_{}.{ext}", (scale * 100.0) as u32))
}
fn prune() {
    let mut sum = 0;
    for (n, i) in list().iter().enumerate() {
        sum += i.path.metadata().map(|m| m.len()).unwrap_or(0);
        if n >= MAX || (n > 0 && sum > MAX_BYTES) {
            drop_item(i);
        }
    }
}
/// Remember a recording: its thumbnail and where it is, not the video itself.
pub fn add_film(s: &Shot, film: &std::path::Path, secs: u32) {
    if !cfg::read(|c| c.history) {
        return;
    }
    let p = fresh(s.scale, "rec");
    let _ = std::fs::create_dir_all(dir());
    let _ = s.img.thumb(360, 240).jpeg(&p.with_extension("jpg"), 0.85);
    let _ = std::fs::write(&p, format!("{secs}\n{}", film.display()));
    kept().push((Arc::downgrade(&s.img), p));
    prune();
}
/// Captures still open somewhere and where their history copy lives.
static KEPT: Mutex<Vec<(Weak<Img>, PathBuf)>> = Mutex::new(vec![]);
fn kept() -> std::sync::MutexGuard<'static, Vec<(Weak<Img>, PathBuf)>> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}
fn remove(p: &std::path::Path) {
    let _ = std::fs::remove_file(p.with_extension("jpg"));
    let _ = std::fs::remove_file(p);
}
/// A discarded capture should not linger in the history.
pub fn forget(img: &Arc<Img>) {
    let me = Arc::downgrade(img);
    let mut k = kept();
    if let Some(i) = k.iter().position(|x| x.0.ptr_eq(&me)) {
        remove(&k.remove(i).1);
    }
}
fn load(i: &Item) -> Option<Shot> {
    let (img, _) = Img::load(&i.path, 0).ok()?;
    let m = mon_at(cursor());
    let (w, h) = (img.w.min(rw(&m.work)), img.h.min(rh(&m.work)));
    let (x, y) = ((m.work.left + m.work.right - w) / 2, (m.work.top + m.work.bottom - h) / 2);
    Some(Shot { img: Arc::new(img), scale: i.scale, at: rc(x, y, x + w, y + h) })
}
pub fn latest() -> Option<Shot> {
    list().iter().find(|i| i.film.is_none()).and_then(load)
}

struct Hist {
    ui: Ui,
    items: Vec<(Item, Option<Img>)>,
    scroll: f32,
    busy: bool,
}

pub fn open() -> HWND {
    let m = mon_at(cursor());
    let k = m.scale;
    let items: Vec<_> = list()
        .into_iter()
        .map(|i| {
            let t = Img::load(&i.path.with_extension("jpg"), (160.0 * k) as i32).ok().map(|x| x.0.thumb((104.0 * k) as i32, (64.0 * k) as i32));
            (i, t)
        })
        .collect();
    let rows = items.len().clamp(2, 6) as f32;
    let (w, h) = ((460.0 * k) as i32, ((58.0 + rows * 78.0 + 10.0) * k) as i32);
    let (x, y) = ((m.work.left + m.work.right - w) / 2, (m.work.top + m.work.bottom - h) / 2);
    let mut s = Hist { ui: Ui::new(k), items, scroll: 0.0, busy: false };
    s.ui.surface(w, h);
    let hw = create(Spec { title: "Enstantane", style: WS_POPUP, ex: WS_EX_TOPMOST | WS_EX_TOOLWINDOW, rect: rc(x, y, x + w, y + h), owner: None }, Box::new(s));
    dress(hw, false);
    unsafe {
        let _ = ShowWindow(hw, SW_SHOW);
    }
    focus(hw);
    hw
}
fn ago(at: SystemTime) -> String {
    let s = at.elapsed().unwrap_or_default().as_secs();
    match s {
        0..=59 => t("just now").to_string(),
        60..=3599 => format!("{} {}", s / 60, t("min ago")),
        3600..=86399 => format!("{} {}", s / 3600, t("h ago")),
        _ => format!("{} {}", s / 86400, t("days ago")),
    }
}

impl Win for Hist {
    fn msg(&mut self, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match m {
            WM_PAINT => {
                let k = self.ui.k;
                let (wd, hg) = (self.ui.g().w as f32, self.ui.g().h as f32);
                self.ui.start();
                let g = self.ui.g();
                g.clear(PANEL);
                g.text(t("Recent captures"), r(18.0 * k, 10.0 * k, 240.0 * k, 34.0 * k), 14.5 * k, SEMI, INK, Al::L);
                let mut act = None;
                let row = 78.0 * k;
                let view = r(0.0, 54.0 * k, wd, hg - 60.0 * k);
                self.scroll = self.scroll.clamp(0.0, (self.items.len() as f32 * row - view.h).max(0.0));
                if self.items.is_empty() {
                    self.ui.g().text(t("Your screenshots and recordings appear here"), view, 13.0 * k, REG, DIM, Al::C);
                }
                self.ui.g().clip(view);
                for i in 0..self.items.len() {
                    let y = view.y + i as f32 * row - self.scroll;
                    if y + row < view.y || y > view.bottom() {
                        continue;
                    }
                    let q = r(10.0 * k, y, wd - 20.0 * k, row - 6.0 * k);
                    let id = 100 + i as u32 * 4;
                    if self.ui.hit(id, q) {
                        act = Some((i, 0));
                    }
                    let hot = self.ui.hot >= id && self.ui.hot < id + 4;
                    let g = self.ui.g();
                    g.fill_rr(q, 9.0 * k, C(0xFFFFFF, if hot { 0.08 } else { 0.03 }));
                    let (it, th) = &self.items[i];
                    let c = r(q.x + 8.0 * k, q.y + 4.0 * k, 104.0 * k, 64.0 * k);
                    if let Some(b) = th.as_ref().and_then(|x| g.bitmap(x)) {
                        let (iw, ih) = (th.as_ref().unwrap().w as f32, th.as_ref().unwrap().h as f32);
                        g.image(&b, r((c.cx() - iw / 2.0).round(), (c.cy() - ih / 2.0).round(), iw, ih), None, 1.0, false);
                    }
                    let tx = c.right() + 14.0 * k;
                    let (name, when, open) = match &it.film {
                        None => (t("Screenshot"), ago(it.at), (0xE70F, t("Edit"))),
                        Some((_, s)) => (t("Recording"), format!("{} · {}", crate::recbar::clock(*s as u64), ago(it.at)), (0xE768, t("Play"))),
                    };
                    g.text(name, r(tx, q.y + 14.0 * k, 160.0 * k, 20.0 * k), 13.0 * k, SEMI, INK, Al::L);
                    g.text(&when, r(tx, q.y + 35.0 * k, 160.0 * k, 18.0 * k), 11.5 * k, REG, DIM, Al::L);
                    let mut x = q.right() - 40.0 * k;
                    for (n, ic, tip) in [(3u32, 0xE74D, t("Remove")), (2, 0xE8C8, t("Copy")), (1, open.0, open.1)] {
                        if self.ui.icon_btn(id + n, r(x, q.cy() - 16.0 * k, 32.0 * k, 32.0 * k), ic, tip, false, true) {
                            act = Some((i, n));
                        }
                        x -= 35.0 * k;
                    }
                }
                self.ui.g().unclip();
                let shut = self.ui.icon_btn(1, r(wd - 44.0 * k, 11.0 * k, 32.0 * k, 32.0 * k), 0xE711, t("Close"), false, true);
                let wipe = self.ui.btn(2, r(wd - 164.0 * k, 13.0 * k, 112.0 * k, 28.0 * k), t("Clear history"), false, !self.items.is_empty());
                self.ui.finish();
                self.ui.present(h);
                if shut {
                    close(h);
                } else if wipe {
                    self.busy = true;
                    let ok = unsafe {
                        MessageBoxW(Some(h), &windows::core::HSTRING::from(t("Remove all recent captures?")), windows::core::w!("Enstantane"), MB_OKCANCEL | MB_ICONQUESTION) == IDOK
                    };
                    self.busy = false;
                    if ok {
                        self.items.drain(..).for_each(|i| drop_item(&i.0));
                    }
                    redraw(h);
                } else if let Some((i, a)) = act {
                    let film = self.items[i].0.film.as_ref().map(|f| f.0.clone());
                    match a {
                        3 => {
                            drop_item(&self.items.remove(i).0);
                            redraw(h);
                        }
                        _ if film.as_ref().is_some_and(|p| !p.exists()) => {
                            drop_item(&self.items.remove(i).0);
                            redraw(h);
                            crate::preview::toast(t("The file is gone"), None);
                        }
                        2 if film.is_some() => {
                            if out::copy_file(h, &film.unwrap()) {
                                crate::preview::toast(t("Recording copied"), None);
                            }
                            close(h);
                        }
                        _ if film.is_some() => {
                            close(h);
                            out::open(&film.unwrap().to_string_lossy());
                        }
                        2 => {
                            if let Some(s) = load(&self.items[i].0) {
                                if out::copy_image(h, &s.img, s.scale) {
                                    crate::preview::toast(t("Screenshot copied"), None);
                                }
                            }
                            close(h);
                        }
                        _ => {
                            let s = load(&self.items[i].0);
                            close(h);
                            match s {
                                Some(s) if a == 1 => crate::edit::open(s),
                                Some(s) => {
                                    crate::preview::open(s, None, 12);
                                }
                                None => crate::preview::toast(t("The file is gone"), None),
                            }
                        }
                    }
                }
            }
            WM_MOUSEWHEEL => {
                self.scroll -= (w.0 >> 16) as i16 as f32 * 0.65 * self.ui.k;
                redraw(h);
            }
            WM_KEYDOWN if w.0 as u16 == VK_ESCAPE.0 => close(h),
            WM_ACTIVATE if w.0 & 0xffff == 0 && !self.busy => unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            WM_DESTROY => app::hist_closed(),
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
