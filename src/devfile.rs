//! Device files: what a keyboard, mouse or other light that KB.Setup has no driver for understands, written down,
//! so that it can be driven without a new version. They are made by the learn helper (learn.rs) or by hand, kept in
//! the devices folder, and shared through a list on GitHub that the maker of KB.Setup signs, as updates are.
use crate::color::Rgb;
use crate::devices::{self, key_place, Wire};
use crate::engine::{resting, Device, Info, Keys};
use crate::util::{lock, text, ticks, usb_text, Res};
use hidapi::{DeviceInfo, HidDevice};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// One byte of a message: fixed, or filled in when it is sent.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Byte(u8),
    Red(usize), Green(usize), Blue(usize), // of that light, scaled to the file's `max`
    Dpi { unit: i64, high: bool },         // the low or high byte of DPI / unit
    Sum(usize), Neg(usize), Xor(usize),     // of the bytes from there up to this one: their sum, 256 minus it, or all xor-ed
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind { Feature, Output }
#[derive(Clone, Debug, PartialEq)]
pub struct Message { pub kind: Kind, pub parts: Vec<Part> }

#[derive(Clone, Debug, PartialEq)]
pub struct DpiSpec { pub messages: Vec<Message>, pub min: i64, pub max: i64, pub step: i64 }

/// The same colours go out again after so long, unless the device needs them more often, and at most so often.
pub const AGAIN: u64 = 3000;
pub const SOONEST: u64 = 50;

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub name: String, pub kind: String, pub vid: u16, pub pid: u16,
    pub usage_page: Option<u16>, pub usage: Option<u16>, pub interface: Option<i32>,
    pub colour: Vec<Message>, pub max: u8,
    pub again: u64, // ms until the same colours are sent again
    pub keys: Vec<Option<String>>, // what each light is: a key's name as a browser gives it, such as "KeyG", "light" or nothing
    pub dpi: Option<DpiSpec>,
    pub stored: bool,  // it keeps each colour in its own memory, which wears: then it only gets settled colours, never moving effects
    pub checked: bool, // from the signed list, so someone has looked at it
    pub own: bool,     // the learn helper made it on this PC
    pub kept_as: String, // the name of its file, which its owner may have chosen
}
impl File {
    /// How long the same colours last. For a HyperX keyboard never longer than what is known to work: a recording can miss how often they came.
    pub fn resend(&self) -> u64 { crate::hyperx::known(self.vid, self.pid).map_or(self.again, |m| self.again.min(m.again)) }
}

fn hex(word: &str) -> Res<u8> { u8::from_str_radix(word, 16).map_err(|_| format!("\"{word}\" is no byte")) }
fn number(v: &Value) -> Option<u16> { v.as_u64().map(|n| n as u16).or_else(|| v.as_str().and_then(|s| u16::from_str_radix(s.trim_start_matches("0x"), 16).ok())) }

const LONGEST: usize = 4096; // bytes in a message, and lights it can have
pub const MESSAGES: usize = 200; // for one frame, or for the DPI
const LARGEST: u64 = 1_000_000; // bytes in a file

/// "feature: 07 0a {rgb:0-3} 00*20 {sum:1}" into its parts.
pub fn parse_message(line: &str) -> Res<Message> {
    let (kind, rest) = line.split_once(':').ok_or("A message starts with feature: or output:")?;
    let kind = match kind.trim() { "feature" => Kind::Feature, "output" => Kind::Output, k => return Err(format!("Unknown kind of message {k}")) };
    let mut parts = Vec::new();
    for word in rest.split_whitespace() {
        if let Some(inner) = word.strip_prefix('{').and_then(|w| w.strip_suffix('}')) {
            let (what, arg) = inner.split_once(':').unwrap_or((inner, ""));
            let range = || -> Res<(usize, usize)> {
                let (a, b) = arg.split_once('-').unwrap_or((arg, arg));
                let (a, b) = (a.parse::<usize>().map_err(text)?, b.parse::<usize>().map_err(text)?);
                if b < a || b - a > 2000 || b >= LONGEST { return Err("A range of lights is the wrong way round or too long".into()); }
                Ok((a, b))
            };
            match what {
                "sum" | "neg" | "xor" => {
                    let from = arg.parse().map_err(|_| "A checksum needs the byte it starts at")?;
                    parts.push(match what { "sum" => Part::Sum(from), "neg" => Part::Neg(from), _ => Part::Xor(from) });
                }
                "dpi" => {
                    let (unit, high) = arg.split_once(':').map_or((arg, false), |(u, h)| (u, h == "hi"));
                    let unit = if unit.is_empty() { 1 } else { unit.parse().map_err(text)? };
                    if unit < 1 { return Err("The DPI unit must be at least 1".into()); }
                    parts.push(Part::Dpi { unit, high });
                }
                order if !order.is_empty() && order.chars().all(|c| "rgb".contains(c)) && order.len() == order.chars().collect::<std::collections::HashSet<_>>().len() => {
                    let (a, b) = range()?;
                    for slot in a..=b {
                        for c in order.chars() { parts.push(match c { 'r' => Part::Red(slot), 'g' => Part::Green(slot), _ => Part::Blue(slot) }); }
                    }
                }
                _ => return Err(format!("Unknown part {word}")),
            }
        } else if let Some((byte, times)) = word.split_once('*') {
            let times: usize = times.parse().map_err(text)?;
            if times > LONGEST { return Err("A message is too long".into()); }
            parts.extend(std::iter::repeat(Part::Byte(hex(byte)?)).take(times));
        } else {
            parts.push(Part::Byte(hex(word)?));
        }
        if parts.len() > LONGEST { return Err("A message is too long".into()); }
    }
    if parts.is_empty() { return Err("A message is empty".into()); }
    Ok(Message { kind, parts })
}

/// The other way round, as short as it goes: runs of one byte, and lights one after the other.
pub fn write_message(m: &Message) -> String {
    let mut words = Vec::new();
    let p = &m.parts;
    let mut i = 0;
    let slot_of = |part: &Part| match part { Part::Red(s) | Part::Green(s) | Part::Blue(s) => Some(*s), _ => None };
    let letter = |part: &Part| match part { Part::Red(_) => 'r', Part::Green(_) => 'g', _ => 'b' };
    while i < p.len() {
        match &p[i] {
            Part::Byte(b) => {
                let run = p[i..].iter().take_while(|q| **q == Part::Byte(*b)).count();
                if run >= 4 { words.push(format!("{b:02x}*{run}")); i += run; } else { words.push(format!("{b:02x}")); i += 1; }
            }
            Part::Dpi { unit, high } => { words.push(format!("{{dpi:{unit}{}}}", if *high { ":hi" } else { "" })); i += 1; }
            Part::Sum(f) => { words.push(format!("{{sum:{f}}}")); i += 1; }
            Part::Neg(f) => { words.push(format!("{{neg:{f}}}")); i += 1; }
            Part::Xor(f) => { words.push(format!("{{xor:{f}}}")); i += 1; }
            first => {
                // The longest order of colours that the next parts follow for one light, then for each next light.
                let start = slot_of(first).unwrap();
                let mut order = String::new();
                for q in &p[i..] { if slot_of(q) == Some(start) && !order.contains(letter(q)) { order.push(letter(q)); } else { break; } }
                let size = order.len();
                let mut lights = 1;
                'more: loop {
                    let at = i + lights * size;
                    if at + size > p.len() { break; }
                    for (k, c) in order.chars().enumerate() {
                        let q = &p[at + k];
                        if slot_of(q) != Some(start + lights) || letter(q) != c { break 'more; }
                    }
                    lights += 1;
                }
                let end = start + lights - 1;
                words.push(if end == start { format!("{{{order}:{start}}}") } else { format!("{{{order}:{start}-{end}}}") });
                i += lights * size;
            }
        }
    }
    format!("{}: {}", if m.kind == Kind::Feature { "feature" } else { "output" }, words.join(" "))
}

pub fn id_of(vid: u16, pid: u16) -> String { format!("dev-{vid:04x}{pid:04x}") }
impl File {
    pub fn id(&self) -> String { id_of(self.vid, self.pid) }
    pub fn file_name(&self) -> String { format!("{:04x}-{:04x}.json", self.vid, self.pid) }
    /// How many lights the colour messages have.
    pub fn lights(&self) -> usize {
        self.colour.iter().flat_map(|m| &m.parts).filter_map(|p| match p { Part::Red(s) | Part::Green(s) | Part::Blue(s) => Some(s + 1), _ => None }).max().unwrap_or(0)
    }

    pub fn from_json(v: &Value) -> Res<File> {
        if v["format"].as_i64() != Some(1) { return Err("This device file is of a newer kind. Update KB.Setup".into()); }
        let messages = |v: &Value| -> Res<Vec<Message>> {
            if v.as_array().is_some_and(|all| all.len() > MESSAGES) { return Err("The device file has too many messages".into()); }
            v.as_array().into_iter().flatten().map(|m| parse_message(m.as_str().unwrap_or(""))).collect()
        };
        let dpi = if v["dpi"].is_object() {
            let d = &v["dpi"];
            let (min, max, step) = (d["min"].as_i64().unwrap_or(0), d["max"].as_i64().unwrap_or(0), d["step"].as_i64().unwrap_or(50).max(1));
            if min < 50 || max < min || max > 100_000 { return Err("The DPI range of the device file is not right".into()); }
            Some(DpiSpec { messages: messages(&d["messages"])?, min, max, step })
        } else { None };
        let file = File {
            name: v["name"].as_str().unwrap_or("").trim().chars().take(60).collect(),
            kind: v["kind"].as_str().filter(|k| ["keyboard", "mouse", "mousepad", "headset", "strip", "pc"].contains(k)).unwrap_or("light").into(),
            vid: number(&v["vid"]).ok_or("The device file has no vid")?, pid: number(&v["pid"]).ok_or("The device file has no pid")?,
            usage_page: number(&v["usage_page"]), usage: number(&v["usage"]), interface: v["interface"].as_i64().map(|i| i as i32),
            colour: messages(&v["colour"])?,
            max: v["max"].as_u64().unwrap_or(255).clamp(1, 255) as u8,
            again: v["again"].as_u64().unwrap_or(AGAIN).clamp(SOONEST, AGAIN),
            keys: v["keys"].as_array().into_iter().flatten().map(|k| k.as_str().map(str::to_string)).collect(),
            dpi, stored: v["stored"] == true, checked: false, own: false, kept_as: String::new(),
        };
        if file.name.is_empty() { return Err("The device file has no name".into()); }
        if file.colour.is_empty() && file.dpi.is_none() { return Err("The device file has no messages".into()); }
        Ok(file)
    }

    pub fn to_json(&self) -> Value {
        let lines = |ms: &[Message]| ms.iter().map(write_message).collect::<Vec<_>>();
        let mut v = json!({ "format": 1, "name": self.name, "kind": self.kind, "vid": format!("{:04x}", self.vid), "pid": format!("{:04x}", self.pid) });
        if let Some(u) = self.usage_page { v["usage_page"] = format!("{u:04x}").into(); }
        if let Some(u) = self.usage { v["usage"] = format!("{u:04x}").into(); }
        if let Some(i) = self.interface { v["interface"] = i.into(); }
        if !self.colour.is_empty() {
            v["colour"] = json!(lines(&self.colour));
            if self.max != 255 { v["max"] = self.max.into(); }
            if self.again != AGAIN { v["again"] = self.again.into(); }
            v["stored"] = self.stored.into();
        }
        if self.keys.iter().any(Option::is_some) { v["keys"] = json!(self.keys); }
        if let Some(d) = &self.dpi { v["dpi"] = json!({ "messages": lines(&d.messages), "min": d.min, "max": d.max, "step": d.step }); }
        v
    }

    /// Where each light stands, from left to right: keys where they are on a keyboard, the rest spread out.
    pub fn places(&self) -> Vec<f64> {
        let n = self.lights();
        if n <= 1 { return vec![0.5; n]; }
        if self.keys.iter().all(Option::is_none) { return (0..n).map(|i| 0.1 + 0.5 * i as f64 / (n - 1) as f64).collect(); }
        (0..n).map(|i| self.keys.get(i).cloned().flatten().and_then(|k| key_place(&k)).unwrap_or(0.35)).collect()
    }

    pub fn fits(&self, d: &DeviceInfo) -> bool {
        d.vendor_id() == self.vid && d.product_id() == self.pid && self.usage_page.is_none_or(|u| d.usage_page() == u)
            && self.usage.is_none_or(|u| d.usage() == u) && self.interface.is_none_or(|i| d.interface_number() == i)
    }
}

/// The bytes of one message, with these colours (one for each light) and this DPI.
pub fn build(m: &Message, colours: &[[u8; 3]], dpi: i64, max: u8) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(m.parts.len());
    let scale = |c: u8| ((c as u32 * max as u32 + 127) / 255) as u8;
    let colour = |s: usize, k: usize| colours.get(s).or(colours.first()).map_or(0, |c| scale(c[k]));
    for p in &m.parts {
        let b = match p {
            Part::Byte(b) => *b,
            Part::Red(s) => colour(*s, 0), Part::Green(s) => colour(*s, 1), Part::Blue(s) => colour(*s, 2),
            Part::Dpi { unit, high } => { let v = (dpi / unit).clamp(0, 0xffff); if *high { (v >> 8) as u8 } else { v as u8 } }
            Part::Sum(f) => out[(*f).min(out.len())..].iter().fold(0u8, |s, b| s.wrapping_add(*b)),
            Part::Neg(f) => 0u8.wrapping_sub(out[(*f).min(out.len())..].iter().fold(0u8, |s, b| s.wrapping_add(*b))),
            Part::Xor(f) => out[(*f).min(out.len())..].iter().fold(0u8, |s, b| s ^ b),
        };
        out.push(b);
    }
    out
}

pub fn send_to(hid: &dyn Wire, m: &Message, bytes: &[u8]) -> Res<()> { match m.kind { Kind::Feature => hid.feature(bytes), Kind::Output => hid.write(bytes) } }

// ---- The files on this PC ----

static FILES: Mutex<Option<Arc<Vec<File>>>> = Mutex::new(None);
static WANTED_DPI: Mutex<Vec<(String, i64)>> = Mutex::new(Vec::new());
static BORROWED_DPI: Mutex<Option<(String, i64)>> = Mutex::new(None); // instead of that, during a game
fn folder() -> PathBuf { crate::app::app().root.join("devices") }

fn sum(bytes: &[u8]) -> String { Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect() }
/// The SHA-256 of each file that came from the signed list, and after the word "own" of each that the helper made here. It is not
/// said in the file itself: whoever made that could write it there.
const CHECKED: &str = "checked.txt";
const OWN: &str = "own ";

/// Reads the folder again. A file that cannot be read is left out and named.
pub fn load(folder: &Path) -> (Vec<File>, Vec<String>) {
    let (mut files, mut bad) = (Vec::new(), Vec::new());
    let checked = std::fs::read_to_string(folder.join(CHECKED)).unwrap_or_default();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") { continue; }
        let read = entry.metadata().map_err(text).and_then(|m| if m.len() > LARGEST { Err("The device file is too large".into()) } else { std::fs::read(&path).map_err(text) }).and_then(|b| {
            let mut f = File::from_json(&serde_json::from_slice(&b).map_err(text)?)?;
            let sum = sum(&b);
            f.checked = checked.lines().any(|l| l == sum);
            f.own = checked.lines().any(|l| l.strip_prefix(OWN) == Some(&sum));
            Ok(f)
        });
        match read { Ok(mut f) => { f.kept_as = entry.file_name().to_string_lossy().into(); files.push(f) } Err(e) => bad.push(format!("{}: {e}", entry.file_name().to_string_lossy())) }
    }
    files.sort_by_key(|f| (f.vid, f.pid));
    (files, bad)
}
pub fn reload() {
    let (files, bad) = load(&folder());
    for b in &bad { eprintln!("Device file not used: {b}"); }
    (*lock(&FILES), *lock(&BAD)) = (Some(Arc::new(files)), bad);
}
static BAD: Mutex<Vec<String>> = Mutex::new(Vec::new()); // the files that could not be read, and why
pub fn files() -> Arc<Vec<File>> { lock(&FILES).clone().unwrap_or_default() }
pub fn file_of(id: &str) -> Res<File> { files().iter().find(|f| f.id() == id).cloned().ok_or_else(|| "No such device file".into()) }

/// Writes the file, and notes whether what is in it came from the signed list or was learned here.
pub fn write(folder: &Path, file: &File, checked: bool) -> Res<()> {
    let words = serde_json::to_string_pretty(&file.to_json()).map_err(text)?;
    std::fs::create_dir_all(folder).map_err(text)?;
    crate::app::write_whole(&folder.join(if file.kept_as.is_empty() { file.file_name() } else { file.kept_as.clone() }), &words).map_err(text)?;
    let sum = sum(words.as_bytes());
    let mut all: Vec<String> = std::fs::read_to_string(folder.join(CHECKED)).unwrap_or_default().lines().filter(|l| l.strip_prefix(OWN).unwrap_or(l) != sum).map(str::to_string).collect();
    if checked { all.push(sum); } else if file.own { all.push(format!("{OWN}{sum}")); }
    if !all.is_empty() || folder.join(CHECKED).exists() { std::fs::write(folder.join(CHECKED), all.join("\n")).map_err(text)?; }
    Ok(())
}
pub fn save_file(file: &File, checked: bool) -> Res<()> {
    write(&folder(), file, checked)?;
    crate::app::app().engine.remove(&file.id()); // the lights take it up again as it is now
    reload();
    Ok(())
}
/// Takes a file away. It goes to a folder beside, so that Undo can bring it back: a file someone
/// learned with the helper cannot be downloaded again.
pub fn remove_file(id: &str) -> Res<()> {
    let file = file_of(id)?;
    let away = folder().join("removed");
    std::fs::create_dir_all(&away).map_err(text)?;
    std::fs::rename(folder().join(&file.kept_as), away.join(file.file_name())).map_err(text)?;
    crate::app::app().engine.remove(id);
    reload();
    Ok(())
}

/// Brings back a file taken away with `remove_file`.
pub fn restore_file(id: &str) -> Res<()> {
    let away = folder().join("removed");
    let (gone, _) = load(&away);
    let file = gone.into_iter().find(|f| f.id() == id).ok_or("That file is no longer there to bring back")?;
    std::fs::rename(away.join(&file.kept_as), folder().join(file.file_name())).map_err(text)?;
    reload();
    Ok(())
}

pub fn remember(saved: &Value) {
    *lock(&WANTED_DPI) = saved.as_object().into_iter().flatten().filter_map(|(id, v)| Some((id.clone(), v["dpi"].as_i64()?))).collect();
}
pub fn saved() -> Value { Value::Object(lock(&WANTED_DPI).iter().map(|(id, dpi)| (id.clone(), json!({ "dpi": dpi }))).collect()) }

/// The connected devices that have a file, and that no driver of KB.Setup's own takes.
pub fn present() -> Vec<File> {
    let here = devices::list();
    files().iter().filter(|f| here.iter().any(|d| f.fits(d)) && !devices::own_driver(&usb_text(f.vid, f.pid))).cloned().collect()
}

/// The first part of the device that takes these messages. A device has several, and only one answers to them.
pub fn open_for(file: &File, test: &Message, bytes: &[u8]) -> Res<HidDevice> {
    let mut why = String::from("Not connected");
    for d in devices::list().iter().filter(|d| file.fits(d)) {
        let Ok(hid) = devices::open_info(d) else { continue };
        match send_to(&hid, test, bytes) {
            Ok(()) => {
                // A HyperX keyboard is only tried here. Who has it is said by its file, and without one OpenRGB may have it again.
                if crate::hyperx::known(file.vid, file.pid).is_none() { devices::take_info(d); }
                return Ok(hid);
            }
            Err(e) => why = e,
        }
    }
    Err(why)
}

// ---- Driving it ----

/// `heard`: whether it can be listened to, which not every part of a device allows. `lost`: when that last ended.
pub struct FileDevice { file: File, hid: Option<Box<dyn Wire>>, heard: bool, lost: u64, sent: Option<Vec<[u8; 3]>>, settling: Option<(Vec<[u8; 3]>, u64)>, still: bool, only: Option<Keys> }
impl FileDevice {
    pub fn new(file: File) -> FileDevice { FileDevice { file, hid: None, heard: false, lost: 0, sent: None, settling: None, still: false, only: None } }
    pub fn info(file: &File) -> Info {
        let mut i = Info::new(&file.id(), &file.name, file.places(), if file.stored { 1000 } else { 50 }, if file.stored { 2000 } else { file.resend() });
        i.kind = Some(file.kind.clone());
        i.keys = !file.stored && file.keys.iter().flatten().any(|k| k == "KeyW");
        i
    }
    fn write(&mut self, colours: &[[u8; 3]]) -> Res<()> {
        let hid = self.hid.as_deref().ok_or("Not connected")?;
        self.sent = None; // half a frame is none
        for m in &self.file.colour { send_to(hid, m, &build(m, colours, 0, self.file.max))?; }
        self.sent = Some(colours.to_vec());
        Ok(())
    }

    /// With a device that has just been opened. What it keeps in its memory is still there, so `sent` stays and nothing is written again.
    fn begin(&mut self, hid: Box<dyn Wire>) -> Res<()> {
        // The DPI may lie in memory that wears too. A device that only listens badly must not get it again and again.
        self.heard = ticks() > self.lost + 600_000 && hid.read(&mut [0; 256], 1).is_ok();
        if let (Some(spec), Some(dpi)) = (&self.file.dpi, wanted_dpi(&self.file.id())) {
            for m in &spec.messages { send_to(&*hid, m, &build(m, &[], dpi, 255))?; }
        }
        self.hid = Some(hid);
        Ok(())
    }

    /// Whether the device that was opened is still the one that is there: plugged out and in again it is not, though it is in the list.
    fn still_there(&mut self, gone: bool) -> Res<()> {
        let hid = self.hid.as_deref().filter(|_| !gone).ok_or("Not connected")?;
        if self.heard && hid.read(&mut [0; 256], 1).is_err() { self.lost = ticks(); return Err("Not connected".into()); }
        Ok(())
    }
}
/// Whether two frames look the same to the eye. A device that wears is not written for less.
pub fn alike(a: &[[u8; 3]], b: &[[u8; 3]]) -> bool { a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (0..3).all(|k| x[k].abs_diff(y[k]) <= 6)) }

/// For a device that keeps colours in memory that wears: which frame to write now, if any. Only one that has
/// stayed the same for five seconds, so that moving effects never reach it, and only when it looks different.
pub fn settled(sent: &Option<Vec<[u8; 3]>>, settling: &mut Option<(Vec<[u8; 3]>, u64)>, frame: &[[u8; 3]], at: u64) -> bool {
    if sent.as_ref().is_some_and(|s| alike(s, frame)) { *settling = None; return false; }
    match settling {
        Some((f, since)) if alike(f, frame) => at >= *since + 5000,
        _ => { *settling = Some((frame.to_vec(), at)); false }
    }
}

impl Device for FileDevice {
    fn holds(&mut self, still: bool) { self.still = still; }
    fn connect(&mut self) -> Res<()> {
        let first = self.file.colour.first().or(self.file.dpi.as_ref().and_then(|d| d.messages.first())).ok_or("No messages")?.clone();
        // The first message, with no light on, finds the part of the device that listens. A device that wears gets nothing yet.
        let dark = vec![[0u8; 3]; self.file.lights().max(1)];
        let hid = if self.file.stored || self.file.colour.is_empty() {
            devices::list().iter().filter(|d| self.file.fits(d)).find_map(|d| devices::open_info(d).ok().inspect(|_| devices::take_info(d))).ok_or("Not connected")?
        } else { open_for(&self.file, &first, &build(&first, &dark, 0, self.file.max))? };
        self.begin(Box::new(hid))
    }
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        if self.file.colour.is_empty() { return Ok(()); }
        let lit = |n: usize| self.only.as_ref().is_none_or(|o| self.file.keys.get(n).and_then(Option::as_ref).is_some_and(|k| o.contains(k)));
        let frame: Vec<[u8; 3]> = colors.iter().enumerate().map(|(n, c)| if lit(n) { *c } else { resting(*c) }.map(|v| v as u8)).collect();
        if self.file.stored && !self.still { return Ok(()); }
        if self.file.stored && !settled(&self.sent, &mut self.settling, &frame, ticks()) { return Ok(()); }
        self.write(&frame)
    }
    fn only(&mut self, keys: Option<&Keys>) { self.only = keys.filter(|_| Self::info(&self.file).keys).cloned(); }
    /// Most devices get their colours again and again, which tells when one has gone. One with only a DPI, or that keeps its colours, does not.
    fn check(&mut self) -> Res<()> {
        if !self.file.stored && !self.file.colour.is_empty() { return Ok(()); }
        self.still_there(devices::gone(|d| self.file.fits(d)))
    }
    fn close(&mut self) { self.hid = None; }
}

// ---- DPI, for a mouse with a file ----

fn wanted_dpi(id: &str) -> Option<i64> {
    if let Some((_, dpi)) = lock(&BORROWED_DPI).as_ref().filter(|(i, _)| i == id) { return Some(*dpi); }
    lock(&WANTED_DPI).iter().find(|(i, _)| i == id).map(|(_, d)| *d)
}
/// The connected mouse with DPI in its file, if any.
pub fn dpi_mouse() -> Option<File> { present().into_iter().find(|f| f.dpi.is_some()) }
pub fn dpi() -> Res<Value> {
    let f = dpi_mouse().ok_or("The mouse is not connected")?;
    let d = f.dpi.as_ref().unwrap();
    Ok(json!({ "dpi": wanted_dpi(&f.id()), "min": d.min, "max": d.max, "step": d.step, "unread": true }))
}
/// Sends the DPI and answers which mouse got which one.
fn send_dpi(dpi: &Value) -> Res<(String, i64)> {
    let f = dpi_mouse().ok_or("The mouse is not connected")?;
    let d = f.dpi.as_ref().unwrap();
    let dpi = devices::allowed_dpi(dpi, (d.min, d.max, d.step))?;
    let first = d.messages.first().ok_or("The device file has no DPI messages")?;
    let hid = open_for(&f, first, &build(first, &[], dpi, 255))?;
    for m in &d.messages[1..] { send_to(&hid, m, &build(m, &[], dpi, 255))?; }
    Ok((f.id(), dpi))
}
pub fn borrow_dpi(dpi: i64) -> Res<()> {
    let now = send_dpi(&dpi.into())?;
    *lock(&BORROWED_DPI) = Some(now);
    Ok(())
}
/// A mouse that is away gets the DPI that was chosen for it when it is back.
pub fn return_dpi(before: Option<i64>) -> Res<()> {
    if lock(&BORROWED_DPI).take().is_some() && dpi_mouse().is_some() { if let Some(dpi) = before { send_dpi(&dpi.into())?; } }
    Ok(())
}
pub fn set_dpi(dpi: &Value) -> Res<Value> {
    let (id, dpi) = send_dpi(dpi)?;
    *lock(&BORROWED_DPI) = None;
    let mut wanted = lock(&WANTED_DPI);
    wanted.retain(|(i, _)| *i != id);
    wanted.push((id, dpi));
    drop(wanted);
    self::dpi()
}

// ---- What has no driver yet ----

/// Keyboards and mice that have a part of their maker's own (usually for lights and settings), that neither KB.Setup
/// nor OpenRGB drives and that have no file. HyperX keyboards are always among them, as `known`: they take every colour without a word,
/// so nobody but the one who looks at it can tell that one stays dark.
pub fn unknown() -> Vec<Value> {
    let here = devices::list();
    let mut seen: Vec<(u16, u16)> = Vec::new();
    let mut found = Vec::new();
    let files = files();
    for d in here.iter() {
        let key = (d.vendor_id(), d.product_id());
        if seen.contains(&key) { continue; }
        let parts: Vec<_> = here.iter().filter(|e| (e.vendor_id(), e.product_id()) == key).collect();
        let kind = if parts.iter().any(|e| e.usage_page() == 1 && e.usage() == 6) { "keyboard" } else if parts.iter().any(|e| e.usage_page() == 1 && e.usage() == 2) { "mouse" } else { continue };
        let known = crate::hyperx::known(key.0, key.1);
        if known.is_none() && !parts.iter().any(|e| e.usage_page() >= 0xff00) { continue; }
        seen.push(key);
        let usb = usb_text(key.0, key.1);
        if files.iter().any(|f| (f.vid, f.pid) == key) || known.is_none() && (devices::is_ours(None, "", &usb) || devices::seen_by_openrgb(&usb)) { continue; }
        if let Some(model) = known {
            found.push(json!({ "vid": format!("{:04x}", key.0), "pid": format!("{:04x}", key.1), "name": model.name, "maker": "HyperX", "kind": "keyboard", "known": true }));
            continue;
        }
        let name = parts.iter().find_map(|e| e.product_string().map(str::trim).filter(|s| !s.is_empty())).unwrap_or(if kind == "mouse" { "Mouse" } else { "Keyboard" });
        let maker = parts.iter().find_map(|e| e.manufacturer_string().map(str::trim).filter(|s| !s.is_empty())).unwrap_or("");
        found.push(json!({ "vid": format!("{:04x}", key.0), "pid": format!("{:04x}", key.1), "name": name, "maker": maker, "kind": kind }));
    }
    found
}

/// The keyboards and mice on USB, for the text to whoever helps: their ids, versions and parts, and who runs them.
pub fn on_usb() -> Vec<Value> {
    let here = devices::list();
    let files = files();
    let mut keys: Vec<(u16, u16)> = here.iter().filter(|d| d.usage_page() == 1 && [2, 6].contains(&d.usage())).map(|d| (d.vendor_id(), d.product_id())).collect();
    keys.sort_unstable();
    keys.dedup();
    keys.into_iter().map(|(vid, pid)| {
        let parts: Vec<&DeviceInfo> = here.iter().filter(|d| (d.vendor_id(), d.product_id()) == (vid, pid)).collect();
        let numbers = |own: bool| {
            let mut all: Vec<i32> = parts.iter().filter(|d| !own || d.usage_page() >= 0xff00).map(|d| d.interface_number()).collect();
            all.sort_unstable();
            all.dedup();
            all.iter().map(i32::to_string).collect::<Vec<_>>().join(" ")
        };
        let usb = usb_text(vid, pid);
        let by = if files.iter().any(|f| (f.vid, f.pid) == (vid, pid)) { "a device file" } else if let Some(how) = crate::hyperx::how(vid, pid) { how }
            else if devices::is_ours(None, "", &usb) { "KB.Setup" } else if devices::seen_by_openrgb(&usb) { "OpenRGB" } else { "nothing" };
        let version = parts[0].release_number();
        json!({ "kind": if parts.iter().any(|d| d.usage_page() == 1 && d.usage() == 6) { "keyboard" } else { "mouse" }, "usb": format!("{vid:04x}-{pid:04x}"),
            "version": format!("{:x}.{:02x}", version >> 8, version & 0xff), "parts": numbers(false), "own": numbers(true), "by": by })
    }).collect()
}

// ---- The shared list ----

static SHARED: Mutex<(u64, Vec<Value>)> = Mutex::new((0, Vec::new()));

/// The raw files of the repository the updates come from: https://github.com/<owner>/<name>/... gives its place.
pub fn shared_place(updates: &str) -> Option<String> {
    let rest = updates.strip_prefix("https://github.com/")?;
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty()).then(|| format!("https://raw.githubusercontent.com/{owner}/{name}/main/devices/"))
}

/// list.json: {"signed": "{\"devices\": [{vid, pid, name, file, sha256}]}", "signature": "<base64>"}.
pub fn read_list(file: &[u8], key: &[u8]) -> Res<Vec<Value>> {
    let outer: Value = serde_json::from_slice(file).map_err(|_| "The list of devices cannot be read")?;
    let signed = outer["signed"].as_str().unwrap_or("");
    if !crate::update::genuine(signed.as_bytes(), &crate::util::from_base64(outer["signature"].as_str().unwrap_or("")), key) {
        return Err("The list of devices is not signed by the maker of KB.Setup, so it was refused".into());
    }
    let v: Value = serde_json::from_str(signed).map_err(text)?;
    Ok(v["devices"].as_array().cloned().unwrap_or_default())
}

/// Looked at once in six hours at most, and only when something here has no driver. The page does not wait for it.
pub fn shared() -> Vec<Value> {
    let mut s = lock(&SHARED);
    if s.0 == 0 || ticks() >= s.0 + 6 * 3600 * 1000 {
        s.0 = ticks();
        crate::util::spawn(|| {
            let Some(place) = shared_place(&crate::update::place()) else { return };
            if let Ok(list) = crate::web::download(&format!("{place}list.json"), 2_000_000).and_then(|b| read_list(&b, crate::update::KEY)) { lock(&SHARED).1 = list; }
        });
    }
    s.1.clone()
}
/// Before a download, the newest list.
fn shared_now() -> Res<Vec<Value>> {
    let place = shared_place(&crate::update::place()).ok_or("There is no place to download from")?;
    let list = read_list(&crate::web::download(&format!("{place}list.json"), 2_000_000)?, crate::update::KEY)?;
    lock(&SHARED).1 = list.clone();
    Ok(list)
}
/// A new report on GitHub, with the device's name and ids filled in. Only these: nothing else about the PC.
pub fn ask_page(name: &str, vid: &str, pid: &str) -> String {
    let base = crate::update::place();
    let repo = base.split("/releases").next().unwrap_or("").trim_end_matches('/');
    let clean = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric() || " -_.".contains(*c)).take(60).collect::<String>();
    let title = if name.is_empty() && vid.is_empty() { "Support for: ".into() } else { format!("Support for {} ({}:{})", clean(name), clean(vid), clean(pid)) };
    let body = "What it is (keyboard, mouse, mousepad...):\nWhat its maker's program can change (colours, single keys, DPI):\n";
    format!("{repo}/issues/new?title={}&body={}", crate::util::escape(&title), crate::util::escape(body))
}
fn offer_for(list: &[Value], vid: &str, pid: &str) -> Option<Value> { list.iter().find(|e| e["vid"].as_str() == Some(vid) && e["pid"].as_str() == Some(pid)).cloned() }

pub fn download(vid: &str, pid: &str) -> Res<()> {
    let entry = offer_for(&shared_now()?, vid, pid).ok_or("There is no file for this device yet")?;
    let place = shared_place(&crate::update::place()).ok_or("There is no place to download from")?;
    let name = entry["file"].as_str().filter(|n| n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')).ok_or("The list names a strange file")?;
    let bytes = crate::web::download(&format!("{place}{name}"), 2_000_000)?;
    if sum(&bytes) != entry["sha256"].as_str().unwrap_or("") { return Err("The downloaded file is not the one on the list, so it was refused".into()); }
    let file = File::from_json(&serde_json::from_slice(&bytes).map_err(text)?)?;
    save_file(&file, true)
}

/// For the Setup page.
pub fn snapshot() -> Value {
    let unknown = unknown();
    let list = if unknown.is_empty() { Vec::new() } else { shared() };
    let unknown: Vec<Value> = unknown.into_iter().map(|mut u| {
        u["offer"] = offer_for(&list, u["vid"].as_str().unwrap_or(""), u["pid"].as_str().unwrap_or("")).is_some().into();
        u
    }).collect();
    let here: Vec<String> = present().iter().map(File::id).collect();
    let files: Vec<Value> = files().iter().map(|f| json!({ "id": f.id(), "name": f.name, "kind": f.kind, "lights": f.lights(), "dpi": f.dpi.is_some(),
        "mapped": f.keys.iter().filter(|k| k.is_some()).count(), "stored": f.stored, "checked": f.checked, "own": f.own, "here": here.contains(&f.id()), "file": f.file_name() })).collect();
    json!({ "unknown": unknown, "files": files, "bad": *lock(&BAD), "learn": crate::learn::status(), "folder": folder().to_string_lossy() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A stand-in for an opened device: what it was sent, and whether it is still plugged in. `mute`: Windows lets nobody read from it.
    #[derive(Clone, Default)]
    struct Line { got: Arc<Mutex<Vec<Vec<u8>>>>, out: Arc<AtomicBool>, mute: bool }
    impl Wire for Line {
        fn write(&self, bytes: &[u8]) -> Res<()> { if self.out.load(Ordering::Relaxed) { return Err("gone".into()); } lock(&self.got).push(bytes.to_vec()); Ok(()) }
        fn feature(&self, bytes: &[u8]) -> Res<()> { self.write(bytes) }
        fn read(&self, _: &mut [u8], _: i32) -> Res<usize> { if self.mute || self.out.load(Ordering::Relaxed) { Err("gone".into()) } else { Ok(0) } }
    }
    fn device(more: Value) -> FileDevice {
        let mut v = json!({ "format": 1, "name": "x", "vid": "fffe", "pid": "fffe" });
        for (k, x) in more.as_object().unwrap() { v[k] = x.clone(); }
        FileDevice::new(File::from_json(&v).unwrap())
    }

    #[test]
    fn a_mouse_with_only_a_dpi_gets_it_back_after_it_was_away() {
        remember(&json!({ "dev-fffefffe": { "dpi": 800 } }));
        let mut mouse = device(json!({ "dpi": { "messages": ["output: 05 {dpi:50}"], "min": 400, "max": 12000 } }));
        let line = Line::default();
        mouse.begin(Box::new(line.clone())).unwrap();
        for _ in 0..3 { assert!(mouse.send(&[]).is_ok() && mouse.still_there(false).is_ok()); }
        assert_eq!(*lock(&line.got), [[5, 16]], "once");
        line.out.store(true, Ordering::Relaxed); // out and in again: it is in the list, but this is no longer the way to it
        assert!(mouse.send(&[]).is_ok() && mouse.still_there(false).is_err(), "no colour tells it");
        let again = Line::default();
        mouse.begin(Box::new(again.clone())).unwrap();
        assert!(*lock(&again.got) == [[5, 16]] && mouse.still_there(false).is_ok() && mouse.still_there(true).is_err());
        assert!(mouse.check().is_err(), "nothing here has this number");
        // Something that listens badly is not written again and again: its memory may wear.
        again.out.store(true, Ordering::Relaxed);
        assert!(mouse.still_there(false).is_ok());
        // One that cannot be read from is no less there for it.
        let mut mute = device(json!({ "dpi": { "messages": ["output: 05 {dpi:50}"], "min": 400, "max": 12000 } }));
        mute.begin(Box::new(Line { mute: true, ..Line::default() })).unwrap();
        assert!(mute.still_there(false).is_ok() && mute.still_there(true).is_err());
    }

    #[test]
    fn only_the_keys_in_use_are_lit() {
        let keyboard = |more: Value| { let mut v = json!({ "colour": ["output: 01 {rgb:0-2}"], "kind": "keyboard", "keys": ["KeyW", "KeyG", "light"] }); for (k, x) in more.as_object().unwrap() { v[k] = x.clone(); } device(v) };
        let (mut k, line) = (keyboard(json!({})), Line::default());
        assert!(FileDevice::info(&k.file).keys);
        k.begin(Box::new(line.clone())).unwrap();
        let white = [[250.0; 3]; 3];
        k.only(Some(&Arc::new(vec!["KeyW".to_string()])));
        k.send(&white).unwrap();
        k.only(None);
        k.send(&white).unwrap();
        assert_eq!(*lock(&line.got), [vec![1, 250, 250, 250, 15, 15, 15, 15, 15, 15], vec![1, 250, 250, 250, 250, 250, 250, 250, 250, 250]]);
        assert!(!FileDevice::info(&keyboard(json!({ "stored": true })).file).keys, "its memory wears");
        assert!(!FileDevice::info(&keyboard(json!({ "keys": ["light", "light", "light"] })).file).keys, "where its keys are is not known");
    }

    #[test]
    fn what_a_device_keeps_is_not_written_again_after_it_was_away() {
        let mut lamp = device(json!({ "colour": ["output: 01 {rgb:0}", "output: 02"], "stored": true }));
        let settle = |lamp: &mut FileDevice, c: Rgb| { lamp.settling = Some((vec![c.map(|v| v as u8)], 0)); lamp.send(&[c]) };
        let (red, blue) = ([255.0, 0.0, 0.0], [0.0, 0.0, 255.0]);
        lamp.holds(true);
        let line = Line::default();
        lamp.begin(Box::new(line.clone())).unwrap();
        settle(&mut lamp, red).unwrap();
        assert_eq!(lock(&line.got).len(), 2);
        let line = Line::default();
        lamp.begin(Box::new(line.clone())).unwrap();
        settle(&mut lamp, red).unwrap();
        assert!(lock(&line.got).is_empty(), "it still has it");
        // A frame that did not get through is not one it has.
        line.out.store(true, Ordering::Relaxed);
        assert!(settle(&mut lamp, blue).is_err());
        line.out.store(false, Ordering::Relaxed);
        settle(&mut lamp, red).unwrap();
        assert_eq!(lock(&line.got).len(), 2);
    }
}
