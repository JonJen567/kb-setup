//! Small things used all over.
use std::net::UdpSocket;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Milliseconds since 1970, by the clock of Windows. That one can be set back or forward at any moment, so it is only for what
/// has to do with the real time. For how long something takes, or when it is due, there is `ticks`.
pub fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64 }
/// Milliseconds on a clock that nobody can set. It begins far from 0, as 0 stands for "never" in many places.
pub fn ticks() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    1_000_000_000 + START.elapsed().as_millis() as u64
}
/// The time that moves the effects, in seconds. It is the real one, as the page draws them by the same clock.
pub fn effect_time() -> f64 { now() as f64 / 1000.0 }
pub fn sleep(ms: u64) { std::thread::sleep(Duration::from_millis(ms)); }
/// Locks, also after another thread failed while holding the lock.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }
pub fn spawn(work: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new().stack_size(512 * 1024).spawn(work).expect("no more threads")
}
pub fn text(e: impl std::fmt::Display) -> String { e.to_string() }

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
pub fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for part in data.chunks(3) {
        let n = part.iter().fold(0u32, |n, b| n << 8 | *b as u32) << (8 * (3 - part.len()));
        for i in 0..4 { out.push(if i <= part.len() { DIGITS[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }); }
    }
    out
}
/// The kind for web addresses: other signs, and no filling at the end.
pub fn base64url(data: &[u8]) -> String { base64(data).replace('+', "-").replace('/', "_").replace('=', "") }
pub fn from_base64(text: &str) -> Vec<u8> {
    let (mut out, mut n, mut bits) = (Vec::new(), 0u32, 0);
    for b in text.bytes() {
        let Some(v) = DIGITS.iter().position(|d| *d == b) else { continue };
        n = n << 6 | v as u32;
        bits += 6;
        if bits >= 8 { bits -= 8; out.push((n >> bits) as u8); n &= (1 << bits) - 1; }
    }
    out
}

/// Percent-encodes everything but letters, digits and - _ . ~
pub fn escape(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
pub fn unescape(text: &str) -> String {
    let b = text.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let hex = if b[i] == b'%' { text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) } else { None };
        match hex { Some(v) => { out.push(v); i += 3; } None => { out.push(if b[i] == b'+' { b' ' } else { b[i] }); i += 1; } }
    }
    String::from_utf8_lossy(&out).into_owned()
}
pub fn form(pairs: &[(&str, &str)]) -> String { pairs.iter().map(|(k, v)| format!("{k}={}", escape(v))).collect::<Vec<_>>().join("&") }

pub type Res<T> = Result<T, String>;
pub fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain([0]).collect() }
/// Order for lists people read, by the rules of the language Windows is set to.
pub fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    use windows::{core::PCWSTR, Win32::Globalization::lstrcmpiW};
    let (a, b) = (wide(a), wide(b));
    unsafe { lstrcmpiW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr())) }.cmp(&0)
}
/// The file name of a Windows path, and the same without its ending.
pub fn file_name(path: &str) -> &str { path.rsplit('\\').next().unwrap_or(path) }
pub fn stem(path: &str) -> &str { let n = file_name(path); n.rsplit_once('.').map_or(n, |(s, _)| s) }
/// What to call a program: its description, or the product it belongs to when that is written better ("Block Studio" for
/// "BlockStudio") or is all there is. A program that says nothing gets its file name, made easier to read.
pub fn program_name(file: &str, description: Option<&str>, product: Option<&str>) -> String {
    let short = |t: &&str| !t.is_empty() && t.encode_utf16().count() <= 40;
    let joined = |t: &str| t.replace(' ', "").to_lowercase();
    let description = description.map(str::trim).map(|d| d.strip_suffix(".exe").unwrap_or(d)).filter(short);
    let product = product.map(str::trim).filter(short).filter(|p| !p.contains(['\\', '®'])); // parts of Windows all belong to the same product
    match (description, product) {
        (Some(d), Some(p)) if !d.contains(' ') && joined(d) == joined(p) => p.into(),
        (Some(name), _) | (None, Some(name)) => name.into(),
        _ => from_file_name(stem(file)),
    }
}
/// "StardustValley64" as "Stardust Valley". Names that only look like several words, such as "tModMaker", stay in one piece.
fn from_file_name(stem: &str) -> String {
    let bare = ["32", "64"].iter().find_map(|end| stem.strip_suffix(end)).map(|s| s.trim_end_matches(['x', '_', '-', ' ']))
        .filter(|s| s.chars().count() > 2 && s.ends_with(char::is_alphabetic)).unwrap_or(stem);
    let mut words = vec![String::new()];
    let mut before = ' ';
    for c in bare.chars() {
        if before.is_lowercase() && c.is_uppercase() || c == '_' { words.push(String::new()); }
        if c != '_' { words.last_mut().unwrap().push(c); }
        before = c;
    }
    let name = if words.iter().all(|w| w.chars().count() > 2) { words.join(" ") } else { bare.into() };
    let mut rest = name.chars();
    rest.next().map(|first| first.to_uppercase().chain(rest).collect()).unwrap_or_default()
}
/// Waits for a message from this address that `read` can use, at most so long. Others are passed over.
pub fn hear<T>(socket: &UdpSocket, ip: &str, ms: u64, mut read: impl FnMut(&[u8]) -> Option<T>) -> Res<Option<T>> {
    let (until, mut buf) = (ticks() + ms, [0u8; 4096]);
    while ticks() < until {
        socket.set_read_timeout(Some(Duration::from_millis(until.saturating_sub(ticks()).max(1)))).map_err(text)?;
        match socket.recv_from(&mut buf) {
            Ok((n, from)) => if from.ip().to_string() == ip { if let Some(found) = read(&buf[..n]) { return Ok(Some(found)); } },
            Err(_) => sleep(20), // nothing yet, or Windows tells that nobody listens there
        }
    }
    Ok(None)
}
/// How the paths of USB devices name them.
pub fn usb_text(vid: u16, pid: u16) -> String { format!("vid_{vid:04x}&pid_{pid:04x}") }
pub fn is_ipv4(ip: &str) -> bool { ip.parse::<std::net::Ipv4Addr>().is_ok() }
/// An address in a home network, or this PC. Others are never asked for devices.
pub fn is_home_ip(ip: &str) -> bool { ip.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_private() || a.is_link_local() || a.is_loopback()) }
pub fn random(size: usize) -> Vec<u8> {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut out = vec![0; size];
    assert!(unsafe { BCryptGenRandom(None, &mut out, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_ok(), "Windows gave no random numbers");
    out
}
