//! HyperX keyboards, over USB and without OpenRGB. Message layouts as documented by the OpenRGB project for the same keyboards.
//! Nothing here is kept in the keyboard: when no colours come any more, it goes back to its own effect by itself.
//!
//! OpenRGB sends its own colours to these keyboards many times a second from the moment it finds them, also when nothing changed.
//! Two programs at once would flicker. The OpenRGB that KB.Setup starts is therefore told to leave them alone (`in_openrgb`), and a
//! keyboard that another OpenRGB on this PC has is left to that one (`ours`).
use crate::color::{round, Rgb};
use crate::devfile::{self, build, id_of, send_to, Kind, Message, Part};
use crate::devices::{self, column_place, key_column, LAST};
use crate::engine::{resting, Device, Engine, Info, Keys};
use crate::util::{lock, sleep, usb_text, Res};
use hidapi::{DeviceInfo, HidDevice};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex};

const KINGSTON: u16 = 0x0951; // HyperX was theirs until 2021
const HP: u16 = 0x03f0;

/// How a model wants its colours.
enum Way {
    /// Feature reports with 16 lights each, after one that begins the frame. `told` is a number in that first one.
    Sixteens { packets: usize, told: u8 },
    /// Output reports with 20 lights each, after one that begins the frame.
    Twenties { packets: usize },
    /// Output reports that share out one long row of bytes. In it stand six greens at a time, with the reds 16 bytes and the blues 32 bytes later.
    Sixes,
    /// A feature report for all reds, one for all greens and one for all blues. `strip`: one more for the strip and the media keys.
    Planes { strip: bool },
}

pub struct Model {
    pub name: &'static str,
    pub ids: &'static [(u16, u16)],
    interface: i32, // of its parts, the one that listens
    way: Way,
    pub again: u64, // the same colours are sent again after so long, before it goes back to its own effect
    /// Its lights in the order it counts them: a key, `@` and a column for what is no usual key, or `-` where it counts a light that is not there.
    lights: &'static [&'static str],
}

const ORIGINS: &str = "Escape Backquote Tab CapsLock ShiftLeft ControlLeft IntlBackslash Digit1 KeyQ KeyA KeyZ MetaLeft F1 Digit2 KeyW KeyS KeyX AltLeft \
    F2 Digit3 KeyE KeyD KeyC - F3 Digit4 KeyR KeyF KeyV - F4 Digit5 KeyT KeyG KeyB Space F5 Digit6 KeyY KeyH KeyN - F6 Digit7 KeyU KeyJ KeyM - \
    F7 Digit8 KeyI KeyK Comma AltRight F8 Digit9 KeyO KeyL Period - F9 Digit0 KeyP Semicolon Slash @12.5 F10 Minus BracketLeft Quote - - \
    F11 Equal BracketRight IntlHash @12 ContextMenu F12 Backspace Backslash Enter ShiftRight ControlRight PrintScreen Insert Delete - - \
    ArrowLeft ScrollLock Home End - ArrowUp ArrowDown Pause PageUp PageDown - - ArrowRight - NumLock Numpad7 Numpad4 Numpad1 Numpad0 - \
    NumpadDivide Numpad8 Numpad5 Numpad2 - - NumpadMultiply Numpad9 Numpad6 Numpad3 NumpadDecimal - NumpadSubtract NumpadAdd - - NumpadEnter";
const ELITE_2: &str = "Escape Backquote Tab CapsLock ShiftLeft ControlLeft IntlBackslash Digit1 KeyQ KeyA KeyZ MetaLeft F1 Digit2 KeyW KeyS KeyX AltLeft \
    F2 Digit3 KeyE KeyD KeyC - F3 Digit4 KeyR KeyF KeyV - F4 Digit5 KeyT KeyG KeyB Space F5 Digit6 KeyY KeyH KeyN - F6 Digit7 KeyU KeyJ KeyM - \
    F7 Digit8 KeyI KeyK Comma AltRight F8 Digit9 KeyO KeyL Period ContextMenu F9 Digit0 KeyP Semicolon Slash @12.5 F10 Minus BracketLeft Quote - - \
    F11 Equal BracketRight IntlHash - - F12 Backspace Backslash Enter ShiftRight ControlRight PrintScreen Insert Delete - - \
    ArrowLeft ScrollLock Home End - ArrowUp ArrowDown Pause PageUp PageDown - - ArrowRight - NumLock Numpad7 Numpad4 Numpad1 Numpad0 - \
    NumpadDivide Numpad8 Numpad5 Numpad2 - @21 NumpadMultiply Numpad9 Numpad6 Numpad3 NumpadDecimal @18 NumpadSubtract NumpadAdd @19 @20 NumpadEnter";
/// The strip above the keys of both Elites.
const STRIP: &str = "@0 @1.3 @2.6 @3.9 @5.2 @6.5 @7.8 @9.1 @10.4 @11.6 @12.9 @14.2 @15.5 @16.8 @18.1 @19.4 @20.7 @22";
const CORE: &str = "Escape F1 F2 F3 F4 F5 F6 F7 Backquote Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Tab KeyQ KeyW KeyE KeyR KeyT KeyY KeyU \
    CapsLock KeyA KeyS KeyD KeyF KeyG KeyH KeyJ ShiftLeft IntlBackslash KeyZ KeyX KeyC KeyV KeyB KeyN ControlLeft MetaLeft AltLeft - Space - - \
    F8 F9 F10 F11 F12 PrintScreen ScrollLock Pause Digit9 Digit0 Minus Equal Backspace Insert Home PageUp KeyI KeyO KeyP BracketLeft BracketRight Backslash \
    Delete End PageDown KeyK KeyL Semicolon Quote IntlHash Enter KeyM Comma Period Slash @12 ShiftRight ArrowUp AltRight @12.5 ContextMenu ControlRight \
    ArrowLeft ArrowDown ArrowRight -";
const SIXTY: &str = "- Escape Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9 Digit0 Minus Equal - Backspace \
    Tab KeyQ KeyW KeyE KeyR KeyT KeyY KeyU KeyI KeyO KeyP BracketLeft BracketRight Backslash CapsLock KeyA KeyS KeyD KeyF KeyG KeyH KeyJ KeyK KeyL Semicolon Quote - Enter \
    ShiftLeft - KeyZ KeyX KeyC KeyV KeyB KeyN KeyM Comma Period Slash - ShiftRight ControlLeft MetaLeft AltLeft @5 Space @9 AltRight";
/// What comes after that: the 60 has three keys more, the 65 a column on the right with the arrows below it.
const END_60: &str = "ContextMenu ControlRight - - - @15";
const END_65: &str = "- - - @12.5 @15 @15 @15 @15 @14 @13 @14 @15";
const ORIGINS_2_65: &str = "Escape Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9 Digit0 Minus Equal Backspace @15 \
    Tab KeyQ KeyW KeyE KeyR KeyT KeyY KeyU KeyI KeyO KeyP BracketLeft BracketRight - @15 CapsLock KeyA KeyS KeyD KeyF KeyG KeyH KeyJ KeyK KeyL Semicolon Quote IntlHash Enter @15 \
    ShiftLeft KeyZ KeyX KeyC KeyV KeyB KeyN KeyM Comma Period Slash ShiftRight @14 - @15 ControlLeft IntlBackslash MetaLeft AltLeft - @5 Space @9 - AltRight @12.5 @13 @14 @15";
/// The FPS and the first Elite.
const PLANES: &str = "Escape Backquote Tab CapsLock ShiftLeft ControlLeft F12 Equal F9 Digit9 KeyO KeyL Comma ContextMenu Enter ArrowLeft F1 Digit1 KeyQ KeyA IntlBackslash MetaLeft \
    PrintScreen F10 Digit0 KeyP Semicolon Period Enter ArrowDown F2 Digit2 KeyW KeyS KeyZ AltLeft ScrollLock Backspace F11 Minus BracketLeft Quote Slash ArrowRight \
    F3 Digit3 KeyE KeyD KeyX Pause Delete Numpad7 NumLock Numpad6 F4 Digit4 KeyR KeyF KeyC Space Insert End Numpad8 NumpadDivide Numpad1 F5 Digit5 KeyT KeyG KeyV \
    Home PageDown Numpad9 NumpadMultiply Numpad2 F6 Digit6 KeyY KeyH KeyB PageUp ShiftRight NumpadSubtract Numpad3 F7 Digit7 KeyU KeyJ KeyN AltRight BracketRight ControlRight \
    Numpad4 NumpadAdd Numpad0 F8 Digit8 KeyI KeyK KeyM @12.5 Backslash ArrowUp Numpad5 NumpadEnter NumpadDecimal";
/// The Eve has ten fields in place of a light for each key.
const FIELDS: &str = "@0 @2.4 @4.9 @7.3 @9.8 @12.2 @14.7 @17.1 @19.6 @22";

/// Where the keys above stand in a report of `Planes`, in their order.
const PLANE: &[RangeInclusive<usize>] = &[0x08..=0x1e, 0x20..=0x24, 0x26..=0x34, 0x37..=0x3c, 0x3e..=0x3f, 0x41..=0x41, 0x44..=0x45, 0x48..=0x4f, 0x51..=0x51, 0x54..=0x55,
    0x58..=0x5c, 0x5e..=0x5f, 0x61..=0x61, 0x64..=0x65, 0x68..=0x6c, 0x6e..=0x6f, 0x74..=0x75, 0x78..=0x7f, 0x81..=0x81, 0x84..=0x85, 0x88..=0x8f, 0x91..=0x91, 0x94..=0x95];
/// The strip and the media keys of the first Elite stand in a fourth report: red, green and blue of each.
const STRIP_PLANE: [(usize, usize, usize); 22] = [(0x08, 0x29, 0x39), (0x48, 0x28, 0x38), (0x88, 0x78, 0x68), (0x09, 0x19, 0x3a), (0x89, 0x79, 0x69), (0x0a, 0x1a, 0x2a), (0x8a, 0x7a, 0x6a),
    (0x0b, 0x1b, 0x2b), (0x8b, 0x7b, 0x6b), (0x0c, 0x1c, 0x2c), (0x8c, 0x7c, 0x6c), (0x0d, 0x1d, 0x2d), (0x8d, 0x7d, 0x6d), (0x0e, 0x1e, 0x2e), (0x8f, 0x6e, 0x5e), (0x8e, 0x7e, 0x5d),
    (0x0f, 0x1f, 0x2f), (0x4f, 0x6f, 0x5f), (0x92, 0x82, 0x72), (0x13, 0x23, 0x33), (0x93, 0x83, 0x73), (0x12, 0x22, 0x32)];

pub const MODELS: &[Model] = &[
    Model { name: "HyperX Alloy Origins", ids: &[(KINGSTON, 0x16e5), (HP, 0x0591)], interface: 3, way: Way::Sixteens { packets: 9, told: 9 }, again: 400, lights: &[ORIGINS] },
    Model { name: "HyperX Alloy Origins Core", ids: &[(KINGSTON, 0x16e6), (HP, 0x098f)], interface: 2, way: Way::Sixes, again: 400, lights: &[CORE] },
    Model { name: "HyperX Alloy Origins 60", ids: &[(KINGSTON, 0x1734), (HP, 0x0c8e)], interface: 3, way: Way::Sixteens { packets: 5, told: 5 }, again: 400, lights: &[SIXTY, END_60] },
    Model { name: "HyperX Alloy Origins 65", ids: &[(HP, 0x038f)], interface: 3, way: Way::Sixteens { packets: 5, told: 5 }, again: 400, lights: &[SIXTY, END_65] },
    Model { name: "HyperX Alloy Elite 2", ids: &[(KINGSTON, 0x1711), (HP, 0x058f)], interface: 3, way: Way::Sixteens { packets: 9, told: 0 }, again: 400, lights: &[ELITE_2, STRIP] },
    Model { name: "HyperX Alloy Elite RGB", ids: &[(KINGSTON, 0x16be)], interface: 2, way: Way::Planes { strip: true }, again: 50, lights: &[PLANES, STRIP, "@18 @19 @20 @21"] },
    Model { name: "HyperX Alloy FPS RGB", ids: &[(KINGSTON, 0x16dc)], interface: 2, way: Way::Planes { strip: false }, again: 50, lights: &[PLANES] },
    Model { name: "HyperX Origins 2 65", ids: &[(HP, 0x0cc2)], interface: 3, way: Way::Twenties { packets: 4 }, again: 50, lights: &[ORIGINS_2_65] },
    Model { name: "HyperX Eve 1800", ids: &[(HP, 0x08c2)], interface: 2, way: Way::Twenties { packets: 1 }, again: 50, lights: &[FIELDS] },
];

impl Model {
    pub fn words(&self) -> impl Iterator<Item = &'static str> { self.lights.iter().flat_map(|l| l.split_whitespace()) }
    /// The column of each light it counts, from 0 on the left of a full keyboard to `LAST` on the right.
    pub fn columns(&self) -> Vec<Option<usize>> {
        self.words().map(|word| word.strip_prefix('@').map_or_else(|| key_column(word), |at| at.parse().ok()).map(|c| (round(c) as usize).min(LAST))).collect()
    }

    /// The places that get a colour of their own, and the messages that bring them. Lights in the same column share theirs.
    pub fn plan(&self) -> (Vec<f64>, Vec<Message>) { self.plan_with(None) }
    /// `only`: the keys that stay lit. The others take their colour from a second set, behind the first.
    pub fn plan_with(&self, only: Option<&[String]>) -> (Vec<f64>, Vec<Message>) {
        let columns = self.columns();
        let mut used: Vec<usize> = columns.iter().copied().flatten().collect();
        used.sort_unstable();
        used.dedup();
        let lights: Vec<Option<usize>> = columns.iter().zip(self.words()).map(|(c, word)| {
            let at = c.and_then(|c| used.iter().position(|u| *u == c))?;
            Some(if only.is_none_or(|o| o.iter().any(|key| key == word)) { at } else { at + used.len() })
        }).collect();
        (used.iter().map(|c| column_place(*c as f64)).collect(), self.messages(&lights))
    }

    /// `lights`: for each light it counts, which of the colours it shows.
    pub fn messages(&self, lights: &[Option<usize>]) -> Vec<Message> {
        let rgb = |light: Option<usize>| light.map_or([Part::Byte(0), Part::Byte(0), Part::Byte(0)], |s| [Part::Red(s), Part::Green(s), Part::Blue(s)]);
        match self.way {
            Way::Sixteens { packets, told } => {
                let mut all = vec![message(Kind::Feature, &[0, 4, 0xf2, 0, 0, 0, 0, 0, 0, told], Vec::new(), 65)];
                for n in 0..packets {
                    let mut parts = Vec::new();
                    for at in n * 16..(n + 1) * 16 {
                        if at >= lights.len() && at % 16 > 0 { break; }
                        parts.push(Part::Byte(0x81));
                        parts.extend(rgb(lights.get(at).copied().flatten()));
                    }
                    all.push(message(Kind::Feature, &[0], parts, 65));
                }
                all
            }
            Way::Twenties { packets } => {
                let mut all = vec![message(Kind::Output, &[0x44, 1, 4], Vec::new(), 65)];
                for n in 0..packets { all.push(message(Kind::Output, &[0x44, 2, n as u8, 0], lights.iter().skip(n * 20).take(20).flat_map(|l| rgb(*l)).collect(), 65)); }
                all
            }
            Way::Sixes => {
                let mut row = vec![Part::Byte(0); 380];
                for (n, light) in lights.iter().enumerate() {
                    let at = n / 12 * 48 + n / 6 % 2 * 8 + n % 6;
                    let [r, g, b] = rgb(*light);
                    (row[at], row[at + 16], row[at + 32]) = (g, r, b);
                }
                row.chunks(60).enumerate().map(|(n, part)| message(Kind::Output, &[0, 0xa2, n as u8, 0, part.len() as u8], part.to_vec(), 65)).collect()
            }
            Way::Planes { strip } => {
                let places: Vec<usize> = PLANE.iter().cloned().flatten().collect();
                let mut all: Vec<Message> = (0..3).map(|colour| {
                    let mut report = message(Kind::Feature, &[7, 0x16, colour as u8 + 1, 0xa0], Vec::new(), 264);
                    for (at, light) in places.iter().zip(lights) { report.parts[*at] = rgb(*light)[colour].clone(); }
                    report
                }).collect();
                if strip {
                    let mut report = message(Kind::Feature, &[7, 0x16, 4, 0xa0], Vec::new(), 264);
                    for ((r, g, b), light) in STRIP_PLANE.iter().zip(&lights[places.len()..]) { (report.parts[*r], report.parts[*g], report.parts[*b]) = { let [r, g, b] = rgb(*light); (r, g, b) }; }
                    all.push(report);
                }
                all
            }
        }
    }

    fn pause(&self) -> u64 { if matches!(self.way, Way::Planes { .. }) { 10 } else { 0 } } // the older ones need a moment between two reports

    pub fn info(&self, id: &str) -> Info {
        let mut info = Info::new(id, self.name, self.plan().0, if self.pause() > 0 { 60 } else { 50 }, self.again);
        info.kind = Some("keyboard".into());
        info.keys = self.words().any(|w| w == "KeyW");
        info
    }
}
fn message(kind: Kind, start: &[u8], rest: Vec<Part>, length: usize) -> Message {
    let mut parts: Vec<Part> = start.iter().map(|b| Part::Byte(*b)).chain(rest).collect();
    parts.resize(length, Part::Byte(0));
    Message { kind, parts }
}

// ---- Which there are, and who drives them ----

/// Those that did not take what they were sent. They go to OpenRGB, or can be learned.
static REFUSED: Mutex<Vec<(u16, u16)>> = Mutex::new(Vec::new());
/// Those that are driven from here, by their id.
static MINE: Mutex<Vec<String>> = Mutex::new(Vec::new());
const TRIES: u8 = 3;

pub fn known(vid: u16, pid: u16) -> Option<&'static Model> { MODELS.iter().find(|m| m.ids.contains(&(vid, pid))) }
/// The same, but none for one that did not take what it was sent.
pub fn model(vid: u16, pid: u16) -> Option<&'static Model> { known(vid, pid).filter(|_| !lock(&REFUSED).contains(&(vid, pid))) }
/// Whether what OpenRGB says about a device means one of these.
pub fn at(location: &str) -> bool {
    let l = location.to_lowercase();
    MODELS.iter().flat_map(|m| m.ids).any(|(vid, pid)| l.contains(&usb_text(*vid, *pid)) && model(*vid, *pid).is_some())
}
/// Whether something else has this keyboard: a device file, which wins, or the learn helper.
fn elsewhere(vid: u16, pid: u16) -> bool { devfile::files().iter().any(|f| (f.vid, f.pid) == (vid, pid)) || crate::learn::busy_with(&id_of(vid, pid)) }

/// What OpenRGB calls these keyboards in its settings, and whether it may have them.
pub fn in_openrgb() -> Vec<(String, bool)> {
    let refused = lock(&REFUSED).clone();
    MODELS.iter().flat_map(|m| { let may = m.ids.iter().any(|(vid, pid)| refused.contains(&(*vid, *pid)) && !elsewhere(*vid, *pid)); [(m.name.to_string(), may), (format!("{} (HP)", m.name), may)] }).collect()
}

/// Whether KB.Setup begins to drive a HyperX keyboard itself. `has`: OpenRGB has it. `connected`: OpenRGB runs now. `coming`: KB.Setup
/// starts OpenRGB on this PC. `calm`: how long ago something changed about OpenRGB, as it needs a while to start and to find everything.
pub fn ours(has: bool, connected: bool, coming: bool, calm: u64) -> bool {
    if connected { !has && calm >= 10_000 } else { calm >= if coming { 60_000 } else { 8_000 } }
}

/// Starts the keyboards that are here and free, and lets go of those that OpenRGB has after all.
pub fn watch(engine: &Arc<Engine>, connected: bool, coming: bool, calm: u64) {
    let has = |vid, pid| devices::seen_by_openrgb(&usb_text(vid, pid));
    let here: Vec<(u16, u16)> = devices::list().iter().map(|d| (d.vendor_id(), d.product_id())).collect();
    let mut mine = lock(&MINE);
    for (vid, pid) in MODELS.iter().flat_map(|m| m.ids) {
        let (vid, pid) = (*vid, *pid);
        let id = id_of(vid, pid);
        if mine.contains(&id) {
            if model(vid, pid).is_none() || connected && has(vid, pid) || elsewhere(vid, pid) { mine.retain(|m| *m != id); engine.remove(&id); }
        } else if let Some(model) = model(vid, pid).filter(|_| here.contains(&(vid, pid)) && !engine.has(&id) && !elsewhere(vid, pid) && ours(has(vid, pid), connected, coming, calm)) {
            engine.add(Arc::new(Mutex::new(model.info(&id))), Box::new(Keyboard::new(model, (vid, pid))));
            mine.push(id);
        }
    }
}

/// Lets go of a keyboard at once, as it is about to be learned.
pub fn let_go(engine: &Engine, vid: u16, pid: u16) {
    let (mut mine, id) = (lock(&MINE), id_of(vid, pid));
    if mine.contains(&id) { mine.retain(|m| *m != id); engine.remove(&id); }
}
/// For the text to whoever helps: whether this keyboard is driven from here, or refused what it was sent.
pub fn how(vid: u16, pid: u16) -> Option<&'static str> {
    if lock(&MINE).contains(&id_of(vid, pid)) { Some("KB.Setup") } else if lock(&REFUSED).contains(&(vid, pid)) { Some("nothing (it refused)") } else { None }
}

pub struct Keyboard { model: &'static Model, usb: (u16, u16), messages: Vec<Message>, hid: Option<HidDevice>, refused: u8, worked: bool, rival: bool, some: bool } // some: only some keys are lit
impl Keyboard {
    pub fn new(model: &'static Model, usb: (u16, u16)) -> Keyboard { Keyboard { model, usb, messages: model.plan().1, hid: None, refused: 0, worked: false, rival: false, some: false } }

    /// One that has worked is never given up: it may only be busy, or waking up.
    fn no(&mut self, why: String) -> String {
        self.refused = self.refused.saturating_add(1);
        if self.refused == TRIES && !self.worked { lock(&REFUSED).push(self.usb); }
        why
    }
}
impl Device for Keyboard {
    fn connect(&mut self) -> Res<()> {
        let mut parts: Vec<DeviceInfo> = devices::list().iter().filter(|d| (d.vendor_id(), d.product_id()) == self.usb).cloned().collect();
        if parts.is_empty() { self.refused = 0; return Err("Not connected".into()); }
        parts.retain(|d| d.interface_number() == self.model.interface);
        parts.sort_by_key(|d| d.usage_page() < 0xff00); // the maker's own part first
        let first = build(&self.messages[0], &[], 0, 255);
        let mut why = String::from("The keyboard has no part for its lights");
        for d in &parts {
            match devices::open_info(d).and_then(|hid| send_to(&hid, &self.messages[0], &first).map(|()| hid)) {
                Ok(hid) => { self.hid = Some(hid); return self.check(); }
                Err(e) => why = e,
            }
        }
        Err(self.no(why))
    }

    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let hid = self.hid.as_ref().ok_or("Not connected")?;
        let mut colours: Vec<[u8; 3]> = colors.iter().map(|c| c.map(|v| v as u8)).collect();
        if self.some { colours.extend(colors.iter().map(|c| resting(*c).map(|v| v as u8))); }
        for (n, m) in self.messages.iter().enumerate() {
            if n > 0 && self.model.pause() > 0 { sleep(self.model.pause()); }
            if let Err(e) = send_to(hid, m, &build(m, &colours, 0, 255)) { return Err(self.no(e)); }
        }
        (self.refused, self.worked) = (0, true);
        Ok(())
    }

    fn only(&mut self, keys: Option<&Keys>) { (self.some, self.messages) = (keys.is_some(), self.model.plan_with(keys.map(|k| k.as_slice())).1); }

    /// It takes every colour, but HyperX's own program may paint over them right after.
    fn check(&mut self) -> Res<()> {
        self.rival = crate::win::running_programs().iter().any(|(_, name)| name.to_lowercase().contains("ngenuity"));
        Ok(())
    }
    fn doubt(&self) -> &'static str { if self.rival { "HyperX NGENUITY is open and sets the lights too. Close it, also by the clock" } else { "" } }
    fn close(&mut self) { self.hid = None; }
}
