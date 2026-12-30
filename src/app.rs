//! Holds all parts together: settings on disk, the schedule, and what changes the lights.
use crate::update::Updates;
use crate::again;
use crate::air::{self, Air};
use crate::devices::{self, Controller, Keyboard, Mouse, Mousepad, PcLogo};
use crate::engine::Engine;
use crate::cool::Cool;
use crate::fan::Fan;
use crate::games::{Games, Room};
use crate::home::{self, Home};
use crate::hue::{self, Hue};
use crate::lamps;
use crate::live::Live;
use crate::media::{Media, YouTube};
use crate::mic::Mic;
use crate::openrgb::{self, OpenRgb, Program};
use crate::sound::Sound;
use crate::spotify::Spotify;
use crate::storage::Storage;
use crate::state::{self, LOOK};
use crate::util::{lock, now, sleep, spawn, text, ticks, Res};
use crate::{fan, server, win};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub struct App {
    pub port: u16,
    pub root: PathBuf,
    config: Mutex<Value>, // as read at the start; the parts below are put in again when saving
    found: Mutex<Vec<String>>, // devices that have been connected to this PC. The page leaves out the others, so it fits whatever desk it runs on.
    save_at: AtomicU64,
    pub live: Arc<Live>,
    pub engine: Arc<Engine>,
    pub mouse: Arc<Mouse>,
    pub hue: Hue,
    pub fan: Fan,
    pub cool: Cool,
    pub air: Air,
    pub home: Arc<Home>,
    lamps: Mutex<Vec<Value>>, // lights on the network that were added
    pub picture: Mutex<Value>, // what its owner changed in the picture of the desk, as { tower: false }
    pub view: Mutex<Value>, // how the page looks and where its cards are, see view_of
    pub openrgb: OpenRgb,
    pub place: Mutex<Value>, // the town whose sunrise and sunset the schedule can follow
    pub rgb_program: Program,
    pub media: Media,
    pub mic: Mic,
    pub games: Arc<Games>,
    pub updates: Updates,
    pub storage: Storage,
    unsaved: AtomicU64, // how often in a row the settings could not be written
}

const CATCH_UP: u64 = 240; // minutes after which a time in the schedule that was slept through no longer counts
static APP: OnceLock<App> = OnceLock::new();
pub fn app() -> &'static App { APP.get().expect("started") }

/// The saved settings. A file that another program holds is tried again for some seconds. A damaged one, after a power cut
/// for example, is put aside, and the copy from the last good start takes its place.
fn load(root: &Path) -> Res<Value> {
    let (file, spare) = (root.join("config.json"), root.join("config.json.bak"));
    let read = |file: &Path| std::fs::read_to_string(file).map(|text| serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok().filter(Value::is_object));
    for turn in 1.. {
        match read(&file) {
            Ok(Some(config)) => { let _ = std::fs::copy(&file, &spare); return Ok(config); }
            // Gone, as on a first start. Or the power went while a damaged one was being replaced below.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let changed = |name: &str| std::fs::metadata(root.join(name)).and_then(|m| m.modified()).ok();
                let halfway = changed("config.damaged.json").is_some_and(|d| changed("config.json.bak").is_some_and(|s| d >= s));
                return Ok(if halfway { read(&spare).ok().flatten().unwrap_or_else(|| json!({})) } else { json!({}) });
            }
            Err(e) if e.kind() != std::io::ErrorKind::InvalidData && turn < 16 => sleep(250),
            Err(e) if e.kind() != std::io::ErrorKind::InvalidData => return Err(format!("config.json cannot be read: {e}")),
            _ => break,
        }
    }
    eprintln!("config.json is damaged. It is kept as config.damaged.json.");
    std::fs::rename(&file, root.join("config.damaged.json")).map_err(text)?;
    let kept = read(&spare).ok().flatten();
    if kept.is_some() { std::fs::copy(&spare, &file).map_err(text)?; } // in place at once: the next start must find it too
    eprintln!("{}", if kept.is_some() { "The settings from the last good start are used." } else { "Starting with standard settings." });
    Ok(kept.unwrap_or_else(|| json!({})))
}

/// Writes a file whole or not at all, also when the power goes in the middle.
pub fn write_whole(file: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut name = file.as_os_str().to_owned();
    name.push(".tmp");
    let new = PathBuf::from(name);
    let mut f = std::fs::File::create(&new)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&new, file)
}

/// Saves a little later, so that many changes at once are written once.
pub fn save() { app().save_at.store(ticks() + 500, Ordering::Relaxed); }
pub fn save_now() {
    let a = app();
    let mut config = lock(&a.config);
    a.save_at.store(0, Ordering::Relaxed);
    config["hue"] = lock(&a.hue.bridge).clone();
    config["fan"] = json!({ "ip": *lock(&a.fan.ip) });
    config["cool"] = a.cool.saved();
    config["lamps"] = json!(*lock(&a.lamps));
    config["air"] = json!(*lock(&a.air.units));
    config["home"] = lock(&a.home.place).clone();
    config["picture"] = lock(&a.picture).clone();
    config["view"] = lock(&a.view).clone();
    config["screen"] = a.live.followed().into();
    config["place"] = lock(&a.place).clone();
    config["mic"] = a.mic.saved();
    config["openrgb"] = a.rgb_program.saved();
    a.openrgb.saved(&mut config["openrgb"]);
    let spotify = a.media.spotify.saved();
    if !spotify.is_null() { config["spotify"] = spotify; }
    if let Some(dpi) = *lock(&a.mouse.wanted) { config["mouse"] = json!({ "dpi": dpi }); }
    config["found"] = json!(*lock(&a.found));
    config["names"] = a.engine.names();
    config["devfiles"] = crate::devfile::saved();
    config["games"] = a.games.saved();
    config["storage"] = a.storage.saved();
    config["state"] = a.engine.state();
    let written = serde_json::to_string_pretty(&*config).map_err(std::io::Error::from).and_then(|words| write_whole(&a.root.join("config.json"), &words));
    match written {
        Ok(()) => a.unsaved.store(0, Ordering::Relaxed),
        Err(e) => { // another program may hold the file: again in a moment
            if a.unsaved.fetch_add(1, Ordering::Relaxed) == 0 { eprintln!("Settings not saved: {e}"); }
            a.save_at.store(ticks() + 3000, Ordering::Relaxed);
        }
    }
}

// ---- What its owner adds and removes ----

fn start_lamp(spec: &Value) -> Res<()> {
    let a = app();
    let (info, device) = lamps::device(spec, &a.home)?;
    let id = info.id.clone();
    if a.engine.has(&id) { a.engine.remove(&id); }
    { let mut found = lock(&a.found); if !found.contains(&id) { found.push(id); } } // shown at once, also while it does not answer
    a.engine.add(Arc::new(Mutex::new(info)), device);
    Ok(())
}
impl App {
    /// Every lamp, and the air conditioners and plugs whose page is open, with whether it answers.
    pub fn things(&self) -> Vec<(Value, bool)> {
        let lamps = lock(&self.lamps).clone();
        lamps.into_iter().map(|l| { let on = self.engine.connected(l["id"].as_str().unwrap_or("")); (l, on) }).chain(self.air.asked()).collect()
    }
    /// Something that `again` found out about a lamp, air conditioner or plug. With a new address a lamp is started there.
    pub fn keep_about(&self, id: &str, key: &str, value: &str) {
        for list in [&self.lamps, &self.air.units] { for s in lock(list).iter_mut().filter(|s| s["id"] == id) { s[key] = value.into(); } }
        let lamp = lock(&self.lamps).iter().find(|l| l["id"] == id).cloned(); // none when its owner removed it meanwhile
        if let Some(lamp) = lamp.filter(|_| key == "ip") { if let Err(e) = start_lamp(&lamp) { eprintln!("{}: {e}", lamp["name"]); } }
        save();
    }
    /// Another lamp has the address of this one.
    pub fn leave_alone(&self, id: &str) {
        let Some(info) = self.engine.entries().iter().find(|e| lock(&e.info).id == id).map(|e| e.info.clone()) else { return };
        self.engine.remove(id);
        self.engine.add(info, Box::new(crate::again::Elsewhere));
    }
}
pub fn keep(list: &Mutex<Vec<Value>>, spec: Value) { let mut l = lock(list); l.retain(|s| s["id"] != spec["id"]); l.push(spec); }
/// The same thing under the id it has here, if it is here. The list is free while the thing is asked who it is: that takes
/// time, and everything else that needs the list would wait.
pub fn known(list: &Mutex<Vec<Value>>, spec: Value) -> Value {
    let kept = lock(list).clone();
    again::settle(spec, &kept)
}

/// Adds what answers at this address. A wrong address or kind changes nothing.
pub fn add(brand: &str, ip: &str) -> Res<()> {
    let a = app();
    match brand {
        "hue" => {
            let mut bridge = hue::pair(ip)?;
            let mut old = lock(&a.hue.bridge);
            if old["cert"] == bridge["cert"] && old["area"].is_string() { bridge["area"] = old["area"].take(); } // paired again, for quicker lamps
            *old = bridge;
            drop(old);
            *lock(&a.hue.error) = None;
            a.hue.refresh()?;
        }
        "blauberg" => a.fan.connect(ip)?,
        _ if lamps::knows(brand) => { let spec = known(&a.lamps, lamps::meet(brand, ip)?); start_lamp(&spec)?; keep(&a.lamps, spec); }
        _ if air::knows(brand) => { let spec = known(&a.air.units, air::meet(brand, ip)?); keep(&a.air.units, spec); }
        _ => return Err("Unknown kind of device".into()),
    }
    save_now();
    Ok(())
}

/// Writes a copy of the settings into the Downloads folder.
pub fn copy_settings() -> Res<Value> {
    let a = app();
    hand_out(&format!("KB.Setup copy {}", win::day()), &crate::backup::copy_of(&a.engine.state(), &lock(&a.view), &lock(&a.picture), &a.games.saved()))
}
/// Writes one saved scene to the Downloads folder, to give to someone else.
pub fn share_scene(id: &Value) -> Res<Value> {
    let room = app().engine.state();
    let scene = room["scenes"].as_array().into_iter().flatten().find(|s| s["id"] == *id).ok_or("That scene no longer exists")?;
    hand_out(&format!("KB.Setup scene {}", crate::backup::plain(scene["name"].as_str().unwrap_or(""))), &crate::backup::scene_of(scene))
}
fn hand_out(name: &str, what: &Value) -> Res<Value> {
    let folder = win::known_folder("Downloads").ok_or("The Downloads folder is not there")?;
    let file = crate::backup::write(&folder, name, what)?;
    Ok(json!({ "name": file.file_name().map(|n| n.to_string_lossy()) }))
}
/// Puts a copy in the place of the settings here. Devices, keys and sign-ins stay.
pub fn put_back(copy: &Value) -> Res<()> {
    let a = app();
    if a.games.active() { return Err("A game mode is on. Try again when the game is over".into()); }
    let room = crate::backup::room_of(copy, &a.engine.state())?;
    a.games.put_back(&copy["games"])?;
    a.engine.set(true, |_| Ok(room))?;
    *lock(&a.picture) = crate::server::picture_of(&copy["picture"]);
    let view = crate::server::view_of(&copy["view"]);
    crate::window::tint(a.port, crate::server::theme(&view));
    *lock(&a.view) = view;
    a.hue.resend(None);
    a.watch_live();
    save_now();
    Ok(())
}

/// The things in Home Assistant, and which of them are used here.
pub fn home_things() -> Res<Value> {
    let a = app();
    let used: Vec<Value> = lock(&a.lamps).iter().chain(lock(&a.air.units).iter()).map(|s| s["entity"].clone()).collect();
    Ok(home::useful(&a.home.states()?).into_iter().map(|mut t| { t["used"] = used.contains(&t["entity"]).into(); t }).collect())
}
pub fn use_home_thing(entity: &str, on: bool) -> Res<()> {
    let a = app();
    if !home::is_entity(entity) { return Err("Unknown device".into()); }
    let plain = entity.replace('.', "-");
    let id = format!("ha-{}", &plain[plain.len().saturating_sub(60)..]);
    if !on { return remove(&id); }
    let mut spec = home::useful(&[a.home.state(entity)?]).pop().ok_or("Home Assistant no longer knows it")?;
    (spec["id"], spec["brand"]) = (id.into(), "ha".into());
    if spec["domain"] == "light" { start_lamp(&spec)?; keep(&a.lamps, spec); } else {
        spec["kind"] = match spec["domain"].as_str() { Some("climate") => "ac", Some("switch") => "plug", Some(other) => other, None => "plug" }.to_string().into();
        keep(&a.air.units, spec);
    }
    save_now();
    Ok(())
}

pub fn remove(id: &str) -> Res<()> {
    let a = app();
    match id {
        "hue" => a.hue.forget(),
        "blauberg" => { a.fan.forget(); a.cool.forget(); }
        "home" => {
            let ids: Vec<String> = lock(&a.lamps).iter().chain(lock(&a.air.units).iter()).filter(|s| s["brand"] == "ha").filter_map(|s| s["id"].as_str().map(str::to_string)).collect();
            for id in ids { remove(&id)?; }
            *lock(&a.home.place) = json!({});
        }
        _ => {
            if lock(&a.lamps).iter().any(|l| l["id"] == id) { a.engine.remove(id); }
            lock(&a.lamps).retain(|l| l["id"] != id);
            lock(&a.air.units).retain(|u| u["id"] != id);
            a.engine.forget_name(id);
            lock(&a.found).retain(|f| f != id); // one on the desk is back as soon as it is plugged in again
        }
    }
    a.watch_live();
    save_now();
    Ok(())
}

pub fn rename(id: &str, name: &str) -> Res<()> {
    let a = app();
    let name: String = name.trim().chars().take(40).collect();
    if name.is_empty() { return Err("Give it a name".into()); }
    for list in [&a.lamps, &a.air.units] { for s in lock(list).iter_mut().filter(|s| s["id"] == id) { s["name"] = name.clone().into(); } }
    if id.starts_with("rgb-") || lock(&a.lamps).iter().any(|l| l["id"] == id) {
        for e in a.engine.entries() { let mut i = lock(&e.info); if i.id == id { i.name = name.clone(); } }
        a.openrgb.rename(id, &name);
        a.engine.forget_name(id); // it has its own place for the name
    } else { a.engine.call(id, &name); }
    save();
    Ok(())
}

// ---- Every change to the lights goes through here ----

pub fn show_scene(id: &str) -> Res<()> {
    let a = app();
    a.engine.set(true, |s| state::apply_scene(s, id))?;
    changed();
    Ok(())
}
pub fn set_power(power: bool) {
    let _ = app().engine.set(true, |s| { let mut s = s.clone(); s["power"] = power.into(); Ok(s) });
    changed();
}
fn changed() {
    app().watch_live();
    save();
    app().hue.resend(None);
}

/// What a game mode changes and how it puts that back.
struct Here;
impl Room for Here {
    fn look(&self) -> Value {
        let state = app().engine.state();
        LOOK.iter().chain(&["power", "scene", "devices", "hue"]).map(|k| (k.to_string(), state[*k].clone())).collect::<Map<_, _>>().into()
    }
    fn show(&self, id: &str) -> Res<()> { if id == "off" { set_power(false); Ok(()) } else { show_scene(id) } }
    fn restore(&self, look: &Value) {
        let _ = app().engine.set(true, |s| {
            let mut s = s.clone();
            for (k, v) in look.as_object().into_iter().flatten() { s[k] = v.clone(); }
            Ok(s)
        });
        changed();
    }
    fn close(&self, program: &str, keep_playing: bool) { if keep_playing { win::trim(program) } else { win::close(program) } }
    fn save(&self) { save(); }
    fn heard(&self) -> Res<Vec<(String, f64, f64)>> { app().media.heard() }
    fn set_volume(&self, program: &str, level: f64) -> Res<()> { app().media.set(program, level) }
    fn dpi(&self) -> Res<i64> {
        let now = app().mouse.dpi().or_else(|e| crate::devfile::dpi().map_err(|_| e))?;
        Ok(now["dpi"].as_i64().ok_or("Choose a DPI on the Mouse page once. This mouse does not say which one it has, so there would be no way back")?)
    }
    fn borrow_dpi(&self, dpi: i64) -> Res<()> { if app().mouse.connected() { app().mouse.borrow_dpi(dpi) } else { crate::devfile::borrow_dpi(dpi) } }
    fn return_dpi(&self, before: Option<i64>) -> Res<()> { app().mouse.return_dpi(before).and(crate::devfile::return_dpi(before)) }
}

impl App {
    pub fn watch_live(&self) { self.watch_for(self.engine.away()); }
    /// `dark`: the lights are off while nobody is at the PC. Then no light shows the screen or the sound, so neither is followed.
    fn watch_for(&self, dark: bool) -> state::Needs {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = lock(&ONE); // or a slower thread could bring back what an older state needed
        let ids = self.engine.ids();
        let mut needs = self.engine.with_state(|s| state::live_needs(s, &ids));
        if dark { (needs.screen, needs.quick, needs.audio) = (false, false, false); }
        needs.programs = self.games.watching();
        self.engine.light_only(self.games.keys());
        self.mic.watch(needs.mic.is_some());
        if self.mic.pretends() { needs.mic = None; } // the key belongs to the KB.Setup in use
        self.live.need(needs);
        needs
    }

    /// The text for "Something is wrong" on the page. See report.rs for what is left out.
    pub fn report(&self) -> String {
        let lamps = lock(&self.lamps).clone();
        let files = crate::devfile::files();
        let (state, hue, openrgb, program, spotify, games) = (self.engine.state(), self.hue.snapshot(), self.openrgb.snapshot(), self.rgb_program.snapshot(), self.media.spotify.snapshot(), self.games.snapshot());
        let found = lock(&self.found).clone();
        let devices: Vec<Value> = self.engine.snapshot(&found).as_array().into_iter().flatten().map(|d| {
            let id = d["id"].as_str().unwrap_or("");
            let lamp = lamps.iter().find(|l| l["id"] == d["id"]);
            let file = files.iter().find(|f| f.id() == id);
            let what = lamp.map_or(d["kind"].as_str().unwrap_or(id), |_| "lamp");
            let from = match (lamp, file) {
                (Some(l), _) => l["brand"].as_str().unwrap_or("").to_string(),
                (_, Some(f)) => format!("device file {:04x}-{:04x}{}", f.vid, f.pid, if f.checked { "" } else if f.own { " (own)" } else { " (not checked)" }),
                _ if id.starts_with("rgb-") => "through OpenRGB".into(),
                _ => "built in".into(),
            };
            json!({ "what": what, "from": from, "status": d["status"], "detail": d["detail"] })
        }).collect();
        let many = |v: &Value| v.as_array().map_or(0, Vec::len);
        let facts = json!({
            "version": crate::update::VERSION, "windows": win::version(), "language": win::registry_text(r"Control Panel\International", "LocaleName"), "pc": win::desk(), "devices": devices, "usb": crate::devfile::on_usb(),
            "state": { "power": state["power"], "effect": state["effect"], "brightness": state["brightness"] },
            "scenes": many(&state["scenes"]), "groups": many(&state["groups"]), "times": many(&state["schedule"]),
            "gameMode": games["auto"], "gameNow": !games["active"].is_null(),
            "openrgb": { "installed": program["installed"], "running": program["running"], "connected": openrgb["connected"], "error": program["error"] },
            "hue": { "paired": hue["paired"], "quick": hue["quick"], "lamps": many(&hue["lights"]), "error": hue["error"] },
            "home": self.home.snapshot()["connected"], "spotify": { "connected": spotify["connected"], "error": spotify["error"] },
            "helper": *lock(&self.live.error), "update": self.updates.snapshot()["error"],
        });
        let words = |name: &str| std::env::var(name).ok();
        let own: Vec<String> = ["USERNAME", "COMPUTERNAME", "USERDOMAIN"].iter().filter_map(|n| words(n)).collect();
        let private = crate::report::private(&[&lock(&self.config).clone(), &json!(lamps), &hue["lights"], &self.engine.names(), &state, &self.air.list()], &own);
        let log = |name: &str| std::fs::read(self.root.join(name)).map(|b| crate::report::end_of(&b, 20_000)).unwrap_or_default();
        crate::report::write(&facts, &[("What went wrong since the start", &log("room-lights.log")), ("What went wrong the time before", &log("room-lights.old.log"))], &private)
    }

    pub fn snapshot(&self) -> Value {
        let mut openrgb = self.openrgb.snapshot();
        openrgb["program"] = self.rgb_program.snapshot();
        let added: Vec<Value> = lock(&self.lamps).iter().map(|l| l["id"].clone()).collect();
        let addresses: Vec<String> = lock(&self.lamps).iter().chain(lock(&self.air.units).iter()).filter_map(|s| Some(format!("{} {}", s["brand"].as_str()?, s["ip"].as_str()?))).collect();
        let linked = self.mouse.connected();
        let by_file = if linked { None } else { crate::devfile::dpi_mouse().map(|f| crate::devfile::FileDevice::info(&f)) };
        let mouse = self.engine.name_of(&by_file.clone().unwrap_or_else(|| lock(&self.mouse.info).clone()));
        let found = lock(&self.found).clone(); // a copy: a device that connects holds itself and waits for the list
        json!({
            "state": self.engine.state(),
            "devices": self.engine.snapshot(&found),
            "unsaved": self.unsaved.load(Ordering::Relaxed) > 2,
            "away": self.engine.away(),
            "fading": self.engine.fading(),
            "counting": self.engine.counting(),
            "helperError": *lock(&self.live.error),
            "hue": self.hue.snapshot(),
            "openrgb": openrgb,
            "added": added,
            "addresses": addresses,
            "air": self.air.list(),
            "home": self.home.snapshot(),
            "mouse": { "connected": linked || by_file.is_some(), "name": mouse },
            "picture": lock(&self.picture).clone(),
            "view": lock(&self.view).clone(),
            "pc": win::desk(),
            "screens": self.live.screens(),
            "sun": crate::sun::snapshot(&lock(&self.place)),
            "fan": self.fan.snapshot(),
            "cool": self.cool.snapshot(),
            "mic": self.mic.snapshot(self.live.mic_taken.load(Ordering::Relaxed)),
            "games": self.games.snapshot(),
            "spotify": self.media.spotify.snapshot(),
            "youtube": { "connected": self.media.youtube.connected() },
            "update": self.updates.snapshot(),
            "extension": self.root.join("chrome-extension").to_string_lossy(),
        })
    }

    /// Every second: the schedule, slow fades, and dark while nobody uses the PC.
    fn tick(&self, last_minute: &mut String, last: &mut u64) {
        if self.engine.settle(ticks()) { self.hue.resend(None); save(); }
        self.games.tick(self.live.programs(), ticks());
        // A controller does not count as use, so a game keeps the lights on by itself.
        let limit = self.engine.with_state(|s| s["away"].as_u64().unwrap_or(0)) * 60;
        let away = !self.games.active() && limit > 0 && self.live.idle() >= limit;
        if self.engine.away() && !away && self.watch_for(false).screen {
            // Someone is back: the lights come on with the first picture of the screen, or they would begin in a wrong colour.
            for _ in 0..15 { if self.live.readings().screen.is_some() { break; } sleep(20); }
        }
        self.engine.set_away(away);
        self.watch_live();
        let (time, minute, day) = win::clock();
        if minute == *last_minute { return; }
        *last_minute = minute;
        let sun = crate::sun::today(&lock(&self.place));
        let schedule = self.engine.with_state(|s| state::with_sun(s, sun));
        let mut due = state::due_now(&schedule, &time, day);
        let slept = now().saturating_sub(std::mem::replace(last, now())) / 60_000; // the PC was asleep, or the clock jumped
        if due.is_empty() && slept > 1 { due = state::missed(&schedule, &time, day, slept.min(CATCH_UP) as i64); }
        for entry in due {
            if let Err(e) = self.run_scheduled(&entry) { eprintln!("Schedule: {e}"); } // its scene was deleted
        }
    }

    fn run_scheduled(&self, entry: &Value) -> Res<()> {
        let was_on = self.engine.with_state(|s| s["power"] == true);
        let (action, fade) = (entry["action"].as_str().unwrap_or(""), entry["fade"].as_i64().unwrap_or(0));
        if let Some(wishes) = fan::scheduled(action) {
            // On its own thread, as the fan can take some seconds to answer and the lights go on meanwhile.
            spawn(move || for wish in wishes { if let Err(e) = app().fan.set(&wish) { eprintln!("Schedule: {e}"); break; } });
            return Ok(());
        }
        if action == "off" {
            if fade > 0 && was_on { self.engine.start_ramp(false, fade); } else { set_power(false); }
            return Ok(());
        }
        if action == "on" { set_power(true); } else { show_scene(action)?; }
        if fade > 0 && !was_on { self.engine.start_ramp(true, fade); }
        Ok(())
    }
}

pub fn quit() -> ! {
    let a = app();
    save_now();
    a.engine.stop();
    a.openrgb.stop();
    a.rgb_program.stop();
    std::process::exit(0);
}

/// Starts the drivers this desk needs: for what is plugged in, and for what has been before. The rest takes no part.
fn watch_desk() {
    let a = app();
    crate::learn::tidy();
    let known = lock(&a.found).clone();
    let here = devices::present();
    for id in ["keyboard", "mouse", "mousepad", "controller", "pclogo"] {
        if a.engine.has(id) || !(here.contains(&id) || known.iter().any(|k| k == id)) { continue; }
        let info = |i| Arc::new(Mutex::new(i));
        match id {
            "keyboard" => { let i = info(Keyboard::info()); a.engine.add(i.clone(), Box::new(Keyboard::new(i))); }
            "mouse" => a.engine.add(a.mouse.info.clone(), Box::new(a.mouse.clone())),
            "mousepad" => a.engine.add(info(Mousepad::info()), Box::new(Mousepad::default())),
            "controller" => { let i = info(Controller::info()); a.engine.add(i.clone(), Box::new(Controller::new(i))); }
            _ => a.engine.add(info(PcLogo::info()), Box::new(PcLogo::default())),
        }
    }
    for file in crate::devfile::present() {
        if a.engine.has(&file.id()) || crate::learn::busy_with(&file.id()) { continue; }
        a.engine.add(Arc::new(Mutex::new(crate::devfile::FileDevice::info(&file))), Box::new(crate::devfile::FileDevice::new(file)));
    }
    crate::hyperx::watch(&a.engine, a.openrgb.connected(), a.rgb_program.coming(), a.openrgb.calm());
}

/// Does this again and again. A mistake in this program that ends one round must not end all that come after it: it is in the log, and
/// after a minute it goes on.
fn for_ever(mut round: impl FnMut(), rest: impl Fn()) {
    const AFTER_ONE: u64 = if cfg!(test) { 10 } else { 60_000 };
    loop { if std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut round)).is_ok() { rest(); } else { sleep(AFTER_ONE); } }
}

/// Runs until asked to stop. Without devices, nothing on the desk, in the room or on the keyboard is touched.
pub fn serve(root: PathBuf, port: u16, with_devices: bool) -> Res<()> {
    let listener = server::listen(port)?; // also keeps a second copy from starting
    let mut config = load(&root)?;
    if !config["state"].is_object() { config["state"] = json!({}); } // changed by hand, or damaged
    if !with_devices { (config["state"]["keys"], config["state"]["mic"]) = (false.into(), "".into()); }
    let live = Arc::new(Live::default());
    live.remember(config["screen"].as_str().unwrap_or(""));
    let _ = live.on_key.set(Box::new(server::on_key));
    let engine = Engine::new(&config["state"], live.clone());
    let mouse = Arc::new(Mouse::new(config["mouse"]["dpi"].as_i64()));
    let home = Arc::new(Home::new(if config["home"].is_object() { config["home"].clone() } else { json!({}) }));
    let (adding, dropping) = (engine.clone(), engine.clone());
    let spotify = Spotify::new(config["spotify"].clone(), format!("http://127.0.0.1:{port}/spotify/callback"), Box::new(save));
    let bridge = if config["hue"].is_object() { config["hue"].clone() } else { json!({}) };
    let started = App {
        air: Air::new(&config["air"], home.clone()),
        home,
        lamps: Mutex::new(config["lamps"].as_array().cloned().unwrap_or_default()),
        picture: Mutex::new(if config["picture"].is_object() { config["picture"].clone() } else { json!({}) }),
        view: Mutex::new(crate::server::view_of(&config["view"])),
        place: Mutex::new(config["place"].clone()),
        rgb_program: Program::new(&root, &config["openrgb"]),
        port, root,
        found: Mutex::new(config["found"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect()),
        save_at: AtomicU64::new(0),
        live, engine, mouse,
        hue: Hue::new(bridge),
        fan: Fan::new(config["fan"]["ip"].as_str().unwrap_or(""), fan::PORT),
        cool: Cool::new(&config["cool"]),
        openrgb: OpenRgb::new(Box::new(move |info, device| {
            let (id, base) = { let i = lock(&info); (i.id.clone(), i.part_of.clone()) };
            if let Some(base) = base { let _ = adding.adjust(|s| Ok(state::inherit(s, &base, &id))); }
            adding.add(info, device);
        }), Box::new(move |id| dropping.remove(id)), openrgb::PORT),
        media: Media { sound: Sound::default(), spotify: Arc::new(spotify), youtube: YouTube::new() },
        mic: Mic::new(&config["mic"], !with_devices),
        games: Games::new(&config["games"], Box::new(Here)),
        updates: Updates::default(),
        storage: Storage::new(&config["storage"]),
        unsaved: AtomicU64::new(0),
        config: Mutex::new(config),
    };
    started.openrgb.remember(&lock(&started.config)["openrgb"]);
    started.engine.remember_names(&lock(&started.config)["names"]);
    crate::devfile::remember(&lock(&started.config)["devfiles"]);
    let _ = APP.set(started);
    let a = app();
    crate::devfile::reload();
    let _ = a.engine.on_found.set(Box::new(|id| {
        let mut found = lock(&app().found);
        if !found.iter().any(|f| f == id) { found.push(id.into()); save(); }
    }));
    println!("KB.Setup on http://127.0.0.1:{port}");
    if with_devices {
        for spec in lock(&a.lamps).clone() { if let Err(e) = start_lamp(&spec) { eprintln!("{}: {e}", spec["name"]); } }
        spawn(|| for_ever(watch_desk, || sleep(3000)));
        spawn(|| app().rgb_program.run(&app().openrgb));
        spawn(|| app().hue.run(&app().engine, &app().live));
        spawn(|| app().hue.run_fast(&app().engine, &app().live, crate::stream::PORT, save));
        spawn(|| app().fan.run());
        spawn(|| app().cool.run());
        spawn(again::run);
        spawn(|| app().openrgb.run());
    }
    spawn(|| app().updates.run());
    spawn(|| for_ever(|| {
        let at = app().save_at.load(Ordering::Relaxed);
        if at != 0 && ticks() >= at { save_now(); }
    }, || sleep(250)));
    spawn(|| {
        let (mut minute, mut last) = (String::new(), now());
        // While the room is dark because nobody is here, it is looked more often whether someone is back.
        for_ever(|| app().tick(&mut minute, &mut last), || for _ in 0..4 { sleep(250); if app().engine.away() && app().live.idle() == 0 { break; } });
    });
    server::run(&listener);
    Err(text("The page can no longer be served"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fault_in_one_round_does_not_end_the_next_ones() {
        let (said, heard) = std::sync::mpsc::channel();
        let mut rounds = 0;
        spawn(move || for_ever(|| { rounds += 1; if rounds == 2 { panic!("a fault that the test makes"); } let _ = said.send(rounds); }, || sleep(5)));
        let heard: Vec<i32> = (0..3).map(|_| heard.recv_timeout(std::time::Duration::from_secs(5)).unwrap()).collect();
        assert_eq!(heard, [1, 3, 4]);
    }

    #[test]
    fn damaged_or_busy_settings_never_stop_it() {
        let root = std::env::temp_dir().join(format!("kbsetup-settings-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("config.json");
        assert_eq!(load(&root).unwrap(), json!({}), "the first start");
        write_whole(&file, r#"{"lamps":[1]}"#).unwrap();
        assert_eq!(load(&root).unwrap()["lamps"], json!([1]));
        for broken in [&b""[..], &[0; 400], b"{\"lamps\":[1", b"[]", &[0xff, 0xfe, 0x80]] {
            std::fs::write(&file, broken).unwrap();
            assert_eq!(load(&root).unwrap()["lamps"], json!([1]), "the copy from the last good start");
            assert_eq!(std::fs::read(root.join("config.damaged.json")).unwrap(), broken, "and the damaged one is kept");
            assert_eq!(load(&root).unwrap()["lamps"], json!([1]), "the start after that finds them too");
            std::fs::remove_file(&file).unwrap();
            assert_eq!(load(&root).unwrap()["lamps"], json!([1]), "the power went before the copy was in place");
            write_whole(&file, r#"{"lamps":[1]}"#).unwrap();
        }
        // Another program holds it for a moment.
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        std::thread::spawn(move || { sleep(700); drop(held); });
        assert_eq!(load(&root).unwrap()["lamps"], json!([1]));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
