//! Installed games from other shops than Steam, from what those shops have left on this PC. A folder counts only when a record of
//! its shop or Windows' list of programs names it. One that lies among the games and is in no record is for leftovers.rs to judge.
use crate::util::wide;
use serde_json::Value;
use std::collections::HashSet;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use windows::core::{s, w, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_MORE_DATA;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_VALUE_TYPE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ};

/// `key` is the same each time. `size` is what the shop wrote down, 0 when it did not. `remove` is an address that only this shop
/// understands and that starts its own removal; None when it has none.
#[derive(Clone, Debug, PartialEq)]
pub struct ShopGame { pub shop: &'static str, pub key: String, pub name: String, pub folder: PathBuf, pub size: u64, pub remove: Option<String> }

/// What the shops know: their games, the folders that are theirs without being a finished game (a download under way, a launcher,
/// an engine, an add-on), and where they were told to put games.
#[derive(Default)]
struct Found { games: Vec<ShopGame>, others: Vec<PathBuf>, places: Vec<String> }

pub fn games() -> Vec<ShopGame> { look(&here()).games }

/// Everything the shops say, asked once. `shelves` are the folders in which they keep games: each folder in one of them is one
/// game, or in `claimed`, or left behind.
#[derive(Default)]
pub struct Told { pub games: Vec<ShopGame>, pub shelves: Vec<PathBuf>, pub claimed: Vec<PathBuf> }
pub fn told() -> Told { let pc = here(); let found = look(&pc); Told { shelves: shelves_of(&pc, &found), claimed: claimed_of(&pc, &found), games: found.games } }

/// The shop whose files lie in a folder that is in no record.
pub fn made_by(folder: &Path) -> Option<&'static str> {
    const SIGNS: [(&str, &str); 8] = [(".egstore", "Epic Games"), ("__Installer\\installerdata.xml", "EA"), ("uplay_install.manifest", "Ubisoft"), ("uplay_install.state", "Ubisoft"),
        (".build.info", "Battle.net"), ("Content\\MicrosoftGame.config", "Xbox"), (".itch\\receipt.json.gz", "itch"), ("fuel.json", "Amazon Games")];
    if let Some((_, shop)) = SIGNS.iter().find(|(file, _)| folder.join(file).exists()) { return Some(shop); }
    let gog = |n: &str| n.starts_with("goggame-") && n.ends_with(".info");
    std::fs::read_dir(folder).ok()?.flatten().any(|f| gog(&f.file_name().to_string_lossy().to_lowercase())).then_some("GOG")
}

// ---- What is on this PC ----

/// One line of Windows' list of programs. What it does not say is empty.
#[derive(Clone, Default)]
struct Program { key: String, name: String, maker: String, folder: String, command: String, size: u64, epic: String }
/// A key of the registry with the values that were asked for, in that order.
type Entry = (String, Vec<String>);
/// Everything that is read, so that a test can give a PC of its own. `programs` are those that say where they are.
struct Pc { programs: Vec<Program>, ubisoft: Vec<Entry>, gog: Vec<Entry>, ea: Vec<Entry>, rockstar: Vec<Entry>, xbox: Vec<Entry>, data: PathBuf, roaming: PathBuf, local: PathBuf, epic: Option<PathBuf>, drives: Vec<PathBuf>, ask: fn(&str, &str) -> Option<String> }

const MACHINE: HKEY = HKEY_LOCAL_MACHINE;
const LIST: &str = "Microsoft\\Windows\\CurrentVersion\\Uninstall";

fn here() -> Pc {
    // Shops are 32-bit programs for the most part, and Windows keeps what those write apart.
    let both = |key: &str, values: &[&str]| -> Vec<Entry> { ["SOFTWARE\\WOW6432Node", "SOFTWARE"].iter().flat_map(|r| entries(MACHINE, &format!("{r}\\{key}"), values)).collect() };
    let place = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map_or_else(|| "C:\\ProgramData".into(), PathBuf::from);
    const SAYS: [&str; 6] = ["InstallLocation", "DisplayName", "Publisher", "UninstallString", "EstimatedSize", "EpicAppId"];
    let programs = both(LIST, &SAYS).into_iter().chain(entries(HKEY_CURRENT_USER, &format!("Software\\{LIST}"), &SAYS)).map(|(key, v)| {
        let [folder, name, maker, command, size, epic] = <[String; 6]>::try_from(v).unwrap_or_default();
        Program { key, name, maker, folder, command, size: size.parse::<u64>().unwrap_or(0) * 1024, epic }
    }).collect();
    const PACKAGES: &str = "SOFTWARE\\Microsoft\\GamingServices\\PackageRepository\\Root";
    let xbox = entries(MACHINE, PACKAGES, &[]).into_iter().flat_map(|(k, _)| entries(MACHINE, &format!("{PACKAGES}\\{k}"), &["Root", "Package"])).collect();
    Pc {
        programs, xbox, ubisoft: both("Ubisoft\\Launcher\\Installs", &["InstallDir"]), gog: both("GOG.com\\Games", &["path", "gameName", "dependsOn"]),
        ea: ["EA Games", "Electronic Arts", "EA SPORTS", "Maxis"].iter().flat_map(|k| both(k, &["Install Dir", "DisplayName"])).collect(),
        rockstar: both("Rockstar Games", &["InstallFolder"]),
        data: place("ProgramData"), roaming: place("APPDATA"), local: place("LOCALAPPDATA"),
        epic: crate::win::registry_text("Software\\Epic Games\\EpicGamesLauncher", "AppDataPath").map(PathBuf::from),
        drives: crate::win::drives().into_iter().map(|(name, ..)| format!("{name}\\").into()).collect(),
        ask: |key, value| Some(entries_of(MACHINE, key, &[value]).pop()?.pop()?).filter(|v| !v.is_empty()),
    }
}

/// The keys in a key, each with some of its values. Numbers come as text, and "" stands for what is not there. Keys without the first
/// value are left out before the others are read: most programs do not say where they are, and there can be hundreds.
fn entries(root: HKEY, key: &str, values: &[&str]) -> Vec<Entry> { read_key(root, key, values, true) }
/// The values of one key, as the only item, or nothing when there is no such key.
fn entries_of(root: HKEY, key: &str, values: &[&str]) -> Vec<Vec<String>> { read_key(root, key, values, false).into_iter().map(|(_, v)| v).collect() }
fn read_key(root: HKEY, key: &str, values: &[&str], below: bool) -> Vec<Entry> {
    let open = |root: HKEY, path: &[u16]| { let mut key = HKEY::default(); unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, KEY_READ, &mut key) }.is_ok().then_some(key) };
    let names: Vec<Vec<u16>> = values.iter().map(|v| wide(v)).collect();
    let mut room = vec![0u16; 1024];
    let mut ask = |key: HKEY, names: &[Vec<u16>]| -> Vec<String> {
        names.iter().map(|name| loop {
            let (mut kind, mut size) = (REG_VALUE_TYPE::default(), room.len() as u32 * 2);
            let got = unsafe { RegGetValueW(key, PCWSTR::null(), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ | RRF_RT_REG_DWORD, Some(&mut kind), Some(room.as_mut_ptr() as *mut c_void), Some(&mut size)) };
            if got == ERROR_MORE_DATA && room.len() < 1 << 16 { let more = room.len() * 4; room.resize(more, 0); continue; }
            if got.is_err() { break String::new(); }
            if kind == REG_DWORD { break (room[0] as u32 | (room[1] as u32) << 16).to_string(); }
            break String::from_utf16_lossy(room[..size as usize / 2].split(|c| *c == 0).next().unwrap_or(&[]));
        }).collect()
    };
    let mut found = Vec::new();
    let Some(top) = open(root, &wide(key)) else { return found };
    if !below { found.push((String::new(), ask(top, &names))); }
    for i in 0.. {
        let (mut name, mut size) = ([0u16; 256], 256u32);
        if !below || unsafe { RegEnumKeyExW(top, i, Some(PWSTR(name.as_mut_ptr())), &mut size, None, None, None, None) }.is_err() { break; }
        let Some(one) = open(top, &name[..(size as usize + 1).min(256)]) else { continue };
        let mut says = ask(one, &names[..names.len().min(1)]);
        if says.iter().all(|v| !v.is_empty()) {
            if names.len() > 1 { says.extend(ask(one, &names[1..])); }
            found.push((String::from_utf16_lossy(&name[..size as usize]), says));
        }
        let _ = unsafe { RegCloseKey(one) };
    }
    let _ = unsafe { RegCloseKey(top) };
    found
}

/// A record as text. None when it is not there or far larger than any record of a shop.
fn text_of(file: &Path) -> Option<String> {
    let data = bytes_of(file)?;
    Some(match data.as_slice() {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>()),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        all => String::from_utf8_lossy(all).into_owned(),
    })
}
fn bytes_of(file: &Path) -> Option<Vec<u8>> {
    if std::fs::metadata(file).ok().filter(|m| m.is_file())?.len() > 32 << 20 { return None; }
    std::fs::read(file).ok()
}
fn json_of(file: &Path) -> Value { text_of(file).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default() }
fn children(folder: &Path) -> Vec<PathBuf> { std::fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path()).collect() }
/// The folders in a folder, also those that only lead to one elsewhere.
fn folders(folder: &Path) -> Vec<PathBuf> { std::fs::read_dir(folder).into_iter().flatten().flatten().filter(|f| f.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink() && f.path().is_dir())).map(|f| f.path()).collect() }
fn last(folder: &Path) -> String { folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }
fn low(folder: &Path) -> String { folder.to_string_lossy().to_lowercase() }
fn has(text: &str, part: &str) -> bool { text.to_lowercase().contains(part) }

/// A folder from a record, as Windows writes it. None for what can not be the folder of one game: no full path on a drive, a path
/// with "..", a whole drive, one of Windows' folders with many programs or files in it, and all that Steam looks after.
fn proper(text: &str) -> Option<PathBuf> {
    let text = text.trim().trim_matches('"').replace('/', "\\");
    let mut parts = text.strip_prefix("\\\\?\\").unwrap_or(&text).split('\\').filter(|p| !p.is_empty());
    let drive = parts.next().filter(|d| d.len() == 2 && d.as_bytes()[0].is_ascii_alphabetic() && d.ends_with(':'))?;
    let parts: Vec<&str> = parts.collect();
    if parts.is_empty() || text.len() > 1000 || parts.iter().any(|p| p.trim_end_matches([' ', '.']).is_empty() || p.contains([':', '*', '?', '"', '<', '>', '|']) || p.contains(char::is_control)) { return None; }
    let small: Vec<String> = parts.iter().map(|p| p.to_lowercase()).collect();
    let broad = match small.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["windows", ..] | ["$recycle.bin", ..] | ["users"] | ["users", _] | ["program files" | "program files (x86)" | "programdata"] => true,
        ["users", _, "desktop" | "documents" | "downloads" | "appdata"] | ["users", _, "appdata", "local" | "locallow" | "roaming"] => true,
        ["users", _, "appdata", "local", "programs"] | ["program files", "windowsapps"] | ["program files" | "program files (x86)", "common files"] => true,
        _ => small.iter().any(|p| p == "steamapps"),
    };
    (!broad).then(|| format!("{}\\{}", drive.to_uppercase(), parts.join("\\")).into())
}

/// Where a folder really lies. A record can name one that only leads there, after a game was moved to another drive, or by a short
/// name from the days of DOS.
fn real(folder: &Path) -> PathBuf { std::fs::canonicalize(folder).ok().and_then(|f| proper(&f.to_string_lossy())).unwrap_or_else(|| folder.into()) }

/// Whether anything of a game is in a folder. Epic leaves its own notes behind when a game is removed.
fn is_there(folder: &Path) -> bool {
    match std::fs::read_dir(folder) {
        Ok(files) => files.flatten().any(|f| f.file_name() != ".egstore"),
        Err(e) => e.kind() == std::io::ErrorKind::PermissionDenied, // some games may not be looked into
    }
}

/// A name as a person knows it: without the marks of its owner, and without a version at its end.
fn plain(name: &str) -> String {
    let name: String = name.chars().filter(|c| !matches!(c, '®' | '™' | '©' | '℠' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{feff}')).map(|c| if c.is_control() { ' ' } else { c }).take(200).collect();
    let version = |w: &str| {
        let number = w.strip_prefix(['v', 'V']).unwrap_or(w);
        let dots = number.matches('.').count();
        number.starts_with(|c: char| c.is_ascii_digit()) && number.chars().all(|c| c.is_ascii_digit() || c == '.') && dots >= if number.len() < w.len() { 1 } else { 2 }
    };
    let mut words: Vec<&str> = name.split_whitespace().collect();
    while words.len() > 1 && version(words[words.len() - 1]) { words.pop(); }
    words.join(" ")
}
/// The first name that says something, else that of the folder.
fn name_of(names: &[&str], folder: &Path) -> String { names.iter().map(|n| plain(n)).find(|n| !n.is_empty()).unwrap_or_else(|| last(folder)) }

/// An id as shops make them. Nothing else may be put into an address that Windows opens.
fn id(text: &str) -> Option<&str> { ((1..=100).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))).then_some(text) }
fn number(text: &str) -> Option<&str> { id(text).filter(|t| t.bytes().all(|b| b.is_ascii_digit())) }
fn key_of(shop: &str, own: &str, folder: &Path) -> String { format!("{shop}-{}", id(own).map_or_else(|| last(folder).to_lowercase(), str::to_string)) }

/// What lies among the games of a shop, or is sold by it, and is no game. In lower case.
const NO_GAMES: [&str; 23] = ["launcher", "downloads", "epic games launcher", "epic online services", "directxredist", "riot client", "gamesave", "minecraft launcher", "itchio", "itch", "itch.io", "!downloads", "social club",
    "rockstar games launcher", "battle.net", "blizzard battle.net", "ubisoft connect", "gog galaxy", "ea app", "ea desktop", "origin", "epicgameslauncher", "unreal engine"];
fn no_game(name: &str) -> bool { let name = name.to_lowercase(); NO_GAMES.contains(&name.as_str()) || (name.starts_with("ue_") && name[3..].starts_with(|c: char| c.is_ascii_digit())) }

// Epic, GOG and Xbox come before the makers of games, as a game that was bought from them is also in the records of its maker.
const SHOPS: [fn(&Pc, &mut Found); 11] = [epic, gog, xbox, amazon, humble, itch, riot, battle_net, rockstar, ubisoft, ea];

fn look(pc: &Pc) -> Found {
    let mut all = Found::default();
    // A record in a form that nobody has seen yet may hide its own shop, never the others.
    for shop in SHOPS {
        let own = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { let mut own = Found::default(); shop(pc, &mut own); own })).unwrap_or_default();
        all.games.extend(own.games);
        all.others.extend(own.others);
        all.places.extend(own.places);
    }
    let (mut seen, mut keys) = (HashSet::new(), HashSet::new());
    let mut games: Vec<ShopGame> = Vec::new();
    for mut game in std::mem::take(&mut all.games) {
        if !is_there(&game.folder) { continue; }
        let real = real(&game.folder);
        if low(&real) != low(&game.folder) { all.others.push(std::mem::replace(&mut game.folder, real)); }
        if no_game(&game.name) || no_game(&last(&game.folder)) || seen.contains(&low(&game.folder)) || !keys.insert(game.key.to_lowercase()) { all.others.push(game.folder); continue; }
        seen.insert(low(&game.folder));
        games.push(game);
    }
    Found { games, ..all }
}

// ---- The shops ----

/// Epic's two launchers. The older one writes a file for each game and one list of all. The newer one keeps a list of its own for
/// each person, in which the last line about a game counts, and it writes each game into Windows' list of programs.
fn epic(pc: &Pc, found: &mut Found) {
    let listed = |app: &str| pc.programs.iter().find(|p| p.key.strip_prefix("EpicGames-").is_some_and(|k| k.eq_ignore_ascii_case(app)));
    let mut add = |names: &[&str], ids: [&str; 3], folder: &str, size: u64, game: bool| {
        let Some(folder) = proper(folder) else { return };
        let [space, item, app] = ids;
        if !game || space == "ue" || app.starts_with("UE_") { found.others.push(folder); return; }
        let own = listed(app);
        let name = name_of(&[names, &[own.map_or("", |p| p.name.as_str())]].concat(), &folder);
        let remove = ids.iter().all(|i| id(i).is_some()).then(|| format!("com.epicgames.launcher://apps/{space}:{item}:{app}?action=uninstall"));
        found.games.push(ShopGame { shop: "Epic Games", key: key_of("epic", app, &folder), name, folder, size: if size > 0 { size } else { own.map_or(0, |p| p.size) }, remove });
    };
    let text = |v: &Value, key: &str| v[key].as_str().unwrap_or("").to_string();
    let launcher = pc.data.join("Epic");
    let mut items: Vec<Value> = children(&launcher.join("EpicGamesLauncher\\Data\\Manifests")).iter().filter(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("item"))).map(|f| json_of(f)).collect();
    items.sort_by_key(|i| text(i, "AppName"));
    for i in &items {
        let kinds: Vec<&str> = i["AppCategories"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let (app, main) = (text(i, "AppName"), text(i, "MainGameAppName"));
        let added = !main.is_empty() && !main.eq_ignore_ascii_case(&app) || kinds.iter().any(|k| k.starts_with("addons")) && !kinds.contains(&"addons/launchable");
        let tool = kinds.iter().any(|k| k.starts_with("plugins") || k.starts_with("engines")) || kinds.contains(&"software") && !kinds.contains(&"games");
        add(&[&text(i, "DisplayName")], [&text(i, "CatalogNamespace"), &text(i, "CatalogItemId"), &app], &text(i, "InstallLocation"), i["InstallSize"].as_u64().unwrap_or(0), !added && !tool && i["bIsIncompleteInstall"] != true);
    }
    let known: HashSet<String> = items.iter().map(|i| text(i, "AppName")).collect(); // the list says less than a game's own file
    for i in json_of(&launcher.join("UnrealEngineLauncher\\LauncherInstalled.dat"))["InstallationList"].as_array().into_iter().flatten() {
        let app = text(i, "AppName");
        if !known.contains(&app) { add(&[], [&text(i, "NamespaceId"), &text(i, "ItemId"), &app], &text(i, "InstallLocation"), 0, true); }
    }
    let own = pc.epic.clone().unwrap_or_else(|| pc.local.join("com.epicgames.eglv2")).join("installations.jsonl");
    for i in last_lines(&text_of(&own).unwrap_or_default()) {
        let app = text(&i, "artifactId");
        // Not complete is also what an installed game is while it gets an update.
        let whole = i["complete"] != false || i["earlier"] == true || !text(&i, "pendingVersion").is_empty() || listed(&app).is_some();
        add(&[], [&text(&i, "namespace"), &text(&i, "itemId"), &app], &text(&i, "dir"), 0, whole);
    }
    for p in &pc.programs {
        let Some(app) = p.key.strip_prefix("EpicGames-") else { continue };
        let ids: Vec<&str> = p.epic.split(':').collect();
        add(&[&p.name], if let [a, b, c] = ids[..] { [a, b, c] } else { ["", "", app] }, &p.folder, p.size, true);
    }
}
/// The last line about each installed thing, with "earlier" when a line before it said it was complete.
fn last_lines(text: &str) -> Vec<Value> {
    let mut all: Vec<Value> = Vec::new();
    for mut line in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|l| l["dir"].is_string() || l["installationId"].is_string()) {
        let same = |a: &Value| ["installationId", "artifactId"].iter().all(|k| a[*k] == line[*k]);
        if let Some(at) = all.iter().position(same) {
            let before = all.remove(at);
            if before["complete"] == true || before["earlier"] == true { line["earlier"] = true.into(); }
        }
        all.push(line);
    }
    all
}

/// GOG writes each game into the registry, whether it came through Galaxy or as a file, and add-ons with the game they belong to.
fn gog(pc: &Pc, found: &mut Found) {
    for (number_, v) in &pc.gog {
        let (Some(own), Some(folder)) = (number(number_), proper(&v[0])) else { continue };
        if !v[2].is_empty() { found.others.push(folder); continue; }
        let listed = pc.programs.iter().find(|p| p.key.strip_suffix("_is1") == Some(own));
        found.games.push(ShopGame { shop: "GOG", key: format!("gog-{own}"), name: name_of(&[&v[1], listed.map_or("", |p| &p.name)], &folder), folder, size: listed.map_or(0, |p| p.size), remove: None });
    }
    for p in &pc.programs {
        let Some(own) = p.key.strip_suffix("_is1").and_then(number).filter(|_| p.maker.eq_ignore_ascii_case("GOG.com")) else { continue };
        let Some(folder) = proper(&p.folder) else { continue };
        // An add-on has no list of things to start, or names the game it belongs to.
        let info = json_of(&folder.join(format!("goggame-{own}.info")));
        if info["rootGameId"].as_str().is_some_and(|r| r != own) || pc.gog.iter().any(|(n, _)| n == own) { found.others.push(folder); continue; }
        found.games.push(ShopGame { shop: "GOG", key: format!("gog-{own}"), name: name_of(&[&p.name], &folder), folder, size: p.size, remove: None });
    }
    found.places.extend(json_of(&pc.data.join("GOG.com\\Galaxy\\config.json"))["libraryPath"].as_str().map(str::to_string));
}

/// Games of the Xbox app and the Microsoft Store. Each drive with such games has a small file that names their folder, and Windows'
/// Gaming Services keep a list of what is installed. It names a folder of Windows' own that only leads to the game. Without that list,
/// what lies in the folder for games is taken for installed.
fn xbox(pc: &Pc, found: &mut Found) {
    let shelves: Vec<PathBuf> = pc.drives.iter().flat_map(|d| bytes_of(&d.join(".GamingRoot")).map(|b| gaming_root(&b)).unwrap_or_default().into_iter().filter_map(|f| proper(&d.join(f).to_string_lossy()))).collect();
    let listed: Vec<(String, PathBuf)> = pc.xbox.iter().filter_map(|(_, v)| Some((v[1].split('_').next().unwrap_or("").to_string(), proper(&v[0])?))).collect();
    let loose = shelves.iter().filter(|_| listed.is_empty()).flat_map(|s| folders(s)).map(|f| (String::new(), f.join("Content")));
    for (package, named_there) in listed.iter().cloned().chain(loose) {
        let content = real(&named_there);
        found.others.push(named_there);
        let Some(config) = text_of(&content.join("MicrosoftGame.config")) else { found.others.push(content); continue };
        let folder = if last(&content).eq_ignore_ascii_case("Content") { content.parent().map_or(content.clone(), Path::to_path_buf) } else { content.clone() };
        if config.contains("<MainPackageDependency") { found.others.push(folder); continue; }
        let package = if package.is_empty() { attribute(&config, "Identity", "Name").unwrap_or_default() } else { package };
        let said = |n: Option<String>| n.filter(|n| !has(n, "ms-resource:")).unwrap_or_default(); // a name in the game's own files
        let shown = said(attribute(&config, "ShellVisuals", "DefaultDisplayName"));
        // Windows' own folder for apps is named after the package, all others after the game.
        let named = if folder == content { said(text_of(&content.join("AppxManifest.xml")).and_then(|t| between(&t, "<DisplayName>", "</DisplayName>"))) } else { last(&folder) };
        let name = name_of(&[&shown, &named, package.rsplit('.').next().unwrap_or("")], &folder);
        found.games.push(ShopGame { shop: "Xbox", key: key_of("xbox", &package, &folder), name, folder, size: 0, remove: None });
    }
    found.places.extend(shelves.iter().map(|s| s.to_string_lossy().into_owned()));
}
/// The folders in a drive's .GamingRoot: four letters, how many there are, then their names in UTF-16 with a zero after each.
fn gaming_root(data: &[u8]) -> Vec<String> {
    let Some((b"RGBX", rest)) = data.split_at_checked(4) else { return Vec::new() };
    let Some((count, names)) = rest.split_at_checked(4) else { return Vec::new() };
    let count = u32::from_le_bytes([count[0], count[1], count[2], count[3]]).min(16) as usize;
    let words: Vec<u16> = names.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    words.split(|w| *w == 0).take(count).map(String::from_utf16_lossy).filter(|n| !n.is_empty()).collect()
}

/// Amazon Games keeps a small database of its games for each person.
fn amazon(pc: &Pc, found: &mut Found) {
    let file = pc.local.join("Amazon Games\\Data\\Games\\Sql\\GameInstallInfo.sqlite");
    for row in rows(&file, "SELECT Id, ProductTitle, InstallDirectory, Installed FROM DbSet") {
        let Some(folder) = proper(&row[2]) else { continue };
        if row[3] != "1" { found.others.push(folder); continue; }
        found.games.push(ShopGame { shop: "Amazon Games", key: key_of("amazon", &row[0], &folder), name: name_of(&[&row[1]], &folder), folder, size: 0, remove: None });
    }
    for p in pc.programs.iter().filter(|p| has(&p.command, "amazon game remover.exe")) {
        let Some(folder) = proper(&p.folder) else { continue };
        found.games.push(ShopGame { shop: "Amazon Games", key: key_of("amazon", "", &folder), name: name_of(&[&p.name], &folder), folder, size: p.size, remove: None });
    }
}

/// The Humble App keeps its games in its settings.
fn humble(pc: &Pc, found: &mut Found) {
    let all = json_of(&pc.roaming.join("Humble App\\config.json"));
    for g in all["game-collection-4"].as_array().into_iter().flatten() {
        let text = |key: &str| g[key].as_str().unwrap_or("");
        let place = if text("filePath").is_empty() { format!("{}\\{}", text("downloadFilePath"), text("machineName")) } else { text("filePath").into() };
        let Some(folder) = proper(&place) else { continue };
        if !["installed", "downloaded"].contains(&text("status")) { found.others.push(folder); continue; }
        found.games.push(ShopGame { shop: "Humble", key: key_of("humble", text("machineName"), &folder), name: name_of(&[text("gameName")], &folder), folder, size: 0,
            remove: id(text("machineName")).map(|i| format!("humble://uninstall/{i}")) });
    }
    found.places.extend(all["settings"]["downloadLocation"].as_str().map(str::to_string));
}

/// The itch app keeps a small database for each person. It also installs tools, books and music.
fn itch(pc: &Pc, found: &mut Found) {
    let file = pc.roaming.join("itch\\db\\butler.db");
    let place = |custom: &str, path: &str, name: &str| proper(&if custom.is_empty() { if path.is_empty() || name.is_empty() { return None } else { format!("{path}\\{name}") } } else { custom.to_string() });
    for row in rows(&file, "SELECT c.game_id, g.title, g.classification, c.installed_size, c.custom_install_folder, l.path, c.install_folder_name FROM caves c LEFT JOIN games g ON g.id = c.game_id LEFT JOIN install_locations l ON l.id = c.install_location_id") {
        let Some(folder) = place(&row[4], &row[5], &row[6]) else { continue };
        if !["game", ""].contains(&row[2].as_str()) { found.others.push(folder); continue; }
        found.games.push(ShopGame { shop: "itch", key: key_of("itch", &row[0], &folder), name: name_of(&[&row[1]], &folder), folder, size: row[3].parse().unwrap_or(0), remove: None });
    }
    found.others.extend(rows(&file, "SELECT install_folder FROM downloads WHERE finished_at IS NULL").iter().filter_map(|r| proper(&r[0])));
    found.places.extend(rows(&file, "SELECT path FROM install_locations").into_iter().map(|mut r| r.remove(0)));
}

/// Riot writes each game into Windows' list of programs, and its client keeps a file for each. Those files stay when a game is removed.
fn riot(pc: &Pc, found: &mut Found) {
    let listed = pc.programs.iter().filter_map(|p| Some((p.key.strip_prefix("Riot Game ")?.to_string(), p.folder.clone(), String::new())));
    let kept = folders(&pc.data.join("Riot Games\\Metadata")).into_iter().filter_map(|f| {
        let own = last(&f);
        let text = text_of(&f.join(format!("{own}.product_settings.yaml")))?;
        Some((own, yaml(&text, "product_install_full_path")?, yaml(&text, "product_install_root").unwrap_or_default()))
    });
    let mut all: Vec<_> = listed.chain(kept).collect();
    all.sort_by_key(|(own, ..)| own.len()); // "live" and its test version share a folder, and the first gives the name
    for (own, full, root) in all {
        let Some(mut folder) = proper(&full) else { continue };
        if has(&own, "riot_client") || has(&own, "riot client") { found.others.push(folder); continue; }
        // A game with several versions has a folder of its own with one folder for each.
        let version = own.rsplit('.').next().unwrap_or("");
        let above = folder.parent().filter(|p| last(&folder).eq_ignore_ascii_case(version) && proper(&p.to_string_lossy()).is_some() && proper(&root).is_none_or(|r| low(&r) != low(p)) && !last(p).eq_ignore_ascii_case("Riot Games")).map(Path::to_path_buf);
        if !is_there(&folder) { continue; }
        if let Some(above) = above { folder = above; }
        let own_line = pc.programs.iter().find(|p| p.key.strip_prefix("Riot Game ") == Some(&own));
        found.games.push(ShopGame { shop: "Riot Games", key: key_of("riot", &own, &folder), name: name_of(&[own_line.map_or("", |p| &p.name)], &folder), folder, size: own_line.map_or(0, |p| p.size), remove: None });
        found.places.push(root);
    }
}

/// Battle.net's helper keeps one list of all it has installed, and each game is in Windows' list of programs.
fn battle_net(pc: &Pc, found: &mut Found) {
    let agent = pc.data.join("Battle.net\\Agent");
    let names = json_of(&agent.join("aggregate.json"));
    let named = |code: &str| names["installed"].as_array().into_iter().flatten().find(|n| n["product_id"].as_str().is_some_and(|p| p.eq_ignore_ascii_case(code))).and_then(|n| n["name"].as_str()).unwrap_or("");
    let listed: Vec<(String, &Program)> = pc.programs.iter().filter(|p| has(&p.command, "blizzard uninstaller.exe")).map(|p| (p.command.split("--uid=").nth(1).unwrap_or("").split([' ', '"']).next().unwrap_or("").to_string(), p)).collect();
    let mut all: Vec<(String, String, String, bool)> = products(&bytes_of(&agent.join("product.db")).unwrap_or_default());
    all.extend(listed.iter().filter(|(uid, _)| !all.iter().any(|a| a.0 == *uid)).map(|(uid, p)| (uid.clone(), String::new(), p.folder.clone(), true)).collect::<Vec<_>>());
    all.sort_by_key(|(uid, ..)| uid.len()); // several versions of a game can share a folder, and the first gives the name
    for (uid, code, folder, ready) in all {
        let Some(folder) = proper(&folder) else { continue };
        if ["agent", "bna", "battle.net", "battle_net"].iter().any(|n| uid.eq_ignore_ascii_case(n) || code.eq_ignore_ascii_case(n)) || uid.starts_with("agent_") { found.others.push(folder); continue; }
        let own = listed.iter().find(|(u, _)| *u == uid).map(|(_, p)| *p);
        if !ready && own.is_none() { found.others.push(folder); continue; } // still being downloaded for the first time
        let name = name_of(&[own.map_or("", |p| &p.name), named(&code), named(&uid)], &folder);
        found.games.push(ShopGame { shop: "Battle.net", key: key_of("battlenet", &uid, &folder), name, folder, size: own.map_or(0, |p| p.size), remove: None });
    }
    found.places.extend(json_of(&pc.roaming.join("Battle.net\\Battle.net.config"))["Client"]["Install"]["DefaultInstallPath"].as_str().map(str::to_string));
}
/// The products in product.db as (id, code, folder, whether it can be played).
fn products(data: &[u8]) -> Vec<(String, String, String, bool)> {
    let text = |data: &[u8], n: u64| fields(data).into_iter().find(|f| f.0 == n).map(|f| String::from_utf8_lossy(f.2).into_owned()).unwrap_or_default();
    let part = |data: &[u8], n: u64| fields(data).into_iter().find(|f| f.0 == n).map(|f| f.2.to_vec()).unwrap_or_default();
    fields(data).into_iter().filter(|f| f.0 == 1).map(|(_, _, one)| {
        let state = part(&part(one, 4), 1);
        let yes = |n: u64| fields(&state).iter().any(|f| f.0 == n && f.1 == 1);
        (text(one, 1), text(one, 2), text(&part(one, 3), 1), yes(1) && yes(2))
    }).filter(|p| !p.0.is_empty()).collect()
}
/// The fields of a message in Google's protocol buffers as (which, number, bytes). Ends at the first that makes no sense.
fn fields(data: &[u8]) -> Vec<(u64, u64, &[u8])> {
    fn varint(data: &mut &[u8]) -> Option<u64> {
        let mut all = 0u64;
        for i in 0..10 {
            let (b, rest) = data.split_first()?;
            *data = rest;
            all |= ((b & 0x7F) as u64).checked_shl(i * 7)?;
            if b & 0x80 == 0 { return Some(all); }
        }
        None
    }
    let (mut left, mut found) = (data, Vec::new());
    while !left.is_empty() {
        let Some(tag) = varint(&mut left) else { break };
        let size = match tag & 7 { 0 => { let Some(n) = varint(&mut left) else { break }; found.push((tag >> 3, n, &[][..])); continue } 1 => 8, 5 => 4, 2 => { let Some(n) = varint(&mut left) else { break }; n } _ => break };
        let Some((own, rest)) = usize::try_from(size).ok().and_then(|n| left.split_at_checked(n)) else { break };
        found.push((tag >> 3, 0, own));
        left = rest;
    }
    found
}

/// Rockstar's launcher writes its games into Windows' list of programs and into the registry. There, games that came from Steam or
/// Epic have a value of another name.
fn rockstar(pc: &Pc, found: &mut Found) {
    for p in pc.programs.iter().filter(|p| has(&p.command, "\\rockstar games\\launcher\\")) {
        let (Some(folder), Some(title)) = (proper(&p.folder), p.command.split("-uninstall=").nth(1).and_then(|t| t.split([' ', '"']).next())) else { continue };
        if title == "launcher" { found.others.push(folder); continue; }
        found.games.push(ShopGame { shop: "Rockstar Games", key: key_of("rockstar", title, &folder), name: name_of(&[&p.name], &folder), folder, size: p.size, remove: None });
    }
    for (name, v) in &pc.rockstar {
        let Some(folder) = proper(&v[0]) else { continue };
        if no_game(name) || name == "Steam" { found.others.push(folder); continue; }
        found.games.push(ShopGame { shop: "Rockstar Games", key: key_of("rockstar", &name.to_lowercase().replace(' ', "-"), &folder), name: plain(name), folder, size: 0, remove: None });
    }
}

/// Ubisoft Connect writes each game with its number into the registry, and the name into Windows' list of programs.
fn ubisoft(pc: &Pc, found: &mut Found) {
    let listed = |own: &str| pc.programs.iter().find(|p| p.key.strip_prefix("Uplay Install ") == Some(own));
    let all = pc.ubisoft.iter().map(|(own, v)| (own.as_str(), v[0].as_str())).chain(pc.programs.iter().filter_map(|p| Some((p.key.strip_prefix("Uplay Install ")?, p.folder.as_str()))));
    let mut seen = HashSet::new();
    for (own, folder) in all {
        let (Some(own), Some(folder)) = (number(own), proper(folder)) else { continue };
        if !seen.insert((own, folder.clone())) { continue; }
        // Its own note on how far it is starts with this byte when all is there.
        if bytes_of(&folder.join("uplay_install.state")).is_some_and(|b| b.first() != Some(&0x0A)) { found.others.push(folder); continue; }
        let line = listed(own);
        found.games.push(ShopGame { shop: "Ubisoft", key: format!("ubisoft-{own}"), name: name_of(&[line.map_or("", |p| &p.name)], &folder), folder, size: line.map_or(0, |p| p.size), remove: Some(format!("uplay://uninstall/{own}")) });
    }
    found.places.extend(text_of(&pc.local.join("Ubisoft Game Launcher\\settings.yaml")).and_then(|t| yaml(&t, "game_installation_path")));
}

/// The EA app's own list can not be read. Each game has a file about itself in its folder, which names the place in the registry
/// where its folder is written when it is installed, and most are in Windows' list of programs. Older ones have only one of the two.
fn ea(pc: &Pc, found: &mut Found) {
    let ini = children(&pc.local.join("Electronic Arts\\EA Desktop")).into_iter().filter(|f| has(&last(f), "user_") && has(&last(f), ".ini")).filter_map(|f| text_of(&f));
    let told: Vec<String> = ini.filter_map(|t| t.lines().find_map(|l| Some(l.trim().strip_prefix("user.downloadinplacedir")?.trim_start().strip_prefix('=')?.trim().to_string()))).filter(|p| !p.is_empty()).collect();
    let is_ea = |p: &&Program| has(&p.command, "\\eainstaller\\") || p.maker.to_lowercase().starts_with("electronic arts");
    let mut all: Vec<(PathBuf, String, u64)> = pc.programs.iter().filter(is_ea).filter_map(|p| Some((proper(&p.folder)?, p.name.clone(), p.size))).collect();
    all.extend(pc.ea.iter().filter_map(|(_, v)| Some((proper(&v[0])?, v[1].clone(), 0))));
    let shelves = usual(pc).into_iter().filter(|s| ["ea games", "origin games"].contains(&last(s).to_lowercase().as_str())).chain(told.iter().filter_map(|t| proper(t)));
    for folder in shelves.flat_map(|s| folders(&s)) {
        if all.iter().any(|a| low(&a.0) == low(&folder)) { continue; }
        let about = text_of(&folder.join("__Installer\\installerdata.xml")).unwrap_or_default();
        let own = registry_places(&about).iter().any(|(key, value)| (pc.ask)(key, value).or_else(|| (pc.ask)(&key.replacen("SOFTWARE\\", "SOFTWARE\\WOW6432Node\\", 1), value)).and_then(|f| proper(&f)).is_some_and(|f| low(&f) == low(&folder)));
        if own { all.push((folder, String::new(), 0)); }
    }
    for (folder, name, size) in all {
        if no_game(&last(&folder)) || has(&low(&folder), "\\ea desktop") { found.others.push(folder); continue; }
        let about = text_of(&folder.join("__Installer\\installerdata.xml")).unwrap_or_default();
        let title = after(&about, "<gameTitle locale=\"en_US\">").or_else(|| after(&about, "<gameTitle")?.split_once('>').map(|t| t.1)).and_then(|t| t.split_once('<')).map(|t| unescape(t.0)).unwrap_or_default();
        let own = between(&about, "<contentID>", "</contentID>").unwrap_or_default();
        found.games.push(ShopGame { shop: "EA", key: key_of("ea", &own, &folder), name: name_of(&[&name, &title], &folder), folder, size, remove: None });
    }
    found.places.extend(told);
}
/// Where installerdata.xml says a game's folder is written, as (key, value): "[HKEY_LOCAL_MACHINE\SOFTWARE\Maker\Game\Install Dir]game.exe".
fn registry_places(about: &str) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = about.split("[HKEY_LOCAL_MACHINE\\").skip(1).take(50).filter_map(|t| {
        let (key, value) = unescape(t.split_once(']')?.0).rsplit_once('\\').map(|(k, v)| (k.to_string(), v.to_string()))?;
        (key.to_uppercase().starts_with("SOFTWARE\\") && key.len() < 300 && value.to_lowercase().contains("dir")).then(|| (format!("SOFTWARE\\{}", &key[9..]), value))
    }).collect();
    all.dedup();
    all
}

// ---- Pieces of text ----

fn after<'a>(text: &'a str, mark: &str) -> Option<&'a str> { text.split_once(mark).map(|t| t.1) }
fn between(text: &str, from: &str, to: &str) -> Option<String> { after(text, from)?.split_once(to).map(|t| unescape(t.0.trim())) }
/// An attribute of the first element with this name in a piece of XML.
fn attribute(xml: &str, element: &str, name: &str) -> Option<String> {
    let inside = xml.split('<').find_map(|t| t.strip_prefix(element).filter(|r| r.starts_with(char::is_whitespace)))?.split('>').next()?;
    let value = inside.match_indices(name).find_map(|(at, _)| {
        let value = inside[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
        inside[..at].ends_with(char::is_whitespace).then_some(value)
    })?;
    let quote = value.chars().next().filter(|c| ['"', '\''].contains(c))?;
    value[1..].split_once(quote).map(|t| unescape(t.0))
}
fn unescape(text: &str) -> String { text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#x2122;", "™").replace("&#174;", "®").replace("&amp;", "&") }
/// A simple value from a file in YAML: name: "value".
fn yaml(text: &str, name: &str) -> Option<String> {
    let value = text.lines().find_map(|l| l.trim().strip_prefix(name)?.strip_prefix(':'))?.trim();
    Some(match value.strip_prefix('"') { Some(v) => v.trim_end_matches('"').replace("\\\\", "\\"), None => value.trim_matches('\'').to_string() }).filter(|v| !v.is_empty())
}

/// Rows from a small database of a shop, as text. Windows brings its own SQLite along, winsqlite3.dll. Only ever opened for reading.
fn rows(file: &Path, question: &str) -> Vec<Vec<String>> {
    if !std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.len() < 1 << 30) { return Vec::new(); }
    // While its shop is open, the newest changes can be in a second file, and SQLite has to be told when there is none: otherwise it makes one.
    let fresh = std::fs::metadata(PathBuf::from(format!("{}-wal", file.display()))).is_ok_and(|m| m.len() > 0);
    let path: String = file.to_string_lossy().replace('\\', "/").bytes().map(|b| if b.is_ascii_alphanumeric() || b"/:._-".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    const READ_ONLY_ADDRESS: i32 = 0x41;
    ask_sqlite(&format!("file:///{path}{}", if fresh { "" } else { "?immutable=1" }), READ_ONLY_ADDRESS, question).unwrap_or_default()
}
fn ask_sqlite(name: &str, how: i32, question: &str) -> Option<Vec<Vec<String>>> {
    type P = *mut c_void;
    struct Sqlite { open: unsafe extern "system" fn(*const u8, *mut P, i32, *const u8) -> i32, close: unsafe extern "system" fn(P) -> i32, wait: unsafe extern "system" fn(P, i32) -> i32,
        prepare: unsafe extern "system" fn(P, *const u8, i32, *mut P, *mut *const u8) -> i32, step: unsafe extern "system" fn(P) -> i32, finish: unsafe extern "system" fn(P) -> i32,
        columns: unsafe extern "system" fn(P) -> i32, text: unsafe extern "system" fn(P, i32) -> *const u8, bytes: unsafe extern "system" fn(P, i32) -> i32 }
    static SQLITE: LazyLock<Option<Sqlite>> = LazyLock::new(|| unsafe {
        let library = LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        macro_rules! find { ($name:expr) => { std::mem::transmute_copy(&{ let found: unsafe extern "system" fn() -> isize = GetProcAddress(library, $name as PCSTR)?; found }) }; }
        Some(Sqlite { open: find!(s!("sqlite3_open_v2")), close: find!(s!("sqlite3_close")), wait: find!(s!("sqlite3_busy_timeout")), prepare: find!(s!("sqlite3_prepare_v2")), step: find!(s!("sqlite3_step")),
            finish: find!(s!("sqlite3_finalize")), columns: find!(s!("sqlite3_column_count")), text: find!(s!("sqlite3_column_text")), bytes: find!(s!("sqlite3_column_bytes")) })
    });
    const ROW: i32 = 100;
    const DONE: i32 = 101;
    let sql = SQLITE.as_ref()?;
    let (name, question) = (format!("{name}\0"), format!("{question}\0"));
    unsafe {
        let (mut base, mut query) = (std::ptr::null_mut(), std::ptr::null_mut());
        let mut found = Vec::new();
        let mut state = (sql.open)(name.as_ptr(), &mut base, how, std::ptr::null());
        if state == 0 { (sql.wait)(base, 200); state = (sql.prepare)(base, question.as_ptr(), -1, &mut query, std::ptr::null_mut()); }
        if state == 0 {
            state = (sql.step)(query);
            while state == ROW && found.len() < 10_000 {
                found.push((0..(sql.columns)(query)).map(|i| {
                    let text = (sql.text)(query, i); // asked before its length, as SQLite wants it
                    let size = (sql.bytes)(query, i);
                    if text.is_null() || size <= 0 { String::new() } else { String::from_utf8_lossy(std::slice::from_raw_parts(text, size as usize)).into_owned() }
                }).collect());
                state = (sql.step)(query);
            }
        }
        (sql.finish)(query);
        (sql.close)(base); // also when it could not be opened
        (state == DONE || state == ROW).then_some(found)
    }
}

// ---- Where games are kept ----

/// The folders the shops make for their games when they are left to it, on each drive.
fn usual(pc: &Pc) -> Vec<PathBuf> {
    const NAMES: [&str; 10] = ["Epic Games", "EA Games", "Origin Games", "Riot Games", "Rockstar Games", "GOG Games", "GOG Galaxy\\Games", "Ubisoft Game Launcher\\games", "Ubisoft\\Ubisoft Game Launcher\\games", "Amazon Games\\Library"];
    pc.drives.iter().flat_map(|d| ["", "Program Files", "Program Files (x86)", "Games"].map(|top| d.join(top))).filter(|t| t.is_dir()).flat_map(|t| NAMES.map(|n| t.join(n))).filter(|f| f.is_dir()).collect()
}
/// Whether a folder is for the games of one shop by its name alone. One that a person made for games of all kinds is not.
fn shop_name(folder: &Path) -> bool {
    let bare = |f: &Path| last(f).to_lowercase().replace([' ', '.', '-', '_'], "");
    let above = folder.parent().map(bare).unwrap_or_default();
    match bare(folder).as_str() {
        "epic" | "epicgames" | "ea" | "eagames" | "origin" | "origingames" | "riot" | "riotgames" | "rockstargames" | "gog" | "goggames" | "ubisoft" | "ubisoftgames" | "uplay" | "uplaygames" | "xbox" | "xboxgames" => true,
        "amazongames" | "humblegames" | "itch" | "itchgames" | "battlenetgames" | "blizzard" | "blizzardgames" => true,
        "games" => ["goggalaxy", "ubisoftgamelauncher", "ubisoftconnect"].contains(&above.as_str()),
        "library" => above == "amazongames",
        "apps" => above == "itch",
        _ => false,
    }
}
fn shelves_of(pc: &Pc, found: &Found) -> Vec<PathBuf> {
    let xbox = pc.drives.iter().flat_map(|d| bytes_of(&d.join(".GamingRoot")).map(|b| gaming_root(&b)).unwrap_or_default().into_iter().map(|f| d.join(f)));
    let told = found.places.iter().filter_map(|p| proper(p)).chain(found.games.iter().filter_map(|g| g.folder.parent().map(Path::to_path_buf))).filter(|f| shop_name(f));
    let mut seen = HashSet::new();
    let program = |f: &PathBuf| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    // A folder with programs of its own is a program and no shelf: Battle.net puts games into its own folder when it is told so.
    usual(pc).into_iter().chain(xbox).chain(told).filter_map(|f| proper(&f.to_string_lossy())).filter(|f| f.is_dir() && seen.insert(low(f)) && !children(f).iter().any(program)).collect()
}
/// Every folder that a shop still knows, finished game or not, and what always lies among the games without being one. What lies on
/// a shelf and is neither here, nor holds or lies in one of these, is in no record.
fn claimed_of(pc: &Pc, found: &Found) -> Vec<PathBuf> {
    let shelves = shelves_of(pc, found);
    let fixed = shelves.iter().flat_map(|s| folders(s)).filter(|f| no_game(&last(f)));
    let programs = pc.programs.iter().filter_map(|p| proper(&p.folder)).filter(|f| shelves.iter().any(|s| f.starts_with(s) && f != s));
    let mut seen = HashSet::new();
    found.games.iter().map(|g| g.folder.clone()).chain(found.others.iter().cloned()).chain(fixed).chain(programs).filter(|f| seen.insert(low(f))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Folder { let f = std::env::temp_dir().join(format!("kbsetup-shops-{name}-{}", std::process::id())); std::fs::create_dir_all(&f).unwrap(); Folder(real(&f)) }
        fn file(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        }
        /// A folder with a game in it, as records write it.
        fn game(&self, name: &str) -> String { self.file(&format!("{name}\\game.exe"), "x"); self.0.join(name).to_string_lossy().into_owned() }
        fn pc(&self) -> Pc {
            Pc { programs: vec![], ubisoft: vec![], gog: vec![], ea: vec![], rockstar: vec![], xbox: vec![], data: self.0.join("data"), roaming: self.0.join("roaming"), local: self.0.join("local"), epic: None, drives: vec![self.0.join("d")], ask: |_, _| None }
        }
    }
    impl Drop for Folder { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    fn program(key: &str, name: &str, folder: &str) -> Program { Program { key: key.into(), name: name.into(), folder: folder.into(), size: 2048, ..Program::default() } }
    fn entry(key: &str, values: &[&str]) -> Entry { (key.into(), values.iter().map(|v| v.to_string()).collect()) }
    fn keys(found: &Found) -> Vec<&str> { let mut k: Vec<_> = found.games.iter().map(|g| g.key.as_str()).collect(); k.sort(); k }
    fn game<'a>(found: &'a Found, key: &str) -> &'a ShopGame { found.games.iter().find(|g| g.key == key).unwrap_or_else(|| panic!("no {key} in {:?}", keys(found))) }
    fn is_claimed(pc: &Pc, folder: &str) -> bool { claimed_of(pc, &look(pc)).iter().any(|f| low(f) == folder.to_lowercase()) }

    #[test]
    fn a_folder_from_a_record_is_a_full_path_of_one_game() {
        let is = |text: &str, path: &str| assert_eq!(proper(text), Some(PathBuf::from(path)), "{text}");
        is("C:/Program Files (x86)/Castle/", "C:\\Program Files (x86)\\Castle");
        is(" \"e:\\Spill\\Ødegård 魔法\\\" ", "E:\\Spill\\Ødegård 魔法");
        is("\\\\?\\D:\\Games\\Castle\\", "D:\\Games\\Castle");
        is("C:\\Users\\a\\AppData\\Local\\Castle", "C:\\Users\\a\\AppData\\Local\\Castle");
        for text in ["", "\"\"", "C:", "C:\\", "Castle", "..\\Castle", "D:\\Games\\..\\Windows", "D:\\Games\\. .\\x", "\\\\server\\games\\Castle", "C:\\Windows", "c:/windows/system32", "C:\\Program Files", "C:\\Program Files (x86)\\",
            "C:\\ProgramData", "C:\\Users\\a", "C:\\Users\\a\\Desktop", "C:\\Users\\a\\AppData\\Local", "D:\\Steam\\steamapps\\common\\Castle", "D:\\a|b", "D:\\a\nb", "ZZ:\\Castle", "D:\\Castle:stream"] { assert_eq!(proper(text), None, "{text}"); }
        assert_eq!(proper(&format!("D:\\{}", "a\\".repeat(5000))), None);
    }

    #[test]
    fn names_and_ids() {
        for (said, name) in [("Rocket League®", "Rocket League"), ("  The  Castle™ 2 ", "The Castle 2"), ("Castle v1.2", "Castle"), ("Castle 1.2.3.4", "Castle"), ("Castle 2077", "Castle 2077"), ("Castle 2.0", "Castle 2.0"), ("1.2.3", "1.2.3"), ("\u{200e}Замок\t魔法", "Замок 魔法"), ("™", "")] { assert_eq!(plain(said), name); }
        assert_eq!(id("ab12_c-d.e"), Some("ab12_c-d.e"));
        for bad in ["", "a b", "a&b", "a/b", "a%20", "å", "a\"", "a?b", &"a".repeat(101)] { assert_eq!(id(bad), None, "{bad}"); }
        assert_eq!((number("0123"), number("12a")), (Some("0123"), None));
        assert!(no_game("UE_5.3") && no_game("itch.io") && !no_game("UE_Fighters") && !no_game("Epic Castle"));
    }

    #[test]
    fn epic_has_two_launchers() {
        let f = Folder::new("epic");
        let shelf = "d\\Program Files\\Epic Games";
        let place = |name: &str| f.game(&format!("{shelf}\\{name}"));
        let item = |app: &str, name: &str, folder: &str, more: &str| f.file(&format!("data\\Epic\\EpicGamesLauncher\\Data\\Manifests\\{app}.item"),
            serde_json::to_string(&serde_json::from_str::<Value>(&format!("{{\"AppName\":\"{app}\",\"DisplayName\":\"{name}\",\"InstallLocation\":{},\"InstallSize\":5000,\"CatalogNamespace\":\"ns{app}\",\"CatalogItemId\":\"item{app}\"{more}}}", Value::from(folder))).unwrap()).unwrap());
        item("Castle", "Castle® 2", &place("Castle").replace('\\', "/"), ",\"AppCategories\":[\"public\",\"games\",\"applications\"],\"MainGameAppName\":\"Castle\"");
        item("CastleMore", "Castle: More", &place("Castle"), ",\"AppCategories\":[\"addons\"],\"MainGameAppName\":\"Castle\"");
        item("Halfway", "Halfway", &place("Halfway"), ",\"bIsIncompleteInstall\":true");
        item("Pipes", "Pipes", &place("Pipes"), ",\"AppCategories\":[\"public\",\"software\"]");
        item("UE_5.3", "Unreal Engine", &place("UE_5.3"), "");
        item("Gone", "Gone", &f.0.join("nowhere").to_string_lossy(), "");
        item("Up", "Up", "D:\\Games\\..\\..\\Windows", "");
        item("Odd id&x", "Odd", &place("Odd"), "");
        f.file("data\\Epic\\EpicGamesLauncher\\Data\\Manifests\\broken.item", "{\"AppName\":\"Bro");
        f.file("data\\Epic\\EpicGamesLauncher\\Data\\Manifests\\empty.item", "");
        f.file("data\\Epic\\UnrealEngineLauncher\\LauncherInstalled.dat", serde_json::json!({ "InstallationList": [
            { "InstallLocation": place("Castle"), "NamespaceId": "nsCastle", "ItemId": "itemCastle", "AppName": "Castle" },
            { "InstallLocation": place("Halfway"), "NamespaceId": "n", "ItemId": "i", "AppName": "Halfway" },
            { "InstallLocation": place("OnlyListed"), "NamespaceId": "n2", "ItemId": "i2", "AppName": "app2" }, 7, null, { "AppName": 5 }] }).to_string());
        // The newer launcher: the last line about a game counts.
        let line = |id: &str, folder: &str, whole: bool, more: &str| format!("{{\"installationId\":\"{id}\",\"artifactId\":\"{id}\",\"namespace\":\"n\",\"itemId\":\"i\",\"dir\":{},\"complete\":{whole}{more}}}\n", Value::from(folder));
        f.file("local\\com.epicgames.eglv2\\installations.jsonl", ["{\"version\":1,\"entries\":4}\n".to_string(), line("newA", &place("NewA"), true, ""), line("newA", &place("NewA"), false, ""), line("newB", &place("NewB"), false, ""),
            line("newC", &place("NewC"), false, ",\"pendingVersion\":\"2\""), line("newD", &place("Before"), true, ""), line("newD", &place("After"), true, ""), "{\"installationId\":\"cut".into()].concat());
        // A game that has nothing but a line in Windows' list, one that nobody knows, and what Epic leaves behind.
        let windows = place("OnlyWindows");
        let lost = place("Lost");
        f.file(&format!("{shelf}\\Remains\\.egstore\\x.mancpn"), "{}");
        let mut pc = f.pc();
        pc.programs = vec![Program { epic: "ns1:item1:only".into(), ..program("EpicGames-only", "Only Windows™", &windows) }, program("EpicGames-Castle", "Castle", &place("Castle")), program("EpicGames-rem", "Remains", &f.0.join(shelf).join("Remains").to_string_lossy()), program("Other", "Other", "C:\\Other")];
        let found = look(&pc);
        assert_eq!(keys(&found), ["epic-Castle", "epic-app2", "epic-newA", "epic-newC", "epic-newD", "epic-odd", "epic-only"]);
        let castle = game(&found, "epic-Castle");
        assert_eq!((castle.shop, castle.name.as_str(), castle.size, castle.remove.as_deref()), ("Epic Games", "Castle 2", 5000, Some("com.epicgames.launcher://apps/nsCastle:itemCastle:Castle?action=uninstall")));
        assert_eq!(castle.folder, f.0.join(shelf).join("Castle"));
        assert_eq!((game(&found, "epic-only").name.as_str(), game(&found, "epic-only").size), ("Only Windows", 2048));
        assert_eq!(game(&found, "epic-app2").name, "OnlyListed");
        assert_eq!(game(&found, "epic-odd").remove, None, "an id with other characters never becomes an address");
        assert_eq!(last(&game(&found, "epic-newD").folder), "After");
        assert_eq!(shelves_of(&pc, &found), [f.0.join(shelf)]);
        for known in ["Castle", "Halfway", "Pipes", "UE_5.3", "NewA", "NewB", "OnlyWindows"] { assert!(is_claimed(&pc, &f.0.join(shelf).join(known).to_string_lossy()), "{known}"); }
        assert!(!is_claimed(&pc, &lost) && !is_claimed(&pc, &place("Before")));
        assert_eq!(made_by(&f.0.join(shelf).join("Remains")), Some("Epic Games"));
        assert_eq!(made_by(Path::new(&lost)), None);
    }

    #[test]
    fn games_in_the_registry_are_found_on_any_drive() {
        let f = Folder::new("registry");
        let mut pc = f.pc();
        let (gog, extra, watch, far, bully, valor, league, both) = (f.game("e\\Spill\\Witcher"), f.game("e\\Spill\\Extra"), f.game("d\\Ubisoft Game Launcher\\games\\Dogs"), f.game("d\\Ubisoft Game Launcher\\games\\Far"), f.game("d\\Rockstar Games\\Bully"),
            f.game("d\\Riot Games\\VALORANT\\live"), f.game("d\\Riot Games\\League of Legends"), f.game("d\\Epic Games\\Both"));
        f.file("d\\Ubisoft Game Launcher\\games\\Dogs\\uplay_install.state", [0x0A, 1, 2]);
        f.file("d\\Ubisoft Game Launcher\\games\\Far\\uplay_install.state", [0x08, 1, 2]);
        pc.gog = vec![entry("1207658924", &[&gog, "The Witcher™", ""]), entry("12", &[&extra, "More", "1207658924"]), entry("x", &[&extra, "No number", ""]), entry("13", &["", "", ""])];
        pc.ubisoft = vec![entry("541", &[&watch.replace('\\', "/")]), entry("542", &[&far]), entry("543", &[&both]), entry("5a", &[&far])];
        pc.rockstar = vec![entry("Launcher", &[&f.game("d\\Rockstar Games\\Launcher")]), entry("Bully", &[&bully]), entry("From elsewhere", &[""])];
        pc.programs = vec![
            program("1207658924_is1", "Witcher", &gog), program("Uplay Install 541", "WATCH_DOGS® 2", &watch), program("Uplay", "Ubisoft Connect", "C:\\Program Files (x86)\\Ubisoft\\Ubisoft Game Launcher"),
            Program { command: "\"C:\\Program Files\\Rockstar Games\\Launcher\\Launcher.exe\" -enableFullMode -uninstall=bully".into(), ..program("{A724605D}", "Bully: Scholarship Edition", &bully) },
            Program { command: "\"C:\\Program Files\\Rockstar Games\\Launcher\\uninstall.exe\" -enableFullMode -uninstall=launcher".into(), ..program("Rockstar Games Launcher", "Rockstar Games Launcher", &f.game("d\\Rockstar Games\\Launcher")) },
            program("Riot Game valorant.live", "VALORANT", &valor.replace('\\', "/")), program("Riot Game Riot_Client.", "Riot Client ", &f.game("d\\Riot Games\\Riot Client")),
            program("EpicGames-both", "Both", &both),
        ];
        let yaml = |full: &str| format!("dependencies:\n    DirectX:\n        hash: \"\"\nproduct_install_full_path: \"{}\"\nproduct_install_root: \"{}\"\n", full.replace('\\', "/"), f.0.join("d/Riot Games").to_string_lossy().replace('\\', "/"));
        f.file("data\\Riot Games\\Metadata\\league_of_legends.live\\league_of_legends.live.product_settings.yaml", yaml(&league));
        f.file("data\\Riot Games\\Metadata\\bacon.live\\bacon.live.product_settings.yaml", yaml(&f.0.join("d\\Riot Games\\LoR\\live").to_string_lossy()));
        f.file("data\\Riot Games\\Metadata\\lion.live\\lion.live.product_settings.yaml", "product_install_full_path: \"");
        let found = look(&pc);
        assert_eq!(keys(&found), ["epic-both", "gog-1207658924", "riot-league_of_legends.live", "riot-valorant.live", "rockstar-bully", "ubisoft-541"]);
        assert_eq!((game(&found, "gog-1207658924").name.as_str(), game(&found, "gog-1207658924").size), ("The Witcher", 2048));
        let dogs = game(&found, "ubisoft-541");
        assert_eq!((dogs.name.as_str(), dogs.remove.as_deref(), &dogs.folder), ("WATCH_DOGS 2", Some("uplay://uninstall/541"), &PathBuf::from(&watch)));
        assert_eq!(game(&found, "riot-valorant.live").folder, f.0.join("d\\Riot Games\\VALORANT"), "a folder on the shelf, not the one below it");
        assert_eq!(game(&found, "riot-league_of_legends.live").name, "League of Legends");
        assert_eq!(game(&found, "rockstar-bully").name, "Bully: Scholarship Edition");
        for known in [&far, &extra, &both] { assert!(is_claimed(&pc, known), "{known}"); }
        let stray = f.game("d\\Riot Games\\Stray");
        assert!(!is_claimed(&pc, &stray) && is_claimed(&pc, &f.0.join("d\\Riot Games\\Riot Client").to_string_lossy()));
        assert_eq!(shelves_of(&pc, &found).len(), 4, "a folder that a person made for all kinds of games is no shelf: {:?}", shelves_of(&pc, &found));
    }

    #[test]
    fn ea_games_are_in_one_of_two_places() {
        let f = Folder::new("ea");
        let about = |folder: &str, key: &str, id: &str, title: &str| f.file(&format!("{folder}\\__Installer\\installerdata.xml"), format!("<?xml version=\"1.0\"?><DiPManifest><contentIDs><contentID>{id}</contentID><contentID>9</contentID></contentIDs><gameTitles><gameTitle locale=\"de_DE\">Burg</gameTitle><gameTitle locale=\"en_US\">{title}</gameTitle></gameTitles>\
            <runtime><launcher><filePath>[HKEY_LOCAL_MACHINE\\SOFTWARE\\{key}\\Install Dir]game.exe</filePath></launcher></runtime></DiPManifest>"));
        let (one, two, lost, old, app) = (f.game("d\\Program Files\\EA Games\\One"), f.game("d\\Program Files\\EA Games\\Two"), f.game("d\\Program Files\\EA Games\\Lost"), f.game("e\\Old Castle"), f.game("d\\Program Files\\Electronic Arts\\EA Desktop\\EA Desktop"));
        about("d\\Program Files\\EA Games\\One", "Maker\\One", "1026023", "One &amp; only™");
        about("d\\Program Files\\EA Games\\Two", "Maker\\Two", "71067", "Two");
        about("d\\Program Files\\EA Games\\Lost", "Maker\\Lost", "3", "Lost");
        std::fs::write(std::env::temp_dir().join(format!("kbsetup-shops-ea-ask-{}", std::process::id())), &two).unwrap();
        let mut pc = f.pc();
        pc.programs = vec![Program { maker: "Electronic Arts, Inc.".into(), ..program("{1}", "", &one) }, Program { maker: "Electronic Arts".into(), ..program("{2}", "EA app", &app) }, Program { maker: "Electronic Arts".into(), ..program("{3}", "FC", "D:\\Steam\\steamapps\\common\\FC") }];
        pc.ea = vec![entry("Old Castle", &[&old, "Old Castle™"]), entry("Emptied", &["", ""])];
        pc.ask = |key, value| (key == "SOFTWARE\\WOW6432Node\\Maker\\Two" && value == "Install Dir").then(|| std::fs::read_to_string(std::env::temp_dir().join(format!("kbsetup-shops-ea-ask-{}", std::process::id()))).unwrap());
        let found = look(&pc);
        let _ = std::fs::remove_file(std::env::temp_dir().join(format!("kbsetup-shops-ea-ask-{}", std::process::id())));
        assert_eq!(keys(&found), ["ea-1026023", "ea-71067", "ea-old castle"]);
        assert_eq!((game(&found, "ea-1026023").name.as_str(), game(&found, "ea-1026023").size), ("One & only", 2048));
        assert_eq!(game(&found, "ea-old castle").name, "Old Castle");
        assert!(!claimed_of(&pc, &found).contains(&PathBuf::from(&lost)));
        assert_eq!(made_by(Path::new(&lost)), Some("EA"));
    }

    fn message(which: u8, inside: &[u8]) -> Vec<u8> { [&[which << 3 | 2][..], &if inside.len() < 128 { vec![inside.len() as u8] } else { vec![inside.len() as u8 | 0x80, (inside.len() >> 7) as u8] }, inside].concat() }
    fn product(uid: &str, code: &str, folder: &str, playable: u8) -> Vec<u8> {
        message(1, &[message(1, uid.as_bytes()), message(2, code.as_bytes()), message(3, &[message(1, folder.as_bytes()), vec![2 << 3 | 5, 1, 2, 3, 4]].concat()), message(4, &message(1, &[8, 1, 16, playable, 24, 1]))].concat())
    }

    #[test]
    fn battle_net_keeps_a_list_and_can_put_games_into_its_own_folder() {
        let f = Folder::new("bnet");
        let home = "d\\Battle.net";
        f.game(home);
        let (watch, craft, half, only) = (f.game(&format!("{home}\\Overwatch")), f.game("e\\World"), f.game("e\\Half"), f.game("e\\Only"));
        let data = [product("agent", "agent", &f.0.to_string_lossy(), 1), product("battle.net", "bna", &f.0.join(home).to_string_lossy(), 1), product("prometheus", "pro", &watch.replace('\\', "/"), 1),
            product("wow_classic", "wow_classic", &craft, 1), product("wow", "wow", &craft, 1), product("half", "hf", &half, 0)].concat();
        f.file("data\\Battle.net\\Agent\\product.db", &data);
        f.file("data\\Battle.net\\Agent\\aggregate.json", serde_json::json!({ "installed": [{ "name": "World of Craft", "product_id": "WoW" }, 3] }).to_string());
        f.file("roaming\\Battle.net\\Battle.net.config", serde_json::json!({ "Client": { "Install": { "DefaultInstallPath": f.0.join(home) } } }).to_string());
        let mut pc = f.pc();
        let line = |uid: &str, name: &str, folder: &str| Program { command: format!("\"C:\\ProgramData\\Battle.net\\Agent\\Blizzard Uninstaller.exe\" --lang=enUS --uid={uid} --displayname=\"{name}\""), ..program(name, name, folder) };
        pc.programs = vec![line("prometheus", "Overwatch", &watch), line("only", "Only", &only), line("battle.net", "Battle.net", &f.0.join(home).to_string_lossy())];
        let found = look(&pc);
        assert_eq!(keys(&found), ["battlenet-only", "battlenet-prometheus", "battlenet-wow"]);
        assert_eq!(game(&found, "battlenet-wow").name, "World of Craft");
        assert!(is_claimed(&pc, &half) && is_claimed(&pc, &f.0.join(home).to_string_lossy()));
        assert_eq!(shelves_of(&pc, &found), Vec::<PathBuf>::new(), "a folder with a program of its own is no shelf");
        for end in 0..data.len() { let _ = products(&data[..end]); }
        assert_eq!(products(&[0x0A, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F]), []);
    }

    fn gaming_root_file(name: &str) -> Vec<u8> { [b"RGBX".to_vec(), vec![1, 0, 0, 0], name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()].concat() }

    #[test]
    fn xbox_games_are_known_by_a_folder_that_leads_to_them() {
        let f = Folder::new("xbox");
        let shelf = f.0.join("d\\Spill fra Xbox");
        let config = |folder: &str, name: &str, shown: &str, more: &str| f.file(&format!("d\\Spill fra Xbox\\{folder}\\Content\\MicrosoftGame.config"), format!("<?xml version=\"1.0\"?>\n<Game configVersion=\"1\">\n<Identity Name=\"{name}\" Publisher=\"CN=x\" Version=\"1.0\" />\n<ShellVisuals\n  DefaultDisplayName=\"{shown}\" />{more}</Game>"));
        config("Castle Quest", "Maker.CastleQuest", "Castle &amp; Quest™", "");
        config("Hidden Name", "Maker.Hidden", "ms-resource:Name", "");
        config("More", "Maker.More", "More", "<MainPackageDependency Name=\"Maker.CastleQuest\" />");
        config("Left", "Maker.Left", "Left", "");
        f.game("d\\Spill fra Xbox\\GameSave");
        f.file("d\\.GamingRoot", gaming_root_file("Spill fra Xbox"));
        // Windows' own folder leads to the real one.
        let link = f.0.join("WindowsApps\\Maker.CastleQuest_1.0.0.0_x64__abc");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(shelf.join("Castle Quest\\Content")).creation_flags(0x0800_0000).output().unwrap().status.success());
        let mut pc = f.pc();
        let loose = look(&pc);
        assert_eq!(keys(&loose), ["xbox-Maker.CastleQuest", "xbox-Maker.Hidden", "xbox-Maker.Left"], "without a list of what is installed, all in the folder counts");
        pc.xbox = vec![entry("a", &[&format!("\\\\?\\{}\\", link.display()), "Maker.CastleQuest_1.0.0.0_x64__abc"]), entry("b", &[&shelf.join("Hidden Name\\Content").to_string_lossy(), "Maker.Hidden_1.0.0.0_x64__abc"]), entry("c", &["", ""])];
        let found = look(&pc);
        assert_eq!(keys(&found), ["xbox-Maker.CastleQuest", "xbox-Maker.Hidden"]);
        let castle = game(&found, "xbox-Maker.CastleQuest");
        assert_eq!((castle.name.as_str(), &castle.folder), ("Castle & Quest", &shelf.join("Castle Quest")));
        assert_eq!(game(&found, "xbox-Maker.Hidden").name, "Hidden Name");
        assert_eq!(shelves_of(&pc, &found), [shelf.clone()]);
        assert!(is_claimed(&pc, &shelf.join("GameSave").to_string_lossy()) && !is_claimed(&pc, &shelf.join("Left").to_string_lossy()));
        assert_eq!(made_by(&shelf.join("Left")), Some("Xbox"));
        let whole = gaming_root_file("Games");
        for end in 0..whole.len() { let _ = gaming_root(&whole[..end]); }
        assert_eq!(gaming_root(&whole), ["Games"]);
        assert_eq!(gaming_root(b"XXXX\x01\0\0\0G\0"), Vec::<String>::new());
    }

    #[test]
    fn small_shops_keep_databases() {
        let f = Folder::new("small ø#%");
        let make = |file: &str, orders: &[String]| { let path = f.file(file, ""); for o in orders { assert!(ask_sqlite(&path.to_string_lossy(), 6, o).is_some(), "{o}"); } };
        let (jam, tool, custom, load) = (f.game("itch\\jam"), f.game("itch\\tool"), f.game("e\\Eget spill"), f.game("itch\\loading"));
        let q = |t: &str| t.replace('\'', "''");
        make("roaming\\itch\\db\\butler.db", &["CREATE TABLE caves (id TEXT, game_id INTEGER, installed_size INTEGER, install_location_id TEXT, install_folder_name TEXT, custom_install_folder TEXT)".into(), "CREATE TABLE games (id INTEGER, title TEXT, classification TEXT)".into(),
            "CREATE TABLE install_locations (id TEXT, path TEXT)".into(), "CREATE TABLE downloads (id TEXT, finished_at DATETIME, install_folder TEXT)".into(),
            format!("INSERT INTO install_locations VALUES ('a', '{}')", q(&f.0.join("itch").to_string_lossy())),
            "INSERT INTO games VALUES (11, 'Jam Spill 魔法', 'game'), (12, 'Tool', 'tool'), (13, 'Own place', 'game')".into(),
            format!("INSERT INTO caves VALUES ('1', 11, 700, 'a', 'jam', NULL), ('2', 12, 1, 'a', 'tool', NULL), ('3', 13, 2, 'a', NULL, '{}'), ('4', 14, 2, 'b', 'gone', '')", q(&custom)), format!("INSERT INTO downloads VALUES ('1', NULL, '{}')", q(&load))]);
        make("local\\Amazon Games\\Data\\Games\\Sql\\GameInstallInfo.sqlite", &["CREATE TABLE DbSet (Id TEXT, ProductTitle TEXT, InstallDirectory TEXT, Installed INTEGER)".into(),
            format!("INSERT INTO DbSet VALUES ('amzn1.adg.product.1', 'River', '{}', 1), ('amzn1.adg.product.2', 'Half', '{}', 0)", q(&f.game("Amazon Games\\Library\\River")), q(&f.game("Amazon Games\\Library\\Half")))]);
        f.file("roaming\\Humble App\\config.json", serde_json::json!({ "settings": { "downloadLocation": f.0.join("HumbleGames") }, "game-collection-4": [
            { "machineName": "castle_collection", "gameName": "Castle", "status": "installed", "filePath": f.game("HumbleGames\\Castle") }, { "machineName": "old", "gameName": "Old", "status": "downloaded", "downloadFilePath": f.0.join("HumbleGames"), "filePath": "" },
            { "machineName": "later", "gameName": "Later", "status": "available" }, { "machineName": "busy", "gameName": "Busy", "status": "downloading", "filePath": f.game("HumbleGames\\Busy") }] }).to_string());
        f.game("HumbleGames\\old");
        let pc = f.pc();
        let found = look(&pc);
        assert_eq!(keys(&found), ["amazon-amzn1.adg.product.1", "humble-castle_collection", "humble-old", "itch-11", "itch-13"]);
        assert_eq!((game(&found, "itch-11").name.as_str(), game(&found, "itch-11").size, &game(&found, "itch-11").folder), ("Jam Spill 魔法", 700, &PathBuf::from(&jam)));
        assert_eq!(game(&found, "humble-castle_collection").remove.as_deref(), Some("humble://uninstall/castle_collection"));
        for known in [&tool, &load, &f.0.join("Amazon Games\\Library\\Half").to_string_lossy().into_owned(), &f.0.join("HumbleGames\\Busy").to_string_lossy().into_owned()] { assert!(is_claimed(&pc, known), "{known}"); }
        let beside: Vec<String> = std::fs::read_dir(f.0.join("roaming\\itch\\db")).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(beside, ["butler.db"], "reading leaves nothing behind");
        assert!(rows(&f.file("bad.db", "no database at all, only words"), "SELECT 1 FROM caves").is_empty());
        assert!(rows(&f.0.join("none.db"), "SELECT 1").is_empty());
    }

    #[test]
    fn a_damaged_record_hides_only_itself() {
        let f = Folder::new("damaged");
        let good = f.game("e\\Good");
        let files = ["data\\Epic\\UnrealEngineLauncher\\LauncherInstalled.dat", "data\\Epic\\EpicGamesLauncher\\Data\\Manifests\\a.item", "local\\com.epicgames.eglv2\\installations.jsonl", "data\\GOG.com\\Galaxy\\config.json", "data\\Riot Games\\Metadata\\a.live\\a.live.product_settings.yaml",
            "data\\Battle.net\\Agent\\product.db", "data\\Battle.net\\Agent\\aggregate.json", "roaming\\Battle.net\\Battle.net.config", "roaming\\Humble App\\config.json", "roaming\\itch\\db\\butler.db", "local\\Amazon Games\\Data\\Games\\Sql\\GameInstallInfo.sqlite", "local\\Ubisoft Game Launcher\\settings.yaml",
            "local\\Electronic Arts\\EA Desktop\\user_1.ini", "d\\.GamingRoot", "d\\EA Games\\x\\__Installer\\installerdata.xml"];
        let mut pc = f.pc();
        pc.gog = vec![entry("7", &[&good, "Good", ""])];
        let deep = format!("{}1{}", "[".repeat(100_000), "]".repeat(100_000));
        for bad in [&b""[..], b"\0", b"null", b"[]", b"{\"InstallationList\":{\"a\":1},\"installed\":7,\"game-collection-4\":\"x\",\"settings\":[]}", b"\xFF\xFE\0", b"RGBX\xFF\xFF\xFF\xFF", b"SQLite format 3\0\x10\0\x01\x01", b"product_install_full_path:\nuser.downloadinplacedir=\n<gameTitle<contentID>[HKEY_LOCAL_MACHINE\\]", "«ødelagt» 魔法 \u{1F3AE}".as_bytes(), deep.as_bytes()] {
            for name in files { f.file(name, bad); }
            assert_eq!(keys(&look(&pc)), ["gog-7"]);
            let _ = claimed_of(&pc, &look(&pc));
        }
    }

    #[test]
    fn a_steam_library_that_can_not_be_read_is_not_complete() {
        use crate::games::{libraries_in, Library};
        let f = Folder::new("steam");
        let acf = |id: &str, name: &str| format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"installdir\"\t\t\"{name}\"\n\t\"SizeOnDisk\"\t\t\"42\"\n}}\n");
        f.file("one\\steamapps\\appmanifest_1.acf", acf("1", "Castle"));
        let list = |names: &[&str]| names.iter().map(|n| format!("\"path\"\t\t\"{}\"\n", f.0.join(n).to_string_lossy().replace('\\', "\\\\"))).collect::<String>();
        let short = |all: &[Library]| all.iter().map(|l| (l.complete, l.games.iter().map(|g| g.name.clone()).collect::<Vec<_>>())).collect::<Vec<_>>();
        let castle = vec!["Castle".to_string()];
        assert_eq!(short(&libraries_in(&list(&["one", "on a drive that is not connected"]))), [(true, castle.clone()), (false, vec![])]);
        // What was read once is right again as soon as Steam changes it.
        assert_eq!(short(&libraries_in(&list(&["one"]))), [(true, castle.clone())]);
        f.file("one\\steamapps\\appmanifest_1.acf", acf("1", "Castle of Stone"));
        let more = f.file("one\\steamapps\\appmanifest_2.acf", acf("2", "River"));
        assert_eq!(short(&libraries_in(&list(&["one"]))), [(true, vec!["Castle of Stone".to_string(), "River".into()])]);
        std::fs::write(&more, "\"AppState\" {").unwrap();
        assert_eq!(short(&libraries_in(&list(&["one"]))), [(false, vec!["Castle of Stone".to_string()])]);
        std::fs::remove_file(&more).unwrap();
        assert_eq!(short(&libraries_in(&list(&["one"]))), [(true, vec!["Castle of Stone".to_string()])]);
    }

    #[test]
    fn modes_know_a_game_by_its_place_and_keep_its_key() {
        use crate::games::{game_of, shop_games, Game};
        let of = |file: &str| game_of(file, &[]).map(|g| g.key);
        for (file, key) in [("D:\\epic games\\Castle\\a\\x.exe", Some("castle")), ("D:\\Epic Games\\x.exe", None), ("D:\\Epic Games\\\\x.exe", None), ("D:\\Ubisoft Game Launcher\\GAMES\\Dogs\\x.exe", Some("dogs")), ("D:\\Ubisoft Game Launcher\\x\\Dogs\\x.exe", None),
            ("D:\\GOG Galaxy\\Games\\Epic Games\\Castle\\x.exe", Some("epic games")), ("Epic Games\\Castle\\x.exe", None), ("D:\\Epic Games\\LAUNCHER\\x.exe", None), ("D:\\Epic Games\\Launcher\\Epic Games\\Castle\\x.exe", None), ("D:\\Epic Games\\Castle\\UnInstall.exe", None), ("D:\\My Epic Games\\Castle\\x.exe", None)] { assert_eq!(of(file).as_deref(), key, "{file}"); }
        let shop = |name: &str, folder: &str| ShopGame { shop: "GOG", key: "gog-1".into(), name: name.into(), folder: folder.into(), size: 0, remove: None };
        let usual = [Game { key: "moved".into(), name: "Moved".into() }];
        let known = shop_games(&[shop("Castle: The Whole Story", "D:\\Epic Games\\Castle"), shop("Overwatch 2", "E:\\Blizzard\\Overwatch"), shop("River: Remastered", "E:\\Spill\\River"), shop("Moved: The Game", "E:\\Moved")], &usual);
        assert_eq!(known.iter().map(|g| g.game.key.as_str()).collect::<Vec<_>>(), ["castle", "overwatch", "river: remastered", "moved"]);
        assert_eq!(game_of("e:\\spill\\RIVER\\bin\\x.exe", &known).map(|g| g.name).as_deref(), Some("River: Remastered"));
        assert_eq!(game_of("E:\\Spill\\Riverside\\x.exe", &known), None);
    }

    #[test]
    #[ignore = "shows what is on this PC"]
    fn what_is_here() {
        use std::time::Instant;
        let time = |name: &str, f: &dyn Fn()| { f(); let from = Instant::now(); for _ in 0..20 { f(); } println!("{name:20} {:.2} ms", from.elapsed().as_secs_f64() * 50.0); };
        time("shops::games", &|| { std::hint::black_box(games()); });
        time("here", &|| { std::hint::black_box(here()); });
        let pc = here();
        println!("{} programs that say where they are", pc.programs.len());
        for (i, shop) in SHOPS.iter().enumerate() { time(&format!("shop {i}"), &|| { let mut f = Found::default(); shop(&pc, &mut f); }); }
        time("steam_libraries", &|| { std::hint::black_box(crate::games::steam_libraries()); });
        time("other_folders", &|| { std::hint::black_box(crate::games::other_folders()); });
        time("win::apps", &|| { std::hint::black_box(crate::win::apps()); });
        time("win::programs", &|| { std::hint::black_box(crate::win::programs()); });
        time("running_programs", &|| { std::hint::black_box(crate::win::running_programs()); });
        let told = told();
        for g in told.games { println!("{g:?} {:?}", made_by(&g.folder)); }
        println!("shelves {:#?}\nclaimed {:#?}", told.shelves, told.claimed);
    }
}
