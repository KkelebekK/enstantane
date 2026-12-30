//! Off-screen checks. Pictures land in target/shots so a human can look at them.
use crate::gfx::*;
use crate::img::Img;
use crate::marks::*;
use crate::{cfg, edit, ocr};
use std::sync::Arc;

/// The clipboard test moves the whole process to a private window station for a moment.
static STATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn com() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
}
fn shot(name: &str, i: &Img) {
    let _ = std::fs::create_dir_all("target/shots");
    std::fs::write(format!("target/shots/{name}.png"), i.png(1.0, true)).unwrap();
}
/// A made-up app window to annotate.
pub fn page(w: i32, h: i32) -> Img {
    let g = Gfx::new(w, h);
    g.begin();
    let (wf, hf) = (w as f32, h as f32);
    g.clear(C(0xF6F7F9, 1.0));
    g.fill(r(0.0, 0.0, 230.0, hf), C(0x1F2430, 1.0));
    g.text("Northwind", r(26.0, 22.0, 190.0, 30.0), 20.0, SEMI, C(0xFFFFFF, 1.0), Al::L);
    for (i, s) in ["Overview", "Orders", "Customers", "Invoices", "Reports", "Settings"].iter().enumerate() {
        let y = 86.0 + i as f32 * 42.0;
        if i == 1 {
            g.fill_rr(r(14.0, y - 4.0, 202.0, 36.0), 8.0, C(0x3E5BE0, 1.0));
        }
        g.text(s, r(30.0, y, 180.0, 28.0), 15.0, REG, C(0xD6DAE6, 1.0), Al::L);
    }
    g.text("Orders this week", r(264.0, 26.0, 500.0, 40.0), 28.0, SEMI, C(0x1B1F29, 1.0), Al::L);
    g.text("Updated two minutes ago", r(264.0, 66.0, 500.0, 24.0), 14.0, REG, C(0x6B7280, 1.0), Al::L);
    for (i, (n, v, c)) in [("Revenue", "$48,210", 0x33C759u32), ("Orders", "1,284", 0x0A85FF), ("Refunds", "17", 0xF54236)].iter().enumerate() {
        let q = r(264.0 + i as f32 * 252.0, 108.0, 232.0, 104.0);
        g.fill_rr(q, 12.0, C(0xFFFFFF, 1.0));
        g.fill_rr(r(q.x, q.y + 18.0, 4.0, 68.0), 2.0, C(*c, 1.0));
        g.text(n, r(q.x + 20.0, q.y + 16.0, 180.0, 22.0), 14.0, REG, C(0x6B7280, 1.0), Al::L);
        g.text(v, r(q.x + 20.0, q.y + 42.0, 190.0, 42.0), 30.0, SEMI, C(0x1B1F29, 1.0), Al::L);
    }
    for i in 0..((h - 240) / 46) {
        let y = 236.0 + i as f32 * 46.0;
        g.fill(r(264.0, y, wf - 290.0, 44.0), C(if i % 2 == 0 { 0xFFFFFF } else { 0xF0F2F6 }, 1.0));
        g.text(&format!("#{}", 10482 + i * 7), r(280.0, y, 90.0, 44.0), 15.0, SEMI, C(0x3E5BE0, 1.0), Al::L);
        let who = ["Ada Lovelace", "Alan Turing", "Grace Hopper", "Emmy Noether", "Cahit Arf"][i as usize % 5];
        g.text(who, r(380.0, y, 220.0, 44.0), 15.0, REG, C(0x1B1F29, 1.0), Al::L);
        g.text(&format!("customer{}@example.com", 10 + i), r(600.0, y, 260.0, 44.0), 15.0, REG, C(0x4B5563, 1.0), Al::L);
        g.text(&format!("${}.{:02}", 120 + i * 37 % 400, i * 13 % 100), r(wf - 150.0, y, 100.0, 44.0), 15.0, SEMI, C(0x1B1F29, 1.0), Al::R);
    }
    g.end();
    let i = g.to_img();
    i
}
fn mark(id: u32, kind: Kind, a: P, b: P, color: u8) -> Mark {
    Mark { id, kind, a, b, color, width: 5.0 }
}
fn marks() -> Vec<Mark> {
    vec![
        mark(1, Kind::Blur { style: 0, level: 2, text: false }, (596.0, 238.0), (860.0, 420.0), 0),
        mark(2, Kind::Rect, (770.0, 100.0), (1006.0, 220.0), 0),
        mark(3, Kind::Arrow { style: 0, seed: 7 }, (690.0, 330.0), (800.0, 214.0), 0),
        Mark { width: 34.0, ..mark(4, Kind::Num(1), (264.0, 108.0), (264.0, 108.0), 0) },
        mark(5, Kind::High, (264.0, 82.0), (430.0, 76.0), 2),
        mark(6, Kind::Text { s: "Why did these go up?".into(), size: 26.0 }, (470.0, 440.0), (740.0, 480.0), 0),
        mark(7, Kind::Sticker(3), (900.0, 420.0), (970.0, 490.0), 0),
        mark(8, Kind::Pen(vec![(290.0, 520.0), (320.0, 500.0), (350.0, 530.0), (380.0, 500.0), (410.0, 530.0)]), (290.0, 500.0), (410.0, 530.0), 9),
        mark(9, Kind::Ellipse, (270.0, 326.0), (370.0, 372.0), 4),
    ]
}

#[test]
fn editor_pictures() {
    com();
    let p = Arc::new(page(1040, 640));
    shot("page", &p);
    let mut c = cfg::Cfg::default();
    shot("ed-arrow", &edit::demo(p.clone(), c.clone(), marks(), 1, 1280, 800, 1.0, 0));
    for (i, n) in [(0, "select"), (2, "blur"), (3, "crop"), (4, "text"), (5, "sticker"), (13, "spot"), (14, "expand")] {
        shot(&format!("ed-{n}"), &edit::demo(p.clone(), c.clone(), marks(), i, 1280, 800, 1.0, 0));
    }
    c.back = cfg::Back { kind: 2, a: 0x3378F5, b: 0x73D4FA, path: String::new() };
    c.wm = 1;
    c.wm_text = "northwind.example".into();
    shot("ed-back", &edit::demo(p.clone(), c.clone(), marks(), 1, 1280, 800, 1.0, 1));
    shot("ed-water", &edit::demo(p.clone(), c.clone(), marks(), 1, 1280, 800, 1.0, 2));
    // README picture
    let mut m = marks();
    m.truncate(4);
    m.push(mark(6, Kind::Text { s: "Why did these go up?".into(), size: 26.0 }, (560.0, 330.0), (740.0, 480.0), 0));
    m.insert(0, mark(5, Kind::High, (262.0, 68.0), (430.0, 90.0), 2));
    let mut d = c.clone();
    d.wm = 0;
    d.corners = 0.12;
    shot("readme-editor", &edit::demo(p.clone(), d, m, 1, 1500, 960, 1.0, 0));
    shot("ed-150", &edit::demo(p.clone(), c.clone(), marks(), 1, 1500, 1000, 1.5, 0));
    let t = std::time::Instant::now();
    let f = flatten(&p, &marks(), &Cache::default(), &mut DecoCache::default(), &c, 1.0, true);
    eprintln!("flatten {:?}", t.elapsed());
    shot("flat", &f);
}

#[test]
fn reads_text() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let p = page(1040, 640);
    let t = std::time::Instant::now();
    let w = ocr::words(&p);
    eprintln!("ocr {:?}", t.elapsed());
    let s = ocr::join(&w, false);
    eprintln!("{s}");
    for x in ["Northwind", "Orders this week", "Ada Lovelace", "Settings"] {
        assert!(s.contains(x), "missing {x}");
    }
    // Small text far below the engine's comfortable size
    let small = p.crop(&crate::sys::rc(264, 0, 900, 330));
    assert!(ocr::join(&ocr::words(&small), true).contains("Updated two minutes ago"));
}

#[test]
fn png_round_trip() {
    com();
    let p = page(700, 400);
    for fast in [true, false] {
        let t = std::time::Instant::now();
        let d = p.png(1.5, fast);
        eprintln!("png fast={fast} {} KB {:?}", d.len() / 1024, t.elapsed());
        let (q, s) = Img::decode(&d, 0).unwrap();
        assert!(q.px == p.px && (s - 1.5).abs() < 0.02, "scale {s}");
    }
}

#[test]
fn settings_round_trip() {
    let mut c = cfg::Cfg::default();
    c.name = "a=b %#".into();
    c.back = cfg::Back { kind: 3, a: 1, b: 2, path: r"C:\x;y.png".into() };
    let d = cfg::Cfg::from_text(&c.to_text());
    assert!(d.name == c.name && d.back == c.back && d.keys == c.keys);
}

/// The stand-in desktop for `--features fake-screen` builds.
#[test]
#[ignore]
fn make_fake() {
    com();
    let (w, h) = (4480, 5200);
    let mut big = Img::new(w, h);
    let p = page(2560, h);
    let q = Img::load(std::path::Path::new("target/qr.png"), 0).ok();
    for y in 0..h {
        for x in 0..w {
            let v = if x < 1920 { 0xff30_3a50 + ((y / 90 + x / 90) % 2 * 0x101010) as u32 } else { p.at(x - 1920, y) };
            big.px[(y * w + x) as usize] = v;
        }
    }
    if let Some((q, _)) = q {
        for y in 0..q.h {
            for x in 0..q.w {
                big.px[((y + 700) * w + x + 3300) as usize] = q.at(x, y);
            }
        }
    }
    std::fs::write("target/fake.png", big.png(1.0, true)).unwrap();
}

/// Uses a private window station, so the real clipboard is never touched.
#[test]
fn clipboard_round_trip() {
    let _one = STATION.lock();
    std::thread::spawn(clipboard_inner).join().unwrap(); // a fresh thread may still change desktops
    unsafe {
        use windows::Win32::System::StationsAndDesktops::*;
        SetProcessWindowStation(OpenWindowStationW(windows::core::w!("WinSta0"), false, 0x37F).expect("open")).expect("back");
    }
}
fn clipboard_inner() {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::Win32::System::StationsAndDesktops::*;
    unsafe {
        let ws = CreateWindowStationW(PCWSTR::null(), 0, 0x37F, None).expect("station");
        SetProcessWindowStation(ws).expect("set station");
        let d = CreateDesktopW(windows::core::w!("t"), None, None, DESKTOP_CONTROL_FLAGS(0), 0x1FF, None).expect("desktop");
        SetThreadDesktop(d).expect("set desktop");
    }
    com();
    crate::sys::register_classes();
    struct Nop;
    impl crate::sys::Win for Nop {
        fn msg(&mut self, _: HWND, _: u32, _: WPARAM, _: LPARAM) -> Option<isize> {
            None
        }
    }
    let own = crate::sys::create(crate::sys::Spec { title: "", style: WS_POPUP, ex: WINDOW_EX_STYLE(0), rect: crate::sys::rc(0, 0, 1, 1), owner: None }, Box::new(Nop));
    let p = page(320, 200);
    cfg::poke(|c| c.image_only = true);
    unsafe {
        use windows::Win32::System::DataExchange::*;
        if OpenClipboard(Some(own)).is_err() {
            eprintln!("SKIPPED: Windows refuses clipboard access while the session is locked");
            return;
        }
        let _ = CloseClipboard();
    }
    assert!(crate::out::copy_image(own, &p, 1.25), "copy");
    let (q, s) = crate::out::clipboard_image().expect("image");
    assert!(q.px == p.px && (s - 1.25).abs() < 0.02);
    assert!(crate::out::copy_text(own, "ığüş\nİ"));
    assert_eq!(crate::out::clipboard_text().as_deref(), Some("ığüş\r\nİ"));
}

#[test]
fn reads_qr() {
    com();
    let Ok((q, _)) = Img::load(std::path::Path::new("res/qr-test.png"), 0) else { panic!("res/qr-test.png") };
    assert_eq!(ocr::qr(&q), ["https://example.com/orders?id=42"]);
    // ... and inside a busy page, at a third of the size
    let mut p = page(1040, 640);
    let q = q.resize(q.w / 2, q.h / 2);
    for y in 0..q.h {
        for x in 0..q.w {
            p.px[((y + 400) * p.w + x + 600) as usize] = q.at(x, y);
        }
    }
    let t = std::time::Instant::now();
    assert_eq!(ocr::qr(&p), ["https://example.com/orders?id=42"]);
    eprintln!("qr {:?}", t.elapsed());
}

/// Grabs the real screen (nothing is written to disk). Meaningless on a locked session.
#[test]
fn grabs_the_screen() {
    let _one = STATION.lock();
    use crate::{cap, sys};
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let q = sys::virtual_screen();
    for _ in 0..3 {
        let t = std::time::Instant::now();
        let i = cap::screen(&q, false).expect("capture");
        let lit = i.px.iter().filter(|p| **p & 0xffffff != 0).count() * 100 / i.px.len();
        eprintln!("screen {}x{} {:?}, {lit}% lit, {} windows", i.w, i.h, t.elapsed(), cap::targets(true).len());
    }
}

/// A page of distinct rows, wide enough for the matcher.
fn tall(w: usize, h: usize) -> Vec<u32> {
    let mut s = 7u32;
    let mut v = vec![0xffff_ffffu32; w * h];
    for y in 0..h {
        for x in 0..w {
            if (y / 9) % 2 == 0 {
                if x % 6 == 0 {
                    s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                }
                v[y * w + x] = 0xff00_0000 | (s >> 24) * 0x010101;
            }
        }
    }
    v
}

#[test]
fn stitching_survives_animation_and_scrolling_back() {
    use crate::scroll::{Step, Stitch};
    let (w, h) = (480usize, 300usize);
    let page = tall(w, 1200);
    let view = |y: usize| page[y * w..(y + h) * w].to_vec();
    // a banner plays while the page stands still
    let film = |n: usize| {
        let mut v = view(0);
        for y in 80..160 {
            for x in 60..200 {
                v[y * w + x] = 0xff00_0000 | ((x * 7 + y * 13 + n * 91) as u32 & 255) * 0x010101;
            }
        }
        v
    };
    let mut s = Stitch::new(&film(0), w, h);
    for n in 1..6 {
        assert_eq!(s.push(&film(n)), Step::Same);
    }
    // to the end, back up a little, done: every row must match the page
    let mut s = Stitch::new(&view(0), w, h);
    for y in (60..=900).step_by(60).chain([880, 840]) {
        assert!(matches!(s.push(&view(y)), Step::Moved(_)), "at {y}");
    }
    let i = s.finish();
    assert_eq!((i.w, i.h), (w as i32, 1200));
    assert!(i.px == page);
}

#[test]
fn blur_never_brings_covered_things_back() {
    com();
    let base = page(1040, 640);
    let c = cfg::Cfg { wm: 0, ..Default::default() };
    let out = |ms: &[Mark], words: Option<Vec<ocr::Word>>| {
        let mut cache = Cache::default();
        cache.words = words.map(Arc::new);
        flatten(&base, ms, &cache, &mut Default::default(), &c, 1.0, false)
    };
    // a solid red block over the big number, then a wide blur over the block
    for style in 0..3 {
        let ms = [
            mark(1, Kind::Solid, (270.0, 110.0), (490.0, 210.0), 0),
            mark(2, Kind::Blur { style, level: 2, text: false }, (290.0, 130.0), (470.0, 190.0), 0),
        ];
        let i = out(&ms, None);
        for (x, y) in [(300, 140), (330, 165), (380, 160), (460, 185)] {
            let p = i.at(x, y);
            assert!((p >> 16 & 255) > (p >> 8 & 255) + 90, "style {style}: {p:08x} at {x},{y}");
        }
    }
    // "text only" with nothing recognised covers the whole area
    let ms = [mark(1, Kind::Blur { style: 0, level: 2, text: true }, (264.0, 26.0), (560.0, 70.0), 0)];
    let i = out(&ms, Some(vec![]));
    let same = (266..558).step_by(3).filter(|x| i.at(*x, 46) == base.at(*x, 46)).count();
    assert!(same < 15, "{same} pixels left");
}

#[test]
fn long_pictures_open_at_full_size() {
    com();
    let i = Img::new(900, 20000);
    let p = i.png(1.0, true);
    let (o, _) = Img::decode(&p, crate::img::OPEN).unwrap();
    assert_eq!((o.w, o.h), (900, 20000));
}

#[test]
fn highlighter_shows_on_everything() {
    com();
    let c = cfg::Cfg { wm: 0, ..Default::default() };
    // greys from black to white, some colours, and a half dark, half light picture
    let grey = (0..=15u32).map(|v| v * 17 * 0x010101);
    for bg in grey.chain([0x1E1E2E, 0x0D47A1, 0x7A1F1F, 0x2E7D32, 0x8899AA]) {
        let mut base = Img::new(80, 40);
        for (i, p) in base.px.iter_mut().enumerate() {
            *p = 0xFF000000 | if i % 80 < 40 { bg } else { bg ^ 0xFFFFFF };
        }
        for color in 0..6u8 {
            let m = [mark(1, Kind::High, (10.0, 10.0), (70.0, 30.0), color)];
            let i = flatten(&base, &m, &Cache::default(), &mut Default::default(), &c, 1.0, false);
            for x in [20, 60] {
                let (p, q) = (i.at(x, 20), base.at(x, 20));
                let d: u32 = [0, 8, 16].iter().map(|s| (p >> s & 255).abs_diff(q >> s & 255)).sum();
                assert!(d > 40, "colour {color} at {x}: {q:08x} -> {p:08x}");
            }
        }
    }
}
