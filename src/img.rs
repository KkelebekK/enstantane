//! Pixel buffers: premultiplied BGRA, row-major, no padding.
use crate::gfx::wic;
use crate::sys::*;
use std::path::Path;
use windows::core::{Result, GUID, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;

#[derive(Clone)]
pub struct Img {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

fn unpremul(c: u32) -> [u8; 4] {
    let a = c >> 24;
    let f = |s: u32| if a == 0 { 0 } else { ((((c >> s) & 255) * 255 + a / 2) / a).min(255) as u8 };
    [f(16), f(8), f(0), a as u8]
}

/// For files people open: keep long captures sharp, only cap the total area.
pub const OPEN: i32 = -1;
const MAX_PX: f64 = 60e6;

impl Img {
    pub fn new(w: i32, h: i32) -> Img {
        Img { w, h, px: vec![0; (w.max(0) as usize) * (h.max(0) as usize)] }
    }
    pub fn row(&self, y: i32) -> &[u32] {
        let i = y as usize * self.w as usize;
        &self.px[i..i + self.w as usize]
    }
    pub fn at(&self, x: i32, y: i32) -> u32 {
        self.px[(y.clamp(0, self.h - 1) * self.w + x.clamp(0, self.w - 1)) as usize]
    }
    pub fn rect(&self) -> RECT {
        rc(0, 0, self.w, self.h)
    }
    pub fn crop(&self, r: &RECT) -> Img {
        let r = inter(r, &self.rect());
        let mut o = Vec::with_capacity((rw(&r) * rh(&r)) as usize);
        for y in r.top..r.bottom {
            o.extend_from_slice(&self.row(y)[r.left as usize..r.right as usize]);
        }
        Img { w: rw(&r), h: rh(&r), px: o }
    }
    pub fn opaque(&self) -> bool {
        self.px.iter().all(|p| p >> 24 == 255)
    }
    pub fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.px.as_ptr() as *const u8, self.px.len() * 4) }
    }

    /// Area-average resize (good for shrinking, bilinear-ish when growing).
    pub fn resize(&self, w: i32, h: i32) -> Img {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) == (self.w, self.h) {
            return self.clone();
        }
        // Horizontal pass into 16.8 accumulators, then vertical. Weights are 8-bit fixed point.
        let spans = |src: i32, dst: i32| -> Vec<(usize, Vec<u32>)> {
            let k = src as f64 / dst as f64;
            (0..dst)
                .map(|i| {
                    let (a, b) = if k >= 1.0 {
                        (i as f64 * k, (i + 1) as f64 * k)
                    } else {
                        let c = (i as f64 + 0.5) * k;
                        (c - 0.5, c + 0.5)
                    };
                    let (a, b) = (a.max(0.0), b.min(src as f64));
                    let s = a.floor() as usize;
                    let e = (b.ceil() as usize).clamp(s + 1, src as usize);
                    let mut ws: Vec<u32> = (s..e)
                        .map(|p| ((b.min(p as f64 + 1.0) - a.max(p as f64)).max(0.0) / (b - a) * 65536.0) as u32)
                        .collect();
                    let sum: u32 = ws.iter().sum();
                    let m = ws.len() / 2;
                    ws[m] += 65536 - sum.min(65536);
                    (s, ws)
                })
                .collect()
        };
        let (hx, vy) = (spans(self.w, w), spans(self.h, h));
        let mut out = Img::new(w, h);
        let mut acc = vec![[0u32; 4]; w as usize];
        let mut line = vec![[0u32; 4]; w as usize];
        for (y, (sy, wy)) in vy.iter().enumerate() {
            acc.iter_mut().for_each(|a| *a = [0; 4]);
            for (j, &wv) in wy.iter().enumerate() {
                let src = self.row((sy + j) as i32);
                for (o, (sx, wx)) in line.iter_mut().zip(&hx) {
                    let mut c = [0u32; 4];
                    for (i, &wh) in wx.iter().enumerate() {
                        let p = src[sx + i];
                        c[0] += (p & 255) * wh;
                        c[1] += (p >> 8 & 255) * wh;
                        c[2] += (p >> 16 & 255) * wh;
                        c[3] += (p >> 24) * wh;
                    }
                    *o = [c[0] >> 8, c[1] >> 8, c[2] >> 8, c[3] >> 8]; // 8.8
                }
                for (a, l) in acc.iter_mut().zip(&line) {
                    for k in 0..4 {
                        a[k] += (l[k] as u64 * wv as u64 >> 8) as u32; // 8.16
                    }
                }
            }
            let o = &mut out.px[y * w as usize..(y + 1) * w as usize];
            for (d, a) in o.iter_mut().zip(&acc) {
                let f = |v: u32| ((v + 32768) >> 16).min(255);
                *d = f(a[0]) | f(a[1]) << 8 | f(a[2]) << 16 | f(a[3]) << 24;
            }
        }
        out
    }

    /// Fit into a box, never enlarging.
    pub fn thumb(&self, mw: i32, mh: i32) -> Img {
        let k = (mw as f32 / self.w as f32).min(mh as f32 / self.h as f32).min(1.0);
        self.resize((self.w as f32 * k).round() as i32, (self.h as f32 * k).round() as i32)
    }

    /// Cut anti-aliased round corners of radius `r` into the alpha channel.
    pub fn round_corners(&mut self, r: f32) {
        let n = r.ceil() as i32;
        if n <= 0 || self.w < 2 * n || self.h < 2 * n {
            return;
        }
        for y in 0..n {
            for x in 0..n {
                let (dx, dy) = (r - x as f32 - 0.5, r - y as f32 - 0.5);
                let c = (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
                if c >= 1.0 || dx < 0.0 || dy < 0.0 {
                    continue;
                }
                let k = (c * 256.0) as u32;
                for (px, py) in [(x, y), (self.w - 1 - x, y), (x, self.h - 1 - y), (self.w - 1 - x, self.h - 1 - y)] {
                    let p = &mut self.px[(py * self.w + px) as usize];
                    *p = scale_px(*p, k);
                }
            }
        }
    }

    // ---- files ----

    pub fn png(&self, scale: f32, fast: bool) -> Vec<u8> {
        let opaque = self.opaque();
        let mut out = Vec::with_capacity(self.px.len() / 2);
        let mut e = png::Encoder::new(&mut out, self.w as u32, self.h as u32);
        e.set_color(if opaque { png::ColorType::Rgb } else { png::ColorType::Rgba });
        e.set_depth(png::BitDepth::Eight);
        e.set_compression(if fast { png::Compression::Fastest } else { png::Compression::Balanced });
        if !fast {
            e.set_filter(png::Filter::Adaptive);
        }
        let ppm = (96.0 * scale / 0.0254).round() as u32;
        e.set_pixel_dims(Some(png::PixelDimensions { xppu: ppm, yppu: ppm, unit: png::Unit::Meter }));
        if let Ok(mut wr) = e.write_header() {
            let mut buf: Vec<u8> = Vec::with_capacity(self.px.len() * if opaque { 3 } else { 4 });
            if opaque {
                for p in &self.px {
                    buf.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
                }
            } else {
                for p in &self.px {
                    buf.extend_from_slice(&unpremul(*p));
                }
            }
            let _ = wr.write_image_data(&buf);
        }
        out
    }

    pub fn jpeg(&self, path: &Path, quality: f32) -> Result<()> {
        unsafe {
            let f = wic();
            let st = f.CreateStream()?;
            st.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
            let enc = f.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
            enc.Initialize(&st, WICBitmapEncoderNoCache)?;
            let (mut fr, mut bag) = (None, None);
            enc.CreateNewFrame(&mut fr, &mut bag)?;
            let fr = fr.unwrap();
            if let Some(bag) = &bag {
                use windows::Win32::System::Com::StructuredStorage::PROPBAG2;
                use windows::Win32::System::Variant::VARIANT;
                let mut name = wide("ImageQuality");
                let p = PROPBAG2 { pstrName: windows::core::PWSTR(name.as_mut_ptr()), ..Default::default() };
                let _ = bag.Write(1, &p, &VARIANT::from(quality));
            }
            fr.Initialize(bag.as_ref())?;
            fr.SetSize(self.w as u32, self.h as u32)?;
            let mut fmt: GUID = GUID_WICPixelFormat24bppBGR;
            fr.SetPixelFormat(&mut fmt)?;
            let stride = (self.w as usize * 3).div_ceil(4) * 4;
            let mut row = vec![0u8; stride];
            for y in 0..self.h {
                for (d, p) in row.chunks_exact_mut(3).zip(self.row(y)) {
                    let inv = 255 - (p >> 24); // flatten onto white
                    d[0] = ((p & 255) + inv).min(255) as u8;
                    d[1] = ((p >> 8 & 255) + inv).min(255) as u8;
                    d[2] = ((p >> 16 & 255) + inv).min(255) as u8;
                }
                fr.WritePixels(1, stride as u32, &row)?;
            }
            fr.Commit()?;
            enc.Commit()
        }
    }

    /// Decode any WIC-supported file. `max` caps the longest side (0 = no cap, `OPEN` = by area). Also returns the source DPI scale.
    pub fn load(path: &Path, max: i32) -> Result<(Img, f32)> {
        unsafe {
            let d = wic().CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            Img::from_decoder(&d, max)
        }
    }
    pub fn decode(data: &[u8], max: i32) -> Result<(Img, f32)> {
        unsafe {
            let st = wic().CreateStream()?;
            st.InitializeFromMemory(data)?;
            let d = wic().CreateDecoderFromStream(&st, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            Img::from_decoder(&d, max)
        }
    }
    unsafe fn from_decoder(d: &IWICBitmapDecoder, max: i32) -> Result<(Img, f32)> {
        unsafe {
            let fr = d.GetFrame(0)?;
            let (mut w, mut h) = (0, 0);
            fr.GetSize(&mut w, &mut h)?;
            let (mut dx, mut dy) = (96.0, 96.0);
            let _ = fr.GetResolution(&mut dx, &mut dy);
            let mut src: IWICBitmapSource = fr.into();
            let k = if max > 0 { max as f64 / w.max(h) as f64 } else if max < 0 { (MAX_PX / (w as f64 * h as f64)).sqrt() } else { 1.0 };
            if k < 1.0 {
                (w, h) = (((w as f64 * k) as u32).max(1), ((h as f64 * k) as u32).max(1));
                let s = wic().CreateBitmapScaler()?;
                s.Initialize(&src, w, h, WICBitmapInterpolationModeFant)?;
                src = s.into();
            }
            let c = wic().CreateFormatConverter()?;
            c.Initialize(&src, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let mut i = Img::new(w as i32, h as i32);
            let n = i.px.len() * 4;
            c.CopyPixels(std::ptr::null(), w * 4, std::slice::from_raw_parts_mut(i.px.as_mut_ptr() as *mut u8, n))?;
            let s = (dx / 96.0) as f32;
            Ok((i, if (1.0..=4.0).contains(&s) { s } else { 1.0 }))
        }
    }
}

/// Multiply a premultiplied pixel by k/256.
#[inline]
pub fn scale_px(p: u32, k: u32) -> u32 {
    let rb = ((p & 0x00ff00ff) * k >> 8) & 0x00ff00ff;
    let ag = ((p >> 8 & 0x00ff00ff) * k) & 0xff00ff00;
    rb | ag
}

/// Three box passes on a single 8-bit channel: a cheap Gaussian for shadows.
pub fn blur_mask(m: &mut Vec<u8>, w: usize, h: usize, radius: usize) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let mut tmp = vec![0u8; m.len()];
    let pass = |src: &[u8], dst: &mut [u8], n: usize, count: usize, step: usize, line: usize| {
        let win = (2 * radius + 1) as u32;
        for l in 0..count {
            let b = l * line;
            let at = |i: isize| if i < 0 || i >= n as isize { 0 } else { src[b + i as usize * step] as u32 };
            let mut s: u32 = (0..=radius as isize).map(at).sum();
            for i in 0..n as isize {
                dst[b + i as usize * step] = (s / win) as u8;
                s = s + at(i + radius as isize + 1) - at(i - radius as isize);
            }
        }
    };
    for _ in 0..3 {
        pass(m, &mut tmp, w, h, 1, w);
        pass(&tmp, m, h, w, w, 1);
    }
}
