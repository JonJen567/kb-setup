//! Windows' sound volumes: the speaker in use and every program that has sound open.
//! The mixer runs only while the page or a game mode asks for it. Nothing is recorded; it only reads and sets volumes.
use crate::util::{compare, lock, now, sleep, spawn, stem, text, wide, Res};
use crate::win::{description, file_of, icon, use_com};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::{Interface, IUnknown, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};

const QUIET: u64 = 4000; // stop this long after the last question
const ROUND: u64 = 120;
const LOOK: u64 = 1000; // programs and speakers come and go
const WINDOWS: &str = "Windows sounds";

type Win<T> = windows::core::Result<T>;
type Texts = Mutex<HashMap<String, String>>;

fn speakers() -> Win<Vec<IMMDevice>> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let list = all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        (0..list.GetCount()?).map(|i| list.Item(i)).collect()
    }
}

/// The sound streams of one speaker, each with its program file, or "" for Windows' own sounds.
fn streams(speaker: &IMMDevice) -> Win<Vec<(IAudioSessionControl2, String)>> {
    unsafe {
        let list = speaker.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator()?;
        let mut found = Vec::new();
        for i in 0..list.GetCount()? {
            let Ok(session) = list.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
            if session.GetState().map_or(true, |s| s == AudioSessionStateExpired) { continue; }
            let file = if session.IsSystemSoundsSession() == S_OK { Some(String::new()) } else { session.GetProcessId().ok().and_then(file_of) };
            if let Some(file) = file { found.push((session, file)); }
        }
        Ok(found)
    }
}

/// The level meters of the programs whose file is wanted, on every speaker.
pub fn meters(wanted: impl Fn(&str) -> bool) -> Vec<IAudioMeterInformation> {
    speakers().unwrap_or_default().iter().flat_map(|s| streams(s).unwrap_or_default())
        .filter(|(_, file)| wanted(file)).filter_map(|(session, _)| session.cast().ok()).collect()
}
pub fn loudest(meters: &[IAudioMeterInformation]) -> f64 {
    meters.iter().filter_map(|m| unsafe { m.GetPeakValue() }.ok()).fold(0.0, f32::max) as f64
}

unsafe fn take_text(text: PWSTR) -> String {
    let copy = text.to_string().unwrap_or_default();
    CoTaskMemFree(Some(text.0 as *const c_void));
    copy
}
fn name_of(speaker: &IMMDevice) -> String {
    let name = unsafe { speaker.OpenPropertyStore(STGM_READ).and_then(|s| s.GetValue(&PKEY_Device_FriendlyName)) }.map(|v| v.to_string()).unwrap_or_default();
    if name.is_empty() { "Speaker".into() } else { name }
}

/// The real microphones, for the key that mutes them. Only their mute is read and set. Nothing is recorded.
pub struct Microphones;
impl crate::mic::Ears for Microphones {
    fn all(&self) -> Res<Vec<crate::mic::Ear>> {
        let look = || -> Win<Vec<crate::mic::Ear>> {
            unsafe {
                let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let usual: Vec<String> = [eCommunications, eConsole].iter().filter_map(|role| Some(take_text(all.GetDefaultAudioEndpoint(eCapture, *role).ok()?.GetId().ok()?))).collect();
                let list = all.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
                let mut found = Vec::new();
                for i in 0..list.GetCount()? {
                    let device = list.Item(i)?;
                    let id = take_text(device.GetId()?);
                    let Ok(muted) = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).and_then(|v| v.GetMute()) else { continue }; // just unplugged
                    found.push(crate::mic::Ear { muted: muted.as_bool(), usual: usual.contains(&id), id });
                }
                Ok(found)
            }
        };
        look().map_err(text)
    }
    fn mute(&self, id: &str, muted: bool) -> Res<()> {
        let id = wide(id);
        let set = || unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            all.GetDevice(PCWSTR(id.as_ptr()))?.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)?.SetMute(muted, std::ptr::null::<GUID>())
        };
        set().map_err(text)
    }
}

struct Program { id: String, name: String, sessions: Vec<(ISimpleAudioVolume, IAudioMeterInformation)> }

/// Everything that has a volume now.
struct Mixer { programs: Vec<Program>, main: Option<(IAudioEndpointVolume, Option<IAudioMeterInformation>)>, speaker: String, speakers: Vec<(String, String)> }

impl Mixer {
    fn look(names: &Texts, icons: &Texts) -> Win<Mixer> {
        let mut m = Mixer { programs: Vec::new(), main: None, speaker: String::new(), speakers: Vec::new() };
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            if let Ok(device) = all.GetDefaultAudioEndpoint(eRender, eMultimedia) {
                m.speaker = take_text(device.GetId()?);
                m.main = device.Activate(CLSCTX_ALL, None).ok().map(|v| (v, device.Activate(CLSCTX_ALL, None).ok()));
            }
            for device in speakers()? {
                m.speakers.push((take_text(device.GetId()?), name_of(&device)));
                for (session, file) in streams(&device).unwrap_or_default() {
                    let id = if file.is_empty() { WINDOWS } else { stem(&file) };
                    let (Ok(volume), Ok(meter)) = (session.cast(), session.cast()) else { continue };
                    if !m.programs.iter().any(|p| p.id == id) {
                        let name = if file.is_empty() { WINDOWS.into() } else {
                            lock(names).entry(file.clone()).or_insert_with(|| {
                                if let Some(png) = icon(&file) { lock(icons).insert(id.into(), png); } // without one the page shows its first letter
                                description(&file).filter(|n| n.encode_utf16().count() <= 40).unwrap_or_else(|| id.into())
                            }).clone()
                        };
                        m.programs.push(Program { id: id.into(), name, sessions: Vec::new() });
                    }
                    m.programs.iter_mut().find(|p| p.id == id).unwrap().sessions.push((volume, meter));
                }
            }
        }
        m.programs.sort_by(|a, b| compare(&a.name, &b.name));
        Ok(m)
    }

    fn describe(&self) -> Win<Value> {
        let short = |v: f32| (v as f64 * 1000.0).round() / 1000.0;
        unsafe {
            let main = match &self.main {
                None => Value::Null,
                Some((volume, meter)) => json!({ "level": short(volume.GetMasterVolumeLevelScalar()?), "mute": volume.GetMute()?.as_bool(),
                    "peak": short(meter.as_ref().and_then(|m| m.GetPeakValue().ok()).unwrap_or(0.0)) }),
            };
            let programs: Vec<Value> = self.programs.iter().map(|p| {
                let (mut level, mut peak, mut mute) = (0f32, 0f32, true);
                for (volume, meter) in &p.sessions {
                    level = level.max(volume.GetMasterVolume().unwrap_or(0.0));
                    peak = peak.max(meter.GetPeakValue().unwrap_or(0.0));
                    mute &= volume.GetMute().is_ok_and(|m| m.as_bool());
                }
                json!({ "level": short(level), "mute": mute, "peak": short(peak), "id": p.id, "name": p.name })
            }).collect();
            let speakers: Vec<Value> = self.speakers.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect();
            Ok(json!({ "main": main, "programs": programs, "speaker": self.speaker, "speakers": speakers }))
        }
    }

    /// What is gone meanwhile shows in the next description.
    fn apply(&self, wish: &Wish) {
        let none = std::ptr::null::<GUID>();
        unsafe {
            match wish {
                Wish::Level(id, level) => {
                    if let (true, Some((v, _))) = (id.is_empty(), &self.main) { let _ = v.SetMasterVolumeLevelScalar(*level, none); }
                    for v in self.volumes(id) { let _ = v.SetMasterVolume(*level, none); }
                }
                Wish::Mute(id, mute) => {
                    if let (true, Some((v, _))) = (id.is_empty(), &self.main) { let _ = v.SetMute(*mute, none); }
                    for v in self.volumes(id) { let _ = v.SetMute(*mute, none); }
                }
                Wish::Speaker(id) => { let _ = set_speaker(id); }
            }
        }
    }
    fn volumes<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a ISimpleAudioVolume> { self.programs.iter().filter(move |p| p.id == id).flat_map(|p| p.sessions.iter().map(|s| &s.0)) }
}

/// Windows offers no public way to choose the speaker; this is the one its own sound settings use.
unsafe fn set_speaker(id: &str) -> Win<()> {
    const CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const POLICY: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    const SET_DEFAULT: usize = 3 + 10; // after the three every interface has and ten others
    let client: IUnknown = CoCreateInstance(&CLIENT, None, CLSCTX_ALL)?;
    let mut policy = std::ptr::null_mut();
    client.query(&POLICY, &mut policy).ok()?;
    let _release = IUnknown::from_raw(policy);
    let table = *(policy as *const *const usize);
    let set: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT = std::mem::transmute(*table.add(SET_DEFAULT));
    let id = wide(id);
    for role in 0..3 { set(policy, PCWSTR(id.as_ptr()), role).ok()?; }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub enum Wish { Level(String, f32), Mute(String, bool), Speaker(String) }

/// Checks a request. Only programs and speakers the mixer has listed itself are accepted.
pub fn check(wish: &Value, state: &Value) -> Res<Wish> {
    let listed = |list: &str, id: &str| state[list].as_array().is_some_and(|l| l.iter().any(|x| x["id"] == id));
    if let Some(speaker) = wish.get("speaker") {
        return speaker.as_str().filter(|s| listed("speakers", s)).map(|s| Wish::Speaker(s.into())).ok_or_else(|| "That speaker is not connected".into());
    }
    let Some(program) = wish["program"].as_str().filter(|p| p.is_empty() || listed("programs", p)) else { return Err("That program has no sound open any more".into()) };
    if let Some(mute) = wish["mute"].as_bool() { return Ok(Wish::Mute(program.into(), mute)); }
    match wish["level"].as_f64() { Some(l) if (0.0..=1.0).contains(&l) => Ok(Wish::Level(program.into(), l as f32)), _ => Err("Unknown sound setting".into()) }
}

#[derive(Default)]
struct Running { state: Option<Value>, error: Option<String>, asked: u64, send: Option<Sender<Wish>> }

/// names: by file, and icons: by id. Both are kept while the mixer rests, as reading them from the programs is slow.
pub struct Sound { now: Arc<Mutex<Running>>, names: Arc<Texts>, pub icons: Arc<Texts>, mixer: fn(&Mutex<Running>, &Texts, &Texts, &Receiver<Wish>) } // a test gives its own mixer
impl Default for Sound { fn default() -> Sound { Sound { now: Arc::default(), names: Arc::default(), icons: Arc::default(), mixer: run } } }

impl Sound {
    /// Called each time the page asks, which keeps the mixer running.
    pub fn read(&self) -> Value {
        let mut now = lock(&self.now);
        now.asked = crate::util::now();
        if now.send.is_none() {
            let (send, receive) = channel();
            now.send = Some(send);
            let (shared, names, icons, mixer) = (self.now.clone(), self.names.clone(), self.icons.clone(), self.mixer);
            spawn(move || mixer(&shared, &names, &icons, &receive));
        }
        let mut answer = now.state.clone().unwrap_or_else(|| json!({}));
        answer["error"] = json!(now.error);
        answer["icons"] = lock(&self.icons).keys().cloned().collect();
        answer
    }

    /// The current volumes, starting the mixer when it isn't running.
    pub fn ready(&self) -> Res<Value> {
        for _ in 0..80 {
            let state = self.read();
            if state["programs"].is_array() { return Ok(state); }
            sleep(50);
        }
        Err(lock(&self.now).error.clone().unwrap_or_else(|| "The mixer did not answer".into()))
    }

    /// Moving a slider by hand also ends mute, as in Windows.
    pub fn set(&self, wish: &Value) -> Res<()> { self.send(wish, true) }
    /// For the game modes: what is muted stays muted.
    pub fn set_level(&self, program: &str, level: f64) -> Res<()> { self.send(&json!({ "program": program, "level": level }), false) }

    fn send(&self, wish: &Value, by_hand: bool) -> Res<()> {
        let now = lock(&self.now);
        let send = now.send.as_ref().ok_or("The mixer is not running")?;
        let wish = check(wish, now.state.as_ref().unwrap_or(&Value::Null))?;
        let unmute = match &wish { Wish::Level(id, _) if by_hand => Some(Wish::Mute(id.clone(), false)), _ => None };
        for w in std::iter::once(wish).chain(unmute) { send.send(w).map_err(|_| "The mixer is not running")?; }
        Ok(())
    }
}

fn run(shared: &Mutex<Running>, names: &Texts, icons: &Texts, wishes: &Receiver<Wish>) {
    use_com();
    let mut mixer = None;
    let mut looked = 0;
    loop {
        if mixer.is_none() || now() >= looked + LOOK {
            mixer = Some(Mixer::look(names, icons));
            looked = now();
        }
        let described = match mixer.as_ref().unwrap() { Ok(m) => m.describe(), Err(e) => Err(e.clone()) };
        let failed = described.is_err(); // a speaker was unplugged just now
        {
            let mut now = lock(shared);
            if crate::util::now().saturating_sub(now.asked) > QUIET { *now = Running::default(); return; }
            now.error = described.as_ref().err().map(|e| text(e.message()));
            now.state = described.ok();
        }
        if failed { mixer = None; sleep(LOOK); continue; }
        // Whatever was asked for meanwhile, all of it before looking again.
        let mut wish = wishes.recv_timeout(Duration::from_millis(ROUND)).ok();
        while let (Some(w), Some(Ok(m))) = (&wish, &mixer) {
            m.apply(w);
            if matches!(w, Wish::Speaker(_)) { looked = 0; }
            wish = wishes.try_recv().ok();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub const QUIET: u64 = 150;

    /// One program and a mixer that takes every wish, but touches nothing real. It stops soon after the last question, as the real one does.
    pub fn stand_in(program: &str, level: f64, mute: bool) -> Sound {
        fn mixer(shared: &Mutex<Running>, windows: &Texts, _: &Texts, wishes: &Receiver<Wish>) {
            loop {
                {
                    let (mut now, windows) = (lock(shared), lock(windows));
                    if crate::util::now().saturating_sub(now.asked) > QUIET { *now = Running::default(); return; }
                    now.state = Some(json!({ "programs": [{ "id": windows["id"], "level": windows["level"].parse::<f64>().unwrap(), "mute": windows["mute"] == "true", "peak": 0.0 }] }));
                }
                while let Ok(wish) = wishes.recv_timeout(Duration::from_millis(10)) {
                    match wish {
                        Wish::Level(_, level) => { lock(windows).insert("level".into(), level.to_string()); }
                        Wish::Mute(_, mute) => { lock(windows).insert("mute".into(), mute.to_string()); }
                        Wish::Speaker(_) => {}
                    }
                }
            }
        }
        let sound = Sound { mixer, ..Sound::default() };
        lock(&sound.names).extend([("id", program.to_string()), ("level", level.to_string()), ("mute", mute.to_string())].map(|(k, v)| (k.to_string(), v)));
        sound
    }

    #[test]
    fn only_a_slider_moved_by_hand_ends_mute() {
        let s = stand_in("Discord", 1.0, true);
        let seen = |s: &Sound| { sleep(60); let p = s.ready().unwrap()["programs"][0].clone(); (p["level"].clone(), p["mute"].clone()) };
        s.ready().unwrap();
        s.set_level("Discord", 0.5).unwrap();
        assert_eq!(seen(&s), (json!(0.5), json!(true)));
        s.set(&json!({ "program": "Discord", "level": 0.75 })).unwrap();
        assert_eq!(seen(&s), (json!(0.75), json!(false)));
        s.set(&json!({ "program": "Discord", "mute": true })).unwrap();
        assert_eq!(seen(&s), (json!(0.75), json!(true)));
        assert!(s.set(&json!({ "program": "Slack", "level": 0.5 })).is_err(), "it has no sound open");
    }
}
