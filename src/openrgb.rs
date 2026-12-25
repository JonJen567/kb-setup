//! Lights of any brand, through OpenRGB (openrgb.org): a free program that can drive most RGB devices.
//! While its SDK server runs on this PC, every device it finds joins the lights here.
//! Message layout from OpenRGB's own Documentation/OpenRGBSDK.md. Protocol 3 is asked for, as both
//! older and newer servers speak it and it has every field needed here.
use crate::color::{round, Rgb};
use crate::devices::{is_ours, CHANGES};
use crate::engine::{resting, Device, Info, Keys};
use crate::util::{lock, sleep, text, ticks, Res};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
const RESIZE: u32 = 1000;
const LEDS: u32 = 1050;
const MODE: u32 = 1101;
const PER_LED: u32 = 1; // how a mode takes its colours
const MODE_COLORS: u32 = 2;
const SAVES_ITSELF: u32 = 1 << 9; // mode flag
const STEPS: f64 = 24.0; // different places across one device; more would only cost time
const STEADY: u64 = 2000;
const LARGEST: usize = 16 << 20; // no real message is longer
const GAP: u64 = 40; // between two messages to one device, so that its parts travel together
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
pub struct Description { kind: u32, pub name: String, serial: String, location: String, active: i32, pub modes: Vec<Mode>, leds: usize, pub places: Vec<f64>, pub zones: Vec<Zone>, pub keys: Vec<Option<String>> } // keys: which one each light is under

/// A part of a device, such as a fan or a strip. Where least and most differ, people set how many lights it has.
#[derive(Debug)]
pub struct Zone { pub name: String, pub count: usize, least: usize, most: usize }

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
    let (mut places, mut zones) = (Vec::new(), Vec::new());
    for _ in 0..p.short()? {
        let zone = p.text()?;
        p.take(4)?; // type
        let (least, most, count) = (p.long()? as usize, p.long()? as usize, p.long()? as usize);
        if count + places.len() > 65535 { return Err("OpenRGB sent a message that makes no sense".into()); }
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
        zones.push(Zone { name: zone, count, least, most });
    }
    let leds = p.short()?;
    places.resize(leds, 0.5);
    let mut keys = Vec::new();
    for _ in 0..leds { let Ok(called) = p.text().and_then(|name| p.long().map(|_| name)) else { break }; keys.push(key_called(&called)); } // the lights work without their names too
    Ok(Description { kind, name, serial, location, active, modes, leds, places, zones, keys })
}

/// The colours a device gets for a frame, for the tests.
#[cfg(test)]
pub fn painted(c: &Description, colors: &[Rgb], only: Option<Vec<String>>) -> (bool, Vec<Rgb>) {
    let mode = pick_mode(&c.modes).unwrap();
    let (info, map) = describe("x", "x", c, is_live(mode), &(0..c.leds).collect::<Vec<_>>(), 0, 1);
    let hub = || Hub { ready: true, number: 0, mode: mode.clone(), before: None, live: true, entered: false, shown: false, all: vec![Rgb::default(); c.leds], dirty: false, at: 0, active: HashSet::new() };
    let part = Part { id: "x".into(), hub: Arc::new(Mutex::new(hub())), map, written: None, waiting: None, keys: c.keys.clone(), only: only.map(Arc::new) };
    let mut hub = hub();
    part.paint(&mut hub, &vec![colors[0]; info.positions.len()]);
    (info.keys, hub.all)
}

/// The key that OpenRGB means with the name of a light, as a browser calls it. Only those that someone can choose on the page.
pub fn key_called(light: &str) -> Option<String> {
    let key = light.strip_prefix("Key: ")?;
    let key = key.strip_suffix(" (ISO)").or(key.strip_suffix(" (ANSI)")).unwrap_or(key);
    let number = |k: &str| k.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n));
    Some(match key {
        "Escape" | "Tab" | "Space" | "Enter" => key.into(),
        "Caps Lock" => "CapsLock".into(),
        "Left Shift" => "ShiftLeft".into(), "Right Shift" => "ShiftRight".into(),
        "Left Control" => "ControlLeft".into(), "Right Control" => "ControlRight".into(),
        "Left Alt" => "AltLeft".into(), "Right Alt" => "AltRight".into(),
        "Up Arrow" => "ArrowUp".into(), "Down Arrow" => "ArrowDown".into(), "Left Arrow" => "ArrowLeft".into(), "Right Arrow" => "ArrowRight".into(),
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_uppercase() => format!("Key{k}"),
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_digit() => format!("Digit{k}"),
        k if k.strip_prefix('F').is_some_and(number) => k.into(),
        _ => return None,
    })
}

/// The mode to show colours with, in the order OpenRGB itself prefers.
pub fn pick_mode(modes: &[Mode]) -> Option<&Mode> {
    ["Direct", "Custom", "Static"].iter().find_map(|name| modes.iter().find(|m| m.name == *name
        && (m.color_mode == PER_LED || (m.color_mode == MODE_COLORS && m.colors > 0))))
}

/// Letters and numbers with a dash between the words.
fn slug(words: &str, most: usize) -> String {
    let mut slug = String::new();
    for ch in words.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() { slug.push(ch); } else if !slug.ends_with('-') { slug.push('-'); }
    }
    let slug = slug.trim_matches('-');
    slug[..slug.len().min(most)].trim_end_matches('-').into()
}
fn free_id(base: String, taken: &HashSet<String>) -> String {
    let mut id = base.clone();
    for n in 2.. { if !taken.contains(&id) { break; } id = format!("{base}-{n}"); }
    id
}
/// The same device keeps its id, and so its own colour, as long as it keeps its name and serial number.
fn id_of(c: &Description, taken: &HashSet<String>) -> String { free_id(format!("rgb-{}", slug(&format!("{} {}", c.name, c.serial), 50)), taken) }

/// A piece of a device that is a light of its own: a fan, a strip, or all of it.
#[derive(Debug, PartialEq)]
pub struct Piece { pub name: String, pub leds: Vec<usize>, pub zone: Option<usize> } // none for what is the device itself

/// Fans and strips on one controller are separate things in a room, so each becomes a light. Only for controllers, coolers,
/// strips and cases, and only where every light can be set directly. Zones with a single light stay together.
pub fn pieces(c: &Description, mode: &Mode) -> Vec<Piece> {
    let whole = || vec![Piece { name: c.name.clone(), leds: (0..c.leds).collect(), zone: None }];
    if !matches!(c.kind, 0 | 3 | 4 | 15) || !is_live(mode) || mode.color_mode != PER_LED { return whole(); }
    let (mut parts, mut rest, mut at) = (Vec::<Piece>::new(), Vec::new(), 0);
    for (n, Zone { name, count, .. }) in c.zones.iter().enumerate() {
        let leds: Vec<usize> = (at..at + count).filter(|i| *i < c.leds).collect();
        at += count;
        if leds.len() < 2 { rest.extend(leds); continue; }
        let mut name = if name.trim().is_empty() { format!("Part {}", n + 1) } else { name.trim().to_string() };
        let same = c.zones[..n].iter().filter(|z| z.name.trim() == name && z.count > 1).count();
        if same > 0 { name = format!("{name} {}", same + 1); }
        parts.push(Piece { name: if name.contains(&c.name) { name } else { format!("{name} \u{b7} {}", c.name) }, leds, zone: Some(n) });
    }
    rest.extend(at..c.leds); // lights that are in no zone
    if !rest.is_empty() { parts.push(Piece { name: c.name.clone(), leds: rest, zone: None }); }
    if parts.len() < 2 { whole() } else { parts }
}

/// A connector where people plug in strips and fans themselves, so only they know how many lights are on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Connector { pub id: String, pub name: String, number: u32, zone: usize, pub count: usize, pub least: usize, pub most: usize }

/// Also on a controller that has no lights at all yet. The number is part of the id, so an order never reaches another device.
pub fn connectors(number: u32, c: &Description) -> Vec<Connector> {
    if !matches!(c.kind, 0 | 3 | 4 | 15) { return Vec::new(); }
    c.zones.iter().enumerate().filter(|(_, z)| z.most > z.least).map(|(zone, z)| {
        let own = z.name.trim();
        let (all, before) = (c.zones.iter().filter(|o| o.name.trim() == own).count(), c.zones[..zone].iter().filter(|o| o.name.trim() == own).count());
        let name = if own.is_empty() { format!("Part {}", zone + 1) } else if all > 1 { format!("{own} {}", before + 1) } else { own.into() };
        Connector { id: format!("{}-{number}-{zone}", slug(&format!("{} {}", c.name, c.serial), 50)), name: if name.contains(&c.name) { name } else { format!("{name} \u{b7} {}", c.name) },
            number, zone, count: z.count, least: z.least, most: z.most }
    }).collect()
}

// Modes other than Direct may be written to the device's memory each time, which wears it out.
// There, only a colour that has stood still for a moment is sent, so moving effects leave such a device as it is.
fn is_live(mode: &Mode) -> bool { mode.name == "Direct" && mode.flags & SAVES_ITSELF == 0 }

/// One OpenRGB device as it is now, shared by its parts.
struct Hub {
    ready: bool,
    number: u32,
    mode: Mode,
    before: Option<Mode>, // what it showed before this app, given back on release
    live: bool,
    entered: bool,
    shown: bool,
    all: Vec<Rgb>, // the colours of every light on it, as OpenRGB takes only all at once
    dirty: bool,
    at: u64,
    active: HashSet<String>, // the parts that are showing something
}
/// One light in the room.
struct Part {
    id: String,
    hub: Arc<Mutex<Hub>>,
    map: Vec<(usize, usize)>, // which light on the device, and its place in the colours
    written: Option<Vec<Rgb>>,
    waiting: Option<(Vec<Rgb>, u64)>,
    keys: Vec<Option<String>>, // which key each light on the device is under
    only: Option<Keys>, // the ones that stay lit
}
impl Part {
    fn paint(&self, hub: &mut Hub, colors: &[Rgb]) {
        for (led, place) in &self.map {
            let Some(c) = hub.all.get_mut(*led) else { continue };
            let color = colors.get(*place).copied().unwrap_or_default();
            let lit = self.only.as_ref().is_none_or(|o| self.keys.get(*led).and_then(Option::as_ref).is_some_and(|k| o.contains(k)));
            *c = if lit { color } else { resting(color) };
        }
    }
}

/// The same, in the form the engine drives.
pub struct RgbDevice { part: Arc<Mutex<Part>>, link: Arc<Link>, still: bool, hyperx: bool } // hyperx: a keyboard that KB.Setup could drive without OpenRGB

/// How a part joins the lights: `nth` of `of` parts.
fn describe(id: &str, name: &str, c: &Description, live: bool, leds: &[usize], nth: usize, of: usize) -> (Info, Vec<(usize, usize)>) {
    let kind = kind_of(c.kind);
    let (from, to) = place_of(kind);
    let steps: Vec<i64> = leds.iter().map(|i| round(c.places.get(*i).copied().unwrap_or(0.5).clamp(0.0, 1.0) * (STEPS - 1.0)) as i64).collect();
    let mut used = steps.clone();
    used.sort();
    used.dedup();
    let positions = if used.is_empty() { vec![(from + to) / 2.0] } else { used.iter().map(|s| from + (to - from) * *s as f64 / (STEPS - 1.0)).collect() };
    let mut info = Info::new(id, name, positions, 80, if live { 5000 } else { 500 });
    info.kind = kind.map(str::to_string);
    info.keys = kind == Some("keyboard") && live && leds.iter().any(|led| c.keys.get(*led).is_some_and(|k| k.as_deref() == Some("KeyW")));
    if of > 1 { info.depth_at = Some(0.3 + 0.4 * nth as f64 / (of - 1) as f64); } // behind each other on the map, not on one spot
    (info, leds.iter().zip(&steps).map(|(led, s)| (*led, used.iter().position(|u| u == s).unwrap_or(0))).collect())
}

impl Device for RgbDevice {
    fn holds(&mut self, still: bool) { self.still = still; }
    fn only(&mut self, keys: Option<&Keys>) { let mut part = lock(&self.part); part.only = keys.filter(|_| part.keys.iter().any(Option::is_some)).cloned(); }
    fn doubt(&self) -> &'static str { if self.hyperx { "If it stays dark, close OpenRGB: KB.Setup can light this keyboard by itself" } else { "" } }
    fn connect(&mut self) -> Res<()> {
        let mut part = lock(&self.part);
        part.written = None;
        let mut hub = lock(&part.hub);
        if !hub.ready { return Err(GONE.into()); }
        hub.active.insert(part.id.clone());
        Ok(())
    }

    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let hub = {
            let mut part = lock(&self.part);
            let shared = part.hub.clone();
            let mut hub = lock(&shared);
            if !hub.ready { return Err(GONE.into()); }
            if !hub.live {
                if !self.still { return Ok(()); } // each write wears its memory a little, and a sunrise would be hundreds
                if part.written.as_deref() == Some(colors) { return Ok(()); }
                match &part.waiting {
                    Some((same, since)) if same == colors => if ticks() - since < STEADY { return Ok(()); },
                    _ => { part.waiting = Some((colors.to_vec(), ticks())); return Ok(()); }
                }
                self.link.send(hub.number, MODE, &mode_data(&hub.mode, if hub.mode.color_mode == MODE_COLORS { colors } else { &[] }));
            }
            part.paint(&mut hub, colors);
            part.written = Some(colors.to_vec());
            (hub.dirty, hub.shown) = (true, true);
            drop(hub);
            shared
        };
        // The parts of one device send at the same moment. The first waits for the others and takes them along.
        let wait = { let hub = lock(&hub); if hub.active.len() > 1 { (hub.at + GAP).saturating_sub(ticks()) } else { 0 } };
        if wait > 0 { sleep(wait.min(GAP)); }
        let mut hub = lock(&hub);
        if !hub.ready || !hub.dirty { return Ok(()); }
        (hub.dirty, hub.at) = (false, ticks());
        if hub.live && !hub.entered {
            hub.entered = true;
            self.link.send(hub.number, MODE, &mode_data(&hub.mode, &[]));
        }
        if hub.mode.color_mode == PER_LED { self.link.send(hub.number, LEDS, &led_data(&hub.all)); }
        Ok(())
    }

    /// The last part to let go gives the device its own lighting back.
    fn release(&mut self) -> Res<()> {
        let part = lock(&self.part);
        let mut hub = lock(&part.hub);
        hub.active.remove(&part.id);
        if !hub.active.is_empty() || !hub.ready || !hub.shown { return Ok(()); }
        hub.shown = false;
        if let Some(before) = &hub.before { self.link.send(hub.number, MODE, &mode_data(before, &[])); }
        Ok(())
    }

    fn close(&mut self) { let part = lock(&self.part); lock(&part.hub).active.remove(&part.id); }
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
struct Known { id: String, base: String, info: Arc<Mutex<Info>>, part: Arc<Mutex<Part>> } // base: the id of the whole device

pub struct OpenRgb {
    add: Add, // hands a new device to the engine
    drop: Drop, // and takes one back
    port: u16,
    link: Arc<Link>,
    devices: Mutex<Vec<Known>>,
    connected: AtomicBool,
    skipped: Mutex<Vec<String>>, // names of devices without a usable mode
    stopped: AtomicBool,
    together: AtomicBool, // every device one light, also those with several fans or strips
    several: AtomicBool, // whether there is such a device
    names: Mutex<Value>, // those someone gave, by id
    connectors: Mutex<Vec<Connector>>,
    fresh: AtomicBool, // false while the numbers of the devices may have changed
    changed: AtomicU64, // when the list was read last, or the connection was lost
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
        let until = ticks() + ANSWER;
        while ticks() < until {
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
        OpenRgb { add, drop, port, link: Arc::default(), devices: Mutex::default(), connected: AtomicBool::new(false), skipped: Mutex::default(), stopped: AtomicBool::new(false),
            together: AtomicBool::new(false), several: AtomicBool::new(false), names: Mutex::new(json!({})), connectors: Mutex::default(), fresh: AtomicBool::new(false), changed: AtomicU64::new(ticks()) }
    }
    /// Takes back what `saved` gave.
    pub fn remember(&self, saved: &Value) {
        self.together.store(saved["together"] == true, Ordering::Relaxed);
        if saved["names"].is_object() { *lock(&self.names) = saved["names"].clone(); }
    }
    pub fn saved(&self, into: &mut Value) { into["together"] = self.together.load(Ordering::Relaxed).into(); into["names"] = lock(&self.names).clone(); }
    /// One light for each device, or one for each fan and strip on it.
    pub fn keep_together(&self, yes: bool) { if self.together.swap(yes, Ordering::Relaxed) != yes { CHANGES.fetch_add(1, Ordering::Relaxed); } }
    pub fn rename(&self, id: &str, name: &str) { if id.starts_with("rgb-") { lock(&self.names)[id] = name.into(); } }

    /// How many lights are on a connector. OpenRGB remembers it, but does not check it.
    pub fn resize(&self, id: &str, count: u64) -> Res<()> {
        if !self.connected() || !self.fresh.load(Ordering::Relaxed) { return Err("OpenRGB is not ready. Try again in a moment".into()); }
        let mut all = lock(&self.connectors);
        let one = all.iter_mut().find(|c| c.id == id).ok_or("This connector is not there any more")?;
        let count = usize::try_from(count).ok().filter(|n| (one.least..=one.most).contains(n)).ok_or_else(|| format!("Choose a number from {} to {}", one.least, one.most))?;
        self.link.send(one.number, RESIZE, &[(one.zone as u32).to_le_bytes(), (count as u32).to_le_bytes()].concat());
        one.count = count;
        CHANGES.fetch_add(1, Ordering::Relaxed); // the list is read again
        Ok(())
    }

    pub fn connected(&self) -> bool { self.connected.load(Ordering::Relaxed) }
    /// How long nothing has changed about it.
    pub fn calm(&self) -> u64 { ticks().saturating_sub(self.changed.load(Ordering::Relaxed)) }
    /// How many devices it gives us.
    pub fn count(&self) -> usize { lock(&self.devices).iter().filter(|d| lock(&lock(&d.part).hub).ready).count() }
    /// Whether it is worth keeping it running.
    pub fn useful(&self) -> bool { self.count() > 0 || !lock(&self.connectors).is_empty() }
    pub fn snapshot(&self) -> Value { json!({ "connected": self.connected.load(Ordering::Relaxed), "skipped": *lock(&self.skipped),
        "several": self.several.load(Ordering::Relaxed), "together": self.together.load(Ordering::Relaxed),
        "connectors": lock(&self.connectors).iter().map(|c| json!({ "id": c.id, "name": c.name, "count": c.count, "least": c.least, "most": c.most })).collect::<Vec<_>>() }) }
    fn unready(&self) { self.fresh.store(false, Ordering::Relaxed); for d in lock(&self.devices).iter() { lock(&lock(&d.part).hub).ready = false; } }

    fn take(&self, list: &[Description]) {
        let (mut taken, mut bases) = (HashSet::new(), HashSet::new()); // the lights there are now, and the devices they are on
        let (mut skipped, mut several, mut connected) = (Vec::new(), false, Vec::new());
        let mut devices = lock(&self.devices);
        crate::devices::note_openrgb(list.iter().map(|c| c.location.as_str()));
        self.changed.store(ticks(), Ordering::Relaxed);
        for (number, c) in list.iter().enumerate() {
            if is_ours(kind_of(c.kind), &c.name, &c.location) { continue; }
            if pick_mode(&c.modes).is_some() { connected.extend(connectors(number as u32, c)); }
            if c.leds == 0 { continue; }
            let Some(mode) = pick_mode(&c.modes) else { skipped.push(c.name.clone()); continue };
            let base = id_of(c, &bases);
            bases.insert(base.clone());
            let mut parts = pieces(c, mode);
            several |= parts.len() > 1;
            if self.together.load(Ordering::Relaxed) && parts.len() > 1 { parts = vec![Piece { name: c.name.clone(), leds: (0..c.leds).collect(), zone: None }]; }
            let of = parts.len();
            // What the device showed before this app came is known from the first time.
            let old = devices.iter().find(|d| d.base == base).map(|d| lock(&d.part).hub.clone());
            let (mut before, mut shown) = (usize::try_from(c.active).ok().and_then(|i| c.modes.get(i)).cloned(), false);
            if let Some(old) = old { let mut old = lock(&old); before = old.before.clone().or(before); shown = old.shown; old.ready = false; }
            let live = is_live(mode);
            let hub = Arc::new(Mutex::new(Hub { ready: true, number: number as u32, mode: mode.clone(), before, live, entered: false, shown, all: vec![Rgb::default(); c.leds], dirty: false, at: ticks(), active: HashSet::new() }));
            for (nth, piece) in parts.iter().enumerate() {
                // By the number of the zone, which stays the same when another strip is plugged in.
                let id = piece.zone.map_or(base.clone(), |n| format!("{base}-z{n}"));
                taken.insert(id.clone());
                let name = lock(&self.names)[&id].as_str().unwrap_or(&piece.name).to_string();
                let (mut info, map) = describe(&id, &name, c, live, &piece.leds, nth, of);
                if id != base { info.part_of = Some(base.clone()); }
                if let Some(known) = devices.iter().find(|d| d.id == id) {
                    let mut part = lock(&known.part);
                    if lock(&part.hub).active.contains(&id) { lock(&hub).active.insert(id.clone()); }
                    let fits = part.written.as_ref().is_some_and(|w| w.len() == info.positions.len());
                    (part.hub, part.map, part.waiting, part.keys) = (hub.clone(), map, None, c.keys.clone());
                    let colors = if live && fits { part.written.clone() } else { part.written = None; None };
                    if let Some(colors) = colors { part.paint(&mut lock(&hub), &colors); } // it goes on with what it showed
                    *lock(&known.info) = info;
                } else {
                    let (info, part) = (Arc::new(Mutex::new(info)), Arc::new(Mutex::new(Part { id: id.clone(), hub: hub.clone(), map, written: None, waiting: None, keys: c.keys.clone(), only: None })));
                    devices.push(Known { id, base: base.clone(), info: info.clone(), part: part.clone() });
                    (self.add)(info, Box::new(RgbDevice { part, link: self.link.clone(), still: false, hyperx: crate::hyperx::at(&c.location) }));
                }
            }
        }
        bases.extend(list.iter().map(|c| id_of(c, &HashSet::new())));
        devices.retain(|d| {
            let stays = taken.contains(&d.id) || !bases.contains(&d.base); // unplugged ones may come back
            if !stays { (self.drop)(&d.id); } // this app drives it itself after all, or it was divided in another way
            stays
        });
        *lock(&self.skipped) = skipped;
        *lock(&self.connectors) = connected;
        self.fresh.store(true, Ordering::Relaxed);
        self.several.store(several, Ordering::Relaxed);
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
            if self.connected.swap(false, Ordering::Relaxed) { self.changed.store(ticks(), Ordering::Relaxed); }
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

/// Its settings, with these devices switched on or off.
pub fn allowed(mut settings: Value, may: &[(String, bool)]) -> Value {
    if !settings.is_object() { settings = json!({}); }
    if !settings["Detectors"].is_object() { settings["Detectors"] = json!({}); }
    if !settings["Detectors"]["detectors"].is_object() { settings["Detectors"]["detectors"] = json!({}); }
    for (name, yes) in may { settings["Detectors"]["detectors"][name] = (*yes).into(); }
    settings
}

/// Runs OpenRGB's server out of sight, and only on a PC where it finds something this app cannot drive itself.
/// Without administrator rights it reaches USB devices, not memory or motherboards, and needs no driver for that.
pub struct Program { folder: PathBuf, wanted: Mutex<Option<bool>>, child: Mutex<Option<Child>>, busy: AtomicBool, error: Mutex<Option<String>>, told: Mutex<Vec<(String, bool)>> } // told: which keyboards it may have

impl Program {
    pub fn new(root: &Path, saved: &Value) -> Program {
        Program { folder: root.join("openrgb"), wanted: Mutex::new(saved["use"].as_bool()), child: Mutex::default(), busy: AtomicBool::new(false), error: Mutex::default(), told: Mutex::default() }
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

    /// Whether it is started on this PC, now or in a moment.
    pub fn coming(&self) -> bool { *lock(&self.wanted) != Some(false) && self.file().is_some() }

    /// A folder for its settings, apart from those of an OpenRGB that someone uses themselves. It begins with what that one knows, such as
    /// how many lights are on a connector. `may`: keyboards by its names for them, and whether it may have them.
    pub fn settings(&self, may: &[(String, bool)]) -> Res<PathBuf> {
        let folder = self.folder.join("settings");
        let file = folder.join("OpenRGB.json");
        if !file.exists() {
            std::fs::create_dir_all(&folder).map_err(text)?;
            let before = PathBuf::from(std::env::var("APPDATA").map_err(text)?).join("OpenRGB");
            for name in ["Configuration.json", "sizes.ors", "OpenRGB.json"] { let _ = std::fs::copy(before.join(name), folder.join(name)); }
        }
        let old = std::fs::read(&file).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or(Value::Null);
        crate::app::write_whole(&file, &serde_json::to_string_pretty(&allowed(old, may)).map_err(text)?).map_err(text)?;
        Ok(folder)
    }

    fn start(&self) -> Res<()> {
        use std::os::windows::process::CommandExt;
        let file = self.file().ok_or("OpenRGB is not here")?;
        let mut child = lock(&self.child);
        if child.is_some() { return Ok(()); }
        let may = crate::hyperx::in_openrgb();
        let mut program = Command::new(&file);
        if let Ok(folder) = self.settings(&may) { program.arg("--config").arg(folder); } // without it, it has all keyboards, and keeps them
        *lock(&self.told) = may;
        *child = Some(program.args(["--server", "--noautoconnect"]).current_dir(file.parent().unwrap_or(&self.folder))
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(QUIET).spawn().map_err(text)?);
        Ok(())
    }
    pub fn stop(&self) { if let Some(mut c) = lock(&self.child).take() { let _ = c.kill(); let _ = c.wait(); } }

    /// Starts it when it is wanted, and stops it for good when it turns out to have nothing for this PC.
    pub fn run(&self, rgb: &OpenRgb) {
        loop {
            if *lock(&self.wanted) != Some(false) && self.file().is_some() && !rgb.connected() && self.start().is_ok() {
                sleep(FIRST_LOOK);
                if lock(&self.child).is_some() && rgb.connected() && !rgb.useful() {
                    self.stop();
                    *lock(&self.wanted) = Some(false);
                    *lock(&self.error) = Some("It found no other lights on this PC, so it was stopped".into());
                    crate::app::save();
                }
            }
            if lock(&self.child).as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None))) { *lock(&self.child) = None; }
            if lock(&self.child).is_some() && *lock(&self.told) != crate::hyperx::in_openrgb() { self.stop(); } // it may have one more now, so it starts again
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
