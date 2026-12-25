//! KB.Setup's own window. It shows the page with WebView2, the part of Windows that draws web pages inside programs, and looks
//! and behaves like any other program: its own button on the taskbar, its own size and place, and no browser around it.
//! Closing it leaves the lights as they are, because the service runs by itself.
//!
//! WebView2 is loaded the way its own small library does it, so no file has to be shipped along. Its parts are reached by
//! their number in Microsoft's published interface tables. The numbers never change, as every program using it depends on them.
use crate::util::wide;
use crate::win;
use std::ffi::c_void;
use std::mem::transmute;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::Relaxed};
use std::sync::OnceLock;
use windows::core::{GUID, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};
use windows::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;

const TINT: u32 = WM_APP + 1; // sent by the service when another theme is chosen
const TURN: u32 = WM_APP + 2; // to one of the pages below, asked for by the next start of the program
/// The pages of the program, as in `app.js`. Other programs can open it on one of them with `--page=storage`.
pub const PAGES: [&str; 8] = ["lights", "own", "air", "sound", "games", "mouse", "storage", "setup"];
pub fn page(words: impl Iterator<Item = String>) -> Option<usize> {
    words.filter_map(|w| w.strip_prefix("--page=").map(str::to_owned)).find_map(|p| PAGES.iter().position(|q| *q == p))
}
const SIZE: (i32, i32) = (1240, 860);
const LEAST: (i32, i32) = (760, 560);

type Object = *mut c_void;
/// Calls part `$n` of a COM object. Returns its result code, below zero when it failed.
macro_rules! ask {
    ($o:expr, $n:expr $(, $a:expr => $t:ty)*) => {{
        let o: Object = $o;
        let part: unsafe extern "system" fn(Object $(, $t)*) -> i32 = transmute(*(*(o as *const *const *const c_void)).add($n));
        part(o $(, $a)*)
    }};
}

const ENVIRONMENT_DONE: GUID = GUID::from_u128(0x4e8a3389_c9d8_4bd2_b6b5_124fee6cc14d);
const CONTROLLER_DONE: GUID = GUID::from_u128(0x6c4819f3_c9b7_4260_8127_c9f5bde7f68c);
const NAVIGATES: GUID = GUID::from_u128(0x9adbe429_f36d_432b_9ddc_f8881fbd76e3);
const NEW_WINDOW: GUID = GUID::from_u128(0xd4c185fe_c81c_4989_97af_2d3fa7ab5651);
const FAILED: GUID = GUID::from_u128(0x79e0aea4_990b_42d9_aa1d_0fcc2e5bc7f1);
const CLOSES: GUID = GUID::from_u128(0x5c19e9e0_092f_486b_affa_ca8231913039);
const CONTROLLER_2: GUID = GUID::from_u128(0xc979903e_d4ca_4228_92eb_47ee3fa96eab);
const SETTINGS_5: GUID = GUID::from_u128(0x183e7052_1d03_43a0_ab99_98e043b66b39);
const UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);

/// What WebView2 calls back. Each has one function of its own, with two values.
#[repr(C)]
struct Handler { table: *const Table, count: AtomicU32, id: GUID, work: fn(Object, Object) }
#[repr(C)]
struct Table {
    query: unsafe extern "system" fn(*mut Handler, *const GUID, *mut Object) -> i32,
    add: unsafe extern "system" fn(*mut Handler) -> u32,
    release: unsafe extern "system" fn(*mut Handler) -> u32,
    invoke: unsafe extern "system" fn(*mut Handler, Object, Object) -> i32,
}
static TABLE: Table = Table { query, add, release, invoke };
unsafe extern "system" fn query(h: *mut Handler, id: *const GUID, out: *mut Object) -> i32 {
    let fits = *id == UNKNOWN || *id == (*h).id;
    *out = if fits { add(h); h.cast() } else { null_mut() };
    if fits { 0 } else { E_NOINTERFACE.0 }
}
unsafe extern "system" fn add(h: *mut Handler) -> u32 { (*h).count.fetch_add(1, Relaxed) + 1 }
unsafe extern "system" fn release(h: *mut Handler) -> u32 {
    let left = (*h).count.fetch_sub(1, Relaxed) - 1;
    if left == 0 { drop(Box::from_raw(h)); }
    left
}
unsafe extern "system" fn invoke(h: *mut Handler, a: Object, b: Object) -> i32 { ((*h).work)(a, b); 0 }
/// Hands a new handler to `give` and lets go of it.
unsafe fn with(id: GUID, work: fn(Object, Object), give: impl FnOnce(Object) -> i32) -> i32 {
    let h = Box::into_raw(Box::new(Handler { table: &TABLE, count: AtomicU32::new(1), id, work }));
    let result = give(h.cast());
    release(h);
    result
}

static PAGE: OnceLock<String> = OnceLock::new();
static FIRST: OnceLock<Option<usize>> = OnceLock::new(); // the page it opens on, when one was asked for
static BACK: OnceLock<([u8; 3], bool)> = OnceLock::new(); // the page's own colour, so nothing flashes in another, and whether it is light
static PLACE: OnceLock<PathBuf> = OnceLock::new();
static CONTROLLER: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static BROKEN: AtomicBool = AtomicBool::new(false);
fn window() -> HWND { HWND(WINDOW.load(Relaxed)) }
fn give_up() { BROKEN.store(true, Relaxed); let _ = unsafe { DestroyWindow(window()) }; }

/// The library of the WebView2 that is installed, and whether there is one at all.
fn library() -> Option<PathBuf> {
    const CLIENT: &str = "Microsoft\\EdgeUpdate\\ClientState\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    let read = |root: HKEY, flags| -> Option<PathBuf> {
        let (key, name) = (wide(&format!("SOFTWARE\\{CLIENT}")), wide("EBWebView"));
        let (mut buf, mut size) = ([0u16; 1024], 2048u32);
        unsafe { RegGetValueW(root, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), flags, None, Some(buf.as_mut_ptr().cast()), Some(&mut size)) }.ok().ok()?;
        let folder = String::from_utf16_lossy(buf.split(|c| *c == 0).next()?);
        Some(Path::new(&folder).join("EBWebView\\x64\\EmbeddedBrowserWebView.dll")).filter(|f| f.exists())
    };
    read(HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ | RRF_SUBKEY_WOW6432KEY).or_else(|| read(HKEY_CURRENT_USER, RRF_RT_REG_SZ))
}

/// Brings an open window to the front, on the page that is asked for. False when there is none.
pub fn show_open(port: u16, page: Option<usize>) -> bool {
    let name = wide(&class(port));
    unsafe {
        let Ok(w) = FindWindowW(PCWSTR(name.as_ptr()), PCWSTR::null()) else { return false };
        if IsIconic(w).as_bool() { let _ = ShowWindow(w, SW_RESTORE); }
        let _ = SetForegroundWindow(w);
        if let Some(n) = page { let _ = PostMessageW(Some(w), TURN, WPARAM(n), LPARAM(0)); }
    }
    true
}
/// Loads the page of the window, or only turns to another part of it when it is there already.
unsafe fn load(page: Object, part: Option<usize>) {
    let address = wide(&format!("{}{}", PAGE.get().map_or("", |p| p), part.and_then(|n| PAGES.get(n)).map(|p| format!("#{p}")).unwrap_or_default()));
    ask!(page, 5, address.as_ptr() => *const u16);
}
/// Gives the open window, if there is one, the colour of the page.
pub fn tint(port: u16, (back, light): ([u8; 3], bool)) {
    let name = wide(&class(port));
    let [r, g, b] = back.map(usize::from);
    unsafe { if let Ok(w) = FindWindowW(PCWSTR(name.as_ptr()), PCWSTR::null()) { let _ = PostMessageW(Some(w), TINT, WPARAM(b << 16 | g << 8 | r), LPARAM(light as isize)); } }
}
/// A title bar in the page's colour. Windows 10 knows only whether it is dark.
unsafe fn dye(w: HWND, color: u32, light: bool) {
    for (what, value) in [(20, !light as u32), (35, color)] { let _ = DwmSetWindowAttribute(w, DWMWINDOWATTRIBUTE(what), (&raw const value).cast(), 4); }
}
/// The colour the page opens in, from what was chosen last.
fn back(root: &Path) -> ([u8; 3], bool) {
    let config = std::fs::read_to_string(root.join("config.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok());
    crate::server::theme(&config.unwrap_or_default()["view"])
}
fn class(port: u16) -> String { format!("KB.Setup window {port}") }

/// Opens the window and stays until it is closed. False when this PC cannot show it, so that a browser has to.
pub fn run(port: u16, root: &Path, page: Option<usize>) -> bool {
    let Some(library) = library() else { return false };
    let _ = PAGE.set(format!("http://127.0.0.1:{port}/"));
    let _ = FIRST.set(page);
    let _ = BACK.set(back(root));
    let folder = root.join("window"); // what WebView2 keeps for itself
    let _ = std::fs::create_dir_all(&folder);
    let _ = PLACE.set(folder.join("place.txt"));
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let library = wide(&library.to_string_lossy());
        let Ok(library) = LoadLibraryExW(PCWSTR(library.as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH) else { return false };
        let Some(create) = GetProcAddress(library, PCSTR(c"CreateWebViewEnvironmentWithOptionsInternal".as_ptr().cast())) else { return false };
        let create: unsafe extern "system" fn(bool, i32, PCWSTR, Object, Object) -> i32 = transmute(create);
        if !open(port) { return false; }
        let folder = wide(&folder.to_string_lossy());
        if with(ENVIRONMENT_DONE, environment_ready, |h| create(true, 0, PCWSTR(folder.as_ptr()), null_mut(), h)) < 0 { give_up(); }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 { let _ = TranslateMessage(&m); DispatchMessageW(&m); }
    }
    !BROKEN.load(Relaxed)
}

unsafe fn open(port: u16) -> bool {
    let Ok(module) = GetModuleHandleW(PCWSTR::null()) else { return false };
    let (name, title) = (wide(&class(port)), wide("KB.Setup"));
    let &(back, light) = BACK.get_or_init(|| ([8, 8, 10], false));
    let [r, g, b] = back.map(u32::from);
    let color = COLORREF(b << 16 | g << 8 | r);
    let icons = [SM_CXICON, SM_CXSMICON].map(|s| icon(GetSystemMetrics(s)));
    let look = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(on_message), hInstance: module.into(), hIcon: icons[0], hIconSm: icons[1],
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), hbrBackground: CreateSolidBrush(color), lpszClassName: PCWSTR(name.as_ptr()), ..Default::default() };
    RegisterClassExW(&look);
    let ((x, y, w, h), large) = place();
    let Ok(window) = CreateWindowExW(WINDOW_EX_STYLE(0), PCWSTR(name.as_ptr()), PCWSTR(title.as_ptr()), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, x, y, w, h, None, None, Some(module.into()), None) else { return false };
    WINDOW.store(window.0, Relaxed);
    dye(window, color.0, light);
    let _ = ShowWindow(window, if large { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
    let _ = SetForegroundWindow(window);
    true
}

/// The icon is in the program, as the .ico file it is drawn in.
unsafe fn icon(size: i32) -> HICON {
    const FILE: &[u8] = include_bytes!("../logo/kblys.ico");
    let number = |at: usize| u32::from_le_bytes([FILE[at], FILE[at + 1], FILE[at + 2], FILE[at + 3]]) as usize;
    let count = FILE[4] as usize;
    let width = |n: usize| match FILE[6 + n * 16] { 0 => 256, w => w as i32 };
    let best = (0..count).filter(|n| width(*n) >= size).min_by_key(|n| width(*n)).or((0..count).max_by_key(|n| width(*n))).unwrap_or(0);
    let (length, start) = (number(6 + best * 16 + 8), number(6 + best * 16 + 12));
    CreateIconFromResourceEx(&FILE[start..start + length], true, 0x0003_0000, size, size, LR_DEFAULTCOLOR).unwrap_or_default()
}

/// Where it was last time, if that is still on a screen. Otherwise in the middle.
unsafe fn place() -> ((i32, i32, i32, i32), bool) {
    let saved: Vec<i32> = PLACE.get().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| t.split_whitespace().filter_map(|n| n.parse().ok()).collect()).unwrap_or_default();
    if let [x, y, w, h, large] = saved[..] {
        let r = RECT { left: x, top: y, right: x.saturating_add(w), bottom: y.saturating_add(h) };
        if (200..20_000).contains(&w) && (200..20_000).contains(&h) && !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_invalid() { return ((x, y, w, h), large == 1); }
    }
    let mut work = RECT::default();
    let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&raw mut work).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    let (full_w, full_h) = (work.right - work.left, work.bottom - work.top);
    let scaled = |n: i32| n * GetDpiForSystem() as i32 / 96;
    let (w, h) = (scaled(SIZE.0).min(full_w), scaled(SIZE.1).min(full_h));
    ((work.left + (full_w - w) / 2, work.top + (full_h - h) / 2, w, h), false)
}
unsafe fn remember(w: HWND) {
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    if GetWindowPlacement(w, &mut p).is_err() { return; }
    let (r, large) = (p.rcNormalPosition, p.showCmd == SW_SHOWMAXIMIZED.0 as u32 || p.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0);
    // That position counts from the work area, which a taskbar on the left or at the top moves.
    let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST), &mut m);
    let (dx, dy) = (m.rcWork.left - m.rcMonitor.left, m.rcWork.top - m.rcMonitor.top);
    if let Some(file) = PLACE.get() { let _ = std::fs::write(file, format!("{} {} {} {} {}", r.left + dx, r.top + dy, r.right - r.left, r.bottom - r.top, large as i32)); }
}

unsafe extern "system" fn on_message(w: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    let view = CONTROLLER.load(Relaxed);
    match m {
        WM_SIZE if !view.is_null() => fit(w, view, a.0 as u32 == SIZE_MINIMIZED),
        WM_MOVE | WM_MOVING if !view.is_null() => { ask!(view, 23); } // so that its lists open in the right place
        WM_SETFOCUS if !view.is_null() => { ask!(view, 12, 0 => i32); }
        WM_GETMINMAXINFO => {
            let scaled = |n: i32| n * GetDpiForWindow(w).max(96) as i32 / 96;
            (*(b.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: scaled(LEAST.0), y: scaled(LEAST.1) };
        }
        TINT => dye(w, a.0 as u32, b.0 == 1),
        TURN if !view.is_null() => {
            let mut page: Object = null_mut();
            if ask!(view, 25, &mut page => *mut Object) >= 0 && !page.is_null() { load(page, Some(a.0)); ask!(page, 2); }
        }
        WM_DPICHANGED => {
            let r = &*(b.0 as *const RECT);
            let _ = SetWindowPos(w, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        WM_DESTROY => {
            if !BROKEN.load(Relaxed) { remember(w); }
            CONTROLLER.store(null_mut(), Relaxed);
            if !view.is_null() { ask!(view, 24); }
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(w, m, a, b),
    }
    LRESULT(0)
}
/// Fills the window. While minimised the page is not drawn at all.
unsafe fn fit(w: HWND, view: Object, minimised: bool) {
    ask!(view, 4, !minimised as i32 => i32);
    let mut r = RECT::default();
    if !minimised && GetClientRect(w, &mut r).is_ok() { ask!(view, 6, r => RECT); }
}

unsafe fn other_form(o: Object, id: &GUID) -> Option<Object> {
    let mut out = null_mut();
    (ask!(o, 0, id => *const GUID, &mut out => *mut Object) >= 0 && !out.is_null()).then_some(out)
}
/// A text that WebView2 hands out.
unsafe fn words(o: Object, n: usize) -> String {
    let mut p = PWSTR::null();
    if ask!(o, n, &mut p => *mut PWSTR) < 0 || p.is_null() { return String::new(); }
    let text = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const c_void));
    text
}

fn environment_ready(code: Object, environment: Object) {
    if (code as usize as i32) < 0 || environment.is_null() { return give_up(); }
    let asked = unsafe { with(CONTROLLER_DONE, controller_ready, |h| ask!(environment, 3, window() => HWND, h => Object)) };
    if asked < 0 { give_up(); }
}

fn controller_ready(code: Object, view: Object) {
    if (code as usize as i32) < 0 || view.is_null() { return give_up(); }
    unsafe {
        ask!(view, 1); // kept after this call
        CONTROLLER.store(view, Relaxed);
        if let Some(v) = other_form(view, &CONTROLLER_2) {
            let [r, g, b] = BACK.get_or_init(|| ([8, 8, 10], false)).0;
            ask!(v, 27, u32::from_le_bytes([255, r, g, b]) => u32);
            ask!(v, 2);
        }
        let mut page: Object = null_mut();
        if ask!(view, 25, &mut page => *mut Object) < 0 || page.is_null() { return give_up(); }
        let mut settings: Object = null_mut();
        if ask!(page, 3, &mut settings => *mut Object) >= 0 && !settings.is_null() {
            let tools = cfg!(debug_assertions) as i32;
            for (n, on) in [(10, 0), (12, tools), (14, tools), (16, 0), (18, 0), (20, 0)] { ask!(settings, n, on => i32); } // status bar, developer tools, menus, objects, zoom, error pages
            if let Some(s) = other_form(settings, &SETTINGS_5) {
                for n in [24, 26, 28, 30] { ask!(s, n, 0 => i32); } // browser keys, saved passwords, filled-in forms, pinching. Copy and paste still work
                ask!(s, 2);
            }
            ask!(settings, 2);
        }
        let mut number = 0i64;
        let n = &raw mut number;
        with(NAVIGATES, navigates, |h| ask!(page, 7, h => Object, n => *mut i64));
        with(NEW_WINDOW, wants_window, |h| ask!(page, 44, h => Object, n => *mut i64));
        with(FAILED, failed, |h| ask!(page, 25, h => Object, n => *mut i64));
        with(CLOSES, |_, _| { let _ = DestroyWindow(window()); }, |h| ask!(page, 59, h => Object, n => *mut i64));
        fit(window(), view, false);
        ask!(view, 12, 0 => i32);
        load(page, FIRST.get().copied().flatten());
    }
}

fn is_web(address: &str) -> bool { address.starts_with("https://") || address.starts_with("http://") }
/// Only its own page belongs in this window. Others open in the usual browser.
fn navigates(_: Object, args: Object) {
    let address = unsafe { words(args, 3) };
    if address.starts_with(PAGE.get().map_or("", |p| p)) || address == "about:blank" { return; }
    unsafe { ask!(args, 8, 1 => i32) };
    if is_web(&address) { win::open(&address, ""); }
}
fn wants_window(_: Object, args: Object) {
    let address = unsafe { words(args, 3) };
    unsafe { ask!(args, 6, 1 => i32) };
    if is_web(&address) { win::open(&address, ""); }
}
/// The part that draws the page stopped. The page can be loaded again unless all of WebView2 is gone.
fn failed(page: Object, args: Object) {
    let mut kind = 0i32;
    unsafe {
        ask!(args, 3, &mut kind => *mut i32);
        match kind { 0 => { let _ = DestroyWindow(window()); } 1 => { ask!(page, 31); } _ => {} }
    }
}
