//! Keeps every device showing the room's state.
use crate::color::{color_on_map, look, mix, scale, spots, Rgb};
use crate::live::Live;
use crate::util::{lock, now, sleep, spawn, Res};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const RETRY: u64 = 4000;
const CROSSFADE: f64 = 700.0;
const BATTERY_EVERY: u64 = 120_000;

/// Whether to warn: at 15% or less, not while charging, and once until it has been charged again.
pub fn low_battery(percent: i64, charging: bool, warned: bool) -> bool { percent <= 15 && percent >= 0 && !charging && !warned }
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
    /// Told before each frame whether the light only holds a colour, for devices that should not be written to all the time.
    fn holds(&mut self, _still: bool) {}
    /// What its owner should know while it seems to work.
    fn doubt(&self) -> &'static str { "" }
    fn close(&mut self) {}
}

pub struct Entry { pub info: Arc<Mutex<Info>>, pub status: Mutex<Status>, gone: AtomicBool, warned: AtomicBool } // warned: of a low battery, until it was charged
#[derive(Clone)]
pub struct Status { pub status: &'static str, pub detail: String, pub battery: Option<(i64, bool)> }

struct Fade { from: Value, dim: f64, at: u64 }
#[derive(Clone)]
struct Ramp { up: bool, from: f64, at: u64, length: u64 } // from: how bright it was at the start, 0 to 1
/// A timer that the lights show: dimmer and dimmer while it runs, and nearly dark for a moment when it ends.
struct Count { end: u64, whole: u64 }
const COUNTED: f64 = 0.35; // how bright they are just before the end
const ENDING: u64 = 1200; // long enough for lamps that are told one after another
impl Count {
    fn dim(&self, now: u64) -> f64 {
        if now < self.end { COUNTED + (1.0 - COUNTED) * ((self.end - now) as f64 / self.whole as f64).min(1.0) } else if now < self.end + ENDING { 0.02 } else { 1.0 }
    }
}
struct Room { state: Value, away: bool, fade: Option<Fade>, ramp: Option<Ramp>, count: Option<Count> }

impl Room {
    fn dim(&self, now: u64) -> f64 {
        if self.away { 0.0 } else { self.ramped(now) * self.count.as_ref().map_or(1.0, |c| c.dim(now)) }
    }
    fn ramped(&self, now: u64) -> f64 {
        let Some(ramp) = &self.ramp else { return 1.0 };
        let k = (now.saturating_sub(ramp.at) as f64 / ramp.length as f64).min(1.0);
        if ramp.up { (ramp.from + (1.0 - ramp.from) * k).max(0.01) } else { ramp.from * (1.0 - k) }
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
    /// What someone calls a device that is plugged in, by id. Such a device tells its own name each time it connects.
    names: Mutex<serde_json::Map<String, Value>>,
    blink: Mutex<(String, u64)>, // the light that shows itself, and since when
    running: AtomicBool,
    pub on_found: OnceLock<Box<dyn Fn(&str) + Send + Sync>>, // told the id of a device each time it connects
}

impl Engine {
    pub fn new(saved: &Value, live: Arc<Live>) -> Arc<Engine> {
        Arc::new(Engine {
            room: Mutex::new(Room { state: crate::state::from_saved(saved), away: false, fade: None, ramp: None, count: None }),
            entries: Mutex::default(), threads: Mutex::default(), live, names: Mutex::default(), blink: Mutex::default(), running: AtomicBool::new(true), on_found: OnceLock::new(),
        })
    }

    pub fn names(&self) -> Value { lock(&self.names).clone().into() }
    /// The names from the settings, without those that could not have been given here.
    pub fn remember_names(&self, saved: &Value) {
        *lock(&self.names) = saved.as_object().into_iter().flatten().filter(|(_, n)| n.as_str().is_some_and(|n| !n.trim().is_empty() && n.chars().count() <= 40)).take(300).map(|(id, n)| (id.clone(), n.clone())).collect();
    }
    /// A name for something that is there. With its own name it is called as before, also after it is replaced by another model.
    pub fn call(&self, id: &str, name: &str) {
        let Some(own) = self.entries().iter().find_map(|e| { let i = lock(&e.info); (i.id == id).then(|| i.name.clone()) }) else { return };
        let mut names = lock(&self.names);
        if own == name { names.remove(id); } else { names.insert(id.into(), name.into()); }
    }
    pub fn forget_name(&self, id: &str) { lock(&self.names).remove(id); }
    pub fn name_of(&self, info: &Info) -> String { lock(&self.names).get(&info.id).and_then(Value::as_str).unwrap_or(&info.name).into() }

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
    /// From where it is, when another one was still under way.
    pub fn start_ramp(&self, up: bool, minutes: i64) {
        let mut room = lock(&self.room);
        let at = now();
        let from = if up && room.ramp.is_none() { 0.0 } else { room.ramped(at) };
        room.ramp = Some(Ramp { up, from, at, length: minutes as u64 * 60_000 });
    }

    pub fn set_away(&self, away: bool) {
        let mut room = lock(&self.room);
        if away == room.away { return; }
        room.fade = Some(Fade { from: room.state.clone(), dim: room.dim(now()), at: now() });
        room.away = away;
    }

    /// Takes back a dimming that has not ended.
    pub fn stop_dimming(&self) {
        let mut room = lock(&self.room);
        if !room.ramp.as_ref().is_some_and(|r| !r.up) { return; }
        room.fade = Some(Fade { from: room.state.clone(), dim: room.dim(now()), at: now() });
        room.ramp = None;
    }
    pub fn dim_out(&self, minutes: i64) { if self.state()["power"] == true { self.start_ramp(false, minutes); } }

    /// Shows a timer with so many seconds left, of so many when it began. With none left it is taken back. Only the timer ends
    /// it, so the lights can be changed as always meanwhile.
    pub fn count(&self, left: u64, whole: u64) {
        let mut room = lock(&self.room);
        if left == 0 && room.count.is_none() { return; }
        let at = now();
        room.fade = Some(Fade { from: room.state.clone(), dim: room.dim(at), at });
        room.count = (left > 0).then(|| Count { end: at + left * 1000, whole: whole.max(left) * 1000 });
    }
    pub fn counting(&self) -> bool { lock(&self.room).count.is_some() }

    /// Ends a finished ramp. Returns true when it switched the room off.
    pub fn settle(&self, now: u64) -> bool {
        let mut room = lock(&self.room);
        if room.count.as_ref().is_some_and(|c| now >= c.end + ENDING) { room.count = None; }
        let Some(ramp) = room.ramp.clone().filter(|r| now.saturating_sub(r.at) >= r.length) else { return false };
        room.ramp = None;
        if !ramp.up { room.state["power"] = false.into(); }
        !ramp.up
    }

    fn colors(&self, info: &Info, now: u64) -> Vec<Rgb> {
        if let Some(lit) = self.blinking(&format!("devices/{}", info.id), now) { return vec![if lit { [255.0; 3] } else { [0.0; 3] }; info.positions.len()]; }
        let live = self.live.readings();
        self.glide(now, |state, dim| frame(state, info, now as f64 / 1000.0, &live, dim))
    }

    /// What `show` makes of the room as it is now, gliding there from how it was before the last change.
    pub fn glide(&self, now: u64, show: impl Fn(&Value, f64) -> Vec<Rgb>) -> Vec<Rgb> {
        let room = lock(&self.room);
        let to = show(&room.state, room.dim(now));
        let Some(fade) = &room.fade else { return to };
        let k = now.saturating_sub(fade.at) as f64 / CROSSFADE;
        if k >= 1.0 { return to; }
        show(&fade.from, fade.dim).into_iter().zip(to).map(|(a, b)| mix(a, b, k)).collect()
    }

    pub fn add(self: &Arc<Self>, info: Arc<Mutex<Info>>, device: Box<dyn Device>) {
        let entry = Arc::new(Entry { info, status: Mutex::new(Status { status: "connecting", detail: String::new(), battery: None }), gone: AtomicBool::new(false), warned: AtomicBool::new(false) });
        lock(&self.entries).push(entry.clone());
        let engine = self.clone();
        lock(&self.threads).push(spawn(move || engine.drive(&entry, device)));
    }

    pub fn has(&self, id: &str) -> bool { self.ids().iter().any(|i| i == id) }
    pub fn connected(&self, id: &str) -> bool { self.entries().iter().any(|e| lock(&e.info).id == id && lock(&e.status).status == "connected") }

    /// Lets go of a device for good. It gets its own lighting back.
    pub fn remove(&self, id: &str) {
        lock(&self.entries).retain(|e| { let stays = lock(&e.info).id != id; if !stays { e.gone.store(true, Ordering::Relaxed); } stays });
        lock(&self.threads).retain(|t| !t.is_finished());
    }
    /// Whether a device only holds a colour or is dark: nothing moves, and no slow fade or timer runs.
    pub fn still(&self, id: &str) -> bool {
        let room = lock(&self.room);
        let own = &room.state["devices"][id];
        let off = room.away || room.state["power"] != true || own["on"] == false;
        off || room.ramp.is_none() && room.count.is_none() && look(&room.state, own).effect == "static"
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
        if let Some(found) = self.on_found.get() { let id = lock(&entry.info).id.clone(); found(&id); } // without holding the device: the page may ask for it
        let (mut last, mut sent_at, mut battery_at, mut look_at) = (None, 0, 0, now());
        while self.wanted(entry) {
            let began = now();
            let info = lock(&entry.info).clone();
            let colors = self.colors(&info, began);
            device.holds(self.still(&info.id));
            if last.as_ref() != Some(&colors) || began.saturating_sub(sent_at) >= info.keep_alive {
                device.send(&colors)?;
                last = Some(colors);
                sent_at = began;
            }
            {
                let mut status = lock(&entry.status);
                if status.status != "connected" { status.status = "connected"; status.detail = device.doubt().into(); }
            }
            if began.saturating_sub(look_at) > LOOK_EVERY { look_at = began; device.check()?; lock(&entry.status).detail = device.doubt().into(); }
            if began.saturating_sub(battery_at) > BATTERY_EVERY {
                battery_at = began;
                let battery = device.battery();
                lock(&entry.status).battery = battery;
                if let Some((percent, charging)) = battery {
                    if low_battery(percent, charging, entry.warned.load(Ordering::Relaxed)) {
                        entry.warned.store(true, Ordering::Relaxed);
                        crate::win::notice(&format!("{} is low on battery", self.name_of(&info)), &format!("{percent}% left. Charge it soon, before it stops in the middle of a game."));
                    }
                    if charging || percent > 25 { entry.warned.store(false, Ordering::Relaxed); }
                }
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
            Some(json!({ "id": info.id, "name": self.name_of(&info), "kind": info.kind, "positions": info.positions, "depth": info.depth(), "status": s.status, "detail": s.detail,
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
