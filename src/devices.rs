//! The devices this app drives itself, over USB. OpenRGB takes care of all others.
use crate::color::Rgb;
use crate::engine::{resting, Device, Info, Keys};
use crate::util::{lock, sleep, text, ticks, usb_text, Res};
use hidapi::{DeviceInfo, HidApi, HidDevice};
use serde_json::{json, Value};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex, OnceLock};

const NOT_HERE: &str = "Not connected";
fn bytes(rgb: &Rgb) -> [u8; 3] { rgb.map(|c| c as u8) }

/// The names Windows has for everything plugged in that speaks HID. Reading them costs next to nothing.
fn plugged() -> Vec<u16> {
    use windows::{core::PCWSTR, Win32::Devices::{DeviceAndDriverInstallation::*, HumanInterfaceDevice::GUID_DEVINTERFACE_HID}};
    let mut size = 0;
    unsafe {
        CM_Get_Device_Interface_List_SizeW(&mut size, &GUID_DEVINTERFACE_HID, PCWSTR::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT);
        let mut names = vec![0u16; size as usize];
        CM_Get_Device_Interface_ListW(&GUID_DEVINTERFACE_HID, PCWSTR::null(), &mut names, CM_GET_DEVICE_INTERFACE_LIST_PRESENT);
        names
    }
}

/// The connected HID devices. They are only asked what they are again after something was plugged in or out.
fn all() -> Res<Arc<Vec<DeviceInfo>>> {
    static LIST: Mutex<(u64, Vec<u16>, Option<Arc<Vec<DeviceInfo>>>)> = Mutex::new((0, Vec::new(), None));
    let mut list = lock(&LIST);
    if ticks() >= list.0 + 2000 {
        let names = plugged();
        if names != list.1 || list.2.as_ref().is_none_or(|l| l.is_empty()) {
            list.2 = Some(Arc::new(HidApi::new().map_err(text)?.device_list().cloned().collect()));
            list.1 = names;
        }
        list.0 = ticks();
    }
    Ok(list.2.clone().unwrap_or_default())
}
fn find(wanted: impl Fn(&DeviceInfo) -> bool) -> Res<DeviceInfo> { all()?.iter().find(|d| wanted(d)).cloned().ok_or_else(|| NOT_HERE.into()) }
/// Whether it has gone. When Windows does not tell what is there, nothing has.
pub fn gone(wanted: impl Fn(&DeviceInfo) -> bool) -> bool { all().is_ok_and(|here| !here.iter().any(wanted)) }
/// Opening a device needs the library, which would list everything again each time, so one is kept for this.
fn open(found: &DeviceInfo) -> Res<HidDevice> {
    static LIBRARY: OnceLock<HidApi> = OnceLock::new();
    if LIBRARY.get().is_none() { let _ = LIBRARY.set(HidApi::new().map_err(text)?); }
    found.open_device(LIBRARY.get().unwrap()).map_err(text)
}

const LOGITECH: u16 = 0x046d;
const RAZER: u16 = 0x1532;
const SONY: u16 = 0x054c;
fn is(d: &DeviceInfo, maker: u16, products: &[u16]) -> bool { d.vendor_id() == maker && products.contains(&d.product_id()) }
fn is_keyboard(d: &DeviceInfo) -> bool { d.vendor_id() == LOGITECH && d.usage_page() == 0xff43 && d.usage() == 0x602 }
fn is_mouse(d: &DeviceInfo) -> bool { d.vendor_id() == LOGITECH && d.usage_page() == 0xff00 && d.usage() == 2 }
fn is_mat(d: &DeviceInfo) -> bool { is(d, RAZER, &[0x0c01, 0x0c02]) && d.interface_number() == 0 }
fn is_pad(d: &DeviceInfo) -> bool { is(d, SONY, &[DUALSENSE, DUALSENSE_EDGE, 0x05c4, 0x09cc, 0x0ba0]) && d.usage_page() == 1 }
fn is_logo(d: &DeviceInfo) -> bool { is(d, 0x103c, &[0x84fd]) }

/// Which of the drivers below have something to do on this PC. Nothing runs for the others.
pub fn present() -> Vec<&'static str> {
    const ALL: [(&str, fn(&DeviceInfo) -> bool); 5] = [("keyboard", is_keyboard), ("mouse", is_mouse), ("mousepad", is_mat), ("controller", is_pad), ("pclogo", is_logo)];
    let here = all().unwrap_or_default();
    ALL.iter().filter(|(_, fits)| here.iter().any(fits)).map(|(id, _)| *id).collect()
}

/// USB ids of what these drivers have connected to, so that OpenRGB does not drive the same device.
static TAKEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Logitech devices that were found to lack what these drivers need, so OpenRGB may have them.
static LEFT: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Goes up when either list changes: who drives what then has to be looked at again.
pub static CHANGES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
fn usb_of(d: &DeviceInfo) -> String { usb_text(d.vendor_id(), d.product_id()) }
fn note(list: &Mutex<Vec<String>>, d: &DeviceInfo) {
    let id = usb_of(d);
    let mut list = lock(list);
    if !list.contains(&id) { list.push(id); CHANGES.fetch_add(1, Ordering::Relaxed); }
}
fn take(d: &DeviceInfo) { note(&TAKEN, d); }
fn leave(d: &DeviceInfo) { note(&LEFT, d); }

/// Whether these drivers have the device that OpenRGB describes so. Two programs at one device get in each other's way.
/// `location` is a USB path, but OpenRGB gives none for some Logitech keyboards. The fixed ones are known before they have answered.
pub fn is_ours(kind: Option<&str>, name: &str, location: &str) -> bool {
    let l = location.to_lowercase();
    let on = |list: &Mutex<Vec<String>>| lock(list).iter().any(|id| l.contains(id.as_str()));
    if on(&TAKEN) { return true; }
    if on(&LEFT) { return false; }
    if l.is_empty() && kind == Some("keyboard") && name.to_lowercase().contains("logitech") {
        return list().iter().filter(|d| is_keyboard(d)).any(|d| !lock(&LEFT).contains(&usb_of(d)));
    }
    own_driver(&l) || crate::devfile::files().iter().any(|f| l.contains(&usb_text(f.vid, f.pid))) // a device file wins over OpenRGB too
}
/// The devices that one of the drivers here is made for.
pub fn own_driver(usb: &str) -> bool {
    ["vid_046d&pid_c33f", "vid_046d&pid_c539", "vid_046d&pid_c088", "vid_1532&pid_0c01", "vid_1532&pid_0c02", "vid_054c&pid_0ce6", "vid_054c&pid_0df2", "vid_054c&pid_05c4", "vid_054c&pid_09cc", "vid_054c&pid_0ba0", "vid_103c&pid_84fd"]
        .iter().any(|id| usb.contains(id))
}

/// What the drivers need of an opened device. The tests have a stand-in for one.
pub trait Wire: Send {
    fn write(&self, bytes: &[u8]) -> Res<()>;
    fn feature(&self, bytes: &[u8]) -> Res<()>;
    /// Waits at most so many ms for what it sends. 0 bytes: nothing came.
    fn read(&self, to: &mut [u8], ms: i32) -> Res<usize>;
}
impl Wire for HidDevice {
    fn write(&self, bytes: &[u8]) -> Res<()> { HidDevice::write(self, bytes).map(|_| ()).map_err(text) }
    fn feature(&self, bytes: &[u8]) -> Res<()> { self.send_feature_report(bytes).map_err(text) }
    fn read(&self, to: &mut [u8], ms: i32) -> Res<usize> { self.read_timeout(to, ms).map_err(text) }
}

// ---- Logitech ----

/// Minimal HID++ 2.0 transport (Logitech's vendor protocol).
/// Feature indexes differ per device and firmware, so they are always looked up.
struct Hidpp { hid: Box<dyn Wire>, index: u8 }
const LACKS: &str = "Device lacks feature ";
const SAID_NO: &str = "The device said no";
const BUSY: u8 = 8;
const SW_ID: u8 = 0x0a; // tags our requests so replies meant for other software are ignored

impl Hidpp {
    /// The name the device has in its own memory, as "G Pro Wireless Gaming Mouse".
    fn name(&self) -> Option<String> {
        let names = self.feature(0x0005).ok()?;
        let size = self.request(names, 0, &[]).ok()?[0] as usize;
        let mut name = Vec::new();
        while name.len() < size {
            let part = self.request(names, 1, &[name.len() as u8]).ok()?;
            name.extend(part.iter().take(16).take_while(|b| **b != 0));
            if part[0] == 0 { break; }
        }
        name.truncate(size);
        Some(String::from_utf8(name).ok()?.trim().to_string()).filter(|n| !n.is_empty())
    }

    fn send(&self, feature: u8, function: u8, params: &[u8]) -> Res<()> {
        let mut buf = [0u8; 20];
        buf[..4].copy_from_slice(&[0x11, self.index, feature, function << 4 | SW_ID]);
        buf[4..4 + params.len()].copy_from_slice(params);
        self.hid.write(&buf)
    }

    /// Sends a request and waits for its reply, the 16 parameter bytes.
    /// The time allows for a wireless device waking from sleep.
    fn request(&self, feature: u8, function: u8, params: &[u8]) -> Res<Vec<u8>> {
        let mut r = [0u8; 64];
        while self.hid.read(&mut r, 1)? > 0 {} // old replies
        self.send(feature, function, params)?;
        let tag = function << 4 | SW_ID;
        let deadline = ticks() + 2500;
        let mut busy = false;
        while ticks() < deadline {
            let n = self.hid.read(&mut r, deadline.saturating_sub(ticks()).max(1) as i32)?;
            if n < 5 || r[1] != self.index { continue; }
            if r[2] == 0xff && r[3] == feature && r[4] == tag && r[5] == BUSY { // it is still at work on something else
                busy = true;
                sleep(40);
                self.send(feature, function, params)?;
                continue;
            }
            if r[2] == 0xff && r[3] == feature && r[4] == tag { return Err(format!("{SAID_NO} (code {})", r[5])); }
            if r[2] == feature && r[3] == tag { return Ok([&r[4..n], &[0; 16]].concat()); }
        }
        Err(if busy { "Busy with another program, such as G HUB. Close that one" } else { "Asleep or switched off" }.into())
    }

    fn feature(&self, id: u16) -> Res<u8> {
        let index = self.request(0, 0, &id.to_be_bytes())?[0];
        if index == 0 { Err(format!("{LACKS}0x{id:x}")) } else { Ok(index) }
    }
}

/// Key ids of the G815 per physical row as (column, ids): an id is the USB HID usage minus 3,
/// plus Logitech's own ids for the modifier, media, G and logo keys.
const ROWS: &[(f64, &[u8])] = &[
    (0.0, &[210]), (4.0, &[153]), (19.0, &[158, 155, 157, 156]),
    (0.0, &[180]), (1.0, &[38]), (3.0, &[55, 56, 57, 58]), (7.5, &[59, 60, 61, 62]), (12.0, &[63, 64, 65, 66]), (16.2, &[67, 68, 69]),
    (0.0, &[181]), (1.0, &[50, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 42, 43]), (14.5, &[39]), (16.2, &[70, 71, 72]), (19.5, &[80, 81, 82, 83]),
    (0.0, &[182]), (1.5, &[40, 17, 23, 5, 18, 20, 25, 21, 9, 15, 16, 44, 45]), (14.7, &[46]), (16.2, &[73, 74, 75]), (19.5, &[92, 93, 94, 84]),
    (0.0, &[183]), (1.5, &[54]), (2.8, &[1, 19, 4, 6, 7, 8, 10, 11, 12, 48, 49, 47]), (14.7, &[37]), (19.5, &[89, 90, 91]),
    (0.0, &[184]), (1.0, &[105, 97, 26, 24, 3, 22, 2, 14, 13, 51, 52, 53]), (14.0, &[109]), (17.2, &[79]), (19.5, &[86, 87, 88, 85]),
    (1.0, &[104]), (2.3, &[107]), (3.5, &[106]), (7.0, &[41]), (11.3, &[110]), (12.5, &[111]), (13.7, &[98]), (15.0, &[108]),
    (16.2, &[77, 78, 76]), (20.0, &[95]), (21.5, &[96]),
];
pub const LAST: usize = 22;
const G815: u16 = 0xc33f;

pub fn key_columns() -> Vec<Vec<u8>> {
    let mut columns = vec![Vec::new(); LAST + 1];
    for (start, ids) in ROWS {
        for (i, id) in ids.iter().enumerate() { columns[(crate::color::round(start + i as f64) as usize).min(LAST)].push(*id); }
    }
    columns
}

/// The columns of a keyboard that tells which keys it has, with their places: one without a number pad ends earlier, and one without
/// G keys begins later. The answers hold one bit for each key, from the third byte on. Keys that the table above does not know
/// get the colour of the middle. None when the answers make no sense, as no keyboard has that few keys.
pub fn columns_of(answers: &[Vec<u8>]) -> Option<(Vec<Vec<u8>>, Vec<f64>)> {
    let bits: Vec<u8> = answers.iter().flat_map(|a| a.get(2..16).unwrap_or(&[]).to_vec()).collect();
    let has = |id: u8| bits.get(id as usize / 8).is_some_and(|b| b >> (id % 8) & 1 == 1);
    let mut columns: Vec<(usize, Vec<u8>)> = key_columns().into_iter().enumerate()
        .map(|(i, ids)| (i, ids.into_iter().filter(|id| has(*id)).collect::<Vec<u8>>())).filter(|(_, ids)| !ids.is_empty()).collect();
    if columns.iter().map(|(_, ids)| ids.len()).sum::<usize>() < 40 { return None; }
    let middle = columns.len() / 2;
    columns[middle].1.extend((1..255).filter(|id| has(*id) && !ROWS.iter().any(|(_, ids)| ids.contains(id))));
    let places = columns.iter().map(|(i, _)| column_place(*i as f64)).collect();
    Some((columns.into_iter().map(|(_, ids)| ids).collect(), places))
}
pub fn column_place(column: f64) -> f64 { 0.1 + 0.5 * (column / LAST as f64) }

/// Logitech keyboards such as the G815: per-key colour (feature 0x8081) with software control taken
/// through 0x8071. Everything here lives in the keyboard's RAM, not its flash. A keyboard without
/// these features is left to OpenRGB.
/// `only`: the keys that stay lit in a game, by their ids.
pub struct Keyboard { dev: Option<(Hidpp, u8, u8)>, columns: Vec<Vec<u8>>, info: Arc<Mutex<Info>>, only: Option<Vec<u8>> }
impl Keyboard {
    pub fn new(info: Arc<Mutex<Info>>) -> Keyboard { Keyboard { dev: None, columns: key_columns(), info, only: None } }
    pub fn info() -> Info { Info { keys: true, ..Info::new("keyboard", "Logitech keyboard", (0..=LAST).map(|i| column_place(i as f64)).collect(), 80, 5000) } }
}
/// The keys that share a colour, for each colour there is.
pub fn alike_keys(colors: &[Rgb], columns: &[Vec<u8>], only: Option<&[u8]>) -> Vec<([u8; 3], Vec<u8>)> {
    let mut groups: Vec<([u8; 3], Vec<u8>)> = Vec::new();
    for (color, ids) in colors.iter().zip(columns) {
        let (lit, rest): (Vec<u8>, Vec<u8>) = ids.iter().partition(|id| only.is_none_or(|o| o.contains(id)));
        for (rgb, ids) in [(bytes(color), lit), (bytes(&resting(*color)), rest)] {
            if ids.is_empty() { continue; }
            match groups.iter_mut().find(|g| g.0 == rgb) { Some(g) => g.1.extend(ids), None => groups.push((rgb, ids)) }
        }
    }
    groups
}
impl Device for Keyboard {
    fn connect(&mut self) -> Res<()> {
        let found = find(is_keyboard)?;
        let dev = Hidpp { hid: Box::new(open(&found)?), index: 0xff };
        let features = dev.feature(0x8071).and_then(|e| Ok((e, dev.feature(0x8081)?)));
        if features.as_ref().is_err_and(|e| e.starts_with(LACKS)) { leave(&found); }
        let (effects, keys) = features?;
        take(&found);
        if let Some(name) = dev.name() { lock(&self.info).name = name; }
        let ask = || (0..3).map(|part| dev.request(keys, 0, &[0, 0, part])).collect::<Res<Vec<_>>>().ok();
        let told = if found.product_id() == G815 { None } else { ask() }; // the table was made for that one
        let (columns, places) = told.and_then(|t| columns_of(&t)).unwrap_or_else(|| (key_columns(), Keyboard::info().positions));
        self.columns = columns;
        lock(&self.info).positions = places;
        dev.request(effects, 5, &[1, 3, 5])?; // stop the onboard effect
        self.dev = Some((dev, effects, keys));
        Ok(())
    }

    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let (dev, _, keys) = self.dev.as_ref().ok_or(NOT_HERE)?;
        for (rgb, ids) in alike_keys(colors, &self.columns, self.only.as_deref()) {
            for part in ids.chunks(13) { // one packet sets up to 13 keys
                let mut params = [part[0]; 16];
                params[..3].copy_from_slice(&rgb);
                params[3..3 + part.len()].copy_from_slice(part);
                dev.send(*keys, 6, &params)?;
            }
        }
        dev.request(*keys, 7, &[]).map(|_| ()) // show the frame, and confirm it arrived
    }
    fn only(&mut self, keys: Option<&Keys>) { self.only = keys.map(|k| k.iter().filter_map(|code| key_id(code)).collect()); }

    fn release(&mut self) -> Res<()> {
        let (dev, effects, _) = self.dev.as_ref().ok_or(NOT_HERE)?;
        dev.request(*effects, 5, &[1, 0, 0]).map(|_| ())
    }
    fn close(&mut self) { self.dev = None; }
}

/// Cell voltage in mV to charge in percent. Readings in between are interpolated.
const CHARGE: [(f64, f64); 13] = [(4186.0, 100.0), (4067.0, 90.0), (3989.0, 80.0), (3922.0, 70.0), (3859.0, 60.0), (3811.0, 50.0), (3778.0, 40.0),
    (3751.0, 30.0), (3717.0, 20.0), (3671.0, 10.0), (3646.0, 5.0), (3579.0, 2.0), (3500.0, 0.0)];
pub fn percent_from(mv: f64) -> i64 {
    if mv >= CHARGE[0].0 { return 100; }
    let Some(i) = CHARGE.iter().position(|(v, _)| mv >= *v) else { return 0 };
    let ((v1, p1), (v0, p0)) = (CHARGE[i - 1], CHARGE[i]);
    crate::color::round(p0 + (p1 - p0) * (mv - v0) / (v1 - v0)) as i64
}

/// What the mouse says about its DPI: single values, or a lowest, a step (marked by its top bits) and a highest.
pub fn range_from(reply: &[u8]) -> Option<(i64, i64, i64)> {
    let numbers: Vec<i64> = reply[1..].chunks_exact(2).map(|b| (b[0] as i64) << 8 | b[1] as i64).take_while(|n| *n != 0).collect();
    let step = numbers.iter().find(|n| **n >= 0xe000).map_or(50, |n| (n - 0xe000).max(1));
    let values = || numbers.iter().filter(|n| **n < 0xe000).copied();
    Some((values().min()?, values().max()?, step))
}

pub fn allowed_dpi(dpi: &Value, (min, max, step): (i64, i64, i64)) -> Res<i64> {
    crate::state::whole(dpi).filter(|d| (min..=max).contains(d) && (d - min) % step == 0)
        .ok_or_else(|| format!("Choose a DPI from {min} to {max}, in steps of {step}"))
}

/// Its light: the feature's place and the number of zones. Its battery: which of the three kinds it has, and that one's place.
struct MouseLink { dev: Hidpp, effects: Option<(u8, u8)>, power: Option<(u16, u8)>, sensor: u8, range: (i64, i64, i64) }
impl MouseLink {
    fn write_dpi(&self, dpi: i64) -> Res<()> { self.dev.request(self.sensor, 3, &[0, (dpi >> 8) as u8, dpi as u8]).map(|_| ()) }
    fn answer(&self) -> Res<Value> {
        let r = self.dev.request(self.sensor, 2, &[0])?;
        Ok(json!({ "dpi": (r[1] as i64) << 8 | r[2] as i64, "min": self.range.0, "max": self.range.1, "step": self.range.2 }))
    }
}

/// A Logitech mouse, by cable or through its receiver: its DPI (feature 0x2201) and, if it has one, its light (0x8070).
/// `wanted` is the DPI chosen in the app. It is never written to the mouse's own memory, so it is set again
/// each time the mouse connects. The DPI button on the mouse still works and wins until then.
/// `borrowed` goes before it during a game, and is not saved.
pub struct Mouse { link: Mutex<Option<MouseLink>>, linked: AtomicBool, pub wanted: Mutex<Option<i64>>, borrowed: Mutex<Option<i64>>, pub info: Arc<Mutex<Info>> }
impl Mouse {
    pub fn new(wanted: Option<i64>) -> Mouse {
        Mouse { link: Mutex::default(), linked: AtomicBool::new(false), wanted: Mutex::new(wanted), borrowed: Mutex::default(), info: Arc::new(Mutex::new(Info::new("mouse", "Logitech mouse", vec![0.75], 250, 30000))) } // slower than the rest, to spare the battery
    }
    /// Asked often, also while the mouse takes its time to answer something else, which keeps `link` busy.
    pub fn connected(&self) -> bool { self.linked.load(Ordering::Relaxed) }

    /// The first mouse that answers. A receiver can have more than one device, and a keyboard has no DPI.
    fn reach() -> Res<(Hidpp, u8)> {
        let mut why = NOT_HERE.to_string();
        for found in all()?.iter().filter(|d| is_mouse(d)) {
            let places: &[u8] = match found.product_id() { 0xc52b | 0xc548 => &[1, 2, 3, 4, 5, 6], 0xc500..=0xc5ff => &[1, 2], _ => &[0xff] };
            for index in places {
                let Ok(hid) = open(found) else { continue };
                let dev = Hidpp { hid: Box::new(hid), index: *index };
                match dev.feature(0x2201) { Ok(sensor) => { take(found); return Ok((dev, sensor)); } Err(e) => if why == NOT_HERE || e.starts_with("Asleep") { why = e } }
            }
        }
        Err(why)
    }
    pub fn dpi(&self) -> Res<Value> { lock(&self.link).as_ref().ok_or("The mouse is not connected")?.answer() }
    pub fn set_dpi(&self, dpi: &Value) -> Res<Value> {
        let link = lock(&self.link);
        let link = link.as_ref().ok_or("The mouse is not connected")?;
        let dpi = allowed_dpi(dpi, link.range)?;
        link.write_dpi(dpi)?;
        let answer = link.answer()?;
        if answer["dpi"] != dpi { return Err("The mouse did not accept the change".into()); }
        *lock(&self.wanted) = Some(dpi);
        *lock(&self.borrowed) = None;
        Ok(answer)
    }
    pub fn borrow_dpi(&self, dpi: i64) -> Res<()> {
        let link = lock(&self.link);
        let link = link.as_ref().ok_or("The mouse is not connected")?;
        link.write_dpi(allowed_dpi(&dpi.into(), link.range)?)?;
        if link.answer()?["dpi"] != dpi { return Err("The mouse did not accept the change".into()); }
        *lock(&self.borrowed) = Some(dpi);
        Ok(())
    }
    /// One that is asleep keeps the speed of the game, so it gets the old one when it is back.
    pub fn return_dpi(&self, before: Option<i64>) -> Res<()> {
        let link = lock(&self.link);
        let done = before.is_none_or(|dpi| link.as_ref().is_some_and(|l| l.write_dpi(dpi).is_ok()));
        *lock(&self.borrowed) = if done { None } else { before };
        Ok(())
    }

    /// Everything about the mouse that has answered. It can take seconds, so nothing that others wait for is locked meanwhile.
    fn begin(&self, dev: Hidpp, sensor: u8) -> Res<()> {
        let power = [0x1001, 0x1004, 0x1000].into_iter().find_map(|kind| dev.feature(kind).ok().map(|at| (kind, at)));
        let effects = match dev.feature(0x8070) {
            Ok(at) => {
                let zones = dev.request(at, 0, &[])?[0].clamp(1, 4);
                dev.request(at, 8, &[1, 1])?; // take software control
                Some((at, zones))
            }
            Err(_) => None,
        };
        let name = dev.name();
        {
            let mut info = lock(&self.info);
            info.positions = if effects.is_some() { vec![0.75] } else { Vec::new() }; // without a light it is no part of the lights
            if let Some(name) = name { info.name = name; }
        }
        let range = range_from(&dev.request(sensor, 1, &[0])?).ok_or("The mouse gave no DPI range")?;
        let link = MouseLink { dev, effects, power, sensor, range };
        // The DPI may have been chosen for another mouse. One that this mouse cannot have, or does not take, is no reason to do without it.
        let wanted = lock(&self.borrowed).or(*lock(&self.wanted)).filter(|dpi| allowed_dpi(&(*dpi).into(), range).is_ok());
        if let Some(Err(e)) = wanted.map(|dpi| link.write_dpi(dpi)) { if !e.starts_with(SAID_NO) { return Err(e); } }
        *lock(&self.link) = Some(link);
        self.linked.store(true, Ordering::Relaxed);
        Ok(())
    }
}
impl Device for Arc<Mouse> {
    fn connect(&mut self) -> Res<()> { let (dev, sensor) = Mouse::reach()?; self.begin(dev, sensor) }

    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let link = lock(&self.link);
        let l = link.as_ref().ok_or(NOT_HERE)?;
        let (Some((effects, zones)), Some(color)) = (l.effects, colors.first()) else { return Ok(()) };
        let [r, g, b] = bytes(color);
        for zone in 0..zones { // such as DPI lights and logo. The trailing zeroes include the persistence byte: RAM only, never flash.
            l.dev.request(effects, 3, &[zone, (r | g | b != 0) as u8, r, g, b])?;
        }
        Ok(())
    }

    fn battery(&mut self) -> Option<(i64, bool)> {
        let link = lock(&self.link);
        let l = link.as_ref()?;
        let (kind, at) = l.power?;
        let r = l.dev.request(at, (kind == 0x1004) as u8, &[]).ok()?;
        Some(match kind {
            0x1001 => (percent_from(((r[0] as u32) << 8 | r[1] as u32) as f64), r[2] & 0x80 != 0),
            _ => (r[0].min(100) as i64, (1..=4).contains(&r[2])),
        })
    }

    fn release(&mut self) -> Res<()> {
        let link = lock(&self.link);
        let l = link.as_ref().ok_or(NOT_HERE)?;
        let Some((effects, _)) = l.effects else { return Ok(()) };
        l.dev.request(effects, 8, &[0, 0]).map(|_| ())
    }

    /// A mouse without a light gets no colours, so only this tells that it was away. Then it is connected again, and gets its DPI back.
    fn check(&mut self) -> Res<()> {
        let link = lock(&self.link);
        let l = link.as_ref().ok_or(NOT_HERE)?;
        if l.effects.is_none() { l.answer()?; }
        Ok(())
    }
    fn close(&mut self) { self.linked.store(false, Ordering::Relaxed); *lock(&self.link) = None; }
}

// ---- Razer Goliathus Chroma, in both sizes ----

/// Directly over USB. The Chroma SDK service answers "success" for this mat without changing it, so it is not used.
#[derive(Default)]
pub struct Mousepad { hid: Option<HidDevice> }
const SET: u8 = 0x02;
const GET: u8 = 0x82;
const LIVE: u8 = 0; // shown now, kept in RAM
const SAVED: u8 = 1; // the mat's own stored effect; only ever read here

/// 90-byte report behind a report-id byte, ending in an XOR checksum.
pub fn mat_packet(command: u8, args: &[u8]) -> [u8; 91] {
    let mut buf = [0u8; 91];
    buf[2] = 0x1f; // transaction id
    buf[6] = args.len() as u8;
    buf[7] = 0x0f; // effects
    buf[8] = command;
    buf[9..9 + args.len()].copy_from_slice(args);
    buf[89] = buf[3..89].iter().fold(0, |sum, b| sum ^ b);
    buf
}

impl Mousepad {
    pub fn info() -> Info { Info::new("mousepad", "Goliathus mousepad", vec![0.5], 60, 3000) }

    /// Sends one command and returns the argument bytes of the mat's answer.
    fn command(&self, command: u8, args: &[u8]) -> Res<Vec<u8>> {
        let hid = self.hid.as_ref().ok_or(NOT_HERE)?;
        hid.send_feature_report(&mat_packet(command, args)).map_err(text)?;
        for _ in 0..20 {
            sleep(5);
            let mut reply = [0u8; 91];
            hid.get_feature_report(&mut reply).map_err(text)?;
            if reply[1] == 1 || reply[8] != command { continue; } // busy
            if reply[1] != 2 { return Err(format!("Mousepad refused the command ({})", reply[1])); }
            return Ok(reply[9..89].to_vec());
        }
        Err("Mousepad did not answer".into())
    }
}
impl Device for Mousepad {
    fn connect(&mut self) -> Res<()> {
        self.hid = Some(open(&find(is_mat)?)?);
        Ok(())
    }
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let [r, g, b] = bytes(&colors[0]);
        self.command(SET, &[LIVE, 0, 1, 0, 0, 1, r, g, b]).map(|_| ())
    }
    fn release(&mut self) -> Res<()> {
        let saved = self.command(GET, &[SAVED, 0, 0, 0, 0, 0, 0, 0, 0])?;
        self.command(SET, &[&[LIVE, 0], &saved[2..9]].concat()).map(|_| ())
    }
    fn close(&mut self) { self.hid = None; }
}

// ---- PlayStation controllers ----

const DUALSENSE: u16 = 0x0ce6;
const DUALSENSE_EDGE: u16 = 0x0df2;

/// The light bar of a DualSense or DualShock 4, over USB. Only the light bar bits are flagged valid, so
/// rumble, triggers and audio are left to whatever game is running.
pub struct Controller { hid: Option<HidDevice>, older: bool, info: Arc<Mutex<Info>> }

/// The same for a DualShock 4, which has a shorter report.
pub fn old_pad_report([r, g, b]: [u8; 3]) -> [u8; 32] {
    let mut buf = [0u8; 32];
    buf[0] = 0x05;
    buf[1] = 0x02; // "light bar colour" is valid
    buf[6..9].copy_from_slice(&[r, g, b]);
    buf
}

pub fn pad_report(rgb: Option<[u8; 3]>) -> [u8; 48] {
    let mut buf = [0u8; 48];
    buf[0] = 0x02;
    match rgb {
        Some(rgb) => { buf[2] = 0x04; buf[45..].copy_from_slice(&rgb); } // "light bar colour" is valid
        None => { buf[39] = 0x02; buf[42] = 0x02; } // "light bar setup" is valid: end the blue power-on animation
    }
    buf
}

impl Controller {
    pub fn new(info: Arc<Mutex<Info>>) -> Controller { Controller { hid: None, older: false, info } }
    pub fn info() -> Info { Info::new("controller", "PlayStation controller", vec![0.9], 50, 3000) }
    fn write(&self, rgb: Option<[u8; 3]>) -> Res<()> {
        let hid = self.hid.as_ref().ok_or(NOT_HERE)?;
        match (self.older, rgb) { (false, _) => hid.write(&pad_report(rgb)), (true, Some(rgb)) => hid.write(&old_pad_report(rgb)), (true, None) => return Ok(()) }.map(|_| ()).map_err(text)
    }
}
impl Device for Controller {
    fn connect(&mut self) -> Res<()> {
        let found = find(|d| is_pad(d) && d.interface_number() != -1).or_else(|_| find(is_pad))?;
        self.older = ![DUALSENSE, DUALSENSE_EDGE].contains(&found.product_id());
        lock(&self.info).name = match found.product_id() { DUALSENSE => "DualSense controller", DUALSENSE_EDGE => "DualSense Edge controller", _ => "DualShock 4 controller" }.into();
        if found.interface_number() == -1 { return Err("On Bluetooth: connect it by USB".into()); }
        self.hid = Some(open(&found)?);
        self.write(None)
    }
    fn send(&mut self, colors: &[Rgb]) -> Res<()> { self.write(Some(bytes(&colors[0]))) }
    /// USB input report: the low four bits are tenths, the high four the charging state.
    fn battery(&mut self) -> Option<(i64, bool)> {
        let mut r = [0u8; 64];
        let n = self.hid.as_ref()?.read_timeout(&mut r, 500).ok()?;
        if n < 54 || r[0] != 0x01 { return None; }
        if self.older { let charge = (r[30] & 15) as i64; return Some(((charge * 10).min(100), r[30] & 0x10 != 0 && charge < 11)); }
        let charge = r[53] >> 4;
        Some((if charge == 2 { 100 } else { ((r[53] & 15) as i64 * 10 + 5).min(100) }, charge == 1))
    }
    fn release(&mut self) -> Res<()> { self.write(Some([0, 0, 64])) } // the usual blue
    fn close(&mut self) { self.hid = None; }
}

// ---- HP OMEN tower ----

/// The lit logo on an HP OMEN 25L/30L tower, through its "HP TracerLED" USB controller.
/// Packet layout as documented by the OpenRGB project for the same controller.
#[derive(Default)]
pub struct PcLogo { hid: Option<HidDevice> }

pub fn logo_packet([r, g, b]: [u8; 3]) -> [u8; 58] {
    const LOGO: u8 = 1; // zone number; the controller also has zones for fans and light bars
    const DIRECT: u8 = 4; // mode meant for software that keeps sending colours
    let mut buf = [0u8; 58];
    buf[2] = 0x12; // protocol version
    buf[3] = DIRECT;
    buf[4] = 1; // one colour in total,
    buf[5] = 1; // and this is the first
    buf[8..12].copy_from_slice(&[100, r, g, b]); // the first zone: brightness in percent, then the colour
    buf[48] = 100;
    buf[49] = DIRECT;
    buf[54] = LOGO;
    buf[55] = 1; // for while the PC is on, as opposed to asleep
    buf
}

impl PcLogo { pub fn info() -> Info { Info::new("pclogo", "OMEN PC logo", vec![1.0], 70, 3000) } }
impl Device for PcLogo {
    fn connect(&mut self) -> Res<()> { self.hid = Some(open(&find(is_logo)?)?); Ok(()) }
    fn send(&mut self, colors: &[Rgb]) -> Res<()> { self.hid.as_ref().ok_or(NOT_HERE)?.write(&logo_packet(bytes(&colors[0]))).map(|_| ()).map_err(text) }
    // The controller cannot be asked what it showed before, so the last colour stays.
    fn close(&mut self) { self.hid = None; }
}

// ---- For device files (devfile.rs) ----

pub fn list() -> Arc<Vec<DeviceInfo>> { all().unwrap_or_default() }
pub fn open_info(d: &DeviceInfo) -> Res<HidDevice> { open(d) }
pub fn take_info(d: &DeviceInfo) { take(d) }

/// USB ids of what OpenRGB has, driven or not, so that it is not offered as a device without a driver.
static OPENRGB_HAS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// `locations`: of everything it has now.
pub fn note_openrgb<'a>(locations: impl Iterator<Item = &'a str>) {
    *lock(&OPENRGB_HAS) = locations.filter_map(|location| {
        let l = location.to_lowercase();
        let id: String = l[l.find("vid_")?..].chars().take(17).collect();
        (id.len() == 17).then_some(id)
    }).collect();
}
pub fn seen_by_openrgb(usb: &str) -> bool { lock(&OPENRGB_HAS).iter().any(|id| id == usb) }

/// HID usage numbers of the keys, by the names browsers give them (KeyboardEvent.code).
const KEY_CODES: &[(&str, u8)] = &[("Enter", 40), ("Escape", 41), ("Backspace", 42), ("Tab", 43), ("Space", 44), ("Minus", 45), ("Equal", 46), ("BracketLeft", 47),
    ("BracketRight", 48), ("Backslash", 49), ("IntlHash", 50), ("Semicolon", 51), ("Quote", 52), ("Backquote", 53), ("Comma", 54), ("Period", 55), ("Slash", 56),
    ("CapsLock", 57), ("PrintScreen", 70), ("ScrollLock", 71), ("Pause", 72), ("Insert", 73), ("Home", 74), ("PageUp", 75), ("Delete", 76), ("End", 77),
    ("PageDown", 78), ("ArrowRight", 79), ("ArrowLeft", 80), ("ArrowDown", 81), ("ArrowUp", 82), ("NumLock", 83), ("NumpadDivide", 84), ("NumpadMultiply", 85),
    ("NumpadSubtract", 86), ("NumpadAdd", 87), ("NumpadEnter", 88), ("Numpad0", 98), ("NumpadDecimal", 99), ("IntlBackslash", 100), ("ContextMenu", 101),
    ("ControlLeft", 224), ("ShiftLeft", 225), ("AltLeft", 226), ("MetaLeft", 227), ("ControlRight", 228), ("ShiftRight", 229), ("AltRight", 230), ("MetaRight", 231)];
pub fn key_usage(code: &str) -> Option<u8> {
    let tail = |prefix: &str| code.strip_prefix(prefix).and_then(|t| t.parse::<u8>().ok());
    if let Some(letter) = code.strip_prefix("Key").filter(|t| t.len() == 1).and_then(|t| t.chars().next()).filter(char::is_ascii_uppercase) { return Some(4 + (letter as u8 - b'A')); }
    if let Some(n) = tail("Digit").filter(|n| *n <= 9) { return Some(if n == 0 { 39 } else { 29 + n }); }
    if let Some(n) = tail("Numpad").filter(|n| (1..=9).contains(n)) { return Some(88 + n); }
    if let Some(n) = tail("F").filter(|n| (1..=12).contains(n)) { return Some(57 + n); }
    KEY_CODES.iter().find(|(c, _)| *c == code).map(|(_, u)| *u)
}
/// Where a key is on a full keyboard, as the keyboard driver above places its lights: 0.1 on the left to 0.6 on the right.
pub fn key_place(code: &str) -> Option<f64> { key_column(code).map(column_place) }
/// Its number in the table of Logitech's keys.
fn key_id(code: &str) -> Option<u8> { key_usage(code).map(|usage| if usage >= 224 { usage - 120 } else { usage - 3 }) }
pub fn key_column(code: &str) -> Option<f64> {
    let id = key_id(code)?;
    ROWS.iter().find_map(|(start, ids)| ids.iter().position(|i| *i == id).map(|at| (start + at as f64).min(LAST as f64)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn a_logitech_keyboard_dims_the_keys_that_are_not_used() {
        let (red, blue) = ([250.0, 0.0, 0.0], [0.0, 0.0, 250.0]);
        let columns = [vec![1, 2], vec![3], vec![4, 5]];
        let sorted = |only: Option<&[u8]>| { let mut g = alike_keys(&[red, blue, red], &columns, only); g.iter_mut().for_each(|g| g.1.sort()); g };
        assert_eq!(sorted(None), [([250, 0, 0], vec![1, 2, 4, 5]), ([0, 0, 250], vec![3])]);
        assert_eq!(sorted(Some(&[2, 3])), [([250, 0, 0], vec![2]), ([15, 0, 0], vec![1, 4, 5]), ([0, 0, 250], vec![3])]);
        // Every key that can be chosen on the page has a light of its own there.
        let known: Vec<u8> = key_columns().concat();
        for code in ["KeyW", "Digit1", "Digit0", "F12", "Escape", "Tab", "CapsLock", "Enter", "Space", "ShiftLeft", "ShiftRight", "ControlLeft", "ControlRight", "AltLeft", "AltRight", "ArrowUp", "ArrowLeft", "ArrowDown", "ArrowRight"] {
            assert!(key_id(code).is_some_and(|id| known.contains(&id)), "{code}");
        }
    }

    /// A stand-in for a Logitech mouse: it answers as one, and notes each DPI it was given.
    #[derive(Default)]
    struct Body { light: bool, highest: i64, stubborn: bool, away: AtomicBool, dpis: Mutex<Vec<i64>>, says: Mutex<VecDeque<Vec<u8>>>, info: OnceLock<Arc<Mutex<Info>>>, waited: AtomicBool }
    struct Line(Arc<Body>);
    impl Wire for Line {
        fn write(&self, b: &[u8]) -> Res<()> {
            let me = &self.0;
            if me.away.load(Ordering::Relaxed) { return Err("gone".into()); }
            if me.info.get().is_some_and(|i| i.try_lock().is_err()) { me.waited.store(true, Ordering::Relaxed); }
            let two = |n: i64| [(n >> 8) as u8, n as u8];
            let answer = match (b[2], b[3] >> 4) {
                (0, 0) => Some(vec![match u16::from_be_bytes([b[4], b[5]]) { 0x2201 => 1, 0x8070 if me.light => 2, 5 => 3, _ => 0 }]),
                (1, 1) => Some([&[0, 0, 100, 0xe0, 50][..], &two(me.highest)].concat()),
                (1, 2) => Some([&[0][..], &two(lock(&me.dpis).last().copied().unwrap_or(800))].concat()),
                (1, 3) => {
                    let dpi = (b[5] as i64) << 8 | b[6] as i64;
                    (!me.stubborn && dpi <= me.highest).then(|| { lock(&me.dpis).push(dpi); vec![0] })
                }
                (2, _) => Some(vec![1]),
                (3, 0) => Some(vec![4]),
                (3, _) => Some(b"Mus2".to_vec()),
                _ => None,
            };
            let mut reply = match answer { Some(a) => [&[0x11, b[1], b[2], b[3]][..], &a].concat(), None => vec![0x11, b[1], 0xff, b[2], b[3], 2] };
            reply.resize(20, 0);
            lock(&me.says).push_back(reply);
            Ok(())
        }
        fn feature(&self, _: &[u8]) -> Res<()> { Err("not this way".into()) }
        fn read(&self, to: &mut [u8], _: i32) -> Res<usize> {
            if self.0.away.load(Ordering::Relaxed) { return Err("gone".into()); }
            Ok(lock(&self.0.says).pop_front().map_or(0, |r| { to[..r.len()].copy_from_slice(&r); r.len() }))
        }
    }
    fn plug(mouse: &Arc<Mouse>, body: &Arc<Body>) -> Res<()> { mouse.begin(Hidpp { hid: Box::new(Line(body.clone())), index: 1 }, 1) }

    #[test]
    fn a_mouse_without_a_light_gets_its_dpi_back_after_it_was_away() {
        let (mut mouse, body) = (Arc::new(Mouse::new(Some(1200))), Arc::new(Body { highest: 12000, ..Body::default() }));
        assert!(!mouse.connected());
        plug(&mouse, &body).unwrap();
        assert!(mouse.connected() && lock(&mouse.info).positions.is_empty() && lock(&mouse.info).name == "Mus2");
        for _ in 0..3 { assert!(mouse.send(&[]).is_ok() && mouse.check().is_ok()); }
        assert_eq!(*lock(&body.dpis), [1200], "once");
        body.away.store(true, Ordering::Relaxed);
        assert!(mouse.send(&[]).is_ok() && mouse.check().is_err(), "no colour tells it");
        mouse.close();
        assert!(!mouse.connected() && mouse.dpi().is_err());
        body.away.store(false, Ordering::Relaxed);
        plug(&mouse, &body).unwrap();
        assert!(*lock(&body.dpis) == [1200, 1200] && mouse.dpi().unwrap()["dpi"] == 1200);
    }

    #[test]
    fn a_dpi_for_a_game_is_given_back_also_when_the_mouse_was_away() {
        let (mut mouse, body) = (Arc::new(Mouse::new(None)), Arc::new(Body { highest: 12000, ..Body::default() }));
        assert!(mouse.borrow_dpi(1600).is_err());
        plug(&mouse, &body).unwrap();
        assert!(mouse.borrow_dpi(90000).is_err());
        mouse.borrow_dpi(1600).unwrap();
        mouse.close();
        plug(&mouse, &body).unwrap();
        assert_eq!(*lock(&body.dpis), [1600, 1600], "away in the middle of the game");
        mouse.return_dpi(Some(800)).unwrap();
        mouse.borrow_dpi(1600).unwrap();
        mouse.close();
        mouse.return_dpi(Some(800)).unwrap();
        plug(&mouse, &body).unwrap();
        assert_eq!(*lock(&body.dpis), [1600, 1600, 800, 1600, 800], "asleep when the game ended");
        assert_eq!(*lock(&mouse.wanted), None, "nobody chose one");
        // Chosen by hand in the middle of a game.
        mouse.borrow_dpi(1600).unwrap();
        mouse.set_dpi(&2400.into()).unwrap();
        mouse.close();
        plug(&mouse, &body).unwrap();
        assert_eq!(mouse.dpi().unwrap()["dpi"], 2400);
    }

    #[test]
    fn a_dpi_the_mouse_does_not_take_is_no_reason_to_do_without_it() {
        // Chosen for another mouse, which can do more.
        for body in [Body { highest: 8000, light: true, ..Body::default() }, Body { highest: 30000, stubborn: true, ..Body::default() }] {
            let (mouse, body) = (Arc::new(Mouse::new(Some(25600))), Arc::new(body));
            plug(&mouse, &body).unwrap();
            assert!(mouse.connected() && lock(&body.dpis).is_empty());
            assert_eq!(*lock(&mouse.wanted), Some(25600), "the other one may come back");
            assert_eq!(mouse.set_dpi(&1600.into()).is_ok(), !body.stubborn);
        }
    }

    #[test]
    fn nobody_waits_for_a_slow_mouse() {
        let (mouse, body) = (Arc::new(Mouse::new(None)), Arc::new(Body { highest: 8000, ..Body::default() }));
        let _ = body.info.set(mouse.info.clone());
        plug(&mouse, &body).unwrap();
        assert!(!body.waited.load(Ordering::Relaxed), "what it is called is asked while others can read what is known");
        let _busy = lock(&mouse.link); // as while it is asked something
        assert!(mouse.connected());
    }
}
