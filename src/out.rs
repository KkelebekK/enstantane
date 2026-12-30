//! Where captures go: clipboard, files, drag-out, the Windows share sheet.
use crate::cfg;
use crate::img::Img;
use crate::sys::*;
use std::path::{Path, PathBuf};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

// ---- clipboard ----

struct Clip;
impl Clip {
    fn open(owner: HWND) -> Option<Clip> {
        for _ in 0..12 {
            if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
                return Some(Clip);
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        None
    }
    fn put(&self, fmt: u32, parts: &[&[u8]]) -> bool {
        unsafe {
            let n: usize = parts.iter().map(|p| p.len()).sum();
            let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, n) else { return false };
            let mut p = GlobalLock(g) as *mut u8;
            if p.is_null() {
                return false;
            }
            for s in parts {
                std::ptr::copy_nonoverlapping(s.as_ptr(), p, s.len());
                p = p.add(s.len());
            }
            let _ = GlobalUnlock(g);
            SetClipboardData(fmt, Some(HANDLE(g.0))).is_ok()
        }
    }
    fn get(&self, fmt: u32) -> Option<Vec<u8>> {
        unsafe {
            let h = HGLOBAL(GetClipboardData(fmt).ok()?.0);
            let p = GlobalLock(h) as *const u8;
            if p.is_null() {
                return None;
            }
            let v = std::slice::from_raw_parts(p, GlobalSize(h)).to_vec();
            let _ = GlobalUnlock(h);
            Some(v)
        }
    }
}
impl Drop for Clip {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}
fn raw<T>(v: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, size_of::<T>()) }
}
fn raw16(v: &[u16]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2) }
}

pub fn copy_text(owner: HWND, s: &str) -> bool {
    let Some(c) = Clip::open(owner) else { return false };
    unsafe {
        let _ = EmptyClipboard();
    }
    c.put(CF_UNICODETEXT.0 as u32, &[raw16(&wide(&s.replace('\n', "\r\n")))])
}
pub fn clipboard_text() -> Option<String> {
    let c = Clip::open(HWND::default())?;
    let b = c.get(CF_UNICODETEXT.0 as u32)?;
    let v: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some(from_wide(&v))
}

/// PNG for apps that understand it, DIBV5 for everything else, and a file for chat apps.
pub fn copy_image(owner: HWND, img: &Img, scale: f32) -> bool {
    let small = downscaled(img, scale);
    let (img, scale) = small.as_ref().map_or((img, scale), |i| (i, 1.0));
    let png = img.png(scale, true);
    let file = if cfg::read(|c| c.image_only) { None } else { temp_file(&default_name(), "png", &png) };
    let Some(c) = Clip::open(owner) else { return false };
    unsafe {
        let _ = EmptyClipboard();
        let ok = c.put(RegisterClipboardFormatW(w!("PNG")), &[&png]);
        let hd = BITMAPV5HEADER {
            bV5Size: size_of::<BITMAPV5HEADER>() as u32,
            bV5Width: img.w,
            bV5Height: img.h,
            bV5Planes: 1,
            bV5BitCount: 32,
            bV5Compression: BI_BITFIELDS,
            bV5SizeImage: (img.w * img.h * 4) as u32,
            bV5RedMask: 0xff0000,
            bV5GreenMask: 0xff00,
            bV5BlueMask: 0xff,
            bV5AlphaMask: 0xff00_0000,
            bV5CSType: 0x7352_4742, // 'sRGB'
            bV5Intent: 4,
            ..Default::default()
        };
        let mut parts: Vec<&[u8]> = vec![raw(&hd)];
        for y in (0..img.h).rev() {
            let o = (y * img.w * 4) as usize;
            parts.push(&img.bytes()[o..o + img.w as usize * 4]);
        }
        let ok = c.put(CF_DIBV5.0 as u32, &parts) || ok;
        if let Some(f) = file {
            put_file(&c, &f);
        }
        ok
    }
}

pub const IMAGE_EXT: [&str; 11] = ["png", "jpg", "jpeg", "bmp", "gif", "webp", "tif", "tiff", "heic", "avif", "ico"];
pub fn is_image(p: &Path) -> bool {
    p.extension().is_some_and(|e| IMAGE_EXT.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

pub fn clipboard_image() -> Option<(Img, f32)> {
    let (file, png, dib) = {
        let c = Clip::open(HWND::default())?;
        unsafe {
            let mut file = None;
            if let Ok(h) = GetClipboardData(CF_HDROP.0 as u32) {
                let mut b = [0u16; 1024];
                if DragQueryFileW(HDROP(h.0), 0, Some(&mut b)) > 0 {
                    file = Some(PathBuf::from(from_wide(&b))).filter(|p| is_image(p));
                }
            }
            let png = if file.is_none() { c.get(RegisterClipboardFormatW(w!("PNG"))) } else { None };
            let dib = if file.is_none() && png.is_none() { c.get(CF_DIB.0 as u32) } else { None };
            (file, png, dib)
        }
    };
    if let Some(f) = file {
        return Img::load(&f, crate::img::OPEN).ok();
    }
    if let Some(p) = png {
        return Img::decode(&p, crate::img::OPEN).ok();
    }
    // Wrap the packed DIB in a BMP header and let WIC deal with the variants.
    let d = dib.filter(|d| d.len() > 40)?;
    let at = |o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
    let (hs, bits, comp, used) = (at(0), u16::from_le_bytes([d[14], d[15]]) as u32, at(16), at(32));
    let table = if bits <= 8 { 4 * if used > 0 { used } else { 1 << bits } } else if comp == 3 && hs == 40 { 12 } else { 0 };
    let mut b = Vec::with_capacity(d.len() + 14);
    b.extend_from_slice(b"BM");
    b.extend_from_slice(&(d.len() as u32 + 14).to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&(14 + hs + table).to_le_bytes());
    b.extend_from_slice(&d);
    let mut r = Img::decode(&b, crate::img::OPEN).ok()?;
    r.0.px.iter_mut().for_each(|p| *p |= 0xff00_0000);
    Some(r)
}

/// Half-size (or whatever the monitor scale is) copy when "save at 100%" is on.
fn downscaled(img: &Img, scale: f32) -> Option<Img> {
    (cfg::read(|c| c.downscale) && scale > 1.01).then(|| img.resize((img.w as f32 / scale).round() as i32, (img.h as f32 / scale).round() as i32))
}

// ---- names ----

fn expand(pat: &str, num: u32) -> String {
    let t = unsafe { GetLocalTime() };
    let months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mut s = pat.to_string();
    for (k, v) in [
        ("%year", format!("{:04}", t.wYear)),
        ("%month", months[(t.wMonth as usize).clamp(1, 12) - 1].to_string()),
        ("%mo", format!("{:02}", t.wMonth)),
        ("%mi", format!("{:02}", t.wMinute)),
        ("%y", format!("{:02}", t.wYear % 100)),
        ("%d", format!("{:02}", t.wDay)),
        ("%h", format!("{:02}", t.wHour)),
        ("%s", format!("{:02}", t.wSecond)),
        ("%###", format!("{num:03}")),
        ("%##", format!("{num:02}")),
        ("%#", num.to_string()),
    ] {
        s = s.replace(k, &v);
    }
    s
}
fn clean(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '-' } else { c }).collect();
    let s = s.trim().trim_end_matches('.').to_string();
    let stem = s.split('.').next().unwrap_or("").to_uppercase();
    let dev = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    if dev { format!("_{s}") } else { s }
}
pub fn default_name() -> String {
    let c = cfg::get();
    let n = clean(&expand(&c.name, c.number));
    if n.is_empty() {
        clean(&expand(&format!("{} %year-%mo-%d %h.%mi.%s", crate::lang::t("Screenshot")), 0))
    } else {
        n
    }
}
pub fn folder() -> PathBuf {
    let c = cfg::get();
    let p = PathBuf::from(&c.folder);
    if !c.folder.is_empty() && (p.is_dir() || std::fs::create_dir_all(&p).is_ok()) {
        return p;
    }
    known(&FOLDERID_Screenshots).or_else(|| known(&FOLDERID_Pictures)).or_else(|| known(&FOLDERID_Desktop)).unwrap_or_default()
}
fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_CREATE, None).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}
fn free(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let mut p = dir.join(format!("{name}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{name} {n}.{ext}"));
        n += 1;
    }
    p
}

/// Write to the configured folder. The auto number only advances on success.
pub fn save(img: &Img, scale: f32) -> std::io::Result<PathBuf> {
    let c = cfg::get();
    let p = place(folder(), &default_name(), if c.jpeg { "jpg" } else { "png" })?;
    save_to(img, scale, &p)?;
    if c.name.contains("%#") {
        cfg::set(|c| c.number = c.number.saturating_add(1));
    }
    Ok(p)
}
/// A free name in the folder, below the subfolder from the settings.
fn place(mut dir: PathBuf, name: &str, ext: &str) -> std::io::Result<PathBuf> {
    let c = cfg::get();
    for part in expand(&c.subfolder, c.number).split(['/', '\\']) {
        let part = clean(part);
        if !part.is_empty() && part != "." && part != ".." {
            dir.push(part);
        }
    }
    std::fs::create_dir_all(&dir)?;
    Ok(free(&dir, name, ext))
}
/// Recordings go to the chosen folder, or to Videos\\Enstantane.
pub fn film_folder() -> PathBuf {
    if cfg::read(|c| !c.folder.is_empty()) {
        return folder();
    }
    let Some(p) = known(&FOLDERID_Videos).map(|p| p.join("Enstantane")) else { return folder() };
    let _ = std::fs::create_dir_all(&p);
    p
}
pub fn film_path() -> std::io::Result<PathBuf> {
    let name = clean(&expand(&format!("{} %year-%mo-%d %h.%mi.%s", crate::lang::t("Recording")), 0));
    place(film_folder(), &name, "mp4")
}
/// A name for a throwaway file that does not exist yet.
pub fn temp_name(name: &str, ext: &str) -> PathBuf {
    let _ = std::fs::create_dir_all(temp_dir());
    free(&temp_dir(), name, ext)
}
/// Put an existing file on the clipboard, as Explorer does.
pub fn copy_file(owner: HWND, p: &Path) -> bool {
    let Some(c) = Clip::open(owner) else { return false };
    unsafe {
        let _ = EmptyClipboard();
    }
    put_file(&c, p)
}
fn put_file(c: &Clip, p: &Path) -> bool {
    let df = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, fWide: true.into(), ..Default::default() };
    let mut names = wide(&p.to_string_lossy());
    names.push(0);
    c.put(CF_HDROP.0 as u32, &[raw(&df), raw16(&names)])
}
pub fn save_to(img: &Img, scale: f32, p: &Path) -> std::io::Result<()> {
    let small = downscaled(img, scale);
    let (img, scale) = small.as_ref().map_or((img, scale), |i| (i, 1.0));
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let tmp = p.with_extension("part");
    let r = if ext == "jpg" || ext == "jpeg" {
        img.jpeg(&tmp, 0.92).map_err(|e| std::io::Error::other(e.message()))
    } else {
        std::fs::write(&tmp, img.png(scale, false))
    };
    r.and_then(|_| std::fs::rename(&tmp, p)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}
pub fn save_dialog(owner: HWND) -> Option<PathBuf> {
    unsafe {
        let d: IFileSaveDialog = com(&FileSaveDialog).ok()?;
        let (n1, p1, n2, p2) = (wide("PNG"), wide("*.png"), wide("JPEG"), wide("*.jpg"));
        let f = |n: &Vec<u16>, p: &Vec<u16>| Common::COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) };
        d.SetFileTypes(&[f(&n1, &p1), f(&n2, &p2)]).ok()?;
        d.SetFileTypeIndex(if cfg::read(|c| c.jpeg) { 2 } else { 1 }).ok()?;
        d.SetDefaultExtension(w!("png")).ok()?;
        d.SetFileName(&HSTRING::from(default_name())).ok()?;
        if let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder().as_path()), None) {
            let _ = d.SetDefaultFolder(&i);
        }
        d.Show(Some(owner)).ok()?;
        item_path(&d.GetResult().ok()?)
    }
}
fn item_path(i: &IShellItem) -> Option<PathBuf> {
    unsafe {
        let p = i.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}
pub fn open_dialog(owner: HWND, folder: bool) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = com(&FileOpenDialog).ok()?;
        let (n, p) = (wide(crate::lang::t("Images")), wide(&IMAGE_EXT.map(|e| format!("*.{e}")).join(";")));
        if folder {
            d.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        } else {
            d.SetFileTypes(&[Common::COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) }]).ok()?;
        }
        d.Show(Some(owner)).ok()?;
        item_path(&d.GetResult().ok()?)
    }
}

// ---- temp files, drag, share ----

fn temp_dir() -> PathBuf {
    std::env::temp_dir().join("Enstantane")
}
/// A throwaway file for the clipboard, drag-out and sharing.
pub fn temp_file(name: &str, ext: &str, data: &[u8]) -> Option<PathBuf> {
    clean_temp(false);
    let d = temp_dir();
    std::fs::create_dir_all(&d).ok()?;
    let p = free(&d, name, ext);
    std::fs::write(&p, data).ok()?;
    Some(p)
}
/// Drop files older than a day; keep the folder under 60 files.
pub fn clean_temp(all_old: bool) {
    let Ok(rd) = std::fs::read_dir(temp_dir()) else { return };
    let mut v: Vec<(std::time::SystemTime, PathBuf)> =
        rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    let max = std::time::Duration::from_secs(if all_old { 6 } else { 24 } * 3600);
    for (i, (t, p)) in v.iter().enumerate() {
        if i >= 60 || t.elapsed().is_ok_and(|e| e > max) {
            let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
        }
    }
}
/// Blocks until the drop. True when something accepted the file.
pub fn drag_file(h: HWND, p: &Path) -> bool {
    unsafe {
        let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(p), None) else { return false };
        let Ok(d) = i.BindToHandler::<_, IDataObject>(None, &BHID_DataObject) else { return false };
        SHDoDragDrop(Some(h), &d, None, DROPEFFECT_COPY).is_ok_and(|e| e != DROPEFFECT_NONE)
    }
}
pub fn recycle(p: &Path) {
    unsafe {
        let mut from = wide(&p.to_string_lossy());
        from.push(0);
        let mut op = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: PCWSTR(from.as_ptr()),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
            ..Default::default()
        };
        let _ = SHFileOperationW(&mut op);
    }
}
pub fn open(target: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL);
    }
}
pub fn reveal(p: &Path) {
    unsafe {
        let a = format!("/select,\"{}\"", p.display());
        let exe = std::path::Path::new(&std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("explorer.exe");
        ShellExecuteW(None, w!("open"), &HSTRING::from(exe.as_path()), &HSTRING::from(a), None, SW_SHOWNORMAL);
    }
}

thread_local!(static SHARES: std::cell::RefCell<Option<(windows::ApplicationModel::DataTransfer::DataTransferManager, i64)>> = const { std::cell::RefCell::new(None) });
/// Windows share sheet for one image file.
pub fn share(h: HWND, p: &Path) -> windows::core::Result<()> {
    use windows::core::Interface;
    use windows::ApplicationModel::DataTransfer::*;
    use windows::Foundation::TypedEventHandler;
    use windows::Storage::{IStorageItem, StorageFolder};
    unsafe {
        let f: IDataTransferManagerInterop = windows::core::factory::<DataTransferManager, IDataTransferManagerInterop>()?;
        let m: DataTransferManager = f.GetForWindow(h)?;
        // The sheet wants a WinRT list of storage items; a folder holding only a copy of the file is the
        // simplest way to get one.
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
        let dir = temp_dir().join(format!("share-{ms}"));
        let _ = std::fs::create_dir_all(&dir);
        // A second name for the same data where the drive allows it; recordings can be large.
        let (from, to) = (p.to_path_buf(), dir.join(p.file_name().unwrap_or_default()));
        let there = std::sync::Arc::new(std::sync::Mutex::new(std::fs::hard_link(&from, &to).is_ok()));
        let path = HSTRING::from(dir.as_path());
        // One request handler per window: an older one would hand out the previous picture.
        if let Some((m, token)) = SHARES.with(|s| s.borrow_mut().take()) {
            let _ = m.RemoveDataRequested(token);
        }
        let token = m.DataRequested(&TypedEventHandler::<DataTransferManager, DataRequestedEventArgs>::new(move |_, a| {
            if let Some(a) = a.as_ref() {
                let q = a.Request()?;
                let d = q.Data()?;
                d.Properties()?.SetTitle(&HSTRING::from("Enstantane"))?;
                let def = q.GetDeferral()?;
                let (path, from, to, there) = (path.clone(), from.clone(), to.clone(), there.clone());
                // Both objects are agile WinRT objects; the crate just cannot know that.
                let held = Held(d, def);
                worker(move || {
                    let Held(d, def) = held.get();
                    let _ = (|| -> windows::core::Result<()> {
                        if let Ok(mut there) = there.lock() {
                            if !*there {
                                std::fs::copy(&from, &to)?;
                                *there = true;
                            }
                        }
                        let v = StorageFolder::GetFolderFromPathAsync(&path)?.join()?.GetItemsAsyncOverloadDefaultStartAndCount()?.join()?;
                        d.SetStorageItemsReadOnly(&v.cast::<windows_collections::IIterable<IStorageItem>>()?)
                    })();
                    let _ = def.Complete();
                });
            }
            Ok(())
        }))?;
        SHARES.with(|s| *s.borrow_mut() = Some((m, token)));
        f.ShowShareUIForWindow(h)
    }
}

struct Held(windows::ApplicationModel::DataTransfer::DataPackage, windows::ApplicationModel::DataTransfer::DataRequestDeferral);
unsafe impl Send for Held {}
impl Held {
    fn get(self) -> Self {
        self
    }
}
