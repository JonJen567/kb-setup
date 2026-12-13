//! Lights of any brand, through OpenRGB (openrgb.org): a free program that can drive most RGB devices.
//! While its SDK server runs on this PC, every device it finds joins the lights here.
//! Message layout from OpenRGB's own Documentation/OpenRGBSDK.md. Protocol 3 is asked for, as both
//! older and newer servers speak it and it has every field needed here.
use crate::color::{round, Rgb};
use crate::devices::{is_ours, CHANGES};
use crate::engine::{Device, Info};
use crate::util::{lock, now, sleep, text, Res};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PORT: u16 = 6742;
const PROTOCOL: u32 = 3;
const RETRY: u64 = 10_000;
const ANSWER: u64 = 4000;
const COUNT: u32 = 0;
const DATA: u32 = 1;
const VERSION: u32 = 40;
const NAME: u32 = 50;
const LIST_CHANGED: u32 = 100;
const LEDS: u32 = 1050;
const MODE: u32 = 1101;
const PER_LED: u32 = 1; // how a mode takes its colours
const MODE_COLORS: u32 = 2;
const SAVES_ITSELF: u32 = 1 << 9; // mode flag
const STEPS: f64 = 24.0; // different places across one device; more would only cost time
const STEADY: u64 = 2000;
const LARGEST: usize = 16 << 20; // no real message is longer
const GONE: &str = "Not found by OpenRGB";

fn kind_of(number: u32) -> Option<&'static str> { 
    Some(match number { 0..=3 | 14 | 15 => "pc", 4 => "strip", 5 => "keyboard", 6 => "mouse", 7 => "mousepad", 8 | 9 => "headset", 10 => "controller", 11 => "lamp", 12 => "speaker", _ => return None })
}
/// Where a device sits in the room, left to right, for effects that move. Others span the whole width.
fn place_of(kind: Option<&str>) -> (f64, f64) {
    match kind { Some("keyboard") => (0.1, 0.6), Some("mouse") => (0.6, 0.7), Some("mousepad") => (0.4, 0.6), Some("controller") => (0.85, 0.95), Some("headset") => (0.2, 0.3), Some("pc") => (0.9, 1.0), _ => (0.0, 1.0) }
}

pub fn packet(device: u32, id: u32, data: &[u8]) -> Vec<u8> {
    [b"ORGB".as_slice(), &device.to_le_bytes(), &id.to_le_bytes(), &(data.len() as u32).to_le_bytes(), data].concat()
}
fn color(rgb: &Rgb) -> [u8; 4] { [rgb[0] as u8, rgb[1] as u8, rgb[2] as u8, 0] }
fn sized(body: Vec<u8>) -> Vec<u8> { [(body.len() as u32 + 4).to_le_bytes().to_vec(), body].concat() }
pub fn led_data(colors: &[Rgb]) -> Vec<u8> { sized([(colors.len() as u16).to_le_bytes().to_vec(), colors.iter().flat_map(color).collect()].concat()) }
/// A mode's own colours are the last thing in its description.
pub fn mode_data(mode: &Mode, colors: &[Rgb]) -> Vec<u8> {
    let mut raw = mode.raw.clone();
    let start = raw.len() - 4 * mode.colors;
    if !colors.is_empty() { for i in 0..mode.colors { raw[start + 4 * i..][..4].copy_from_slice(&color(&colors[i % colors.len()])); } }
    sized([mode.index.to_le_bytes().to_vec(), raw].concat())
}

#[derive(Clone, Debug)]
pub struct Mode { pub index: u32, pub name: String, flags: u32, color_mode: u32, pub colors: usize, raw: Vec<u8> }
#[derive(Debug)]
pub struct Description { kind: u32, pub name: String, serial: String, location: String, active: i32, pub modes: Vec<Mode>, leds: usize, pub places: Vec<f64> }

struct Parts<'a> { data: &'a [u8], at: usize }
impl<'a> Parts<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        let part = self.at.checked_add(n).and_then(|end| self.data.get(self.at..end)).ok_or("OpenRGB sent a message that was cut short")?;
        self.at += n;
        Ok(part)
    }
    fn short(&mut self) -> Res<usize> { let b = self.take(2)?; Ok(u16::from_le_bytes([b[0], b[1]]) as usize) }
    fn long(&mut self) -> Res<u32> { let b = self.take(4)?; Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]])) }
    fn text(&mut self) -> Res<String> {
        let n = self.short()?;
        let part = self.take(n)?;
        Ok(String::from_utf8_lossy(part.split(|b| *b == 0).next().unwrap_or(part)).into_owned())
    }
}

/// Reads a controller's description.
pub fn parse(data: &[u8], protocol: u32) -> Res<Description> {
    let mut p = Parts { data, at: 4 }; // its own size comes first
    let kind = p.long()?;
    let name = p.text()?;
    if protocol >= 1 { p.text()?; } // vendor
    p.text()?; // description
    p.text()?; // version
    let (serial, location) = (p.text()?, p.text()?);
    let count = p.short()?;
    let active = p.long()? as i32;
    let mut modes = Vec::new();
    for index in 0..count as u32 {
        let start = p.at;
        let name = p.text()?;
        p.long()?; // value
        let flags = p.long()?;
        p.take(8 + if protocol >= 3 { 8 } else { 0 } + 8 + 4 + if protocol >= 3 { 4 } else { 0 } + 4)?; // ranges, speed, brightness, direction
        let color_mode = p.long()?;
        let colors = p.short()?;
        p.take(4 * colors)?;
        modes.push(Mode { index, name, flags, color_mode, colors, raw: data[start..p.at].to_vec() });
    }
    // Where each light is across its device, 0 to 1.
    let mut places = Vec::new();
    for _ in 0..p.short()? {
        p.text()?;
        p.take(12)?; // type, least and most lights
        let count = p.long()? as usize;
        if count > 65535 { return Err("OpenRGB sent a message that makes no sense".into()); }
        let length = p.short()?;
        let mut map = Parts { data: p.take(length)?, at: 0 };
        let mut xs: Vec<f64> = (0..count).map(|i| if count > 1 { i as f64 / (count - 1) as f64 } else { 0.5 }).collect();
        if length >= 8 {
            let (height, width) = (map.long()? as u64, map.long()? as u64);
            for i in 0..height.saturating_mul(width) {
                let Ok(led) = map.long() else { break };
                if let Some(x) = xs.get_mut(led as usize) { *x = if width > 1 { (i % width) as f64 / (width - 1) as f64 } else { 0.5 }; } // other numbers mark a gap
            }
        }
        places.extend(xs);
    }
    let leds = p.short()?;
    places.resize(leds, 0.5);
    Ok(Description { kind, name, serial, location, active, modes, leds, places })
}

/// The mode to show colours with, in the order OpenRGB itself prefers.
pub fn pick_mode(modes: &[Mode]) -> Option<&Mode> {
    ["Direct", "Custom", "Static"].iter().find_map(|name| modes.iter().find(|m| m.name == *name
        && (m.color_mode == PER_LED || (m.color_mode == MODE_COLORS && m.colors > 0))))
}

/// The same device keeps its id, and so its own colour, as long as it keeps its name and serial number.
fn id_of(c: &Description, taken: &HashSet<String>) -> String {
    let mut slug = String::new();
    for ch in format!("{} {}", c.name, c.serial).to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() { slug.push(ch); } else if !slug.ends_with('-') { slug.push('-'); }
    }
    let slug = slug.trim_matches('-');
    let base = format!("rgb-{}", &slug[..slug.len().min(50)]);
    let mut id = base.clone();
    for n in 2.. { if !taken.contains(&id) { break; } id = format!("{base}-{n}"); }
    id
}

/// One OpenRGB device as it is now.
struct Found {
    ready: bool,
    number: u32,
    mode: Mode,
    before: Option<Mode>, // what it showed before this app, given back on release
    map: Vec<usize>, // each light's place in the colours
    live: bool,
    entered: bool,
    written: Option<Vec<Rgb>>,
    waiting: Option<(Vec<Rgb>, u64)>,
}

/// The same, in the form the engine drives.
pub struct RgbDevice { found: Arc<Mutex<Found>>, link: Arc<Link> }

/// Takes a fresh description, at first and each time OpenRGB's list changes.
fn describe(id: &str, number: u32, c: &Description, mode: &Mode, before: Option<Mode>) -> (Info, Found) {
    let kind = kind_of(c.kind);
    let (from, to) = place_of(kind);
    let steps: Vec<i64> = c.places.iter().map(|x| round(x.clamp(0.0, 1.0) * (STEPS - 1.0)) as i64).collect();
    let mut used = steps.clone();
    used.sort();
    used.dedup();
    let positions = if used.is_empty() { vec![(from + to) / 2.0] } else { used.iter().map(|s| from + (to - from) * *s as f64 / (STEPS - 1.0)).collect() };
    // Modes other than Direct may be written to the device's memory each time, which wears it out.
    // There, only a colour that has stood still for a moment is sent, so moving effects leave such a device as it is.
    let live = mode.name == "Direct" && mode.flags & SAVES_ITSELF == 0;
    let mut info = Info::new(id, &c.name, positions, 80, if live { 5000 } else { 500 });
    info.kind = kind.map(str::to_string);
    let before = before.or_else(|| usize::try_from(c.active).ok().and_then(|i| c.modes.get(i)).cloned());
    let map = steps.iter().map(|s| used.iter().position(|u| u == s).unwrap_or(0)).collect();
    (info, Found { ready: true, number, mode: mode.clone(), before, map, live, entered: false, written: None, waiting: None })
}

impl Device for RgbDevice {
    fn connect(&mut self) -> Res<()> {
        let mut f = lock(&self.found);
        if !f.ready { return Err(GONE.into()); }
        f.written = None;
        f.entered = false;
        Ok(())
    }

    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let mut f = lock(&self.found);
        if !f.ready { return Err(GONE.into()); }
        if !f.live {
            if f.written.as_deref() == Some(colors) { return Ok(()); }
            match &f.waiting {
                Some((same, since)) if same == colors => if now() - since < STEADY { return Ok(()); },
                _ => { f.waiting = Some((colors.to_vec(), now())); return Ok(()); }
            }
            self.link.send(f.number, MODE, &mode_data(&f.mode, if f.mode.color_mode == MODE_COLORS { colors } else { &[] }));
        }
        if f.live && !f.entered {
            f.entered = true;
            self.link.send(f.number, MODE, &mode_data(&f.mode, &[]));
        }
        if f.mode.color_mode == PER_LED {
            let all: Vec<Rgb> = f.map.iter().map(|i| colors.get(*i).copied().unwrap_or_default()).collect();
            self.link.send(f.number, LEDS, &led_data(&all));
        }
        f.written = Some(colors.to_vec());
        Ok(())
    }

    fn release(&mut self) -> Res<()> {
        let f = lock(&self.found);
        if let (true, Some(before), Some(_)) = (f.ready, &f.before, &f.written) { self.link.send(f.number, MODE, &mode_data(before, &[])); }
        Ok(())
    }
}

/// The way out to the server, shared by all devices.
#[derive(Default)]
struct Link(Mutex<Option<TcpStream>>);
impl Link {
    fn send(&self, device: u32, id: u32, data: &[u8]) {
        let mut out = lock(&self.0);
        if let Some(s) = out.as_mut() { if s.write_all(&packet(device, id, data)).is_err() { let _ = s.shutdown(Shutdown::Both); *out = None; } }
    }
}

type Add = Box<dyn Fn(Arc<Mutex<Info>>, Box<dyn Device>) + Send + Sync>;
type Drop = Box<dyn Fn(&str) + Send + Sync>;
type Known = (String, Arc<Mutex<Info>>, Arc<Mutex<Found>>);

pub struct OpenRgb {
    add: Add, // hands a new device to the engine
    drop: Drop, // and takes one back
    port: u16,
    link: Arc<Link>,
    devices: Mutex<Vec<Known>>,
    connected: AtomicBool,
    skipped: Mutex<Vec<String>>, // names of devices without a usable mode
    stopped: AtomicBool,
}

/// Reading from the server, for one connection.
struct Session<'a> { rgb: &'a OpenRgb, socket: TcpStream, buffer: Vec<u8>, changed: bool }

impl Session<'_> {
    /// The next whole message, or none when nothing came within the socket's timeout.
    fn next(&mut self) -> Res<Option<(u32, u32, Vec<u8>)>> {
        loop {
            if self.buffer.len() >= 16 {
                if !self.buffer.starts_with(b"ORGB") { return Err("Not an OpenRGB server".into()); }
                let word = |at: usize| u32::from_le_bytes([self.buffer[at], self.buffer[at + 1], self.buffer[at + 2], self.buffer[at + 3]]);
                let (device, id, size) = (word(4), word(8), word(12) as usize);
                if size > LARGEST { return Err("Not an OpenRGB server".into()); }
                if self.buffer.len() >= 16 + size {
                    let data = self.buffer[16..16 + size].to_vec();
                    self.buffer.drain(..16 + size);
                    if id == LIST_CHANGED {
                        // The numbers may now mean other devices, so nothing is sent until the list is read again.
                        self.changed = true;
                        self.rgb.unready();
                    }
                    return Ok(Some((device, id, data)));
                }
            }
            let mut part = [0u8; 16384];
            match self.socket.read(&mut part) {
                Ok(0) => return Err("OpenRGB closed".into()),
                Ok(n) => self.buffer.extend(&part[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Ok(None),
                Err(e) => return Err(text(e)),
            }
        }
    }

    /// None when it does not answer in time.
    fn ask(&mut self, device: u32, id: u32, data: &[u8]) -> Res<Option<Vec<u8>>> {
        self.rgb.link.send(device, id, data);
        let until = now() + ANSWER;
        while now() < until {
            if let Some((from, what, data)) = self.next()? { if what == id && (id != DATA || from == device) { return Ok(Some(data)); } }
        }
        Ok(None)
    }

    fn read(&mut self, protocol: u32) -> Res<()> {
        let silent = "OpenRGB does not answer";
        let answer = self.ask(0, COUNT, &[])?.ok_or(silent)?;
        let count = Parts { data: &answer, at: 0 }.long()?;
        let mut found = Vec::new();
        for number in 0..count {
            if self.changed { return Ok(()); }
            let wanted = protocol.to_le_bytes();
            found.push(parse(&self.ask(number, DATA, if protocol > 0 { &wanted } else { &[] })?.ok_or(silent)?, protocol)?);
        }
        if !self.changed { self.rgb.take(&found); }
        Ok(())
    }

    /// Returns when the server goes away.
    fn run(&mut self) -> Res<()> {
        // The very first server versions do not know this question.
        let version = self.ask(0, VERSION, &PROTOCOL.to_le_bytes())?.and_then(|d| Parts { data: &d, at: 0 }.long().ok()).unwrap_or(0);
        self.rgb.link.send(0, NAME, b"KB.Setup\0");
        self.changed = true;
        let mut seen = 0;
        while !self.rgb.stopped.load(Ordering::Relaxed) {
            let changes = CHANGES.load(Ordering::Relaxed);
            if self.changed || changes != seen {
                (self.changed, seen) = (false, changes);
                self.read(version.min(PROTOCOL))?;
            } else { self.next()?; }
        }
        Ok(())
    }
}

impl OpenRgb {
    pub fn new(add: Add, drop: Drop, port: u16) -> OpenRgb {
        OpenRgb { add, drop, port, link: Arc::default(), devices: Mutex::default(), connected: AtomicBool::new(false), skipped: Mutex::default(), stopped: AtomicBool::new(false) }
    }

    pub fn connected(&self) -> bool { self.connected.load(Ordering::Relaxed) }
    /// How many devices it gives us.
    pub fn count(&self) -> usize { lock(&self.devices).iter().filter(|(_, _, f)| lock(f).ready).count() }
    pub fn snapshot(&self) -> Value { json!({ "connected": self.connected.load(Ordering::Relaxed), "skipped": *lock(&self.skipped) }) }
    fn unready(&self) { for (_, _, found) in lock(&self.devices).iter() { lock(found).ready = false; } }

    fn take(&self, list: &[Description]) {
        let mut taken = HashSet::new();
        let mut skipped = Vec::new();
        let mut devices = lock(&self.devices);
        for (number, c) in list.iter().enumerate() {
            if is_ours(kind_of(c.kind), &c.name, &c.location) || c.leds == 0 { continue; }
            let Some(mode) = pick_mode(&c.modes) else { skipped.push(c.name.clone()); continue };
            let id = id_of(c, &taken);
            taken.insert(id.clone());
            let known = devices.iter().find(|d| d.0 == id).cloned();
            let before = known.as_ref().and_then(|d| lock(&d.2).before.clone());
            let (info, found) = describe(&id, number as u32, c, mode, before);
            if let Some((_, old_info, old_found)) = known {
                *lock(&old_info) = info;
                *lock(&old_found) = found;
            } else {
                let (info, found) = (Arc::new(Mutex::new(info)), Arc::new(Mutex::new(found)));
                devices.push((id, info.clone(), found.clone()));
                (self.add)(info, Box::new(RgbDevice { found, link: self.link.clone() }));
            }
        }
        devices.retain(|(id, _, _)| {
            let stays = taken.contains(id) || !list.iter().any(|c| *id == id_of(c, &HashSet::new())); // unplugged ones may come back
            if !stays { (self.drop)(id); } // this app drives it itself after all
            stays
        });
        *lock(&self.skipped) = skipped;
        self.connected.store(true, Ordering::Relaxed);
    }

    fn session(&self) -> Res<()> {
        let socket = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_secs(3)).map_err(text)?;
        socket.set_nodelay(true).map_err(text)?;
        socket.set_read_timeout(Some(Duration::from_millis(500))).map_err(text)?;
        socket.set_write_timeout(Some(Duration::from_secs(2))).map_err(text)?;
        *lock(&self.link.0) = Some(socket.try_clone().map_err(text)?);
        Session { rgb: self, socket, buffer: Vec::new(), changed: false }.run()
    }

    pub fn run(&self) {
        while !self.stopped.load(Ordering::Relaxed) {
            let _ = self.session();
            self.connected.store(false, Ordering::Relaxed);
            self.unready();
            if self.stopped.load(Ordering::Relaxed) { break; } // stop() closes the link itself, after the last messages
            *lock(&self.link.0) = None;
            sleep(RETRY);
        }
    }

    /// Lets the last messages out first.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(s) = lock(&self.link.0).take() { let _ = s.shutdown(Shutdown::Write); sleep(100); }
    }
}

// ---- OpenRGB itself, when KB.Setup fetched it ----

/// The official file for Windows from openrgb.org, and its SHA-256. Any other file is refused.
const FILE: &str = "https://codeberg.org/OpenRGB/OpenRGB/releases/download/release_1.1/OpenRGB_1.1_Windows_64_8e16de2.zip";
const FILE_SHA256: &str = include_str!("../openrgb.sha256");
const FIRST_LOOK: u64 = 60_000;
const QUIET: u32 = 0x0800_0000; // no window

/// Runs OpenRGB's server out of sight, and only on a PC where it finds something this app cannot drive itself.
/// Without administrator rights it reaches USB devices, not memory or motherboards, and needs no driver for that.
pub struct Program { folder: PathBuf, wanted: Mutex<Option<bool>>, child: Mutex<Option<Child>>, busy: AtomicBool, error: Mutex<Option<String>> }

impl Program {
    pub fn new(root: &Path, saved: &Value) -> Program {
        Program { folder: root.join("openrgb"), wanted: Mutex::new(saved["use"].as_bool()), child: Mutex::default(), busy: AtomicBool::new(false), error: Mutex::default() }
    }
    pub fn saved(&self) -> Value { json!({ "use": *lock(&self.wanted) }) }
    /// The zip has everything in a folder of its own.
    fn file(&self) -> Option<PathBuf> {
        let folders = std::fs::read_dir(&self.folder).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir());
        std::iter::once(self.folder.clone()).chain(folders).map(|f| f.join("OpenRGB.exe")).find(|f| f.exists())
    }
    pub fn snapshot(&self) -> Value {
        json!({ "installed": self.file().is_some(), "use": *lock(&self.wanted), "running": lock(&self.child).is_some(), "busy": self.busy.load(Ordering::Relaxed), "error": *lock(&self.error),
            "possible": !FILE_SHA256.trim().is_empty() })
    }

    fn start(&self) -> Res<()> {
        use std::os::windows::process::CommandExt;
        let file = self.file().ok_or("OpenRGB is not here")?;
        let mut child = lock(&self.child);
        if child.is_some() { return Ok(()); }
        *child = Some(Command::new(&file).args(["--server", "--noautoconnect"]).current_dir(file.parent().unwrap_or(&self.folder))
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(QUIET).spawn().map_err(text)?);
        Ok(())
    }
    pub fn stop(&self) { if let Some(mut c) = lock(&self.child).take() { let _ = c.kill(); let _ = c.wait(); } }

    /// Starts it when it is wanted, and stops it for good when it turns out to have nothing for this PC.
    pub fn run(&self, rgb: &OpenRgb) {
        loop {
            if *lock(&self.wanted) != Some(false) && self.file().is_some() && !rgb.connected() && self.start().is_ok() {
                sleep(FIRST_LOOK);
                if lock(&self.child).is_some() && rgb.connected() && rgb.count() == 0 {
                    self.stop();
                    *lock(&self.wanted) = Some(false);
                    *lock(&self.error) = Some("It found no other lights on this PC, so it was stopped".into());
                    crate::app::save();
                }
            }
            if lock(&self.child).as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None))) { *lock(&self.child) = None; }
            sleep(5000);
        }
    }

    /// From the Setup page: "get" fetches it, "on" and "off" say whether it is used.
    pub fn want(&self, what: &str) -> Res<()> {
        *lock(&self.error) = None;
        match what {
            "get" => self.get()?,
            "on" => {}
            "off" => self.stop(),
            _ => return Err("Unknown wish".into()),
        }
        *lock(&self.wanted) = Some(what != "off");
        crate::app::save();
        Ok(())
    }

    pub fn get(&self) -> Res<()> {
        use sha2::{Digest, Sha256};
        use std::os::windows::process::CommandExt;
        let right = FILE_SHA256.trim();
        if right.is_empty() { return Err("This version cannot fetch OpenRGB. Get it from openrgb.org".into()); }
        if self.busy.swap(true, Ordering::Relaxed) { return Err("OpenRGB is already being fetched".into()); }
        let done = (|| {
            let data = crate::web::download(FILE, 60_000_000)?;
            let sum: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
            if sum != right { return Err("The file is not the OpenRGB that was checked, so it was refused".into()); }
            std::fs::create_dir_all(&self.folder).map_err(text)?;
            let zip = self.folder.join("openrgb.zip");
            std::fs::write(&zip, data).map_err(text)?;
            let tar = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())).join("System32\\tar.exe");
            let ok = Command::new(tar).args(["-xf", "openrgb.zip"]).current_dir(&self.folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(QUIET).status().map_err(text)?.success();
            let _ = std::fs::remove_file(&zip);
            if ok && self.file().is_some() { Ok(()) } else { Err("OpenRGB could not be unpacked".to_string()) }
        })();
        self.busy.store(false, Ordering::Relaxed);
        done
    }
}
