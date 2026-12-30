//! The recorder. It runs as a second, windowless process (`--rec-worker`), so the graphics driver, the video
//! encoder and all their memory never touch the resident one and are gone the moment a recording ends.
//!
//! Frames stay on the graphics card: capture, crop, colour conversion and encoding. Nothing is encoded while the
//! screen stands still, apart from two repeats a second that keep players and editors happy.
//!
//! Parent → worker (stdin): `go`, `stop`, `drop`; a closed pipe means `stop`.
//! Worker → parent (stdout): `ready`, `live`, `no-mic`, `no-sound`, then why it ended by itself (`full`, `big`, `slept`,
//! `cut`), then `done <ms>`, `kept <path>` (complete, but still under its working name) or `fail <text>`.
use crate::img::Img;
use crate::sys::*;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::io::{BufRead, Write};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use windows::core::{factory, w, Interface, Result, GUID, HRESULT, HSTRING, PCSTR, PCWSTR};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{MonitorFromRect, HMONITOR, MONITOR_DEFAULTTONEAREST};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Power::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::{VARIANT, VT_UI4};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

pub const SOUND: u32 = 1;
pub const MIC: u32 = 2;
pub const POINTER: u32 = 4;

/// What to record. Travels to the worker as command-line arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub out: PathBuf,
    pub thumb: PathBuf,
    pub hwnd: isize, // 0 = an area of the screen
    pub at: RECT,
    pub fps: u32,
    pub flags: u32,
}
impl Job {
    pub fn args(&self) -> Vec<std::ffi::OsString> {
        let a = &self.at;
        let n = format!("{},{},{},{},{},{},{}", self.hwnd, a.left, a.top, a.right, a.bottom, self.fps, self.flags);
        vec!["--rec-worker".into(), n.into(), self.out.clone().into(), self.thumb.clone().into()]
    }
    fn parse(a: &[std::ffi::OsString]) -> Option<Job> {
        let n: Vec<i64> = a.first()?.to_str()?.split(',').map(|x| x.parse().ok()).collect::<Option<_>>()?;
        let [hwnd, l, t, r, b, fps, flags] = n[..] else { return None };
        Some(Job {
            out: a.get(1)?.into(), thumb: a.get(2)?.into(), hwnd: hwnd as isize,
            at: rc(l as i32, t as i32, r as i32, b as i32), fps: (fps as u32).clamp(5, 60), flags: flags as u32,
        })
    }
}

/// 100 ns units of the performance counter, the clock WASAPI stamps its packets with.
fn now() -> i64 {
    unsafe {
        let (mut c, mut f) = (0, 1);
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
        (c as i128 * 10_000_000 / f.max(1) as i128) as i64
    }
}
fn say(s: &str) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{s}").and_then(|_| o.flush());
}

const GO: u8 = 1;
const STOP: u8 = 2;
const DROP: u8 = 3;

struct Event(HANDLE);
unsafe impl Send for Event {}
unsafe impl Sync for Event {}
impl Event {
    fn new() -> Result<Arc<Event>> {
        Ok(Arc::new(Event(unsafe { CreateEventW(None, false, false, None)? })))
    }
    fn set(&self) {
        unsafe {
            let _ = SetEvent(self.0);
        }
    }
}
impl Drop for Event {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn worker(a: &[std::ffi::OsString]) -> i32 {
    let Some(job) = Job::parse(a) else { return 2 };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        // Shut down after the resident process, which asks us to finish the file first.
        let _ = SetProcessShutdownParameters(0x100, 0);
    }
    let Ok(ev) = Event::new() else { return 1 };
    let cmd = Arc::new(AtomicU8::new(0));
    {
        let (ev, cmd) = (ev.clone(), cmd.clone());
        std::thread::spawn(move || {
            for l in std::io::stdin().lock().lines().map_while(std::result::Result::ok) {
                match l.trim() {
                    "go" => {
                        let _ = cmd.compare_exchange(0, GO, Ordering::SeqCst, Ordering::SeqCst);
                    }
                    "stop" => cmd.store(STOP, Ordering::SeqCst),
                    "drop" => cmd.store(DROP, Ordering::SeqCst),
                    _ => {}
                }
                ev.set();
            }
            let _ = cmd.fetch_max(STOP, Ordering::SeqCst); // the other side is gone: keep what we have
            ev.set();
            // Nobody is listening any more. A driver that hangs must not leave this process behind.
            std::thread::sleep(std::time::Duration::from_secs(if cmd.load(Ordering::SeqCst) == DROP { 5 } else { 120 }));
            unsafe {
                let _ = TerminateProcess(GetCurrentProcess(), 1);
            }
        });
    }
    let part = job.out.with_extension("mp4.part");
    let r = record(&job, &part, &ev, &cmd);
    let keep = matches!(r, Ok(Some(_))) && cmd.load(Ordering::SeqCst) != DROP;
    if !keep {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(&job.thumb);
    }
    match r {
        Ok(Some(ms)) if keep => {
            if settle(&part, &job.out) {
                say(&format!("done {ms}"));
            } else {
                let _ = std::fs::remove_file(&job.thumb);
                say(&format!("kept {}", part.display()));
            }
        }
        Ok(_) => say("done 0"),
        Err(e) => {
            say(&format!("fail {}", e.message().replace(['\r', '\n'], " ")));
            return 1;
        }
    }
    0
}

/// Give the finished file its name, never over another one. Scanners like to hold on to new files for a moment.
fn settle(part: &Path, out: &Path) -> bool {
    let (a, b) = (HSTRING::from(part), HSTRING::from(out));
    for i in 0..20 {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if unsafe { windows::Win32::Storage::FileSystem::MoveFileExW(&a, &b, Default::default()) }.is_ok() {
            return true;
        }
    }
    false
}
/// How far the running clock is ahead of the one that stops while the computer sleeps.
fn slept() -> i64 {
    let mut u = 0;
    unsafe {
        let _ = windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&mut u);
    }
    now() - u as i64
}
/// Test hook: pretend that something fails two seconds in.
fn broke(what: &str, t: i64) -> bool {
    cfg!(feature = "fake-screen") && t > 20_000_000 && std::env::var_os("ENS_BREAK").is_some_and(|x| x == *what)
}

/// Returns the length in milliseconds, or `None` when it was called off before it began.
fn record(job: &Job, part: &Path, ev: &Arc<Event>, cmd: &AtomicU8) -> Result<Option<i64>> {
    let mon = unsafe { MonitorFromRect(&job.at, MONITOR_DEFAULTTONEAREST) };
    let gpu = Gpu::new(mon)?;
    let mut src = Source::open(job, mon, &gpu, ev)?;
    let mf = Mf::load()?;
    let mut mix = Mixer::open(job.flags);
    let crop = src.crop(job, mon);
    let size = fit(rw(&crop), rh(&crop));
    let mut film = Film::open(&mf, &gpu, part, size, job.fps, mix.on())?;
    let mut frame: Option<Frame> = None;
    say("ready");

    // Warm up: everything runs while the countdown does, so the first frame is on time.
    loop {
        wait(ev, 100);
        if let Some(f) = src.next(&gpu)? {
            frame = Some(f);
        }
        mix.drop_all();
        match cmd.load(Ordering::SeqCst) {
            0 => continue,
            GO => break,
            _ => return Ok(None),
        }
    }
    for _ in 0..30 {
        if frame.is_some() {
            break;
        }
        wait(ev, 100);
        frame = src.next(&gpu)?;
    }
    let Some(mut frame) = frame else { return Err(Error_(E_FAIL, "The screen did not send a picture")) };
    unsafe {
        SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
    }
    let crop = src.crop(job, mon);
    if let Some(i) = gpu.read(&frame.tex, &inter(&crop, &frame.area())) {
        let _ = i.thumb(640, 320).jpeg(&job.thumb, 0.85);
    }
    for _ in 0..100 {
        if film.free()? {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let s = film.sample(&gpu, &frame, &crop)?;
    film.video(s, 0)?;
    let t0 = now();
    mix.begin(t0);
    say("live");

    let fps = job.fps as i64;
    let slot = 10_000_000 / fps;
    let begins = |n: i64| n * 10_000_000 / fps;
    let number = |t: i64| (t * fps + 5_000_000) / 10_000_000;
    let mut last = 0i64; // frame number written last
    let mut dirty = false; // something newer than that is waiting
    let mut full = false; // the encoder has no room
    let mut heard = 0i64;
    let mut looked = t0;
    let mut broken = None;
    let mut moved = 0i64; // when the encoder last had room
    let (mut before, awake) = (0i64, slept());
    let most = ceiling(part);
    let end = loop {
        let t = now() - t0;
        // A frame may come up to three quarters of a slot early, so timer jitter does not cost frames.
        let due = begins(last) + if dirty { slot / 4 } else { 5_000_000 };
        let due = if full { t + 30_000 } else { due };
        let due = if mix.on() { due.min(heard + 1_000_000) } else { due };
        wait(ev, ((due - t) / 10_000).clamp(0, 500) as u32 + (due > t) as u32);
        let t = now() - t0;
        if slept() - awake > 20_000_000 || t - before > 300_000_000 || broke("sleep", t) {
            say("slept");
            break before;
        }
        before = t;
        loop {
            match src.next(&gpu) {
                Ok(Some(f)) => {
                    frame = f;
                    dirty = true;
                }
                Ok(None) => break,
                Err(e) => {
                    broken = Some(e);
                    break;
                }
            }
        }
        if broke("next", t) {
            broken = Some(E_FAIL.into());
        }
        if broken.is_some() {
            break t;
        }
        if cmd.load(Ordering::SeqCst) >= STOP || src.closed() {
            break t;
        }
        let free = match film.free() {
            Ok(x) => x && !broke("stuck", t),
            Err(e) => {
                broken = Some(e);
                break t;
            }
        };
        if !full {
            moved = t;
        } else if t - moved > 50_000_000 {
            broken = Some(Error_(E_FAIL, "The video encoder stopped responding"));
            break moved;
        }
        full = false;
        let wanted = (dirty && t >= begins(last) + slot / 4) || t >= begins(last) + 5_000_000;
        if wanted && !free {
            full = true;
        } else if wanted {
            let n = number(t).max(last + 1);
            match film.sample(&gpu, &frame, &src.crop(job, mon)) {
                Ok(s) => {
                    if let Err(e) = film.video(s, n) {
                        broken = Some(e);
                        break t;
                    }
                    last = n;
                    dirty = false;
                }
                // The encoder still holds every buffer.
                Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => {
                    dirty = true;
                    full = true;
                }
                Err(e) => {
                    broken = Some(e);
                    break t;
                }
            }
        }
        if mix.on() && t - heard >= 1_000_000 {
            heard = t;
            if mix.pump(t0) {
                mix.follow(t0);
            }
            if let Err(e) = mix.write(&mut film, samples(t - LATE)) {
                broken = Some(e);
                break t;
            }
        }
        if t0 + t - looked > 50_000_000 {
            looked = t0 + t;
            mix.follow(t0);
            if free_space(part).is_some_and(|b| b < 300 << 20) {
                say("full");
                break t;
            }
            if part.metadata().is_ok_and(|m| m.len() > most) {
                say("big");
                break t;
            }
        }
    };
    src.close();
    if broken.is_none() && cmd.load(Ordering::SeqCst) != DROP {
        let n = number(end).max(last + 1);
        for _ in 0..50 {
            if film.free().unwrap_or(false) {
                if let Ok(s) = film.sample(&gpu, &frame, &src.crop(job, mon)) {
                    let _ = film.video(s, n);
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if mix.on() {
            std::thread::sleep(std::time::Duration::from_millis(120)); // the last sounds are still on their way
            mix.pump(t0);
            let _ = mix.write(&mut film, samples(end));
        }
    }
    // Even after an error the file up to there is worth finishing.
    match film.finish() {
        Err(e) => return Err(broken.unwrap_or(e)),
        Ok(r) if broken.is_some() || r.is_err() => say("cut"),
        Ok(_) => {}
    }
    Ok(Some(end / 10_000))
}
#[allow(non_snake_case)]
fn Error_(c: HRESULT, s: &str) -> windows::core::Error {
    windows::core::Error::new(c, s)
}
fn wait(ev: &Event, ms: u32) {
    unsafe {
        WaitForSingleObject(ev.0, ms);
    }
}
fn free_space(p: &Path) -> Option<u64> {
    let mut n = 0u64;
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&HSTRING::from(p.parent()?), Some(&mut n), None, None).ok()? };
    Some(n)
}
/// How large a file may get: FAT32 ends at 4 GB, and a file cut off there cannot be played.
fn ceiling(p: &Path) -> u64 {
    use windows::Win32::Storage::FileSystem::*;
    let (mut root, mut name) = ([0u16; 300], [0u16; 32]);
    let ok = unsafe { GetVolumePathNameW(&HSTRING::from(p), &mut root).and_then(|_| GetVolumeInformationW(PCWSTR(root.as_ptr()), None, None, None, None, Some(&mut name))) };
    if ok.is_ok() && from_wide(&name).to_uppercase().starts_with("FAT") { 3900 << 20 } else { u64::MAX }
}
/// Even sides, not below what the encoder in Windows takes, and inside what H.264 encoders and players accept (level 5.1).
fn fit(w: i32, h: i32) -> (u32, u32) {
    let (x, y) = (w.max(1) as f64, h.max(1) as f64);
    let k = (4096.0 / x).min(4096.0 / y).min((4096.0 * 2304.0 / (x * y)).sqrt()).min(1.0);
    let f = |v: i32| (((v as f64 * k) as i32) & !1).max(48) as u32;
    (f(w), f(h))
}

// ---- graphics card ----

struct Gpu {
    luid: LUID,
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
}
impl Gpu {
    /// The card that drives this monitor: anything else would copy every frame across.
    fn new(mon: HMONITOR) -> Result<Gpu> {
        unsafe {
            // Looked up here instead of imported, so the resident process does not load them.
            let f: extern "system" fn(*const GUID, *mut Raw) -> HRESULT = proc(library(w!("dxgi.dll"))?, c"CreateDXGIFactory1")?;
            let f: IDXGIFactory1 = Mf::make(|p| f(&IDXGIFactory1::IID, p))?;
            type Create = unsafe extern "system" fn(Raw, D3D_DRIVER_TYPE, HMODULE, D3D11_CREATE_DEVICE_FLAG, *const D3D_FEATURE_LEVEL, u32, u32, *mut Option<ID3D11Device>, *mut D3D_FEATURE_LEVEL, *mut Option<ID3D11DeviceContext>) -> HRESULT;
            let create: Create = proc(library(w!("d3d11.dll"))?, c"D3D11CreateDevice")?;
            let mut pick = None;
            'all: for i in 0.. {
                let Ok(a) = f.EnumAdapters1(i) else { break };
                for j in 0.. {
                    let Ok(o) = a.EnumOutputs(j) else { break };
                    if o.GetDesc().is_ok_and(|d| d.Monitor == mon) {
                        pick = Some(a);
                        break 'all;
                    }
                }
            }
            let mut r = Err(E_FAIL.into());
            for (a, kind) in [(pick.clone(), D3D_DRIVER_TYPE_UNKNOWN), (None, D3D_DRIVER_TYPE_HARDWARE), (None, D3D_DRIVER_TYPE_WARP)] {
                if kind == D3D_DRIVER_TYPE_UNKNOWN && a.is_none() {
                    continue;
                }
                let (mut d, mut c) = (None, None);
                let a = a.and_then(|a| a.cast::<IDXGIAdapter>().ok());
                r = create(
                    a.as_ref().map_or(std::ptr::null_mut(), |a| a.as_raw()), kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                    std::ptr::null(), 0, D3D11_SDK_VERSION, &mut d, std::ptr::null_mut(), &mut c,
                )
                .ok();
                if let (Ok(_), Some(dev), Some(ctx)) = (&r, d, c) {
                    let _ = dev.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
                    let luid = dev.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()?.AdapterLuid;
                    return Ok(Gpu { luid, dev, ctx });
                }
            }
            Err(r.err().unwrap_or(E_FAIL.into()))
        }
    }
    fn texture(&self, w: u32, h: u32, usage: D3D11_USAGE, bind: u32, cpu: u32) -> Result<ID3D11Texture2D> {
        let d = D3D11_TEXTURE2D_DESC {
            Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: usage, BindFlags: bind, CPUAccessFlags: cpu, MiscFlags: 0,
        };
        let mut t = None;
        unsafe { self.dev.CreateTexture2D(&d, None, Some(&mut t))? };
        t.ok_or(E_FAIL.into())
    }
    /// Read a part back, for the thumbnail.
    fn read(&self, t: &ID3D11Texture2D, q: &RECT) -> Option<Img> {
        let (w, h) = (rw(q), rh(q));
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let s = self.texture(w as u32, h as u32, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32).ok()?;
            let b = D3D11_BOX { left: q.left as u32, top: q.top as u32, front: 0, right: q.right as u32, bottom: q.bottom as u32, back: 1 };
            self.ctx.CopySubresourceRegion(&s, 0, 0, 0, 0, t, 0, Some(&b));
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut m)).ok()?;
            let mut i = Img::new(w, h);
            for (y, row) in i.px.chunks_exact_mut(w as usize).enumerate() {
                let p = (m.pData as *const u8).add(y * m.RowPitch as usize) as *const u32;
                for (o, s) in row.iter_mut().zip(std::slice::from_raw_parts(p, w as usize)) {
                    *o = s | 0xff00_0000;
                }
            }
            self.ctx.Unmap(&s, 0);
            Some(i)
        }
    }
}

// ---- where frames come from ----

struct Frame {
    tex: ID3D11Texture2D,
    w: i32,
    h: i32,
    held: Option<Direct3D11CaptureFrame>,
}
impl Frame {
    fn area(&self) -> RECT {
        rc(0, 0, self.w, self.h)
    }
}
impl Drop for Frame {
    fn drop(&mut self) {
        if let Some(f) = &self.held {
            let _ = f.Close(); // back to the pool
        }
    }
}
struct Source {
    wgc: Option<Wgc>,
    gone: Arc<AtomicBool>,
    size: (i32, i32),
    hwnd: isize,
    #[cfg(feature = "fake-screen")]
    fake: (Option<ID3D11Texture2D>, i64, u32),
}
struct Wgc {
    dev: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    ses: GraphicsCaptureSession,
    _item: GraphicsCaptureItem,
}
impl Source {
    fn open(job: &Job, mon: HMONITOR, gpu: &Gpu, ev: &Arc<Event>) -> Result<Source> {
        let gone = Arc::new(AtomicBool::new(false));
        #[cfg(feature = "fake-screen")]
        if std::env::var_os("ENS_REAL").is_none() {
            let m = mon_of_rect(&job.at).rect;
            let _ = (mon, gpu, ev);
            let size = if job.hwnd != 0 { (rw(&job.at), rh(&job.at)) } else { (rw(&m), rh(&m)) };
            return Ok(Source { wgc: None, gone, size, hwnd: 0, fake: (None, 0, 0) });
        }
        unsafe {
            let wrap: extern "system" fn(Raw, *mut Raw) -> HRESULT = proc(library(w!("d3d11.dll"))?, c"CreateDirect3D11DeviceFromDXGIDevice")?;
            let raw = gpu.dev.cast::<IDXGIDevice>()?;
            let dev: IDirect3DDevice = Mf::make::<windows::core::IInspectable>(|p| wrap(raw.as_raw(), p))?.cast()?;
            let f = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = if job.hwnd != 0 { f.CreateForWindow(HWND(job.hwnd as _))? } else { f.CreateForMonitor(mon)? };
            let size = item.Size()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&dev, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
            let e = ev.clone();
            pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
                e.set();
                Ok(())
            }))?;
            let (e, g) = (ev.clone(), gone.clone());
            item.Closed(&TypedEventHandler::new(move |_, _| {
                g.store(true, Ordering::SeqCst);
                e.set();
                Ok(())
            }))?;
            let ses = pool.CreateCaptureSession(&item)?;
            // Each of these is missing on some older Windows 10.
            let _ = ses.SetIsCursorCaptureEnabled(job.flags & POINTER != 0);
            let _ = ses.SetIsBorderRequired(false);
            #[cfg(feature = "fake-screen")]
            eprintln!("border {:?} cursor {:?}", ses.IsBorderRequired(), ses.IsCursorCaptureEnabled());
            // Fast displays would wake us 144 times a second for nothing.
            let _ = ses.SetMinUpdateInterval(TimeSpan { duration: 6_000_000 / job.fps as i64 });
            ses.StartCapture()?;
            Ok(Source {
                wgc: Some(Wgc { dev, pool, ses, _item: item }),
                gone,
                size: (size.Width, size.Height),
                hwnd: job.hwnd,
                #[cfg(feature = "fake-screen")]
                fake: (None, 0, 0),
            })
        }
    }
    fn closed(&self) -> bool {
        // The event alone does not come for every closed window.
        self.gone.load(Ordering::SeqCst) || (self.hwnd != 0 && unsafe { !windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(HWND(self.hwnd as _))).as_bool() })
    }
    fn next(&mut self, gpu: &Gpu) -> Result<Option<Frame>> {
        #[cfg(feature = "fake-screen")]
        if self.wgc.is_none() {
            return self.fake(gpu);
        }
        let _ = gpu;
        let Some(c) = &self.wgc else { return Ok(None) };
        let Ok(f) = c.pool.TryGetNextFrame() else { return Ok(None) };
        let s = f.ContentSize()?;
        let tex: ID3D11Texture2D = unsafe { f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
        let mut d = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut d) };
        let r = Frame { tex, w: s.Width.min(d.Width as i32), h: s.Height.min(d.Height as i32), held: Some(f) };
        if (s.Width, s.Height) != self.size && s.Width > 0 && s.Height > 0 {
            // The window was resized or the display changed its mode.
            self.size = (s.Width, s.Height);
            c.pool.Recreate(&c.dev, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, s)?;
        }
        Ok(Some(r))
    }
    #[cfg(feature = "fake-screen")]
    fn fake(&mut self, gpu: &Gpu) -> Result<Option<Frame>> {
        let t = now();
        if t - self.fake.1 < 160_000 {
            return Ok(None);
        }
        self.fake.1 = t;
        self.fake.2 += 1;
        let (w, h) = self.size;
        if self.fake.0.is_none() {
            self.fake.0 = Some(gpu.texture(w as u32, h as u32, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0)?);
        }
        let mut px = vec![0xff30_3438u32; (w * h) as usize];
        let x0 = self.fake.2 as i32 * 6 % (w - 80).max(1);
        for y in (h / 3)..(h / 3 + 80).min(h) {
            for x in x0..(x0 + 80).min(w) {
                px[(y * w + x) as usize] = 0xffff_5030;
            }
        }
        let tex = self.fake.0.clone().unwrap();
        unsafe { gpu.ctx.UpdateSubresource(&tex, 0, None, px.as_ptr() as _, w as u32 * 4, 0) };
        Ok(Some(Frame { tex, w, h, held: None }))
    }
    /// The recorded part, in the coordinates of the captured picture.
    fn crop(&self, job: &Job, mon: HMONITOR) -> RECT {
        let all = rc(0, 0, self.size.0, self.size.1);
        if job.hwnd != 0 {
            return all;
        }
        let _ = mon;
        let m = mon_of_rect(&job.at).rect;
        let q = inter(&rc(job.at.left - m.left, job.at.top - m.top, job.at.right - m.left, job.at.bottom - m.top), &all);
        if rw(&q) > 0 { q } else { all }
    }
    fn close(&mut self) {
        if let Some(c) = &self.wgc {
            let _ = c.ses.Close();
            let _ = c.pool.Close();
        }
    }
}

// ---- Media Foundation, loaded only here ----

struct Mf {
    plat: HMODULE,
    rw: HMODULE,
}
type Raw = *mut c_void;
fn library(n: PCWSTR) -> Result<HMODULE> {
    unsafe { LoadLibraryExW(n, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
}
/// `F` has to be the function's real type.
unsafe fn proc<F: Copy>(m: HMODULE, n: &std::ffi::CStr) -> Result<F> {
    unsafe {
        let p = GetProcAddress(m, PCSTR(n.as_ptr() as _)).ok_or(windows::core::Error::from(E_NOTIMPL))?;
        assert!(size_of::<F>() == size_of_val(&p));
        Ok(std::mem::transmute_copy(&p))
    }
}
impl Mf {
    fn load() -> Result<Mf> {
        unsafe {
            // Missing on the "N" editions of Windows until the Media Feature Pack is installed.
            let m = Mf { plat: library(w!("mfplat.dll"))?, rw: library(w!("mfreadwrite.dll"))? };
            let f: extern "system" fn(u32, u32) -> HRESULT = m.get(m.plat, c"MFStartup")?;
            f(MF_VERSION, MFSTARTUP_LITE).ok()?;
            Ok(m)
        }
    }
    unsafe fn get<F: Copy>(&self, m: HMODULE, n: &std::ffi::CStr) -> Result<F> {
        unsafe { proc(m, n) }
    }
    fn make<T: Interface>(f: impl FnOnce(*mut Raw) -> HRESULT) -> Result<T> {
        let mut p: Raw = std::ptr::null_mut();
        f(&mut p).ok()?;
        if p.is_null() { Err(E_FAIL.into()) } else { Ok(unsafe { T::from_raw(p) }) }
    }
    fn attrs(&self) -> Result<IMFAttributes> {
        let f: extern "system" fn(*mut Raw, u32) -> HRESULT = unsafe { self.get(self.plat, c"MFCreateAttributes")? };
        Mf::make(|p| f(p, 8))
    }
    fn media(&self) -> Result<IMFMediaType> {
        let f: extern "system" fn(*mut Raw) -> HRESULT = unsafe { self.get(self.plat, c"MFCreateMediaType")? };
        Mf::make(|p| f(p))
    }
    fn manager(&self, d: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
        let f: extern "system" fn(*mut u32, *mut Raw) -> HRESULT = unsafe { self.get(self.plat, c"MFCreateDXGIDeviceManager")? };
        let mut token = 0;
        let m: IMFDXGIDeviceManager = Mf::make(|p| f(&mut token, p))?;
        unsafe { m.ResetDevice(d, token)? };
        Ok(m)
    }
    fn allocator(&self) -> Result<IMFVideoSampleAllocatorEx> {
        let f: extern "system" fn(*const GUID, *mut Raw) -> HRESULT = unsafe { self.get(self.plat, c"MFCreateVideoSampleAllocatorEx")? };
        Mf::make(|p| f(&IMFVideoSampleAllocatorEx::IID, p))
    }
    fn writer(&self, path: &Path, a: &IMFAttributes) -> Result<IMFSinkWriter> {
        let f: extern "system" fn(PCWSTR, Raw, Raw, *mut Raw) -> HRESULT = unsafe { self.get(self.rw, c"MFCreateSinkWriterFromURL")? };
        let n = HSTRING::from(path);
        Mf::make(|p| f(PCWSTR(n.as_ptr()), std::ptr::null_mut(), a.as_raw(), p))
    }
    fn bytes(&self, b: &[u8]) -> Result<IMFSample> {
        let f: extern "system" fn(u32, *mut Raw) -> HRESULT = unsafe { self.get(self.plat, c"MFCreateMemoryBuffer")? };
        let g: extern "system" fn(*mut Raw) -> HRESULT = unsafe { self.get(self.plat, c"MFCreateSample")? };
        let len = u32::try_from(b.len()).map_err(|_| windows::core::Error::from(E_INVALIDARG))?;
        let m: IMFMediaBuffer = Mf::make(|p| f(len, p))?;
        let s: IMFSample = Mf::make(|p| g(p))?;
        unsafe {
            let mut p = std::ptr::null_mut();
            m.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
            m.Unlock()?;
            m.SetCurrentLength(len)?;
            s.AddBuffer(&m)?;
        }
        Ok(s)
    }
}

fn pair(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}
/// Generous for text, small for a still screen: the encoder spends it only on what moves.
fn bitrate(w: u32, h: u32, fps: u32) -> u32 {
    let px = w as f64 * h as f64 * (fps as f64 * 30.0).sqrt(); // twice the frames need less than twice the bits
    (px * 0.13).clamp(1_500_000.0, 40_000_000.0) as u32
}

/// What every video type of one recording has in common.
fn look(t: &IMFMediaType, sub: &GUID, size: (u32, u32), fps: u32) -> Result<()> {
    unsafe {
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, sub)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(size.0, size.1))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pair(fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)
    }
}
fn h264(mf: &Mf, size: (u32, u32), fps: u32) -> Result<IMFMediaType> {
    let t = mf.media()?;
    look(&t, &MFVideoFormat_H264, size, fps)?;
    unsafe {
        t.SetUINT32(&MF_MT_AVG_BITRATE, bitrate(size.0, size.1, fps))?;
        t.SetUINT32(&MF_MT_VIDEO_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        t.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, fps * 4)?;
    }
    Ok(t)
}

/// A hardware encoder, driven directly. The sink writer would do that too, but on machines with two graphics
/// cards it picks one without asking which card holds the pictures, and ends up encoding on the CPU.
struct Enc {
    t: IMFTransform,
    ev: IMFMediaEventGenerator,
    act: IMFActivate,
    room: u32, // frames it has asked for
    done: bool,
}
impl Enc {
    /// Hardware encoders on this card, the maker's own first.
    fn list(mf: &Mf, gpu: &Gpu) -> Vec<(String, IMFActivate)> {
        type Enum = unsafe extern "system" fn(GUID, u32, *const MFT_REGISTER_TYPE_INFO, *const MFT_REGISTER_TYPE_INFO, Raw, *mut *mut Option<IMFActivate>, *mut u32) -> HRESULT;
        let mut v = vec![];
        unsafe {
            let (Ok(f), Ok(a)) = (mf.get::<Enum>(mf.plat, c"MFTEnum2"), mf.attrs()) else { return v };
            let id = std::slice::from_raw_parts(&gpu.luid as *const LUID as *const u8, size_of::<LUID>());
            let _ = a.SetBlob(&MFT_ENUM_ADAPTER_LUID, id);
            let kind = |g| MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: g };
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            let flags = (MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0) as u32;
            if f(MFT_CATEGORY_VIDEO_ENCODER, flags, &kind(MFVideoFormat_NV12), &kind(MFVideoFormat_H264), a.as_raw(), &mut p, &mut n).is_err() || p.is_null() {
                return v;
            }
            for i in 0..n as usize {
                if let Some(x) = (*p.add(i)).take() {
                    let mut b = [0u16; 128];
                    let _ = x.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut b, None);
                    v.push((from_wide(&b), x));
                }
            }
            CoTaskMemFree(Some(p as _));
        }
        v.sort_by_key(|x| x.0.starts_with("Microsoft"));
        v
    }
    fn open(mf: &Mf, act: &IMFActivate, mgr: &IMFDXGIDeviceManager, nv: &IMFMediaType, size: (u32, u32), fps: u32) -> Result<Enc> {
        unsafe {
            let t: IMFTransform = act.ActivateObject()?;
            let a = t.GetAttributes()?;
            a.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            t.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize)?;
            if let Ok(c) = t.cast::<ICodecAPI>() {
                // Wishes; an encoder may turn any of them down.
                let bits = bitrate(size.0, size.1, fps);
                for (k, v) in [
                    (&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32),
                    (&CODECAPI_AVEncCommonMeanBitRate, bits),
                    (&CODECAPI_AVEncMPVDefaultBPictureCount, 0),
                    (&CODECAPI_AVEncMPVGOPSize, fps * 4),
                ] {
                    let _ = c.SetValue(k, &number(v));
                }
            }
            t.SetOutputType(0, &h264(mf, size, fps)?, 0)?;
            t.SetInputType(0, nv, 0)?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Enc { ev: t.cast()?, t, act: act.clone(), room: 0, done: false })
        }
    }
    /// Take what is finished, without waiting.
    fn poll(&mut self, mf: &Mf, mut f: impl FnMut(&IMFTransform, IMFSample) -> Result<()>) -> Result<()> {
        unsafe {
            loop {
                let e = match self.ev.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                    Ok(e) => e,
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                    Err(e) => return Err(e),
                };
                e.GetStatus()?.ok()?;
                let k = MF_EVENT_TYPE(e.GetType()? as _);
                if k == METransformNeedInput {
                    self.room += 1;
                } else if k == METransformHaveOutput {
                    if let Some(s) = self.output(mf)? {
                        f(&self.t, s)?;
                    }
                } else if k == METransformDrainComplete {
                    self.done = true;
                } else if k == MEError {
                    return Err(E_FAIL.into());
                }
            }
        }
    }
    unsafe fn output(&self, mf: &Mf) -> Result<Option<IMFSample>> {
        unsafe {
            let i = self.t.GetOutputStreamInfo(0)?;
            let own = i.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
            let mut b = MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(if own { None } else { Some(mf.bytes(&vec![0; i.cbSize.max(1 << 20) as usize])?) }),
                ..Default::default()
            };
            let mut st = 0;
            let r = self.t.ProcessOutput(0, std::slice::from_mut(&mut b), &mut st);
            let s = ManuallyDrop::take(&mut b.pSample);
            ManuallyDrop::drop(&mut b.pEvents);
            match r {
                // It announces the picture again once the new type is set.
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.t.SetOutputType(0, &self.t.GetOutputAvailableType(0, 0)?, 0).map(|_| None),
                Err(e) => Err(e),
                Ok(_) => Ok(s),
            }
        }
    }
    fn feed(&mut self, s: &IMFSample) -> Result<()> {
        self.room = self.room.saturating_sub(1);
        unsafe { self.t.ProcessInput(0, s, 0) }
    }
    fn drain(&mut self, mf: &Mf, mut f: impl FnMut(&IMFTransform, IMFSample) -> Result<()>) -> Result<()> {
        unsafe {
            self.t.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.t.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        for _ in 0..2000 {
            self.poll(mf, &mut f)?;
            if self.done {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        Err(E_FAIL.into())
    }
}
impl Drop for Enc {
    fn drop(&mut self) {
        unsafe {
            let _ = self.t.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.act.ShutdownObject();
        }
    }
}
fn number(v: u32) -> VARIANT {
    let mut x = VARIANT::default();
    unsafe {
        let y = &mut *x.Anonymous.Anonymous;
        y.vt = VT_UI4;
        y.Anonymous.ulVal = v;
    }
    x
}
/// The two parameter sets a player needs before the first picture, from the start of an encoded stream.
fn header(d: &[u8]) -> Vec<u8> {
    let mut at: Vec<usize> = (0..d.len().saturating_sub(3)).filter(|&i| d[i..i + 3] == [0, 0, 1]).collect();
    at.push(d.len());
    let mut o = vec![];
    for w in at.windows(2) {
        let n = &d[w[0] + 3..w[1].max(w[0] + 3)];
        if matches!(n.first().map(|x| x & 31), Some(7 | 8)) {
            o.extend([0, 0, 0, 1]);
            o.extend_from_slice(&n[..n.len() - n.iter().rev().take_while(|x| **x == 0).count()]);
        }
    }
    o
}

/// The file being written: colour conversion, H.264, AAC, MP4.
struct Film<'a> {
    mf: &'a Mf,
    vdev: ID3D11VideoDevice,
    vctx: ID3D11VideoContext1,
    vp: Option<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor, (i32, i32))>,
    size: (u32, u32),
    fps: u32,
    alloc: IMFVideoSampleAllocatorEx,
    enc: Option<Enc>, // none: the sink writer encodes, on the CPU
    file: File<'a>,
    _mgr: IMFDXGIDeviceManager,
}
struct File<'a> {
    mf: &'a Mf,
    out: IMFSinkWriter,
    v: u32,
    a: Option<u32>,
    sound: bool,
    early: Vec<IMFSample>, // sound from before the first picture came out of the encoder
    open: bool,
}
impl<'a> File<'a> {
    fn new(mf: &'a Mf, path: &Path, sound: bool) -> Result<File<'a>> {
        unsafe {
            let a = mf.attrs()?;
            a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            Ok(File { mf, out: mf.writer(path, &a)?, v: 0, a: None, sound, early: vec![], open: false })
        }
    }
    fn begin(&mut self, t: &IMFMediaType, input: Option<&IMFMediaType>, how: Option<&IMFAttributes>) -> Result<()> {
        unsafe {
            self.v = self.out.AddStream(t)?;
            self.out.SetInputMediaType(self.v, input.unwrap_or(t), how)?;
            if self.sound {
                let pcm = |t: &IMFMediaType, sub: &GUID| -> Result<()> {
                    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                    t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                    t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
                    t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)
                };
                let t = self.mf.media()?;
                pcm(&t, &MFAudioFormat_AAC)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 20_000)?;
                let i = self.out.AddStream(&t)?;
                let t = self.mf.media()?;
                pcm(&t, &MFAudioFormat_PCM)?;
                t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE as u32 * 4)?;
                self.out.SetInputMediaType(i, &t, None)?;
                self.a = Some(i);
            }
            self.out.BeginWriting()?;
            self.open = true;
            for s in std::mem::take(&mut self.early) {
                self.out.WriteSample(self.a.unwrap_or(0), &s)?;
            }
            Ok(())
        }
    }
    /// An encoded picture. The first one also tells what kind of stream this is.
    fn put(&mut self, t: &IMFTransform, s: IMFSample) -> Result<()> {
        unsafe {
            if !self.open {
                let k = t.GetOutputCurrentType(0)?;
                if k.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).unwrap_or(0) == 0 {
                    let b = s.ConvertToContiguousBuffer()?;
                    let (mut p, mut n) = (std::ptr::null_mut(), 0);
                    b.Lock(&mut p, None, Some(&mut n))?;
                    let h = header(std::slice::from_raw_parts(p, n as usize));
                    b.Unlock()?;
                    k.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &h)?;
                }
                self.begin(&k, None, None)?;
            }
            self.out.WriteSample(self.v, &s)
        }
    }
}
impl<'a> Film<'a> {
    fn open(mf: &'a Mf, gpu: &Gpu, path: &Path, size: (u32, u32), fps: u32, sound: bool) -> Result<Film<'a>> {
        // Hardware encoders have a smallest size.
        if size.0 >= 256 && size.1 >= 160 {
            for (name, act) in Enc::list(mf, gpu) {
                // Some only say no once they get work: let each prove itself on one black frame.
                let r = Film::build(mf, gpu, path, size, fps, sound, Some(&act)).and_then(|mut f| f.proof(gpu)).and_then(|_| Film::build(mf, gpu, path, size, fps, sound, Some(&act)));
                if cfg!(any(test, feature = "fake-screen")) {
                    eprintln!("encoder: {name} {:?}", r.as_ref().err());
                }
                if r.is_ok() {
                    return r;
                }
            }
        }
        Film::build(mf, gpu, path, size, fps, sound, None)
    }
    fn build(mf: &'a Mf, gpu: &Gpu, path: &Path, size: (u32, u32), fps: u32, sound: bool, hard: Option<&IMFActivate>) -> Result<Film<'a>> {
        unsafe {
            let mgr = mf.manager(&gpu.dev)?;
            let nv = mf.media()?;
            look(&nv, &MFVideoFormat_NV12, size, fps)?;
            let mut file = File::new(mf, path, sound)?;
            let enc = match hard {
                Some(a) => Some(Enc::open(mf, a, &mgr, &nv, size, fps)?),
                None => {
                    let p = mf.attrs()?;
                    p.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32)?;
                    p.SetUINT32(&CODECAPI_AVEncCommonMeanBitRate, bitrate(size.0, size.1, fps))?;
                    p.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?; // less work, and pictures stay in step with the sound
                    file.begin(&h264(mf, size, fps)?, Some(&nv), Some(&p))?;
                    None
                }
            };
            let alloc = mf.allocator()?;
            alloc.SetDirectXManager(&mgr)?;
            let mut r = Err(E_FAIL.into());
            for bind in [D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0, D3D11_BIND_RENDER_TARGET.0] {
                let a = mf.attrs()?;
                a.SetUINT32(&MF_SA_D3D11_BINDFLAGS, bind as u32)?;
                a.SetUINT32(&MF_SA_D3D11_USAGE, D3D11_USAGE_DEFAULT.0 as u32)?;
                r = alloc.InitializeSampleAllocatorEx(2, 10, &a, &nv);
                if r.is_ok() {
                    break;
                }
            }
            r?;
            Ok(Film { mf, vdev: gpu.dev.cast()?, vctx: gpu.ctx.cast()?, vp: None, size, fps, alloc, enc, file, _mgr: mgr })
        }
    }
    fn proof(&mut self, gpu: &Gpu) -> Result<()> {
        let t = gpu.texture(self.size.0, self.size.1, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0)?;
        let f = Frame { tex: t, w: self.size.0 as i32, h: self.size.1 as i32, held: None };
        for i in 0.. {
            if self.free()? {
                break;
            }
            if i > 100 {
                return Err(E_FAIL.into());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let s = self.sample(gpu, &f, &f.area())?;
        self.video(s, 0)?;
        let (Some(e), file) = (&mut self.enc, &mut self.file) else { return Ok(()) };
        file.sound = false;
        e.drain(self.mf, |t, s| file.put(t, s))?;
        if file.open { Ok(()) } else { Err(E_FAIL.into()) }
    }
    /// Crop and convert one frame into a buffer the encoder can take, on the card.
    fn sample(&mut self, gpu: &Gpu, f: &Frame, crop: &RECT) -> Result<IMFSample> {
        let _ = gpu;
        unsafe {
            let s = self.alloc.AllocateSample()?;
            let b: IMFDXGIBuffer = s.GetBufferByIndex(0)?.cast()?;
            let mut p: Raw = std::ptr::null_mut();
            b.GetResource(&ID3D11Texture2D::IID, &mut p)?;
            let dst = ID3D11Texture2D::from_raw(p);
            let slice = b.GetSubresourceIndex()?;

            let mut d = D3D11_TEXTURE2D_DESC::default();
            f.tex.GetDesc(&mut d);
            let real = (d.Width as i32, d.Height as i32);
            if self.vp.as_ref().is_none_or(|v| v.2 != real) {
                let rate = DXGI_RATIONAL { Numerator: self.fps, Denominator: 1 };
                let e = self.vdev.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, InputFrameRate: rate, InputWidth: d.Width, InputHeight: d.Height,
                    OutputFrameRate: rate, OutputWidth: self.size.0, OutputHeight: self.size.1, Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
                })?;
                let v = self.vdev.CreateVideoProcessor(&e, 0)?;
                self.vctx.VideoProcessorSetStreamFrameFormat(&v, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
                self.vctx.VideoProcessorSetStreamAutoProcessingMode(&v, 0, false); // no vendor "enhancements"
                self.vctx.VideoProcessorSetStreamColorSpace1(&v, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
                self.vctx.VideoProcessorSetOutputColorSpace1(&v, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
                self.vp = Some((e, v, real));
            }
            let (e, v, _) = self.vp.as_ref().unwrap();
            let mut q = inter(crop, &f.area());
            if rw(&q) <= 0 {
                q = f.area();
            }
            let (ow, oh) = (self.size.0 as i32, self.size.1 as i32);
            // One leftover row or column is cut rather than squeezed in.
            if rw(&q) - ow == 1 {
                q.right -= 1;
            }
            if rh(&q) - oh == 1 {
                q.bottom -= 1;
            }
            // A window that changed its size keeps its shape inside the picture.
            let k = (ow as f64 / rw(&q) as f64).min(oh as f64 / rh(&q) as f64);
            let (w, h) = (((rw(&q) as f64 * k).round() as i32).min(ow), ((rh(&q) as f64 * k).round() as i32).min(oh));
            let (x, y) = ((ow - w) / 2 & !1, (oh - h) / 2 & !1);
            self.vctx.VideoProcessorSetStreamSourceRect(v, 0, true, Some(&q));
            self.vctx.VideoProcessorSetStreamDestRect(v, 0, true, Some(&rc(x, y, x + w, y + h)));

            let mut iv = None;
            let id = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { FourCC: 0, ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            self.vdev.CreateVideoProcessorInputView(&f.tex, e, &id, Some(&mut iv))?;
            let mut dd = D3D11_TEXTURE2D_DESC::default();
            dst.GetDesc(&mut dd);
            let mut od = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
            if dd.ArraySize > 1 {
                od.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2DARRAY;
                od.Anonymous.Texture2DArray = D3D11_TEX2D_ARRAY_VPOV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 };
            }
            let mut ov = None;
            self.vdev.CreateVideoProcessorOutputView(&dst, e, &od, Some(&mut ov))?;
            let mut st = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(iv), ..Default::default() };
            let r = self.vctx.VideoProcessorBlt(v, ov.as_ref(), 0, std::slice::from_ref(&st));
            ManuallyDrop::drop(&mut st.pInputSurface);
            r?;
            // The encoder reads the length, and the allocator hands buffers out with none.
            let b = s.GetBufferByIndex(0)?;
            b.SetCurrentLength(b.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            Ok(s)
        }
    }
    /// Write out what is finished. Is there room for another frame?
    fn free(&mut self) -> Result<bool> {
        let (Some(e), file) = (&mut self.enc, &mut self.file) else { return Ok(true) };
        e.poll(self.mf, |t, s| file.put(t, s))?;
        Ok(e.room > 0)
    }
    fn video(&mut self, s: IMFSample, n: i64) -> Result<()> {
        unsafe {
            s.SetSampleTime(n * 10_000_000 / self.fps as i64)?;
            s.SetSampleDuration(10_000_000 / self.fps as i64)?;
            match &mut self.enc {
                Some(e) => e.feed(&s),
                None => self.file.out.WriteSample(self.file.v, &s),
            }
        }
    }
    fn audio(&mut self, at: i64, pcm: &[[i16; 2]]) -> Result<()> {
        if pcm.is_empty() || !self.file.sound {
            return Ok(());
        }
        unsafe {
            let s = self.mf.bytes(std::slice::from_raw_parts(pcm.as_ptr() as *const u8, pcm.len() * 4))?;
            s.SetSampleTime(at * 10_000_000 / RATE)?;
            s.SetSampleDuration(pcm.len() as i64 * 10_000_000 / RATE)?;
            match self.file.a {
                Some(a) => self.file.out.WriteSample(a, &s),
                None => {
                    self.file.early.push(s);
                    Ok(())
                }
            }
        }
    }
    /// Outside: is there a file? Inside: did the encoder deliver everything?
    fn finish(mut self) -> Result<Result<()>> {
        let mut r = Ok(());
        if let Some(e) = &mut self.enc {
            let file = &mut self.file;
            r = e.drain(self.mf, |t, s| file.put(t, s));
        }
        // Whatever the encoder said, close the file around what did arrive.
        unsafe { self.file.out.Finalize() }?;
        Ok(r)
    }
}

// ---- sound ----

const RATE: i64 = 48_000;
/// Sound is written this late, so slow devices (Bluetooth) still make it into the mix.
const LATE: i64 = 3_000_000;
fn samples(t: i64) -> i64 {
    t.max(0) * RATE / 10_000_000
}

/// One source on the common time line. `buf[0]` belongs at sample `pos`.
#[derive(Default)]
struct Track {
    buf: VecDeque<[i16; 2]>,
    pos: i64,
}
impl Track {
    /// Put a packet where its time stamp says. Computer sound has gaps whenever nothing plays, and no two clocks agree.
    fn push(&mut self, at: Option<i64>, mut d: &[[i16; 2]]) {
        let end = self.pos + self.buf.len() as i64;
        let off = at.map_or(0, |a| a - end);
        if off.abs() > 1440 || (self.buf.is_empty() && off != 0) {
            if off > 0 {
                self.buf.extend(std::iter::repeat_n([0i16; 2], off.min(RATE * 10) as usize));
            } else {
                d = &d[(-off).min(d.len() as i64) as usize..];
            }
        } else if off > 240 {
            // Slow drift: one sample at a time, too small to hear.
            if let Some(x) = d.first() {
                self.buf.push_back(*x);
            }
        } else if off < -240 && !d.is_empty() {
            d = &d[1..];
        }
        self.buf.extend(d);
    }
    fn add(&mut self, out: &mut [[i16; 2]]) {
        let n = out.len().min(self.buf.len());
        for (o, s) in out.iter_mut().zip(self.buf.drain(..n)) {
            o[0] = o[0].saturating_add(s[0]);
            o[1] = o[1].saturating_add(s[1]);
        }
        self.pos += out.len() as i64;
    }
}

struct Ear {
    client: IAudioClient,
    cap: IAudioCaptureClient,
    id: String,
}
impl Ear {
    fn open(e: &IMMDeviceEnumerator, mic: bool) -> Result<Ear> {
        unsafe {
            let d = e.GetDefaultAudioEndpoint(if mic { eCapture } else { eRender }, eConsole)?;
            let client: IAudioClient = d.Activate(CLSCTX_ALL, None)?;
            let f = WAVEFORMATEX {
                wFormatTag: 1, nChannels: 2, nSamplesPerSec: RATE as u32, nAvgBytesPerSec: RATE as u32 * 4, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY | if mic { 0 } else { AUDCLNT_STREAMFLAGS_LOOPBACK };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 20_000_000, 0, &f, None)?;
            let cap = client.GetService()?;
            client.Start()?;
            Ok(Ear { client, cap, id: Ear::name(&d) })
        }
    }
    fn name(d: &IMMDevice) -> String {
        unsafe {
            let Ok(p) = d.GetId() else { return String::new() };
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            s
        }
    }
    /// Hand over every waiting packet with its position on the time line.
    fn read(&self, t0: i64, mut f: impl FnMut(Option<i64>, &[[i16; 2]])) -> Result<()> {
        const QUIET: [[i16; 2]; 4800] = [[0; 2]; 4800];
        unsafe {
            while self.cap.GetNextPacketSize()? > 0 {
                let (mut p, mut n, mut fl, mut qpc) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                self.cap.GetBuffer(&mut p, &mut n, &mut fl, None, Some(&mut qpc))?;
                let at = (fl & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0).then(|| (qpc as i64 - t0) * RATE / 10_000_000);
                if p.is_null() || fl & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    f(at, &QUIET[..(n as usize).min(QUIET.len())]);
                } else {
                    f(at, std::slice::from_raw_parts(p as *const [i16; 2], n as usize));
                }
                self.cap.ReleaseBuffer(n)?;
            }
        }
        Ok(())
    }
}
impl Drop for Ear {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

struct Line {
    mic: bool,
    ear: Option<Ear>,
    track: Track,
}
struct Mixer {
    devs: Option<IMMDeviceEnumerator>,
    lines: Vec<Line>,
    out: Vec<[i16; 2]>,
    pos: i64,
}
impl Mixer {
    fn open(flags: u32) -> Mixer {
        let mut m = Mixer { devs: None, lines: vec![], out: vec![], pos: 0 };
        if flags & (SOUND | MIC) == 0 {
            return m;
        }
        m.devs = com(&MMDeviceEnumerator).ok();
        for (bit, mic, no) in [(SOUND, false, "no-sound"), (MIC, true, "no-mic")] {
            if flags & bit != 0 {
                let ear = m.devs.as_ref().and_then(|d| Ear::open(d, mic).ok());
                if ear.is_none() {
                    say(no);
                }
                m.lines.push(Line { mic, ear, track: Track::default() });
            }
        }
        m
    }
    fn on(&self) -> bool {
        !self.lines.is_empty()
    }
    fn drop_all(&mut self) {
        for l in &mut self.lines {
            if l.ear.as_ref().is_some_and(|e| e.read(0, |_, _| {}).is_err()) {
                l.ear = None;
            }
        }
    }
    fn begin(&mut self, t0: i64) {
        self.drop_all();
        self.follow(t0);
    }
    /// True when a device went away.
    fn pump(&mut self, t0: i64) -> bool {
        let mut lost = false;
        for l in &mut self.lines {
            let t = &mut l.track;
            if l.ear.as_ref().is_some_and(|e| e.read(t0, |at, d| t.push(at, d)).is_err()) {
                l.ear = None; // unplugged; `follow` looks for the next one
                lost = true;
            }
        }
        lost
    }
    /// Stay on the default device when headphones come and go.
    fn follow(&mut self, t0: i64) {
        let Some(d) = &self.devs else { return };
        for l in &mut self.lines {
            let cur = unsafe { d.GetDefaultAudioEndpoint(if l.mic { eCapture } else { eRender }, eConsole) }.map(|x| Ear::name(&x)).unwrap_or_default();
            if !cur.is_empty() && l.ear.as_ref().is_none_or(|e| e.id != cur) {
                if let Some(e) = l.ear.take() {
                    let t = &mut l.track;
                    let _ = e.read(t0, |at, d| t.push(at, d));
                }
                l.ear = Ear::open(d, l.mic).ok();
            }
        }
    }
    /// Hand everything up to sample `to` over, a second at a time.
    fn write(&mut self, film: &mut Film, to: i64) -> Result<()> {
        while self.pos < to {
            let (at, pcm) = self.take(to.min(self.pos + RATE));
            film.audio(at, pcm)?;
        }
        Ok(())
    }
    /// Everything up to sample `to`, mixed.
    fn take(&mut self, to: i64) -> (i64, &[[i16; 2]]) {
        let at = self.pos;
        self.out.clear();
        self.out.resize((to - at).max(0) as usize, [0; 2]);
        for l in &mut self.lines {
            l.track.add(&mut self.out);
        }
        self.pos += self.out.len() as i64;
        (at, &self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_survives_the_command_line() {
        let j = Job { out: "C:\\a b\\ç.mp4".into(), thumb: "t.jpg".into(), hwnd: 77, at: rc(-1920, 10, -5, 900), fps: 60, flags: 5 };
        assert_eq!(Job::parse(&j.args()[1..]), Some(j));
        assert_eq!(Job::parse(&["1,2".into()]), None);
    }
    #[test]
    fn sizes_are_even_and_fit_the_encoder() {
        assert_eq!(fit(1921, 1081), (1920, 1080));
        assert_eq!((fit(32, 32), fit(2160, 3840)), ((48, 48), (2160, 3840)));
        assert_eq!(fit(5120, 1440), (4096, 1152));
        assert_eq!(fit(1, 1), (48, 48));
    }
    #[test]
    fn parameter_sets_are_found() {
        assert_eq!(header(&[0, 0, 0, 1, 9, 16, 0, 0, 0, 1, 0x67, 5, 6, 0, 0, 1, 0x68, 7, 0, 0, 0, 1, 0x65, 1, 2]), [0, 0, 0, 1, 0x67, 5, 6, 0, 0, 0, 1, 0x68, 7]);
        assert!(header(&[0, 0, 1]).is_empty() && header(&[]).is_empty());
    }
    #[test]
    fn sound_lands_where_its_clock_says() {
        let one = |v: i16, n: usize| vec![[v, v]; n];
        let mut t = Track::default();
        t.push(Some(-300), &one(1, 480)); // began before the recording did
        assert_eq!((t.buf.len(), t.buf[0]), (180, [1, 1]));
        t.push(Some(180 + 100), &one(2, 480)); // jitter: joined without a gap
        assert_eq!(t.buf.len(), 660);
        t.push(Some(660 + 4800), &one(3, 480)); // silence in between
        assert_eq!((t.buf.len(), t.buf[700], t.buf[5460]), (5940, [0, 0], [3, 3]));
        let mut o = one(32760, 5940);
        t.add(&mut o);
        assert_eq!((o[0], o[200], o[700], t.pos), ([32761, 32761], [32762, 32762], [32760, 32760], 5940));
        t.add(&mut one(0, 1000)); // nothing left: time goes on
        t.push(Some(6000), &one(4, 480)); // late
        assert_eq!((t.pos, t.buf.len()), (6940, 0));
        t.push(Some(6900), &one(5, 480));
        assert_eq!(t.buf.len(), 440);
    }
    #[test]
    fn drift_is_absorbed_sample_by_sample() {
        // A device that runs 0.02 % fast for ten minutes
        let mut t = Track::default();
        let (mut real, mut worst) = (0f64, 0i64);
        for _ in 0..60_000 {
            t.push(Some(real as i64), &[[1, 1]; 480]);
            real += 480.0 * 0.9998;
            worst = worst.max((t.pos + t.buf.len() as i64 - real as i64).abs());
            t.add(&mut vec![[0, 0]; 480.min(t.buf.len())]);
        }
        assert!(worst < 260, "off by {worst}");
        assert!(t.buf.iter().all(|s| s[0] == 1));
    }

    struct Played {
        times: Vec<i64>,
        first: Img,
        end: Img,
        peak: i16,
        sound: i64,
    }
    /// Decode a file the way a player would.
    fn play(p: &Path) -> Played {
        unsafe {
            let mf = Mf::load().unwrap();
            let a = MFCreateSourceReaderFromURL(&HSTRING::from(p), None).unwrap();
            let (v, s) = (MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32);
            let t = mf.media().unwrap();
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).unwrap();
            a.SetCurrentMediaType(v, None, &t).unwrap();
            let d = a.GetNativeMediaType(v, 0).unwrap().GetUINT64(&MF_MT_FRAME_SIZE).unwrap();
            let (w, h) = ((d >> 32) as i32, d as u32 as i32);
            let read = |n: u32| {
                let (mut fl, mut at, mut x) = (0, 0, None);
                a.ReadSample(n, 0, None, Some(&mut fl), Some(&mut at), Some(&mut x)).unwrap();
                (fl & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0, at, x)
            };
            let img = |x: &IMFSample| {
                let b = x.ConvertToContiguousBuffer().unwrap();
                let (mut p, mut n) = (std::ptr::null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut n)).unwrap();
                let d = std::slice::from_raw_parts(p, n as usize);
                let st = (w + 15) & !15; // decoders pad both sides to 16
                let rows = n as i32 * 2 / 3 / st;
                let mut i = Img::new(w, h);
                for y in 0..h {
                    for x in 0..w {
                        let l = 1.164 * (d[(y * st + x) as usize] as f32 - 16.0);
                        let c = ((rows + y / 2) * st + (x & !1)) as usize;
                        let (u, v) = (d[c] as f32 - 128.0, d[c + 1] as f32 - 128.0);
                        let f = |v: f32| v.round().clamp(0.0, 255.0) as u32;
                        i.px[(y * w + x) as usize] = 0xff00_0000 | f(l + 1.793 * v) << 16 | f(l - 0.213 * u - 0.533 * v) << 8 | f(l + 2.112 * u);
                    }
                }
                b.Unlock().unwrap();
                i
            };
            let mut o = Played { times: vec![], first: Img::new(1, 1), end: Img::new(1, 1), peak: 0, sound: 0 };
            let mut keep = None;
            loop {
                let (end, at, x) = read(v);
                if let Some(x) = x {
                    if o.times.is_empty() {
                        o.first = img(&x);
                    }
                    o.times.push(at);
                    keep = Some(x);
                }
                if end {
                    break;
                }
            }
            o.end = img(&keep.unwrap());
            let t = mf.media().unwrap();
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).unwrap();
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).unwrap();
            if a.SetCurrentMediaType(s, None, &t).is_ok() {
                loop {
                    let (end, at, x) = read(s);
                    if let Some(x) = x {
                        let b = x.ConvertToContiguousBuffer().unwrap();
                        let (mut p, mut n) = (std::ptr::null_mut(), 0);
                        b.Lock(&mut p, None, Some(&mut n)).unwrap();
                        let d = std::slice::from_raw_parts(p as *const i16, n as usize / 2);
                        o.peak = o.peak.max(d.iter().map(|x| x.saturating_abs()).max().unwrap_or(0));
                        b.Unlock().unwrap();
                        o.sound = at + n as i64 / 4 * 10_000_000 / RATE;
                    }
                    if end {
                        break;
                    }
                }
            }
            o
        }
    }
    fn near(a: u32, b: u32) -> bool {
        (0..3).all(|i| (a >> (8 * i) & 255).abs_diff(b >> (8 * i) & 255) <= 6)
    }
    /// Hardware and software encoder: right size, colours, timing and sound, also with holes between the frames.
    #[test]
    fn films_play_back() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mf = Mf::load().unwrap();
        let gpu = Gpu::new(unsafe { MonitorFromRect(&rc(0, 0, 9, 9), MONITOR_DEFAULTTONEAREST) }).unwrap();
        let _ = std::fs::create_dir_all("target/shots");
        for (n, soft, w, h) in [("hard", false, 1280, 720), ("odd", false, 838, 602), ("soft", true, 1280, 720), ("tiny", false, 66, 48), ("least", false, 48, 48), ("tall", true, 2160, 3840)] {
            let p = PathBuf::from(format!("target/shots/{n}.mp4"));
            let mut f = if soft { Film::build(&mf, &gpu, &p, (w, h), 60, true, None) } else { Film::open(&mf, &gpu, &p, (w, h), 60, true) }.unwrap();
            let paint = |a: u32, b: u32| {
                let (tw, th) = (w + 100, h + 60);
                let px: Vec<u32> = (0..tw * th).map(|i| if i % tw < 50 + w / 2 { a } else { b }).collect();
                let t = gpu.texture(tw, th, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0).unwrap();
                unsafe { gpu.ctx.UpdateSubresource(&t, 0, None, px.as_ptr() as _, tw * 4, 0) };
                Frame { tex: t, w: tw as i32, h: th as i32, held: None }
            };
            let (a, b) = (paint(0xff3060c0, 0xffd04020), paint(0xfff0f0f0, 0xff101010));
            let crop = rc(50, 30, 50 + w as i32, 30 + h as i32);
            let at: Vec<i64> = (0..60).chain([90, 120, 121, 180]).collect();
            for n in &at {
                let s = loop {
                    if !f.free().unwrap() {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    match f.sample(&gpu, if *n < 90 { &a } else { &b }, &crop) {
                        Ok(s) => break s,
                        Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => std::thread::sleep(std::time::Duration::from_millis(5)),
                        Err(e) => panic!("{e}"),
                    }
                };
                f.video(s, *n).unwrap();
            }
            for i in 0..30 {
                let d: Vec<[i16; 2]> = (0..4800).map(|x| [((x as f32 * 0.0576).sin() * 9000.0) as i16; 2]).collect();
                f.audio(i * 4800, &d).unwrap();
            }
            f.finish().unwrap().unwrap();
            let o = play(&p);
            eprintln!("{n}: {} frames, {} bytes, sound {} ms, peak {}", o.times.len(), p.metadata().unwrap().len(), o.sound / 10_000, o.peak);
            assert_eq!((o.first.w, o.first.h), (w as i32, h as i32));
            assert_eq!(o.times.len(), at.len());
            assert!(o.times.iter().zip(&at).all(|(t, n)| (t - n * 10_000_000 / 60).abs() < 20_000), "{:?}", &o.times[55..]);
            let (l, r_, y) = (w as i32 / 4, w as i32 * 3 / 4, h as i32 / 2);
            for (i, l_, r) in [(&o.first, 0x3060c0, 0xd04020), (&o.end, 0xf0f0f0, 0x101010)] {
                assert!(near(i.at(l, y), l_) && near(i.at(r_, y), r), "{:06x} {:06x}", i.at(l, y), i.at(r_, y));
            }
            assert!((o.sound - 30_000_000).abs() < 1_000_000 && (8000..10000).contains(&o.peak));
        }
    }
    /// Over 4 GB, still closed properly? Writes and deletes 4.4 GB. Run after `films_play_back`.
    #[test]
    #[ignore]
    fn long_files_close() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mf = Mf::load().unwrap();
            let a = MFCreateSourceReaderFromURL(&HSTRING::from("target/shots/hard.mp4"), None).unwrap();
            let v = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            let k = a.GetNativeMediaType(v, 0).unwrap();
            let mut x = None;
            a.ReadSample(v, 0, None, Some(&mut 0), Some(&mut 0), Some(&mut x)).unwrap();
            let b = x.unwrap().ConvertToContiguousBuffer().unwrap();
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            b.Lock(&mut p, None, Some(&mut n)).unwrap();
            let mut d = std::slice::from_raw_parts(p, n as usize).to_vec();
            b.Unlock().unwrap();
            d.extend([0, 0, 0, 1, 12]); // a filler unit, which players skip
            d.resize(10 << 20, 255);
            d.push(128);
            let q = Path::new("target/shots/long.mp4");
            let mut f = File::new(&mf, q, false).unwrap();
            f.begin(&k, None, None).unwrap();
            for i in 0..450i64 {
                let s = mf.bytes(&d).unwrap();
                s.SetSampleTime(i * 10_000_000).unwrap();
                s.SetSampleDuration(10_000_000).unwrap();
                f.out.WriteSample(f.v, &s).unwrap();
                f.out.NotifyEndOfSegment(f.v).unwrap();
            }
            let r = f.out.Finalize();
            drop(f);
            let (len, o) = (q.metadata().unwrap().len(), std::panic::catch_unwind(|| play(q)));
            std::fs::remove_file(q).unwrap();
            r.unwrap();
            let o = o.unwrap();
            eprintln!("{len} bytes, {} frames, last at {} s", o.times.len(), o.times.last().unwrap() / 10_000_000);
            assert!(len > 4 << 30 && o.times.len() == 450 && near(o.end.at(300, 300), 0x3060c0));
        }
    }
    /// `ENS_FILM=x.mp4 cargo test look_at -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn look_at_a_film() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let p = PathBuf::from(std::env::var_os("ENS_FILM").unwrap());
        let o = play(&p);
        let d: Vec<i64> = o.times.windows(2).map(|w| (w[1] - w[0]) / 10_000).collect();
        let mut h = std::collections::BTreeMap::new();
        d.iter().for_each(|x| *h.entry(*x).or_insert(0) += 1);
        eprintln!("{}x{} frames {} first {} ms last {} ms sound {} ms peak {} gaps(ms:count) {h:?}", o.first.w, o.first.h, o.times.len(), o.times[0] / 10_000, o.times.last().unwrap() / 10_000, o.sound / 10_000, o.peak);
        if std::env::var_os("ENS_PNG").is_some() {
            std::fs::write(p.with_extension("1.png"), o.first.png(1.0, true)).unwrap();
            std::fs::write(p.with_extension("2.png"), o.end.png(1.0, true)).unwrap();
        }
    }
    /// Opens the microphone, counts, keeps nothing.
    #[test]
    #[ignore]
    fn microphone_opens() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let e: IMMDeviceEnumerator = com(&MMDeviceEnumerator).unwrap();
            let r = Ear::open(&e, true).unwrap();
            let t0 = now();
            std::thread::sleep(std::time::Duration::from_millis(600));
            let (mut n, mut late) = (0, 0);
            r.read(t0, |at, d| {
                n += d.len();
                late = late.max(samples(now() - t0) - at.unwrap_or(0) - d.len() as i64);
            })
            .unwrap();
            eprintln!("{n} samples, newest {late} behind");
            assert!(n > 20_000);
        }
    }
}
