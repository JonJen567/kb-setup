//! Keeps every device showing the room's state.
use crate::color::{color_on_map, look, mix, scale, spots, Rgb};
use crate::live::Live;
use crate::state::defaults;
use crate::util::{lock, now, sleep, spawn, Res};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const RETRY: u64 = 4000;
const CROSSFADE: f64 = 700.0;
const BATTERY_EVERY: u64 = 120_000;
const LOOK_EVERY: u64 = 30_000;
pub const LAMP_DEPTH: f64 = 0.1;
const BLINK: u64 = 2800; // twice on and off, slow enough for lamps that take their time

/// What is known about a device before and while it is connected.
#[derive(Clone)]
pub struct Info {
    pub id: String,
    pub name: String,
    pub kind: Option<String>,
    pub positions: Vec<f64>, // 0 = left of the desk, 1 = right; one colour is sent for each
    pub interval: u64,       // between two frames
    pub keep_alive: u64,     // the same colours are sent again after this long
    pub depth_at: Option<f64>,   // its own depth on the map, when it has one
    pub part_of: Option<String>, // the device it is a fan or strip of
}
impl Info {
    /// How near it stands on the map as standard, from 0 far away to 1 where one sits.
    pub fn depth(&self) -> f64 {
        if let Some(depth) = self.depth_at { return depth; }
        match self.kind.as_deref().unwrap_or(&self.id) {
            "keyboard" => 0.66, "mousepad" => 0.88, "mouse" => 0.7, "controller" => 0.86, "pclogo" | "pc" => 0.54, "headset" => 0.8, "strip" => 0.38, _ => LAMP_DEPTH,
        }
    }
    pub fn new(id: &str, name: &str, positions: Vec<f64>, interval: u64, keep_alive: u64) -> Info {
        Info { id: id.into(), name: name.into(), kind: None, positions, interval, keep_alive, depth_at: None, part_of: None }
    }
}

pub trait Device: Send {
    fn connect(&mut self) -> Res<()>;
    fn send(&mut self, colors: &[Rgb]) -> Res<()>;
    /// Percent, and whether it is charging.
    fn battery(&mut self) -> Option<(i64, bool)> { None }
    /// Whether it still answers, for those that take what they are sent in silence.
    fn check(&mut self) -> Res<()> { Ok(()) }
    fn release(&mut self) -> Res<()> { Ok(()) }
    fn close(&mut self) {}
}

pub struct Entry { pub info: Arc<Mutex<Info>>, pub status: Mutex<Status>, gone: AtomicBool }
#[derive(Clone)]
pub struct Status { pub status: &'static str, pub detail: String, pub battery: Option<(i64, bool)> }

struct Fade { from: Value, dim: f64, at: u64 }
#[derive(Clone)]
struct Ramp { up: bool, at: u64, length: u64 }
struct Room { state: Value, away: bool, fade: Option<Fade>, ramp: Option<Ramp> }

impl Room {
    fn dim(&self, now: u64) -> f64 {
        if self.away { return 0.0; }
        let Some(ramp) = &self.ramp else { return 1.0 };
        let k = (now.saturating_sub(ramp.at) as f64 / ramp.length as f64).min(1.0);
        if ramp.up { k.max(0.01) } else { 1.0 - k }
    }
}

/// The colours one device should show at time t, one per position. `dim` scales them all.
pub fn frame(state: &Value, info: &Info, t: f64, live: &crate::color::Live, dim: f64) -> Vec<Rgb> {
    let own = &state["devices"][&info.id];
    if state["power"] != true || own["on"] == false || dim <= 0.0 { return vec![[0.0; 3]; info.positions.len()]; }
    let mine = look(state, own);
    let flow = state["flow"].as_str().unwrap_or("right");
    spots(&info.positions, info.depth(), &state["places"][format!("devices/{}", info.id)]).iter()
        .map(|spot| scale(color_on_map(&mine, spot, flow, t, live), dim * mine.brightness / 100.0)).collect()
}

/// While someone asks which light this is: whether it is lit right now.
fn blink_at(since: u64) -> Option<bool> { (since < BLINK).then(|| since / (BLINK / 4) % 2 == 0) }

pub struct Engine {
    room: Mutex<Room>,
    entries: Mutex<Vec<Arc<Entry>>>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    live: Arc<Live>,
    blink: Mutex<(String, u64)>, // the light that shows itself, and since when
    running: AtomicBool,
    pub on_found: OnceLock<Box<dyn Fn(&str) + Send + Sync>>, // told the id of a device each time it connects
}

impl Engine {
    pub fn new(saved: &Value, live: Arc<Live>) -> Arc<Engine> {
        let mut state = defaults();
        for (k, v) in saved.as_object().into_iter().flatten() { state[k] = v.clone(); }
        Arc::new(Engine {
            room: Mutex::new(Room { state, away: false, fade: None, ramp: None }),
            entries: Mutex::default(), threads: Mutex::default(), live, blink: Mutex::default(), running: AtomicBool::new(true), on_found: OnceLock::new(),
        })
    }

    pub fn running(&self) -> bool { self.running.load(Ordering::Relaxed) }
    pub fn state(&self) -> Value { lock(&self.room).state.clone() }
    pub fn away(&self) -> bool { lock(&self.room).away }
    pub fn entries(&self) -> Vec<Arc<Entry>> { lock(&self.entries).clone() }
    pub fn ids(&self) -> Vec<String> { self.entries().iter().map(|e| lock(&e.info).id.clone()).collect() }
    pub fn fading(&self) -> Value { lock(&self.room).ramp.as_ref().map_or(Value::Null, |r| if r.up { "up" } else { "down" }.into()) }
    pub fn dim(&self, now: u64) -> f64 { lock(&self.room).dim(now) }

    /// Changes the settings and what the lights show. `change` gets the current state. With crossfade, the lights glide there.
    pub fn set(&self, crossfade: bool, change: impl FnOnce(&Value) -> Res<Value>) -> Res<()> {
        let mut room = lock(&self.room);
        let next = change(&room.state)?;
        let dim = room.dim(now());
        let from = std::mem::replace(&mut room.state, next);
        room.fade = crossfade.then(|| Fade { from, dim, at: now() });
        room.ramp = None;
        Ok(())
    }

    /// Changes settings that don't change the lights, leaving a running fade alone.
    pub fn adjust(&self, change: impl FnOnce(&Value) -> Res<Value>) -> Res<()> {
        let mut room = lock(&self.room);
        room.state = change(&room.state)?;
        Ok(())
    }

    /// Lets one light blink, so that its owner sees which it is.
    pub fn blink(&self, light: &str) { *lock(&self.blink) = (light.into(), now()); }
    pub fn blinking(&self, light: &str, now: u64) -> Option<bool> {
        let blink = lock(&self.blink);
        if blink.0 == light { blink_at(now.saturating_sub(blink.1)) } else { None }
    }

    /// Brightens from dark, or dims to dark and then switches off, over some minutes.
    pub fn start_ramp(&self, up: bool, minutes: i64) { lock(&self.room).ramp = Some(Ramp { up, at: now(), length: minutes as u64 * 60_000 }); }

    pub fn set_away(&self, away: bool) {
        let mut room = lock(&self.room);
        if away == room.away { return; }
        room.fade = Some(Fade { from: room.state.clone(), dim: room.dim(now()), at: now() });
        room.away = away;
    }

    /// Ends a finished ramp. Returns true when it switched the room off.
    pub fn settle(&self, now: u64) -> bool {
        let mut room = lock(&self.room);
        let Some(ramp) = room.ramp.clone().filter(|r| now.saturating_sub(r.at) >= r.length) else { return false };
        room.ramp = None;
        if !ramp.up { room.state["power"] = false.into(); }
        !ramp.up
    }

    fn colors(&self, info: &Info, now: u64) -> Vec<Rgb> {
        if let Some(lit) = self.blinking(&format!("devices/{}", info.id), now) { return vec![if lit { [255.0; 3] } else { [0.0; 3] }; info.positions.len()]; }
        let live = self.live.readings();
        let t = now as f64 / 1000.0;
        let room = lock(&self.room);
        let to = frame(&room.state, info, t, &live, room.dim(now));
        let Some(fade) = &room.fade else { return to };
        let k = now.saturating_sub(fade.at) as f64 / CROSSFADE;
        if k >= 1.0 { return to; }
        frame(&fade.from, info, t, &live, fade.dim).into_iter().zip(to).map(|(a, b)| mix(a, b, k)).collect()
    }

    pub fn add(self: &Arc<Self>, info: Arc<Mutex<Info>>, device: Box<dyn Device>) {
        let entry = Arc::new(Entry { info, status: Mutex::new(Status { status: "connecting", detail: String::new(), battery: None }), gone: AtomicBool::new(false) });
        lock(&self.entries).push(entry.clone());
        let engine = self.clone();
        lock(&self.threads).push(spawn(move || engine.drive(&entry, device)));
    }

    pub fn has(&self, id: &str) -> bool { self.ids().iter().any(|i| i == id) }

    /// Lets go of a device for good. It gets its own lighting back.
    pub fn remove(&self, id: &str) {
        lock(&self.entries).retain(|e| { let stays = lock(&e.info).id != id; if !stays { e.gone.store(true, Ordering::Relaxed); } stays });
        lock(&self.threads).retain(|t| !t.is_finished());
    }
    fn wanted(&self, entry: &Entry) -> bool { self.running() && !entry.gone.load(Ordering::Relaxed) }

    fn drive(&self, entry: &Entry, mut device: Box<dyn Device>) {
        while self.wanted(entry) {
            if let Err(e) = self.show(entry, &mut *device) {
                *lock(&entry.status) = Status { status: "unavailable", detail: e, battery: None };
            }
            device.close();
            let until = now() + RETRY;
            while self.wanted(entry) && now() < until { sleep(400); }
        }
    }

    fn show(&self, entry: &Entry, device: &mut dyn Device) -> Res<()> {
        device.connect()?;
        if let Some(found) = self.on_found.get() { found(&lock(&entry.info).id.clone()); }
        let (mut last, mut sent_at, mut battery_at, mut look_at) = (None, 0, 0, now());
        while self.wanted(entry) {
            let began = now();
            let info = lock(&entry.info).clone();
            let colors = self.colors(&info, began);
            if last.as_ref() != Some(&colors) || began.saturating_sub(sent_at) >= info.keep_alive {
                device.send(&colors)?;
                last = Some(colors);
                sent_at = began;
            }
            {
                let mut status = lock(&entry.status);
                if status.status != "connected" { status.status = "connected"; status.detail.clear(); }
            }
            if began.saturating_sub(look_at) > LOOK_EVERY { look_at = began; device.check()?; }
            if began.saturating_sub(battery_at) > BATTERY_EVERY {
                battery_at = began;
                let battery = device.battery();
                lock(&entry.status).battery = battery;
            }
            sleep(info.interval.saturating_sub(now().saturating_sub(began)).max(5));
        }
        device.release()
    }

    /// The devices with these ids, for the page.
    pub fn snapshot(&self, found: &[String]) -> Value {
        self.entries().iter().filter_map(|e| {
            let info = lock(&e.info).clone();
            if !found.contains(&info.id) || info.positions.is_empty() { return None; }
            let s = lock(&e.status).clone();
            Some(json!({ "id": info.id, "name": info.name, "kind": info.kind, "positions": info.positions, "depth": info.depth(), "status": s.status, "detail": s.detail,
                "battery": s.battery.map(|(percent, charging)| json!({ "percent": percent, "charging": charging })) }))
        }).collect()
    }

    /// Gives every device back its own lighting.
    pub fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
        let until = now() + 5000;
        let threads = std::mem::take(&mut *lock(&self.threads));
        while now() < until && threads.iter().any(|t| !t.is_finished()) { sleep(20); }
    }
}
