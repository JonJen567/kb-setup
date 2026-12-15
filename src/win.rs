//! What the app asks Windows: open programs and their windows, a tiny copy of the screen, idle time, icons, the clock.
use crate::util::{base64, file_name, stem, wide};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use windows::core::{Ref, BOOL, HRESULT, PCWSTR, PWSTR};
use windows::Media::Control::{GlobalSystemMediaTransportControlsSessionManager as Sessions, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback};
use windows::Win32::Foundation::{CloseHandle, E_ABORT, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD, RRF_RT_REG_SZ};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Once in every thread that uses sound or media controls.
pub fn use_com() { let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }; }

/// Opens a page, file or program the way a double click does.
pub fn open(what: &str, arguments: &str) {
    let (what, arguments) = (wide(what), wide(arguments));
    unsafe { ShellExecuteW(None, PCWSTR::null(), PCWSTR(what.as_ptr()), PCWSTR(arguments.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL) };
}

/// Local time as "07:00", a text that differs each minute, and the day of the week with 0 as Sunday.
pub fn clock() -> (String, String, i64) {
    let t = unsafe { GetLocalTime() };
    let time = format!("{:02}:{:02}", t.wHour, t.wMinute);
    (time.clone(), format!("{}-{}-{} {time}", t.wYear, t.wMonth, t.wDay), t.wDayOfWeek as i64)
}

/// Today, as 2026-01-31.
pub fn day() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

/// The day of the year from 1, and how many minutes this PC's clock is ahead of London's winter time.
pub fn day_of_year() -> (u32, i64) {
    use windows::Win32::System::SystemInformation::GetSystemTime;
    let (here, there) = unsafe { (GetLocalTime(), GetSystemTime()) };
    let minutes = |t: windows::Win32::Foundation::SYSTEMTIME| t.wHour as i64 * 60 + t.wMinute as i64;
    let ahead = (minutes(here) - minutes(there) + 7).div_euclid(15) * 15; // every zone is a whole number of quarters, and the minute may change in between
    let leap = here.wYear % 4 == 0 && (here.wYear % 100 != 0 || here.wYear % 400 == 0);
    let before = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][here.wMonth.clamp(1, 12) as usize - 1];
    (before + here.wDay as u32 + (leap && here.wMonth > 2) as u32, if ahead > 840 { ahead - 1440 } else if ahead < -720 { ahead + 1440 } else { ahead })
}

/// The screens from left to right, and whether this is a laptop, for the picture of the desk.
pub fn desk() -> serde_json::Value {
    use serde_json::json;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    unsafe extern "system" fn add(_: HMONITOR, _: HDC, r: *mut RECT, list: LPARAM) -> BOOL {
        (*(list.0 as *mut Vec<RECT>)).push(*r);
        BOOL(1)
    }
    let mut all: Vec<RECT> = Vec::new();
    let mut power = SYSTEM_POWER_STATUS::default();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&mut all as *mut _ as isize));
        let _ = GetSystemPowerStatus(&mut power);
    }
    all.sort_by_key(|r| (r.left, r.top));
    let screens: Vec<_> = all.iter().map(|r| json!([r.right - r.left, r.bottom - r.top])).collect();
    json!({ "screens": screens, "laptop": power.BatteryFlag != 255 && power.BatteryFlag & 128 == 0 }) // 128: no battery
}

/// Seconds since the keyboard or mouse was used. None while a program asks Windows to keep the screen on, as players do during a film.
pub fn idle_seconds() -> u64 {
    use windows::Win32::System::Power::{CallNtPowerInformation, SystemExecutionState, ES_DISPLAY_REQUIRED};
    let mut asks = 0u32;
    let known = unsafe { CallNtPowerInformation(SystemExecutionState, None, 0, Some(&mut asks as *mut _ as *mut _), 4) };
    if known.is_ok() && asks & ES_DISPLAY_REQUIRED.0 != 0 { return 0; }
    let mut last = LASTINPUTINFO { cbSize: 8, dwTime: 0 };
    if !unsafe { GetLastInputInfo(&mut last) }.as_bool() { return 0; }
    unsafe { GetTickCount() }.wrapping_sub(last.dwTime) as u64 / 1000
}

/// Windows' own folder with its programs, such as C:\Windows\System32. Asked from Windows, as anyone can change what SystemRoot says.
pub fn system_folder() -> Option<String> {
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut b = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(Some(&mut b)) } as usize;
    (1..b.len()).contains(&n).then(|| String::from_utf16_lossy(&b[..n]))
}

/// The number Windows knows the person signed in by: S-1-5-21-...
pub fn my_sid() -> Option<String> {
    use windows::Win32::Security::{GetLengthSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut room = [0u64; 32]; // a number is 68 bytes at most, after a few words about it
    let sid: Vec<u8> = unsafe {
        let mut token = Default::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut size = 0;
        let got = GetTokenInformation(token, TokenUser, Some(room.as_mut_ptr() as *mut c_void), std::mem::size_of_val(&room) as u32, &mut size);
        let _ = CloseHandle(token);
        got.ok()?;
        let sid = (*(room.as_ptr() as *const TOKEN_USER)).User.Sid;
        std::slice::from_raw_parts(sid.0 as *const u8, GetLengthSid(sid) as usize).to_vec()
    };
    // Its version, how many parts, six bytes that say whose it is, then four bytes for each part.
    let whose = sid.get(2..8)?.iter().fold(0u64, |n, b| n << 8 | *b as u64);
    Some(sid.get(8..)?.chunks_exact(4).fold(format!("S-{}-{whose}", sid[0]), |s, p| format!("{s}-{}", u32::from_le_bytes([p[0], p[1], p[2], p[3]]))))
}

/// A text from this person's part of the registry.
pub fn registry_text(key: &str, name: &str) -> Option<String> { registry_words(HKEY_CURRENT_USER, key, name) }
fn until_zero(buf: &[u16]) -> String { String::from_utf16_lossy(buf.split(|c| *c == 0).next().unwrap_or(&[])) }

fn registry_number(root: HKEY, key: &str, name: &str) -> Option<u64> {
    let (key, name) = (wide(key), wide(name));
    let (mut value, mut size) = (0u64, 8u32);
    unsafe { RegGetValueW(root, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_QWORD | RRF_RT_REG_DWORD, None, Some(&mut value as *mut u64 as *mut c_void), Some(&mut size)) }.is_ok().then_some(value)
}
fn registry_words(root: HKEY, key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let (mut buf, mut size) = ([0u16; 1024], 2048u32);
    unsafe { RegGetValueW(root, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut c_void), Some(&mut size)) }.is_ok().then(|| until_zero(&buf))
}
/// Windows' own number, such as "11 25H2 (26200.1742)".
pub fn version() -> String {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let words = |name: &str| registry_words(HKEY_LOCAL_MACHINE, KEY, name).unwrap_or_default();
    let build = words("CurrentBuild");
    format!("{} {} ({build}.{})", if build.parse::<u32>().unwrap_or(0) >= 22000 { 11 } else { 10 }, words("DisplayVersion"), registry_number(HKEY_LOCAL_MACHINE, KEY, "UBR").unwrap_or(0))
}
/// The names of the keys in a key.
fn registry_keys(root: HKEY, key: &str) -> Vec<String> {
    let path = wide(key);
    let mut open = HKEY::default();
    let mut found = Vec::new();
    unsafe {
        if RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, KEY_READ, &mut open).is_err() { return found; }
        for i in 0.. {
            let (mut name, mut size) = ([0u16; 256], 256u32);
            if RegEnumKeyExW(open, i, Some(PWSTR(name.as_mut_ptr())), &mut size, None, None, None, None).is_err() { break; }
            found.push(String::from_utf16_lossy(&name[..size as usize]));
        }
        let _ = RegCloseKey(open);
    }
    found
}

/// The programs Windows recognised as games, each with when it last ran in milliseconds since 1970. Windows keeps this list for its game bar.
pub fn games_played() -> Vec<(String, u64)> {
    const LIST: &str = "System\\GameConfigStore\\Children";
    registry_keys(HKEY_CURRENT_USER, LIST).into_iter().filter_map(|k| {
        let key = format!("{LIST}\\{k}");
        let when = registry_number(HKEY_CURRENT_USER, &key, "LastAccessed")? / 10_000; // since 1601
        Some((registry_words(HKEY_CURRENT_USER, &key, "MatchedExeFullPath")?, when.checked_sub(11_644_473_600_000)?))
    }).collect()
}

/// Installed programs that say in which folder they are.
pub fn installed() -> Vec<(String, String)> {
    const LIST: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    const OLDER: &str = "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall"; // 32-bit programs
    [(HKEY_LOCAL_MACHINE, LIST), (HKEY_LOCAL_MACHINE, OLDER), (HKEY_CURRENT_USER, LIST)].into_iter().flat_map(|(root, list)| {
        registry_keys(root, list).into_iter().filter_map(move |k| {
            let key = format!("{list}\\{k}");
            let folder = registry_words(root, &key, "InstallLocation")?.trim().trim_matches('"').trim_end_matches('\\').to_string();
            Some((registry_words(root, &key, "DisplayName").filter(|n| !n.is_empty())?, folder)).filter(|(_, f)| !f.is_empty())
        })
    }).collect()
}

// ---- Storage ----

/// One of this person's own folders, wherever they have moved it.
pub fn known_folder(name: &str) -> Option<PathBuf> {
    let id = match name {
        "Downloads" => FOLDERID_Downloads, "Desktop" => FOLDERID_Desktop, "Documents" => FOLDERID_Documents,
        "Pictures" => FOLDERID_Pictures, "Videos" => FOLDERID_Videos, "Music" => FOLDERID_Music,
        "ProgramFiles" => FOLDERID_ProgramFiles, // everyone's: only administrators can write there
        _ => return None,
    };
    unsafe {
        let path = SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const c_void));
        text.map(PathBuf::from).filter(|p| p.is_dir())
    }
}

/// The drives inside this PC as (name, size, free).
pub fn drives() -> Vec<(String, u64, u64)> {
    let all = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| all & 1 << i != 0).filter_map(|i| {
        let name = format!("{}:", (b'A' + i) as char);
        let root = wide(&format!("{name}\\"));
        let (mut total, mut free) = (0, 0);
        const FIXED: u32 = 3;
        unsafe {
            if GetDriveTypeW(PCWSTR(root.as_ptr())) != FIXED { return None; }
            GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), None, Some(&mut total), Some(&mut free)).ok()?;
        }
        Some((name, total, free))
    }).collect()
}

/// Bytes and number of things in the Recycle Bin, of one drive ("C:\\") or of all ("").
fn bin_of(root: &str) -> (u64, u64) {
    let root = wide(root);
    let mut info = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    match unsafe { SHQueryRecycleBinW(PCWSTR(root.as_ptr()), &mut info) } { Ok(()) => (info.i64Size.max(0) as u64, info.i64NumItems.max(0) as u64), Err(_) => (0, 0) }
}
pub fn recycle_bin() -> (u64, u64) { bin_of("") }
pub fn empty_bin() -> Result<(), String> {
    if recycle_bin().1 == 0 { return Ok(()); }
    unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND) }.map_err(|e| e.message().to_string())
}

/// How much still fits in the Recycle Bin of the drive this lies on, and how much it holds at most. When more is put in,
/// Windows deletes the oldest for good to make room, so nobody should put in more.
pub fn bin_room(path: &Path) -> Result<(u64, u64), String> {
    const NONE: &str = "that drive has no Recycle Bin, so it was left alone";
    let (file, mut root, mut volume) = (wide(&path.to_string_lossy()), [0u16; 260], [0u16; 64]);
    unsafe {
        GetVolumePathNameW(PCWSTR(file.as_ptr()), &mut root).map_err(|_| NONE)?;
        GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut volume).map_err(|_| NONE)?;
    }
    let name = until_zero(&volume); // "\\?\Volume{guid}\"
    let id = name.find('{').zip(name.find('}')).map(|(a, b)| &name[a..=b]).ok_or(NONE)?;
    let key = format!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\BitBucket\\Volume\\{id}");
    if registry_number(HKEY_CURRENT_USER, &key, "NukeOnDelete").unwrap_or(0) != 0 { return Err("the Recycle Bin is turned off for that drive, so it was left alone".into()); }
    let most = match registry_number(HKEY_CURRENT_USER, &key, "MaxCapacity") {
        Some(mb) => mb << 20,
        None => { let mut total = 0; unsafe { GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), None, Some(&mut total), None) }.map_err(|_| NONE)?; total / 20 } // as Windows sets it
    };
    Ok((most.saturating_sub(bin_of(&until_zero(&root)).0), most))
}

/// Stops Windows before it would delete something for good instead of moving it to the Recycle Bin.
#[windows::core::implement(IFileOperationProgressSink)]
struct OnlyToBin;
#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for OnlyToBin_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0 { Ok(()) } else { Err(E_ABORT.into()) }
    }
    fn StartOperations(&self) -> windows::core::Result<()> { Ok(()) }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> { Ok(()) }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> { Ok(()) }
    fn ResetTimer(&self) -> windows::core::Result<()> { Ok(()) }
    fn PauseTimer(&self) -> windows::core::Result<()> { Ok(()) }
    fn ResumeTimer(&self) -> windows::core::Result<()> { Ok(()) }
}

/// Moves files and folders to the Recycle Bin, or leaves them where they are. On a thread that does nothing else with Windows' shell.
pub fn recycle(paths: &[PathBuf]) -> Result<(), String> {
    let said = |e: windows::core::Error| e.message().to_string();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(said)?;
        work.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD).map_err(said)?;
        let guard: IFileOperationProgressSink = OnlyToBin.into();
        for path in paths {
            let name = wide(&path.to_string_lossy());
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(name.as_ptr()), None) { work.DeleteItem(&item, &guard).map_err(said)?; } // one that is gone already needs no moving
        }
        work.PerformOperations().map_err(said)
    }
}

/// The program file of a process.
pub fn file_of(id: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?; // may only ask for its name
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut size).is_ok();
        let _ = CloseHandle(process);
        ok.then(|| String::from_utf16_lossy(&buf[..size as usize]))
    }
}

/// Every window a person could see or has minimised, with the program file it belongs to.
fn windows() -> Vec<(HWND, String)> {
    unsafe extern "system" fn found(window: HWND, list: LPARAM) -> BOOL {
        (*(list.0 as *mut Vec<HWND>)).push(window);
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    let _ = unsafe { EnumWindows(Some(found), LPARAM(&mut all as *mut _ as isize)) };
    let mut files: HashMap<u32, Option<String>> = HashMap::new();
    all.into_iter().filter_map(|window| unsafe {
        if !IsWindowVisible(window).as_bool() || GetWindowTextLengthW(window) == 0 { return None; }
        let mut hidden = 0u32;
        if DwmGetWindowAttribute(window, DWMWA_CLOAKED, &mut hidden as *mut _ as *mut c_void, 4).is_ok() && hidden != 0 { return None; }
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        files.entry(id).or_insert_with(|| file_of(id)).clone().map(|file| (window, file))
    }).collect()
}

/// The files of all programs with a window.
pub fn programs() -> Vec<String> {
    let files: BTreeMap<String, String> = windows().into_iter().map(|(_, file)| (file.to_lowercase(), file)).collect();
    files.into_values().collect()
}

/// The name a program file gives itself.
pub fn description(file: &str) -> Option<String> {
    let file = wide(file);
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(file.as_ptr()), None);
        if size == 0 { return None; }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(file.as_ptr()), None, size, data.as_mut_ptr() as *mut c_void).ok()?;
        let value = |path: &str| -> Option<&[u16]> {
            let path = wide(path);
            let (mut at, mut length) = (std::ptr::null_mut(), 0u32);
            if !VerQueryValueW(data.as_ptr() as *const c_void, PCWSTR(path.as_ptr()), &mut at, &mut length).as_bool() || at.is_null() { return None; }
            let room = (data.as_ptr() as usize + data.len()).saturating_sub(at as usize) / 2; // for some values the length is in bytes, which is twice as many
            Some(std::slice::from_raw_parts(at as *const u16, (length as usize).min(room))).filter(|t| !t.is_empty())
        };
        // The languages it has names in, then those that are usual when it doesn't say.
        let own = value("\\VarFileInfo\\Translation").map(|t| format!("{:04x}{:04x}", t[0], *t.get(1).unwrap_or(&0x04b0)));
        own.into_iter().chain(["040904b0", "040904e4", "04090000"].map(String::from))
            .find_map(|l| value(&format!("\\StringFileInfo\\{l}\\FileDescription")).map(until_zero))
            .map(|name| name.trim().to_string()).filter(|name| !name.is_empty())
    }
}

/// The programs with a window as (id, name, megabytes of memory).
pub fn apps() -> Vec<(String, String, u64)> {
    let mut seen = HashSet::new();
    let mut found: Vec<(String, String, u64)> = windows().into_iter().filter(|(_, file)| seen.insert(stem(file).to_lowercase()))
        .map(|(_, file)| (stem(&file).to_string(), description(&file).unwrap_or_else(|| stem(&file).to_string()), 0)).collect();
    for (id, name) in running_programs() {
        if let Some(app) = found.iter_mut().find(|a| a.0.eq_ignore_ascii_case(stem(&name))) { app.2 += unsafe { memory_of(id) }; }
    }
    for app in &mut found { app.2 /= 1 << 20; }
    found
}
/// Everything that is running, as (id, file name).
pub fn running_programs() -> Vec<(u32, String)> {
    let mut all = Vec::new();
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut entry).is_ok();
        while more {
            all.push((entry.th32ProcessID, until_zero(&entry.szExeFile)));
            more = Process32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
    }
    all
}
unsafe fn memory_of(id: u32) -> u64 {
    let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else { return 0 };
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let ok = GetProcessMemoryInfo(process, &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, size).is_ok();
    let _ = CloseHandle(process);
    if ok { m.PrivateUsage as u64 } else { 0 }
}

/// Asks a program to close, as its X button does.
pub fn close(name: &str) {
    for (window, file) in windows() { if stem(&file).eq_ignore_ascii_case(name) { close_window(window); } }
}
fn close_window(window: HWND) { let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }; }

/// The same for a browser's windows, except the one whose video is playing.
/// Closes nothing unless it is certain which window the video is in.
pub fn trim(name: &str) {
    let Some(playing) = playing_titles(name) else { return }; // Windows could not say what is playing
    let mut others = Vec::new();
    let mut found = false;
    for (window, file) in windows() {
        if !stem(&file).eq_ignore_ascii_case(name) { continue; }
        let mut buf = [0u16; 2000];
        let n = unsafe { GetWindowTextW(window, &mut buf) };
        let title = plain(&String::from_utf16_lossy(&buf[..n.max(0) as usize]));
        if playing.iter().any(|p| title.contains(p)) { found = true; }
        else if unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 == 0 { others.push(window); } // always on top: a video in its own small window
    }
    if found { for window in others { close_window(window); } }
}
fn plain(text: &str) -> String { text.split_whitespace().collect::<Vec<_>>().join(" ") }

/// What this browser is playing now, as Windows' own media controls show it.
fn playing_titles(browser: &str) -> Option<Vec<String>> {
    use_com();
    let mut titles = Vec::new();
    for session in Sessions::RequestAsync().ok()?.join().ok()?.GetSessions().ok()? {
        if !session.SourceAppUserModelId().ok()?.to_string_lossy().to_lowercase().contains(&browser.to_lowercase()) { continue; }
        if session.GetPlaybackInfo().ok()?.PlaybackStatus().ok()? != Playback::Playing { continue; }
        let title = plain(&session.TryGetMediaPropertiesAsync().ok()?.join().ok()?.Title().ok()?.to_string_lossy());
        if !title.is_empty() { titles.push(title); }
    }
    Some(titles)
}

/// A picture in memory that Windows can draw into: four bytes per pixel, blue green red alpha.
pub struct Canvas { pub dc: HDC, bitmap: HBITMAP, old: HGDIOBJ, bits: *mut u8, size: usize }
impl Canvas {
    pub fn new(width: usize, height: usize) -> Option<Canvas> {
        unsafe {
            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER { biSize: 40, biWidth: width as i32, biHeight: -(height as i32), biPlanes: 1, biBitCount: 32, ..Default::default() };
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else { let _ = DeleteDC(dc); return None };
            Some(Canvas { dc, bitmap, old: SelectObject(dc, bitmap.into()), bits: bits as *mut u8, size: width * height * 4 })
        }
    }
    pub fn pixels(&self) -> Vec<u8> { unsafe { let _ = GdiFlush(); std::slice::from_raw_parts(self.bits, self.size).to_vec() } }
}
impl Drop for Canvas {
    fn drop(&mut self) { unsafe { SelectObject(self.dc, self.old); let _ = DeleteObject(self.bitmap.into()); let _ = DeleteDC(self.dc); } }
}

/// The icon of a program file as a PNG in base64.
pub fn icon(file: &str) -> Option<String> {
    const SIZE: usize = 32;
    let path = wide(file);
    let mut large = HICON::default();
    unsafe {
        if ExtractIconExW(PCWSTR(path.as_ptr()), 0, Some(&mut large), None, 1) == 0 || large.is_invalid() { return None; }
        let draw = |flags| -> Option<Vec<u8>> {
            let canvas = Canvas::new(SIZE, SIZE)?;
            DrawIconEx(canvas.dc, 0, 0, large, SIZE as i32, SIZE as i32, 0, None, flags).ok()?;
            Some(canvas.pixels())
        };
        let (picture, mask) = (draw(DI_NORMAL), draw(DI_MASK));
        let _ = DestroyIcon(large);
        let (picture, mask) = (picture?, mask?);
        let has_alpha = picture.chunks(4).any(|p| p[3] != 0); // old icons have a mask instead, white where nothing is drawn
        let rgba: Vec<u8> = picture.chunks(4).zip(mask.chunks(4)).flat_map(|(p, m)| {
            let a = if has_alpha { p[3] } else if m[0] == 0 { 255 } else { 0 };
            let full = |c: u8| if a == 0 { 0 } else if has_alpha { (c as u32 * 255 / a as u32).min(255) as u8 } else { c };
            [full(p[2]), full(p[1]), full(p[0]), a]
        }).collect();
        Some(base64(&png(&rgba, SIZE)))
    }
}

/// A square picture as PNG, without compression.
fn png(rgba: &[u8], size: usize) -> Vec<u8> {
    let mut rows = Vec::new();
    for row in rgba.chunks(size * 4) { rows.push(0); rows.extend(row); }
    let (a, b) = rows.iter().fold((1u32, 0u32), |(a, b), v| { let a = (a + *v as u32) % 65521; (a, (b + a) % 65521) });
    let n = rows.len() as u16; // 32 x 32 fits in one block
    let data = [&[0x78, 1, 1], n.to_le_bytes().as_slice(), &(!n).to_le_bytes(), &rows, &(b << 16 | a).to_be_bytes()].concat();
    let chunk = |name: &[u8], data: &[u8]| {
        let body = [name, data].concat();
        let crc = !body.iter().fold(!0u32, |c, v| (0..8).fold(c ^ *v as u32, |c, _| if c & 1 == 1 { 0xedb88320 ^ c >> 1 } else { c >> 1 }));
        [(data.len() as u32).to_be_bytes().as_slice(), &body, &crc.to_be_bytes()].concat()
    };
    let side = (size as u32).to_be_bytes();
    [b"\x89PNG\r\n\x1a\n".as_slice(), &chunk(b"IHDR", &[&side, &side, [8, 6, 0, 0, 0].as_slice()].concat()), &chunk(b"IDAT", &data), &chunk(b"IEND", &[])].concat()
}

/// Whether a process of this name runs now.
#[allow(dead_code)]
pub fn is_open(name: &str) -> bool { programs().iter().any(|p| file_name(p).eq_ignore_ascii_case(name)) }

/// A short notice from Windows, such as a battery running low. It comes as a balloon from a small icon that is
/// there only while it shows; Windows 11 turns it into an ordinary notification, held back during games
/// by Windows' own "do not disturb".
pub fn notice(title: &str, text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, LoadIconW, HWND_MESSAGE, IDI_WARNING, WINDOW_EX_STYLE, WINDOW_STYLE};
    let (title, text) = (title.to_string(), text.to_string());
    std::thread::spawn(move || unsafe {
        let class = wide("STATIC");
        let Ok(owner) = CreateWindowExW(WINDOW_EX_STYLE(0), PCWSTR(class.as_ptr()), PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) else { return };
        let mut data = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: owner, uID: 1, uFlags: NIF_INFO | NIF_ICON | NIF_TIP, ..Default::default() };
        if let Ok(icon) = LoadIconW(None, IDI_WARNING) { data.hIcon = icon; }
        let put = |into: &mut [u16], from: &str| { for (i, c) in from.encode_utf16().take(into.len() - 1).enumerate() { into[i] = c; } };
        put(&mut data.szTip, "KB.Setup");
        put(&mut data.szInfoTitle, &title);
        put(&mut data.szInfo, &text);
        data.dwInfoFlags = NIIF_WARNING;
        if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            std::thread::sleep(std::time::Duration::from_secs(15));
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        }
        let _ = DestroyWindow(owner);
    });
}
