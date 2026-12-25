//! Finds what takes space and has not been used for long: games, downloads, large files, what removed programs and games left
//! behind, what programs fill again by themselves, and old temporary files. It only looks when asked, and never removes anything by
//! itself. Files go to the Recycle Bin, or stay where they are when they do not fit there. Games are uninstalled by the shop they came from.
use crate::leftovers::{self, low, Facts, Kind, Roots, Suggest, User};
use crate::util::{lock, now, text, Res};
use crate::{games, shops, win};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::Metadata;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const DAY: u64 = 24 * 3600 * 1000;
const MB: u64 = 1 << 20;
const GAME_DAYS: u64 = 180;
const DOWNLOAD_DAYS: u64 = 90;
const INSTALLER_DAYS: u64 = 30;
const LARGE_DAYS: u64 = 180;
const TEMP_DAYS: u64 = 7;
const LEFT_DAYS: u64 = 30; // whatever was used later than this is not left behind, whoever it belongs to
const SURE_DAYS: u64 = 90;
const UNKNOWN_DAYS: u64 = 180; // for folders of which only the name says that they are left behind
const SMALL: u64 = 10 * MB; // downloads below this are not worth a line
const LARGE: u64 = 100 * MB;
const REMAINS: u64 = MB; // what a removed program left
const REFILLED: u64 = 50 * MB; // a smaller cache is soon as large again
const MOST_FILES: u64 = 2_000_000;
/// Lines in one group, what is suggested first and then the largest. Every game is listed: a shop with many would push out the others.
fn most(group: &str) -> usize { match group { "games" => usize::MAX, "leftovers" => 200, _ => 80 } }

/// What was found at one place. A change of `size`, `files`, `changed` or `which` since then means it is in use after all.
#[derive(Clone, Debug, Default, PartialEq)]
struct Size {
    size: u64, files: u64, changed: u64, used: u64, cloud: bool,
    came: u64, // when the newest file came or was written, whoever read it since
    runs: bool, // holds a program
    saved: bool, // the name of something in it speaks of saved games
    own: bool, // holds anything that is not surely refuse or a part of a program
    which: Option<(u32, u64)>, // the folder itself. Another one that took its name has another number
}

#[derive(Clone, Default)]
struct Thing {
    id: String,
    key: String, // the same each time, for what its owner wants to keep
    group: &'static str,
    name: String,
    note: &'static str,
    size: u64,
    used: u64, // when it was last used in any way, or 0 when that is not known
    changed: bool, // `used` is only when it was last changed, as Windows does not keep the other here
    suggested: bool,
    cloud: bool, // in OneDrive, so it disappears there too
    shop: &'static str,
    remove: Option<String>, // where its shop asks to uninstall it
    why: Vec<String>,
    saves: bool, // may hold saved games or settings
    admin: bool, // Windows will ask for administrator rights
    user: User, // who must be closed first
    paths: Vec<(PathBuf, Size)>, // empty for games
    place: PathBuf,
}

#[derive(Default)]
struct Now { things: Vec<Thing>, at: u64, busy: &'static str, error: Option<String>, done: Option<String>, next: u64 }

#[derive(Default)]
pub struct Storage { now: Arc<Mutex<Now>>, pub kept: Mutex<Vec<String>> }

fn ms(t: std::io::Result<SystemTime>) -> u64 { t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64) }
/// A link to another place, which is never followed and never removed.
fn is_link(m: &Metadata) -> bool { m.file_attributes() & 0x400 != 0 && !is_cloud(m) }
/// Files of OneDrive are marked like links too. This one is only in the cloud and takes no space here.
fn only_in_cloud(m: &Metadata) -> bool { m.file_attributes() & (0x1000 | 0x4_0000 | 0x40_0000) != 0 }
fn is_cloud(m: &Metadata) -> bool { m.file_attributes() & (0x8_0000 | 0x10_0000) != 0 || only_in_cloud(m) } // pinned, unpinned

/// A file or folder still to be looked at, and whether it lies in a folder of refuse.
struct Next { path: PathBuf, m: Metadata, refuse: bool }
fn first(path: &Path) -> Option<Vec<Next>> { Some(vec![Next { path: path.to_path_buf(), m: std::fs::symlink_metadata(path).ok()?, refuse: false }]) }

const REFUSE_FOLDERS: [&str; 21] = ["cache", "caches", "code cache", "gpucache", "dawncache", "dawngraphitecache", "dawnwebgpucache", "grshadercache", "shadercache", "cacheddata", "webcache", "crashpad", "crashes", "crashdumps", "crashreports", "crash reports", "crashreportclient", "logs", "log", "temp", "tmp"];
/// Endings of refuse and of parts of a program. Any other file may be somebody's settings or work.
const REFUSE: [&str; 36] = ["log", "dmp", "mdmp", "tmp", "temp", "blockmap", "etl", "exe", "dll", "sys", "ocx", "pdb", "lib", "pak", "asar", "cat", "inf", "msi", "msp", "cab", "mui", "nls", "manifest", "ico", "ttf", "otf", "woff", "woff2", "css", "chm", "pri", "winmd", "tlb", "xbf", "ucas", "utoc"];
fn speaks_of_saves(name: &str, end: &str) -> bool {
    name.contains("save") && !name.contains("screensave") || ["userdata", "user data", "playerdata", "profiles", "profile", "players", "characters", "worlds", "screenshots", "replays"].contains(&name) || ["sav", "sl2", "ess", "fos"].contains(&end)
}

/// Adds one file to the sum, or puts what a folder holds in the queue. None when a part cannot be seen or is a link, as
/// the age of the whole is not certain then. With `strict` off such a part is passed over, for games, which are never moved.
fn add(s: &mut Size, next: Next, left: &mut Vec<Next>, strict: bool) -> Option<()> {
    let Next { path, m, refuse } = next;
    if s.files > MOST_FILES { return None; }
    if is_link(&m) || only_in_cloud(&m) { return (!strict).then_some(()); }
    s.cloud |= is_cloud(&m);
    let name = name_of(&path).to_lowercase();
    if m.is_dir() {
        s.saved |= speaks_of_saves(&name, "");
        let refuse = refuse || REFUSE_FOLDERS.contains(&name.as_str()) || name.starts_with("webcache");
        let inside = match std::fs::read_dir(&path) { Ok(i) => i, Err(_) => return (!strict).then_some(()) };
        for entry in inside {
            match entry.and_then(|e| Ok((e.path(), e.metadata()?))) { Ok((path, m)) => left.push(Next { path, m, refuse }), Err(_) if strict => return None, Err(_) => {} }
        }
    } else {
        let end = name.rsplit_once('.').map_or("", |(_, e)| e);
        s.runs |= end == "exe";
        s.saved |= speaks_of_saves(&name, end);
        s.own |= !refuse && !REFUSE.contains(&end) && !["license", "readme", "changelog", "eula", "notice", "desktop.ini", "thumbs.db"].iter().any(|w| name.starts_with(w));
        s.size += m.len();
        s.files += 1;
        s.changed = s.changed.max(ms(m.modified()));
        s.came = s.came.max(ms(m.created())).max(ms(m.modified()));
        s.used = s.used.max(ms(m.created())).max(ms(m.accessed()));
    }
    Some(())
}
fn finish(mut s: Size, path: &Path) -> Option<Size> {
    s.used = s.used.max(s.changed);
    if s.files == 0 { s.used = ms(std::fs::symlink_metadata(path).ok()?.modified()); s.came = s.used; }
    s.which = win::which(path);
    Some(s)
}
fn measure(path: &Path) -> Option<Size> {
    let mut s = Size::default();
    let mut left = first(path)?;
    while let Some(next) = left.pop() { add(&mut s, next, &mut left, true)?; }
    finish(s, path)
}
/// The same for a folder that may hold very many files: opened up until there is enough to share out between threads.
fn measure_large(path: &Path, strict: bool) -> Option<Size> {
    let mut s = Size::default();
    let mut left = first(path)?;
    for _ in 0..6 {
        if left.is_empty() || left.len() > 200 { break; }
        for next in std::mem::take(&mut left) { add(&mut s, next, &mut left, strict)?; }
    }
    let parts = together(left, |next| {
        let (mut s, mut left) = (Size::default(), vec![next]);
        while let Some(next) = left.pop() { if add(&mut s, next, &mut left, strict).is_none() { return Some(None); } }
        Some(Some(s))
    });
    for part in parts {
        let p = part?;
        (s.size, s.files, s.cloud) = (s.size + p.size, s.files + p.files, s.cloud | p.cloud);
        (s.changed, s.used, s.came) = (s.changed.max(p.changed), s.used.max(p.used), s.came.max(p.came));
        (s.runs, s.saved, s.own) = (s.runs | p.runs, s.saved | p.saved, s.own | p.own);
    }
    if s.files > MOST_FILES { return None; }
    finish(s, path)
}

/// Does the same with many things on several threads, and gives the answers in the order of the things.
fn together<T: Send, R: Send>(things: Vec<T>, job: impl Fn(T) -> Option<R> + Sync) -> Vec<R> {
    let hands = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, 16).min(things.len().max(1));
    let queue = Mutex::new(things.into_iter().enumerate());
    let mut done: Vec<(usize, R)> = std::thread::scope(|s| {
        let all: Vec<_> = (0..hands).map(|_| s.spawn(|| {
            let mut mine = Vec::new();
            loop {
                let next = lock(&queue).next();
                let Some((i, t)) = next else { return mine };
                if let Some(r) = job(t) { mine.push((i, r)); }
            }
        })).collect();
        all.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, r)| r).collect()
}
fn older(used: u64, days: u64, at: u64) -> bool { used > 0 && used + days * DAY < at }
fn inside(path: &Path, folder: &Path) -> bool { leftovers::within(&low(path), &low(folder)) }
fn name_of(path: &Path) -> String { path.file_name().unwrap_or_default().to_string_lossy().into_owned() }
fn ending(path: &Path) -> String { path.extension().unwrap_or_default().to_string_lossy().to_lowercase() }
fn entries(folder: &Path) -> Vec<(PathBuf, Metadata)> { std::fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|e| Some((e.path(), e.metadata().ok()?))).collect() }
/// "March 2024", for a time in milliseconds.
fn month(at: u64) -> String {
    const NAMES: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    // Years that start in March have their extra day at the end. https://howardhinnant.github.io/date_algorithms.html#civil_from_days
    let days = at / DAY + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let from_march = (5 * (day - (365 * year + year / 4 - year / 100)) + 2) / 153;
    let m = (from_march + 2) % 12;
    format!("{} {}", NAMES[m as usize], era * 400 + year + u64::from(m < 2))
}

/// Everything the search needs to know about this PC, so that the tests can look in a folder of their own.
#[derive(Default)]
struct Places {
    downloads: Option<PathBuf>, personal: Vec<PathBuf>, temp: Option<PathBuf>, dumps: Option<PathBuf>, onedrive: Option<PathBuf>, running: Vec<PathBuf>,
    knows_use: bool, // Windows writes down when a file is opened
    shared: bool, // other people use this PC too
    roots: Roots,
}
impl Places {
    fn here(shops: &Shops) -> Places {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        Places {
            downloads: win::known_folder("Downloads"),
            personal: ["Desktop", "Documents", "Pictures", "Videos", "Music"].into_iter().filter_map(win::known_folder).collect(),
            temp: std::env::var_os("TEMP").map(PathBuf::from).filter(|t| local.as_ref().is_some_and(|l| inside(t, l) && t != l)),
            dumps: local.map(|l| l.join("CrashDumps")),
            onedrive: std::env::var_os("OneDrive").map(PathBuf::from),
            running: running(),
            knows_use: win::notes_use(),
            shared: win::shared_pc(),
            roots: Roots::here(shops.told.shelves.clone()),
        }
    }
    fn in_use(&self, path: &Path) -> bool { in_use(&self.running, path) }
    fn cloud(&self, path: &Path, s: &Size) -> bool { s.cloud || self.onedrive.as_ref().is_some_and(|o| inside(path, o)) }
    fn since(&self, used: u64) -> String { format!("{} since {}", if self.knows_use { "Not used" } else { "Not changed" }, month(used)) }
}
/// The files of everything that runs, also what has no window.
fn running() -> Vec<PathBuf> { win::running_files().into_iter().map(PathBuf::from).chain(std::env::current_exe()).collect() }
fn in_use(running: &[PathBuf], path: &Path) -> bool { let folder = low(path); running.iter().any(|r| leftovers::within(&low(r), &folder)) }

fn file_thing(group: &'static str, path: PathBuf, s: Size, places: &Places) -> Thing {
    Thing { key: low(&path), group, name: name_of(&path), size: s.size, used: s.used, changed: !places.knows_use, cloud: places.cloud(&path, &s), place: path.clone(), paths: vec![(path, s)], ..Thing::default() }
}

fn downloads(places: &Places, _: &Shops, at: u64) -> Vec<Thing> {
    let Some(folder) = &places.downloads else { return Vec::new() };
    let all = entries(folder);
    let folders: HashSet<String> = all.iter().filter(|(_, m)| m.is_dir()).map(|(p, _)| name_of(p).to_lowercase()).collect();
    let all = all.into_iter().filter(|(p, m)| m.file_attributes() & 6 == 0 && !places.in_use(p)).collect(); // hidden and system files are Windows' own
    together(all, |(path, m)| {
        let s = measure(&path)?;
        if s.size < SMALL { return None; }
        let end = ending(&path);
        let archive = !m.is_dir() && ["zip", "rar", "7z"].contains(&end.as_str());
        let unpacked = archive && folders.contains(&path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase());
        let installer = !m.is_dir() && ["exe", "msi", "msix", "msixbundle", "appx", "iso"].contains(&end.as_str());
        let mut t = file_thing("downloads", path, s, places);
        t.note = if installer { "installer" } else if unpacked { "unpacked" } else if m.is_dir() { "folder" } else { "" };
        // When nobody notes that a file is opened, one that is opened every day looks old. Only a second copy is no loss then.
        t.suggested = older(t.used, if installer || unpacked { INSTALLER_DAYS } else { DOWNLOAD_DAYS }, at) && (places.knows_use || unpacked);
        Some(t)
    })
}

/// Single large files in the personal folders that nothing has touched for long.
fn large(places: &Places, _: &Shops, at: u64) -> Vec<Thing> {
    // Programs keep these up to date by themselves, or hold a person's passwords, mail or whole systems.
    const NEVER: [&str; 12] = ["pst", "ost", "kdbx", "vhd", "vhdx", "vdi", "vmdk", "qcow2", "db", "sqlite", "lrcat", "wallet"];
    // What a person saved or recorded. Any other kind may belong to a program, and is only listed.
    const PLAIN: [&str; 14] = ["mp4", "mkv", "mov", "avi", "webm", "wmv", "m4v", "zip", "rar", "7z", "iso", "wav", "flac", "gz"];
    let mut found = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut left: Vec<PathBuf> = places.personal.clone();
    while let Some(folder) = left.pop() {
        if !seen.insert(folder.to_string_lossy().to_lowercase()) || seen.len() > 200_000 || places.downloads.as_ref().is_some_and(|d| inside(&folder, d)) { continue; }
        for (path, m) in entries(&folder) {
            if is_link(&m) || only_in_cloud(&m) || m.file_attributes() & 4 != 0 { continue; }
            if m.is_dir() { if ![".git", "node_modules"].contains(&name_of(&path).as_str()) { left.push(path); } continue; }
            if m.len() < LARGE || NEVER.contains(&ending(&path).as_str()) || places.in_use(&path) { continue; }
            let Some(s) = measure(&path) else { continue };
            if !older(s.used, LARGE_DAYS, at) { continue; }
            let mut t = file_thing("large", path, s, places);
            t.suggested = places.knows_use && PLAIN.contains(&ending(&t.place).as_str()) && older(t.used, 2 * LARGE_DAYS, at);
            found.push(t);
        }
    }
    found
}

/// Old temporary files as one line. A folder counts as old when everything in it is.
fn temporary(places: &Places, _: &Shops, at: u64) -> Vec<Thing> {
    let days = if places.knows_use { TEMP_DAYS } else { 30 };
    [(&places.temp, "Temporary files", "temp"), (&places.dumps, "Reports of crashed programs", "dumps")].into_iter().filter_map(|(folder, name, note)| {
        let folder = folder.as_ref()?;
        let paths: Vec<(PathBuf, Size)> = together(entries(folder), |(p, _)| { if places.in_use(&p) { return None; } let s = measure(&p)?; older(s.used, days, at).then_some((p, s)) });
        let size = paths.iter().map(|(_, s)| s.size).sum();
        (size >= MB).then(|| Thing { key: note.into(), group: "temp", name: name.into(), note, size, used: newest(&paths), changed: !places.knows_use, suggested: true, place: folder.clone(), paths, ..Thing::default() })
    }).collect()
}
fn newest(paths: &[(PathBuf, Size)]) -> u64 { paths.iter().map(|(_, s)| s.used).max().unwrap_or(0) }

fn is_shop(name: &str) -> bool { let n = name.to_lowercase(); ["battle.net", "connect", "launcher", "client", "galaxy", "ea app", "steam"].iter().any(|w| n.contains(w)) }
/// "Game version 1.0 (64-bit)" and "Game for (who uses this PC)" without what only the installer needs.
fn short<'a>(name: &'a str, who: &str) -> &'a str {
    [" version ", " (64-bit)", " (x64)", &format!(" for {who}")].iter().filter_map(|w| name.find(*w)).filter(|at| *at > 2).min().map_or(name, |at| &name[..at])
}

/// What the shops say is installed, asked once for the whole search.
#[derive(Default)]
struct Shops {
    steam: Vec<games::Library>, told: shops::Told,
    other: Vec<(String, PathBuf)>, // games in the usual folders of shops that say nothing
    installed: Vec<(String, String)>, // Windows' own list, as (name, folder)
    played: Vec<(PathBuf, u64)>,
    known: Vec<leftovers::App>, // what Steam knows of games that are not installed
    sure: bool, // Steam's own lists could all be read
}
impl Shops {
    fn here() -> Shops {
        let steam = games::steam_libraries();
        // Steam also writes down what is on a drive that is not connected now. The first library is where Steam itself is.
        let home = steam.iter().filter_map(|l| l.folder.parent()).find(|p| p.join("steam.exe").is_file()).map(Path::to_path_buf);
        let list = home.as_ref().and_then(|h| std::fs::read_to_string(h.join("steamapps\\libraryfolders.vdf")).ok()).unwrap_or_default();
        let mut ids = ids_in(&list);
        ids.extend(steam.iter().flat_map(|l| l.games.iter().map(|g| g.id.clone())));
        let sure = steam.iter().all(|l| l.complete) && steam.len() == list.matches("\"path\"").count();
        let known = if sure { home.map(|h| leftovers::steam_apps(&h.join("appcache\\appinfo.vdf"), &ids)).unwrap_or_default() } else { Vec::new() };
        Shops { told: shops::told(), other: games::other_folders().into_iter().map(|(g, f)| (g.name, f)).collect(), installed: win::installed(),
            played: win::games_played().into_iter().map(|(file, when)| (PathBuf::from(file), when)).collect(), steam, known, sure }
    }
    fn last(&self, folder: &Path) -> u64 { let f = low(folder); self.played.iter().filter(|(file, _)| leftovers::within(&low(file), &f)).map(|(_, when)| *when).max().unwrap_or(0) }
    /// Installed games of every shop as (shop, name, folder).
    fn all(&self) -> Vec<(String, String, PathBuf)> {
        let shelves: Vec<String> = self.told.shelves.iter().map(|s| low(s)).collect();
        self.steam.iter().flat_map(|l| l.games.iter().map(|g| ("Steam".to_string(), g.name.clone(), l.folder.join("common").join(&g.folder))))
            .chain(self.told.games.iter().map(|g| (g.shop.to_string(), g.name.clone(), g.folder.clone())))
            .chain(self.other.iter().filter(|(_, f)| !f.parent().is_some_and(|p| shelves.contains(&low(p)))).map(|(n, f)| (String::new(), n.clone(), f.clone()))).collect()
    }
}
/// The numbers of the games in "apps" of Steam's list of libraries.
fn ids_in(list: &str) -> HashSet<String> {
    let lines = list.lines().map(|l| l.split('"').filter(|p| !p.trim().is_empty()).collect::<Vec<_>>());
    lines.filter_map(|p| match p.as_slice() { [id, size] if id.bytes().chain(size.bytes()).all(|b| b.is_ascii_digit()) => Some(id.to_string()), _ => None }).collect()
}

/// Every installed game with its size and when it was last played.
fn games_here(places: &Places, shops: &Shops, at: u64) -> Vec<Thing> {
    let mut found: Vec<Thing> = Vec::new();
    let mut taken: HashSet<String> = HashSet::new();
    let mut game = |name: &str, key: String, folder: &Path, size: u64, shop: &'static str, remove: Option<String>, used: u64, least: u64| {
        if !taken.insert(low(folder)) { return; }
        // A part that cannot be read must not hide a whole game. What can be seen is counted.
        let size = if size > 0 { size } else { measure_large(folder, false).map_or(0, |s| s.size) };
        if size < least { return; }
        let since = ms(std::fs::metadata(folder).and_then(|m| m.created())); // a game installed lately has had no time to be played
        let never = shop == "Steam" && used == 0;
        found.push(Thing { key, group: "games", name: name.into(), note: if never { "never" } else { "" }, size, used, shop, remove, place: folder.into(),
            suggested: !places.in_use(folder) && (older(used, GAME_DAYS, at) || (never && older(since, 30, at))), ..Thing::default() });
    };
    for library in &shops.steam {
        for g in library.games.iter().filter(|g| !games::not_a_game(&g.id)) {
            let folder = library.folder.join("common").join(&g.folder);
            let remove = g.id.bytes().all(|b| b.is_ascii_digit()).then(|| format!("steam://uninstall/{}", g.id));
            if folder.is_dir() { game(&g.name, format!("steam-{}", g.id), &folder, g.size, "Steam", remove, g.played.max(shops.last(&folder)), 0); }
        }
    }
    for g in shops.told.games.iter().filter(|g| g.folder.is_dir()) { game(&g.name, g.key.clone(), &g.folder, g.size, g.shop, g.remove.clone(), shops.last(&g.folder), 0); }
    let mut folders: Vec<(String, PathBuf)> = shops.other.clone();
    let shelves: Vec<String> = shops.told.shelves.iter().map(|s| low(s)).collect();
    folders.retain(|(_, f)| !f.parent().is_some_and(|p| shelves.contains(&low(p)))); // there the shop itself says what is a game
    let mut known: Vec<PathBuf> = shops.all().into_iter().map(|(.., f)| f).chain(shops.steam.iter().map(|l| l.folder.clone())).collect();
    // Games in a place of their own: Windows knows the program as a game, and where it is installed.
    let mut installed = shops.installed.clone();
    installed.sort_by_key(|(_, folder)| std::cmp::Reverse(folder.len())); // a game before the shop whose folder it lies in
    for (name, folder) in installed {
        let path = PathBuf::from(&folder);
        if is_shop(&name) || path.components().count() < 3 || shops.last(&path) == 0 || known.iter().any(|f| inside(&path, f) || inside(f, &path)) { continue; }
        known.push(path.clone());
        folders.push((short(&name, &std::env::var("USERNAME").unwrap_or_default()).into(), path));
    }
    for (name, folder) in folders { game(&name, low(&folder), &folder, 0, "", None, shops.last(&folder), 2 * SMALL); } // nobody but Windows says these are games
    found
}

/// Folders among Steam's own that no installed game uses, as (folder, name, why). By name alone.
fn steam_left(shops: &Shops) -> Vec<(PathBuf, String, &'static str, String)> {
    if !shops.sure { return Vec::new(); } // a game whose file could not be read would look like a removed one
    let ids: HashSet<&str> = shops.steam.iter().flat_map(|l| l.games.iter().map(|g| g.id.as_str())).chain(shops.known.iter().filter(|a| a.here).map(|a| a.id.as_str())).collect();
    let is_folder = |(path, m): (PathBuf, Metadata)| (m.is_dir() && !is_link(&m)).then(|| (name_of(&path), path));
    shops.steam.iter().flat_map(|library| {
        let used: HashSet<String> = library.games.iter().map(|g| g.folder.to_lowercase()).collect();
        let common = entries(&library.folder.join("common")).into_iter().filter_map(is_folder).filter(|(name, _)| !used.contains(&name.to_lowercase()) && !name.to_lowercase().starts_with("steam")).map(|(name, path)| {
            let game = shops.known.iter().find(|a| !a.here && a.folder.eq_ignore_ascii_case(&name));
            (path, name, "", game.map_or("No installed Steam game uses this folder".into(), |g| format!("It was the folder of {}, and Steam says that this game is not installed", g.name)))
        }).collect::<Vec<_>>();
        let workshop = entries(&library.folder.join("workshop\\content")).into_iter().filter_map(is_folder).filter(|(id, _)| !ids.contains(id.as_str())).map(|(id, path)| {
            let game = shops.known.iter().find(|a| a.id == id).map_or(format!("game {id}"), |g| g.name.clone());
            (path, format!("Workshop files of {game}"), "workshop", "Steam says that the game they were made for is not installed".to_string())
        }).collect::<Vec<_>>();
        common.into_iter().chain(workshop)
    }).collect()
}

/// What removed programs and games left behind.
fn left_behind(places: &Places, shops: &Shops, at: u64) -> Vec<Thing> { left_by(places, shops, &Facts::here(shops.all(), shops.told.claimed.clone(), shops.known.clone()), at) }
fn left_by(places: &Places, shops: &Shops, facts: &Facts, at: u64) -> Vec<Thing> {
    let thing = |path: PathBuf, name: String, s: Size, note: &'static str, mut why: Vec<String>| -> Option<Thing> {
        let may = win::may_move(&path);
        if places.in_use(&path) || !matches!(may, win::May::Yes | win::May::WithAdmin) { return None; }
        why.push(places.since(s.used));
        let mut t = file_thing("leftovers", path, s, places);
        (t.name, t.note, t.why, t.admin) = (name, note, why, may == win::May::WithAdmin);
        Some(t)
    };
    let mut found = together(steam_left(shops), |(path, name, note, why)| {
        let s = measure(&path)?;
        let used = s.used.max(shops.last(&path));
        if s.size < REMAINS || !older(used, LEFT_DAYS, at) { return None; }
        let saves = s.saved;
        let mut t = thing(path, name, s, note, vec![why])?;
        (t.used, t.saves, t.suggested) = (used, saves, !saves);
        Some(t)
    });
    let everyones: Vec<&PathBuf> = [&places.roots.data].into_iter().chain(places.roots.programs.iter().filter(|p| !inside(p, &places.roots.local))).collect();
    let mut empty: Vec<(PathBuf, Size, bool)> = Vec::new();
    for (l, s, used) in together(leftovers::find(facts, &places.roots), |l| { let s = measure(&l.path)?; let used = s.used.max(shops.last(&l.path)); Some((l, s, used)) }) {
        if !older(used, LEFT_DAYS, at) { continue; }
        if s.files == 0 { if older(used, SURE_DAYS, at) && !places.in_use(&l.path) && win::may_move(&l.path) == win::May::Yes { empty.push((l.path, s, l.gone)); } continue; }
        if s.size < if l.gone { REMAINS } else { SMALL } || !(l.gone || l.kind == Kind::Game || older(used, UNKNOWN_DAYS, at)) { continue; }
        let (saves, runs) = (s.saved || (l.kind != Kind::Game && s.own) || l.kind == Kind::Saves, s.runs);
        let mut why = l.why;
        if runs && l.kind != Kind::Game { why.push("It still holds a program that can be started".into()); }
        let shared = places.shared && everyones.iter().any(|e| inside(&l.path, e));
        if shared { why.push("Someone else who uses this PC may need it".into()); }
        let Some(mut t) = thing(l.path, l.name, s, if l.kind == Kind::Game { "lost" } else { "" }, why) else { continue };
        (t.used, t.saves, t.shop) = (used, saves, l.shop);
        t.suggested = l.gone && !saves && !runs && !shared && older(used, SURE_DAYS, at);
        found.push(t);
    }
    if !empty.is_empty() {
        let names: Vec<String> = empty.iter().take(12).map(|(p, ..)| name_of(p)).collect();
        let more = if empty.len() > names.len() { format!(" and {} more", empty.len() - names.len()) } else { String::new() };
        found.push(Thing { key: "empty".into(), group: "leftovers", name: "Empty folders".into(), note: "empty", used: empty.iter().map(|(_, s, _)| s.used).max().unwrap_or(0), changed: true, suggested: empty.iter().all(|(.., gone)| *gone),
            why: vec![format!("{} with nothing in {}: {}{more}", if empty.len() == 1 { "One folder".into() } else { format!("{} folders", empty.len()) }, if empty.len() == 1 { "it" } else { "them" }, names.join(", ")), "No installed program has these names".into()],
            place: empty[0].0.clone(), paths: empty.into_iter().map(|(p, s, _)| (p, s)).collect(), ..Thing::default() });
    }
    found
}

/// What programs fill again by themselves.
fn filled_again(places: &Places, shops: &Shops, at: u64) -> Vec<Thing> {
    // Nothing needs waste any more: a scanner or a backup that reads all files does not make it useful again.
    let last = |c: &leftovers::Cache, s: &Size| if c.suggest == Suggest::Waste { s.came } else { s.used };
    let steam: Vec<PathBuf> = shops.steam.iter().map(|l| l.folder.clone()).collect();
    let all = leftovers::caches(&places.roots, &steam);
    let parts: Vec<(usize, PathBuf)> = all.iter().enumerate().flat_map(|(i, c)| c.paths.iter().map(move |p| (i, p.clone()))).collect();
    let mut measured: BTreeMap<usize, Vec<(PathBuf, Size)>> = BTreeMap::new();
    for (i, p, s) in together(parts, |(i, p)| {
        let s = measure(&p)?;
        // The version that Windows starts is not always the last one that came.
        let starts = shops.installed.iter().any(|(_, folder)| !folder.is_empty() && leftovers::within(&low(Path::new(folder)), &low(&p)));
        (s.size > 0 && !places.in_use(&p) && !starts && (all[i].days == 0 || older(last(&all[i], &s), all[i].days, at))).then_some((i, p, s))
    }) { measured.entry(i).or_default().push((p, s)); }
    measured.into_iter().filter_map(|(i, paths)| {
        let c = &all[i];
        let (size, used) = (paths.iter().map(|(_, s)| s.size).sum::<u64>(), paths.iter().map(|(_, s)| last(c, s)).max().unwrap_or(0));
        if size < if c.suggest == Suggest::Waste { SMALL } else { REFILLED } { return None; }
        let open = c.user.open(&places.running);
        let mut why = c.why.clone();
        if open && !c.user.called.is_empty() { why.push(format!("{} is open. Close it first", c.user.called)); }
        let waste = c.suggest == Suggest::Waste;
        why.push(if waste { format!("Not changed since {}", month(used)) } else { places.since(used) });
        let may = win::may_move(&paths[0].0);
        if may == win::May::No { return None; }
        let suggested = !open && match c.suggest { Suggest::Waste => true, Suggest::Unused => places.knows_use && older(used, LEFT_DAYS, at), Suggest::Never => false };
        let place = if paths.len() == 1 || c.days == 0 { paths[0].0.clone() } else { paths[0].0.parent()?.to_path_buf() };
        Some(Thing { key: c.key.clone(), group: "caches", name: c.name.clone(), note: if open { "running" } else { "" }, size, used, changed: waste || !places.knows_use, suggested, why, admin: may == win::May::WithAdmin, user: c.user.clone(), place, paths, ..Thing::default() })
    }).collect()
}

/// All that was found, without what its owner wants to keep, and nothing twice.
fn sorted(mut things: Vec<Thing>, kept: &[String]) -> Vec<Thing> {
    let kept_folder = |t: &Thing| t.group != "temp" && t.group != "caches" && t.note != "empty" && kept.contains(&low(&t.place)); // games were once kept by their folder
    things.retain(|t| !kept.contains(&t.key) && !kept_folder(t));
    // A cache in a folder that is offered as a whole would be moved twice.
    let whole: Vec<String> = things.iter().filter(|t| t.group == "leftovers").flat_map(|t| t.paths.iter().map(|(p, _)| low(p))).collect();
    things.retain(|t| t.group != "caches" || !t.paths.iter().any(|(p, _)| { let p = low(p); whole.iter().any(|w| leftovers::within(&p, w)) }));
    things.sort_by(|a, b| b.suggested.cmp(&a.suggested).then(b.size.cmp(&a.size)));
    let mut count: HashMap<&str, usize> = HashMap::new();
    things.retain(|t| { let n = count.entry(t.group).or_default(); *n += 1; *n <= most(t.group) });
    things
}
fn look_everywhere(places: &Places, shops: &Shops, at: u64) -> Vec<Thing> {
    let searches: Vec<fn(&Places, &Shops, u64) -> Vec<Thing>> = vec![games_here, left_behind, filled_again, downloads, large, temporary];
    together(searches, |search| Some(search(places, shops, at))).concat()
}

impl Storage {
    pub fn new(saved: &Value) -> Storage {
        Storage { now: Arc::default(), kept: Mutex::new(saved["kept"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(str::to_string)).collect()) }
    }
    pub fn saved(&self) -> Value { json!({ "kept": *lock(&self.kept) }) }

    pub fn read(&self) -> Value {
        let (size, count) = win::recycle_bin();
        let n = lock(&self.now);
        let things: Vec<Value> = n.things.iter().map(|t| json!({ "id": t.id, "group": t.group, "name": t.name, "note": t.note, "size": t.size, "used": t.used, "changed": t.changed,
            "suggested": t.suggested, "cloud": t.cloud, "shop": t.shop, "why": t.why, "saves": t.saves, "admin": t.admin, "where": t.place.parent().unwrap_or(&t.place).to_string_lossy() })).collect();
        json!({ "at": n.at, "busy": n.busy, "error": n.error, "done": n.done, "things": things, "bin": { "size": size, "count": count },
            "kept": lock(&self.kept).len(), "drives": win::drives().into_iter().map(|(name, total, free)| json!({ "name": name, "total": total, "free": free })).collect::<Vec<_>>() })
    }

    fn begin(&self, what: &'static str) -> Res<()> {
        let mut n = lock(&self.now);
        if !n.busy.is_empty() { return Err("It is still at work".into()); }
        (n.busy, n.error, n.done) = (what, None, None);
        Ok(())
    }
    /// On a thread of its own with room for what Windows does on it. Always ends as not busy, whatever happens.
    fn work(&self, job: impl FnOnce(&Mutex<Now>) + Send + 'static) {
        struct Free(Arc<Mutex<Now>>);
        impl Drop for Free { fn drop(&mut self) { lock(&self.0).busy = ""; } }
        let free = Free(self.now.clone());
        let started = std::thread::Builder::new().stack_size(4 << 20).spawn(move || job(&free.0));
        if let Err(e) = started { lock(&self.now).error = Some(text(e)); }
    }

    /// Starts looking, everywhere at once. Nothing is written while it looks.
    pub fn look(&self) -> Res<()> {
        self.begin("looking")?;
        let kept = lock(&self.kept).clone();
        self.work(move |shared| {
            let shops = Shops::here();
            let found = sorted(look_everywhere(&Places::here(&shops), &shops, now()), &kept);
            let mut n = lock(shared);
            let first = n.next;
            n.next += found.len() as u64;
            n.things = found.into_iter().enumerate().map(|(i, t)| Thing { id: format!("t{}", first + i as u64), ..t }).collect();
            n.at = now();
        });
        Ok(())
    }

    fn thing(&self, id: &str) -> Res<Thing> { lock(&self.now).things.iter().find(|t| t.id == id).cloned().ok_or_else(|| "That is no longer in the list. Look again".into()) }

    /// Moves what was ticked to the Recycle Bin. Only things from the list can be named, never a path.
    pub fn bin(&self, ids: &Value) -> Res<()> {
        let ids: Vec<&str> = ids.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let mut chosen: Vec<Thing> = ids.iter().map(|id| self.thing(id)).collect::<Res<_>>()?;
        if chosen.is_empty() || chosen.iter().any(|t| t.paths.is_empty()) { return Err("Tick something first".into()); }
        chosen.sort_by_key(|t| t.admin); // Windows asks for rights once, at the end, and by then the rest is done
        self.begin("moving")?;
        self.work(move |shared| {
            let fresh = Fresh::here(&chosen);
            let (mut moved, mut size, mut errors, mut opened) = (Vec::new(), 0, Vec::new(), Vec::new());
            let (rights, plain): (Vec<&Thing>, Vec<&Thing>) = chosen.iter().partition(|t| t.admin);
            for some in plain.iter().map(std::slice::from_ref).chain([rights.as_slice()]).filter(|s| !s.is_empty()) {
                for (t, result) in some.iter().zip(to_bin(some, &fresh)) {
                    match result {
                        Ok(gone) => { size += gone; moved.push(t.id.clone()); }
                        Err(e) => { if e == OPENED { opened.push(t.id.clone()); } errors.push(format!("{}: {e}", t.name)); }
                    }
                }
            }
            let again: Vec<Thing> = chosen.iter().filter(|t| opened.contains(&t.id)).filter_map(seen_again).collect();
            let mut n = lock(shared);
            n.things.retain(|t| !moved.contains(&t.id));
            for t in again { if let Some(old) = n.things.iter_mut().find(|o| o.id == t.id) { *old = t; } }
            if !moved.is_empty() { n.done = Some(size.to_string()); }
            if !errors.is_empty() { n.error = Some(errors.join(". ")); }
        });
        Ok(())
    }

    /// Deletes what is in the Recycle Bin for good.
    pub fn empty(&self) -> Res<()> {
        self.begin("emptying")?;
        self.work(|shared| if let Err(e) = win::empty_bin() { lock(shared).error = Some(e); });
        Ok(())
    }

    /// The shop asks once more itself. For the others, Windows' own list of programs has the button.
    pub fn uninstall(&self, id: &str) -> Res<()> {
        let t = self.thing(id)?;
        if t.group != "games" { return Err("That is not a game".into()); }
        win::open(t.remove.as_deref().filter(|a| is_shop_address(a)).unwrap_or("ms-settings:appsfeatures"), "");
        Ok(())
    }
    pub fn show(&self, id: &str) -> Res<()> {
        let t = self.thing(id)?;
        if !t.place.exists() { return Err("It is not there any more. Look again".into()); }
        let one = t.group == "temp";
        // By its full path: a bare name is looked for in other folders first.
        let explorer = win::system_folder().and_then(|s| Some(Path::new(&s).parent()?.join("explorer.exe"))).ok_or("Windows did not say where Explorer is")?;
        win::open(&explorer.to_string_lossy(), &if one { format!("\"{}\"", t.place.display()) } else { format!("/select,\"{}\"", t.place.display()) });
        Ok(())
    }
    /// Never suggested again, until the list of kept things is cleared.
    pub fn keep(&self, id: &str) -> Res<()> {
        let t = self.thing(id)?;
        { let mut kept = lock(&self.kept); if !kept.contains(&t.key) { kept.push(t.key); } }
        lock(&self.now).things.retain(|t| t.id != id);
        Ok(())
    }
    pub fn forget_kept(&self) { lock(&self.kept).clear(); }
}

/// Whether this opens a shop. Anything that could start a program or hand it more than an address is not opened.
fn is_shop_address(address: &str) -> bool {
    const SHOPS: [&str; 12] = ["steam", "com.epicgames.launcher", "uplay", "ubisoft", "origin", "origin2", "link2ea", "eadesktop", "battlenet", "blizzard", "goggalaxy", "riotclient"];
    let known = address.split_once(':').is_some_and(|(shop, _)| SHOPS.contains(&shop.to_ascii_lowercase().as_str()));
    known && address.len() < 400 && address.bytes().all(|b| b.is_ascii_alphanumeric() || b":/?=&%._-+".contains(&b))
}

const OPENED: &str = "it was opened after the list was made, so it was left alone. Tick it again to move it all the same";
/// What must be asked again just before moving. The list may be hours old.
struct Fresh { running: Vec<PathBuf>, left: Option<HashSet<String>>, admin: bool }
impl Fresh {
    fn here(chosen: &[Thing]) -> Fresh {
        // Something may have been installed since. Only the names are compared again, which takes a second or two.
        let left = chosen.iter().any(|t| t.group == "leftovers").then(|| {
            let shops = Shops::here();
            let facts = Facts::here(shops.all(), shops.told.claimed.clone(), shops.known.clone());
            steam_left(&shops).into_iter().map(|(p, ..)| p).chain(leftovers::find(&facts, &Roots::here(shops.told.shelves.clone())).into_iter().map(|l| l.path)).map(|p| low(&p)).collect()
        });
        Fresh { running: running(), left, admin: chosen.iter().any(|t| t.admin) && win::is_admin() }
    }
}
/// What of a thing is still as it was found and used by nobody.
fn unchanged<'a>(t: &'a Thing, fresh: &Fresh) -> Res<Vec<&'a (PathBuf, Size)>> {
    if t.user.open(&fresh.running) { return Err(if t.user.called.is_empty() { "a program that uses it is open. Close it first".into() } else { format!("{} is open. Close it first", t.user.called) }); }
    let (mut same, mut worst) = (Vec::new(), "");
    for part in &t.paths {
        let (path, then) = part;
        let wrong = match measure(path) {
            Some(s) if (s.size, s.files, s.changed, s.which) == (then.size, then.files, then.changed, then.which) => {
                if in_use(&fresh.running, path) { "it is in use now, so it was left alone" }
                else if t.group == "leftovers" && !fresh.left.as_ref().is_some_and(|l| l.contains(&low(path))) { "an installed program may need it after all, so it was left alone" }
                else if s.used > then.used { if t.group == "downloads" || t.group == "large" { OPENED } else { "it was used after the list was made, so it was left alone. Look again" } }
                else { "" }
            }
            _ => "it has changed since, so it was left alone",
        };
        if wrong.is_empty() { same.push(part); } else { worst = wrong; }
    }
    if same.is_empty() || (!many(t) && same.len() < t.paths.len()) { return Err(worst.into()); }
    Ok(same)
}
/// Of many old files or folders some may be in use by now. Those stay, and the others go.
fn many(t: &Thing) -> bool { t.group == "temp" || t.group == "caches" || t.note == "empty" }
/// The same thing as it is now, after its owner was told that it was opened since. The next time that is no surprise.
fn seen_again(t: &Thing) -> Option<Thing> {
    let paths: Vec<(PathBuf, Size)> = t.paths.iter().map(|(p, _)| Some((p.clone(), measure(p)?))).collect::<Option<_>>()?;
    Some(Thing { used: newest(&paths), suggested: false, paths, ..t.clone() })
}

/// Moves things, each if it is still as it was found and fits. Returns the bytes moved, or why it was not. Things that need
/// administrator rights go together, as Windows asks for them once for each time it is told to move.
fn to_bin(things: &[&Thing], fresh: &Fresh) -> Vec<Res<u64>> {
    let mut room: HashMap<String, (u64, u64)> = HashMap::new();
    let checked: Vec<Res<Vec<&(PathBuf, Size)>>> = things.iter().map(|t| {
        if t.admin && !fresh.admin { return Err("only an administrator of this PC can move it, so it was left alone".into()); }
        let paths = unchanged(t, fresh)?;
        let mut drives: BTreeMap<String, u64> = BTreeMap::new();
        for (p, s) in &paths { *drives.entry(p.components().next().map(|c| low(c.as_os_str().as_ref())).unwrap_or_default()).or_default() += s.size; }
        for (drive, size) in &drives {
            let on_it = paths.iter().find(|(p, _)| low(p).starts_with(drive)).map(|(p, _)| p).ok_or("Windows did not find it")?;
            let left = match room.get(drive) { Some(r) => *r, None => win::bin_room(on_it)? };
            if *size > left.1 { return Err("it is too large for the Recycle Bin, so it was left alone. Use Show to delete it yourself".into()); }
            if *size > left.0 { return Err("the Recycle Bin is too full. Empty it first".into()); }
            room.insert(drive.clone(), left);
        }
        for (drive, size) in drives { if let Some(r) = room.get_mut(&drive) { r.0 -= size; } }
        Ok(paths)
    }).collect();
    let all: Vec<PathBuf> = checked.iter().flatten().flatten().map(|(p, _)| p.clone()).collect();
    let result = if all.is_empty() { Ok(()) } else { win::recycle(&all, things.iter().any(|t| t.admin)) };
    things.iter().zip(checked).map(|(t, paths)| {
        let paths = paths?;
        let gone: Vec<u64> = paths.iter().filter(|(p, _)| std::fs::symlink_metadata(p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)).map(|(_, s)| s.size).collect();
        if !gone.is_empty() && (many(t) || gone.len() == paths.len()) { return Ok(gone.iter().sum()); }
        Err(result.clone().err().unwrap_or_else(|| "Windows did not move it. It may be open in a program".into()))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Folder { let f = std::env::temp_dir().join(format!("kbsetup-test-{name}-{}", std::process::id())); std::fs::create_dir_all(&f).unwrap(); Folder(f) }
        /// Makes a file of this size that was last used so many days ago.
        fn file(&self, name: &str, size: u64, days: u64) -> PathBuf {
            use std::os::windows::fs::FileTimesExt;
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let f = std::fs::File::create(&path).unwrap();
            f.set_len(size).unwrap();
            let then = SystemTime::now() - Duration::from_millis(days * DAY);
            f.set_times(std::fs::FileTimes::new().set_accessed(then).set_modified(then).set_created(then)).unwrap();
            path
        }
    }
    impl Drop for Folder { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    fn places(f: &Folder) -> Places { Places { downloads: Some(f.0.join("down")), personal: vec![f.0.join("docs"), f.0.join("down")], temp: Some(f.0.join("temp")), onedrive: Some(f.0.join("docs\\cloud")), running: vec![f.0.join("down\\running\\tool.exe")], knows_use: true, ..Places::default() } }

    /// Nothing runs, and nothing was installed since.
    fn quiet() -> Fresh { Fresh { running: Vec::new(), left: None, admin: false } }

    #[test]
    fn old_versions_are_waste_whoever_read_them_since() {
        let f = Folder::new("versions");
        let read = |path: PathBuf| std::fs::File::options().write(true).open(path).unwrap().set_times(std::fs::FileTimes::new().set_accessed(SystemTime::now())).unwrap();
        for v in ["version-c", "version-b", "version-a", "version-d"] { read(f.file(&format!("local\\Roblox\\Versions\\{v}\\RobloxPlayerBeta.exe"), 60 * MB, 100)); }
        read(f.file("local\\Spotify\\Data\\a.file", 60 * MB, 100));
        let mut places = places(&f);
        places.roots.local = f.0.join("local");
        let mut shops = Shops { installed: vec![("Roblox Player".into(), f.0.join("local\\Roblox\\Versions\\version-b\\").to_string_lossy().into_owned())], ..Shops::default() };
        let found = |shops: &Shops| filled_again(&places, shops, now()).into_iter().map(|t| (t.name, t.paths.iter().map(|(p, _)| name_of(p)).collect::<Vec<_>>().join(" "), t.suggested, t.changed)).collect::<Vec<_>>();
        let songs = ("Songs Spotify kept".to_string(), "Data".to_string(), false, false);
        assert_eq!(found(&shops), [songs.clone(), ("Older versions of Roblox".into(), "version-c version-a".into(), true, true)], "neither the last one nor the one Windows starts");
        shops.installed.clear();
        f.file("local\\Roblox\\Versions\\version-a\\new.dll", 1, 3);
        assert_eq!(found(&shops), [songs, ("Older versions of Roblox".into(), "version-c version-b".into(), true, true)], "and nothing that came lately");
    }

    #[test]
    fn only_old_things_are_suggested() {
        let f = Folder::new("old");
        f.file("down\\setup.exe", 20 * MB, 40);
        f.file("down\\new.exe", 20 * MB, 2);
        f.file("down\\film.mkv", 30 * MB, 40);
        f.file("down\\small.txt", 100, 900);
        f.file("down\\mod.zip", 15 * MB, 40);
        f.file("down\\mod\\a.bin", 15 * MB, 400);
        f.file("down\\half\\old.bin", 15 * MB, 400);
        f.file("down\\half\\new.bin", 1, 1);
        f.file("down\\running\\tool.exe", 15 * MB, 400);
        let found = downloads(&places(&f), &Shops::default(), now());
        let get = |name: &str| found.iter().find(|t| t.name == name).map(|t| (t.suggested, t.note));
        assert_eq!(get("setup.exe"), Some((true, "installer")));
        assert_eq!(get("new.exe"), Some((false, "installer")));
        assert_eq!(get("film.mkv"), Some((false, "")));
        assert_eq!(get("mod.zip"), Some((true, "unpacked")));
        assert_eq!(get("mod"), Some((true, "folder")));
        assert_eq!(get("half"), Some((false, "folder")), "one new file makes the whole folder new");
        assert_eq!((get("small.txt"), get("running")), (None, None));
        let kept = sorted(found, &[f.0.join("down\\mod").to_string_lossy().to_lowercase()]);
        assert!(kept[0].suggested && !kept.iter().any(|t| t.name == "mod"));
    }

    #[test]
    fn large_files_are_found_anywhere_but_never_mail_or_systems() {
        let f = Folder::new("large");
        f.file("docs\\a\\b\\film.mp4", LARGE, 400);
        f.file("docs\\cloud\\other.mp4", LARGE, 200);
        f.file("docs\\mail.pst", LARGE, 400);
        f.file("docs\\new.mp4", LARGE, 20);
        f.file("docs\\x\\.git\\pack", LARGE, 400);
        f.file("down\\film.mkv", LARGE, 400);
        let mut found: Vec<_> = large(&places(&f), &Shops::default(), now()).into_iter().map(|t| (t.name, t.suggested, t.cloud)).collect();
        found.sort();
        assert_eq!(found, [("film.mp4".to_string(), true, false), ("other.mp4".to_string(), false, true)]);
    }

    #[test]
    #[ignore = "puts a small file in the Recycle Bin of this PC"]
    fn what_changed_since_is_left_alone_and_the_rest_goes_to_the_bin() {
        let f = Folder::new("bin");
        let (old, other) = (f.file("temp\\old.tmp", 2 * MB, 30), f.file("temp\\dir\\x.tmp", MB, 30));
        let fresh = f.file("temp\\fresh.tmp", MB, 1);
        let mut found = temporary(&places(&f), &Shops::default(), now());
        assert_eq!((found.len(), found[0].size, found[0].paths.len()), (1, 3 * MB, 2));
        std::fs::write(&other, "in use again").unwrap();
        assert_eq!(to_bin(&[&found[0]], &quiet()), [Ok(2 * MB)]);
        assert!(!old.exists() && other.exists() && fresh.exists());
        let t = found.pop().unwrap();
        assert!(to_bin(&[&Thing { group: "downloads", ..t }], &quiet())[0].is_err());
        assert!(other.exists());
    }

    #[test]
    #[ignore = "looks at this PC, only reading, and prints what it finds"]
    fn what_a_look_finds_here() {
        let clock = std::time::Instant::now();
        let lap = |what: &str| println!("{:>6} ms  {what}", clock.elapsed().as_millis());
        let shops = Shops::here();
        let places = Places::here(&shops);
        lap("asked the shops");
        // What takes how long, one by one.
        win::installed_programs(); lap("- programs");
        let n = win::shortcuts().len(); lap(&format!("- {n} shortcuts"));
        win::registered_programs(); lap("- registered");
        win::running_files(); lap("- running");
        win::store_apps(); lap("- store apps");
        let started = win::started_before(); lap("- started before");
        let there = started.iter().filter(|(f, ..)| std::fs::metadata(f).is_ok()).count(); lap(&format!("- {there} of {} there", started.len()));
        let facts = Facts::here(shops.all(), shops.told.claimed.clone(), shops.known.clone());
        println!("{} programs, {} shortcuts, {} files, {} store apps, {} started and there, {} started and gone, {} games, {} known to Steam, sure {}", facts.programs.len(), facts.shortcuts.len(), facts.files.len(), facts.store.len(), facts.started.len(), facts.gone.len(), facts.games.len(), facts.steam.len(), shops.sure);
        lap("asked Windows");
        let names = leftovers::find(&facts, &places.roots);
        lap(&format!("compared the names: {} left, {} of them surely gone", names.len(), names.iter().filter(|l| l.gone).count()));
        let searches: [(&str, fn(&Places, &Shops, u64) -> Vec<Thing>); 6] = [("games", games_here), ("leftovers", left_behind), ("caches", filled_again), ("downloads", downloads), ("large", large), ("temp", temporary)];
        for (what, search) in searches { let n = search(&places, &shops, now()).len(); lap(&format!("{what}: {n}")); }
        let again = std::time::Instant::now();
        let shops = Shops::here();
        let found = sorted(look_everywhere(&Places::here(&shops), &shops, now()), &[]);
        println!("a whole look took {} ms and at most {} MB of memory", again.elapsed().as_millis(), win::most_memory() >> 20);
        let only = std::env::var("KB_GROUPS").unwrap_or_default();
        for group in ["games", "leftovers", "caches", "downloads", "large", "temp"] {
            let all: Vec<&Thing> = found.iter().filter(|t| t.group == group).collect();
            println!("\n== {group}: {} lines, {} MB; suggested {} lines, {} MB", all.len(), all.iter().map(|t| t.size).sum::<u64>() / MB, all.iter().filter(|t| t.suggested).count(), all.iter().filter(|t| t.suggested).map(|t| t.size).sum::<u64>() / MB);
            if !only.split(',').any(|g| g == group) { continue; }
            for t in all { println!("{} {:>8.1} MB {:14} {}{}{} [{}] {} | {} | {} | {}", if t.suggested { "*" } else { " " }, t.size as f64 / MB as f64, month(t.used), if t.saves { "S" } else { "-" }, if t.admin { "A" } else { "-" }, if t.cloud { "C" } else { "-" }, t.note, t.shop, t.name, t.place.parent().unwrap_or(&t.place).display(), t.why.join(". ")); }
        }
    }

    #[test]
    fn a_large_folder_adds_up_the_same_on_many_threads() {
        let f = Folder::new("many");
        for i in 0..400 { f.file(&format!("a/b{}/c{}/f{i}.bin", i % 7, i % 30), 100 + i, 50 + i % 90); }
        f.file("top.bin", 5, 9);
        let (one, many) = (measure(&f.0).unwrap(), measure_large(&f.0, true).unwrap());
        assert_eq!((one.size, one.files, one.changed, one.used, one.cloud), (many.size, many.files, many.changed, many.used, many.cloud));
        assert_eq!((many.files, many.size), (401, (0..400).map(|i| 100 + i).sum::<u64>() + 5));
        assert!(measure_large(&f.0.join("not here"), true).is_none());
    }

    #[test]
    fn names_are_those_of_the_game() {
        assert_eq!(["The Pack version 1.0 (64-bit)", "Roblox Player for someone", "Need for Speed", "Overwatch"].map(|n| short(n, "someone")), ["The Pack", "Roblox Player", "Need for Speed", "Overwatch"]);
        assert!(is_shop("Ubisoft Connect") && !is_shop("Overwatch"));
    }

    #[test]
    fn the_page_can_only_name_what_was_found() {
        let s = Storage::new(&json!({ "kept": ["a", 1] }));
        assert_eq!(s.saved(), json!({ "kept": ["a"] }));
        for bad in [json!(["C:\\Windows"]), json!([]), json!(null), json!("t0")] { assert!(s.bin(&bad).is_err()); }
        assert!(s.show("t0").is_err() && s.uninstall("t0").is_err() && s.keep("t0").is_err());
        assert_eq!(s.read()["busy"], "");
    }
}
