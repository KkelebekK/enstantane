//! Drawing surface: Direct2D's CPU rasteriser over a WIC bitmap.
//! Staying off the GPU keeps the video driver (tens of MB) out of this process.
use crate::img::Img;
use crate::sys::*;
use std::cell::RefCell;
use std::collections::HashMap;
use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub fn r(x: f32, y: f32, w: f32, h: f32) -> R {
    R { x, y, w, h }
}
impl R {
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn grow(&self, d: f32) -> R {
        r(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}
pub type P = (f32, f32);
fn v(p: P) -> Vector2 {
    Vector2 { x: p.0, y: p.1 }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct C(pub u32, pub f32); // 0xRRGGBB, alpha
impl C {
    fn d2d(self) -> D2D1_COLOR_F {
        let f = |s: u32| (self.0 >> s & 255) as f32 / 255.0;
        D2D1_COLOR_F { r: f(16), g: f(8), b: f(0), a: self.1 }
    }
}

pub const ACCENT: u32 = 0x5B8CFF;
pub const INK: C = C(0xF2F3F5, 1.0);
pub const DIM: C = C(0xA9ADB6, 1.0);
pub const PANEL: C = C(0x26282D, 1.0);
pub const BACK: C = C(0x1B1C20, 1.0);
pub const EDGE: C = C(0xFFFFFF, 0.09);
pub const HOVER: C = C(0xFFFFFF, 0.08);

struct Fac {
    d2d: ID2D1Factory1,
    dw: IDWriteFactory,
    wic: IWICImagingFactory,
    round: ID2D1StrokeStyle1,
    dash: ID2D1StrokeStyle1,
    icons: &'static str,
    fonts: HashMap<(u32, u8), IDWriteTextFormat>,
}
thread_local!(static FAC: RefCell<Option<Fac>> = const { RefCell::new(None) });

fn with<T>(f: impl FnOnce(&mut Fac) -> T) -> T {
    FAC.with(|c| {
        let mut c = c.borrow_mut();
        f(c.get_or_insert_with(|| unsafe { make() }))
    })
}
unsafe fn make() -> Fac {
    unsafe {
        let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("Direct2D");
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DirectWrite");
        let style = |dash: Option<&[f32]>| {
            let p = D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_FLAT,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: if dash.is_some() { D2D1_DASH_STYLE_CUSTOM } else { D2D1_DASH_STYLE_SOLID },
                ..Default::default()
            };
            d2d.CreateStrokeStyle(&p, dash).unwrap()
        };
        let mut fc = None;
        let _ = dw.GetSystemFontCollection(&mut fc, false);
        let has = |n: &str| {
            let (mut i, mut e) = (0, windows::core::BOOL(0));
            fc.as_ref().is_some_and(|f| f.FindFamilyName(&HSTRING::from(n), &mut i, &mut e).is_ok() && e.as_bool())
        };
        let icons = if has("Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" };
        Fac { round: style(None), dash: style(Some(&[4.0, 3.0])), wic: com(&CLSID_WICImagingFactory).expect("WIC"), icons, fonts: HashMap::new(), d2d, dw }
    }
}
/// Drop every cached factory and font; they come back lazily.
pub fn release_all() {
    FAC.with(|c| *c.borrow_mut() = None);
}
pub fn wic() -> IWICImagingFactory {
    with(|f| f.wic.clone())
}

pub const REG: u8 = 0;
pub const SEMI: u8 = 1;
pub const BOLD: u8 = 2;
pub const MONO: u8 = 3;
pub const ICON: u8 = 4;
pub const EMOJI: u8 = 5;

fn font(size: f32, face: u8) -> IDWriteTextFormat {
    with(|f| {
        let key = ((size * 16.0) as u32, face);
        if f.fonts.len() > 64 {
            f.fonts.clear();
        }
        let (dw, icons) = (f.dw.clone(), f.icons);
        f.fonts
            .entry(key)
            .or_insert_with(|| unsafe {
                let (name, w) = match face {
                    SEMI => ("Segoe UI", DWRITE_FONT_WEIGHT_SEMI_BOLD),
                    BOLD => ("Segoe UI", DWRITE_FONT_WEIGHT_BOLD),
                    MONO => ("Consolas", DWRITE_FONT_WEIGHT_NORMAL),
                    ICON => (icons, DWRITE_FONT_WEIGHT_NORMAL),
                    EMOJI => ("Segoe UI Emoji", DWRITE_FONT_WEIGHT_NORMAL),
                    _ => ("Segoe UI", DWRITE_FONT_WEIGHT_NORMAL),
                };
                let t = dw
                    .CreateTextFormat(&HSTRING::from(name), None, w, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size.max(1.0), &HSTRING::from("en-us"))
                    .unwrap();
                let _ = t.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                t
            })
            .clone()
    })
}

pub struct Text {
    pub layout: IDWriteTextLayout,
    pub w: f32,
    pub h: f32,
}
pub fn layout(s: &str, size: f32, face: u8, max_w: f32) -> Text {
    unsafe {
        let t: Vec<u16> = s.encode_utf16().collect();
        let f = font(size, face);
        let l = with(|c| c.dw.CreateTextLayout(&t, &f, if max_w > 0.0 { max_w } else { 1e5 }, 1e5)).unwrap();
        if max_w > 0.0 {
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        }
        let mut m = DWRITE_TEXT_METRICS::default();
        let _ = l.GetMetrics(&mut m);
        Text { layout: l, w: m.widthIncludingTrailingWhitespace, h: m.height }
    }
}
/// x offset of the caret before UTF-16 position `pos`.
pub fn caret_x(t: &Text, pos: usize) -> f32 {
    let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
    unsafe {
        let _ = t.layout.HitTestTextPosition(pos as u32, false, &mut x, &mut y, &mut m);
    }
    x
}

#[derive(Clone, Copy, PartialEq)]
pub enum Al {
    L,
    C,
    R,
}

pub struct Gfx {
    pub w: i32,
    pub h: i32,
    bmp: IWICBitmap,
    pub rt: ID2D1RenderTarget,
    dc: Option<ID2D1DeviceContext>,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle1,
    dash: ID2D1StrokeStyle1,
}

impl Gfx {
    pub fn new(w: i32, h: i32) -> Gfx {
        unsafe {
            let (w, h) = (w.max(1), h.max(1));
            with(|f| {
                let bmp = f.wic.CreateBitmap(w as u32, h as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).expect("surface");
                let p = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let rt = f.d2d.CreateWicBitmapRenderTarget(&bmp, &p).expect("render target");
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                let brush = rt.CreateSolidColorBrush(&C(0, 1.0).d2d(), None).unwrap();
                Gfx { w, h, bmp, dc: rt.cast().ok(), rt, brush, round: f.round.clone(), dash: f.dash.clone() }
            })
        }
    }

    pub fn begin(&self) {
        unsafe {
            self.rt.BeginDraw();
            self.rt.SetTransform(&Matrix3x2::identity());
        }
    }
    pub fn end(&self) {
        unsafe {
            let _ = self.rt.EndDraw(None, None);
        }
    }
    /// scale then translate
    pub fn xform(&self, k: f32, dx: f32, dy: f32) {
        unsafe { self.rt.SetTransform(&Matrix3x2 { m11: k, m12: 0.0, m21: 0.0, m22: k, m31: dx, m32: dy }) }
    }
    pub fn rotate_about(&self, deg: f32, c: P) {
        unsafe {
            let (s, k) = deg.to_radians().sin_cos();
            let m = Matrix3x2 { m11: k, m12: s, m21: -s, m22: k, m31: c.0 - c.0 * k + c.1 * s, m32: c.1 - c.0 * s - c.1 * k };
            self.rt.SetTransform(&m);
        }
    }

    /// Direct pixel access. Only call outside begin/end.
    pub fn lock<T>(&self, f: impl FnOnce(&mut [u32], usize) -> T) -> T {
        unsafe {
            let l = self.bmp.Lock(&WICRect { X: 0, Y: 0, Width: self.w, Height: self.h }, (WICBitmapLockRead.0 | WICBitmapLockWrite.0) as u32).expect("lock");
            let (mut n, mut p) = (0u32, std::ptr::null_mut());
            let _ = l.GetDataPointer(&mut n, &mut p);
            let stride = l.GetStride().unwrap_or(self.w as u32 * 4) as usize / 4;
            f(std::slice::from_raw_parts_mut(p as *mut u32, n as usize / 4), stride)
        }
    }
    pub fn to_img(&self) -> Img {
        self.lock(|px, st| {
            let mut i = Img { w: self.w, h: self.h, px: Vec::with_capacity((self.w * self.h) as usize) };
            for y in 0..self.h as usize {
                i.px.extend_from_slice(&px[y * st..y * st + self.w as usize]);
            }
            i
        })
    }
    /// Copy `rect` of the surface to a device context at the same position.
    pub fn blit(&self, hdc: HDC, rect: &RECT) {
        let q = inter(rect, &rc(0, 0, self.w, self.h));
        if rw(&q) <= 0 {
            return;
        }
        self.lock(|px, st| unsafe {
            let bi = bmi(st as i32, rh(&q));
            SetDIBitsToDevice(
                hdc, q.left, q.top, rw(&q) as u32, rh(&q) as u32, q.left, 0, 0, rh(&q) as u32,
                px.as_ptr().add(q.top as usize * st) as _, &bi, DIB_RGB_COLORS,
            );
        })
    }

    fn b(&self, c: C) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&c.d2d()) };
        &self.brush
    }
    pub fn clear(&self, c: C) {
        unsafe { self.rt.Clear(Some(&c.d2d())) }
    }
    pub fn fill(&self, q: R, c: C) {
        unsafe { self.rt.FillRectangle(&q.d2d(), self.b(c)) }
    }
    pub fn fill_rr(&self, q: R, rad: f32, c: C) {
        unsafe { self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: q.d2d(), radiusX: rad, radiusY: rad }, self.b(c)) }
    }
    pub fn stroke(&self, q: R, w: f32, c: C) {
        unsafe { self.rt.DrawRectangle(&q.d2d(), self.b(c), w, &self.round) }
    }
    pub fn stroke_rr(&self, q: R, rad: f32, w: f32, c: C) {
        unsafe { self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: q.d2d(), radiusX: rad, radiusY: rad }, self.b(c), w, None) }
    }
    pub fn stroke_dash(&self, q: R, w: f32, c: C) {
        unsafe { self.rt.DrawRectangle(&q.d2d(), self.b(c), w, &self.dash) }
    }
    pub fn line(&self, a: P, b: P, w: f32, c: C) {
        unsafe { self.rt.DrawLine(v(a), v(b), self.b(c), w, &self.round) }
    }
    pub fn circle(&self, c: P, rad: f32, col: C) {
        unsafe { self.rt.FillEllipse(&D2D1_ELLIPSE { point: v(c), radiusX: rad, radiusY: rad }, self.b(col)) }
    }
    pub fn ellipse(&self, q: R, w: f32, col: C) {
        unsafe { self.rt.DrawEllipse(&D2D1_ELLIPSE { point: v((q.cx(), q.cy())), radiusX: q.w.abs() / 2.0, radiusY: q.h.abs() / 2.0 }, self.b(col), w, None) }
    }
    pub fn draw_path(&self, g: &ID2D1PathGeometry1, w: f32, c: C) {
        unsafe { self.rt.DrawGeometry(g, self.b(c), w, &self.round) }
    }
    pub fn fill_path(&self, g: &ID2D1PathGeometry1, c: C) {
        unsafe { self.rt.FillGeometry(g, self.b(c), None) }
    }
    pub fn poly(&self, pts: &[P], c: C) {
        self.fill_path(&path(|s| s.poly(pts, true)), c)
    }
    pub fn gradient(&self, q: R, a: u32, b: u32) {
        unsafe {
            let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: C(a, 1.0).d2d() }, D2D1_GRADIENT_STOP { position: 1.0, color: C(b, 1.0).d2d() }];
            let Ok(gs) = self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let p = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v((q.x, q.y)), endPoint: v((q.right(), q.bottom())) };
            if let Ok(br) = self.rt.CreateLinearGradientBrush(&p, None, &gs) {
                self.rt.FillRectangle(&q.d2d(), &br);
            }
        }
    }
    pub fn clip(&self, q: R) {
        unsafe { self.rt.PushAxisAlignedClip(&q.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) }
    }
    pub fn unclip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() }
    }
    /// Run `f` clipped to a rounded rectangle.
    pub fn clip_rr(&self, q: R, rad: f32, f: impl FnOnce()) {
        unsafe {
            let g = with(|c| c.d2d.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: q.d2d(), radiusX: rad, radiusY: rad }));
            let (Ok(g), Ok(layer)) = (g, self.rt.CreateLayer(None)) else { return f() };
            let mut p = D2D1_LAYER_PARAMETERS {
                contentBounds: q.d2d(),
                geometricMask: std::mem::ManuallyDrop::new(g.cast().ok()),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                ..Default::default()
            };
            self.rt.PushLayer(&p, &layer);
            f();
            self.rt.PopLayer();
            std::mem::ManuallyDrop::drop(&mut p.geometricMask);
        }
    }
    /// Draw `f` with per-channel minimum: a highlighter that never washes out text.
    pub fn darken(&self, f: impl FnOnce()) {
        unsafe {
            if let Some(d) = &self.dc {
                d.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_MIN);
                f();
                d.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
            } else {
                f();
            }
        }
    }
    /// Per-channel maximum: the same highlighter for dark pictures.
    pub fn lighten(&self, f: impl FnOnce()) {
        unsafe {
            if let Some(d) = &self.dc {
                d.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_MAX);
                f();
                d.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
            } else {
                f();
            }
        }
    }
    /// Replace instead of blend.
    pub fn copying(&self, f: impl FnOnce()) {
        unsafe {
            if let Some(d) = &self.dc {
                d.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
                f();
                d.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
            } else {
                f();
            }
        }
    }

    pub fn bitmap(&self, i: &Img) -> Option<ID2D1Bitmap> {
        unsafe {
            let p = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            self.rt.CreateBitmap(D2D_SIZE_U { width: i.w as u32, height: i.h as u32 }, Some(i.px.as_ptr() as _), i.w as u32 * 4, &p).ok()
        }
    }
    pub fn image(&self, b: &ID2D1Bitmap, dst: R, src: Option<R>, opacity: f32, smooth: bool) {
        let mode = if smooth { D2D1_BITMAP_INTERPOLATION_MODE_LINEAR } else { D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR };
        let s = src.map(|s| s.d2d());
        unsafe { self.rt.DrawBitmap(b, Some(&dst.d2d()), opacity, mode, s.as_ref().map(|s| s as *const _)) }
    }

    pub fn draw_text(&self, t: &Text, p: P, c: C) {
        unsafe { self.rt.DrawTextLayout(v(p), &t.layout, self.b(c), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT) }
    }
    /// One line, vertically centred, clipped with an ellipsis when too wide.
    pub fn text(&self, s: &str, q: R, size: f32, face: u8, c: C, al: Al) {
        let mut t = layout(s, size, face, 0.0);
        if t.w > q.w + 0.5 && face != ICON && face != EMOJI {
            let mut cs: Vec<char> = s.chars().collect();
            while t.w > q.w && cs.len() > 1 {
                let cut = ((t.w - q.w) / (t.w / cs.len() as f32)).ceil().max(1.0) as usize;
                cs.truncate(cs.len().saturating_sub(cut).max(1));
                t = layout(&format!("{}…", cs.iter().collect::<String>().trim_end()), size, face, 0.0);
                if cs.len() == 1 {
                    break;
                }
            }
        }
        let x = match al {
            Al::L => q.x,
            Al::C => q.x + (q.w - t.w) / 2.0,
            Al::R => q.right() - t.w,
        };
        self.draw_text(&t, (x, q.y + (q.h - t.h) / 2.0), c);
    }
    pub fn icon(&self, code: u32, q: R, size: f32, c: C) {
        let s = char::from_u32(code).unwrap_or(' ').to_string();
        self.text(&s, q, size, ICON, c, Al::C);
    }
    pub fn checker(&self, q: R, cell: f32) {
        self.fill(q, C(0x3A3D44, 1.0));
        let (nx, ny) = ((q.w / cell).ceil() as i32, (q.h / cell).ceil() as i32);
        for y in 0..ny {
            for x in (y & 1..nx).step_by(2) {
                let (x, y) = (q.x + x as f32 * cell, q.y + y as f32 * cell);
                self.fill(r(x, y, cell.min(q.right() - x), cell.min(q.bottom() - y)), C(0x2D2F35, 1.0));
            }
        }
    }
    /// Floating panel: soft shadow, fill, hairline.
    pub fn panel(&self, q: R, rad: f32, k: f32) {
        for i in 1..=5 {
            let d = i as f32 * 1.6 * k;
            let s = r(q.x - d, q.y - d + 2.0 * k, q.w + 2.0 * d, q.h + 2.0 * d);
            self.fill_rr(s, rad + d, C(0, 0.06));
        }
        self.fill_rr(q, rad, PANEL);
        self.stroke_rr(q.grow(-0.5), rad, 1.0, EDGE);
    }
}

pub fn bmi(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

pub struct Sink(ID2D1GeometrySink);
impl Sink {
    pub fn poly(&self, pts: &[P], close: bool) {
        if pts.len() < 2 {
            return;
        }
        self.start(pts[0], close);
        for p in &pts[1..] {
            self.to(*p);
        }
        self.stop(close);
    }
    pub fn start(&self, p: P, filled: bool) {
        unsafe { self.0.BeginFigure(v(p), if filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW }) }
    }
    pub fn to(&self, p: P) {
        unsafe { self.0.AddLine(v(p)) }
    }
    pub fn quad(&self, c: P, p: P) {
        unsafe { self.0.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: v(c), point2: v(p) }) }
    }
    pub fn arc(&self, p: P, rad: f32) {
        unsafe {
            self.0.AddArc(&D2D1_ARC_SEGMENT {
                point: v(p),
                size: D2D_SIZE_F { width: rad, height: rad },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            })
        }
    }
    pub fn stop(&self, close: bool) {
        unsafe { self.0.EndFigure(if close { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN }) }
    }
}
pub fn path(f: impl FnOnce(&Sink)) -> ID2D1PathGeometry1 {
    unsafe {
        let g = with(|c| c.d2d.CreatePathGeometry()).unwrap();
        let s = g.Open().unwrap();
        s.SetFillMode(D2D1_FILL_MODE_WINDING);
        f(&Sink(s.clone()));
        let _ = s.Close();
        g
    }
}
