//! Finds what takes space and has not been used for long: games, downloads, large files, what removed games left behind and
//! old temporary files. It only looks when asked, and never removes anything by itself. Files go to the Recycle Bin, or stay
//! where they are when they do not fit there. Games are uninstalled by the shop they came from.
use crate::util::{lock, now, text, Res};
use crate::{games, win};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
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
const LEFT_DAYS: u64 = 30;
const SMALL: u64 = 10 * MB; // downloads below this are not worth a line
const LARGE: u64 = 100 * MB;
const MOST: usize = 80; // lines in one group, the largest first
const MOST_FILES: u64 = 2_000_000;

/// What was found at one place. A change of `size`, `files` or `changed` since then means it is in use after all.
#[derive(Clone, Debug, Default, PartialEq)]
struct Size { size: u64, files: u64, changed: u64, used: u64, cloud: bool }

#[derive(Clone)]
struct Thing {
    id: String,
    key: String, // the same each time, for what its owner wants to keep
    group: &'static str,
    name: String,
    note: &'static str,
    size: u64,
    used: u64, // when it was last used in any way, or 0 when that is not known
    suggested: bool,
    cloud: bool, // in OneDrive, so it disappears there too
    steam: Option<String>,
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

/// Adds one file to the sum, or puts what a folder holds in the queue. None when a part cannot be seen or is a link, as
/// the age of the whole is not certain then.
fn add(s: &mut Size, path: &Path, m: &Metadata, left: &mut Vec<(PathBuf, Metadata)>) -> Option<()> {
    if is_link(m) || only_in_cloud(m) || s.files > MOST_FILES { return None; }
    s.cloud |= is_cloud(m);
    if m.is_dir() {
        for entry in std::fs::read_dir(path).ok()? { let entry = entry.ok()?; left.push((entry.path(), entry.metadata().ok()?)); }
    } else {
        s.size += m.len();
        s.files += 1;
        s.changed = s.changed.max(ms(m.modified()));
        s.used = s.used.max(ms(m.created())).max(ms(m.accessed()));
    }
    Some(())
}
fn finish(mut s: Size, path: &Path) -> Option<Size> {
    s.used = s.used.max(s.changed);
    if s.files == 0 { s.used = ms(std::fs::symlink_metadata(path).ok()?.modified()); }
    Some(s)
}
fn measure(path: &Path) -> Option<Size> {
    let mut s = Size::default();
    let mut left = vec![(path.to_path_buf(), std::fs::symlink_metadata(path).ok()?)];
    while let Some((path, m)) = left.pop() { add(&mut s, &path, &m, &mut left)?; }
    finish(s, path)
}
/// The same for a folder that may hold very many files: opened up until there is enough to share out between threads.
fn measure_large(path: &Path) -> Option<Size> {
    let mut s = Size::default();
    let mut left = vec![(path.to_path_buf(), std::fs::symlink_metadata(path).ok()?)];
    for _ in 0..6 {
        if left.is_empty() || left.len() > 200 { break; }
        for (path, m) in std::mem::take(&mut left) { add(&mut s, &path, &m, &mut left)?; }
    }
    let parts = together(left, |(path, m)| {
        let (mut s, mut left) = (Size::default(), vec![(path, m)]);
        while let Some((path, m)) = left.pop() { if add(&mut s, &path, &m, &mut left).is_none() { return Some(None); } }
        Some(Some(s))
    });
    for part in parts {
        let p = part?;
        (s.size, s.files, s.cloud) = (s.size + p.size, s.files + p.files, s.cloud | p.cloud);
        (s.changed, s.used) = (s.changed.max(p.changed), s.used.max(p.used));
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
fn inside(path: &Path, folder: &Path) -> bool { let low = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase()); low(path).starts_with(low(folder)) }
fn name_of(path: &Path) -> String { path.file_name().unwrap_or_default().to_string_lossy().into_owned() }
fn ending(path: &Path) -> String { path.extension().unwrap_or_default().to_string_lossy().to_lowercase() }
fn entries(folder: &Path) -> Vec<(PathBuf, Metadata)> { std::fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|e| Some((e.path(), e.metadata().ok()?))).collect() }

/// Everything the search needs to know about this PC, so that the tests can look in a folder of their own.
struct Places { downloads: Option<PathBuf>, personal: Vec<PathBuf>, temp: Option<PathBuf>, dumps: Option<PathBuf>, onedrive: Option<PathBuf>, running: Vec<PathBuf> }
impl Places {
    fn here() -> Places {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let mut running: Vec<PathBuf> = win::programs().into_iter().map(PathBuf::from).collect();
        running.extend(std::env::current_exe());
        Places {
            downloads: win::known_folder("Downloads"),
            personal: ["Desktop", "Documents", "Pictures", "Videos", "Music"].into_iter().filter_map(win::known_folder).collect(),
            temp: std::env::var_os("TEMP").map(PathBuf::from).filter(|t| local.as_ref().is_some_and(|l| inside(t, l) && t != l)),
            dumps: local.map(|l| l.join("CrashDumps")),
            onedrive: std::env::var_os("OneDrive").map(PathBuf::from),
            running,
        }
    }
    fn in_use(&self, path: &Path) -> bool { self.running.iter().any(|r| inside(r, path)) }
    fn cloud(&self, path: &Path, s: &Size) -> bool { s.cloud || self.onedrive.as_ref().is_some_and(|o| inside(path, o)) }
}

fn file_thing(group: &'static str, path: PathBuf, s: Size, places: &Places) -> Thing {
    Thing { id: String::new(), key: path.to_string_lossy().to_lowercase(), group, name: name_of(&path), note: "", size: s.size, used: s.used, suggested: false,
        cloud: places.cloud(&path, &s), steam: None, place: path.clone(), paths: vec![(path, s)] }
}

fn downloads(places: &Places, at: u64) -> Vec<Thing> {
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
        t.suggested = older(t.used, if installer || unpacked { INSTALLER_DAYS } else { DOWNLOAD_DAYS }, at);
        Some(t)
    })
}

/// Single large files in the personal folders that nothing has touched for long.
fn large(places: &Places, at: u64) -> Vec<Thing> {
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
            t.suggested = PLAIN.contains(&ending(&t.place).as_str()) && older(t.used, 2 * LARGE_DAYS, at);
            found.push(t);
        }
    }
    found
}

/// Old temporary files as one line. A folder counts as old when everything in it is.
fn temporary(places: &Places, at: u64) -> Vec<Thing> {
    [(&places.temp, "Temporary files", "temp"), (&places.dumps, "Reports of crashed programs", "dumps")].into_iter().filter_map(|(folder, name, note)| {
        let folder = folder.as_ref()?;
        let paths: Vec<(PathBuf, Size)> = together(entries(folder), |(p, _)| { if places.in_use(&p) { return None; } let s = measure(&p)?; older(s.used, TEMP_DAYS, at).then_some((p, s)) });
        let size = paths.iter().map(|(_, s)| s.size).sum();
        (size >= MB).then(|| Thing { id: String::new(), key: note.into(), group: "temp", name: name.into(), note, size, used: paths.iter().map(|(_, s)| s.used).max().unwrap_or(0),
            suggested: true, cloud: false, steam: None, place: folder.clone(), paths })
    }).collect()
}

fn is_shop(name: &str) -> bool { let n = name.to_lowercase(); ["battle.net", "connect", "launcher", "client", "galaxy", "ea app", "steam"].iter().any(|w| n.contains(w)) }
/// "Game version 1.0 (64-bit)" and "Game for (who uses this PC)" without what only the installer needs.
fn short<'a>(name: &'a str, who: &str) -> &'a str {
    [" version ", " (64-bit)", " (x64)", &format!(" for {who}")].iter().filter_map(|w| name.find(*w)).filter(|at| *at > 2).min().map_or(name, |at| &name[..at])
}

/// Games with their size and when they were last played, and the folders that removed Steam games left behind.
fn games_here(places: &Places, at: u64) -> Vec<Thing> {
    let played: Vec<(PathBuf, u64)> = win::games_played().into_iter().map(|(file, when)| (PathBuf::from(file), when)).collect();
    let last = |folder: &Path| played.iter().filter(|(file, _)| inside(file, folder)).map(|(_, when)| *when).max().unwrap_or(0);
    let game = |name: String, key: String, folder: PathBuf, size: u64, steam: Option<String>, used: u64| {
        let since = ms(std::fs::metadata(&folder).and_then(|m| m.created())); // a game installed lately has had no time to be played
        let never = steam.is_some() && used == 0;
        Thing { id: String::new(), key, group: "games", name, note: if never { "never" } else { "" }, size, used, cloud: false, steam, paths: Vec::new(),
            suggested: older(used, GAME_DAYS, at) || (never && older(since, 30, at)), place: folder }
    };
    let mut found = Vec::new();
    let libraries = games::steam_libraries();
    let ids: HashSet<&str> = libraries.iter().flat_map(|l| l.games.iter().map(|g| g.id.as_str())).collect();
    let complete = libraries.iter().all(|l| l.complete);
    for library in &libraries {
        let common = library.folder.join("common");
        for g in library.games.iter().filter(|g| !games::not_a_game(&g.id)) {
            let folder = common.join(&g.folder);
            if !folder.is_dir() || g.size < 5 * SMALL || places.in_use(&folder) { continue; }
            let used = g.played.max(last(&folder));
            found.push(game(g.name.clone(), format!("steam-{}", g.id), folder, g.size, Some(g.id.clone()), used));
        }
        if !complete { continue; } // a game whose file could not be read would look like a removed one
        let known: HashSet<String> = library.games.iter().map(|g| g.folder.to_lowercase()).collect();
        let left = entries(&common).into_iter().filter(|(p, m)| m.is_dir() && !known.contains(&name_of(p).to_lowercase()) && !name_of(p).to_lowercase().starts_with("steam"))
            .chain(entries(&library.folder.join("workshop\\content")).into_iter().filter(|(p, m)| m.is_dir() && !ids.contains(name_of(p).as_str())));
        for (path, s) in together(left.collect(), |(path, _)| measure_large(&path).map(|s| (path, s))) {
            if s.size < SMALL || places.in_use(&path) || !older(s.used.max(last(&path)), LEFT_DAYS, at) { continue; }
            let workshop = inside(&path, &library.folder.join("workshop"));
            let mut t = file_thing("leftovers", path, s, places);
            if workshop { (t.name, t.note) = (format!("Workshop files of game {}", t.name), "workshop"); }
            t.suggested = true;
            found.push(t);
        }
    }
    let mut folders: HashMap<String, (String, PathBuf)> = games::other_folders().into_iter().map(|(g, f)| (f.to_string_lossy().to_lowercase(), (g.name, f))).collect();
    // Games in a place of their own: Windows knows the program as a game, and where it is installed.
    let mut installed = win::installed();
    installed.sort_by_key(|(_, folder)| std::cmp::Reverse(folder.len())); // a game before the shop whose folder it lies in
    for (name, folder) in installed {
        if is_shop(&name) { continue; }
        let path = PathBuf::from(&folder);
        if path.components().count() < 3 || last(&path) == 0 || libraries.iter().any(|l| inside(&path, &l.folder)) || folders.values().any(|(_, f)| inside(&path, f) || inside(f, &path)) { continue; }
        folders.insert(folder.to_lowercase(), (short(&name, &std::env::var("USERNAME").unwrap_or_default()).into(), path));
    }
    for (key, name, folder, s) in together(folders.into_iter().collect(), |(key, (name, folder))| if places.in_use(&folder) { None } else { measure_large(&folder).map(|s| (key, name, folder, s)) }) {
        if s.size < 200 * MB { continue; }
        let used = last(&folder);
        found.push(game(name, key, folder, s.size, None, used));
    }
    found
}

/// The largest of each group, with what is suggested before the rest.
fn sorted(mut things: Vec<Thing>, kept: &[String]) -> Vec<Thing> {
    things.retain(|t| !kept.contains(&t.key));
    things.sort_by(|a, b| b.suggested.cmp(&a.suggested).then(b.size.cmp(&a.size)));
    let mut count: HashMap<&str, usize> = HashMap::new();
    things.retain(|t| { let n = count.entry(t.group).or_default(); *n += 1; *n <= MOST });
    things
}

impl Storage {
    pub fn new(saved: &Value) -> Storage {
        Storage { now: Arc::default(), kept: Mutex::new(saved["kept"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(str::to_string)).collect()) }
    }
    pub fn saved(&self) -> Value { json!({ "kept": *lock(&self.kept) }) }

    pub fn read(&self) -> Value {
        let (size, count) = win::recycle_bin();
        let n = lock(&self.now);
        let things: Vec<Value> = n.things.iter().map(|t| json!({ "id": t.id, "group": t.group, "name": t.name, "note": t.note, "size": t.size, "used": t.used,
            "suggested": t.suggested, "cloud": t.cloud, "steam": t.steam.is_some(), "where": t.place.parent().unwrap_or(&t.place).to_string_lossy() })).collect();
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

    /// Starts looking, everywhere at once.
    pub fn look(&self) -> Res<()> {
        self.begin("looking")?;
        let kept = lock(&self.kept).clone();
        self.work(move |shared| {
            let (places, at) = (Places::here(), now());
            let searches: Vec<fn(&Places, u64) -> Vec<Thing>> = vec![games_here, downloads, large, temporary];
            let found = sorted(together(searches, |search| Some(search(&places, at))).concat(), &kept);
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
        let chosen: Vec<Thing> = ids.iter().map(|id| self.thing(id)).collect::<Res<_>>()?;
        if chosen.is_empty() || chosen.iter().any(|t| t.paths.is_empty()) { return Err("Tick something first".into()); }
        self.begin("moving")?;
        self.work(move |shared| {
            let (mut moved, mut size, mut errors) = (Vec::new(), 0, Vec::new());
            for t in &chosen {
                match to_bin(t) {
                    Ok(gone) => { size += gone; moved.push(t.id.clone()); }
                    Err(e) => errors.push(format!("{}: {e}", t.name)),
                }
            }
            let mut n = lock(shared);
            n.things.retain(|t| !moved.contains(&t.id));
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

    /// Steam asks once more itself. For the others, Windows' own list of programs has the button.
    pub fn uninstall(&self, id: &str) -> Res<()> {
        let t = self.thing(id)?;
        if t.group != "games" { return Err("That is not a game".into()); }
        match t.steam { Some(id) if id.bytes().all(|b| b.is_ascii_digit()) => win::open(&format!("steam://uninstall/{id}"), ""), _ => win::open("ms-settings:appsfeatures", "") }
        Ok(())
    }
    pub fn show(&self, id: &str) -> Res<()> {
        let t = self.thing(id)?;
        if !t.place.exists() { return Err("It is not there any more. Look again".into()); }
        let one = t.group == "temp";
        win::open("explorer.exe", &if one { format!("\"{}\"", t.place.display()) } else { format!("/select,\"{}\"", t.place.display()) });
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

/// Moves one thing, if it is still as it was found and fits. Returns the bytes moved.
fn to_bin(t: &Thing) -> Res<u64> {
    let same = |(path, then): &(PathBuf, Size)| measure(path).is_some_and(|s| (s.size, s.files, s.changed) == (then.size, then.files, then.changed));
    let many = t.group == "temp"; // of many temporary files, some may be in use by now. Those stay
    let paths: Vec<&(PathBuf, Size)> = t.paths.iter().filter(|p| same(p)).collect();
    if paths.is_empty() || (!many && paths.len() < t.paths.len()) { return Err("it has changed since, so it was left alone".into()); }
    let size: u64 = paths.iter().map(|(_, s)| s.size).sum();
    let room = win::bin_room(&t.place)?;
    if size > room.1 { return Err("it is too large for the Recycle Bin, so it was left alone. Use Show to delete it yourself".into()); }
    if size > room.0 { return Err("the Recycle Bin is too full. Empty it first".into()); }
    let result = win::recycle(&paths.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>());
    let gone: u64 = paths.iter().filter(|(p, _)| !p.exists()).map(|(_, s)| s.size).sum();
    if gone > 0 && (many || gone == size) { return Ok(gone); }
    Err(result.err().unwrap_or_else(|| "Windows did not move it. It may be open in a program".into()))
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
    fn places(f: &Folder) -> Places { Places { downloads: Some(f.0.join("down")), personal: vec![f.0.join("docs"), f.0.join("down")], temp: Some(f.0.join("temp")), dumps: None, onedrive: Some(f.0.join("docs\\cloud")), running: vec![f.0.join("down\\running\\tool.exe")] } }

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
        let found = downloads(&places(&f), now());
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
        let mut found: Vec<_> = large(&places(&f), now()).into_iter().map(|t| (t.name, t.suggested, t.cloud)).collect();
        found.sort();
        assert_eq!(found, [("film.mp4".to_string(), true, false), ("other.mp4".to_string(), false, true)]);
    }

    #[test]
    #[ignore = "puts a small file in the Recycle Bin of this PC"]
    fn what_changed_since_is_left_alone_and_the_rest_goes_to_the_bin() {
        let f = Folder::new("bin");
        let (old, other) = (f.file("temp\\old.tmp", 2 * MB, 30), f.file("temp\\dir\\x.tmp", MB, 30));
        let fresh = f.file("temp\\fresh.tmp", MB, 1);
        let mut found = temporary(&places(&f), now());
        assert_eq!((found.len(), found[0].size, found[0].paths.len()), (1, 3 * MB, 2));
        std::fs::write(&other, "in use again").unwrap();
        assert_eq!(to_bin(&found[0]), Ok(2 * MB));
        assert!(!old.exists() && other.exists() && fresh.exists());
        let t = found.pop().unwrap();
        assert!(to_bin(&Thing { group: "downloads", ..t }).is_err());
        assert!(other.exists());
    }

    #[test]
    fn a_large_folder_adds_up_the_same_on_many_threads() {
        let f = Folder::new("many");
        for i in 0..400 { f.file(&format!("a/b{}/c{}/f{i}.bin", i % 7, i % 30), 100 + i, 50 + i % 90); }
        f.file("top.bin", 5, 9);
        let (one, many) = (measure(&f.0).unwrap(), measure_large(&f.0).unwrap());
        assert_eq!((one.size, one.files, one.changed, one.used, one.cloud), (many.size, many.files, many.changed, many.used, many.cloud));
        assert_eq!((many.files, many.size), (401, (0..400).map(|i| 100 + i).sum::<u64>() + 5));
        assert!(measure_large(&f.0.join("not here")).is_none());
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
