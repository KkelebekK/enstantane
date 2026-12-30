//! Settings: a flat `key=value` file in %APPDATA%\Enstantane, or next to the exe in portable mode.
use std::cell::RefCell;
use std::path::PathBuf;

trait Val: Sized {
    fn put(&self) -> String;
    fn get(s: &str) -> Option<Self>;
}
macro_rules! val { ($($t:ty),*) => { $(impl Val for $t {
    fn put(&self) -> String { self.to_string() }
    fn get(s: &str) -> Option<Self> { s.parse().ok() }
})* } }
val!(bool, u8, u32, i32, f32);
impl Val for String {
    fn put(&self) -> String {
        self.replace(['\r', '\n'], " ")
    }
    fn get(s: &str) -> Option<Self> {
        Some(s.to_string())
    }
}
/// (modifiers, virtual key); 0 = unset
pub type Key = (u32, u32);
impl Val for [Key; 10] {
    fn put(&self) -> String {
        self.iter().map(|k| format!("{}+{}", k.0, k.1)).collect::<Vec<_>>().join(",")
    }
    fn get(s: &str) -> Option<Self> {
        let v: Vec<Key> = s.split(',').filter_map(|k| k.split_once('+').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))).collect();
        // Files from before a shortcut existed: it gets its usual keys.
        let mut out = KEYS;
        (v.len() >= 9).then(|| out.iter_mut().zip(v).for_each(|(o, k)| *o = k))?;
        Some(out)
    }
}
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Back {
    pub kind: u8, // 0 none, 1 solid, 2 gradient, 3 image
    pub a: u32,
    pub b: u32,
    pub path: String,
}
impl Val for Back {
    fn put(&self) -> String {
        format!("{};{:06X};{:06X};{}", self.kind, self.a, self.b, self.path)
    }
    fn get(s: &str) -> Option<Self> {
        let mut p = s.splitn(4, ';');
        let kind = p.next()?.parse().ok()?;
        let a = u32::from_str_radix(p.next()?, 16).ok()?;
        let b = u32::from_str_radix(p.next()?, 16).ok()?;
        (kind <= 3).then(|| Back { kind, a, b, path: p.next().unwrap_or("").to_string() })
    }
}
impl Val for Vec<Back> {
    fn put(&self) -> String {
        self.iter().map(|b| b.put()).collect::<Vec<_>>().join("|")
    }
    fn get(s: &str) -> Option<Self> {
        Some(s.split('|').filter_map(Back::get).take(12).collect())
    }
}

macro_rules! cfg { ($($n:ident : $t:ty = $d:expr),* $(,)?) => {
    #[derive(Clone)]
    pub struct Cfg { $(pub $n: $t),* }
    impl Default for Cfg { fn default() -> Self { Cfg { $($n: $d),* } } }
    impl Cfg {
        fn parse(&mut self, k: &str, v: &str) { match k { $(stringify!($n) => if let Some(x) = <$t as Val>::get(v) { self.$n = x },)* _ => {} } }
        pub fn to_text(&self) -> String { let mut s = String::new(); $(s += &format!("{}={}\n", stringify!($n), Val::put(&self.$n));)* s }
    }
} }

const CAS: u32 = 1 | 2 | 4; // Alt+Ctrl+Shift
// area, scrolling, full screen, text, QR, colour, edit latest, edit clipboard, history, recording
const KEYS: [Key; 10] = [(0, 0x2C), (2, 0x2C), (4, 0x2C), (CAS, 0x54), (CAS, 0x51), (CAS, 0x43), (CAS, 0x45), (CAS, 0x56), (CAS, 0x48), (CAS, 0x52)];
cfg! {
    first_run: bool = true,
    history: bool = true,
    lang: u8 = 0,                 // 0 system, 1 English, 2 Turkish
    keys: [Key; 10] = KEYS,
    palette: bool = true,
    freeze: bool = true,
    hide_own: bool = true,
    delay: u8 = 0,
    pointer: bool = false,
    last_outline: bool = true,
    highlight: bool = true,
    auto_scroll: bool = false,
    loupe: bool = false,
    loupe_zoom: f32 = 1.0,
    rec_60: bool = true,          // frames per second: 60, else 30
    rec_sound: bool = true,
    rec_mic: bool = false,
    rec_pointer: bool = true,
    rec_count: u8 = 3,
    action: u8 = 0,               // 0 ask, 1 save, 2 save & copy, 3 copy, 4 edit
    auto_copy: bool = false,
    image_only: bool = false,
    preview_pos: u8 = 0,          // 0 auto, 1 TL, 2 TR, 3 BL, 4 BR
    preview_focus: bool = true,
    confirm: bool = true,
    confirm_secs: u8 = 3,         // 0 = until dismissed
    folder: String = String::new(),
    subfolder: String = String::new(),
    name: String = String::new(),
    number: u32 = 1,
    jpeg: bool = false,
    downscale: bool = false,
    join_lines: bool = false,
    text_popup: bool = true,
    read_qr: bool = true,
    color_fmt: u8 = 0,            // 0 HEX, 1 RGB, 2 HSL, 3 C# / Unity
    bare_hex: bool = false,
    // editor
    tool: u8 = 1,
    color: u8 = 0,
    width: u8 = 1,
    font: f32 = 19.0,
    arrow: u8 = 0,
    sticker: u8 = 0,
    blur: u8 = 0,
    blur_level: u8 = 2,
    blur_text: bool = false,
    spot: f32 = 0.5,
    shadows: bool = false,
    back: Back = Back::default(),
    backs: Vec<Back> = vec![],
    margin: f32 = 0.5,
    corners: f32 = 0.0,
    back_blur: f32 = 0.0,
    wm: u8 = 0,                   // 0 none, 1 text, 2 image
    wm_text: String = String::new(),
    wm_path: String = String::new(),
    wm_color: u8 = 7,
    wm_pos: u8 = 8,
    wm_size: f32 = 0.3,
    wm_opacity: f32 = 0.4,
    wm_rot: f32 = 0.0,
}

impl Cfg {
    pub fn from_text(s: &str) -> Cfg {
        let mut c = Cfg::default();
        for (k, v) in s.lines().filter_map(|l| l.split_once('=')) {
            c.parse(k.trim(), v);
        }
        c
    }
}
macro_rules! editor { ($($n:ident),*) => {
    impl Cfg {
        /// Copy only what the editor owns, so an open editor never undoes the settings window.
        pub fn take_editor(&mut self, o: &Cfg) { $(self.$n = o.$n.clone();)* }
    }
} }
editor!(tool, color, width, font, arrow, sticker, blur, blur_level, blur_text, spot, shadows, back, backs, margin, corners, back_blur, wm, wm_text, wm_path, wm_color, wm_pos, wm_size, wm_opacity, wm_rot);

thread_local!(static CFG: RefCell<Cfg> = RefCell::new(Cfg::default()));

pub fn get() -> Cfg {
    CFG.with(|c| c.borrow().clone())
}
pub fn read<T>(f: impl FnOnce(&Cfg) -> T) -> T {
    CFG.with(|c| f(&c.borrow()))
}
/// Change and persist.
pub fn set(f: impl FnOnce(&mut Cfg)) {
    CFG.with(|c| f(&mut c.borrow_mut()));
    save();
}
/// Change in memory only (sliders mid-drag).
pub fn poke(f: impl FnOnce(&mut Cfg)) {
    CFG.with(|c| f(&mut c.borrow_mut()));
}

pub fn dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let near = exe.with_file_name("enstantane.ini");
    if near.exists() {
        return exe.with_file_name("enstantane-data");
    }
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Enstantane")
}
fn file() -> PathBuf {
    let near = std::env::current_exe().unwrap_or_default().with_file_name("enstantane.ini");
    if near.exists() { near } else { dir().join("settings.ini") }
}
thread_local!(static KEEP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
pub fn load() {
    let p = file();
    let mut raw = std::fs::read(&p);
    for _ in 0..5 {
        if !matches!(&raw, Err(e) if e.kind() != std::io::ErrorKind::NotFound) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(60)); // someone else has it open
        raw = std::fs::read(&p);
    }
    let raw = raw.unwrap_or_else(|e| {
        // Never replace settings we could not read.
        KEEP.with(|k| k.set(e.kind() != std::io::ErrorKind::NotFound));
        vec![]
    });
    let s = String::from_utf8_lossy(&raw);
    if matches!(s, std::borrow::Cow::Owned(_)) {
        let _ = std::fs::copy(&p, p.with_extension("ini.bak"));
    }
    let mut c = Cfg::from_text(s.trim_start_matches(char::from_u32(0xFEFF).unwrap()));
    c.color = c.color.min(7);
    c.width = c.width.min(2);
    c.arrow = c.arrow.min(4);
    c.sticker = c.sticker.min(11);
    c.blur = c.blur.min(2);
    c.blur_level = c.blur_level.min(4);
    c.wm_color = c.wm_color.min(7);
    c.wm_pos = c.wm_pos.min(8);
    c.color_fmt = c.color_fmt.min(3);
    c.action = c.action.min(4);
    c.wm = c.wm.min(2);
    if !(8.0..=200.0).contains(&c.font) {
        c.font = 19.0;
    }
    CFG.with(|g| *g.borrow_mut() = c);
}
pub fn save() {
    if KEEP.with(|k| k.get()) {
        return;
    }
    let (p, s) = (file(), read(|c| c.to_text()));
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let t = p.with_extension("tmp");
    if std::fs::write(&t, s).is_ok() {
        let _ = std::fs::rename(&t, &p);
    }
}
