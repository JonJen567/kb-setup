//! What the app asks Windows: open programs and their windows, a tiny copy of the screen, idle time, icons, the clock.
use crate::util::{base64, file_name, lock, program_name, stem, wide};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;
use windows::core::{Ref, BOOL, HRESULT, PCWSTR, PWSTR};
use windows::Media::Control::{GlobalSystemMediaTransportControlsSessionManager as Sessions, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback};
use windows::Win32::Foundation::{CloseHandle, E_ABORT, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetFileInformationByHandle, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, BY_HANDLE_FILE_INFORMATION};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, K32EnumProcesses, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD, RRF_RT_REG_SZ};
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
/// The names of the values in a key. Windows writes some of its lists that way, with the path of a program as the name.
fn registry_names(root: HKEY, key: &str) -> Vec<String> {
    let path = wide(key);
    let mut open = HKEY::default();
    let mut found = Vec::new();
    unsafe {
        if RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, KEY_READ, &mut open).is_err() { return found; }
        let mut name = vec![0u16; 16_384]; // as long as a name can be
        for i in 0.. {
            let mut size = name.len() as u32;
            if RegEnumValueW(open, i, Some(PWSTR(name.as_mut_ptr())), &mut size, None, None, None, None).is_err() { break; }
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

/// One line of Windows' lists of installed programs. Whatever it does not say is empty.
#[derive(Clone, Debug, Default)]
pub struct Installed { pub name: String, pub maker: String, pub folder: String, pub files: Vec<String> }
pub fn installed_programs() -> Vec<Installed> {
    const LIST: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    const OLDER: &str = "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall"; // 32-bit programs
    [(HKEY_LOCAL_MACHINE, LIST), (HKEY_LOCAL_MACHINE, OLDER), (HKEY_CURRENT_USER, LIST)].into_iter().flat_map(|(root, list)| {
        registry_keys(root, list).into_iter().map(move |k| {
            let key = format!("{list}\\{k}");
            let words = |name: &str| registry_words(root, &key, name).unwrap_or_default().trim().to_string();
            let name = Some(words("DisplayName")).filter(|n| !n.is_empty()).unwrap_or(k.clone()); // some are only known by their key
            let files = ["DisplayIcon", "UninstallString", "QuietUninstallString"].iter().filter_map(|n| program_in(&words(n))).collect();
            Installed { name, maker: words("Publisher"), folder: words("InstallLocation").trim_matches('"').replace('/', "\\").trim_end_matches('\\').to_string(), files }
        })
    }).collect()
}
/// Installed programs that say in which folder they are.
pub fn installed() -> Vec<(String, String)> { installed_programs().into_iter().filter(|p| !p.folder.is_empty()).map(|p| (p.name, p.folder)).collect() }

/// The program file in a command line, such as "C:\\Program Files\\A\\a.exe" /x. None when there is no full path in it.
pub fn program_in(command: &str) -> Option<String> {
    let c = command.trim();
    let c = c.strip_prefix("\\??\\").unwrap_or(c).replace('/', "\\"); // as drivers and services write it
    let low = c.to_ascii_lowercase(); // the same number of bytes
    let path = if let Some(rest) = c.strip_prefix('"') { rest.split('"').next()?.to_string() } else { [".exe", ".sys", ".dll", ".ico"].iter().filter_map(|e| low.find(e)).min().map_or(c.clone(), |at| c[..at + 4].to_string()) };
    let path = path.split(',').next()?.trim().to_string(); // an icon's number in its file
    (path.len() > 3 && path.as_bytes()[0].is_ascii_alphabetic() && path[1..].starts_with(":\\")).then_some(path)
}

/// Programs that Windows starts by itself or finds by their name: services and drivers, what starts at sign-in, and App Paths.
pub fn registered_programs() -> Vec<String> {
    const SERVICES: &str = "SYSTEM\\CurrentControlSet\\Services";
    const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const RUN_OLDER: &str = "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Run";
    const PATHS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\App Paths";
    let services = registry_keys(HKEY_LOCAL_MACHINE, SERVICES).into_iter().filter_map(|k| registry_words(HKEY_LOCAL_MACHINE, &format!("{SERVICES}\\{k}"), "ImagePath"));
    let started = [(HKEY_CURRENT_USER, RUN), (HKEY_LOCAL_MACHINE, RUN), (HKEY_LOCAL_MACHINE, RUN_OLDER)].into_iter()
        .flat_map(|(root, key)| registry_names(root, key).into_iter().filter_map(move |n| registry_words(root, key, &n)));
    let named = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().flat_map(|root| registry_keys(root, PATHS).into_iter().filter_map(move |k| registry_words(root, &format!("{PATHS}\\{k}"), "")));
    services.chain(started).chain(named).filter_map(|c| program_in(&c)).collect()
}

/// Programs that were started on this PC at some time, with the name and maker Windows wrote down for some of them.
/// The file may be gone since: that is what makes this list worth reading.
pub fn started_before() -> Vec<(String, String, String)> {
    const NAMES: &str = "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache";
    const CHECKED: &str = "Software\\Microsoft\\Windows NT\\CurrentVersion\\AppCompatFlags\\Compatibility Assistant\\Store";
    const SWITCHED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FeatureUsage\\AppSwitched";
    let mut all: BTreeMap<String, (String, String, String)> = BTreeMap::new();
    let whole = |p: &str| p.get(1..3) == Some(":\\");
    for value in registry_names(HKEY_CURRENT_USER, NAMES) {
        let Some((path, what)) = value.rsplit_once('.').filter(|(p, _)| whole(p)) else { continue };
        let one = all.entry(path.to_lowercase()).or_insert_with(|| (path.into(), String::new(), String::new()));
        let said = registry_words(HKEY_CURRENT_USER, NAMES, &value).unwrap_or_default().trim().to_string();
        match what { "FriendlyAppName" => one.1 = said, "ApplicationCompany" => one.2 = said, _ => {} }
    }
    let others = [CHECKED, SWITCHED].into_iter().flat_map(|key| registry_names(HKEY_CURRENT_USER, key)).chain(games_played().into_iter().map(|(file, _)| file));
    for path in others.filter(|p| whole(p)) { all.entry(path.to_lowercase()).or_insert_with(|| (path, String::new(), String::new())); }
    all.into_values().filter(|(path, ..)| path.to_lowercase().ends_with(".exe")).collect()
}

/// The names of the installed Store apps, as "Maker.App".
pub fn store_apps() -> Vec<String> {
    const LIST: &str = "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\Repository\\Packages";
    registry_keys(HKEY_CURRENT_USER, LIST).into_iter().flat_map(|k| {
        let shown = registry_words(HKEY_CURRENT_USER, &format!("{LIST}\\{k}"), "DisplayName").filter(|n| !n.starts_with('@') && !n.is_empty());
        k.split('_').next().map(str::to_string).into_iter().chain(shown)
    }).collect()
}

/// The program a shortcut starts, read from the file itself: asking Windows takes some 25 ms for each. None when the path is not
/// written in it in the plain way, and then Windows has to say.
/// The layout: https://learn.microsoft.com/openspecs/windows_protocols/ms-shllink
fn target_in(link: &[u8]) -> Option<String> {
    const HAS_IDS: u32 = 1;
    const HAS_INFO: u32 = 2;
    const UNICODE: u32 = 0x80;
    const HAS_VARIABLES: u32 = 0x200;
    const BY_INSTALLER: u32 = 0x1000;
    const WITH_VARIABLES: u32 = 0xA000_0001; // the block with a path such as %ProgramFiles%\App\app.exe
    let short = |at: usize| Some(u16::from_le_bytes(link.get(at..at + 2)?.try_into().ok()?) as usize);
    let long = |at: usize| Some(u32::from_le_bytes(link.get(at..at.checked_add(4)?)?.try_into().ok()?));
    let flags = long(20).filter(|_| long(0) == Some(0x4C))?;
    if flags & BY_INSTALLER != 0 { return None; } // the installer knows where it is
    let mut at = 0x4C;
    if flags & HAS_IDS != 0 { at += 2 + short(at)?; }
    let info = at;
    if flags & HAS_INFO != 0 { at += long(at)?.max(4) as usize; }
    if flags & HAS_VARIABLES != 0 {
        // The texts: a name, the folder, the words that go with it and so on, each with its length before it.
        for text in 2..7 { if flags & 1 << text != 0 { at += 2 + short(at)? * if flags & UNICODE != 0 { 2 } else { 1 }; } }
        while let Some(size) = long(at).filter(|s| *s >= 8) {
            if long(at + 4)? == WITH_VARIABLES {
                let path: Vec<u16> = link.get(at + 268..at + 788)?.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                return Some(until_zero(&path)).filter(|p| !p.is_empty());
            }
            at = at.checked_add(size as usize)?;
        }
        return None;
    }
    if flags & HAS_INFO == 0 || long(info + 8)? & 3 != 1 { return None; } // not on a drive of this PC
    let text = |place: usize| { let from = link.get(info + long(info + place)? as usize..)?; std::str::from_utf8(from.split(|b| *b == 0).next()?).ok().filter(|t| t.is_ascii()).map(str::to_string) };
    let path = text(16)? + &text(24)?;
    (path.get(1..3) == Some(":\\")).then_some(path)
}

/// Shortcuts in the Start menu, on the desktop and on the taskbar, as (name, program). Windows is not asked to look for programs that moved.
pub fn shortcuts() -> Vec<(String, String)> { shortcuts_by(target_in) }
fn shortcuts_by(read: fn(&[u8]) -> Option<String>) -> Vec<(String, String)> {
    use windows::{core::Interface, Win32::System::Com::{IPersistFile, STGM_READ}};
    use_com();
    let place = |name: &str, below: &str| std::env::var_os(name).map(|p| PathBuf::from(p).join(below));
    // A desktop may hold whole projects with thousands of folders, so only two deep there.
    let mut left: Vec<(PathBuf, u8)> = [(place("APPDATA", "Microsoft\\Windows\\Start Menu"), 0), (place("ProgramData", "Microsoft\\Windows\\Start Menu"), 0), (known_folder("Desktop"), 4), (place("PUBLIC", "Desktop"), 4),
        (place("APPDATA", "Microsoft\\Internet Explorer\\Quick Launch"), 0)].into_iter().filter_map(|(p, depth)| Some((p?, depth))).collect();
    let mut found = Vec::new();
    let Ok(link) = (unsafe { CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_ALL) }) else { return found };
    let Ok(file) = link.cast::<IPersistFile>() else { return found };
    while let Some((folder, depth)) = left.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() { if depth < 6 { left.push((path, depth + 1)); } continue; }
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) { continue; }
            let program = std::fs::read(&path).ok().and_then(|b| read(&b)).or_else(|| {
                let (name, mut target) = (wide(&path.to_string_lossy()), [0u16; 1024]);
                let told = unsafe { file.Load(PCWSTR(name.as_ptr()), STGM_READ).is_ok() && link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32).is_ok() };
                told.then(|| until_zero(&target))
            });
            found.push((path.file_stem().unwrap_or_default().to_string_lossy().into_owned(), full_path(&program.unwrap_or_default())));
        }
    }
    found
}
/// A path with names such as %ProgramFiles% in it, written out.
fn full_path(path: &str) -> String {
    let mut out = path.to_string();
    while let Some((before, rest)) = out.split_once('%').map(|(a, b)| (a.to_string(), b.to_string())) {
        let Some((name, after)) = rest.split_once('%') else { break };
        let Ok(value) = std::env::var(name) else { break };
        out = format!("{before}{value}{after}");
        if out.len() > 4000 { break; }
    }
    out
}

// ---- Storage ----

/// One of this person's own folders, wherever they have moved it.
pub fn known_folder(name: &str) -> Option<PathBuf> {
    let id = match name {
        "Downloads" => FOLDERID_Downloads, "Desktop" => FOLDERID_Desktop, "Documents" => FOLDERID_Documents,
        "Pictures" => FOLDERID_Pictures, "Videos" => FOLDERID_Videos, "Music" => FOLDERID_Music, "SavedGames" => FOLDERID_SavedGames, "LocalLow" => FOLDERID_LocalAppDataLow,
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

/// Whether Windows writes down when a file is opened. Where it does not, the dates only say when something was changed.
/// The lowest bit turns it off, whoever decided that: the person, or Windows itself for large drives.
/// https://learn.microsoft.com/openspecs/windows_protocols/ms-fsa/4e3695bd-7574-4f24-a223-b4679c065b63
pub fn notes_use() -> bool { keeps_use(registry_number(HKEY_LOCAL_MACHINE, "SYSTEM\\CurrentControlSet\\Control\\FileSystem", "NtfsDisableLastAccessUpdate")) }
fn keeps_use(setting: Option<u64>) -> bool { setting.unwrap_or(0) & 1 == 0 }

/// The number of the drive and of the file or folder on it. Another folder that took over the name has another number.
pub fn which(path: &Path) -> Option<(u32, u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    let file = std::fs::OpenOptions::new().access_mode(0).share_mode(7).custom_flags(0x0220_0000).open(path).ok()?; // a folder too, and a link itself instead of where it leads
    let mut said = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(windows::Win32::Foundation::HANDLE(file.as_raw_handle()), &mut said) }.ok()?;
    Some((said.dwVolumeSerialNumber, (said.nFileIndexHigh as u64) << 32 | said.nFileIndexLow as u64))
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum May { Yes, WithAdmin, InUse, No }
/// Whether this person may take a file or folder away from where it is. Asks for the right to it and lets go again: nothing is changed.
pub fn may_move(path: &Path) -> May {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x1_0000;
    match std::fs::OpenOptions::new().access_mode(DELETE).share_mode(7).custom_flags(0x0220_0000).open(path).map_err(|e| e.raw_os_error()) {
        Ok(_) => May::Yes,
        Err(Some(5)) => May::WithAdmin, // access denied
        Err(Some(32 | 33)) => May::InUse, // a program holds it
        Err(_) => May::No,
    }
}
/// Whether this person is an administrator, who answers Windows' question for rights with a click. When another person must type a
/// password instead, that person does the moving, and it would end up in their Recycle Bin.
pub fn is_admin() -> bool {
    use windows::Win32::{Foundation::HANDLE, Security::{GetTokenInformation, TokenElevationType, TokenElevationTypeFull, TokenElevationTypeLimited, TOKEN_ELEVATION_TYPE, TOKEN_QUERY}, System::Threading::{GetCurrentProcess, OpenProcessToken}};
    let (mut token, mut kind, mut size) = (HANDLE::default(), TOKEN_ELEVATION_TYPE(0), 0);
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() { return false; }
        let read = GetTokenInformation(token, TokenElevationType, Some(&mut kind as *mut _ as *mut c_void), std::mem::size_of_val(&kind) as u32, &mut size).is_ok();
        let _ = CloseHandle(token);
        read && (kind == TokenElevationTypeLimited || kind == TokenElevationTypeFull)
    }
}
/// Whether other people have an account that was used on this PC. Their programs are not all in the lists this person can read.
pub fn shared_pc() -> bool { registry_keys(HKEY_LOCAL_MACHINE, "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ProfileList").iter().filter(|k| k.starts_with("S-1-5-21-") || k.starts_with("S-1-12-1-")).count() > 1 }
fn is_fixed(root: &str) -> bool { const FIXED: u32 = 3; let root = wide(root); unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == FIXED } }
/// Whether a file that is not found is really gone. On a drive that is not connected, or in a network, that cannot be known.
pub fn is_gone(path: &str) -> bool { path.get(1..3) == Some(":\\") && is_fixed(&path[..3]) && std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) }

/// The drives inside this PC as (name, size, free).
pub fn drives() -> Vec<(String, u64, u64)> {
    let all = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| all & 1 << i != 0).filter_map(|i| {
        let name = format!("{}:", (b'A' + i) as char);
        let root = wide(&format!("{name}\\"));
        let (mut total, mut free) = (0, 0);
        if !is_fixed(&format!("{name}\\")) { return None; }
        unsafe { GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), None, Some(&mut total), Some(&mut free)) }.ok()?;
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
    if !is_fixed(&until_zero(&root)) { return Err(NONE.into()); } // Windows deletes for good on memory sticks and in networks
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
/// With `admin`, Windows asks for administrator rights first. Without an answer nothing is moved.
/// https://learn.microsoft.com/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-setoperationflags
pub fn recycle(paths: &[PathBuf], admin: bool) -> Result<(), String> {
    let said = |e: windows::core::Error| e.message().to_string();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(said)?;
        let quiet = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD;
        // Windows' own question for rights comes although errors are silent, and at once instead of after a question whether to ask.
        work.SetOperationFlags(if admin { quiet | FOFX_SHOWELEVATIONPROMPT | FOFX_REQUIREELEVATION } else { quiet }).map_err(said)?;
        if admin { let _ = work.SetOwnerWindow(GetForegroundWindow()); } // without a window in front the question only blinks on the taskbar
        let guard: IFileOperationProgressSink = OnlyToBin.into();
        let mut count = 0;
        for path in paths {
            let name = wide(&path.to_string_lossy());
            match SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(name.as_ptr()), None) {
                Ok(item) => { work.DeleteItem(&item, &guard).map_err(said)?; count += 1; }
                Err(_) if std::fs::symlink_metadata(path).is_ok() && name.len() > 260 => return Err("its path is too long for the Recycle Bin, so it was left alone".into()),
                Err(_) => {} // one that is gone already needs no moving
            }
        }
        if count == 0 { return Err("Windows could not open it, so it was left alone".into()); }
        work.PerformOperations().map_err(said)?;
        if admin && work.GetAnyOperationsAborted().is_ok_and(|a| a.as_bool()) { return Err("Windows was not given administrator rights, so it was left alone".into()); }
        Ok(())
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

/// The files of everything that runs, with or without a window. Of a few that belong to Windows only the name is known.
pub fn running_files() -> Vec<String> {
    let files: BTreeMap<String, String> = running_programs().into_iter().map(|(id, name)| file_of(id).unwrap_or(name)).map(|f| (f.to_lowercase(), f)).collect();
    files.into_values().collect()
}
/// The files of all programs with a window.
pub fn programs() -> Vec<String> {
    let files: BTreeMap<String, String> = windows().into_iter().map(|(_, file)| (file.to_lowercase(), file)).collect();
    files.into_values().collect()
}

/// The name a program file gives itself.
pub fn description(file: &str) -> Option<String> { says(file, "FileDescription") }
/// What a program file says of itself: "ProductName", "CompanyName" and so on.
pub fn says(file: &str, what: &str) -> Option<String> {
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
            .find_map(|l| value(&format!("\\StringFileInfo\\{l}\\{what}")).map(until_zero))
            .map(|name| name.trim().to_string()).filter(|name| !name.is_empty())
    }
}

/// What people call the program in this file.
pub fn program(file: &str) -> String { program_name(file, description(file).as_deref(), says(file, "ProductName").as_deref()) }

/// The same, read from the file again only when that has changed: a page asks for the same programs each time.
fn known_name(file: &str) -> String {
    static KEPT: Mutex<BTreeMap<String, (SystemTime, String)>> = Mutex::new(BTreeMap::new());
    let Some(time) = std::fs::metadata(file).ok().and_then(|m| m.modified().ok()) else { return program(file) };
    let mut kept = lock(&KEPT);
    if let Some((_, name)) = kept.get(file).filter(|(t, _)| *t == time) { return name.clone(); }
    let name = program(file);
    if kept.len() > 500 { kept.clear(); }
    kept.insert(file.into(), (time, name.clone()));
    name
}

/// The programs with a window as (id, name, megabytes of memory).
pub fn apps() -> Vec<(String, String, u64)> {
    let mut seen = HashSet::new();
    let mut found: Vec<(String, String, u64)> = windows().into_iter().filter(|(_, file)| seen.insert(stem(file).to_lowercase()))
        .map(|(_, file)| (stem(&file).to_string(), known_name(&file), 0)).collect();
    // Only the numbers of all that runs: the list that `running_programs` reads costs several times as much.
    let (mut ids, mut size) = (vec![0u32; 4096], 0u32);
    if !unsafe { K32EnumProcesses(ids.as_mut_ptr(), ids.len() as u32 * 4, &mut size) }.as_bool() { size = 0; }
    for id in &ids[..size as usize / 4] {
        let Some(file) = file_of(*id) else { continue }; // what may not be asked for its name does not tell its memory either
        if let Some(app) = found.iter_mut().find(|a| a.0.eq_ignore_ascii_case(stem(&file))) { app.2 += unsafe { memory_of(*id) }; }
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

/// The most memory this program ever held at once.
#[cfg(test)]
pub fn most_memory() -> u64 {
    let mut m = PROCESS_MEMORY_COUNTERS::default();
    unsafe { let _ = GetProcessMemoryInfo(windows::Win32::System::Threading::GetCurrentProcess(), &mut m, size_of::<PROCESS_MEMORY_COUNTERS>() as u32); }
    m.PeakWorkingSetSize as u64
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

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    /// A shortcut as Windows writes it, to a path on a drive or to one with variables.
    fn link(flags: u32, path: &str, variables: &str) -> Vec<u8> {
        let mut b = vec![0u8; 0x4C];
        b[0] = 0x4C;
        b[20..24].copy_from_slice(&flags.to_le_bytes());
        if flags & 1 != 0 { b.extend([3, 0, 7, 7, 7]); }
        if flags & 2 != 0 {
            let end = 28 + path.len() as u32 + 1; // the head, the path, and an empty text after it
            for n in [end + 1, 28, 1, 0, 28, 0, end] { b.extend(n.to_le_bytes()); }
            b.extend(path.bytes().chain([0, 0]));
        }
        if flags & 4 != 0 { b.extend([2, 0, b'a', 0, b'b', 0]); }
        if flags & 0x200 != 0 {
            b.extend([8, 0, 0, 0, 1, 2, 3, 4]); // a block that says nothing here
            b.extend([0x314u32, 0xA000_0001].iter().flat_map(|n| n.to_le_bytes()));
            b.extend([0u8; 260]);
            let wide: Vec<u8> = variables.encode_utf16().chain(std::iter::repeat(0)).take(260).flat_map(u16::to_le_bytes).collect();
            b.extend(wide);
        }
        b.extend([0u8; 4]);
        b
    }

    #[test]
    fn a_shortcut_says_itself_what_it_starts() {
        let path = "C:\\Quarkle\\paint.exe";
        assert_eq!(target_in(&link(0x83, path, "")).as_deref(), Some(path));
        assert_eq!(target_in(&link(0x82, path, "")).as_deref(), Some(path));
        assert_eq!(target_in(&link(0x287, path, "%ProgramFiles%\\Quarkle\\paint.exe")).as_deref(), Some("%ProgramFiles%\\Quarkle\\paint.exe"));
        // Then Windows is asked: no path, one of the installer, letters of an unknown alphabet, another PC.
        for odd in [link(0x81, "", ""), link(0x1083, path, ""), link(0x83, "C:\\M\u{e5}lar\\paint.exe", ""), link(0x83, "\\\\nas\\paint.exe", ""), link(0x281, "", "")] { assert_eq!(target_in(&odd), None); }
        // Cut off anywhere, or with any number in it made as large as it can be, it is only a shortcut that says nothing or something else.
        let whole = link(0x287, path, "%ProgramFiles%\\Quarkle\\paint.exe");
        for n in 0..whole.len() { target_in(&whole[..n]); }
        for whole in [whole, link(0x83, path, "")] {
            for n in 0..whole.len() - 4 { let mut bad = whole.clone(); bad[n..n + 4].fill(0xFF); target_in(&bad); }
        }
    }

    #[test]
    #[ignore = "compares the shortcuts of this PC with what Windows says, only reading"]
    fn shortcuts_are_read_as_windows_reads_them() {
        let clock = std::time::Instant::now();
        let ours = shortcuts();
        let took = clock.elapsed();
        let theirs = shortcuts_by(|_| None);
        let other: Vec<_> = ours.iter().zip(&theirs).filter(|(a, b)| !a.0.eq(&b.0) || !a.1.eq_ignore_ascii_case(&b.1)).collect();
        println!("{} shortcuts in {took:?}, and by Windows in {:?}. Not the same: {}", ours.len(), clock.elapsed() - took, other.len());
        for (a, b) in other { println!("  {} | {}", a.1, b.1); }
        assert_eq!(ours.len(), theirs.len());
    }
}
