//! Tiny copies of one screen, for the effects that follow it. Nothing is stored or sent anywhere.
//! The graphics card shrinks the picture, so every point is the true average of its part of the screen, and nothing is
//! done while the screen stands still. Where that is not possible, Windows' older way samples single points instead.
use crate::picture::{HEIGHT, WIDTH};
use crate::util::wide;
use crate::win::Canvas;
use windows::core::{Error, Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::{E_ACCESSDENIED, HMODULE, LPARAM, LUID, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{EnumDisplayDevicesW, EnumDisplayMonitors, GetDC, GetMonitorInfoW, ReleaseDC, SetStretchBltMode, StretchBlt, COLORONCOLOR, DISPLAY_DEVICEW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW, SRCCOPY};

/// A screen of this PC. The id is Windows' own for that monitor on that plug, so it stays when others come and go.
#[derive(Clone, Debug, PartialEq)]
pub struct Place { pub id: String, device: String, pub main: bool, left: i32, top: i32, width: i32, height: i32 }

/// The screens from left to right.
pub fn places() -> Vec<Place> {
    const PRIMARY: u32 = 1;
    const PATHS: u32 = 1; // EDD_GET_DEVICE_INTERFACE_NAME
    unsafe extern "system" fn add(screen: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        let words = |part: &[u16]| String::from_utf16_lossy(part.split(|c| *c == 0).next().unwrap_or(part));
        let mut about = MONITORINFOEXW { monitorInfo: MONITORINFO { cbSize: size_of::<MONITORINFOEXW>() as u32, ..Default::default() }, ..Default::default() };
        if !GetMonitorInfoW(screen, &mut about as *mut _ as *mut _).as_bool() { return BOOL(1); }
        let (device, at) = (words(&about.szDevice), about.monitorInfo.rcMonitor);
        let mut monitor = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        let known = EnumDisplayDevicesW(PCWSTR(wide(&device).as_ptr()), 0, &mut monitor, PATHS).as_bool();
        let id = if known && monitor.DeviceID[0] != 0 { words(&monitor.DeviceID) } else { device.clone() };
        (*(list.0 as *mut Vec<Place>)).push(Place { id, device, main: about.monitorInfo.dwFlags & PRIMARY != 0, left: at.left, top: at.top, width: at.right - at.left, height: at.bottom - at.top });
        BOOL(1)
    }
    let mut all: Vec<Place> = Vec::new();
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&mut all as *mut _ as isize)) };
    all.sort_by_key(|p| (p.left, p.top));
    all
}

/// What people would call them: by where they stand from the main screen.
pub fn names(all: &[Place]) -> Vec<String> {
    let Some(main) = all.iter().find(|p| p.main) else { return (1..=all.len()).map(|n| format!("Screen {n}")).collect() };
    let side = |p: &Place| {
        if p.main { return "Main screen"; }
        // How far apart the middles are, measured in sizes of the main screen.
        let x = ((2 * p.left + p.width) - (2 * main.left + main.width)) as f64 / main.width.max(1) as f64;
        let y = ((2 * p.top + p.height) - (2 * main.top + main.height)) as f64 / main.height.max(1) as f64;
        if x.abs() >= y.abs() { if x < 0.0 { "Screen on the left" } else { "Screen on the right" } } else if y < 0.0 { "Screen above" } else { "Screen below" }
    };
    all.iter().enumerate().map(|(n, p)| {
        let name = side(p);
        if all.iter().filter(|o| side(o) == name).count() < 2 { return name.into(); }
        format!("{name}, number {}", 1 + all[..n].iter().filter(|o| side(o) == name).count())
    }).collect()
}

/// The chosen screen, or the main one when nothing is chosen or it is not connected now.
pub fn chosen<'a>(all: &'a [Place], id: &str) -> Option<&'a Place> { all.iter().find(|p| p.id == id).or_else(|| all.iter().find(|p| p.main)).or(all.first()) }

pub enum Screen { Card(Card), Points(Canvas, Place) }

impl Screen {
    /// `points`: the older way, also where the graphics card could. `kept`: from the connection before, and where the card waits when Windows refuses this one.
    pub fn new(place: &Place, points: bool, kept: &mut Option<Gear>) -> Option<Screen> {
        if !points { if let Some(card) = Card::new(place, kept) { return Some(Screen::Card(card)); } }
        Some(Screen::Points(sampler()?, place.clone()))
    }

    /// WIDTH x HEIGHT points of four bytes: blue, green, red and unused. None when Windows refuses, for example while the PC is locked.
    pub fn copy(&mut self) -> Option<Vec<u8>> {
        match self {
            Screen::Card(card) => card.copy(),
            Screen::Points(canvas, place) => sample(canvas, place),
        }
    }

    /// Ends the connection. The graphics card can be used for the next one, unless something is wrong with it.
    pub fn leave(self) -> Option<Gear> { match self { Screen::Card(card) if card.fine => Some(card.gear), _ => None } }
}

fn sampler() -> Option<Canvas> {
    let canvas = Canvas::new(WIDTH, HEIGHT)?;
    unsafe { SetStretchBltMode(canvas.dc, COLORONCOLOR) };
    Some(canvas)
}
fn sample(canvas: &Canvas, at: &Place) -> Option<Vec<u8>> {
    unsafe {
        let desktop = GetDC(None); // all screens together
        let ok = StretchBlt(canvas.dc, 0, 0, WIDTH as i32, HEIGHT as i32, Some(desktop), at.left, at.top, at.width, at.height, SRCCOPY).as_bool();
        ReleaseDC(None, desktop);
        ok.then(|| canvas.pixels())
    }
}

/// The graphics card, ready to work. Getting it ready takes half a second, 50 MB and some ten threads of its driver, which go away
/// only seconds after it is let go. So it is kept while Windows ends the connection to the screen and it is made again, as it
/// is each time a game takes or gives back the whole screen. Several at once is what made the memory jump.
pub struct Gear { device: ID3D11Device, context: ID3D11DeviceContext, card: LUID }

impl Gear {
    unsafe fn new(adapter: &IDXGIAdapter1, card: LUID) -> Option<Gear> {
        let (mut device, mut context) = (None, None);
        // Without the last flag the driver has a thread of its own do the drawing, which for these few steps costs more than it saves.
        let how = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
        D3D11CreateDevice(adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), how,
            Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)).ok()?;
        Some(Gear { device: device?, context: context?, card })
    }
    /// Not after its driver was changed or fell over, or when it was taken out.
    fn works(&self) -> bool { unsafe { self.device.GetDeviceRemovedReason() }.is_ok() }
}

/// Whether Windows refuses because of what the screen shows now, such as a game that takes all of it or a locked PC. Then nothing is wrong with the card.
fn passing(e: &Error) -> bool {
    [DXGI_ERROR_ACCESS_LOST, E_ACCESSDENIED, DXGI_ERROR_MODE_CHANGE_IN_PROGRESS, DXGI_ERROR_NOT_CURRENTLY_AVAILABLE, DXGI_ERROR_SESSION_DISCONNECTED, DXGI_ERROR_UNSUPPORTED].contains(&e.code())
}

/// Makes a picture smaller on the graphics card, in strips from left to right: all at once would need four times the memory,
/// 20 MB for 2560 x 1440.
struct Shrinker {
    strip: ID3D11Texture2D, // a part of the picture, with smaller and smaller copies of itself
    view: ID3D11ShaderResourceView,
    small: ID3D11Texture2D, // the whole picture as the smallest of those copies, where the program can read it
    wide: u32,
    level: u32,
    size: (u32, u32),
}
const STRIPS: u32 = 4;

impl Shrinker {
    unsafe fn new(device: &ID3D11Device, width: u32, height: u32) -> Option<Shrinker> {
        let mut level = 0;
        while width >> (level + 1) >= WIDTH as u32 && height >> (level + 1) >= HEIGHT as u32 { level += 1; }
        let size = (width >> level, height >> level);
        // Whole points of the small picture in each strip. What is left over at the right and at the bottom, less than one of them, is not looked at.
        let (wide, high) = (size.0.div_ceil(STRIPS) << level, size.1 << level);
        let mut shape = D3D11_TEXTURE2D_DESC { Width: wide, Height: high, MipLevels: level + 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT, BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32, CPUAccessFlags: 0, MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32 };
        let (mut strip, mut small, mut view) = (None, None, None);
        device.CreateTexture2D(&shape, None, Some(&mut strip)).ok()?;
        (shape.Width, shape.Height, shape.MipLevels) = (size.0, size.1, 1);
        (shape.Usage, shape.BindFlags, shape.CPUAccessFlags, shape.MiscFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0);
        device.CreateTexture2D(&shape, None, Some(&mut small)).ok()?;
        let strip = strip?;
        device.CreateShaderResourceView(&strip, None, Some(&mut view)).ok()?;
        Some(Shrinker { strip, view: view?, small: small?, wide, level, size })
    }

    unsafe fn take(&self, context: &ID3D11DeviceContext, picture: &ID3D11Texture2D) {
        let part = |left, right, bottom| D3D11_BOX { left, top: 0, front: 0, right, bottom, back: 1 };
        let (columns, (width, height)) = (self.wide >> self.level, self.size);
        for x in (0..width).step_by(columns as usize) {
            let n = columns.min(width - x);
            context.CopySubresourceRegion(&self.strip, 0, 0, 0, 0, picture, 0, Some(&part(x << self.level, (x + n) << self.level, height << self.level)));
            context.GenerateMips(&self.view);
            context.CopySubresourceRegion(&self.small, 0, x, 0, 0, &self.strip, self.level, Some(&part(0, n, height)));
        }
    }

    unsafe fn read(&self, context: &ID3D11DeviceContext) -> Option<Vec<u8>> {
        let mut seen = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&self.small, 0, D3D11_MAP_READ, 0, Some(&mut seen)).ok()?;
        let (pitch, size) = (seen.RowPitch as usize, (self.size.0 as usize, self.size.1 as usize));
        let out = shrink(std::slice::from_raw_parts(seen.pData as *const u8, pitch * size.1), pitch, size);
        context.Unmap(&self.small, 0);
        Some(out)
    }
}

pub struct Card {
    gear: Gear,
    source: IDXGIOutputDuplication,
    shrinker: Shrinker,
    last: Option<Vec<u8>>,
    place: Place,
    fine: bool, // the card itself did what it was asked, also when Windows ended the connection
}

/// A turned screen comes lying down, so it is read the older way.
fn upright(turn: DXGI_MODE_ROTATION) -> bool { [DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED].contains(&turn) }

impl Card {
    fn new(place: &Place, kept: &mut Option<Gear>) -> Option<Card> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            for a in 0.. {
                let Ok(adapter) = factory.EnumAdapters1(a) else { return None };
                for o in 0.. {
                    let Ok(output) = adapter.EnumOutputs(o) else { break };
                    let about = output.GetDesc().ok()?;
                    if !about.DeviceName.iter().copied().take_while(|c| *c != 0).eq(place.device.encode_utf16()) { continue; }
                    if !upright(about.Rotation) { return None; } // asked here already: getting the card ready takes half a second
                    return Card::on(&adapter, output.cast().ok()?, place.clone(), kept);
                }
            }
            None
        }
    }

    unsafe fn on(adapter: &IDXGIAdapter1, output: IDXGIOutput1, place: Place, kept: &mut Option<Gear>) -> Option<Card> {
        let card = adapter.GetDesc1().ok()?.AdapterLuid; // the screen can hang on another card than before
        if !kept.as_ref().is_some_and(|g| g.card == card && g.works()) {
            *kept = None; // let go first, or there are two for a moment
            *kept = Gear::new(adapter, card);
        }
        let gear = kept.as_ref()?;
        let source = match output.DuplicateOutput(&gear.device) {
            Ok(source) => source,
            Err(e) => { if !passing(&e) { *kept = None; } return None; }
        };
        let about = source.GetDesc();
        if !upright(about.Rotation) { return None; }
        let shrinker = Shrinker::new(&gear.device, about.ModeDesc.Width, about.ModeDesc.Height)?;
        Some(Card { gear: kept.take()?, source, shrinker, last: None, place, fine: true })
    }

    fn copy(&mut self) -> Option<Vec<u8>> {
        #[cfg(test)]
        if LOSE.swap(false, std::sync::atomic::Ordering::SeqCst) { return None; }
        unsafe {
            let (mut about, mut frame) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
            match self.source.AcquireNextFrame(0, &mut about, &mut frame) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return self.shown(), // nothing moved
                Err(e) => { self.fine = passing(&e); return None; }
            }
            let fresh = about.LastPresentTime != 0; // else only the mouse pointer moved, or nothing was drawn since the start
            let picture = frame.and_then(|f| f.cast::<ID3D11Texture2D>().ok()).filter(|_| fresh);
            if let Some(picture) = &picture { self.shrinker.take(&self.gear.context, picture); }
            let _ = self.source.ReleaseFrame();
            if fresh {
                let seen = picture.and_then(|_| self.shrinker.read(&self.gear.context));
                self.fine = seen.is_some();
                self.last = Some(seen?);
            }
            self.shown()
        }
    }

    /// The last picture. Windows hands over the first one only when something is drawn, which on a still screen can take
    /// long, so until then it is read the older way.
    fn shown(&mut self) -> Option<Vec<u8>> {
        if self.last.is_none() { self.last = sample(&sampler()?, &self.place); }
        self.last.clone()
    }
}

/// The rest of the way to WIDTH x HEIGHT: each point is the average of what it covers.
fn shrink(bytes: &[u8], pitch: usize, (width, height): (usize, usize)) -> Vec<u8> {
    let mut out = Vec::with_capacity(WIDTH * HEIGHT * 4);
    for y in 0..HEIGHT {
        let rows = y * height / HEIGHT..((y + 1) * height / HEIGHT).max(y * height / HEIGHT + 1);
        for x in 0..WIDTH {
            let columns = x * width / WIDTH..((x + 1) * width / WIDTH).max(x * width / WIDTH + 1);
            let (mut sum, mut n) = ([0u32; 4], 0);
            for row in rows.clone() { for column in columns.clone() { for (k, s) in sum.iter_mut().enumerate() { *s += bytes[row * pitch + column * 4 + k] as u32; } n += 1; } }
            out.extend(sum.map(|s| (s / n) as u8));
        }
    }
    out
}

/// Lets the next copy fail, as when Windows ends the connection.
#[cfg(test)]
pub static LOSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn shrinking_keeps_the_average() {
        // 80 x 45, left half red and right half blue, with rows longer than needed.
        let pitch = 80 * 4 + 64;
        let mut bytes = vec![9u8; pitch * 45];
        for y in 0..45 { for x in 0..80 { bytes[y * pitch + x * 4..][..4].copy_from_slice(if x < 40 { &[0, 0, 200, 255] } else { &[200, 0, 0, 255] }); } }
        let out = shrink(&bytes, pitch, (80, 45));
        assert_eq!(out.len(), WIDTH * HEIGHT * 4);
        assert_eq!((&out[..3], &out[(WIDTH - 1) * 4..][..3]), (&[0u8, 0, 200][..], &[200u8, 0, 0][..]));
        assert_eq!(shrink(&[7; 64 * 36 * 4], 64 * 4, (64, 36)), [7; 64 * 36 * 4]);
    }

    /// The graphics card, strip by strip, finds what plain counting finds, on sizes that fit the strips and on some that do not.
    fn shrinks_as_counted(adapter: &IDXGIAdapter1, sizes: &[(usize, usize)]) {
        let gear = unsafe { Gear::new(adapter, LUID::default()) }.unwrap();
        for &(width, height) in sizes {
            // Waves of colour with a fine pattern on top, so that a point in the wrong place or left out shows.
            let bytes: Vec<u8> = (0..width * height).flat_map(|n| {
                let (x, y) = (n % width, n / width);
                let wave = |v: usize, of: usize, by: f64| (110.0 + 100.0 * (v as f64 / of as f64 * by).sin()) as u8;
                let fine = ((x * 7 + y * 13) % 32) as u8;
                [wave(x, width, 9.0) + fine, wave(y, height, 7.0) + fine, wave(x + y, width + height, 11.0) + fine, 255]
            }).collect();
            let shape = D3D11_TEXTURE2D_DESC { Width: width as u32, Height: height as u32, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT, ..Default::default() };
            let data = D3D11_SUBRESOURCE_DATA { pSysMem: bytes.as_ptr() as *const _, SysMemPitch: width as u32 * 4, SysMemSlicePitch: 0 };
            let (seen, size, level) = unsafe {
                let mut picture = None;
                gear.device.CreateTexture2D(&shape, Some(&data), Some(&mut picture)).unwrap();
                let shrinker = Shrinker::new(&gear.device, width as u32, height as u32).unwrap();
                shrinker.take(&gear.context, &picture.unwrap());
                (shrinker.read(&gear.context).unwrap(), (shrinker.size.0 as usize, shrinker.size.1 as usize), shrinker.level)
            };
            let (side, mut counted) = (1usize << level, Vec::new());
            for y in 0..size.1 { for x in 0..size.0 { for k in 0..4 {
                let sum: usize = (0..side * side).map(|n| bytes[((y * side + n / side) * width + x * side + n % side) * 4 + k] as usize).sum();
                counted.push((sum / (side * side)) as u8);
            } } }
            let furthest = seen.iter().zip(shrink(&counted, size.0 * 4, size)).map(|(a, b)| a.abs_diff(b)).max().unwrap();
            assert!(furthest <= 3, "{width} x {height}: {furthest} of 255 apart");
        }
    }

    #[test]
    fn the_card_shrinks_as_counted() {
        // Windows' own stand-in for a graphics card, which each PC has.
        shrinks_as_counted(&unsafe { CreateDXGIFactory1::<IDXGIFactory4>().unwrap().EnumWarpAdapter() }.unwrap(), &[(1280, 720), (1366, 768), (100, 50)]);
    }

    #[test]
    #[ignore]
    fn each_card_shrinks_as_counted() {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
        for n in 0.. { let Ok(adapter) = (unsafe { factory.EnumAdapters1(n) }) else { break }; shrinks_as_counted(&adapter, &[(2560, 1440), (1920, 1080), (3440, 1440), (1366, 768), (800, 600)]); }
    }

    #[test]
    fn screens_are_called_by_where_they_stand() {
        let at = |id: &str, main, left, top, width, height| Place { id: id.into(), device: id.into(), main, left, top, width, height };
        let all = [at("a", false, -1080, -200, 1080, 1920), at("b", true, 0, 0, 2560, 1440), at("c", false, 200, -1080, 1920, 1080), at("d", false, 2560, 444, 1920, 1080)];
        assert_eq!(names(&all), ["Screen on the left", "Main screen", "Screen above", "Screen on the right"]);
        assert_eq!(names(&[all[1].clone(), all[3].clone(), at("e", false, 4480, 0, 800, 600)]), ["Main screen", "Screen on the right, number 1", "Screen on the right, number 2"]);
        assert_eq!(names(&[all[0].clone(), at("f", false, 0, 1440, 1920, 1080)]), ["Screen 1", "Screen 2"]); // between two settings none is the main one
        assert_eq!(names(&[all[1].clone(), at("f", false, 0, 1440, 1920, 1080)]), ["Main screen", "Screen below"]);
        assert_eq!((chosen(&all, "d").unwrap().id.as_str(), chosen(&all, "").unwrap().id.as_str(), chosen(&all, "gone").unwrap().id.as_str()), ("d", "b", "b"));
        assert_eq!(chosen(&[], "d"), None);
    }

    /// Each screen of this PC, both ways. Reads the screens, keeps nothing.
    #[test]
    #[ignore]
    fn each_screen() {
        let t = std::time::Instant::now();
        let all = places();
        println!("{} screens in {:?}", all.len(), t.elapsed());
        for (p, name) in all.iter().zip(names(&all)) {
            for points in [false, true] {
                let mut screen = Screen::new(p, points, &mut None).unwrap();
                let way = if matches!(screen, Screen::Card(_)) { "card" } else { "points" };
                let seen = screen.copy().unwrap();
                let of = |c: usize| seen.iter().skip(c).step_by(4).map(|v| *v as u32).sum::<u32>() / (seen.len() / 4) as u32;
                println!("{name}, {} x {}, {way}: average {:?}", p.width, p.height, [of(2), of(1), of(0)]);
            }
        }
    }

    /// Megabytes of private memory, threads and handles of this program now.
    pub fn spent() -> (f64, usize, u32) {
        use windows::Win32::System::{Diagnostics::ToolHelp::*, Threading::{GetCurrentProcess, GetCurrentProcessId, GetProcessHandleCount}};
        unsafe {
            let all = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).unwrap();
            let mut thread = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
            let (mut threads, mut handles, mut more) = (0, 0, Thread32First(all, &mut thread).is_ok());
            while more { if thread.th32OwnerProcessID == GetCurrentProcessId() { threads += 1; } more = Thread32Next(all, &mut thread).is_ok(); }
            let _ = windows::Win32::Foundation::CloseHandle(all);
            GetProcessHandleCount(GetCurrentProcess(), &mut handles).unwrap();
            (memory(), threads, handles)
        }
    }

    fn memory() -> f64 {
        use windows::Win32::System::{ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX}, Threading::GetCurrentProcess};
        let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
        unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut _, size_of_val(&m) as u32).unwrap() };
        m.PrivateUsage as f64 / 1048576.0
    }

    /// Whether memory stays behind when the connection to the graphics card is made again and again, as it is after each game that
    /// takes the whole screen. Reads the screen, keeps nothing.
    #[test]
    #[ignore]
    fn made_again() {
        for n in 0..=40 {
            let mut screen = Screen::new(chosen(&places(), "").unwrap(), false, &mut None).unwrap();
            for _ in 0..3 { screen.copy(); std::thread::sleep(std::time::Duration::from_millis(20)); }
            drop(screen);
            if n % 10 == 0 { println!("{n} times: {:.1} MB", memory()); }
        }
    }

    /// The same when the graphics card is kept between two connections, as the watching does. A new one each time fails this:
    /// some 80 MB more after ten.
    #[test]
    #[ignore]
    fn kept_between_connections() {
        let (mut kept, mut early, mut slowest) = (None, (0.0, 0, 0), 0);
        for n in 1..=200 {
            let t = std::time::Instant::now();
            let mut screen = Screen::new(chosen(&places(), "").unwrap(), false, &mut kept).unwrap();
            if n > 1 { slowest = slowest.max(t.elapsed().as_millis()); }
            assert!(matches!(screen, Screen::Card(_)), "Windows refused the connection");
            for _ in 0..3 { screen.copy(); std::thread::sleep(std::time::Duration::from_millis(5)); }
            kept = screen.leave();
            assert!(kept.is_some());
            let now = spent();
            if n == 10 { early = now; }
            if [1, 10, 50, 100, 200].contains(&n) { println!("{n} times: {:.1} MB, {} threads, {} handles", now.0, now.1, now.2); }
            if n > 10 { assert!(now.0 < early.0 + 10.0 && now.1 < early.1 + 10 && now.2 < early.2 + 50, "after {n} times: {now:?}, after ten {early:?}"); }
        }
        println!("slowest connection {slowest} ms");
        drop(kept);
        std::thread::sleep(std::time::Duration::from_secs(10)); // the driver takes its time
        println!("let go: {:?}", spent());
    }

    /// What a copy costs on this PC, both ways. Reads the screen, keeps nothing.
    #[test]
    #[ignore]
    fn measure() {
        let busy = || unsafe {
            let mut t = [windows::Win32::Foundation::FILETIME::default(); 4];
            let [a, b, c, d] = &mut t;
            windows::Win32::System::Threading::GetProcessTimes(windows::Win32::System::Threading::GetCurrentProcess(), a, b, c, d).unwrap();
            (c.dwLowDateTime as u64 + d.dwLowDateTime as u64) as f64 / 1e4
        };
        for points in [true, false] {
            println!("memory before {:.1} MB", memory());
            let mut screen = Screen::new(chosen(&places(), "").unwrap(), points, &mut None).unwrap();
            println!("{}", match &screen { Screen::Card(c) => format!("card, {:?} level {}", c.shrinker.size, c.shrinker.level), _ => "points".into() });
            let (mut times, cpu) = (Vec::new(), busy());
            let mut changed = 0; let mut before = Vec::new();
            for _ in 0..140 {
                let t = std::time::Instant::now();
                let p = screen.copy();
                times.push(t.elapsed().as_secs_f64() * 1000.0);
                if let Some(p) = p { if p != before { changed += 1; before = p; } }
                std::thread::sleep(std::time::Duration::from_millis(70));
            }
            times.sort_by(f64::total_cmp);
            println!("half {:.2} ms, 95 of 100 {:.2} ms, most {:.2} ms, processor {:.2} ms a copy, changed {changed} of 140", times[70], times[133], times[139], (busy() - cpu) / 140.0);
            println!("memory {:.1} MB", memory());
            drop(screen);
            println!("memory after {:.1} MB", memory());
        }
    }
}
