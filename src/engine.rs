//! Keeps every device showing the room's state.
use crate::color::{color_on_map, look, mix, scale, spots, Rgb};
use crate::live::Live;
use crate::util::{effect_time, lock, sleep, spawn, ticks, Res};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

const RETRY: u64 = 4000;
const REST: u64 = 1000; // the longest that a light which only holds a colour goes without a look at the room
const PARTING: u64 = 3000; // the longest that a device waits for the one it takes the place of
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
    pub keys: bool, // a keyboard of which it is known where each key is, so that some can be lit alone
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
        Info { id: id.into(), name: name.into(), kind: None, positions, interval, keep_alive, depth_at: None, part_of: None, keys: false }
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
    /// Told before each frame which keys stay lit, by the names browsers give them. The others are `resting`. None: all are lit.
    fn only(&mut self, _keys: Option<&Keys>) {}
    /// What its owner should know while it seems to work.
    fn doubt(&self) -> &'static str { "" }
    fn close(&mut self) {}
}

pub type Keys = Arc<Vec<String>>;
/// What is left of a colour on a key that is not used: enough to find it in the dark.
pub fn resting(color: Rgb) -> Rgb { scale(color, 0.06) }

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
/// `muted`: the microphone, for the lights that show it. `only`: the keys that a game mode keeps lit.
struct Room { state: Value, away: bool, fade: Option<Fade>, ramp: Option<Ramp>, count: Option<Count>, muted: bool, only: Option<Keys> }

impl Room {
    /// Whether a device only holds a colour or is dark: no effect moves, and no slow fade or timer runs.
    fn still(&self, id: &str) -> bool {
        let own = &self.state["devices"][id];
        self.dark(id) || self.ramp.is_none() && self.count.is_none() && look(&self.state, own).effect == "static"
    }
    fn dark(&self, id: &str) -> bool { self.away || self.state["power"] != true || self.state["devices"][id]["on"] == false }
    /// Whether a device is red now, as the microphone is muted. One that is off stays off.
    fn signs(&self, id: &str) -> bool { self.muted && !self.dark(id) && [json!("all"), json!(id)].contains(&self.state["micLight"]) }
    /// For how long the last change has been gliding in. None when it has arrived.
    fn gliding(&self, now: u64) -> Option<u64> { self.fade.as_ref().map(|f| now.saturating_sub(f.at)).filter(|since| *since < CROSSFADE as u64) }
    fn dim(&self, now: u64) -> f64 {
        if self.away { 0.0 } else { self.ramped(now) * self.count.as_ref().map_or(1.0, |c| c.dim(now)) }
    }
    /// Whatever changes now is glided to from how the lights are at this moment.
    fn fade_from_here(&mut self) {
        let at = ticks();
        self.fade = Some(Fade { from: self.state.clone(), dim: self.dim(at), at });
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
    changes: Mutex<u64>, // goes up when something changed that a light at rest has to know
    changed: Condvar,
    entries: Mutex<Vec<Arc<Entry>>>,
    leaving: Mutex<Vec<Arc<Entry>>>, // removed, but not done yet with giving their lighting back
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
            room: Mutex::new(Room { state: crate::state::from_saved(saved), away: false, fade: None, ramp: None, count: None, muted: false, only: None }),
            changes: Mutex::default(), changed: Condvar::new(), entries: Mutex::default(), leaving: Mutex::default(), threads: Mutex::default(), live, names: Mutex::default(), blink: Mutex::default(), running: AtomicBool::new(true), on_found: OnceLock::new(),
        })
    }

    /// Lets the lights that are at rest look at the room again.
    fn wake(&self) { *lock(&self.changes) += 1; self.changed.notify_all(); }
    /// Does something to the room, which every light then sees at once.
    fn change<T>(&self, how: impl FnOnce(&mut Room) -> T) -> T {
        let done = how(&mut lock(&self.room));
        self.wake();
        done
    }
    /// Waits until something has changed since `seen`, at most so long. Returns whether it has.
    fn rest(&self, seen: u64, ms: u64) -> bool {
        let changes = lock(&self.changes);
        *self.changed.wait_timeout_while(changes, std::time::Duration::from_millis(ms), |now| *now == seen).unwrap_or_else(|e| e.into_inner()).0 != seen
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
    pub fn state(&self) -> Value { self.with_state(Value::clone) }
    /// For what only looks at the settings: they are large to copy. The room is held meanwhile, so `read` must not ask for it again.
    pub fn with_state<T>(&self, read: impl FnOnce(&Value) -> T) -> T { read(&lock(&self.room).state) }
    pub fn away(&self) -> bool { lock(&self.room).away }
    pub fn entries(&self) -> Vec<Arc<Entry>> { lock(&self.entries).clone() }
    pub fn ids(&self) -> Vec<String> { self.entries().iter().map(|e| lock(&e.info).id.clone()).collect() }
    pub fn fading(&self) -> Value { lock(&self.room).ramp.as_ref().map_or(Value::Null, |r| if r.up { "up" } else { "down" }.into()) }
    pub fn dim(&self, now: u64) -> f64 { lock(&self.room).dim(now) }

    /// Changes the settings and what the lights show. `change` gets the current state. With crossfade, the lights glide there.
    pub fn set(&self, crossfade: bool, change: impl FnOnce(&Value) -> Res<Value>) -> Res<()> {
        self.change(|room| {
            let next = change(&room.state)?;
            let at = ticks();
            let dim = room.dim(at);
            let from = std::mem::replace(&mut room.state, next);
            room.fade = crossfade.then_some(Fade { from, dim, at });
            room.ramp = None;
            Ok(())
        })
    }

    /// Changes settings that don't change the lights, leaving a running fade alone.
    pub fn adjust(&self, change: impl FnOnce(&Value) -> Res<Value>) -> Res<()> {
        self.change(|room| { room.state = change(&room.state)?; Ok(()) })
    }

    /// Lets one light blink, so that its owner sees which it is.
    pub fn blink(&self, light: &str) { *lock(&self.blink) = (light.into(), ticks()); self.wake(); }
    pub fn blinking(&self, light: &str, now: u64) -> Option<bool> {
        let blink = lock(&self.blink);
        if blink.0 == light { blink_at(now.saturating_sub(blink.1)) } else { None }
    }

    /// Brightens from dark, or dims to dark and then switches off, over some minutes.
    /// From where it is, when another one was still under way.
    pub fn start_ramp(&self, up: bool, minutes: i64) {
        self.change(|room| {
            let at = ticks();
            let from = if up && room.ramp.is_none() { 0.0 } else { room.ramped(at) };
            room.ramp = Some(Ramp { up, from, at, length: minutes as u64 * 60_000 });
        });
    }

    pub fn set_away(&self, away: bool) {
        self.change(|room| if away != room.away { room.fade_from_here(); room.away = away; });
    }

    /// Takes back a dimming that has not ended.
    pub fn stop_dimming(&self) {
        self.change(|room| if room.ramp.as_ref().is_some_and(|r| !r.up) { room.fade_from_here(); room.ramp = None; });
    }
    pub fn dim_out(&self, minutes: i64) { if self.with_state(|s| s["power"] == true) { self.start_ramp(false, minutes); } }

    /// Shows a timer with so many seconds left, of so many when it began. With none left it is taken back. Only the timer ends
    /// it, so the lights can be changed as always meanwhile.
    pub fn count(&self, left: u64, whole: u64) {
        self.change(|room| {
            if left == 0 && room.count.is_none() { return; }
            room.fade_from_here();
            room.count = (left > 0).then(|| Count { end: ticks() + left * 1000, whole: whole.max(left) * 1000 });
        });
    }
    pub fn counting(&self) -> bool { lock(&self.room).count.is_some() }

    /// The microphone was muted or opened. The lights that show it do so at once.
    pub fn show_muted(&self, muted: bool) { if lock(&self.room).muted != muted { self.change(|room| room.muted = muted); } }
    /// The keys that stay lit in the game that runs. None or an empty list: all of them.
    pub fn light_only(&self, keys: Option<Vec<String>>) {
        let keys = keys.filter(|k| !k.is_empty()).map(Arc::new);
        if lock(&self.room).only != keys { self.change(|room| room.only = keys); }
    }

    /// Ends a finished ramp. Returns true when it switched the room off.
    pub fn settle(&self, now: u64) -> bool {
        let mut room = lock(&self.room);
        if room.count.as_ref().is_some_and(|c| now >= c.end + ENDING) { room.count = None; }
        let Some(ramp) = room.ramp.clone().filter(|r| now.saturating_sub(r.at) >= r.length) else { return false };
        room.ramp = None;
        if !ramp.up { room.state["power"] = false.into(); }
        !ramp.up // no light is at rest while a ramp or a timer runs, so none has to be woken
    }

    /// The colours of a device at this moment, and whether they stay so until something changes.
    fn colors(&self, info: &Info, now: u64) -> (Vec<Rgb>, bool) {
        if let Some(lit) = self.blinking(&format!("devices/{}", info.id), now) { return (vec![if lit { [255.0; 3] } else { [0.0; 3] }; info.positions.len()], false); }
        {
            let room = lock(&self.room);
            if room.signs(&info.id) { return (vec![scale([255.0, 0.0, 0.0], look(&room.state, &room.state["devices"][&info.id]).brightness / 100.0); info.positions.len()], true); }
        }
        let live = self.live.readings();
        let colors = self.glide(now, |state, dim| frame(state, info, effect_time(), &live, dim));
        let room = lock(&self.room);
        (colors, room.still(&info.id) && room.gliding(now).is_none())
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
        lock(&self.threads).push(spawn(move || {
            engine.drive(&entry, device);
            lock(&engine.leaving).retain(|e| !Arc::ptr_eq(e, &entry));
        }));
    }

    pub fn has(&self, id: &str) -> bool { self.ids().iter().any(|i| i == id) }
    pub fn connected(&self, id: &str) -> bool { self.entries().iter().any(|e| lock(&e.info).id == id && lock(&e.status).status == "connected") }

    /// Lets go of a device for good. It gets its own lighting back.
    pub fn remove(&self, id: &str) {
        lock(&self.entries).retain(|e| {
            let stays = lock(&e.info).id != id;
            if !stays { lock(&self.leaving).push(e.clone()); e.gone.store(true, Ordering::Relaxed); }
            stays
        });
        self.wake();
        lock(&self.threads).retain(|t| !t.is_finished());
    }
    #[cfg(test)]
    pub fn still(&self, id: &str) -> bool { lock(&self.room).still(id) }
    fn wanted(&self, entry: &Entry) -> bool { self.running() && !entry.gone.load(Ordering::Relaxed) }

    fn drive(&self, entry: &Entry, mut device: Box<dyn Device>) {
        // One that was removed gives the device its own lighting back. That must not come after the first colours from here.
        let (id, until) = (lock(&entry.info).id.clone(), ticks() + PARTING);
        while lock(&self.leaving).iter().any(|e| lock(&e.info).id == id) && ticks() < until { sleep(20); }
        while self.wanted(entry) {
            // A fault in what drives one device must not leave it "connected" for ever while nobody drives it.
            let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.show(entry, &mut *device))).unwrap_or_else(|_| Err("Something went wrong. Trying again in a moment".into()));
            if let Err(e) = end {
                *lock(&entry.status) = Status { status: "unavailable", detail: e, battery: None };
            }
            device.close();
            let until = ticks() + RETRY;
            while self.wanted(entry) && ticks() < until { sleep(400); }
        }
    }

    fn show(&self, entry: &Entry, device: &mut dyn Device) -> Res<()> {
        device.connect()?;
        if let Some(found) = self.on_found.get() { let id = lock(&entry.info).id.clone(); found(&id); } // without holding the device: the page may ask for it
        let (mut last, mut lit, mut sent_at, mut battery_at, mut look_at) = (None, None, 0, 0, ticks());
        device.only(None);
        while self.wanted(entry) {
            let (seen, began) = (*lock(&self.changes), ticks()); // before the room is looked at, so that no change is missed
            let info = lock(&entry.info).clone();
            let (colors, stay) = self.colors(&info, began);
            // A sign that comes and goes is not for a device that writes each colour into its memory.
            let (still, only) = { let room = lock(&self.room); let signs = room.signs(&info.id); (!signs && room.still(&info.id), room.only.clone().filter(|_| !signs)) };
            device.holds(still);
            let other = only != lit;
            if other { device.only(only.as_ref()); lit = only; }
            if other || last.as_ref() != Some(&colors) || began.saturating_sub(sent_at) >= info.keep_alive {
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
            sleep(info.interval.saturating_sub(ticks().saturating_sub(began)).max(5));
            if !stay { continue; }
            // Nothing moves, so nothing is due before the same colours, a look at the device or its battery.
            let due = sent_at.saturating_add(info.keep_alive).min(look_at + LOOK_EVERY + 1).min(battery_at + BATTERY_EVERY + 1);
            if !self.rest(seen, due.saturating_sub(ticks()).min(REST)) { continue; }
            // The very start of a crossfade shows nothing yet, and the next frame would only come after a whole interval.
            let gliding = lock(&self.room).gliding(ticks());
            if let Some(since) = gliding { sleep((info.interval / 2).saturating_sub(since)); }
        }
        device.release()
    }

    /// The devices with these ids, for the page.
    pub fn snapshot(&self, found: &[String]) -> Value {
        self.entries().iter().filter_map(|e| {
            let info = lock(&e.info).clone();
            if !found.contains(&info.id) || info.positions.is_empty() { return None; }
            let s = lock(&e.status).clone();
            Some(json!({ "id": info.id, "name": self.name_of(&info), "kind": info.kind, "positions": info.positions, "depth": info.depth(), "status": s.status, "detail": s.detail, "keys": info.keys,
                "battery": s.battery.map(|(percent, charging)| json!({ "percent": percent, "charging": charging })) }))
        }).collect()
    }

    /// Gives every device back its own lighting.
    pub fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
        self.wake();
        let until = ticks() + 5000;
        let threads = std::mem::take(&mut *lock(&self.threads));
        while ticks() < until && threads.iter().any(|t| !t.is_finished()) { sleep(20); }
    }
}
