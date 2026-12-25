//! Folders that removed programs and games left behind, and folders that programs fill again by themselves.
//! A folder is judged by its name, by where it lies, and by what Windows and the shops say is installed. Nothing is measured,
//! opened or moved here. A folder that is in use and called left behind is far worse than one that is missed, so a likeness to
//! anything that is installed is enough to leave it out, while only a record of the program itself proves that it was removed.
//! Weighing signs for and against each other comes from the junk finder of BCUninstaller, https://github.com/Klocman/Bulk-Crap-Uninstaller.
use crate::win::{self, Installed};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Endings of a maker's name, and what programs of all kinds call themselves. They say nothing about whose folder it is.
const TELLS_NOTHING: &[&str] = &["inc", "incorporated", "llc", "ltd", "limited", "gmbh", "ab", "as", "asa", "aps", "oy", "sa", "sas", "srl", "sro", "spa", "bv", "nv", "co", "corp", "corporation", "company", "kg", "ag", "plc", "pty", "kk",
    "the", "of", "and", "for", "to", "by", "in", "on", "with", "a", "an", "my", "your", "new", "old", "com", "net", "org", "io", "www", "http", "https", "exe", "dll", "lnk",
    "studio", "studios", "game", "games", "gaming", "entertainment", "interactive", "software", "softworks", "technology", "technologies", "tech", "team", "group", "digital", "media", "labs", "lab", "productions", "publishing", "international", "systems", "system", "solutions", "online", "worldwide", "project", "projects",
    "launcher", "client", "app", "apps", "application", "desktop", "setup", "install", "installer", "uninstall", "uninstaller", "unins", "update", "updater", "updates", "helper", "service", "services", "server", "host", "agent", "manager", "tool", "tools", "toolkit", "utility", "utilities", "program", "programs", "player", "viewer", "editor", "browser", "driver", "drivers", "support", "assistant", "center", "control", "panel", "monitor", "engine", "runtime", "framework", "sdk", "library", "libraries", "common", "shared", "core", "base", "main", "bootstrap", "bootstrapper", "loader", "crash", "reporter", "report", "handler", "web", "view", "webview", "cef", "process", "background", "tray", "windows", "win", "microsoft",
    "bin", "lib", "data", "content", "resources", "res", "assets", "plugins", "plugin", "config", "configs", "cache", "caches", "log", "logs", "temp", "tmp", "local", "roaming", "user", "users", "default", "public", "profile", "profiles", "settings", "save", "saves", "saved", "savegames", "documents", "downloads", "pictures", "videos", "music", "files", "file", "folder", "home", "root", "current", "release", "debug", "build", "dist", "output", "backup", "backups", "extras", "redist", "help", "docs", "locales", "locale", "language", "languages", "fonts", "icons", "images", "scripts", "modules", "packages", "package", "engine", "binaries", "shipping", "retail", "steam", "steamapps", "workshop",
    "version", "edition", "beta", "alpha", "demo", "playtest", "test", "preview", "free", "trial", "pro", "plus", "premium", "deluxe", "ultimate", "complete", "definitive", "remastered", "redux", "goty", "vr", "one", "two", "three", "ii", "iii", "iv", "x", "x64", "x86", "amd64", "arm64", "bit", "win32", "win64", "en", "us", "no"];

/// Places of Windows itself, of makers of hardware, of browsers, and of parts that many programs share.
/// Two words are written as one; "gigabyte" also stands for "GIGABYTE Control Center".
const SYSTEM: &[&str] = &["microsoft", "windows", "comms", "connecteddevicesplatform", "crashdumps", "d3dscache", "dbg", "diagnostics", "elevateddiagnostics", "grouppolicy", "iconcache", "internetexplorer", "commonfiles", "modifiablewindowsapps",
    "onedrive", "packages", "packagecache", "peerdistrepub", "peerdistpub", "placeholdertilelogofolder", "programs", "publishers", "squirreltemp", "temp", "tmp", "toastnotificationmanagercompat", "virtualstore", "tiledatalayer", "temporaryinternetfiles", "applicationdata",
    "identities", "mediacenterprograms", "softwaredistribution", "usoprivate", "usoshared", "regid", "startmenu", "templates", "referenceassemblies", "msbuild", "dotnet", "hyperv", "packagemanagement", "powershell", "nuget", "uninstallinformation", "installshield", "installshieldinstallationinformation",
    "assembly", "isolatedstorage", "deployment", "speech", "cache", "caches", "history", "favorites", "fontcache", "gameinput", "gamebar", "xbox", "xboxgames", "xboxlive", "directx", "vulkan", "openal", "openxr", "openvr", "steamvr", "wsl", "winget", "windowsapps", "defaultcompany", "unity", "unityhub", "unreal", "unrealengine", "epic", "crashreportclient", "crashpad", "sentry", "backtrace", "bugsplat", "mscorlib", "webview2",
    "nvidia", "nvidiacorporation", "geforce", "amd", "ati", "radeon", "intel", "realtek", "qualcomm", "broadcom", "mediatek", "killer", "rivet", "asus", "asustek", "rog", "msi", "gigabyte", "aorus", "asrock", "biostar", "evga", "nzxt", "corsair", "logitech", "logi", "lghub", "razer", "steelseries", "hyperx", "roccat", "glorious", "elgato", "wacom", "xppen", "huion", "canon", "epson", "brother", "hp", "hewlett", "hewlettpackard", "dell", "alienware", "lenovo", "acer", "samsung", "toshiba", "synaptics", "elan", "creative", "soundblaster", "nahimic", "dolby", "dts", "focusrite", "steinberg", "thunderbolt", "oem", "fujitsu", "lg", "sony", "openrgb", "signalrgb", "wooting", "vigembus", "nefarius", "vbaudio", "voicemeeter", "apple", "applecomputer", "bonjour", "ftdi", "silabs", "arduino", "displaylink", "tobii", "oculus", "meta", "vive", "htc", "pico", "varjo",
    "google", "chrome", "chromium", "mozilla", "firefox", "bravesoftware", "brave", "opera", "operasoftware", "vivaldi", "edge", "thebrowsercompany", "arc", "zen", "librewolf", "waterfox", "torbrowser", "floorp", "yandex",
    "java", "oracle", "sun", "jetbrains", "adobe", "macromedia", "autodesk", "flexnet", "flexera", "easyanticheat", "battleye", "faceit", "vanguard", "punkbuster", "denuvo", "securom", "easeus", "programdata", "kbsetup", "kblys", "kbhome", "kb"];
/// What a person cannot get back: passwords, keys, money, mail, talks, notes, whole computers and work. Not even their caches are offered.
const PRIVATE: &[&str] = &["1password", "bitwarden", "keepass", "keepassxc", "dashlane", "lastpass", "proton", "nordpass", "roboform", "enpass", "stickypassword", "keeper", "authy", "winauth", "yubico", "gopass", "psono", "passwords", "password", "passbolt", "buttercup",
    "ssh", "putty", "winscp", "filezilla", "gnupg", "gpg", "gpg4win", "kleopatra", "openvpn", "wireguard", "nordvpn", "expressvpn", "mullvad", "tailscale", "zerotier", "surfshark", "veracrypt", "truecrypt", "cryptomator", "axcrypt", "docker", "kube", "aws", "azure", "gcloud", "certificates", "cert", "keys", "secrets", "vault", "token", "tokens",
    "wallet", "wallets", "bitcoin", "litecoin", "dogecoin", "ethereum", "monero", "electrum", "exodus", "ledger", "trezor", "atomic", "metamask", "wasabi", "sparrow", "daedalus", "armory", "multibit", "zcash", "coinomi", "guarda", "binance", "coinbase", "kraken", "phantom", "bank", "bankid", "buypass", "idporten", "nexus", "personal", "commfides",
    "outlook", "thunderbird", "emclient", "mailbird", "postbox", "thebat", "pegasus", "mail", "email", "signal", "telegram", "whatsapp", "element", "skype", "viber", "threema", "wire", "session", "teamspeak", "mumble", "chat",
    "obsidian", "joplin", "anki", "anki2", "notion", "evernote", "standardnotes", "logseq", "zotero", "calibre", "scrivener", "onenote", "notes", "simplenote", "quicken", "gnucash", "ynab", "moneydance", "homebank", "turbotax", "libreoffice", "openoffice", "office",
    "acronis", "veeam", "macrium", "aomei", "backblaze", "crashplan", "duplicati", "syncthing", "nextcloud", "owncloud", "dropbox", "mega", "box", "icloud", "mobilesync", "itunes", "carbonite", "idrive", "restic", "borg", "backup", "backups",
    "virtualbox", "vmware", "qemu", "bluestacks", "nox", "ldplayer", "mysql", "postgresql", "mariadb", "mongodb", "redis", "sqlite", "elasticsearch",
    "avast", "avg", "avira", "bitdefender", "kaspersky", "kasperskylab", "eset", "mcafee", "norton", "nortonlifelock", "symantec", "sophos", "trendmicro", "fsecure", "withsecure", "malwarebytes", "panda", "comodo", "webroot", "crowdstrike", "sentinelone", "adguard", "emsisoft", "gdata", "zonealarm", "spybot", "superantispyware", "checkpoint", "fortinet", "cisco", "paloalto", "paloaltonetworks", "defender",
    "ableton", "imageline", "flstudio", "nativeinstruments", "izotope", "ilok", "pace", "reaper", "cubase", "propellerhead", "reasonstudios", "arturia", "spotify", "davinciresolve", "blackmagic", "blackmagicdesign", "lightroom", "captureone", "blender", "blenderfoundation"];
/// Folders with a dot in front, and names that belong to people who write programs. Their settings are easily missed, and hard to make again.
const MAKES_PROGRAMS: &[&str] = &["git", "github", "gitkraken", "npm", "npmcache", "node", "nodejs", "nvm", "fnm", "volta", "yarn", "pnpm", "bun", "deno", "pip", "pypa", "pypoetry", "python", "uv", "conda", "anaconda", "miniconda", "jupyter", "ruby", "gem", "composer", "php", "go", "gobuild", "cargo", "rustup", "rust", "gradle", "maven", "android", "flutter", "dart", "code", "vscode", "vscodium", "cursor", "sublimetext", "notepad", "neovim", "nvim", "vim", "emacs", "zed", "godot", "terraform", "heroku", "stripe", "supabase", "firebase", "vercel", "netlify", "ollama", "huggingface", "lmstudio", "openai", "anthropic", "claude", "chocolatey", "scoop", "msys64", "cygwin", "mingw", "electron", "playwright", "cypress", "puppeteer", "typescript", "roblox", "robloxstudio", "gamemaker", "rpgmaker", "aseprite", "krita", "gimp", "inkscape", "obs", "obsstudio"];

/// A name taken apart, so that "DeadCells" and "Dead Cells" are the same.
#[derive(Clone, Debug, Default, PartialEq)]
struct Name { whole: String, tells: Vec<String>, first: String, all: Vec<String> }

fn words(name: &str) -> Vec<String> {
    let signs: Vec<char> = name.chars().filter(|c| !"™®©'’`".contains(*c)).collect();
    let (mut out, mut word, mut before) = (Vec::new(), String::new(), ' ');
    for (i, &c) in signs.iter().enumerate() {
        let new = !c.is_alphanumeric() || c.is_numeric() != before.is_numeric()
            || c.is_uppercase() && (before.is_lowercase() || before.is_uppercase() && signs.get(i + 1).is_some_and(|n| n.is_lowercase()));
        if new && !word.is_empty() { out.push(std::mem::take(&mut word)); }
        if c.is_alphanumeric() { word.extend(c.to_lowercase().map(bare)); }
        before = c;
    }
    if !word.is_empty() { out.push(word); }
    out
}
/// Letters without what is written above them. Folders are often named that way.
fn bare(c: char) -> char {
    match c { 'à'..='å' | 'ā' | 'ă' | 'ą' => 'a', 'ç' | 'ć' | 'č' => 'c', 'è'..='ë' | 'ē' | 'ę' | 'ě' => 'e', 'ì'..='ï' | 'ī' | 'ı' => 'i', 'ñ' | 'ń' | 'ň' => 'n', 'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u', 'ý' | 'ÿ' => 'y', 'ś' | 'ş' | 'š' => 's', 'ź' | 'ż' | 'ž' => 'z', 'ł' => 'l', 'ř' => 'r', 'ğ' => 'g', _ => c }
}
fn numeric(word: &str) -> bool { word.chars().all(char::is_numeric) }
fn letters(word: &str) -> usize { word.chars().map(|c| if c as u32 >= 0x2E80 { 2 } else { 1 }).sum() } // one Chinese, Japanese or Korean sign says as much as two letters
impl Name {
    fn new(name: &str) -> Name {
        let all = words(name);
        let tells: Vec<String> = all.iter().filter(|w| !numeric(w) && !TELLS_NOTHING.contains(&w.as_str())).cloned().collect();
        // Without "Inc." and "(64-bit)". Those stand at the end, and "Games" can be all there is of a name.
        let mut kept = all.clone();
        while kept.len() > 1 && kept.last().is_some_and(|w| ["inc", "llc", "ltd", "limited", "gmbh", "ab", "as", "oy", "sa", "srl", "bv", "co", "corp", "corporation", "company", "kg", "ag", "plc", "bit", "x64", "x86", "64", "32"].contains(&w.as_str())) { kept.pop(); }
        let first = all.iter().map(|w| if numeric(w) { w.clone() } else { w.chars().take(1).collect() }).collect();
        Name { whole: kept.concat(), tells, first, all }
    }
    /// Every word, and every few words that follow each other, written as one.
    fn runs(&self) -> impl Iterator<Item = String> + '_ {
        (0..self.all.len()).flat_map(move |from| (from + 1..=self.all.len().min(from + 6)).map(move |to| self.all[from..to].concat()))
    }
    /// Whether one of these names stands in it as whole words.
    fn has(&self, list: &[&str]) -> bool { self.runs().any(|r| list.contains(&r.as_str())) }
}

#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
enum Fit { No, Akin, Same }
/// Names of everything that is installed, laid out so that a thousand folders can be compared with thousands of names in no time.
#[derive(Default)]
struct Names { wholes: HashSet<String>, long: Vec<String>, runs: HashSet<String>, tells: HashSet<String>, alone: HashSet<String>, firsts: HashSet<String> }
impl Names {
    fn add(&mut self, n: &Name) {
        if n.tells.is_empty() || !self.wholes.insert(n.whole.clone()) { return; }
        if letters(&n.whole) >= 6 { self.long.push(n.whole.clone()); }
        self.runs.extend(n.runs().filter(|r| letters(r) >= 4));
        self.tells.extend(n.tells.iter().cloned());
        if let [one] = n.tells.as_slice() { self.alone.insert(one.clone()); }
        if n.first.chars().count() >= 2 { self.firsts.insert(n.first.clone()); }
    }
    /// Whether one of the names may stand for the same program or maker. Generous: a wrong "yes" only means that a folder is not offered.
    fn fit(&self, n: &Name) -> Fit {
        if self.wholes.contains(&n.whole) { return Fit::Same; }
        if n.tells.is_empty() { return Fit::No; }
        if letters(&n.whole) >= 4 && self.runs.contains(&n.whole) || n.runs().any(|r| letters(&r) >= 4 && self.wholes.contains(&r)) { return Fit::Same; }
        if self.long.iter().any(|k| letters(&n.whole) >= 6 && k.contains(&n.whole) || n.whole.contains(k.as_str()) || k.len().min(n.whole.len()) >= 6 && k.len().abs_diff(n.whole.len()) <= 4 && one_apart(k, &n.whole)) { return Fit::Same; }
        let alone = n.tells.len() == 1;
        if n.tells.iter().any(|w| self.alone.contains(w) || self.tells.contains(w) && (alone || letters(w) >= 4)) { return Fit::Akin; }
        // "GTA V" is Grand Theft Auto V, and "EA" is Electronic Arts.
        if self.firsts.contains(&n.whole) || alone && self.firsts.contains(&n.tells[0]) || n.first.chars().count() >= 2 && (self.wholes.contains(&n.first) || self.alone.contains(&n.first)) { return Fit::Akin; }
        Fit::No
    }
}
fn fit(a: &Name, b: &Name) -> Fit { let mut one = Names::default(); one.add(b); one.fit(a) }
/// The same but for one letter that is wrong, missing or too many.
fn one_apart(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 { return false; }
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
    a.len().max(b.len()) - start - end <= 1
}

// ---- What this PC knows about its programs ----

/// A game Steam has heard of: its name, its folder, who made it, and where it saves. `here` when it is installed.
#[derive(Clone, Debug, Default)]
pub struct App { pub id: String, pub name: String, pub folder: String, pub makers: Vec<String>, pub saves: Vec<(String, String)>, pub here: bool }

/// Everything a folder is compared with. The tests make one up.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub programs: Vec<Installed>,
    pub shortcuts: Vec<(String, String)>,
    /// Program files that exist: services, drivers, what starts at sign-in, what runs now, and where the command line looks.
    pub files: Vec<String>,
    pub store: Vec<String>,
    /// Programs that were started at some time as (file, name, maker), those whose file still exists and those whose file is gone.
    pub started: Vec<(String, String, String)>,
    pub gone: Vec<(String, String, String)>,
    /// Installed games of all shops as (shop, name, folder).
    pub games: Vec<(String, String, PathBuf)>,
    /// What else the shops know, such as a game that is still being downloaded.
    pub claimed: Vec<PathBuf>,
    pub steam: Vec<App>,
}

impl Facts {
    /// Asks this PC. `games` are the installed games of all shops, `claimed` what else they know, `steam` what Steam knows.
    pub fn here(games: Vec<(String, String, PathBuf)>, claimed: Vec<PathBuf>, steam: Vec<App>) -> Facts {
        let mut beside = HashMap::new();
        let (started, gone) = win::started_before().into_iter().filter_map(|(file, name, maker)| {
            if std::fs::metadata(&file).is_ok() { return Some((true, (file, name, maker))); }
            // A new version often lies in a folder beside the old one. On a drive that is not there now nothing is known.
            if let Some(now) = moved(Path::new(&file), &mut beside) { return Some((true, (now.to_string_lossy().into_owned(), name, maker))); }
            win::is_gone(&file).then_some((false, (file, name, maker)))
        }).partition::<Vec<_>, _>(|(here, _)| *here);
        let path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).filter(|p| p.is_absolute()).map(|p| p.join("x.exe").to_string_lossy().into_owned()).collect()).unwrap_or_else(Vec::new);
        Facts { programs: win::installed_programs(), shortcuts: win::shortcuts(), files: win::registered_programs().into_iter().chain(win::running_files().into_iter().filter(|f| f.contains('\\'))).chain(path).collect(), store: win::store_apps(),
            started: started.into_iter().map(|(_, p)| p).collect(), gone: gone.into_iter().map(|(_, p)| p).collect(), games, claimed, steam }
    }
}
/// The same program file in a folder beside the one it was in, as with "app-1.2" and "app-1.3".
fn moved(file: &Path, beside: &mut HashMap<PathBuf, Vec<PathBuf>>) -> Option<PathBuf> {
    let (name, up) = (file.file_name()?, file.parent()?.parent()?);
    if up.components().count() < 4 || up.file_name()?.eq_ignore_ascii_case("common") { return None; } // everything lies beside each other there
    let all = beside.entry(up.to_path_buf()).or_insert_with(|| folders(up).into_iter().take(40).map(|(_, p)| p).collect());
    all.iter().map(|p| p.join(name)).find(|p| p.is_file())
}

/// The folders to look in. `programs` holds a program in each folder, `shelves` a game.
#[derive(Clone, Debug, Default)]
pub struct Roots { pub local: PathBuf, pub roaming: PathBuf, pub low: PathBuf, pub data: PathBuf, pub documents: PathBuf, pub saved: PathBuf, pub home: PathBuf, pub windows: PathBuf, pub programs: Vec<PathBuf>, pub shelves: Vec<PathBuf> }
impl Roots {
    pub fn here(shelves: Vec<PathBuf>) -> Roots {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from).unwrap_or_default();
        let (local, home) = (var("LOCALAPPDATA"), var("USERPROFILE"));
        let mut programs = vec![var("ProgramW6432"), var("ProgramFiles"), var("ProgramFiles(x86)"), local.join("Programs")];
        programs.retain(|p| p.is_absolute());
        programs.dedup();
        Roots { low: win::known_folder("LocalLow").unwrap_or_else(|| home.join("AppData\\LocalLow")), documents: win::known_folder("Documents").unwrap_or_default(), saved: win::known_folder("SavedGames").unwrap_or_default(),
            roaming: var("APPDATA"), data: var("ProgramData"), windows: var("SystemRoot"), local, home, programs, shelves }
    }
    fn all(&self) -> Vec<String> {
        [&self.local, &self.roaming, &self.low, &self.data, &self.documents, &self.saved, &self.home].into_iter().chain(&self.programs).chain(&self.shelves).filter(|p| p.is_absolute()).map(|p| low(p)).collect()
    }
}

pub fn low(path: &Path) -> String { path.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase() }
/// Whether a path is this folder or lies in it. Both as `low` writes them.
pub fn within(path: &str, folder: &str) -> bool { !folder.is_empty() && path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('\\')) }

/// What removed a doubt: the program a folder belonged to, and who says that it is no longer there.
#[derive(Clone, Debug, PartialEq)]
pub enum Gone { Steam(Vec<String>), Started(String) }

pub struct Known {
    names: Names,
    inner: HashSet<String>, // names of folders and programs inside them. Code names, mostly
    files: Vec<String>,
    folders: Vec<String>,
    homeless: Vec<Name>, // installed, but nobody says where
    saves: BTreeMap<String, Vec<usize>>, // where Steam's games save, as numbers in `steam`
    steam: Vec<App>,
    removed: HashMap<String, Gone>,
    gone_files: Vec<(String, String)>,
}

impl Known {
    pub fn new(facts: &Facts, roots: &Roots) -> Known {
        let (all, windows) = (roots.all(), low(&roots.windows));
        let mut k = Known { names: Names::default(), inner: HashSet::new(), files: Vec::new(), folders: Vec::new(), homeless: Vec::new(), saves: BTreeMap::new(), steam: facts.steam.clone(), removed: HashMap::new(), gone_files: Vec::new() };
        let mut seen: HashSet<String> = HashSet::new();
        let mut names = Names::default();
        let mut name = |n: &str| { let n = Name::new(n); if seen.insert(n.all.join(" ")) { names.add(&n); } };
        // The folders between a place everything is in and the program say who made it and what it is called.
        let on_the_way = |path: &str| -> Vec<String> {
            let below = all.iter().filter(|r| within(path, r)).map(|r| r.len()).max().unwrap_or(3.min(path.len()));
            path[below..].split('\\').filter(|p| !p.is_empty()).map(str::to_string).collect()
        };
        let file = |path: &str, k: &mut Known, name: &mut dyn FnMut(&str)| {
            // The letters themselves are needed to tell "DeadCells" apart, so the lowercase path only finds where to start.
            let path = path.replace('/', "\\");
            let lower = path.to_lowercase();
            if lower.len() != path.len() || within(&lower, &windows) { k.inner.insert(Name::new(&stem(&lower)).whole); k.files.push(lower); return; }
            let start = path.len() - on_the_way(&lower).iter().map(|p| p.len() + 1).sum::<usize>().min(path.len());
            for part in path.get(start..).unwrap_or("").split('\\').filter(|p| !p.is_empty()) { name(part.trim_end_matches(".exe").trim_end_matches(".EXE")); }
            k.files.push(lower);
        };
        for p in &facts.programs {
            name(&p.name);
            name(&p.maker);
            for f in &p.files { file(f, &mut k, &mut name); }
            let folder = low(Path::new(&p.folder));
            // Some say "C:\Program Files" here, and would then own everything in it.
            let real = folder.len() > 3 && !all.iter().any(|r| within(r, &folder)) && !within(&folder, &windows);
            if real { file(&p.folder, &mut k, &mut name); k.folders.push(folder); }
            else if p.files.iter().all(|f| within(&f.to_lowercase(), &windows)) { k.homeless.push(Name::new(&p.name)); }
        }
        for (_, title, folder) in &facts.games { name(title); file(&folder.to_string_lossy(), &mut k, &mut name); k.folders.push(low(folder)); }
        k.folders.extend(facts.claimed.iter().map(|f| low(f)));
        for (title, target) in &facts.shortcuts { name(title); if !target.is_empty() { file(target, &mut k, &mut name); } }
        for f in &facts.files { file(f, &mut k, &mut name); }
        for (f, title, maker) in &facts.started { name(title); name(maker); file(f, &mut k, &mut name); }
        for s in facts.store.iter().filter(|s| !s.to_lowercase().starts_with("microsoft")) { name(s); }
        for a in facts.steam.iter().filter(|a| a.here) { name(&a.name); name(&a.folder); for m in &a.makers { name(m); } }
        k.names = names;
        k.files.sort();
        for folder in k.folders.clone() { k.look_inside(Path::new(&folder)); }

        for (i, a) in facts.steam.iter().enumerate() {
            for (place, path) in &a.saves {
                let root = match place.as_str() { "WinAppDataLocal" => &roots.local, "WinAppDataLocalLow" => &roots.low, "WinAppDataRoaming" => &roots.roaming, "WinMyDocuments" => &roots.documents, "WinSavedGames" => &roots.saved, _ => continue };
                // From the first part that differs for each person on, it only says where in the folder.
                let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").take_while(|p| !p.contains(['{', '*', '%'])).collect();
                if parts.is_empty() || parts.contains(&"..") || !root.is_absolute() { continue; }
                k.saves.entry(format!("{}\\{}", low(root), parts.join("\\").to_lowercase())).or_default().push(i);
            }
        }
        // What is gone. A name that something installed goes by as well proves nothing.
        for a in facts.steam.iter().filter(|a| !a.here) {
            for n in [&a.name, &a.folder].map(|n| Name::new(n)) {
                if n.tells.is_empty() || letters(&n.whole) < 4 { continue; }
                match k.removed.entry(n.whole).or_insert_with(|| Gone::Steam(Vec::new())) { Gone::Steam(all) => if !all.contains(&a.name) { all.push(a.name.clone()) }, Gone::Started(_) => {} }
            }
        }
        for (f, title, _) in &facts.gone {
            let lower = f.to_lowercase();
            let stem = stem(f);
            const PASSING: [&str; 13] = ["setup", "install", "installer", "unins", "uninstall", "uninstaller", "update", "updater", "redist", "vcredist", "crash", "patch", "helper"];
            let parts = on_the_way(&lower);
            // Installers come and go, and say nothing about the program they brought.
            if within(&lower, &windows) || Name::new(&stem).has(&PASSING) || Name::new(title).has(&PASSING) || parts.iter().any(|p| ["temp", "tmp", "downloads", "$recycle.bin", "package cache"].contains(&p.as_str())) { continue; }
            let called = if title.is_empty() || title.to_lowercase().ends_with(".exe") { stem.clone() } else { title.clone() };
            k.gone_files.push((lower.clone(), called.clone()));
            let start = f.len().saturating_sub(parts.iter().map(|p| p.len() + 1).sum::<usize>());
            let folders = if lower.len() == f.len() { f.get(start..).unwrap_or("") } else { "" };
            for part in folders.split('\\').filter(|p| !p.to_lowercase().ends_with(".exe")).chain([called.as_str(), stem.as_str()]) {
                let n = Name::new(part);
                if !n.tells.is_empty() && letters(&n.whole) >= 4 { k.removed.entry(n.whole).or_insert_with(|| Gone::Started(called.clone())); }
            }
        }
        k
    }
    /// Many games save in a folder with the name they had while they were made. It is also the name of a folder or program in them.
    fn look_inside(&mut self, folder: &Path) {
        for e in std::fs::read_dir(folder).into_iter().flatten().flatten().take(400) {
            let name = e.file_name().to_string_lossy().into_owned();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                let path = e.path();
                if let Some(unity) = name.strip_suffix("_Data") {
                    self.inner.insert(Name::new(unity).whole);
                    // Two lines: the maker and the game, exactly as their folders in LocalLow are called.
                    for line in std::fs::read_to_string(path.join("app.info")).unwrap_or_default().lines().take(2) { self.inner.insert(Name::new(line).whole); }
                }
                // Other folders in a program are called "sounds" or "mods", as they are in every game.
                if path.join("Content\\Paks").is_dir() || path.join("Binaries").is_dir() { self.inner.insert(Name::new(&name).whole); }
                for f in std::fs::read_dir(path.join("Binaries\\Win64")).into_iter().flatten().flatten().take(200) { self.program_inside(&f.file_name().to_string_lossy()); }
            } else { self.program_inside(&name); }
        }
    }
    fn program_inside(&mut self, file: &str) {
        let Some(name) = file.to_lowercase().strip_suffix(".exe").map(|n| file[..n.len().min(file.len())].to_string()) else { return };
        let short = ["-Win64-Shipping", "-WinGDK-Shipping", "-Win32-Shipping"].iter().find_map(|e| name.strip_suffix(e)).unwrap_or(&name);
        self.inner.insert(Name::new(short).whole);
    }

    /// Whether something that is installed owns this folder. The path is as `low` writes it.
    fn owner(&self, path: &str, name: &Name) -> Fit {
        if self.used_at(path) || self.saves.iter().any(|(p, apps)| (within(p, path) || within(path, p)) && apps.iter().any(|a| self.steam[*a].here)) { return Fit::Same; }
        if self.inner.contains(&name.whole) && letters(&name.whole) >= 3 { return Fit::Same; }
        self.names.fit(name)
    }
    /// Whether an installed program lies in this folder, or this folder in the one of an installed program.
    fn used_at(&self, path: &str) -> bool {
        let below = format!("{path}\\");
        let first = self.files.partition_point(|f| f.as_str() < below.as_str()); // in order, so what lies in the folder follows its name
        self.files.get(first).is_some_and(|f| f.starts_with(&below)) || self.folders.iter().any(|f| within(f, path) || within(path, f))
    }

    /// Who this folder belonged to, when that is known to be gone, and whether a record names the folder itself and not only its name.
    fn gone(&self, path: &str, name: &Name) -> Option<(Gone, bool)> {
        // The folder itself, or a plain "Saved" or "bin" in it. Anything else in it may belong to another game of that maker.
        let straight = |p: &str| within(p, path) && p[path.len()..].trim_start_matches('\\').split_once('\\').map_or(p[path.len()..].trim_start_matches('\\'), |(first, _)| first).split('.').next().is_none_or(|first| Name::new(first).tells.is_empty());
        let mut apps: Vec<usize> = self.saves.iter().filter(|(p, _)| within(path, p) || straight(p)).flat_map(|(_, a)| a.iter().copied()).collect();
        apps.dedup();
        if !apps.is_empty() {
            let mut names: Vec<String> = apps.iter().map(|a| self.steam[*a].name.clone()).filter(|n| !n.is_empty()).collect();
            names.sort_by_key(|n| (fit(&Name::new(n), name) == Fit::No, n.len()));
            names.dedup();
            // Another shop may have it installed.
            return (!apps.iter().any(|a| self.steam[*a].here) && !names.iter().any(|n| self.is_here(n))).then_some((Gone::Steam(names), true));
        }
        let file_in = |f: &str| within(f, path) && (!f[path.len()..].trim_start_matches('\\').contains('\\') || straight(f));
        if let Some((_, program)) = self.gone_files.iter().find(|(f, _)| file_in(f)) { if !self.is_here(program) { return Some((Gone::Started(program.clone()), true)); } }
        let g = self.removed.get(&name.whole)?;
        let called = match g { Gone::Steam(all) => all.clone(), Gone::Started(one) => vec![one.clone()] };
        (!called.iter().any(|n| self.is_here(n))).then(|| (g.clone(), false))
    }
    fn is_here(&self, title: &str) -> bool { let n = Name::new(title); self.names.fit(&n) == Fit::Same || self.inner.contains(&n.whole) }
}
fn stem(path: &str) -> String { let file = path.rsplit('\\').next().unwrap_or(path); file.get(..file.len().saturating_sub(4)).filter(|_| file.to_lowercase().ends_with(".exe")).unwrap_or(file).to_string() }

// ---- Which folders are left behind ----

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind { Data, Program, Game, Saves }
/// A folder that nothing installed owns. `gone` when a record says that its program was removed; without it that is only likely.
#[derive(Clone, Debug, PartialEq)]
pub struct Left { pub path: PathBuf, pub name: String, pub kind: Kind, pub gone: bool, pub shop: &'static str, pub why: Vec<String> }

/// The folders in a folder, without links, and without those that are hidden from people.
fn folders(at: &Path) -> Vec<(String, PathBuf)> {
    let mut all: Vec<_> = std::fs::read_dir(at).into_iter().flatten().flatten().filter_map(|e| {
        let m = e.metadata().ok()?;
        (m.is_dir() && m.file_attributes() & (0x400 | 6) == 0).then(|| (e.file_name().to_string_lossy().into_owned(), e.path()))
    }).collect();
    all.sort();
    all
}
/// Names that are never offered, however little is known about them.
fn never(name: &str, n: &Name, person: &str) -> bool {
    let whole = |list: &[&str]| list.contains(&n.whole.as_str());
    name.starts_with(['.', '{', '$', '_', '~']) || n.tells.is_empty() || whole(SYSTEM) || whole(PRIVATE) || whole(MAKES_PROGRAMS) || name.eq_ignore_ascii_case(person)
        || name.len() >= 16 && name.chars().all(|c| c.is_ascii_hexdigit() || "-{}_".contains(c))
}
/// Names with such a word in them. "Atomic Heart" is a game and not a wallet, but only a record of the game can tell.
fn delicate(n: &Name) -> bool { n.has(SYSTEM) || n.has(PRIVATE) || n.has(MAKES_PROGRAMS) }

fn because(g: Option<&Gone>, kind: Kind) -> String {
    let it = if kind == Kind::Program { "It was the folder of" } else { "It belongs to" };
    match g {
        Some(Gone::Steam(names)) if names.len() == 1 => format!("{it} {}, and Steam says that this game is not installed", names[0]),
        Some(Gone::Steam(names)) if names.is_empty() => "Steam says that the game it belongs to is not installed".into(),
        Some(Gone::Steam(names)) => format!("{it} {} or another game, and Steam says that they are not installed", names[0]),
        Some(Gone::Started(name)) => format!("{it} {name}, and that program is no longer where it was"),
        None => "No installed program has this name".into(),
    }
}

struct Inside { title: String, path: PathBuf, owner: Fit, gone: Option<Gone>, private: bool }

/// Every folder that seems to be left behind, by name and place alone.
pub fn find(facts: &Facts, roots: &Roots) -> Vec<Left> {
    if facts.programs.is_empty() { return Vec::new(); } // Windows did not tell, and then everything would look left behind
    let known = Known::new(facts, roots);
    let person = roots.home.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut found: Vec<Left> = Vec::new();
    let data = [(&roots.local, Kind::Data), (&roots.roaming, Kind::Data), (&roots.low, Kind::Data), (&roots.data, Kind::Data)].map(|(p, k)| (p.clone(), k));
    let saves = [(roots.documents.join("My Games"), Kind::Saves), (roots.saved.clone(), Kind::Saves)];
    let programs = roots.programs.iter().map(|p| (p.clone(), Kind::Program));
    let shelves: Vec<String> = roots.shelves.iter().map(|s| low(s)).collect();
    let all_roots = roots.all();
    for (root, kind) in data.into_iter().chain(saves).chain(programs).filter(|(p, _)| p.is_absolute()) {
        for (title, path) in folders(&root) {
            let (n, lower) = (Name::new(&title), low(&path));
            if never(&title, &n, &person) || all_roots.iter().any(|r| within(r, &lower)) || shelves.iter().any(|s| within(s, &lower)) { continue; }
            let (owner, gone) = (known.owner(&lower, &n), known.gone(&lower, &n));
            if gone.is_none() && delicate(&n) { continue; }
            let inside: Vec<Inside> = folders(&path).into_iter().filter_map(|(title, path)| {
                let (n, lower) = (Name::new(&title), low(&path));
                if n.tells.is_empty() { return None; }
                let gone_here = known.gone(&lower, &n).map(|(g, _)| g);
                if gone_here.is_none() && gone.as_ref().map_or(owner != Fit::No, |(_, exact)| *exact) { return None; } // it would not be offered on its own
                let (owner, gone) = (known.owner(&lower, &n), gone_here);
                let private = gone.is_none() && n.has(PRIVATE);
                let gone = gone.filter(|_| !never(&title, &n, &person));
                Some(Inside { title, path, owner, gone, private })
            }).collect();
            let shared = known.used_at(&lower) || inside.iter().any(|i| i.owner == Fit::Same);
            let single = |t: &str| format!("{title}\\{t}");
            let left = |name: String, path: PathBuf, gone: bool, why: Vec<String>| Left { name, path, kind, gone, shop: "", why };
            match gone {
                Some((g, exact)) if owner != Fit::Same && !known.used_at(&lower) && (exact || !shared) => found.push(left(title.clone(), path, true, vec![because(Some(&g), kind)])),
                // A maker's folder in which every game is gone, or one that nothing is known about.
                None if owner == Fit::No && !shared && !inside.iter().any(|i| i.private) && (inside.iter().all(|i| i.gone.is_some()) || inside.iter().all(|i| i.gone.is_none())) => {
                    let all_gone = !inside.is_empty() && inside.iter().all(|i| i.gone.is_some());
                    let mut why: Vec<String> = if all_gone { inside.iter().map(|i| because(i.gone.as_ref(), kind)).collect() } else { vec![because(None, kind)] };
                    why.dedup();
                    if why.len() > 3 { let more = why.len() - 2; why.truncate(2); why.push(format!("The same goes for {more} more in this folder")); }
                    let name = match inside.as_slice() { [one] if root == roots.low => single(&one.title), _ => title.clone() };
                    found.push(left(name, path, all_gone, why));
                }
                _ => for i in inside { if let (Some(g), true) = (&i.gone, i.owner != Fit::Same) { found.push(left(single(&i.title), i.path, true, vec![because(Some(g), kind)])); } },
            }
        }
    }
    for shelf in roots.shelves.iter().filter(|s| s.components().count() > 2 && !roots.programs.contains(s)) {
        let shop = shop_of(shelf, &facts.games);
        for (title, path) in folders(shelf) {
            let (n, lower) = (Name::new(&title), low(&path));
            const NO_GAME: [&str; 8] = ["launcher", "directxredist", "engine", "redist", "installers", "commonredist", "cache", "downloads"];
            if title.starts_with(['.', '$', '_']) || title.starts_with("UE_") || NO_GAME.contains(&n.whole.as_str()) || known.used_at(&lower) || known.homeless.iter().any(|h| fit(&n, h) == Fit::Same) { continue; }
            let shop = crate::shops::made_by(&path).map_or(shop, |s| called(s).unwrap_or(s));
            let (who, start) = match shop { "" => ("The shop it came from".to_string(), "that shop".to_string()), "Epic Games" => ("The Epic Games Launcher".into(), "the launcher".into()), s => (s.to_string(), s.to_string()) };
            found.push(Left { name: title, path, kind: Kind::Game, gone: false, shop, why: vec![format!("{who} does not know this game"), format!("It may still work: {start} loses its list when it is installed again. Look there first")] });
        }
    }
    // One line for each place: the outer folder says it all.
    found.sort_by_key(|l| low(&l.path).len());
    let mut taken: Vec<String> = Vec::new();
    found.retain(|l| { let p = low(&l.path); let new = !taken.iter().any(|t| within(&p, t)); if new { taken.push(p); } new });
    found
}
/// What the program of a shop is called.
fn called(shop: &str) -> Option<&'static str> {
    const SHOPS: [(&str, &str); 7] = [("epic", "Epic Games"), ("ubisoft", "Ubisoft Connect"), ("ea", "EA app"), ("origin", "EA app"), ("battlenet", "Battle.net"), ("gog", "GOG Galaxy"), ("riot", "Riot Client")];
    let n = Name::new(shop);
    SHOPS.iter().find(|(word, _)| n.has(&[word])).map(|(_, shop)| *shop)
}
/// The shop whose games lie on a shelf, by the games it has there, else by the name of the shelf.
fn shop_of(shelf: &Path, games: &[(String, String, PathBuf)]) -> &'static str {
    let there: Vec<&str> = games.iter().filter(|(.., folder)| folder.parent().is_some_and(|p| low(p) == low(shelf))).map(|(shop, ..)| shop.as_str()).collect();
    let text = there.first().map_or_else(|| shelf.to_string_lossy().into_owned(), |s| s.to_string());
    called(&text).unwrap_or("")
}

// ---- What Steam knows about games that are not installed ----

/// Reads Steam's own list of games. It says for each where it saves, also long after the game was removed, so that a folder with the
/// name a game had while it was made can be told from one of a program nobody knows. Empty when it looks in any way different.
/// The layout: https://github.com/SteamDatabase/SteamAppInfo
pub fn steam_apps(list: &Path, installed: &HashSet<String>) -> Vec<App> { std::fs::File::open(list).ok().and_then(|f| read_apps(BufReader::with_capacity(1 << 16, f), installed)).unwrap_or_default() }
fn read_apps(mut f: impl Read + Seek, installed: &HashSet<String>) -> Option<Vec<App>> {
    const WITH_WORDS: u32 = 0x0756_4429; // the names of fields are in one table at the end
    const OLDER: u32 = 0x0756_4428;
    let long = f.seek(SeekFrom::End(0)).ok()?;
    f.seek(SeekFrom::Start(0)).ok()?;
    let magic = number(&mut f)?;
    if magic != WITH_WORDS && magic != OLDER { return None; }
    number(&mut f)?;
    let mut keys = Vec::new();
    if magic == WITH_WORDS {
        let at = number(&mut f)? as u64 | (number(&mut f)? as u64) << 32;
        let start = f.stream_position().ok()?;
        if at >= long || long - at > 64 << 20 { return None; }
        f.seek(SeekFrom::Start(at)).ok()?;
        let count = number(&mut f)? as usize;
        let mut table = Vec::new();
        f.read_to_end(&mut table).ok()?;
        keys = table.split(|b| *b == 0).take(count).map(|k| String::from_utf8_lossy(k).to_lowercase()).collect();
        f.seek(SeekFrom::Start(start)).ok()?;
    }
    let mut all = Vec::new();
    let mut one = Vec::new();
    loop {
        let id = number(&mut f)?;
        if id == 0 { return Some(all); }
        let size = number(&mut f)? as usize;
        if !(60..=32 << 20).contains(&size) { return None; }
        one.resize(size, 0);
        f.read_exact(&mut one).ok()?;
        let mut app = App { id: id.to_string(), here: installed.contains(&id.to_string()), ..App::default() };
        let mut kind = String::new();
        let mut save: BTreeMap<String, (String, String)> = BTreeMap::new();
        let read = fields(&one[60..], &keys, &mut |path, value| match path {
            [a, b, c] if a == "appinfo" && b == "common" => match c.as_str() { "name" => app.name = value.into(), "type" => kind = value.to_lowercase(), _ => {} },
            [a, b, c] if a == "appinfo" && b == "config" && c == "installdir" => app.folder = value.into(),
            [a, b, c] if a == "appinfo" && b == "extended" && (c == "developer" || c == "publisher") => app.makers.push(value.into()),
            [a, b, c, n, d] if a == "appinfo" && b == "ufs" && c == "savefiles" => match d.as_str() { "root" => save.entry(n.clone()).or_default().0 = value.into(), "path" => save.entry(n.clone()).or_default().1 = value.into(), _ => {} },
            _ => {}
        });
        // One entry that cannot be read is no reason to give up the others: each says how long it is.
        if read.is_none() || !app.here && !["game", "demo", "beta", "application", "tool", ""].contains(&kind.as_str()) { continue; }
        app.saves = save.into_values().filter(|(root, path)| !root.is_empty() && !path.is_empty()).collect();
        if !app.name.is_empty() { all.push(app); }
    }
}
fn number(f: &mut impl Read) -> Option<u32> { let mut b = [0; 4]; f.read_exact(&mut b).ok()?; Some(u32::from_le_bytes(b)) }
/// Goes through fields within fields, and tells of each text with the names that lead to it. None when it is cut off or of a kind nobody knows.
fn fields(data: &[u8], keys: &[String], tell: &mut dyn FnMut(&[String], &str)) -> Option<()> {
    let mut path: Vec<String> = Vec::new();
    let mut at = 0;
    let until_zero = |at: &mut usize| -> Option<String> { let end = data.get(*at..)?.iter().position(|b| *b == 0)?; let t = String::from_utf8_lossy(&data[*at..*at + end]).into_owned(); *at += end + 1; Some(t) };
    loop {
        let kind = *data.get(at)?;
        at += 1;
        if kind == 8 { if path.pop().is_none() { return Some(()); } continue; }
        let key = if keys.is_empty() { until_zero(&mut at)?.to_lowercase() } else { let n = u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?); at += 4; keys.get(n as usize)?.clone() };
        match kind {
            0 => { path.push(key); if path.len() > 40 { return None; } }
            1 => { let text = until_zero(&mut at)?; path.push(key); tell(&path, &text); path.pop(); }
            2 | 3 | 4 | 6 => { let n = i32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?); at += 4; path.push(key); tell(&path, &n.to_string()); path.pop(); }
            7 | 10 => { data.get(at..at + 8)?; at += 8; }
            _ => return None,
        }
    }
}

// ---- Folders that programs fill again ----

/// Folders whose content a program makes or downloads again. Only those of the `paths` that were not used for `days` are offered.
#[derive(Clone, Debug, PartialEq)]
pub struct Cache { pub key: String, pub name: String, pub paths: Vec<PathBuf>, pub days: u64, pub suggest: Suggest, pub why: Vec<String>, pub user: User }
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Suggest { /** Nothing reads it any more, however old the newest file is. */ Waste, /** Fine after a long time without use. */ Unused, /** It costs too much time to make again. */ Never }
/// Who must be closed first: programs by the name of their file, and folders in which Chromium keeps a `lockfile` while it is open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct User { pub called: String, pub programs: Vec<String>, pub locks: Vec<PathBuf> }
impl User {
    /// Whether that program is open, by the files of everything that runs.
    pub fn open(&self, running: &[PathBuf]) -> bool {
        let stems = || running.iter().map(|r| r.file_stem().unwrap_or_default().to_string_lossy().to_lowercase());
        self.locks.iter().any(|l| std::fs::symlink_metadata(l.join("lockfile")).is_ok()) || stems().any(|s| self.programs.contains(&s))
            || !self.called.is_empty() && { let n = Name::new(&self.called); stems().any(|s| fit(&n, &Name::new(&s)) == Fit::Same) }
    }
}

#[derive(Clone, Copy)]
enum At { Local, Roaming, Low, Data, Drive }
use At::*;
/// `parts` offers what is in the folder one by one and leaves the folder itself, because its owner does not make it again or not with the same rights.
struct Row { name: &'static str, at: &'static [(At, &'static str)], parts: bool, days: u64, suggest: Suggest, safe: &'static str, cost: &'static str, called: &'static str, programs: &'static [&'static str] }
const AGAIN: &str = "It is downloaded again when it is needed";
const FILLED_AGAIN: &[Row] = &[
    // Makers of drivers and support pages of games name these folders. https://support.gaijin.net/hc/en-us/articles/30268449678994
    Row { name: "Shaders of games, kept by the graphics driver", parts: true, days: 60, suggest: Suggest::Unused, called: "", programs: &[], safe: "The driver makes them again by itself", cost: "Games not played lately may load slower, and stutter a little, the first time",
        at: &[(Local, "NVIDIA\\DXCache"), (Local, "NVIDIA\\GLCache"), (Low, "NVIDIA\\PerDriverVersion\\DXCache"), (Roaming, "NVIDIA\\ComputeCache"), (Local, "AMD\\DxCache"), (Local, "AMD\\DxcCache"), (Local, "AMD\\DX9Cache"), (Local, "AMD\\OglCache"), (Local, "AMD\\VkCache"), (Low, "Intel\\ShaderCache")] },
    // Windows' own cleaning empties it too. https://microsoft.github.io/DirectX-Specs/d3d/ShaderCache.html
    Row { name: "Shaders of games, kept by Windows", parts: true, days: 60, suggest: Suggest::Unused, called: "", programs: &[], safe: "Windows makes them again by itself", cost: "Games not played lately may load slower the first time", at: &[(Local, "D3DSCache")] },
    // Where electron-updater puts what it downloads. https://www.electron.build/auto-update
    Row { name: "Updates that were downloaded and installed", parts: false, days: 30, suggest: Suggest::Waste, called: "", programs: &[], safe: "The programs have installed them already", cost: "Their next update may download a little more", at: &[(Local, "*-updater")] },
    Row { name: "Crash reports of games", parts: false, days: 30, suggest: Suggest::Waste, called: "", programs: &[], safe: "Only the maker of a game can use them", cost: "Nothing is lost", at: &[(Local, "*\\Saved\\Crashes"), (Local, "*\\*\\Saved\\Crashes")] },
    Row { name: "Crash reports of Windows", parts: true, days: 30, suggest: Suggest::Waste, called: "", programs: &[], safe: "They were made to be sent to Microsoft", cost: "Nothing is lost", at: &[(Local, "Microsoft\\Windows\\WER\\ReportArchive"), (Local, "Microsoft\\Windows\\WER\\ReportQueue")] },
    // The installers of these drivers unpack themselves here and leave it behind.
    Row { name: "Unpacked installers of graphics drivers", parts: true, days: 30, suggest: Suggest::Waste, called: "", programs: &[], safe: "The driver is installed somewhere else", cost: "Nothing is lost", at: &[(Drive, "NVIDIA\\DisplayDriver"), (Drive, "AMD")] },
    // The app keeps each driver twice: as it was downloaded, and unpacked.
    Row { name: "Drivers the NVIDIA app downloaded", parts: true, days: 30, suggest: Suggest::Waste, called: "", programs: &[], safe: "The driver is installed somewhere else", cost: "The NVIDIA app downloads a driver again when it is needed",
        at: &[(Data, "NVIDIA Corporation\\NVIDIA App\\UpdateFramework\\ota-artifacts\\*"), (Data, "NVIDIA Corporation\\NVIDIA App\\UpdateFramework\\ota-artifacts\\*\\post-processing")] },
    // Songs for listening without internet may lie here too, so it is only shown.
    Row { name: "Songs Spotify kept", parts: false, days: 0, suggest: Suggest::Never, called: "Spotify", programs: &["spotify"], safe: "Spotify fills it again when you listen", cost: "Songs you downloaded in Spotify may have to be downloaded again",
        at: &[(Local, "Spotify\\Data"), (Local, "Packages\\SpotifyAB.SpotifyMusic_*\\LocalCache\\Spotify\\Data")] },
    // https://docs.npmjs.com/cli/commands/npm-cache
    Row { name: "Packages npm downloaded", parts: false, days: 0, suggest: Suggest::Unused, called: "npm", programs: &["node"], safe: "npm checks and fills it by itself", cost: AGAIN, at: &[(Local, "npm-cache\\_cacache")] },
    // https://pip.pypa.io/en/stable/topics/caching/
    Row { name: "Packages pip downloaded", parts: false, days: 0, suggest: Suggest::Unused, called: "pip", programs: &["python"], safe: "pip fills it by itself", cost: AGAIN, at: &[(Local, "pip\\Cache")] },
    // Not its folder of packages, which projects use directly. https://learn.microsoft.com/nuget/consume-packages/managing-the-global-packages-and-cache-folders
    Row { name: "Lists NuGet downloaded", parts: false, days: 0, suggest: Suggest::Unused, called: "NuGet", programs: &["devenv", "dotnet"], safe: "NuGet fills it by itself", cost: AGAIN, at: &[(Local, "NuGet\\v3-cache")] },
    Row { name: "Packages Yarn downloaded", parts: false, days: 0, suggest: Suggest::Unused, called: "Yarn", programs: &["node"], safe: "Yarn fills it by itself", cost: AGAIN, at: &[(Local, "Yarn\\Cache")] },
    Row { name: "Parts Go built before", parts: false, days: 0, suggest: Suggest::Unused, called: "Go", programs: &["go"], safe: "Go makes them again by itself", cost: "The next build takes longer", at: &[(Local, "go-build")] },
    Row { name: "Downloads of Electron's builder", parts: false, days: 0, suggest: Suggest::Unused, called: "Electron", programs: &["node"], safe: "It is filled again by itself", cost: AGAIN, at: &[(Local, "electron\\Cache"), (Local, "electron-builder\\Cache")] },
    // https://www.epicgames.com/help/c-35915197/a20673770
    Row { name: "Web pages the Epic Games Launcher kept", parts: false, days: 0, suggest: Suggest::Unused, called: "The Epic Games Launcher", programs: &["epicgameslauncher", "epicwebhelper"], safe: "Epic itself says to delete it when something looks wrong", cost: "The launcher may be slower the first time", at: &[(Local, "EpicGamesLauncher\\Saved\\webcache*")] },
    Row { name: "Web pages Battle.net kept", parts: false, days: 0, suggest: Suggest::Unused, called: "Battle.net", programs: &["battle.net"], safe: "Battle.net loads them again", cost: "It may be slower the first time", at: &[(Local, "Battle.net\\BrowserCaches")] },
    Row { name: "Web pages Firefox kept", parts: false, days: 0, suggest: Suggest::Unused, called: "Firefox", programs: &["firefox"], safe: "Firefox loads them again", cost: "Pages may load slower the first time. Bookmarks, passwords and sign-ins stay", at: &[(Local, "Mozilla\\Firefox\\Profiles\\*\\cache2")] },
    // https://helpx.adobe.com/premiere-pro/using/media-cache.html
    Row { name: "Previews of film and sound for Adobe's programs", parts: false, days: 0, suggest: Suggest::Unused, called: "", programs: &["adobe premiere pro", "afterfx", "adobe media encoder", "adobe audition"], safe: "Adobe's programs make them again from your own files, which stay", cost: "Old projects take longer to open the first time", at: &[(Roaming, "Adobe\\Common\\Media Cache Files")] },
    Row { name: "What Unreal Engine worked out before", parts: false, days: 0, suggest: Suggest::Never, called: "Unreal Engine", programs: &["unrealeditor", "ue4editor"], safe: "Unreal Engine makes it again by itself", cost: "The next time a project opens can take very long", at: &[(Local, "UnrealEngine\\Common\\DerivedDataCache")] },
];

/// Folders that a pattern fits. A star stands for any part of one name.
fn fitting(base: &Path, pattern: &str) -> Vec<PathBuf> {
    pattern.split('\\').fold(vec![base.to_path_buf()], |at, part| at.into_iter().flat_map(|p| match part.split_once('*') {
        None => { let one = p.join(part); std::fs::symlink_metadata(&one).ok().filter(|m| m.is_dir() && m.file_attributes() & 0x400 == 0).map(|_| one).into_iter().collect::<Vec<_>>() }
        Some((start, end)) => std::fs::read_dir(&p).into_iter().flatten().flatten().filter(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            name.len() >= start.len() + end.len() && name.starts_with(&start.to_lowercase()) && name.ends_with(&end.to_lowercase()) && e.metadata().is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
        }).map(|e| e.path()).collect(),
    }).collect())
}

/// Everything here that programs fill again. `steam` are the steamapps folders.
pub fn caches(roots: &Roots, steam: &[PathBuf]) -> Vec<Cache> {
    let mut found = Vec::new();
    let line = |name: &str, paths: Vec<PathBuf>, r: &Row| Cache { key: format!("cache-{}", r.name.to_lowercase().replace(' ', "-")), name: name.into(), paths, days: r.days, suggest: r.suggest, why: vec![r.safe.into(), r.cost.into()],
        user: User { called: r.called.into(), programs: r.programs.iter().map(|p| p.to_string()).collect(), locks: Vec::new() } };
    let inside = |folder: &PathBuf| std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    for r in FILLED_AGAIN {
        let mut paths: Vec<PathBuf> = r.at.iter().filter_map(|(at, pattern)| {
            let base = match at { Local => roots.local.clone(), Roaming => roots.roaming.clone(), Low => roots.low.clone(), Data => roots.data.clone(), Drive => roots.windows.parent()?.to_path_buf() };
            base.is_absolute().then(|| fitting(&base, pattern))
        }).flatten().collect();
        if r.parts {
            paths = paths.iter().flat_map(inside).collect();
            let all = paths.clone();
            paths.retain(|p| !all.iter().any(|q| q != p && q.starts_with(p))); // what is offered in parts is not offered whole too
        }
        if !paths.is_empty() { found.push(line(r.name, paths, r)); }
    }
    for library in steam {
        let paths = inside(&library.join("shadercache"));
        if paths.is_empty() { continue; }
        found.push(Cache { key: low(&library.join("shadercache")), name: "Shaders of games, kept by Steam".into(), paths, days: 60, suggest: Suggest::Unused, why: vec!["Steam and the games make them again by themselves".into(), "Games not played lately may load slower the first time".into()],
            user: User { called: "Steam".into(), programs: vec!["steam".into()], locks: Vec::new() } });
    }
    if roots.local.is_absolute() { found.extend(old_roblox(&roots.local.join("Roblox\\Versions"))); }
    // Ubisoft Connect lays each update of itself in a folder with its number.
    if roots.data.is_absolute() { found.extend(old_versions("Ubisoft Connect", &roots.data.join("Ubisoft\\Ubisoft Game Launcher\\patch"), "")); }
    for root in [&roots.local, &roots.roaming].into_iter().filter(|r| r.is_absolute()) {
        for (title, path) in folders(root) {
            if Name::new(&title).has(PRIVATE) || ["packages", "temp", "programs"].contains(&title.to_lowercase().as_str()) || title.starts_with('.') { continue; }
            // Programs with an Update.exe of Squirrel keep their earlier versions beside the newest. https://github.com/Squirrel/Squirrel.Windows
            if path.join("Update.exe").is_file() { found.extend(old_versions(&title, &path, "app-")); }
            found.extend(web_caches(&title, &path));
        }
    }
    found
}

/// The folders of earlier versions of a program: a number after `start`, all but the highest.
fn old_versions(title: &str, path: &Path, start: &str) -> Option<Cache> {
    let mut all: Vec<(Vec<u64>, PathBuf)> = folders(path).into_iter().filter_map(|(name, p)| {
        let number: Option<Vec<u64>> = name.strip_prefix(start)?.split('.').map(|n| n.parse().ok()).collect(); // a beta has words in it, and is left alone
        Some((number?, p))
    }).collect();
    all.sort();
    let (_, newest) = all.pop()?;
    // A newest one without its program was not unpacked to the end.
    if all.is_empty() || !std::fs::read_dir(newest).ok()?.flatten().any(|e| e.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))) { return None; }
    Some(older_ones(title, format!("{}\\{start}", low(path)), all.into_iter().map(|(_, p)| p).collect()))
}
fn older_ones(title: &str, key: String, paths: Vec<PathBuf>) -> Cache {
    Cache { key, name: format!("Older versions of {title}"), paths, days: 30, suggest: Suggest::Waste, why: vec!["A newer version lies beside them and is the one that starts".into(), "Nothing is lost".into()], user: User::default() }
}
/// The names of Roblox' versions tell nothing about their age, and the player and the Studio lie side by side: of each the one that came last stays.
fn old_roblox(path: &Path) -> Option<Cache> {
    let mut old = Vec::new();
    for program in ["RobloxPlayerBeta.exe", "RobloxStudioBeta.exe"] {
        let mut all: Vec<_> = folders(path).into_iter().filter(|(name, p)| name.starts_with("version-") && p.join(program).is_file()).filter_map(|(_, p)| Some((std::fs::metadata(&p).ok()?.created().ok()?, p))).collect();
        all.sort();
        all.pop();
        old.extend(all.into_iter().map(|(_, p)| p));
    }
    (!old.is_empty()).then(|| older_ones("Roblox", low(path), old))
}

/// The name of a folder as a person would say it: "com.maker.thing" by its maker, and without the mark Windows puts behind the name of a store app.
fn spoken(folder: &str) -> String {
    if let ["com" | "net" | "org" | "io", maker, _, ..] = folder.split('.').collect::<Vec<_>>()[..] { let mut rest = maker.chars(); if let Some(first) = rest.next() { return first.to_uppercase().chain(rest).collect(); } }
    match folder.rsplit_once('_') { Some((name, mark)) if !name.is_empty() && mark.len() == 13 && mark.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) => name.into(), _ => folder.into() }
}

/// What programs built on Chromium keep of pages they loaded. Only folders that Chromium itself clears, never sign-ins, settings or what a page saved.
fn web_caches(title: &str, path: &Path) -> Vec<Cache> {
    const CLEARED: [&str; 10] = ["Cache", "Code Cache", "GPUCache", "DawnCache", "DawnGraphiteCache", "DawnWebGPUCache", "GrShaderCache", "GraphiteDawnCache", "ShaderCache", "CachedData"];
    const DEEPER: [&str; 6] = ["user data", "ebwebview", "default", "partitions", "htmlcache", "webview2"];
    let is = |p: &Path| p.join("Cache\\Cache_Data").is_dir() || p.join("Cache\\data_0").is_file() || p.join("Code Cache\\js").is_dir();
    // For each program the folders with a cache in them, and the one that holds the lock.
    let look = |from: &Path| -> (Vec<PathBuf>, Vec<PathBuf>) {
        let (mut paths, mut locks, mut left) = (Vec::new(), vec![from.to_path_buf()], vec![(from.to_path_buf(), 0)]);
        while let Some((at, depth)) = left.pop() {
            if is(&at) { paths.extend(CLEARED.iter().map(|c| at.join(c)).filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0))); locks.extend([Some(at.clone()), at.parent().map(Path::to_path_buf)].into_iter().flatten()); }
            if depth > 3 { continue; }
            let inside_partitions = at.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Partitions"));
            left.extend(folders(&at).into_iter().filter(|(n, _)| { let n = n.to_lowercase(); inside_partitions || DEEPER.contains(&n.as_str()) || n.starts_with("profile ") }).map(|(_, p)| (p, depth + 1)));
        }
        paths.sort();
        paths.dedup();
        locks.sort();
        locks.dedup();
        (paths, locks)
    };
    let one = |owner: String, at: &Path| {
        let (paths, locks) = look(at);
        let name = spoken(&owner);
        (!paths.is_empty()).then(|| Cache { key: format!("{}\\cache", low(at)), paths, days: 0, suggest: Suggest::Unused, why: vec![format!("Pages and pictures {name} loaded before. It loads them again when it needs them"), format!("{name} may be slower the first time. Sign-ins and settings stay")], user: User { called: owner, programs: Vec::new(), locks }, name: format!("Cache of {name}") })
    };
    if let Some(c) = one(title.to_string(), path) { return vec![c]; }
    folders(path).into_iter().filter(|(t, _)| !Name::new(t).has(PRIVATE)).filter_map(|(t, p)| one(if Name::new(&t).has(&[Name::new(title).whole.as_str()]) { t } else { format!("{title} {t}") }, &p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;

    /// A PC of its own in a folder of its own.
    struct Pc { at: PathBuf, roots: Roots, facts: Facts }
    impl Pc {
        fn new(name: &str) -> Pc {
            let at = std::env::temp_dir().join(format!("kbsetup-left-{name}-{}", std::process::id()));
            let dir = |n: &str| { let p = at.join(n); std::fs::create_dir_all(&p).unwrap(); p };
            let roots = Roots { local: dir("local"), roaming: dir("roaming"), low: dir("low"), data: dir("data"), documents: dir("docs"), saved: dir("saved"), home: dir("someone"), windows: dir("windows"), programs: vec![dir("pf")], shelves: vec![dir("shelf\\Epic Games")] };
            let facts = Facts { programs: vec![installed("Nimbus Notes 7.2 (64-bit)", "Tallwood Software GmbH", "")], ..Facts::default() };
            Pc { at, roots, facts }
        }
        fn dir(&self, name: &str) -> PathBuf { let p = self.at.join(name); std::fs::create_dir_all(&p).unwrap(); p }
        fn file(&self, name: &str, text: &[u8]) -> PathBuf { let p = self.at.join(name); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(&p, text).unwrap(); p }
        fn path(&self, name: &str) -> String { self.at.join(name).to_string_lossy().into_owned() }
        /// What is offered, as (place, whether a record says it is gone).
        fn found(&self) -> Vec<(String, bool)> {
            let mut all: Vec<_> = find(&self.facts, &self.roots).into_iter().map(|l| (l.path.strip_prefix(&self.at).unwrap().to_string_lossy().into_owned(), l.gone)).collect();
            all.sort();
            all
        }
    }
    impl Drop for Pc { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.at); } }
    fn installed(name: &str, maker: &str, folder: &str) -> Installed { Installed { name: name.into(), maker: maker.into(), folder: folder.into(), files: Vec::new() } }
    fn game(id: &str, name: &str, place: &str, path: &str, here: bool) -> App { App { id: id.into(), name: name.into(), folder: name.into(), makers: Vec::new(), saves: vec![(place.into(), path.into())], here } }
    fn wanted(all: &[(&str, bool)]) -> Vec<(String, bool)> { all.iter().map(|(p, g)| (p.to_string(), *g)).collect() }

    #[test]
    fn a_likeness_to_something_installed_is_enough_to_leave_a_folder_out() {
        let mut pc = Pc::new("alike");
        for n in ["local\\Nimbus Notes", "local\\nimbus-notes", "roaming\\NimbusNotes", "data\\Nimbus", "local\\Tallwood Software", "roaming\\Tallwood", "local\\Quarkle Painter", "pf\\Quarkle Painter"] { pc.dir(n); }
        assert_eq!(pc.found(), wanted(&[("local\\Quarkle Painter", false), ("pf\\Quarkle Painter", false)]));
        pc.facts.store = vec!["Quarkle Painter".into()];
        assert_eq!(pc.found(), []);
        pc.facts.store.clear();
        pc.facts.shortcuts = vec![("Paint".into(), pc.path("pf\\Quarkle Painter\\bin\\qp.exe"))];
        assert_eq!(pc.found(), [], "a program somebody can start owns the folder it is in, and others with its name");
        pc.facts.shortcuts.clear();
        pc.facts.files = vec![pc.path("local\\Quarkle Painter\\service.exe")];
        assert_eq!(pc.found(), []);
    }

    #[test]
    fn nothing_is_offered_when_windows_does_not_say_what_is_installed() {
        let mut pc = Pc::new("silent");
        pc.dir("local\\Quarkle Painter");
        pc.facts.programs.clear();
        assert_eq!(pc.found(), []);
    }

    #[test]
    fn passwords_windows_and_tools_are_never_offered() {
        let mut pc = Pc::new("never");
        let names = ["Bitwarden", "KeePassXC", "Exodus", "Electrum", "Microsoft", "Windows", "Packages", "CrashDumps", "npm-cache", "GitHub", ".secret", "{0F214137-A0C1-4B7E-8C46-7F2E4A5B6C7D}", "$Recycle.Bin", "someone", "0f214137a0c14b7e8c46"];
        for n in names { for root in ["local", "roaming", "data", "pf"] { pc.dir(&format!("{root}\\{n}")); } }
        assert_eq!(pc.found(), []);
        // Not even with a record that the program was removed: what is in the folder can be all there is.
        pc.facts.gone = names[..4].iter().map(|n| (pc.path(&format!("pf\\{n}\\{n}.exe")), n.to_string(), String::new())).collect();
        assert_eq!(pc.found(), []);
    }

    #[test]
    fn a_maker_with_a_wallet_inside_is_left_alone() {
        let pc = Pc::new("wallet");
        pc.dir("roaming\\Quarkle\\Painter");
        pc.dir("roaming\\Quarkle\\Bitwarden");
        assert_eq!(pc.found(), []);
    }

    #[test]
    fn only_a_record_of_the_program_says_that_it_is_gone() {
        let mut pc = Pc::new("record");
        pc.dir("low\\Farfield\\Moth Lantern");
        pc.dir("roaming\\Quarkle Painter");
        assert_eq!(pc.found(), wanted(&[("low\\Farfield", false), ("roaming\\Quarkle Painter", false)]));
        pc.facts.steam = vec![game("10", "Moth Lantern", "WinAppDataLocalLow", "Farfield/Moth Lantern/{64BitSteamID}", false)];
        pc.facts.gone = vec![(pc.path("pf\\Quarkle Painter\\qp.exe"), "Quarkle Painter".into(), String::new())];
        assert!(pc.found().iter().all(|(_, gone)| *gone), "{:?}", pc.found());
        assert_eq!(pc.found().len(), 2);
        let why = find(&pc.facts, &pc.roots).iter().map(|l| l.why.join(" ")).collect::<String>();
        assert!(why.contains("Steam says that this game is not installed") && why.contains("that program is no longer where it was"), "{why}");
        // The same game from another shop still saves there.
        pc.facts.games = vec![("Epic Games".into(), "Moth Lantern".into(), pc.dir("shelf\\Epic Games\\MothLantern"))];
        assert_eq!(pc.found(), wanted(&[("roaming\\Quarkle Painter", true)]));
    }

    #[test]
    fn an_installer_that_is_gone_says_nothing_about_its_program() {
        let mut pc = Pc::new("installer");
        pc.dir("local\\Quarkle Painter");
        pc.facts.gone = vec![(pc.path("local\\Temp\\Quarkle Painter\\qp.exe"), "Quarkle Painter".into(), String::new()), (pc.path("pf\\Quarkle Painter\\unins000.exe"), "Quarkle Painter Uninstall".into(), String::new())];
        assert_eq!(pc.found(), wanted(&[("local\\Quarkle Painter", false)]));
    }

    #[test]
    fn one_removed_game_does_not_take_the_others_of_its_maker_along() {
        let mut pc = Pc::new("shared");
        for n in ["Moth Lantern", "Paper Harbour"] { pc.dir(&format!("low\\Farfield\\{n}")); }
        let games = |second: bool| vec![game("10", "Moth Lantern", "WinAppDataLocalLow", "Farfield/Moth Lantern", false), game("11", "Paper Harbour", "WinAppDataLocalLow", "Farfield/Paper Harbour", second)];
        pc.facts.steam = games(true);
        assert_eq!(pc.found(), wanted(&[("low\\Farfield\\Moth Lantern", true)]));
        pc.facts.steam = games(false);
        assert_eq!(pc.found(), wanted(&[("low\\Farfield", true)]));
        pc.dir("low\\Farfield\\Something Else");
        assert_eq!(pc.found(), wanted(&[("low\\Farfield\\Moth Lantern", true), ("low\\Farfield\\Paper Harbour", true)]), "what nobody knows stays");
    }

    #[test]
    fn a_save_outside_its_folder_leads_nowhere() {
        let mut pc = Pc::new("outside");
        pc.dir("docs\\Letters");
        pc.dir("local\\Quarkle Painter");
        pc.facts.steam = vec![game("10", "Moth Lantern", "WinMyDocuments", "../local/Quarkle Painter", false), game("11", "Paper Harbour", "WinMyDocuments", "", false), game("12", "Tin Orchard", "WinMyDocuments", "Letters", false)];
        assert_eq!(pc.found(), wanted(&[("local\\Quarkle Painter", false)]), "and nothing in Documents beside My Games is looked at");
    }

    #[test]
    fn a_game_no_shop_knows_is_shown_with_a_doubt() {
        let mut pc = Pc::new("shelf");
        pc.dir("shelf\\Epic Games\\MothLantern\\.egstore");
        pc.dir("shelf\\Epic Games\\Launcher");
        let here = pc.dir("shelf\\Epic Games\\PaperHarbour");
        pc.facts.games = vec![("Epic Games".into(), "Paper Harbour".into(), here)];
        pc.facts.claimed = vec![pc.dir("shelf\\Epic Games\\Half Downloaded")];
        let found = find(&pc.facts, &pc.roots);
        assert_eq!(found.iter().map(|l| (l.name.as_str(), l.kind, l.gone, l.shop)).collect::<Vec<_>>(), [("MothLantern", Kind::Game, false, "Epic Games")]);
        assert!(found[0].why.iter().any(|w| w.contains("It may still work")));
    }

    #[test]
    fn a_link_to_another_folder_is_never_followed_or_offered() {
        let pc = Pc::new("link");
        let real = pc.dir("elsewhere\\Precious");
        let link = |at: &str| assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J", &pc.path(at), &real.to_string_lossy()]).creation_flags(0x0800_0000).output().unwrap().status.success());
        link("local\\Quarkle Painter");
        pc.dir("local\\Dusty Tool");
        link("local\\Dusty Tool\\Cache");
        assert_eq!(pc.found(), wanted(&[("local\\Dusty Tool", false)]));
        pc.dir("elsewhere\\Precious\\Cache_Data");
        assert_eq!(caches(&pc.roots, &[]), []);
        pc.dir("local\\pip");
        link("local\\pip\\Cache");
        assert_eq!(caches(&pc.roots, &[]), []);
    }

    #[test]
    fn only_what_a_program_makes_again_counts_as_a_cache() {
        let pc = Pc::new("caches");
        for n in ["Cache\\Cache_Data", "Code Cache\\js", "GPUCache", "Local Storage\\leveldb", "IndexedDB", "Network", "Session Storage", "databases"] { pc.dir(&format!("roaming\\Quarkle\\{n}")); }
        pc.dir("roaming\\Bitwarden\\Cache\\Cache_Data");
        let found = caches(&pc.roots, &[]);
        let paths: Vec<_> = found.iter().flat_map(|c| &c.paths).map(|p| p.strip_prefix(&pc.at).unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(paths, ["roaming\\Quarkle\\Cache", "roaming\\Quarkle\\Code Cache", "roaming\\Quarkle\\GPUCache"]);
        assert!(!found[0].user.open(&[]) && found[0].user.open(&["C:\\x\\Quarkle.exe".into()]));
        pc.file("roaming\\Quarkle\\lockfile", b"");
        assert!(found[0].user.open(&[]), "Chromium says itself that it is open");
    }

    #[test]
    fn a_folder_is_called_what_a_person_would_say() {
        assert_eq!(["com.quarkle.painter", "Quarkle_8wekyb3d8bbwe", "Quarkle_Painter", "com.", "com..x", "com.øre.x", "Quarkle 2.1.0"].map(spoken), ["Quarkle", "Quarkle", "Quarkle_Painter", "com.", "com..x", "Øre", "Quarkle 2.1.0"]);
    }

    #[test]
    fn the_newest_version_of_a_program_always_stays() {
        let pc = Pc::new("versions");
        pc.file("local\\Quarkle\\Update.exe", b"");
        for v in ["app-1.9.0", "app-1.10.0", "app-1.10.1-beta"] { pc.dir(&format!("local\\Quarkle\\{v}")); }
        pc.file("local\\Quarkle\\app-1.9.0\\Quarkle.exe", b"");
        assert_eq!(caches(&pc.roots, &[]), [], "the newest is not whole yet");
        pc.file("local\\Quarkle\\app-1.10.0\\Quarkle.exe", b"");
        assert_eq!(caches(&pc.roots, &[]).into_iter().flat_map(|c| c.paths).collect::<Vec<_>>(), [pc.at.join("local\\Quarkle\\app-1.9.0")]);
    }

    #[test]
    fn old_versions_of_roblox_and_ubisoft_are_found_and_the_last_ones_stay() {
        let pc = Pc::new("older");
        for (v, program) in [("version-ff", "RobloxPlayerBeta.exe"), ("version-aa", "RobloxStudioBeta.exe"), ("version-cc", "RobloxPlayerBeta.exe"), ("version-bb", "RobloxPlayerBeta.exe")] {
            pc.file(&format!("local\\Roblox\\Versions\\{v}\\{program}"), b"");
            std::thread::sleep(std::time::Duration::from_millis(20)); // longer than a tick of Windows' clock, or two are equally new
        }
        pc.dir("local\\Roblox\\Versions\\version-dd"); // nobody knows what this one is
        for n in ["998", "1002", "1001"] { pc.file(&format!("data\\Ubisoft\\Ubisoft Game Launcher\\patch\\{n}\\upc.exe"), b""); }
        pc.dir("data\\Ubisoft\\Ubisoft Game Launcher\\patch\\notes");
        let mut found: Vec<_> = caches(&pc.roots, &[]).into_iter().flat_map(|c| c.paths).map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        found.sort();
        assert_eq!(found, ["1001", "998", "version-cc", "version-ff"]);
    }

    #[test]
    fn drivers_of_nvidia_are_offered_one_by_one_and_never_twice() {
        let pc = Pc::new("drivers");
        let at = "data\\NVIDIA Corporation\\NVIDIA App\\UpdateFramework\\ota-artifacts";
        for n in ["grd\\one\\driver.exe", "grd\\post-processing\\one\\setup.exe", "grd\\post-processing\\two\\setup.exe"] { pc.file(&format!("{at}\\{n}"), b""); }
        pc.file("data\\NVIDIA Corporation\\Drs\\settings.bin", b"");
        let mut found: Vec<_> = caches(&pc.roots, &[]).into_iter().flat_map(|c| c.paths).collect();
        found.sort();
        assert_eq!(found, ["grd\\one", "grd\\post-processing\\one", "grd\\post-processing\\two"].map(|n| pc.at.join(at).join(n)));
    }

    #[test]
    fn steams_list_is_read_and_a_damaged_one_does_no_harm() {
        let text = |k: &str, v: &str| [&[1u8][..], k.as_bytes(), &[0], v.as_bytes(), &[0]].concat();
        let map = |k: &str, inside: &[Vec<u8>]| [&[0u8][..], k.as_bytes(), &[0], &inside.concat(), &[8]].concat();
        let game = |id: u32, name: &str| {
            let about = [map("appinfo", &[map("common", &[text("name", name), text("type", "Game")]), map("config", &[text("installdir", name)]), map("extended", &[text("developer", "Farfield")]),
                map("ufs", &[map("savefiles", &[map("0", &[text("root", "WinAppDataLocalLow"), text("path", "Farfield/{64BitSteamID}")])])])]), vec![8]].concat();
            [&id.to_le_bytes()[..], &(60 + about.len() as u32).to_le_bytes(), &[0; 60], &about].concat()
        };
        let whole = [&0x0756_4428u32.to_le_bytes()[..], &1u32.to_le_bytes(), &game(10, "Moth Lantern"), &game(11, "Paper Harbour"), &0u32.to_le_bytes()].concat();
        let here = HashSet::from(["11".to_string()]);
        let read = |data: &[u8]| read_apps(std::io::Cursor::new(data), &here).unwrap_or_default();
        let all = read(&whole);
        assert_eq!(all.iter().map(|a| (a.name.as_str(), a.here, a.makers.len())).collect::<Vec<_>>(), [("Moth Lantern", false, 1), ("Paper Harbour", true, 1)]);
        assert_eq!(all[0].saves, [("WinAppDataLocalLow".to_string(), "Farfield/{64BitSteamID}".to_string())]);
        for end in 0..whole.len() { assert!(read(&whole[..end]).is_empty(), "cut off after {end}"); }
        for at in 0..whole.len() { for with in [0u8, 1, 8, 0xFF] { let mut bad = whole.clone(); bad[at] = with; read(&bad); } }
        assert!(steam_apps(Path::new("C:\\not here\\appinfo.vdf"), &here).is_empty());
    }
}
