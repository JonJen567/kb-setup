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
use std::time::{Duration, Instant, SystemTime};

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
    json!({ "multiplayer": { "light": "ocean", "media": 40, "voice": "keep", "dpi": "keep", "keys": [], "close": [] }, "story": { "light": "movie", "media": 20, "voice": 40, "dpi": "keep", "keys": [], "close": [] } })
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
/// The answer for a name is kept, as the page asks for the same names each time.
pub fn guess(name: &str) -> &'static str {
    static KEPT: LazyLock<Mutex<HashMap<String, &'static str>>> = LazyLock::new(Mutex::default);
    let mut kept = lock(&KEPT);
    if let Some(kind) = kept.get(name) { return kind; }
    let kind = if TOGETHER.is_match(name) { "multiplayer" } else { "story" };
    if kept.len() < 2000 { kept.insert(name.into(), kind); }
    kind
}

// These are looked for in each program with a window, each second, so plain words do instead of patterns.
const NOT_GAMES: [&str; 10] = ["crash", "redist", "setup", "install", "unins", "updater", "anticheat", "easyanti", "battleye", "wallpaper"];
pattern!(JAVA_GAMES, "minecraft|lunarclient|badlion|curseforge|4297127D64EC6");
// Games kept in a folder of their own below one of these, and folders there that are no games.
const SHELVES: [&str; 4] = ["Epic Games", "Riot Games", "XboxGames", "EA Games"];
const DEEPER_SHELVES: [(&str, &str); 2] = [("Ubisoft Game Launcher", "games"), ("GOG Galaxy", "Games")];
const NO_GAME_FOLDERS: [&str; 7] = ["Launcher", "Riot Client", "GameSave", "Epic Online Services", "Minecraft Launcher", "DirectXRedist", "itchio"];
/// The folder of a game that lies on one of those shelves.
fn shelved(file: &str) -> Option<&str> {
    let parts: Vec<&str> = file.split('\\').collect();
    let is = |at: usize, name: &str| parts.get(at).is_some_and(|p| p.eq_ignore_ascii_case(name));
    (1..parts.len()).find_map(|i| {
        let at = if SHELVES.iter().any(|s| is(i, s)) { i + 1 } else if DEEPER_SHELVES.iter().any(|(s, below)| is(i, s) && is(i + 1, below)) { i + 2 } else { return None };
        parts.get(at).filter(|p| !p.is_empty() && at + 1 < parts.len()).copied()
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Game { pub key: String, pub name: String }
fn named(name: &str) -> Game { Game { key: name.to_lowercase(), name: name.into() } }
#[derive(Clone)]
pub struct SteamGame { pub game: Game, pub folder: String }

/// Which game a program file belongs to.
pub fn game_of(file: &str, steam: &[SteamGame]) -> Option<Game> {
    let exe = file_name(file).to_lowercase();
    if NOT_GAMES.iter().any(|w| exe.contains(w)) { return None; }
    let lower = file.to_lowercase();
    if let Some(own) = steam.iter().find(|g| lower.starts_with(&g.folder)) { return Some(own.game.clone()); }
    if lower.contains("\\steamapps\\common\\") { return None; } // Wallpaper Engine and Steam's own files
    match exe.as_str() {
        "robloxplayerbeta.exe" => return Some(named("Roblox")),
        "overwatch.exe" => return Some(named("Overwatch")),
        "javaw.exe" if JAVA_GAMES.is_match(file) => return Some(named("Minecraft")),
        _ => {}
    }
    let folder = shelved(file)?;
    if NO_GAME_FOLDERS.iter().any(|n| folder.eq_ignore_ascii_case(n)) { return None; }
    Some(by_folder(folder))
}
/// The game in a folder with this name.
fn by_folder(folder: &str) -> Game {
    named(match folder.to_lowercase().as_str() {
        "rocketleague" => "Rocket League",
        "minecraft for windows" => "Minecraft",
        "witchit" => "Witch It",
        "aplaguetale" => "A Plague Tale",
        _ => folder,
    })
}

#[derive(Clone)]
pub struct SteamEntry { pub id: String, pub name: String, pub folder: String, pub size: u64, pub played: u64 }
/// One of Steam's folders with games, its "steamapps". `complete` is false when it, or a game in it, could not be read.
pub struct Library { pub folder: PathBuf, pub games: Vec<SteamEntry>, pub complete: bool }
/// Steam's shared files and Wallpaper Engine.
pub fn not_a_game(id: &str) -> bool { id == "228980" || id == "431960" }

pub fn steam_libraries() -> Vec<Library> {
    let Some(home) = registry_text("Software\\Valve\\Steam", "SteamPath") else { return Vec::new() }; // no Steam here
    libraries_in(&std::fs::read_to_string(format!("{home}/steamapps/libraryfolders.vdf")).unwrap_or_default())
}
/// The libraries that Steam's list names. One that can not be read, such as on a drive that is not connected, is there without games
/// and as not complete, so that nobody takes what belongs to its games for left behind.
pub fn libraries_in(list: &str) -> Vec<Library> {
    static PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new("\"path\"\\s+\"(.*?)\"").expect("pattern"));
    PATH.captures_iter(list).map(|c| library_at(PathBuf::from(format!("{}\\steamapps", c[1].replace("\\\\", "\\").trim_end_matches('\\'))))).collect()
}
fn library_at(folder: PathBuf) -> Library {
    // What each of Steam's files said, with its time and size: only one that has changed since is read again.
    type Files = HashMap<PathBuf, (Option<SystemTime>, u64, Option<SteamEntry>)>;
    static KEPT: LazyLock<Mutex<HashMap<PathBuf, Files>>> = LazyLock::new(Mutex::default);
    let mut library = Library { games: Vec::new(), complete: true, folder };
    let mut kept = lock(&KEPT);
    let mut before = kept.remove(&library.folder).unwrap_or_default();
    let Ok(files) = std::fs::read_dir(&library.folder) else { library.complete = false; return library };
    let mut after = Files::new();
    for file in files {
        let Ok(file) = file else { library.complete = false; continue };
        let name = file.file_name().to_string_lossy().into_owned();
        if !name.starts_with("appmanifest_") || !name.ends_with(".acf") { continue; }
        let (path, about) = (file.path(), file.metadata().ok());
        let (time, size) = (about.as_ref().and_then(|a| a.modified().ok()), about.map_or(0, |a| a.len()));
        let game = match before.remove(&path) {
            Some((t, s, game)) if time.is_some() && (t, s) == (time, size) && game.is_some() => game,
            _ => std::fs::read_to_string(&path).ok().and_then(|text| steam_entry(&text)),
        };
        if let Some(game) = &game { library.games.push(game.clone()); } else { library.complete = false; }
        after.insert(path, (time, size, game));
    }
    kept.insert(library.folder.clone(), after);
    library
}
/// What one of Steam's files says about a game.
fn steam_entry(text: &str) -> Option<SteamEntry> {
    static PARTS: LazyLock<[Regex; 5]> = LazyLock::new(|| ["appid", "name", "installdir", "SizeOnDisk", "LastPlayed"].map(|key| any_case(&format!("\"{key}\"\\s+\"(.*?)\""))));
    let [id, name, folder, size, played] = std::array::from_fn(|i| PARTS[i].captures(text).map(|c| c[1].to_string()).unwrap_or_default());
    if id.is_empty() || folder.is_empty() { return None; }
    let name = if name.is_empty() || name.starts_with("appid_") { folder.clone() } else { name };
    Some(SteamEntry { id, name, folder, size: size.parse().unwrap_or(0), played: played.parse::<u64>().unwrap_or(0) * 1000 })
}
/// Steam's games, and those of other shops, which can lie in any folder.
fn steam_games() -> Vec<SteamGame> {
    steam_libraries().into_iter().flat_map(|l| {
        let common = format!("{}\\common", l.folder.display());
        l.games.into_iter().filter(|g| !not_a_game(&g.id)).map(|g| SteamGame { game: Game { key: format!("steam-{}", g.id), name: g.name }, folder: format!("{common}\\{}\\", g.folder).to_lowercase() }).collect::<Vec<_>>()
    }).chain(shops()).collect()
}
/// The games of other shops. They are read again when that was more than a quarter of a minute ago.
fn shops() -> Vec<SteamGame> {
    static KEPT: Mutex<Option<(Instant, Vec<SteamGame>)>> = Mutex::new(None);
    let mut kept = lock(&KEPT);
    if let Some((_, games)) = kept.as_ref().filter(|(read, _)| read.elapsed() < Duration::from_secs(15)) { return games.clone(); }
    let games = shop_games(&crate::shops::games(), &other_games());
    *kept = Some((Instant::now(), games.clone()));
    games
}
/// A game that lies in a usual folder, or did before it was moved, keeps the key it has from the name of that folder.
pub fn shop_games(games: &[crate::shops::ShopGame], usual: &[Game]) -> Vec<SteamGame> {
    games.iter().map(|g| {
        let folder = format!("{}\\", g.folder.display());
        let place = by_folder(file_name(folder.trim_end_matches('\\')));
        let game = game_of(&format!("{folder}x.exe"), &[]).or_else(|| usual.iter().find(|u| u.key == place.key).cloned());
        // As `game_of` calls it by its program, whatever number it has at the moment.
        let game = game.unwrap_or_else(|| if g.name.to_lowercase().starts_with("overwatch") { named("Overwatch") } else { by_folder(&g.name) });
        SteamGame { game, folder: folder.to_lowercase() }
    }).collect()
}

/// Games of other shops that lie in the usual folders.
pub fn other_folders() -> Vec<(Game, PathBuf)> {
    let programs = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    [programs.as_str(), "C:"].iter().flat_map(|r| ["Epic Games", "Riot Games", "XboxGames", "EA Games"].map(|s| format!("{r}\\{s}"))).flat_map(|root| {
        let folders: Vec<_> = std::fs::read_dir(&root).into_iter().flatten().flatten().filter(|d| d.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink() && d.path().is_dir())).collect();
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
        "dpi" => *v == "keep" || is_whole(v, 50, 100_000),
        "keys" => v.as_array().is_some_and(|a| a.len() <= 110 && a.iter().all(|k| k.as_str().is_some_and(|k| crate::devices::key_usage(k).is_some()))), // the ones that stay lit, and none for all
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
    /// The slider inside a program's player, from 0 to 1, when there is one that can be moved now. It is part of the volume
    /// above, and it is the one that is moved. Otherwise that is Windows' own.
    fn inside(&self, program: &str) -> Option<f64> { crate::app::app().media.inside(program) }
    /// How fast the mouse is now, or why nobody knows.
    fn dpi(&self) -> Res<i64>;
    /// Another speed until the mode is over. What was chosen on the Mouse page stays what is saved.
    fn borrow_dpi(&self, dpi: i64) -> Res<()>;
    /// The mode is over: back to this speed, also when the mouse is away now. None leaves the one it has.
    fn return_dpi(&self, before: Option<i64>) -> Res<()>;
}

/// The games that are open, and those to leave alone, with when each was last seen.
#[derive(Default)]
struct Watch { looked: bool, strange: Vec<String>, running: Vec<String>, ignored: HashMap<String, Option<u64>>, last_seen: Option<u64>, next_look: u64 }

/// Ends the name of a debt on the slider inside a program's player. No program has this sign in its name.
const INSIDE: &str = "/inside";
fn program_of(debt: &str) -> &str { debt.strip_suffix(INSIDE).unwrap_or(debt) }

/// The volume a program would have without the modes that are over, and the debts that are settled with it. What was changed by
/// hand since stays as it is. A debt has to wait while its slider can't be read: the one inside a player that is not there, or
/// Windows' own behind one that is at zero.
fn without_modes(owed: &Value, program: &str, heard: f64, inside: Option<f64>) -> (f64, Vec<String>) {
    let (mut level, mut settled) = (heard, Vec::new());
    for key in [program.to_string(), format!("{program}{INSIDE}")] {
        let debt = &owed[&key];
        let (Some(before), Some(set)) = (debt["before"].as_f64(), debt["set"].as_f64()) else { continue };
        let share = match inside {
            None if key != program => continue,
            Some(share) if debt["own"] == true => if share > 0.0 { share } else { continue },
            _ => 1.0,
        };
        if same(level / share, set) { level = before * share; }
        settled.push(key);
    }
    (level, settled)
}

pub struct Games {
    /// auto; types: game key to 'multiplayer', 'story' or 'none'; seen: games met that are in no library, key to name; modes;
    /// owed: volumes to put back once the mode is over and their program is open, { before, set, own }. own: these are of Windows' own slider
    /// alone, and otherwise (also in what older versions saved) of the volume as heard. See INSIDE for the names;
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
    /// The keys that stay lit in the mode that is on. As they are chosen now, so that a change is seen in the middle of a game too.
    pub fn keys(&self) -> Option<Vec<String>> {
        let d = lock(&self.data);
        d["modes"][d["active"]["mode"].as_str()?]["keys"].as_array().map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect())
    }
    fn busy(&self) -> bool { self.working.load(Ordering::SeqCst) > 0 }
    /// Whether it has to be known which programs are open.
    pub fn watching(&self) -> bool {
        let d = lock(&self.data);
        d["auto"] == true || if d["active"].is_object() { d["active"]["manual"] != true } else { d["owed"].as_object().is_some_and(|o| !o.is_empty()) }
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
        w.running = running.iter().map(|g| g.key.clone()).collect();
        w.ignored.retain(|key, seen| {
            if running.iter().any(|g| g.key == *key) { *seen = Some(now); }
            now.saturating_sub(*seen.get_or_insert(now)) < ENDED
        });
        let active = &data["active"];
        if active.is_object() {
            if active["manual"] == true { return; }
            if running.iter().any(|g| active["key"] == g.key.as_str()) { w.last_seen = Some(now); }
            else if now.saturating_sub(*w.last_seen.get_or_insert(now)) >= ENDED {
                w.last_seen = None;
                self.soon(|me| if me.active() { me.undo() });
            }
            return;
        }
        if data["auto"] != true { return; }
        let Some(game) = running.into_iter().find(|g| !w.ignored.contains_key(&g.key) && type_of(&data, &g.key, &g.name) != "none") else { return };
        w.last_seen = Some(now);
        if !game.key.starts_with("steam-") { lock(&self.data)["seen"][&game.key] = game.name.as_str().into(); }
        let mode = type_of(&data, &game.key, &game.name);
        self.soon(move |me| me.begin(&mode, Some(&game)));
    }

    /// A program that was closed during the game comes back with the mode's volume, as Windows remembers it.
    fn pay_back(self: &Arc<Self>, data: &Value, programs: &[String], now: u64) {
        let Some(owed) = data["owed"].as_object().filter(|o| !o.is_empty()) else { return };
        let mut w = lock(&self.watch);
        if data["active"].is_object() || now < w.next_look { return; }
        let open: Vec<&String> = owed.keys().filter(|k| programs.iter().any(|p| program_of(k).eq_ignore_ascii_case(stem(p)))).collect();
        if open.is_empty() { return; }
        w.next_look = now + OWED;
        if open.iter().all(|k| k.ends_with(INSIDE) && self.room.inside(program_of(k)).is_none()) { return; } // nothing to do before the player is back
        self.soon(|me| if me.settle_debts() == Ok(true) { me.room.save() }); // otherwise tried again later
    }

    /// Gives back the volumes that are owed and whose program has sound open. Tells whether there were any.
    fn settle_debts(&self) -> Res<bool> {
        let mut any = false;
        for (id, heard, _) in self.room.heard()? { any |= self.turn(&id, heard, 1.0)?; }
        Ok(any)
    }

    /// Gives a program the volume it had before the modes that are over, or as much of it as a mode that begins allows: that is owed then.
    /// Tells whether there was anything to do.
    fn turn(&self, id: &str, mut heard: f64, most: f64) -> Res<bool> {
        let (mut inside, mut again) = (self.room.inside(id), false);
        loop {
            let owed = lock(&self.data)["owed"].clone();
            let (before, settled) = without_modes(&owed, id, heard, inside);
            let player = format!("{id}{INSIDE}");
            // A player that is away still has its own slider down from the last time. A browser has other sounds too.
            let down = inside.is_none() && !is_browser(id) && owed[&player]["set"].as_f64().is_some_and(|set| set <= most);
            let level = if down { before } else { before.min(most) }; // only ever turned down
            let lower = !same(level, before);
            if !again && !lower && settled.is_empty() { return Ok(false); }
            if lower { // remembered before it is changed, so that it is put back even when the change is only half done
                let mut d = lock(&self.data);
                for key in &settled { remove(&mut d["owed"], key); }
                d["owed"][if inside.is_some() { &player } else { id }] = json!({ "before": before, "set": level, "own": inside.is_none() });
            }
            if again || lower || !same(level, heard) { self.room.set_volume(id, level)?; }
            if let Some(share) = inside.filter(|_| self.room.inside(id).is_none()) {
                // The player did not answer, so Windows' own was moved in its place. Then this is about that one, from where it was.
                lock(&self.data)["owed"] = owed;
                heard = if share > 0.0 { heard / share } else { 1.0 };
                (inside, again) = (None, true);
                continue;
            }
            if !lower { for key in &settled { remove(&mut lock(&self.data)["owed"], key); } }
            return Ok(true);
        }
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
        self.part("Mouse", || {
            let Some(dpi) = want["dpi"].as_i64() else { return Ok(()) };
            let before = self.room.dpi()?; // without it there is no way back
            if before == dpi { return Ok(()); }
            self.room.borrow_dpi(dpi)?;
            self.active_set("before", "dpi", before.into());
            self.active_set("set", "dpi", dpi.into());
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
            for (id, heard, _) in self.room.heard()? {
                let Some(most) = group_of(&id).and_then(|g| want[g].as_f64()) else { continue };
                if !closing.contains(&id) { self.turn(&id, heard, most / 100.0)?; }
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
        if let (Some(before), Some(set)) = (before["dpi"].as_i64(), set["dpi"].as_i64()) {
            // Another speed than the mode gave it comes from the mouse's own button or the Mouse page.
            self.part("Mouse", || self.room.return_dpi(if self.room.dpi().is_ok_and(|now| now != set) { None } else { Some(before) }));
        }
        self.part("Volume", || {
            for (id, level) in set["levels"].as_object().into_iter().flatten() { lock(&self.data)["owed"][id] = json!({ "before": before["levels"][id], "set": level }); } // begun by an older version
            if lock(&self.data)["owed"].as_object().is_none_or(Map::is_empty) { return Ok(()); }
            self.settle_debts().map(|_| ())
        });
        self.room.save();
    }

    pub fn stop(&self) {
        if !self.active() { return; }
        {
            let mut w = lock(&self.watch);
            // Switched off by hand in the middle of a game: leave that game alone. A mode that was started by hand knows of no game, so then it is each that is open.
            let games = lock(&self.data)["active"]["key"].as_str().map_or_else(|| w.running.clone(), |key| vec![key.to_string()]);
            w.ignored = games.into_iter().map(|key| (key, None)).collect();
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

    /// levels: Windows' own slider and how loud now. players: the slider inside, for the programs that have one.
    #[derive(Default)]
    struct Desk { look: Mutex<Value>, levels: Mutex<HashMap<String, (f64, f64)>>, players: Mutex<HashMap<String, Player>>, closed: Mutex<Vec<(String, bool)>>, dpi: Mutex<Option<i64>>, returned: Mutex<Vec<Option<i64>>>, saves: AtomicUsize, looks: AtomicUsize }
    struct Player { level: f64, here: bool, answers: bool }
    impl Room for Arc<Desk> {
        fn look(&self) -> Value { lock(&self.look).clone() }
        fn show(&self, id: &str) -> Res<()> { *lock(&self.look) = json!({ "scene": id }); Ok(()) }
        fn restore(&self, look: &Value) { *lock(&self.look) = look.clone(); }
        fn close(&self, program: &str, keep: bool) { lock(&self.closed).push((program.into(), keep)); if !keep { lock(&self.levels).remove(program); } }
        fn save(&self) { self.saves.fetch_add(1, Ordering::SeqCst); }
        fn heard(&self) -> Res<Vec<(String, f64, f64)>> {
            self.looks.fetch_add(1, Ordering::SeqCst);
            Ok(lock(&self.levels).iter().map(|(k, v)| (k.clone(), v.0 * self.inside(k).unwrap_or(1.0), v.1)).collect())
        }
        fn set_volume(&self, program: &str, level: f64) -> Res<()> {
            let mut own = level;
            if let Some(p) = lock(&self.players).get_mut(program).filter(|p| p.here) { if p.answers { p.level = level; own = 1.0; } else { p.here = false; } }
            lock(&self.levels).get_mut(program).ok_or("gone")?.0 = own;
            Ok(())
        }
        fn inside(&self, program: &str) -> Option<f64> { lock(&self.players).get(program).filter(|p| p.here).map(|p| p.level) }
        fn dpi(&self) -> Res<i64> { Ok(lock(&self.dpi).ok_or("The mouse is not connected")?) }
        fn borrow_dpi(&self, dpi: i64) -> Res<()> { *lock(&self.dpi) = Some(dpi); Ok(()) }
        fn return_dpi(&self, before: Option<i64>) -> Res<()> { lock(&self.returned).push(before); if before.is_some() { *lock(&self.dpi) = before; } Ok(()) }
    }
    fn settle(g: &Games) { for _ in 0..200 { sleep(10); if !g.busy() { return; } } panic!("still busy"); }
    fn level(d: &Desk, id: &str) -> f64 { lock(&d.levels)[id].0 }

    #[test]
    fn a_mode_says_which_keys_stay_lit() {
        let g = Games::with(&json!({ "modes": { "story": { "light": "keep" } } }), Box::new(Arc::new(Desk::default())), 50);
        for wrong in [json!("KeyW"), json!(["KeyW", "Kitten"]), json!([1]), Value::Null, json!(vec!["KeyW"; 111])] { assert!(g.change(&json!({ "mode": "story", "keys": wrong })).is_err()); }
        g.change(&json!({ "mode": "story", "keys": ["KeyW", "ArrowUp", "ShiftLeft", "F12"] })).unwrap();
        assert_eq!(g.keys(), None, "no game runs");
        g.start("story").unwrap();
        settle(&g);
        assert_eq!(g.keys().unwrap(), ["KeyW", "ArrowUp", "ShiftLeft", "F12"]);
        g.change(&json!({ "mode": "story", "keys": ["KeyW"] })).unwrap();
        assert_eq!(g.keys().unwrap(), ["KeyW"], "changed in the middle of the game");
        assert_eq!(Games::with(&g.saved(), Box::new(Arc::new(Desk::default())), 50).keys().unwrap(), ["KeyW"], "after a restart in the middle of it");
        g.stop();
        settle(&g);
        assert_eq!(g.keys(), None);
    }

    #[test]
    fn the_mouse_is_faster_in_a_game_and_goes_back() {
        let desk = Arc::new(Desk::default());
        let g = Games::with(&json!({ "modes": { "story": { "light": "keep" } } }), Box::new(desk.clone()), 50);
        for wrong in [json!(20), json!("fast"), json!(800.5), Value::Null] { assert!(g.change(&json!({ "mode": "story", "dpi": wrong })).is_err()); }
        g.start("story").unwrap();
        g.stop();
        assert!(lock(&desk.returned).is_empty(), "left alone from the start");
        g.change(&json!({ "mode": "story", "dpi": 1600 })).unwrap();
        g.start("story").unwrap();
        assert_eq!(g.snapshot()["notes"], json!(["Mouse: The mouse is not connected"]));
        g.stop();
        *lock(&desk.dpi) = Some(800);
        g.start("story").unwrap();
        assert_eq!(*lock(&desk.dpi), Some(1600));
        // As after a restart in the middle of the game.
        let g = Games::with(&g.saved(), Box::new(desk.clone()), 50);
        g.stop();
        assert_eq!(*lock(&desk.dpi), Some(800));
        // The button on the mouse was used meanwhile: that stays.
        g.start("story").unwrap();
        *lock(&desk.dpi) = Some(3200);
        g.stop();
        assert_eq!(*lock(&desk.dpi), Some(3200));
        // Asleep at the end: it gets the speed when it is back.
        *lock(&desk.dpi) = Some(800);
        g.start("story").unwrap();
        *lock(&desk.dpi) = None;
        g.stop();
        assert_eq!(*lock(&desk.returned), [Some(800), None, Some(800)]);
        // It has that speed already.
        *lock(&desk.dpi) = Some(1600);
        g.start("story").unwrap();
        g.stop();
        assert_eq!(lock(&desk.returned).len(), 3);
    }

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
        // A window that is gone for a moment is not the end of it.
        g.tick(Some(vec![]), 22_000);
        g.tick(game.clone(), 23_000);
        settle(&g);
        assert!(!g.active());
        g.tick(Some(vec![]), 24_000);
        g.tick(Some(vec![]), 33_000);
        g.tick(game.clone(), 34_000);
        settle(&g);
        assert!(g.active(), "the game was closed and started again");
        // A mode started by hand over it, and switched off: the game does not bring its own mode back.
        g.start("story").unwrap();
        g.tick(game.clone(), 35_000);
        g.stop();
        g.tick(game, 36_000);
        settle(&g);
        assert!(!g.active());
    }

    const SPOTIFY: &str = "C:\\x\\Spotify.exe";
    /// A desk with one program, its own slider in Windows and the one inside its player, and the modes with media at 40.
    fn desk_with(id: &str, own: f64, inside: f64, here: bool, saved: &Value) -> (Arc<Desk>, Arc<Games>) {
        let desk = Arc::new(Desk::default());
        lock(&desk.levels).insert(id.into(), (own, 0.0));
        lock(&desk.players).insert(id.into(), Player { level: inside, here, answers: true });
        let g = Arc::new(Games::with(saved, Box::new(desk.clone()), 50));
        for mode in MODES { g.change(&json!({ "mode": mode, "media": 40, "voice": "keep", "light": "keep" })).unwrap(); }
        lock(&g.watch).looked = true;
        (desk, g)
    }
    fn here(d: &Desk, id: &str, here: bool) { lock(&d.players).get_mut(id).unwrap().here = here; }
    /// Windows' own slider and the one inside, in percent.
    fn sliders(d: &Desk, id: &str) -> (i64, i64) { ((level(d, id) * 100.0).round() as i64, (lock(&d.players)[id].level * 100.0).round() as i64) }

    #[test]
    fn a_volume_inside_a_player_waits_until_the_player_is_back() {
        let (desk, g) = desk_with("Spotify", 1.0, 0.8, true, &Value::Null);
        g.start("story").unwrap();
        assert_eq!(sliders(&desk, "Spotify"), (100, 40));
        here(&desk, "Spotify", false); // a long pause: Spotify names no device
        g.stop();
        assert_eq!(sliders(&desk, "Spotify"), (100, 40));
        // Nothing can be done yet, so nothing is read or saved, however long it takes.
        let (saves, looks) = (desk.saves.load(Ordering::SeqCst), desk.looks.load(Ordering::SeqCst));
        for t in 0..10 { g.tick(Some(vec![SPOTIFY.into()]), 20_000 + t * 20_000); settle(&g); }
        assert_eq!((desk.saves.load(Ordering::SeqCst), desk.looks.load(Ordering::SeqCst)), (saves, looks));
        // Another mode meanwhile leaves it: it is down already.
        g.start("story").unwrap();
        assert_eq!(sliders(&desk, "Spotify"), (100, 40));
        here(&desk, "Spotify", true);
        g.stop();
        assert_eq!(sliders(&desk, "Spotify"), (100, 80));
        assert_eq!(g.saved()["owed"], json!({}));
        // Or it comes back when no mode is on.
        g.start("story").unwrap();
        here(&desk, "Spotify", false);
        g.stop();
        here(&desk, "Spotify", true);
        g.tick(Some(vec![SPOTIFY.into()]), 400_000);
        settle(&g);
        assert_eq!((sliders(&desk, "Spotify"), g.saved()["owed"].clone()), ((100, 80), json!({})));
    }

    #[test]
    fn windows_own_volume_is_put_back_when_the_player_came_meanwhile() {
        let (desk, g) = desk_with("Spotify", 1.0, 0.8, false, &Value::Null);
        g.start("story").unwrap();
        assert_eq!(sliders(&desk, "Spotify"), (40, 80));
        here(&desk, "Spotify", true); // the music starts during the game
        g.stop();
        assert_eq!((sliders(&desk, "Spotify"), g.saved()["owed"].clone()), ((100, 80), json!({})));
        // Changed by hand during the game: that stays, also when it sounds as loud as the mode had it.
        here(&desk, "Spotify", false);
        g.start("story").unwrap();
        lock(&desk.levels).get_mut("Spotify").unwrap().0 = 0.5;
        here(&desk, "Spotify", true);
        g.stop();
        assert_eq!((sliders(&desk, "Spotify"), g.saved()["owed"].clone()), ((50, 80), json!({})));
    }

    #[test]
    fn a_player_that_stops_answering_gets_its_volume_back_later() {
        let answers = |d: &Desk, yes: bool| lock(&d.players).get_mut("Spotify").unwrap().answers = yes;
        // At the end of the mode.
        let (desk, g) = desk_with("Spotify", 1.0, 0.8, true, &Value::Null);
        g.start("story").unwrap();
        answers(&desk, false);
        g.stop();
        assert_eq!(sliders(&desk, "Spotify"), (100, 40));
        answers(&desk, true);
        here(&desk, "Spotify", true);
        g.tick(Some(vec![SPOTIFY.into()]), 20_000);
        settle(&g);
        assert_eq!((sliders(&desk, "Spotify"), g.saved()["owed"].clone()), ((100, 80), json!({})));
        // At its start: Windows' own is turned down in its place, and it is that one which goes back.
        lock(&desk.levels).get_mut("Spotify").unwrap().0 = 0.9;
        answers(&desk, false);
        g.start("story").unwrap();
        assert_eq!(sliders(&desk, "Spotify"), (40, 80));
        g.stop();
        assert_eq!((sliders(&desk, "Spotify"), g.saved()["owed"].clone()), ((90, 80), json!({})));
    }

    #[test]
    fn a_browser_without_its_player_is_still_turned_down() {
        let (desk, g) = desk_with("chrome", 1.0, 0.8, true, &Value::Null);
        g.start("story").unwrap();
        here(&desk, "chrome", false); // the video was closed
        g.stop();
        assert_eq!(sliders(&desk, "chrome"), (100, 40));
        g.start("story").unwrap(); // and a film plays on another page
        assert_eq!(sliders(&desk, "chrome"), (40, 40));
        here(&desk, "chrome", true);
        g.stop();
        assert_eq!((sliders(&desk, "chrome"), g.saved()["owed"].clone()), ((100, 80), json!({})));
    }

    #[test]
    fn what_an_older_version_owes_is_paid() {
        // Closed during a game.
        let (desk, g) = desk_with("Spotify", 1.0, 0.4, true, &json!({ "owed": { "Spotify": { "before": 0.8, "set": 0.4 } } }));
        g.tick(Some(vec![SPOTIFY.into()]), 20_000);
        settle(&g);
        assert_eq!((sliders(&desk, "Spotify"), g.saved()["owed"].clone()), ((100, 80), json!({})));
        // In the middle of a game.
        let active = json!({ "mode": "story", "key": Value::Null, "name": Value::Null, "manual": true, "before": { "levels": { "Spotify": 0.9 } }, "set": { "levels": { "Spotify": 0.4 } } });
        let (desk, g) = desk_with("Spotify", 0.4, 1.0, false, &json!({ "active": active }));
        g.stop();
        assert_eq!((sliders(&desk, "Spotify"), g.saved()["owed"].clone()), ((90, 100), json!({})));
    }
}
