//! Holds all parts together: settings on disk, the schedule, and what changes the lights.
use crate::update::Updates;
use crate::air::{self, Air};
use crate::devices::{self, Controller, Keyboard, Mouse, Mousepad, PcLogo};
use crate::engine::Engine;
use crate::fan::Fan;
use crate::games::{Games, Room};
use crate::home::{self, Home};
use crate::hue::{self, Hue};
use crate::lamps;
use crate::live::Live;
use crate::media::{Media, YouTube};
use crate::openrgb::{self, OpenRgb, Program};
use crate::sound::Sound;
use crate::spotify::Spotify;
use crate::storage::Storage;
use crate::state::{self, LOOK};
use crate::util::{lock, now, sleep, spawn, text, Res};
use crate::{fan, server, win};
use serde_json::{json, Map, Value};
use std::path::PathBuf;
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
    pub air: Air,
    pub home: Arc<Home>,
    lamps: Mutex<Vec<Value>>, // lights on the network that were added
    pub picture: Mutex<Value>, // what its owner changed in the picture of the desk, as { tower: false }
    pub view: Mutex<Value>, // how the page looks and where its cards are, see view_of
    pub openrgb: OpenRgb,
    pub rgb_program: Program,
    pub media: Media,
    pub games: Arc<Games>,
    pub updates: Updates,
    pub storage: Storage,
}

static APP: OnceLock<App> = OnceLock::new();
pub fn app() -> &'static App { APP.get().expect("started") }

fn load(file: &PathBuf) -> Res<Value> {
    match std::fs::read_to_string(file) {
        Ok(text) => serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok().filter(Value::is_object).ok_or_else(|| "config.json is damaged".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(format!("config.json cannot be read: {e}")),
    }
}

/// Saves a little later, so that many changes at once are written once.
pub fn save() { app().save_at.store(now() + 500, Ordering::Relaxed); }
pub fn save_now() {
    let a = app();
    let mut config = lock(&a.config);
    a.save_at.store(0, Ordering::Relaxed);
    config["hue"] = lock(&a.hue.bridge).clone();
    config["fan"] = json!({ "ip": *lock(&a.fan.ip) });
    config["lamps"] = json!(*lock(&a.lamps));
    config["air"] = json!(*lock(&a.air.units));
    config["home"] = lock(&a.home.place).clone();
    config["picture"] = lock(&a.picture).clone();
    config["view"] = lock(&a.view).clone();
    config["openrgb"] = a.rgb_program.saved();
    a.openrgb.saved(&mut config["openrgb"]);
    let spotify = a.media.spotify.saved();
    if !spotify.is_null() { config["spotify"] = spotify; }
    if let Some(dpi) = *lock(&a.mouse.wanted) { config["mouse"] = json!({ "dpi": dpi }); }
    config["found"] = json!(*lock(&a.found));
    config["games"] = a.games.saved();
    config["storage"] = a.storage.saved();
    config["state"] = a.engine.state();
    let (file, new) = (a.root.join("config.json"), a.root.join("config.json.tmp"));
    let written = std::fs::write(&new, serde_json::to_string_pretty(&*config).unwrap_or_default()).and_then(|()| std::fs::rename(&new, &file));
    if let Err(e) = written { eprintln!("Settings not saved: {e}"); }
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
fn keep(list: &Mutex<Vec<Value>>, spec: Value) { let mut l = lock(list); l.retain(|s| s["id"] != spec["id"]); l.push(spec); }

/// Adds what answers at this address. A wrong address or kind changes nothing.
pub fn add(brand: &str, ip: &str) -> Res<()> {
    let a = app();
    match brand {
        "hue" => {
            let bridge = hue::pair(ip)?;
            *lock(&a.hue.bridge) = bridge;
            *lock(&a.hue.error) = None;
            a.hue.refresh()?;
        }
        "blauberg" => a.fan.connect(ip)?,
        _ if lamps::knows(brand) => { let spec = lamps::meet(brand, ip)?; start_lamp(&spec)?; keep(&a.lamps, spec); }
        _ if air::knows(brand) => keep(&a.air.units, air::meet(brand, ip)?),
        _ => return Err("Unknown kind of device".into()),
    }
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
        "blauberg" => a.fan.forget(),
        "home" => {
            let ids: Vec<String> = lock(&a.lamps).iter().chain(lock(&a.air.units).iter()).filter(|s| s["brand"] == "ha").filter_map(|s| s["id"].as_str().map(str::to_string)).collect();
            for id in ids { remove(&id)?; }
            *lock(&a.home.place) = json!({});
        }
        _ => {
            if lock(&a.lamps).iter().any(|l| l["id"] == id) { a.engine.remove(id); }
            lock(&a.lamps).retain(|l| l["id"] != id);
            lock(&a.air.units).retain(|u| u["id"] != id);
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
    for e in a.engine.entries() { let mut i = lock(&e.info); if i.id == id { i.name = name.clone(); } }
    a.openrgb.rename(id, &name);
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
}

impl App {
    pub fn watch_live(&self) {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = lock(&ONE); // or a slower thread could bring back what an older state needed
        let mut needs = state::live_needs(&self.engine.state(), &self.engine.ids());
        needs.programs = self.games.watching();
        self.live.need(needs);
    }

    pub fn snapshot(&self) -> Value {
        let mut openrgb = self.openrgb.snapshot();
        openrgb["program"] = self.rgb_program.snapshot();
        let added: Vec<Value> = lock(&self.lamps).iter().map(|l| l["id"].clone()).collect();
        let mouse = lock(&self.mouse.info).name.clone();
        json!({
            "state": self.engine.state(),
            "devices": self.engine.snapshot(&lock(&self.found)),
            "away": self.engine.away(),
            "fading": self.engine.fading(),
            "helperError": *lock(&self.live.error),
            "hue": self.hue.snapshot(),
            "openrgb": openrgb,
            "added": added,
            "air": self.air.list(),
            "home": self.home.snapshot(),
            "mouse": { "connected": self.mouse.connected(), "name": mouse },
            "picture": lock(&self.picture).clone(),
            "view": lock(&self.view).clone(),
            "pc": win::desk(),
            "fan": self.fan.snapshot(),
            "games": self.games.snapshot(),
            "spotify": self.media.spotify.snapshot(),
            "youtube": { "connected": self.media.youtube.connected() },
            "update": self.updates.snapshot(),
            "extension": self.root.join("chrome-extension").to_string_lossy(),
        })
    }

    /// Every second: the schedule, slow fades, and dark while nobody uses the PC.
    fn tick(&self, last_minute: &mut String) {
        self.watch_live();
        if self.engine.settle(now()) { self.hue.resend(None); save(); }
        self.games.tick(self.live.programs(), now());
        // A controller does not count as use, so a game keeps the lights on by itself.
        let limit = self.engine.state()["away"].as_u64().unwrap_or(0) * 60;
        self.engine.set_away(!self.games.active() && limit > 0 && self.live.idle() >= limit);
        let (time, minute, day) = win::clock();
        if minute == *last_minute { return; }
        *last_minute = minute;
        for entry in state::due_now(&self.engine.state(), &time, day) {
            if let Err(e) = self.run_scheduled(&entry) { eprintln!("Schedule: {e}"); } // its scene was deleted
        }
    }

    fn run_scheduled(&self, entry: &Value) -> Res<()> {
        let was_on = self.engine.state()["power"] == true;
        let (action, fade) = (entry["action"].as_str().unwrap_or(""), entry["fade"].as_i64().unwrap_or(0));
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
}

/// Runs until asked to stop. Without devices, nothing on the desk, in the room or on the keyboard is touched.
pub fn serve(root: PathBuf, port: u16, with_devices: bool) -> Res<()> {
    let listener = server::listen(port)?; // also keeps a second copy from starting
    let mut config = load(&root.join("config.json"))?;
    if !with_devices { config["state"]["keys"] = false.into(); }
    let live = Arc::new(Live::default());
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
        rgb_program: Program::new(&root, &config["openrgb"]),
        port, root,
        found: Mutex::new(config["found"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect()),
        save_at: AtomicU64::new(0),
        live, engine, mouse,
        hue: Hue::new(bridge),
        fan: Fan::new(config["fan"]["ip"].as_str().unwrap_or(""), fan::PORT),
        openrgb: OpenRgb::new(Box::new(move |info, device| {
            let (id, base) = { let i = lock(&info); (i.id.clone(), i.part_of.clone()) };
            if let Some(base) = base { let _ = adding.adjust(|s| Ok(state::inherit(s, &base, &id))); }
            adding.add(info, device);
        }), Box::new(move |id| dropping.remove(id)), openrgb::PORT),
        media: Media { sound: Sound::default(), spotify: Arc::new(spotify), youtube: YouTube::new() },
        games: Games::new(&config["games"], Box::new(Here)),
        updates: Updates::default(),
        storage: Storage::new(&config["storage"]),
        config: Mutex::new(config),
    };
    started.openrgb.remember(&lock(&started.config)["openrgb"]);
    let _ = APP.set(started);
    let a = app();
    let _ = a.engine.on_found.set(Box::new(|id| {
        let mut found = lock(&app().found);
        if !found.iter().any(|f| f == id) { found.push(id.into()); save(); }
    }));
    println!("KB.Setup on http://127.0.0.1:{port}");
    if with_devices {
        for spec in lock(&a.lamps).clone() { if let Err(e) = start_lamp(&spec) { eprintln!("{}: {e}", spec["name"]); } }
        spawn(|| loop { watch_desk(); sleep(3000); });
        spawn(|| app().rgb_program.run(&app().openrgb));
        spawn(|| app().hue.run(&app().engine, &app().live));
        spawn(|| app().fan.run());
        spawn(|| app().openrgb.run());
    }
    spawn(|| app().updates.run());
    spawn(|| loop {
        sleep(250);
        let at = app().save_at.load(Ordering::Relaxed);
        if at != 0 && now() >= at { save_now(); }
    });
    spawn(|| { let mut minute = String::new(); loop { app().tick(&mut minute); sleep(1000); } });
    server::run(&listener);
    Err(text("The page can no longer be served"))
}
