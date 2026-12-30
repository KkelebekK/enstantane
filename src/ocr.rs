//! Text recognition (built into Windows, offline) and QR codes.
use crate::gfx::{r, R};
use crate::img::Img;
use crate::sys::*;
use windows::core::Interface;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

#[derive(Clone, Debug)]
pub struct Word {
    pub s: String,
    pub q: R,
    pub line: u32,
}

fn cjk(c: char) -> bool {
    matches!(c as u32, 0x3000..=0x30ff | 0x3400..=0x9fff | 0xf900..=0xfaff | 0xff00..=0xffef)
}

fn run(eng: &OcrEngine, i: &Img) -> windows::core::Result<Vec<Vec<Word>>> {
    let w = DataWriter::new()?;
    w.WriteBytes(i.bytes())?;
    let b = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(&w.DetachBuffer()?, BitmapPixelFormat::Bgra8, i.w, i.h, BitmapAlphaMode::Premultiplied)?;
    let res = eng.RecognizeAsync(&b)?.join()?;
    let mut out = vec![];
    for (n, l) in res.Lines()?.into_iter().enumerate() {
        let mut ws = vec![];
        for w in l.Words()? {
            let q = w.BoundingRect()?;
            ws.push(Word { s: w.Text()?.to_string_lossy(), q: r(q.X, q.Y, q.Width, q.Height), line: n as u32 });
        }
        if !ws.is_empty() {
            out.push(ws);
        }
    }
    Ok(out)
}

/// Words with pixel boxes, top to bottom. Blocking: call from a worker thread.
pub fn words(img: &Img) -> Vec<Word> {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    if img.w < 3 || img.h < 3 {
        return vec![];
    }
    let mut engines: Vec<OcrEngine> = vec![];
    if let Ok(e) = OcrEngine::TryCreateFromUserProfileLanguages() {
        engines.push(e);
    }
    if engines.is_empty() {
        if let Ok(ls) = OcrEngine::AvailableRecognizerLanguages() {
            for l in ls {
                if let Ok(e) = OcrEngine::TryCreateFromLanguage(&l) {
                    engines.push(e);
                    break;
                }
            }
        }
    }
    let Some(eng) = engines.first() else { return vec![] };
    // The engine likes ~20 px or taller glyphs, so small captures are doubled; it also has a size cap.
    let max = OcrEngine::MaxImageDimension().unwrap_or(2600) as i32;
    let long = img.w.max(img.h);
    let k = if long * 2 <= max.min(3200) { 2.0 } else { 1.0f32 };
    let mut all: Vec<Vec<Word>> = vec![];
    if img.w > max {
        let k = max as f32 / img.w as f32;
        let s = img.resize(max, (img.h as f32 * k) as i32);
        all = bands(eng, &s, max, k);
    } else if k > 1.0 {
        // A margin helps with tight crops.
        let pad = 24;
        let s = img.resize(img.w * 2, img.h * 2);
        let bg = s.px[0] | 0xff00_0000;
        let mut p = Img { w: s.w + 2 * pad, h: s.h + 2 * pad, px: vec![bg; ((s.w + 2 * pad) * (s.h + 2 * pad)) as usize] };
        for y in 0..s.h {
            let o = ((y + pad) * p.w + pad) as usize;
            p.px[o..o + s.w as usize].copy_from_slice(s.row(y));
        }
        if let Ok(mut v) = run(eng, &p) {
            for w in v.iter_mut().flatten() {
                w.q = r((w.q.x - pad as f32) / 2.0, (w.q.y - pad as f32) / 2.0, w.q.w / 2.0, w.q.h / 2.0);
            }
            all = v;
        }
    } else {
        all = bands(eng, img, max, 1.0);
    }
    // Reading order: rows first, then left to right.
    let mid = |l: &Vec<Word>| l.iter().map(|w| w.q.cy()).sum::<f32>() / l.len() as f32;
    let tall = |l: &Vec<Word>| l.iter().map(|w| w.q.h).fold(0.0, f32::max);
    all.sort_by(|a, b| mid(a).total_cmp(&mid(b)));
    let mut i = 0;
    while i < all.len() {
        let (m, h) = (mid(&all[i]), tall(&all[i]));
        let mut j = i + 1;
        while j < all.len() && mid(&all[j]) - m < h * 0.5 {
            j += 1;
        }
        all[i..j].sort_by(|a, b| a[0].q.x.total_cmp(&b[0].q.x));
        i = j;
    }
    all.into_iter()
        .enumerate()
        .flat_map(|(n, l)| {
            l.into_iter().map(move |mut w| {
                w.line = n as u32;
                w
            })
        })
        .collect()
}

/// Tall images in overlapping horizontal slices; seam duplicates dropped.
fn bands(eng: &OcrEngine, i: &Img, max: i32, k: f32) -> Vec<Vec<Word>> {
    let step = max.min(4096);
    let over = 128.min(step / 4);
    let mut out: Vec<Vec<Word>> = vec![];
    let mut y = 0;
    loop {
        let e = (y + step).min(i.h);
        let part = if y == 0 && e == i.h { run(eng, i) } else { run(eng, &i.crop(&rc(0, y, i.w, e))) };
        for mut l in part.unwrap_or_default() {
            for w in &mut l {
                w.q.y += y as f32;
            }
            let dup = |o: &Vec<Word>| (o[0].q.cy() - l[0].q.cy()).abs() < l[0].q.h * 0.5 && (o[0].q.x - l[0].q.x).abs() < l[0].q.h;
            if !out.iter().rev().take(12).any(dup) {
                out.push(l);
            }
        }
        if e == i.h {
            break;
        }
        y = e - over;
    }
    for w in out.iter_mut().flatten() {
        w.q = r(w.q.x / k, w.q.y / k, w.q.w / k, w.q.h / k);
    }
    out
}

pub fn join(ws: &[Word], one_line: bool) -> String {
    let mut s = String::new();
    let mut last: Option<&Word> = None;
    for w in ws {
        if let Some(p) = last {
            let glue = s.chars().last().is_some_and(cjk) && w.s.chars().next().is_some_and(cjk);
            if p.line != w.line && !one_line {
                s.push('\n');
            } else if !glue {
                s.push(' ');
            }
        }
        s += &w.s;
        last = Some(w);
    }
    s
}

/// Payloads of every QR code found.
pub fn qr(img: &Img) -> Vec<String> {
    // The decoder has assertions that odd pictures can trip; that must not take the app down.
    std::panic::catch_unwind(|| qr_inner(img)).unwrap_or_default()
}
fn qr_inner(img: &Img) -> Vec<String> {
    let scan = |i: &Img| -> Vec<String> {
        let gray = |x: usize, y: usize| {
            let p = i.px[y * i.w as usize + x];
            (((p >> 16 & 255) * 77 + (p >> 8 & 255) * 150 + (p & 255) * 29) >> 8) as u8
        };
        let mut m = rqrr::PreparedImage::prepare_from_greyscale(i.w as usize, i.h as usize, gray);
        let mut v: Vec<String> = m.detect_grids().iter().filter_map(|g| g.decode().ok()).map(|d| d.1).collect();
        v.dedup();
        v
    };
    if img.w < 21 || img.h < 21 {
        return vec![];
    }
    let v = scan(img);
    if !v.is_empty() {
        return v;
    }
    // Second try at another size: tiny codes up, huge ones down.
    let long = img.w.max(img.h);
    if long < 500 {
        scan(&img.resize(img.w * 3, img.h * 3))
    } else if long > 1600 {
        scan(&img.thumb(1200, 1200))
    } else {
        vec![]
    }
}

pub fn is_url(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("http://")) && !s.contains(char::is_whitespace)
}

#[allow(dead_code)]
pub fn languages() -> Vec<String> {
    let mut v = vec![];
    if let Ok(ls) = OcrEngine::AvailableRecognizerLanguages() {
        for l in ls {
            let l: Language = l.cast().unwrap_or(l);
            v.push(l.LanguageTag().map(|t| t.to_string_lossy()).unwrap_or_default());
        }
    }
    v
}
