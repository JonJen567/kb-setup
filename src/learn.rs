//! The learn helper: makes a device file by watching what the maker's own program sends to the device.
//! USBPcap (free, from desowin.org) records the USB traffic, with one Windows prompt for administrator rights. The user
//! sets red, green, blue and white in the maker's program (or three DPI values), and the bytes that changed with them
//! become the parts of the messages. Nothing is guessed: KB.Setup only ever sends back what the maker's program sent,
//! with the colour or DPI put in. Then it tries the result, and asks whether the device shows it.
use crate::devfile::{self, build, open_for, send_to, File, Kind, Message, Part, MESSAGES as MOST};
use crate::util::{lock, now, sleep, spawn, text, ticks, usb_text, wide, Res};
use hidapi::HidDevice;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

// ---- Reading a recording ----

/// One message to a device, as hidapi takes it: the first byte is the report id, 0 when the device has none.
#[derive(Clone, Debug, PartialEq)]
pub struct Sent { pub at: u64, pub device: (u16, u16), pub kind: Kind, pub bytes: Vec<u8> }

fn u16_at(b: &[u8], at: usize) -> u16 { u16::from_le_bytes([b[at], b[at + 1]]) }
fn u32_at(b: &[u8], at: usize) -> u32 { u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) }

/// The messages to devices in a USBPcap file, and the vendor and product ids of the devices, by bus and address.
pub fn read_pcap(file: &[u8], ids: &mut Vec<((u16, u16), (u16, u16))>) -> Vec<Sent> {
    let mut out = Vec::new();
    if file.len() < 24 || u32_at(file, 0) != 0xa1b2c3d4 || u32_at(file, 20) != 249 { return out; }
    let mut pending: Vec<(u64, [u8; 8])> = Vec::new(); // control transfers on their way, by IRP
    let mut p = 24;
    while p + 16 <= file.len() {
        let (secs, micros, size) = (u32_at(file, p) as u64, u32_at(file, p + 4) as u64, u32_at(file, p + 8) as usize);
        let Some(pk) = file.get(p + 16..p + 16 + size) else { break };
        p += 16 + size;
        if pk.len() < 27 { continue; }
        let header = u16_at(pk, 0) as usize;
        let irp = u64::from_le_bytes(pk[2..10].try_into().unwrap());
        let (info, device, endpoint, transfer) = (pk[16], (u16_at(pk, 17), u16_at(pk, 19)), pk[21], pk[22]);
        let data = pk.get(header..).unwrap_or(&[]);
        let at = secs * 1000 + micros / 1000;
        let to_device = info & 1 == 0;
        let mut setting = |setup: [u8; 8], data: &[u8]| {
            if setup[0] != 0x21 || setup[1] != 0x09 || data.is_empty() { return; } // SET_REPORT to an interface
            let kind = match setup[3] { 2 => Kind::Output, 3 => Kind::Feature, _ => return };
            let bytes = if setup[2] == 0 { [&[0u8][..], data].concat() } else { data.to_vec() };
            out.push(Sent { at, device, kind, bytes });
        };
        match transfer {
            1 if endpoint & 0x80 == 0 && to_device && !data.is_empty() => out.push(Sent { at, device, kind: Kind::Output, bytes: data.to_vec() }),
            2 if header >= 28 && pk.len() >= 28 => match pk[27] {
                0 if data.len() >= 8 => {
                    let setup: [u8; 8] = data[..8].try_into().unwrap();
                    if data.len() > 8 { setting(setup, &data[8..]); } else { pending.push((irp, setup)); }
                    if pending.len() > 64 { pending.remove(0); }
                }
                stage => if let Some(i) = pending.iter().position(|(id, _)| *id == irp) {
                    let setup = pending[i].1;
                    if stage == 1 && to_device { setting(setup, data); pending.remove(i); }
                    else if !to_device {
                        if setup[0] == 0x80 && setup[1] == 6 && setup[3] == 1 && data.len() >= 12 && !ids.iter().any(|(d, _)| *d == device) {
                            ids.push((device, (u16_at(data, 8), u16_at(data, 10))));
                        }
                        pending.remove(i);
                    }
                },
            },
            _ => {}
        }
    }
    out
}

// ---- Finding the parts ----

const LONG: u64 = 500; // ms. What repeats for so long does not stop by itself
const PAUSE: u64 = 400; // ms. What comes after so long is another group

/// The last group of messages: those with no pause of 0.4 s between them. When the program sends the same frames over and over, only
/// the last whole one, and how many ms there are from one to the next when it goes on and on, also with longer pauses between them.
pub fn last_frame(sent: &[&Sent]) -> (Vec<Sent>, Option<u64>) {
    let begins = |end: usize| (1..end).rev().find(|i| sent[*i].at.saturating_sub(sent[i - 1].at) >= PAUSE).unwrap_or(0);
    let same = |a: &Sent, b: &Sent| a.kind == b.kind && a.bytes == b.bytes;
    let (mut start, mut end) = (begins(sent.len()), sent.len());
    // The step ended while a frame was on its way: the group before it has the whole of it.
    let before = begins(start);
    if end - start < start - before && (start..end).all(|i| same(sent[i], sent[before + i - start])) { (start, end) = (before, start); }
    let burst = &sent[start..end];
    let n = burst.len();
    // How long it usually took from one to the next, when the frame from `at` on had come again and again right before it.
    let often = |at: usize, length: usize| {
        let times = (1..=at / length.max(1)).take_while(|t| (0..length).all(|i| same(sent[at + i], sent[at - t * length + i]))).count();
        let mut waits: Vec<u64> = (0..times).map(|t| sent[at - t * length].at.saturating_sub(sent[at - (t + 1) * length].at)).collect();
        waits.sort_unstable();
        (waits.iter().sum::<u64>() >= LONG).then(|| waits[(times - 1) / 2])
    };
    let whole = || (burst.iter().map(|s| (*s).clone()).collect(), often(start, n));
    // How far back from the end a frame of each length fits. The true length fits furthest: the messages for two rows of keys are
    // often the same too, but only within one frame.
    let (mut length, mut fits) = (0, 0);
    for l in 1..=(n / 2).min(MOST) {
        let far = (l..n).rev().take_while(|i| same(burst[*i], burst[i - l])).count();
        if far >= l && far > fits { (length, fits) = (l, far); }
    }
    if length == 0 { return whole(); }
    let first = n - length - fits;
    if length == 1 && first > 0 && burst[n - 1].at - burst[first].at < LONG { return whole(); } // the same message for each row, once
    // The recording stops anywhere in a frame. A frame begins after the longest wait, and where no wait is longer, the last messages are one.
    let wait = |i: usize| burst[i].at.saturating_sub(burst[i - 1].at) as f64;
    let waits = |begin: usize| { let all: Vec<f64> = (begin..n).step_by(length).filter(|i| *i > first).map(wait).collect(); all.iter().sum::<f64>() / all.len() as f64 };
    let mut begin = first + fits % length;
    for b in first..first + length { if waits(b) > waits(begin) { begin = b; } }
    let last = begin + ((n - begin) / length - 1) * length;
    (burst[last..last + length].iter().map(|s| (*s).clone()).collect(), often(start + last, length))
}

/// The checksum that makes this byte in each step, over the bytes before it.
fn checksum(steps: &[&[u8]], i: usize) -> Option<Part> {
    for from in 0..i {
        let sum = |b: &[u8]| b[from..i].iter().fold(0u8, |s, x| s.wrapping_add(*x));
        let xor = |b: &[u8]| b[from..i].iter().fold(0u8, |s, x| s ^ x);
        if steps.iter().all(|b| b[i] == sum(b)) { return Some(Part::Sum(from)); }
        if steps.iter().all(|b| b[i] == 0u8.wrapping_sub(sum(b))) { return Some(Part::Neg(from)); }
        if steps.iter().all(|b| b[i] == xor(b)) { return Some(Part::Xor(from)); }
    }
    None
}

fn frames(sent: &[Sent], device: (u16, u16), marks: &[u64]) -> Vec<(Vec<Sent>, Option<u64>)> {
    marks.windows(2).map(|w| {
        let here: Vec<&Sent> = sent.iter().filter(|s| s.device == device && s.at >= w[0] && s.at < w[1]).collect();
        last_frame(&here)
    }).collect()
}
/// How often the program sent the same colours again, when it did so in most of the steps. The device may go back to its own effect without it.
pub fn again(sent: &[Sent], device: (u16, u16), marks: &[u64]) -> Option<u64> {
    let all = frames(sent, device, marks);
    let found: Vec<u64> = all.iter().filter_map(|(_, again)| *again).collect();
    if found.len() * 2 > all.len() { found.into_iter().min() } else { None }
}
const NOTHING: &str = "Nothing was sent to a device while you made the changes. Was it done in the maker's program?";
const UNLIKE: &str = "Something was sent in every step, but not in a way the helper can compare. Try again: change only what each step asks for, and wait two seconds before Done";
/// For each step, the device's last messages; all steps must have the same kinds and lengths of messages.
fn aligned(sent: &[Sent], device: (u16, u16), marks: &[u64]) -> Res<Vec<Vec<Sent>>> {
    let steps: Vec<Vec<Sent>> = frames(sent, device, marks).into_iter().map(|(frame, _)| frame).collect();
    if steps.is_empty() || steps.iter().any(Vec::is_empty) { return Err(NOTHING.into()); }
    let first = &steps[0];
    let alike = first.len() <= MOST && steps.iter().all(|s| s.len() == first.len() && s.iter().zip(first).all(|(a, b)| a.kind == b.kind && a.bytes.len() == b.bytes.len()));
    if alike { Ok(steps) } else { Err(UNLIKE.into()) }
}

/// What one byte is, given its value in each step: fixed, a colour, a DPI or a checksum.
type Explain<'a> = &'a dyn Fn(&[u8]) -> Option<Part>;

fn parts_of(steps: &[Vec<Sent>], explain: Explain) -> Res<Vec<Message>> {
    let mut messages = Vec::new();
    for j in 0..steps[0].len() {
        let all: Vec<&[u8]> = steps.iter().map(|s| s[j].bytes.as_slice()).collect();
        let mut parts = Vec::new();
        for i in 0..all[0].len() {
            let values: Vec<u8> = all.iter().map(|b| b[i]).collect();
            let part = if values.iter().all(|v| *v == values[0]) { Part::Byte(values[0]) }
                else if let Some(p) = explain(&values) { p }
                else if let Some(p) = checksum(&all, i) { p }
                else { return Err("A byte changed in a way the helper does not understand, so this device cannot be learned yet".into()); };
            parts.push(part);
        }
        messages.push(Message { kind: steps[0][j].kind, parts });
    }
    Ok(messages)
}

#[cfg_attr(not(test), allow(dead_code))]
pub const COLOURS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]];

/// Lights from four steps: red, green, blue and white. Each colour byte gets the number of its light, counted for each
/// colour on its own, so that both red-green-blue for each light and all reds, then all greens, then all blues work.
pub fn learn_colour(steps: &[Vec<Sent>]) -> Res<(Vec<Message>, u8)> {
    let top = Mutex::new(0u8);
    let explain = |v: &[u8]| -> Option<Part> {
        let m = v[3];
        if m == 0 { return None; }
        let mut t = lock(&top);
        if *t != 0 && *t != m { return None; }
        let p = match (v[0] == m, v[1] == m, v[2] == m, v[0] | v[1] | v[2] == m) {
            (true, false, false, _) if v[1] == 0 && v[2] == 0 => Part::Red(0),
            (false, true, false, _) if v[0] == 0 && v[2] == 0 => Part::Green(0),
            (false, false, true, _) if v[0] == 0 && v[1] == 0 => Part::Blue(0),
            _ => return None,
        };
        *t = m;
        Some(p)
    };
    let mut messages = parts_of(steps, &explain)?;
    let (mut r, mut g, mut b) = (0, 0, 0);
    for p in messages.iter_mut().flat_map(|m| m.parts.iter_mut()) {
        match p { Part::Red(s) => { *s = r; r += 1; } Part::Green(s) => { *s = g; g += 1; } Part::Blue(s) => { *s = b; b += 1; } _ => {} }
    }
    if r == 0 { return Err("The colour was not found in what the program sent".into()); }
    if r != g || g != b { return Err("The colours did not come in sets of red, green and blue".into()); }
    let max = *lock(&top);
    Ok((messages, max))
}

/// DPI from three steps, with the DPI that was set in each.
pub fn learn_dpi(steps: &[Vec<Sent>], dpis: &[i64]) -> Res<Vec<Message>> {
    let explain = |v: &[u8]| -> Option<Part> {
        for unit in [1, 10, 25, 50, 100] {
            if dpis.iter().any(|d| d % unit != 0) { continue; }
            let value = |d: &i64| d / unit;
            if dpis.iter().zip(v).all(|(d, b)| (value(d) & 0xff) as u8 == *b && value(d) <= 0xffff) { return Some(Part::Dpi { unit, high: false }); }
            if dpis.iter().zip(v).all(|(d, b)| (value(d) >> 8) as u8 == *b && value(d) <= 0xffff) { return Some(Part::Dpi { unit, high: true }); }
        }
        None
    };
    let messages = parts_of(steps, &explain)?;
    if !messages.iter().flat_map(|m| &m.parts).any(|p| matches!(p, Part::Dpi { .. })) { return Err("The DPI was not found in what the program sent".into()); }
    Ok(messages)
}

/// The device whose messages follow the steps, out of everything recorded.
pub fn find(sent: &[Sent], marks: &[u64], learn: &dyn Fn(&[Vec<Sent>]) -> Res<Vec<Message>>) -> Res<((u16, u16), Vec<Message>)> {
    let mut devices: Vec<(u16, u16)> = sent.iter().map(|s| s.device).collect();
    devices.sort();
    devices.dedup();
    let mut why = NOTHING.to_string();
    let mut best: Option<((u16, u16), Vec<Message>, usize)> = None;
    for d in devices {
        let steps = match aligned(sent, d, marks) { Ok(steps) => steps, Err(e) => { if why == NOTHING { why = e; } continue; } };
        match learn(&steps) {
            Ok(messages) => {
                let found = messages.iter().flat_map(|m| &m.parts).filter(|p| !matches!(p, Part::Byte(_))).count();
                if best.as_ref().is_none_or(|b| found > b.2) { best = Some((d, messages, found)); }
            }
            Err(e) => why = e,
        }
    }
    best.map(|(d, m, _)| (d, m)).ok_or(why)
}

/// Only the messages that carry the colour or DPI: less to send, if the device takes it.
pub fn changing(messages: &[Message]) -> Vec<Message> { messages.iter().filter(|m| m.parts.iter().any(|p| !matches!(p, Part::Byte(_)))).cloned().collect() }

// ---- The steps on the page ----

const HUBS: usize = 12; // a PC has two to six
const RECORDS: u64 = 600_000; // ms for all steps. The recording itself goes on for a minute more, see `recording`
const LARGEST: u64 = if cfg!(test) { 1_000_000 } else { 500_000_000 }; // bytes of the whole recording. Lights take a few million, but a camera on USB fills that in seconds
const TOO_LARGE: &str = "The recording got too large. Something else on USB sends a lot, such as a camera, a microphone or a disk. Unplug it, or close what uses it, and start again";
const TEST: [u8; 3] = [160, 0, 255]; // purple: none of the colours that were set

#[derive(Default)]
struct Learning {
    phase: &'static str, what: String, folder: PathBuf, recorded: PathBuf, marks: Vec<u64>, dpis: Vec<i64>, why: String,
    file: Option<File>, tries: Vec<Vec<Message>>, tried: usize, hid: Option<HidDevice>,
    slot: usize, // while keys are mapped
    began: u64, // when the first step did. `marks` are by the clock of Windows, as the recording is, and this and `touched` by one that nobody sets
    touched: u64, // when someone last pressed something here
    usb: Option<(u16, u16)>, // only this one is learned, and the lights leave it alone meanwhile
    shown: u32, // the number of what is lit now, for `keep_lit`
}
impl Learning {
    /// The one keyboard that is being learned now, until it is done or has failed.
    fn learning(&self) -> Option<(u16, u16)> { self.usb.filter(|_| !["failed", "saved", "mapped"].contains(&self.phase)) }

    /// Why it ends by itself now (by `ticks`), if it does. What works already waits for its name for as long as it takes, unless a keyboard is dark meanwhile.
    fn over(&self, now: u64) -> Option<&'static str> {
        if self.phase == "step" && now.saturating_sub(self.began) > RECORDS { return Some("The recording stops after ten minutes, and the steps were not done by then. Start again"); }
        let waits = self.learning().is_some() || !["failed", "saved", "mapped", "mapping", "stored", "ready"].contains(&self.phase);
        (waits && now.saturating_sub(self.touched) > 900_000).then_some("Nothing was pressed for fifteen minutes, so the helper stopped")
    }
}
static NOW: Mutex<Option<Learning>> = Mutex::new(None);

/// Where the installer of USBPcap puts it: a folder where only administrators can write, on whichever drive that is.
fn usbpcap() -> Option<PathBuf> { crate::win::known_folder("ProgramFiles").map(|p| p.join("USBPcap\\USBPcapCMD.exe")).filter(|p| p.exists()) }

pub fn status() -> Value {
    let l = lock(&NOW);
    let Some(l) = l.as_ref() else { return json!({ "phase": "idle", "usbpcap": usbpcap().is_some() }) };
    let f = l.file.as_ref();
    json!({ "phase": l.phase, "what": l.what, "step": l.marks.len().saturating_sub(1), "steps": if l.what == "dpi" { 3 } else { 4 }, "why": l.why,
        "name": f.map(|f| f.name.clone()), "kind": f.map(|f| f.kind.clone()), "lights": f.map(File::lights), "id": f.map(File::id), "slot": l.slot, "dpis": l.dpis })
}

/// Does something with what is being learned, unless another one was begun meanwhile. Each has a folder of its own.
fn of<T>(folder: &Path, with: impl FnOnce(&mut Learning) -> T) -> Option<T> { lock(&NOW).as_mut().filter(|l| l.folder == folder).map(with) }
fn fail(folder: &Path, why: &str) { of(folder, |l| (l.phase, l.why, l.hid) = ("failed", why.into(), None)); }

/// What runs with administrator rights, as one line for cmd.exe. Other programs of the same person must not be able to change what it
/// does, so it uses only Windows' own small programs, each by its full path. None of them is a .NET program: .NET (and so PowerShell)
/// takes orders from that person's environment and registry before the first line of a script runs. It also starts no second cmd.exe, as
/// a pipe or "for" with a command would, because that one reads the person's own settings.
/// The line never lies in a file. It writes only in `folder`, which it makes itself in Program Files, where from the first moment only
/// administrators can write; then this person and administrators are the only ones who can read it.
/// Of the folder `watch`, which anyone could change, it uses nothing but whether it and the file "go" in it are there.
/// Without "go" it stops recording, and without the folder it takes the recording away.
pub fn recording(system: &str, usbpcap: &str, watch: &str, folder: &str, sid: &str) -> String {
    let tool = |name: &str| format!("\"{system}\\{name}.exe\"");
    let (icacls, wait) = (tool("icacls"), format!("{} -n 2 127.0.0.1>nul", tool("ping")));
    let end = format!("{} /f /im \"{}\">nul", tool("taskkill"), usbpcap.rsplit('\\').next().unwrap_or(usbpcap));
    // A line for each hub is: interface {value=\\.\USBPcap1}{display=USBPcap1}
    let hub = |n: usize| format!("{} /c:\"USBPcap{n}}}\" \"{folder}\\all.txt\">nul&&start \"\" /b \"{usbpcap}\" -d \\\\.\\USBPcap{n} -o \"{folder}\\USBPcap{n}.pcap\" -A --inject-descriptors", tool("findstr"));
    let inside = [
        format!("\"{usbpcap}\" --extcap-interfaces>\"{folder}\\all.txt\""),
        (1..=HUBS).map(hub).collect::<Vec<_>>().join("&"),
        format!("type nul>\"{folder}\\started\""),
        // Once a second, for eleven minutes at most. The only % in the whole line is here: between two of them cmd.exe would put in what
        // an environment variable says, and it does that before anything in the line runs.
        format!("(for /l %t in (1,1,660) do @if exist \"{watch}\\go\" ({wait}) else if not exist \"{folder}\\stopped\" ({end}&type nul>\"{folder}\\stopped\") else if exist \"{watch}\\\" {wait})"),
        end.clone(),
    ].join("&");
    format!("md \"{folder}\"&&({icacls} \"{folder}\" /setowner \"*S-1-5-32-544\">nul&&{icacls} \"{folder}\" /inheritance:r /grant:r \"*S-1-5-18:(OI)(CI)F\" \"*{sid}:(OI)(CI)RX\" \"*S-1-5-32-544:(OI)(CI)F\">nul&&({inside})&rd /s /q \"{folder}\")")
}
/// What cmd.exe is given to run a script. Any program of the same person can set environment variables, and what is started with
/// administrator rights may get them too: the ones that say where Windows and its programs are, are set again first.
/// /d, /e:on and /v:off: it does not read the person's own settings for it either.
pub fn cmd_arguments(system: &str, script: &str) -> String {
    let windows = system.rsplit_once('\\').map_or(system, |(folder, _)| folder);
    let drive = windows.split('\\').next().unwrap_or(windows);
    format!("/d /e:on /v:off /s /c \"set ComSpec={system}\\cmd.exe&set SystemRoot={windows}&set windir={windows}&set SystemDrive={drive}&set PATH={system}&set PATHEXT=.COM;.EXE&{script}\"")
}

/// The recording needs administrator rights, so it is started through Windows' prompt.
fn strange(path: &str) -> bool { path.contains(['"', '%']) } // both mean something to cmd.exe, also inside quotes
fn record(usbpcap: &Path, watch: &Path, folder: &Path) -> Res<()> {
    let (usbpcap, watch, folder) = (usbpcap.display().to_string(), watch.display().to_string(), folder.display().to_string());
    if [&usbpcap, &watch, &folder].iter().any(|path| strange(path)) { return Err("The folder for temporary files or for programs has a strange name".into()); }
    let system = crate::win::system_folder().ok_or("Windows did not say where it is")?;
    let script = recording(&system, &usbpcap, &watch, &folder, &crate::win::my_sid().ok_or("Windows did not say who is signed in")?);
    use windows::{core::PCWSTR, Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_HIDE}};
    let (verb, exe, args, from) = (wide("runas"), wide(&format!("{system}\\cmd.exe")), wide(&cmd_arguments(&system, &script)), wide(&system));
    let done = unsafe { ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(exe.as_ptr()), PCWSTR(args.as_ptr()), PCWSTR(from.as_ptr()), SW_HIDE) };
    if done.0 as usize <= 32 { return Err("Windows did not start the recording. It needs a yes in the prompt that asks for administrator rights".into()); }
    Ok(())
}
fn start(what: &str, usb: Option<(u16, u16)>) -> Res<()> {
    let usbpcap = usbpcap().ok_or("USBPcap is not installed")?;
    if let Some((vid, pid)) = usb {
        // KB.Setup takes it from the OpenRGB it started itself, but cannot do that with another one.
        let a = crate::app::app();
        if a.openrgb.connected() && a.rgb_program.snapshot()["running"] != true && crate::devices::seen_by_openrgb(&usb_text(vid, pid)) {
            return Err("Close OpenRGB first, also by the clock. It sends this keyboard its own colours all the time".into());
        }
    }
    // All recordings are stopped by the name of the program, so another program's recording must not be going on.
    if crate::win::running_programs().iter().any(|(_, name)| name.eq_ignore_ascii_case("USBPcapCMD.exe")) { return Err("USBPcap is already recording for another program. Close that one first, or wait a minute".into()); }
    stop();
    let chance: String = crate::util::random(8).iter().map(|b| format!("{b:02x}")).collect();
    let folder = std::env::temp_dir().join(format!("KB.Setup learning {chance}"));
    let recorded = crate::win::known_folder("ProgramFiles").ok_or("Windows did not say where programs are")?.join(format!("KB.Setup recording {chance}"));
    std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(folder.join("go"), "")).map_err(text)?;
    if let Err(e) = record(&usbpcap, &folder, &recorded) { let _ = std::fs::remove_dir_all(&folder); return Err(e); }
    *lock(&NOW) = Some(Learning { phase: "starting", what: what.into(), folder: folder.clone(), touched: ticks(), usb, ..Default::default() });
    if let Some((vid, pid)) = usb { crate::hyperx::let_go(&crate::app::app().engine, vid, pid); } // or its own colours would be learned
    spawn(move || {
        let waits = || of(&folder, |l| l.phase == "starting") == Some(true);
        for _ in 0..240 { // a minute for the prompt
            if recorded.join("started").exists() {
                sleep(1500); // until the recording has really begun
                of(&folder, |l| if l.phase == "starting" { (l.recorded, l.began, l.phase) = (recorded, ticks(), "step"); l.marks.push(now()); });
                return;
            }
            if !waits() { return; }
            sleep(250);
        }
        let _ = std::fs::remove_dir_all(&folder);
        fail(&folder, "The recording did not start. Was the Windows prompt answered with yes?");
    });
    Ok(())
}

/// A step is done: what the user set is now on the device. After the last one, the recording is read.
fn done(dpi: Option<i64>) -> Res<()> {
    let mut l = lock(&NOW);
    let l = l.as_mut().filter(|l| l.phase == "step").ok_or("Nothing is being learned")?;
    if l.what == "dpi" { l.dpis.push(dpi.filter(|d| (50..=100_000).contains(d)).ok_or("Type the DPI you set")?); }
    l.marks.push(now());
    let last = l.marks.len() - 1 == if l.what == "dpi" { 3 } else { 4 };
    if !last { return Ok(()); }
    l.phase = "working";
    let (folder, recorded, marks, what, dpis, usb) = (l.folder.clone(), l.recorded.clone(), l.marks.clone(), l.what.clone(), l.dpis.clone(), l.usb);
    spawn(move || match finish(&folder, &recorded, &marks, &what, &dpis, usb) {
        Ok((file, tries)) => { of(&folder, |l| (l.file, l.tries, l.phase) = (Some(file), tries, "close")); }
        Err(e) => fail(&folder, &e),
    });
    Ok(())
}

/// How many bytes were recorded so far. A folder that lists its files knows their size only from the last time each was closed, so each is asked.
fn size_of(recorded: &Path) -> u64 {
    std::fs::read_dir(recorded).into_iter().flatten().flatten().filter_map(|e| std::fs::metadata(e.path()).ok()).map(|m| m.len()).sum()
}

/// Everything recorded, and which device is which. The recording is taken away as soon as it is read, also when that fails.
fn read_recording(folder: &Path, recorded: &Path) -> Res<(Vec<Sent>, Vec<((u16, u16), (u16, u16))>)> {
    let _ = std::fs::remove_file(folder.join("go"));
    for _ in 0..40 { if recorded.join("stopped").exists() { break; } sleep(250); }
    if size_of(recorded) > LARGEST { return Err(TOO_LARGE.into()); }
    let (mut sent, mut ids) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(recorded).map_err(text)?.flatten() {
        if entry.path().extension().is_some_and(|e| e == "pcap") {
            // Each root hub is recorded on its own, and its devices have their own numbers: the hub number is kept apart.
            let hub: u16 = entry.file_name().to_string_lossy().trim_start_matches("USBPcap").trim_end_matches(".pcap").parse().unwrap_or(0);
            let mut here_ids = Vec::new();
            let bytes = std::fs::read(entry.path()).map_err(text)?;
            sent.extend(read_pcap(&bytes, &mut here_ids).into_iter().map(|mut s| { s.device.0 = hub; s }));
            ids.extend(here_ids.into_iter().map(|((_, a), id)| ((hub, a), id)));
        }
    }
    Ok((sent, ids))
}

/// Only what went to this device.
pub fn only(sent: &mut Vec<Sent>, ids: &[((u16, u16), (u16, u16))], usb: (u16, u16)) -> Res<()> {
    if !ids.iter().any(|(_, id)| *id == usb) { return Err("The recording does not have this keyboard. Plug it straight into the PC, and try again".into()); }
    sent.retain(|s| ids.iter().any(|(device, id)| *device == s.device && *id == usb));
    if sent.is_empty() { return Err("Nothing was sent to this keyboard while you made the changes. Does its maker's program show it?".into()); }
    Ok(())
}

fn finish(folder: &Path, recorded: &Path, marks: &[u64], what: &str, dpis: &[i64], usb: Option<(u16, u16)>) -> Res<(File, Vec<Vec<Message>>)> {
    sleep(1500);
    let read = read_recording(folder, recorded);
    let _ = std::fs::remove_dir_all(folder);
    let (mut sent, ids) = read?;
    if sent.is_empty() { return Err("The recording is empty. If USBPcap was just installed, restart the PC and try again".into()); }
    if let Some(usb) = usb { only(&mut sent, &ids, usb)?; }
    sent.sort_by_key(|s| s.at);
    let (device, messages) = if what == "dpi" { find(&sent, marks, &|s| learn_dpi(s, dpis))? } else { find(&sent, marks, &|s| learn_colour(s).map(|(m, _)| m))? };
    let max = if what == "dpi" { 255 } else { aligned(&sent, device, marks).and_then(|s| learn_colour(&s)).map_or(255, |(_, top)| top) };
    let (vid, pid) = ids.iter().find(|(d, _)| *d == device).map(|(_, id)| *id).ok_or("The helper could not tell which device it was")?;
    let here = crate::devices::list();
    let parts: Vec<_> = here.iter().filter(|d| d.vendor_id() == vid && d.product_id() == pid).collect();
    let name = parts.iter().find_map(|d| d.product_string().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)).unwrap_or("New device".into());
    let kind = if parts.iter().any(|d| d.usage_page() == 1 && d.usage() == 6) { "keyboard" } else if parts.iter().any(|d| d.usage_page() == 1 && d.usage() == 2) { "mouse" } else { "light" };
    // A file for the same device keeps what it had: lights and DPI are learned one at a time.
    let mut file = devfile::files().iter().find(|f| f.vid == vid && f.pid == pid).cloned().unwrap_or(File {
        name: name.chars().take(60).collect(), kind: kind.into(), vid, pid, usage_page: None, usage: None, interface: None,
        colour: Vec::new(), max: 255, again: devfile::AGAIN, keys: Vec::new(), dpi: None, stored: false, checked: false, own: true, kept_as: String::new() });
    let tries = [changing(&messages), messages].into_iter().fold(Vec::new(), |mut all: Vec<Vec<Message>>, t| { if !all.contains(&t) { all.push(t); } all });
    if what == "dpi" {
        let (min, max) = (*dpis.iter().min().unwrap(), *dpis.iter().max().unwrap());
        let step = [50, 100, 10, 1].into_iter().find(|s| dpis.iter().all(|d| (d - min) % s == 0)).unwrap_or(1);
        file.dpi = Some(devfile::DpiSpec { messages: Vec::new(), min, max, step });
    } else {
        file.max = max;
        file.again = again(&sent, device, marks).map_or(devfile::AGAIN, |a| a.clamp(devfile::SOONEST, devfile::AGAIN));
        file.keys = Vec::new();
    }
    Ok((file, tries))
}

/// A message as it was recorded, or with a 0 for a report id in front: interrupt transfers do not say which it needs.
fn with_zero(m: &Message) -> Message { Message { kind: m.kind, parts: [vec![Part::Byte(0)], m.parts.clone()].concat() } }

/// Sends try number `n`: the test colour, or the lowest DPI. Answers whether the device took it.
fn send_try(file: &File, messages: &[Message], dpis: &[i64]) -> Res<(HidDevice, Vec<Message>)> {
    let dpi = dpis.iter().copied().min().unwrap_or(0);
    let colours = vec![TEST; 2000];
    for form in [messages.to_vec(), messages.iter().map(with_zero).collect()] {
        let first = &form[0];
        let Ok(hid) = open_for(file, first, &build(first, &colours, dpi, file.max)) else { continue };
        let mut ok = true;
        for m in &form[1..] { if send_to(&hid, m, &build(m, &colours, dpi, file.max)).is_err() { ok = false; break; } }
        if ok { return Ok((hid, form)); }
    }
    Err("The device did not take the messages".into())
}

/// Sends what is lit now again and again, for a device whose maker's program does so too: without it, the device goes back to its own effect
/// before anyone has seen the colour. It ends by itself when something else is shown.
fn keep_lit(l: &mut Learning) {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let Some(again) = l.file.as_ref().map(File::resend).filter(|a| *a < devfile::AGAIN && l.what != "dpi") else { return };
    let number = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    l.shown = number;
    spawn(move || loop {
        sleep(again);
        let guard = lock(&NOW);
        let Some(l) = guard.as_ref().filter(|l| l.shown == number) else { return };
        let (Some(file), Some(hid)) = (&l.file, &l.hid) else { return };
        let _ = match l.phase {
            "try" => l.tries[l.tried].iter().try_for_each(|m| send_to(hid, m, &build(m, &[TEST], 0, file.max))),
            "mapping" => light_slot(l),
            _ => return,
        };
    });
}

/// While the phase is "trying". A device can take seconds to refuse, so nothing is locked while it is asked: the page wants to know how it goes.
fn next_try(folder: &Path) {
    let next = || of(folder, |l| Some((l.file.clone()?, l.tries.get(l.tried)?.clone(), l.dpis.clone())).filter(|_| l.phase == "trying")).flatten();
    while let Some((file, messages, dpis)) = next() {
        let sent = send_try(&file, &messages, &dpis);
        of(folder, |l| match sent {
            _ if l.phase != "trying" => {}
            Ok((hid, form)) => { l.tries[l.tried] = form; l.hid = Some(hid); l.phase = "try"; keep_lit(l); }
            Err(_) => l.tried += 1,
        });
    }
    if of(folder, |l| l.phase) == Some("trying") { fail(folder, "KB.Setup could not change the device with what was learned. Its maker's program may still be running, or the device speaks in a way the helper cannot learn yet"); }
}

/// Yes or no to the question on the page.
fn answer(yes: bool) -> Res<()> {
    let mut g = lock(&NOW);
    let l = g.as_mut().ok_or("Nothing is being learned")?;
    match (l.phase, yes) {
        ("try", true) => {
            let chosen = l.tries[l.tried].clone();
            let file = l.file.as_mut().unwrap();
            if l.what == "dpi" {
                if let Some(d) = file.dpi.as_mut() { d.messages = chosen; }
                // Back to the DPI in between, as it was.
                if let (Some(hid), Some(spec)) = (&l.hid, &file.dpi) { let mid = l.dpis.get(2).copied().unwrap_or(spec.min); for m in &spec.messages { let _ = send_to(hid, m, &build(m, &[], mid, 255)); } }
                l.hid = None;
                l.phase = "ready";
            } else { file.colour = chosen; l.hid = None; l.phase = "stored"; }
            Ok(())
        }
        ("try", false) => {
            (l.tried, l.hid, l.phase) = (l.tried + 1, None, "trying");
            let folder = l.folder.clone();
            drop(g);
            next_try(&folder);
            Ok(())
        }
        ("stored", yes) => { if let Some(f) = l.file.as_mut() { f.stored = yes; } l.phase = "ready"; Ok(()) }
        _ => Err("There is no question now".into()),
    }
}

fn save(name: &str) -> Res<()> {
    let mut g = lock(&NOW);
    let l = g.as_mut().filter(|l| l.phase == "ready").ok_or("Nothing is ready to be saved")?;
    let mut file = l.file.clone().unwrap();
    let name = name.trim();
    let another = !name.is_empty() && name != file.name;
    if another { file.name = name.chars().take(60).collect(); }
    devfile::save_file(&file, false)?;
    // The newest name counts, also when the device was renamed on the Devices page before.
    if another { crate::app::app().engine.forget_name(&file.id()); crate::app::save(); }
    l.file = Some(file);
    l.phase = "saved";
    Ok(())
}

// ---- Mapping the keys: each light is lit on its own, and the key that is pressed says which it is ----

fn light_slot(l: &Learning) -> Res<()> {
    let (file, hid) = (l.file.as_ref().unwrap(), l.hid.as_ref().ok_or("Not connected")?);
    let mut frame = vec![[0u8; 3]; file.lights()];
    if let Some(c) = frame.get_mut(l.slot) { *c = [255, 255, 255]; }
    for m in &file.colour { send_to(hid, m, &build(m, &frame, 0, file.max))?; }
    Ok(())
}

fn map(id: &str) -> Res<()> {
    let mut file = devfile::file_of(id)?;
    if file.lights() < 2 { return Err("This device has one light only".into()); }
    stop();
    crate::app::app().engine.remove(id); // it gets no frames from the lights while this runs
    file.keys = vec![None; file.lights()];
    let first = file.colour.first().ok_or("No messages")?.clone();
    let hid = open_for(&file, &first, &build(&first, &[], 0, file.max))?;
    let l = Learning { phase: "mapping", what: "keys".into(), file: Some(file), hid: Some(hid), touched: ticks(), ..Default::default() };
    light_slot(&l)?;
    keep_lit(lock(&NOW).insert(l));
    Ok(())
}

/// The key for the light that is lit: a key's name, "none" when nothing lit up, or "light" for a light that is no key.
fn key(code: &str) -> Res<()> {
    let mut g = lock(&NOW);
    let l = g.as_mut().filter(|l| l.phase == "mapping").ok_or("No keys are being mapped")?;
    l.touched = ticks();
    let code = code.trim();
    if code.is_empty() || code.len() > 30 || !code.chars().all(|c| c.is_ascii_alphanumeric()) { return Err("Unknown key".into()); }
    let file = l.file.as_mut().unwrap();
    let slot = l.slot;
    if code != "none" {
        for k in file.keys.iter_mut() { if k.as_deref() == Some(code) && code != "light" { *k = None; } } // one light for each key
        file.keys[slot] = Some(code.into());
    }
    l.slot += 1;
    if l.slot >= file.lights() { return end_mapping(l); }
    light_slot(l)
}

fn end_mapping(l: &mut Learning) -> Res<()> {
    let file = l.file.as_ref().unwrap();
    l.hid = None;
    devfile::save_file(file, file.checked)?;
    l.phase = "mapped";
    Ok(())
}

/// Stops whatever is going on, and the recording too.
pub fn stop() {
    let old = lock(&NOW).take();
    if let Some(l) = old {
        if !l.folder.as_os_str().is_empty() { let _ = std::fs::remove_dir_all(&l.folder); }
    }
}

pub fn act(body: &Value) -> Res<()> {
    let words = |k: &str| body[k].as_str().unwrap_or("").to_string();
    if let Some(l) = lock(&NOW).as_mut() { l.touched = ticks(); }
    match words("do").as_str() {
        "start" => {
            let id = |k: &str| u16::from_str_radix(&words(k), 16).ok();
            start(if words("what") == "dpi" { "dpi" } else { "lights" }, id("vid").zip(id("pid")).filter(|(vid, pid)| crate::hyperx::known(*vid, *pid).is_some()))
        }
        "done" => done(crate::state::whole(&body["dpi"])),
        "closed" => {
            if let Some(l) = lock(&NOW).as_mut().filter(|l| l.phase == "close") { l.phase = "trying"; let folder = l.folder.clone(); spawn(move || next_try(&folder)); }
            Ok(())
        }
        "answer" => answer(body["yes"] == true),
        "save" => save(&words("name")),
        "map" => map(&words("id")),
        "key" => key(&words("code")),
        "finish" => { let mut g = lock(&NOW); match g.as_mut().filter(|l| l.phase == "mapping") { Some(l) => end_mapping(l), None => Ok(()) } }
        "stop" => { stop(); Ok(()) }
        _ => Err("Unknown step".into()),
    }
}

/// Ends what someone walked away from, so that the device gets its light back. What was mapped is kept.
pub fn tidy() {
    let mut g = lock(&NOW);
    let Some(l) = g.as_mut() else { return };
    if l.phase == "mapping" && ticks().saturating_sub(l.touched) > 300_000 { let _ = end_mapping(l); }
    if let Some(why) = l.over(ticks()).or_else(|| (l.phase == "step" && size_of(&l.recorded) > LARGEST).then_some(TOO_LARGE)) {
        let _ = std::fs::remove_dir_all(&l.folder);
        (l.phase, l.why, l.hid) = ("failed", why.into(), None);
    }
}

/// Whether this device's keys are being mapped, or it is being learned, so that the lights leave it alone.
pub fn busy_with(id: &str) -> bool {
    lock(&NOW).as_ref().is_some_and(|l| l.phase == "mapping" && l.file.as_ref().is_some_and(|f| f.id() == id) || l.learning().is_some_and(|(vid, pid)| devfile::id_of(vid, pid) == id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_ends_what_nobody_goes_on_with() {
        let at = |phase, usb| Learning { phase, usb, began: 1000, touched: 1000, ..Default::default() };
        let (minute, hyperx) = (60_000, Some((0x0951, 0x16e6)));
        // The recording has an end, also for someone who presses something all the time.
        assert!(at("step", None).over(1000 + 10 * minute).is_none());
        let slow = Learning { touched: 1000 + 10 * minute, ..at("step", None) };
        assert!(slow.over(1001 + 10 * minute).unwrap().contains("ten minutes"));
        assert!(RECORDS + 30_000 < 660_000, "before the recording takes itself away");
        // Any device gets its light back, not only a HyperX keyboard.
        for phase in ["close", "try", "trying"] { for usb in [None, hyperx] {
            assert!(at(phase, usb).over(1000 + 15 * minute).is_none() && at(phase, usb).over(1001 + 15 * minute).is_some(), "{phase}");
        } }
        // What works already is not thrown away, but a keyboard that is dark meanwhile goes on.
        for phase in ["stored", "ready"] { assert!(at(phase, None).over(u64::MAX).is_none() && at(phase, hyperx).over(u64::MAX).is_some(), "{phase}"); }
        for phase in ["failed", "saved", "mapped"] { assert!(at(phase, None).over(u64::MAX).is_none() && at(phase, hyperx).over(u64::MAX).is_none(), "{phase}"); }
        assert!(at("mapping", None).over(u64::MAX).is_none(), "it has an end of its own");
    }

    #[test]
    fn a_path_that_cmd_would_change_is_not_used() {
        assert!(!strange(r"C:\Program Files\USBPcap\USBPcapCMD.exe") && !strange(r"D:\Temp\it's & (more)"));
        assert!(strange(r"C:\%PATH%\USBPcapCMD.exe") && strange("C:\\a\"b"));
    }

    /// One test, as there is one helper.
    #[test]
    fn a_recording_ends_by_itself_and_speaks_only_for_itself() {
        let there = std::env::temp_dir().join(format!("kbsetup-test-learning-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&there);
        let begin = |name: &str, marks: usize| {
            let (folder, recorded) = (there.join(name), there.join(format!("{name} recorded")));
            for f in [&folder, &recorded] { std::fs::create_dir_all(f).unwrap(); }
            std::fs::write(recorded.join("stopped"), "").unwrap();
            *lock(&NOW) = Some(Learning { phase: "step", what: "lights".into(), folder, recorded, marks: vec![now(); marks], began: ticks(), touched: ticks(), ..Default::default() });
        };
        let phase = || status()["phase"].clone();

        // The first one ends with nothing in it, but another was begun while it was read.
        begin("one", 4);
        done(None).unwrap();
        assert_eq!(phase(), "working");
        begin("two", 1);
        for _ in 0..50 { if !there.join("one").exists() { break; } sleep(100); }
        sleep(300);
        assert!(!there.join("one").exists() && phase() == "step", "{}", status());
        // An answer to a question that nobody asked.
        assert!(answer(true).is_err() && answer(false).is_err() && phase() == "step");

        // Something else on USB sends a lot: it stops at once, and the recorder sees that its folder has gone.
        tidy();
        assert_eq!(phase(), "step");
        std::fs::write(there.join("two recorded/USBPcap1.pcap"), vec![0; LARGEST as usize + 1]).unwrap();
        tidy();
        assert!(phase() == "failed" && status()["why"] == TOO_LARGE && !there.join("two").exists(), "{}", status());
        // Between two looks it can grow more: then it is not read into memory.
        assert_eq!(read_recording(&there.join("two"), &there.join("two recorded")).err(), Some(TOO_LARGE.to_string()));
        stop();
        std::fs::remove_dir_all(&there).unwrap();
    }
}
