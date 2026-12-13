//! The devices this app drives itself, over USB. OpenRGB takes care of all others.
use crate::color::Rgb;
use crate::engine::{Device, Info};
use crate::util::{lock, now, sleep, text, Res};
use hidapi::{DeviceInfo, HidApi, HidDevice};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, OnceLock};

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
fn all() -> Res<Vec<DeviceInfo>> {
    static LIST: Mutex<(u64, Vec<u16>, Vec<DeviceInfo>)> = Mutex::new((0, Vec::new(), Vec::new()));
    let mut list = lock(&LIST);
    if now() >= list.0 + 2000 {
        let names = plugged();
        if names != list.1 || list.2.is_empty() {
            list.2 = HidApi::new().map_err(text)?.device_list().cloned().collect();
            list.1 = names;
        }
        list.0 = now();
    }
    Ok(list.2.clone())
}
fn find(wanted: impl Fn(&DeviceInfo) -> bool) -> Res<DeviceInfo> { all()?.into_iter().find(|d| wanted(d)).ok_or_else(|| NOT_HERE.into()) }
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
fn note(list: &Mutex<Vec<String>>, d: &DeviceInfo) {
    let id = format!("vid_{:04x}&pid_{:04x}", d.vendor_id(), d.product_id());
    let mut list = lock(list);
    if !list.contains(&id) { list.push(id); CHANGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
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
        let here: Vec<_> = all().unwrap_or_default().into_iter().filter(is_keyboard).collect();
        return here.iter().any(|d| !lock(&LEFT).contains(&format!("vid_{:04x}&pid_{:04x}", d.vendor_id(), d.product_id())));
    }
    ["vid_046d&pid_c33f", "vid_046d&pid_c539", "vid_046d&pid_c088", "vid_1532&pid_0c01", "vid_1532&pid_0c02", "vid_054c&pid_0ce6", "vid_054c&pid_0df2", "vid_054c&pid_05c4", "vid_054c&pid_09cc", "vid_054c&pid_0ba0", "vid_103c&pid_84fd"]
        .iter().any(|id| l.contains(id))
}

// ---- Logitech ----

/// Minimal HID++ 2.0 transport (Logitech's vendor protocol).
/// Feature indexes differ per device and firmware, so they are always looked up.
struct Hidpp { hid: HidDevice, index: u8 }
const LACKS: &str = "Device lacks feature ";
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
        self.hid.write(&buf).map(|_| ()).map_err(text)
    }

    /// Sends a request and waits for its reply, the 16 parameter bytes.
    /// The time allows for a wireless device waking from sleep.
    fn request(&self, feature: u8, function: u8, params: &[u8]) -> Res<Vec<u8>> {
        let mut r = [0u8; 64];
        while self.hid.read_timeout(&mut r, 1).map_err(text)? > 0 {} // old replies
        self.send(feature, function, params)?;
        let tag = function << 4 | SW_ID;
        let deadline = now() + 2500;
        while now() < deadline {
            let n = self.hid.read_timeout(&mut r, deadline.saturating_sub(now()).max(1) as i32).map_err(text)?;
            if n < 5 || r[1] != self.index { continue; }
            if r[2] == 0xff && r[3] == feature && r[4] == tag && r[5] == BUSY { // it is still at work on something else
                sleep(40);
                self.send(feature, function, params)?;
                continue;
            }
            if r[2] == 0xff && r[3] == feature && r[4] == tag { return Err(format!("Device refused the command (HID++ error {})", r[5])); }
            if r[2] == feature && r[3] == tag { return Ok([&r[4..n], &[0; 16]].concat()); }
        }
        Err("Asleep or switched off".into())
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
const LAST: usize = 22;

pub fn key_columns() -> Vec<Vec<u8>> {
    let mut columns = vec![Vec::new(); LAST + 1];
    for (start, ids) in ROWS {
        for (i, id) in ids.iter().enumerate() { columns[(crate::color::round(start + i as f64) as usize).min(LAST)].push(*id); }
    }
    columns
}

/// Logitech keyboards such as the G815: per-key colour (feature 0x8081) with software control taken
/// through 0x8071. Everything here lives in the keyboard's RAM, not its flash. A keyboard without
/// these features is left to OpenRGB.
pub struct Keyboard { dev: Option<(Hidpp, u8, u8)>, columns: Vec<Vec<u8>>, info: Arc<Mutex<Info>> }
impl Keyboard {
    pub fn new(info: Arc<Mutex<Info>>) -> Keyboard { Keyboard { dev: None, columns: key_columns(), info } }
    pub fn info() -> Info { Info::new("keyboard", "Logitech keyboard", (0..=LAST).map(|i| 0.1 + 0.5 * (i as f64 / LAST as f64)).collect(), 80, 5000) }
}
impl Device for Keyboard {
    fn connect(&mut self) -> Res<()> {
        let found = find(is_keyboard)?;
        let dev = Hidpp { hid: open(&found)?, index: 0xff };
        let features = dev.feature(0x8071).and_then(|e| Ok((e, dev.feature(0x8081)?)));
        if features.as_ref().is_err_and(|e| e.starts_with(LACKS)) { leave(&found); }
        let (effects, keys) = features?;
        take(&found);
        if let Some(name) = dev.name() { lock(&self.info).name = name; }
        dev.request(effects, 5, &[1, 3, 5])?; // stop the onboard effect
        self.dev = Some((dev, effects, keys));
        Ok(())
    }

    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let (dev, _, keys) = self.dev.as_ref().ok_or(NOT_HERE)?;
        // Group keys sharing a colour: one packet sets up to 13 keys.
        let mut groups: Vec<([u8; 3], Vec<u8>)> = Vec::new();
        for (rgb, ids) in colors.iter().map(bytes).zip(&self.columns) {
            match groups.iter_mut().find(|g| g.0 == rgb) { Some(g) => g.1.extend(ids), None => groups.push((rgb, ids.clone())) }
        }
        for (rgb, ids) in groups {
            for part in ids.chunks(13) {
                let mut params = [part[0]; 16];
                params[..3].copy_from_slice(&rgb);
                params[3..3 + part.len()].copy_from_slice(part);
                dev.send(*keys, 6, &params)?;
            }
        }
        dev.request(*keys, 7, &[]).map(|_| ()) // show the frame, and confirm it arrived
    }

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
pub struct Mouse { link: Mutex<Option<MouseLink>>, pub wanted: Mutex<Option<i64>>, pub info: Arc<Mutex<Info>> }
impl Mouse {
    pub fn new(wanted: Option<i64>) -> Mouse {
        Mouse { link: Mutex::default(), wanted: Mutex::new(wanted), info: Arc::new(Mutex::new(Info::new("mouse", "Logitech mouse", vec![0.75], 250, 30000))) } // slower than the rest, to spare the battery
    }
    pub fn connected(&self) -> bool { lock(&self.link).is_some() }

    /// The first mouse that answers. A receiver can have more than one device, and a keyboard has no DPI.
    fn reach() -> Res<(Hidpp, u8)> {
        let mut why = NOT_HERE.to_string();
        for found in all()?.iter().filter(|d| is_mouse(d)) {
            let places: &[u8] = match found.product_id() { 0xc52b | 0xc548 => &[1, 2, 3, 4, 5, 6], 0xc500..=0xc5ff => &[1, 2], _ => &[0xff] };
            for index in places {
                let Ok(hid) = open(found) else { continue };
                let dev = Hidpp { hid, index: *index };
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
        Ok(answer)
    }
}
impl Device for Arc<Mouse> {
    fn connect(&mut self) -> Res<()> {
        let (dev, sensor) = Mouse::reach()?;
        let power = [0x1001, 0x1004, 0x1000].into_iter().find_map(|kind| dev.feature(kind).ok().map(|at| (kind, at)));
        let effects = match dev.feature(0x8070) {
            Ok(at) => {
                let zones = dev.request(at, 0, &[])?[0].clamp(1, 4);
                dev.request(at, 8, &[1, 1])?; // take software control
                Some((at, zones))
            }
            Err(_) => None,
        };
        {
            let mut info = lock(&self.info);
            info.positions = if effects.is_some() { vec![0.75] } else { Vec::new() }; // without a light it is no part of the lights
            if let Some(name) = dev.name() { info.name = name; }
        }
        let range = range_from(&dev.request(sensor, 1, &[0])?).ok_or("The mouse gave no DPI range")?;
        let link = MouseLink { dev, effects, power, sensor, range };
        if let Some(dpi) = *lock(&self.wanted) { link.write_dpi(dpi)?; }
        *lock(&self.link) = Some(link);
        Ok(())
    }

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
    fn close(&mut self) { *lock(&self.link) = None; }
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
