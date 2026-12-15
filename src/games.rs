//! Game modes: when a game starts, the lights and volumes change to what was chosen for that kind of
//! game and unneeded programs are asked to close, unless they are playing sound. A browser that plays
//! a video keeps that window only. When the game ends, lights and volumes go back.
use crate::state::is_whole;
use crate::util::{compare, file_name, lock, now, sleep, spawn, stem, Res};
use crate::win::registry_text;
use regex_lite::{Regex, RegexBuilder};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

const MODES: [&str; 2] = ["multiplayer", "story"];
const OWED: u64 = 15_000; // how often to look for a program that still has to get its volume back
const LISTEN: u64 = 3000; // how long to listen for which programs are playing sound
const ENDED: u64 = 10_000; // a game is over when its window has been gone this long; launchers often restart it
const SETTLE: u64 = 600;
const BROWSERS: [&str; 14] = ["chrome", "msedge", "firefox", "opera", "opera_gx", "brave", "vivaldi", "zen", "arc", "librewolf", "waterfox", "floorp", "chromium", "thorium"];
/// Also in KB.Home's MediaVolume.cs.
const PLAYERS: [&str; 18] = ["spotify", "applemusic", "itunes", "tidal", "deezer", "amazon music", "qobuz", "youtube music", "youtube-music", "foobar2000", "musicbee", "aimp", "winamp",
    "vlc", "wmplayer", "microsoft.media.player", "plexamp", "cider"];
const CALLS: [&str; 17] = ["discord", "discordcanary", "discordptb", "vesktop", "ts3client_win64", "ts3client_win32", "teamspeak", "mumble", "ms-teams", "teams", "zoom", "skype", "slack",
    "telegram", "signal", "element", "guilded"];

fn group_of(program: &str) -> Option<&'static str> {
    if is_music(program) { Some("media") } else if CALLS.iter().any(|c| c.eq_ignore_ascii_case(program)) { Some("voice") } else { None }
}
fn is_browser(program: &str) -> bool { BROWSERS.iter().any(|b| b.eq_ignore_ascii_case(program)) }
/// Programs that play music or films. Games, calls and system sounds are something else.
pub fn is_music(program: &str) -> bool { is_browser(program) || PLAYERS.iter().any(|p| p.eq_ignore_ascii_case(program)) }

/// Ocean is calm and, unlike the effects that follow the screen, costs the game nothing.
fn defaults() -> Value {
    json!({ "multiplayer": { "light": "ocean", "media": 40, "voice": "keep", "close": [] }, "story": { "light": "movie", "media": 20, "voice": 40, "close": [] } })
}

fn any_case(pattern: &str) -> Regex { RegexBuilder::new(pattern).case_insensitive(true).build().expect("pattern") }
macro_rules! pattern { ($name:ident, $text:expr) => { static $name: LazyLock<Regex> = LazyLock::new(|| any_case($text)); }; }

// The first guess for a game that has not been sorted yet. The Games page can change it.
pattern!(TOGETHER, concat!("fortnite|valorant|rocket ?league|overwatch|roblox|minecraft|league of legends|counter-?strike|apex|dota|pubg|",
    "call of duty|battlefield|^rust$|rounds|bopl|crab game|among us|speedrunners|chicken horse|golf with|r\\.e\\.p\\.o|banana shooter|ea sports|",
    "auto pets|castle crashers|terraria|tmodloader|spiderheck|big walk|kovaak|lethal company|fall guys|brawlhalla|smite|witch ?it|meccha|",
    "marvel rivals|rainbow six|the finals|helldivers|warframe|destiny 2|tarkov|hunt: showdown|dead by daylight|sea of thieves|deep rock|palworld|valheim|dayz|^ark: |warcraft|",
    "final fantasy xiv|guild wars|elder scrolls online|lost ark|path of exile|halo infinite|splitgate|war thunder|world of tanks|world of warships|paladins|hearthstone|",
    "team fortress|left 4 dead|garry's mod|phasmophobia|content warning|iracing|trackmania|street fighter|tekken|mortal kombat|nba 2k|arc raiders|naraka|stumble guys|",
    "aim lab|teamfight|osu!|vrchat|rec room|unturned|7 days to die|risk of rain|overcooked|payday|insurgency|squad$|hell let loose|age of empires"));
pub fn guess(name: &str) -> &'static str { if TOGETHER.is_match(name) { "multiplayer" } else { "story" } }

pattern!(NOT_GAMES, "crash|redist|setup|install|unins|updater|anticheat|easyanti|battleye|wallpaper");
pattern!(STEAM, r"\\steamapps\\common\\");
pattern!(JAVA_GAMES, "minecraft|lunarclient|badlion|curseforge|4297127D64EC6");
// Games kept in a folder of their own below one of these, and folders there that are no games.
pattern!(SHELVES, r"\\(?:Epic Games|Riot Games|XboxGames|EA Games|Ubisoft Game Launcher\\games|GOG Galaxy\\Games)\\([^\\]+)\\");
pattern!(NO_GAME_FOLDERS, "^(Launcher|Riot Client|GameSave|Epic Online Services|Minecraft Launcher|DirectXRedist|itchio)$");

#[derive(Clone, Debug, PartialEq)]
pub struct Game { pub key: String, pub name: String }
fn named(name: &str) -> Game { Game { key: name.to_lowercase(), name: name.into() } }
#[derive(Clone)]
pub struct SteamGame { pub game: Game, pub folder: String }

/// Which game a program file belongs to.
pub fn game_of(file: &str, steam: &[SteamGame]) -> Option<Game> {
    let exe = file_name(file).to_lowercase();
    if NOT_GAMES.is_match(&exe) { return None; }
    let lower = file.to_lowercase();
    if let Some(own) = steam.iter().find(|g| lower.starts_with(&g.folder)) { return Some(own.game.clone()); }
    if STEAM.is_match(file) { return None; } // Wallpaper Engine and Steam's own files
    match exe.as_str() {
        "robloxplayerbeta.exe" => return Some(named("Roblox")),
        "overwatch.exe" => return Some(named("Overwatch")),
        "javaw.exe" if JAVA_GAMES.is_match(file) => return Some(named("Minecraft")),
        _ => {}
    }
    let folder = SHELVES.captures(file)?.get(1)?.as_str();
    if NO_GAME_FOLDERS.is_match(folder) { return None; }
    Some(named(match folder.to_lowercase().as_str() {
        "rocketleague" => "Rocket League",
        "minecraft for windows" => "Minecraft",
        "witchit" => "Witch It",
        "aplaguetale" => "A Plague Tale",
        _ => folder,
    }))
}

pub struct SteamEntry { pub id: String, pub name: String, pub folder: String, pub size: u64, pub played: u64 }
/// One of Steam's folders with games, its "steamapps". `complete` is false when a game in it could not be read.
pub struct Library { pub folder: PathBuf, pub games: Vec<SteamEntry>, pub complete: bool }
/// Steam's shared files and Wallpaper Engine.
pub fn not_a_game(id: &str) -> bool { id == "228980" || id == "431960" }

pub fn steam_libraries() -> Vec<Library> {
    let Some(home) = registry_text("Software\\Valve\\Steam", "SteamPath") else { return Vec::new() }; // no Steam here
    let libraries = std::fs::read_to_string(format!("{home}/steamapps/libraryfolders.vdf")).unwrap_or_default();
    let path = Regex::new("\"path\"\\s+\"(.*?)\"").expect("pattern");
    let parts = ["appid", "name", "installdir", "SizeOnDisk", "LastPlayed"].map(|key| any_case(&format!("\"{key}\"\\s+\"(.*?)\"")));
    path.captures_iter(&libraries).filter_map(|c| {
        let folder = PathBuf::from(format!("{}\\steamapps", c[1].replace("\\\\", "\\").trim_end_matches('\\')));
        let mut library = Library { games: Vec::new(), complete: true, folder };
        for file in std::fs::read_dir(&library.folder).ok()? {
            let Ok(file) = file else { library.complete = false; continue };
            let name = file.file_name().to_string_lossy().into_owned();
            if !name.starts_with("appmanifest_") || !name.ends_with(".acf") { continue; }
            let text = std::fs::read_to_string(file.path()).unwrap_or_default();
            let [id, name, folder, size, played] = std::array::from_fn(|i| parts[i].captures(&text).map(|c| c[1].to_string()).unwrap_or_default());
            if id.is_empty() || folder.is_empty() { library.complete = false; continue; }
            let name = if name.is_empty() || name.starts_with("appid_") { folder.clone() } else { name };
            library.games.push(SteamEntry { id, name, folder, size: size.parse().unwrap_or(0), played: played.parse::<u64>().unwrap_or(0) * 1000 });
        }
        Some(library)
    }).collect()
}
fn steam_games() -> Vec<SteamGame> {
    steam_libraries().into_iter().flat_map(|l| {
        let common = format!("{}\\common", l.folder.display());
        l.games.into_iter().filter(|g| !not_a_game(&g.id)).map(|g| SteamGame { game: Game { key: format!("steam-{}", g.id), name: g.name }, folder: format!("{common}\\{}\\", g.folder).to_lowercase() }).collect::<Vec<_>>()
    }).collect()
}

/// Games of other shops that lie in the usual folders.
pub fn other_folders() -> Vec<(Game, PathBuf)> {
    let programs = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    [programs.as_str(), "C:"].iter().flat_map(|r| ["Epic Games", "Riot Games", "XboxGames", "EA Games"].map(|s| format!("{r}\\{s}"))).flat_map(|root| {
        let folders: Vec<_> = std::fs::read_dir(&root).into_iter().flatten().flatten().filter(|d| d.path().is_dir()).collect();
        folders.into_iter().filter_map(move |d| Some((game_of(&format!("{root}\\{}\\x.exe", d.file_name().to_string_lossy()), &[])?, d.path())))
    }).collect()
}
fn other_games() -> Vec<Game> { other_folders().into_iter().map(|(game, _)| game).collect() }

fn same(a: f64, b: f64) -> bool { (a - b).abs() < 0.011 } // volumes

/// Parts of Windows and of this setup, which a mode must never close.
const NOT_CLOSABLE: [&str; 11] = ["explorer", "kb.home", "applicationframehost", "textinputhost", "systemsettings", "taskmgr", "shellexperiencehost",
    "searchhost", "startmenuexperiencehost", "lockapp", "kb.setup"];
pub fn closable(name: &str) -> bool { !NOT_CLOSABLE.contains(&name.to_lowercase().as_str()) }
fn is_program(v: &Value) -> bool {
    v.as_str().is_some_and(|s| (1..=80).contains(&s.encode_utf16().count()) && !s.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|', '\r', '\n', '\t']) && closable(s))
}
fn rule(key: &str, v: &Value) -> bool {
    match key {
        "light" => crate::state::is_id(v), // 'keep', 'off' or a scene id
        "media" | "voice" => *v == "keep" || is_whole(v, 0, 100),
        "close" => v.as_array().is_some_and(|a| a.len() <= 30 && a.iter().all(is_program)),
        _ => false,
    }
}

/// What the modes act on.
pub trait Room: Send + Sync {
    fn look(&self) -> Value;
    fn show(&self, id: &str) -> Res<()>;
    fn restore(&self, look: &Value);
    fn close(&self, program: &str, keep_playing: bool);
    fn save(&self);
    /// Programs with sound as (id, volume from 0 to 1, how loud now).
    fn heard(&self) -> Res<Vec<(String, f64, f64)>>;
    fn set_volume(&self, program: &str, level: f64) -> Res<()>;
}

#[derive(Default)]
struct Watch { looked: bool, strange: Vec<String>, ignored: Option<String>, last_seen: Option<u64>, next_look: u64 }

pub struct Games {
    /// auto; types: game key to 'multiplayer', 'story' or 'none'; seen: games met that are in no library, key to name; modes;
    /// owed: volumes to put back once their program is open again, { before, set };
    /// active: kept on disk, so that a restart in the middle of a game still puts things back.
    data: Mutex<Value>,
    room: Box<dyn Room>,
    notes: Mutex<Vec<String>>,
    steam: Mutex<Vec<SteamGame>>,
    library: fn() -> Vec<SteamGame>, // reads Steam's list; a test gives its own
    watch: Mutex<Watch>,
    turn: Mutex<()>,
    working: AtomicUsize,
    listen: u64,
}

impl Games {
    pub fn new(saved: &Value, room: Box<dyn Room>) -> Arc<Games> { Arc::new(Self::with(saved, room, LISTEN)) }
    fn with(saved: &Value, room: Box<dyn Room>, listen: u64) -> Games {
        let mut modes = defaults();
        for m in MODES { for (k, v) in modes[m].as_object_mut().unwrap() { if let Some(own) = saved["modes"][m].get(k.as_str()) { *v = own.clone(); } } }
        let map = |key: &str| if saved[key].is_object() { saved[key].clone() } else { json!({}) };
        let data = json!({ "auto": saved["auto"] != false, "types": map("types"), "seen": map("seen"), "modes": modes, "owed": map("owed"), "active": saved["active"] });
        Games {
            data: Mutex::new(data), room, notes: Mutex::default(), steam: Mutex::default(), library: steam_games, watch: Mutex::default(), turn: Mutex::default(),
            working: AtomicUsize::new(0), listen,
        }
    }

    pub fn saved(&self) -> Value { lock(&self.data).clone() }
    pub fn active(&self) -> bool { !lock(&self.data)["active"].is_null() }
    fn busy(&self) -> bool { self.working.load(Ordering::SeqCst) > 0 }
    /// Whether it has to be known which programs are open.
    pub fn watching(&self) -> bool {
        let d = lock(&self.data);
        d["auto"] == true || (d["active"].is_object() && d["active"]["manual"] != true) || d["owed"].as_object().is_some_and(|o| !o.is_empty())
    }

    /// Read again each time the page opens, as games come and go.
    pub fn library(&self) -> Value {
        let steam = (self.library)();
        *lock(&self.steam) = steam.clone();
        let data = self.saved();
        let mut all: HashMap<String, String> = HashMap::new();
        let seen = data["seen"].as_object().into_iter().flatten().map(|(k, v)| Game { key: k.clone(), name: v.as_str().unwrap_or("").into() });
        for g in steam.into_iter().map(|s| s.game).chain(other_games()).chain(seen) { all.insert(g.key, g.name); }
        let mut list: Vec<_> = all.into_iter().collect();
        list.sort_by(|a, b| compare(&a.1, &b.1));
        list.into_iter().map(|(key, name)| { let kind = type_of(&data, &key, &name); json!({ "key": key, "name": name, "type": kind }) }).collect()
    }

    pub fn snapshot(&self) -> Value {
        let d = lock(&self.data);
        let a = &d["active"];
        let active = if a.is_null() { Value::Null } else { json!({ "mode": a["mode"], "name": a["name"], "manual": a["manual"] }) };
        json!({ "auto": d["auto"], "modes": d["modes"], "busy": self.busy(), "notes": *lock(&self.notes), "active": active })
    }

    /// One change at a time. Counted as busy from the moment it is asked for.
    fn in_turn<T>(&self, work: impl FnOnce() -> T) -> T {
        self.working.fetch_add(1, Ordering::SeqCst);
        let result = { let _turn = lock(&self.turn); work() };
        self.working.fetch_sub(1, Ordering::SeqCst);
        result
    }
    fn soon(self: &Arc<Self>, work: impl FnOnce(&Games) + Send + 'static) {
        self.working.fetch_add(1, Ordering::SeqCst);
        let me = self.clone();
        spawn(move || {
            me.in_turn(|| work(&me));
            me.working.fetch_sub(1, Ordering::SeqCst);
        });
    }

    /// programs: the files of all programs with a window, or none while that is unknown.
    pub fn tick(self: &Arc<Self>, programs: Option<Vec<String>>, now: u64) {
        let Some(programs) = programs.filter(|_| !self.busy() && self.watching()) else { return };
        let data = self.saved();
        self.pay_back(&data, &programs, now);
        let mut w = lock(&self.watch);
        if !w.looked {
            w.looked = true;
            if lock(&self.steam).is_empty() { *lock(&self.steam) = (self.library)(); }
        }
        // A game that was installed since: the list is read again, once for each program that is in none of its folders.
        let strange: Vec<String> = { let steam = lock(&self.steam); programs.iter().map(|p| p.to_lowercase()).filter(|p| p.contains("\\steamapps\\common\\") && !steam.iter().any(|g| p.starts_with(&g.folder)) && !w.strange.contains(p)).collect() };
        if !strange.is_empty() && w.strange.len() < 500 {
            w.strange.extend(strange);
            *lock(&self.steam) = (self.library)();
        }
        let running: Vec<Game> = { let steam = lock(&self.steam); programs.iter().filter_map(|p| game_of(p, &steam)).collect() };
        if w.ignored.as_ref().is_some_and(|i| !running.iter().any(|g| g.key == *i)) { w.ignored = None; }
        let active = &data["active"];
        if active.is_object() {
            if active["manual"] == true { return; }
            if running.iter().any(|g| active["key"] == g.key.as_str()) { w.last_seen = Some(now); }
            else if now.saturating_sub(*w.last_seen.get_or_insert(now)) >= ENDED {
                w.ignored = active["key"].as_str().map(str::to_string);
                w.last_seen = None;
                self.soon(|me| if me.active() { me.undo() });
            }
            return;
        }
        if data["auto"] != true { return; }
        let Some(game) = running.into_iter().find(|g| Some(&g.key) != w.ignored.as_ref() && type_of(&data, &g.key, &g.name) != "none") else { return };
        w.last_seen = Some(now);
        if !game.key.starts_with("steam-") { lock(&self.data)["seen"][&game.key] = game.name.as_str().into(); }
        let mode = type_of(&data, &game.key, &game.name);
        self.soon(move |me| me.begin(&mode, Some(&game)));
    }

    /// A program that was closed during the game comes back with the mode's volume, as Windows remembers it.
    fn pay_back(self: &Arc<Self>, data: &Value, programs: &[String], now: u64) {
        let Some(owed) = data["owed"].as_object().filter(|o| !o.is_empty()) else { return };
        let mut w = lock(&self.watch);
        if data["active"].is_object() || now < w.next_look || !programs.iter().any(|p| owed.keys().any(|id| id.eq_ignore_ascii_case(stem(p)))) { return; }
        w.next_look = now + OWED;
        self.soon(|me| if me.settle_debts().is_ok() { me.room.save() }); // otherwise tried again later
    }

    /// Gives back the volumes that are owed and whose program has sound open, unless they were changed by hand.
    fn settle_debts(&self) -> Res<()> {
        for (id, level, _) in self.room.heard()? {
            let debt = lock(&self.data)["owed"][&id].clone();
            let (Some(before), Some(set)) = (debt["before"].as_f64(), debt["set"].as_f64()) else { continue };
            if same(level, set) { self.room.set_volume(&id, before)?; }
            remove(&mut lock(&self.data)["owed"], &id);
        }
        Ok(())
    }

    pub fn start(&self, mode: &str) -> Res<()> {
        if !MODES.contains(&mode) { return Err("Unknown game mode".into()); }
        self.in_turn(|| self.begin(mode, None));
        Ok(())
    }

    fn part(&self, what: &str, work: impl FnOnce() -> Res<()>) { if let Err(e) = work() { lock(&self.notes).push(format!("{what}: {e}")); } }
    fn active_set(&self, side: &str, key: &str, value: Value) { lock(&self.data)["active"][side][key] = value; }

    fn begin(&self, mode: &str, game: Option<&Game>) {
        if self.active() {
            self.undo();
            sleep(SETTLE); // until the mixer reports the volumes just put back
        }
        let want = {
            let mut d = lock(&self.data);
            d["active"] = json!({ "mode": mode, "key": game.map(|g| &g.key), "name": game.map(|g| &g.name), "manual": game.is_none(), "before": {}, "set": {} });
            d["modes"][mode].clone()
        };
        lock(&self.notes).clear();
        self.part("Lights", || {
            let light = want["light"].as_str().unwrap_or("keep");
            if light == "keep" { return Ok(()); }
            let before = self.room.look();
            self.room.show(light)?;
            self.active_set("before", "look", before);
            self.active_set("set", "look", self.room.look());
            Ok(())
        });
        self.room.save();
        let close: Vec<String> = want["close"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
        let mut closing: Vec<String> = Vec::new();
        self.part("Closing programs", || {
            if close.is_empty() { return Ok(()); }
            let playing = self.playing()?;
            for name in &close {
                if !playing.contains(&name.to_lowercase()) { self.room.close(name, false); closing.push(name.clone()); }
                else if is_browser(name) { self.room.close(name, true); }
            }
            Ok(())
        });
        self.part("Volume", || {
            if want["media"] == "keep" && want["voice"] == "keep" { return Ok(()); }
            let heard = self.room.heard()?;
            self.active_set("before", "levels", json!({}));
            self.active_set("set", "levels", json!({}));
            for (id, now_at, _) in heard {
                let Some(most) = group_of(&id).and_then(|g| want[g].as_f64()) else { continue };
                if closing.contains(&id) { continue; }
                let debt = remove(&mut lock(&self.data)["owed"], &id).unwrap_or_default();
                let before = match (debt["before"].as_f64(), debt["set"].as_f64()) { (Some(b), Some(s)) if same(now_at, s) => b, _ => now_at };
                let level = before.min(most / 100.0); // only ever turned down
                if same(level, now_at) && same(level, before) { continue; }
                { // remembered before it is changed, so that it is put back even when the change is only half done
                    let mut d = lock(&self.data);
                    d["active"]["before"]["levels"][&id] = before.into();
                    d["active"]["set"]["levels"][&id] = level.into();
                }
                self.room.set_volume(&id, level)?;
            }
            Ok(())
        });
        self.room.save();
    }

    /// The programs that make a sound now, in lower case. Listens for a while, as speech has pauses.
    fn playing(&self) -> Res<HashSet<String>> {
        let mut found = HashSet::new();
        let until = now() + self.listen;
        loop {
            for (id, _, peak) in self.room.heard()? { if peak > 0.001 { found.insert(id.to_lowercase()); } }
            sleep(100);
            if now() >= until { return Ok(found); }
        }
    }

    /// Puts back only what is still as the mode left it. Whatever was changed by hand meanwhile stays.
    fn undo(&self) {
        let active = lock(&self.data)["active"].take();
        let (before, set) = (&active["before"], &active["set"]);
        lock(&self.notes).clear();
        if set["look"].is_object() && self.room.look() == set["look"] { self.room.restore(&before["look"]); }
        self.part("Volume", || {
            let Some(levels) = set["levels"].as_object().filter(|l| !l.is_empty()) else { return Ok(()) };
            for (id, level) in levels { lock(&self.data)["owed"][id] = json!({ "before": before["levels"][id], "set": level }); }
            self.settle_debts()
        });
        self.room.save();
    }

    pub fn stop(&self) {
        if !self.active() { return; }
        {
            let mut w = lock(&self.watch);
            w.ignored = lock(&self.data)["active"]["key"].as_str().map(str::to_string); // switched off by hand in the middle of a game: leave that game alone
            w.last_seen = None;
        }
        self.in_turn(|| if self.active() { self.undo() });
    }

    /// The modes and kinds of games from a copy. Nothing is changed when something in it is invalid.
    pub fn put_back(&self, copy: &Value) -> Res<()> {
        let mut d = lock(&self.data);
        let mut next = d.clone();
        if copy["auto"].is_boolean() { next["auto"] = copy["auto"].clone(); }
        for m in MODES {
            for (key, value) in copy["modes"][m].as_object().into_iter().flatten() {
                if next["modes"][m].get(key.as_str()).is_none() { continue; }
                if !rule(key, value) { return Err(format!("The copy is damaged: Invalid value for {key}")); }
                next["modes"][m][key] = value.clone();
            }
        }
        for (key, kind) in copy["types"].as_object().into_iter().flatten().take(2000) {
            if key.encode_utf16().count() <= 100 && kind.as_str().is_some_and(|k| MODES.contains(&k) || k == "none") { next["types"][key] = kind.clone(); }
        }
        *d = next;
        Ok(())
    }

    pub fn change(&self, wish: &Value) -> Res<()> {
        let none = Map::new();
        let wish = wish.as_object().unwrap_or(&none);
        let mut d = lock(&self.data);
        if let Some(auto) = wish.get("auto") {
            if !auto.is_boolean() { return Err("Invalid value for auto".into()); }
            d["auto"] = auto.clone();
        }
        if let Some(game) = wish.get("game") {
            let key = game["key"].as_str().filter(|k| k.encode_utf16().count() <= 100);
            let kind = game["type"].as_str().filter(|t| MODES.contains(t) || *t == "none");
            let (Some(key), Some(kind)) = (key, kind) else { return Err("Invalid game".into()) };
            d["types"][key] = kind.into();
        }
        if let Some(mode) = wish.get("mode") {
            let Some(mode) = mode.as_str().filter(|m| MODES.contains(m)) else { return Err("Unknown game mode".into()) };
            let settings: Vec<_> = wish.iter().filter(|(k, _)| !["auto", "game", "mode"].contains(&k.as_str())).collect();
            for (key, value) in &settings { if !rule(key, value) { return Err(format!("Invalid value for {key}")); } }
            for (key, value) in settings { d["modes"][mode][key] = value.clone(); }
        }
        drop(d);
        self.room.save();
        Ok(())
    }
}

fn type_of(data: &Value, key: &str, name: &str) -> String { data["types"][key].as_str().unwrap_or_else(|| guess(name)).to_string() }
fn remove(map: &mut Value, key: &str) -> Option<Value> { map.as_object_mut().and_then(|m| m.shift_remove(key)) }

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Desk { look: Mutex<Value>, levels: Mutex<HashMap<String, (f64, f64)>>, closed: Mutex<Vec<(String, bool)>> }
    impl Room for Arc<Desk> {
        fn look(&self) -> Value { lock(&self.look).clone() }
        fn show(&self, id: &str) -> Res<()> { *lock(&self.look) = json!({ "scene": id }); Ok(()) }
        fn restore(&self, look: &Value) { *lock(&self.look) = look.clone(); }
        fn close(&self, program: &str, keep: bool) { lock(&self.closed).push((program.into(), keep)); if !keep { lock(&self.levels).remove(program); } }
        fn save(&self) {}
        fn heard(&self) -> Res<Vec<(String, f64, f64)>> { Ok(lock(&self.levels).iter().map(|(k, v)| (k.clone(), v.0, v.1)).collect()) }
        fn set_volume(&self, program: &str, level: f64) -> Res<()> { lock(&self.levels).get_mut(program).ok_or("gone")?.0 = level; Ok(()) }
    }
    fn settle(g: &Games) { for _ in 0..200 { sleep(10); if !g.busy() { return; } } panic!("still busy"); }
    fn level(d: &Desk, id: &str) -> f64 { lock(&d.levels)[id].0 }

    #[test]
    fn a_game_installed_since_the_start_is_found() {
        static READ: AtomicUsize = AtomicUsize::new(0);
        let game = |n: &str| SteamGame { game: Game { key: format!("steam-{n}"), name: n.into() }, folder: format!("d:\\steam\\steamapps\\common\\{n}\\") };
        let mut g = Games::with(&Value::Null, Box::new(Arc::new(Desk::default())), 50);
        g.library = || { READ.fetch_add(1, Ordering::SeqCst); vec![SteamGame { game: Game { key: "steam-new".into(), name: "new".into() }, folder: "d:\\steam\\steamapps\\common\\new\\".into() }] };
        *lock(&g.steam) = vec![game("old")];
        let g = Arc::new(g);
        let run = |file: &str| Some(vec![format!("D:\\Steam\\steamapps\\common\\{file}")]);
        for t in 0..60 { g.tick(run("a tool\\tool.exe"), 1000 + t * 1000); }
        assert_eq!(READ.load(Ordering::SeqCst), 1, "a program that is in no list asks for it once, not each second");
        assert!(!g.active());
        g.tick(run("new\\game.exe"), 100_000);
        settle(&g);
        assert!(g.active());
    }

    #[test]
    fn a_mode_starts_with_the_game_and_puts_back_only_what_was_not_touched() {
        let desk = Arc::new(Desk::default());
        *lock(&desk.look) = json!({ "scene": "focus" });
        for (id, level, peak) in [("Spotify", 0.9, 0.2), ("chrome", 0.8, 0.0), ("Discord", 1.0, 0.0), ("steam", 1.0, 0.0)] { lock(&desk.levels).insert(id.into(), (level, peak)); }
        let g = Arc::new(Games::with(&Value::Null, Box::new(desk.clone()), 50));
        g.change(&json!({ "mode": "multiplayer", "voice": 50, "close": ["chrome", "Spotify"] })).unwrap();
        assert!(g.change(&json!({ "mode": "multiplayer", "close": ["explorer"] })).is_err());
        assert!(g.change(&json!({ "mode": "multiplayer", "nonsense": 1 })).is_err());
        lock(&g.watch).looked = true;
        let game = Some(vec!["C:\\Program Files\\Epic Games\\Fortnite\\x\\FortniteClient-Win64-Shipping.exe".to_string()]);
        g.tick(game.clone(), 1000);
        settle(&g);
        assert_eq!(g.snapshot()["active"], json!({ "mode": "multiplayer", "name": "Fortnite", "manual": false }));
        assert_eq!(lock(&desk.look)["scene"], "ocean");
        assert_eq!(*lock(&desk.closed), [("chrome".to_string(), false)]); // Spotify was playing
        assert!(same(level(&desk, "Spotify"), 0.4) && same(level(&desk, "Discord"), 0.5) && same(level(&desk, "steam"), 1.0));
        lock(&desk.levels).get_mut("Discord").unwrap().0 = 0.7; // by hand
        lock(&desk.levels).remove("Spotify"); // closed during the game
        g.tick(Some(vec![]), 2000);
        assert!(g.active());
        g.tick(Some(vec![]), 12_000);
        settle(&g);
        assert!(!g.active());
        assert_eq!(lock(&desk.look)["scene"], "focus");
        assert!(same(level(&desk, "Discord"), 0.7));
        // Spotify comes back with the game's volume, as Windows remembers it.
        lock(&desk.levels).insert("Spotify".into(), (0.4, 0.0));
        g.tick(Some(vec!["C:\\x\\Spotify.exe".into()]), 13_000);
        settle(&g);
        assert!(same(level(&desk, "Spotify"), 0.9));
        assert_eq!(g.saved()["owed"], json!({}));
        // Switched off by hand: that game is left alone until it ends.
        g.tick(game.clone(), 20_000);
        settle(&g);
        assert!(g.active());
        g.stop();
        g.tick(game.clone(), 21_000);
        settle(&g);
        assert!(!g.active());
        g.tick(Some(vec![]), 22_000);
        g.tick(game, 23_000);
        settle(&g);
        assert!(g.active());
    }
}
