//! Tiny copies of one screen, for the effects that follow it. Nothing is stored or sent anywhere.
//! The graphics card shrinks the picture, so every point is the true average of its part of the screen, and nothing is
//! done while the screen stands still. Where that is not possible, Windows' older way samples single points instead.
use crate::picture::{HEIGHT, WIDTH};
use crate::util::wide;
use crate::win::Canvas;
use windows::core::{Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::{HMODULE, LPARAM, RECT};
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
    /// `points`: the older way, also where the graphics card could.
    pub fn new(place: &Place, points: bool) -> Option<Screen> {
        if !points { if let Some(card) = Card::new(place) { return Some(Screen::Card(card)); } }
        Some(Screen::Points(sampler()?, place.clone()))
    }

    /// WIDTH x HEIGHT points of four bytes: blue, green, red and unused. None when Windows refuses, for example while the PC is locked.
    pub fn copy(&mut self) -> Option<Vec<u8>> {
        match self {
            Screen::Card(card) => card.copy(),
            Screen::Points(canvas, place) => sample(canvas, place),
        }
    }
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

pub struct Card {
    context: ID3D11DeviceContext,
    source: IDXGIOutputDuplication,
    shrunk: ID3D11Texture2D, // the whole picture, with smaller and smaller copies of itself
    view: ID3D11ShaderResourceView,
    small: ID3D11Texture2D,  // one of those copies, where the program can read it
    level: u32,
    size: (usize, usize),
    last: Option<Vec<u8>>,
    place: Place,
}

/// A turned screen comes lying down, so it is read the older way.
fn upright(turn: DXGI_MODE_ROTATION) -> bool { [DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED].contains(&turn) }

impl Card {
    fn new(place: &Place) -> Option<Card> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            for a in 0.. {
                let Ok(adapter) = factory.EnumAdapters1(a) else { return None };
                for o in 0.. {
                    let Ok(output) = adapter.EnumOutputs(o) else { break };
                    let about = output.GetDesc().ok()?;
                    if !about.DeviceName.iter().copied().take_while(|c| *c != 0).eq(place.device.encode_utf16()) { continue; }
                    if !upright(about.Rotation) { return None; } // asked here already: making the connection takes a fifth of a second
                    return Card::on(&adapter, output.cast().ok()?, place.clone());
                }
            }
            None
        }
    }

    unsafe fn on(adapter: &IDXGIAdapter1, output: IDXGIOutput1, place: Place) -> Option<Card> {
        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED,
            Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)).ok()?;
        let (device, context): (ID3D11Device, ID3D11DeviceContext) = (device?, context?);
        let source = output.DuplicateOutput(&device).ok()?;
        let about = source.GetDesc();
        if !upright(about.Rotation) { return None; }
        let (width, height) = (about.ModeDesc.Width, about.ModeDesc.Height);
        let mut level = 0;
        while width >> (level + 1) >= WIDTH as u32 && height >> (level + 1) >= HEIGHT as u32 { level += 1; }
        let size = (width >> level, height >> level);
        let mut shape = D3D11_TEXTURE2D_DESC { Width: width, Height: height, MipLevels: level + 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT, BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32, CPUAccessFlags: 0, MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32 };
        let (mut shrunk, mut small, mut view) = (None, None, None);
        device.CreateTexture2D(&shape, None, Some(&mut shrunk)).ok()?;
        (shape.Width, shape.Height, shape.MipLevels) = (size.0, size.1, 1);
        (shape.Usage, shape.BindFlags, shape.CPUAccessFlags, shape.MiscFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0);
        device.CreateTexture2D(&shape, None, Some(&mut small)).ok()?;
        let shrunk = shrunk?;
        device.CreateShaderResourceView(&shrunk, None, Some(&mut view)).ok()?;
        Some(Card { context, source, shrunk, view: view?, small: small?, level, size: (size.0 as usize, size.1 as usize), last: None, place })
    }

    fn copy(&mut self) -> Option<Vec<u8>> {
        unsafe {
            let (mut about, mut frame) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
            match self.source.AcquireNextFrame(0, &mut about, &mut frame) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return self.shown(), // nothing moved
                Err(_) => return None,
            }
            let fresh = about.LastPresentTime != 0; // else only the mouse pointer moved, or nothing was drawn since the start
            let mut done = !fresh;
            if let (true, Some(picture)) = (fresh, frame.and_then(|f| f.cast::<ID3D11Texture2D>().ok())) {
                self.context.CopySubresourceRegion(&self.shrunk, 0, 0, 0, 0, &picture, 0, None);
                self.context.GenerateMips(&self.view);
                self.context.CopySubresourceRegion(&self.small, 0, 0, 0, 0, &self.shrunk, self.level, None);
                done = true;
            }
            let _ = self.source.ReleaseFrame();
            if !done { return None; }
            if fresh {
                let mut seen = D3D11_MAPPED_SUBRESOURCE::default();
                self.context.Map(&self.small, 0, D3D11_MAP_READ, 0, Some(&mut seen)).ok()?;
                let bytes = std::slice::from_raw_parts(seen.pData as *const u8, seen.RowPitch as usize * self.size.1);
                self.last = Some(shrink(bytes, seen.RowPitch as usize, self.size));
                self.context.Unmap(&self.small, 0);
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

#[cfg(test)]
mod tests {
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
                let mut screen = Screen::new(p, points).unwrap();
                let way = if matches!(screen, Screen::Card(_)) { "card" } else { "points" };
                let seen = screen.copy().unwrap();
                let of = |c: usize| seen.iter().skip(c).step_by(4).map(|v| *v as u32).sum::<u32>() / (seen.len() / 4) as u32;
                println!("{name}, {} x {}, {way}: average {:?}", p.width, p.height, [of(2), of(1), of(0)]);
            }
        }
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
        let memory = || unsafe {
            let mut m = windows::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS_EX::default();
            windows::Win32::System::ProcessStatus::GetProcessMemoryInfo(windows::Win32::System::Threading::GetCurrentProcess(), &mut m as *mut _ as *mut _, size_of_val(&m) as u32).unwrap();
            m.PrivateUsage as f64 / 1048576.0
        };
        for points in [true, false] {
            println!("memory before {:.1} MB", memory());
            let mut screen = Screen::new(chosen(&places(), "").unwrap(), points).unwrap();
            println!("{}", match &screen { Screen::Card(c) => format!("card, {:?} level {}", c.size, c.level), _ => "points".into() });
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
