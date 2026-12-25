//! New versions, for a copy that was installed with setup.ps1. tools\release.ps1 makes them and signs them with a key that only
//! its maker has, so a version from anyone else is refused, wherever it comes from.
use crate::util::{from_base64, lock, sleep, spawn, text, Res};
use crate::{app::app, web};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub(crate) const KEY: &[u8] = include_bytes!("../update-key.public");
const PLACE: &str = include_str!("../update-url.txt"); // the web folder with update.json and KB.Setup.zip. Empty: no updates
const EVERY: u64 = 6 * 3600 * 1000;
const SOON: u64 = 5 * 60 * 1000;
const LARGEST: usize = 60_000_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Offer { pub version: String, notes: String, size: usize, sha256: String }

#[derive(Default)]
pub struct Updates { offer: Mutex<Option<Offer>>, error: Mutex<Option<String>>, busy: Mutex<bool> }

fn numbers(version: &str) -> Option<Vec<u32>> {
    let n: Vec<u32> = version.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    (n.len() == 3).then_some(n)
}

/// Whether the maker of KB.Setup signed these words.
pub(crate) fn genuine(words: &[u8], signature: &[u8], key: &[u8]) -> bool {
    use windows::Win32::Security::Cryptography::*;
    let mut handle = BCRYPT_KEY_HANDLE::default();
    unsafe {
        if BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, BCRYPT_ECCPUBLIC_BLOB, &mut handle, key, 0).is_err() { return false; }
        let ok = BCryptVerifySignature(handle, None, &Sha256::digest(words), signature, BCRYPT_FLAGS(0)).is_ok();
        let _ = BCryptDestroyKey(handle);
        ok
    }
}

/// Reads update.json: {"signed": "<json with version, notes, size and sha256>", "signature": "<base64>"}.
fn read_offer(file: &[u8], key: &[u8]) -> Res<Offer> {
    let outer: Value = serde_json::from_slice(file).map_err(|_| "The update information cannot be read")?;
    let signed = outer["signed"].as_str().unwrap_or("");
    if !genuine(signed.as_bytes(), &from_base64(outer["signature"].as_str().unwrap_or("")), key) { return Err("The update is not signed by the maker of KB.Setup, so it was refused".into()); }
    let v: Value = serde_json::from_str(signed).map_err(text)?;
    let words = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let offer = Offer { version: words("version"), notes: words("notes"), size: v["size"].as_u64().unwrap_or(0) as usize, sha256: words("sha256") };
    if numbers(&offer.version).is_none() || offer.size == 0 || offer.size > LARGEST { return Err("The update information is not complete".into()); }
    Ok(offer)
}

pub(crate) fn place() -> String { std::env::var("KBSETUP_UPDATES").unwrap_or_else(|_| PLACE.trim().into()) } // another place is for testing. The signature counts there too

impl Updates {
    /// Only an installed copy updates itself, not the folder KB.Setup is made in.
    fn possible() -> bool { !place().is_empty() && app().root.join("setup.ps1").exists() }

    pub fn snapshot(&self) -> Value {
        let offer = lock(&self.offer).clone();
        json!({ "version": VERSION, "possible": Self::possible(), "new": offer.as_ref().map(|o| &o.version), "notes": offer.as_ref().map(|o| &o.notes),
            "busy": *lock(&self.busy), "error": *lock(&self.error) })
    }

    pub fn look(&self) -> Res<()> {
        if !Self::possible() { return Err("This copy does not update itself".into()); }
        let offer = read_offer(&web::download(&format!("{}update.json", place()), 100_000)?, KEY)?;
        *lock(&self.offer) = (numbers(&offer.version) > numbers(VERSION)).then_some(offer);
        Ok(())
    }

    /// Looks by itself now and then. Being offline is nothing to complain about.
    pub fn run(&self) {
        if !Self::possible() { return; }
        if let Some(why) = failed(&app().root) { *lock(&self.error) = Some(why); }
        sleep(5000);
        loop {
            let looked = self.look();
            if let Err(e) = &looked { eprintln!("Updates: {e}"); }
            sleep(if looked.is_ok() { EVERY } else { SOON }); // Wi-Fi is often not ready right after signing in
        }
    }

    /// Fetches the new version and hands over to its setup.ps1, which stops this program, puts the files in place and starts it again.
    pub fn install(&self) -> Res<()> {
        {
            let mut busy = lock(&self.busy);
            if *busy { return Err("The update is already running".into()); }
            *busy = true;
        }
        *lock(&self.error) = None;
        let done = self.fetch_and_start();
        if let Err(e) = &done { *lock(&self.busy) = false; *lock(&self.error) = Some(e.clone()); }
        done
    }

    fn fetch_and_start(&self) -> Res<()> {
        self.look()?; // a newer one may have come since
        let offer = lock(&self.offer).clone().ok_or("This is the newest version")?;
        let zip = web::download(&format!("{}KB.Setup.zip", place()), LARGEST)?;
        check(&zip, &offer)?;
        let folder = app().root.join("update");
        if folder.exists() { std::fs::remove_dir_all(&folder).map_err(text)?; }
        std::fs::create_dir_all(&folder).map_err(text)?;
        std::fs::write(folder.join("new.zip"), &zip).map_err(text)?;
        let system = std::path::PathBuf::from(std::env::var("SystemRoot").map_err(text)?).join("System32");
        let unpacked = hidden(&system.join("tar.exe"), &folder).args(["-xf", "new.zip"]).status().map_err(text)?;
        let setup = folder.join("KB.Setup\\app\\setup.ps1");
        if !unpacked.success() || !setup.exists() { return Err("The update could not be unpacked".into()); }
        hidden(&system.join("WindowsPowerShell\\v1.0\\powershell.exe"), &app().root).args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(setup)
            .arg("-Target").arg(&app().root).args(["-Port", &app().port.to_string(), "-Update", &offer.version]).spawn().map_err(text)
            .map(|setup| { spawn(move || app().updates.wait_for(setup, &app().root)); })
    }

    /// setup.ps1 stops this program before it replaces anything. So when it has ended and this program still runs, nothing came of the update.
    fn wait_for(&self, mut setup: Child, root: &Path) {
        let _ = setup.wait();
        *lock(&self.error) = Some(failed(root).unwrap_or_else(|| "The update could not start. A virus scanner or a rule on this PC may have stopped it".into()));
        *lock(&self.busy) = false;
    }
}

/// Left behind by setup.ps1 when it had to put the old version back.
fn failed(root: &Path) -> Option<String> {
    let file = root.join("update\\error.txt");
    let why = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    Some(format!("The update did not work, so the old version is back. {}", why.trim_start_matches('\u{feff}').trim()))
}

fn check(zip: &[u8], offer: &Offer) -> Res<()> {
    let sum: String = Sha256::digest(zip).iter().map(|b| format!("{b:02x}")).collect();
    if zip.len() == offer.size && sum == offer.sha256 { Ok(()) } else { Err("The download is damaged. Try again in a few minutes".into()) }
}

fn hidden(program: &Path, folder: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new(program);
    c.current_dir(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(0x0800_0000); // no window
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_numbers() {
        assert!(numbers("2.10.0") > numbers("2.9.3"));
        assert!(numbers("2.0.0") <= numbers("2.0.0"));
        for bad in ["2.0", "", "2.0.0.1", "2.0.x", "..\\2.0.0"] { assert_eq!(numbers(bad), None); }
    }

    #[test]
    fn only_what_the_maker_signed_is_accepted() {
        // Made once with tools\release.ps1's way of signing, and a key that was thrown away.
        let key = from_base64(include_str!("../tests/test-update.key"));
        let file = include_str!("../tests/test-update.json");
        assert_eq!(read_offer(file.as_bytes(), &key).unwrap().version, "9.8.7");
        let other = file.replace("9.8.7", "9.8.8");
        assert_ne!(other, file);
        assert!(read_offer(other.as_bytes(), &key).is_err());
        assert!(read_offer(file.as_bytes(), KEY).is_err());
        assert!(read_offer(b"{}", KEY).is_err());
        assert!(read_offer(b"<html>", KEY).is_err());
    }

    /// A small program that ends by itself stands in for setup.ps1.
    #[test]
    fn an_update_that_comes_to_nothing_can_be_tried_again() {
        let root = std::env::temp_dir().join(format!("kbsetup-update-{}", std::process::id()));
        std::fs::create_dir_all(root.join("update")).unwrap();
        let system = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        let ended = |u: &Updates| { u.wait_for(hidden(&system.join("cmd.exe"), &root).args(["/c", "exit 1"]).spawn().unwrap(), &root); (*lock(&u.busy), lock(&u.error).clone().unwrap()) };
        let u = Updates { busy: Mutex::new(true), ..Updates::default() };
        let (busy, error) = ended(&u);
        assert!(!busy && error.starts_with("The update could not start"), "{error}");
        *lock(&u.busy) = true;
        std::fs::write(root.join("update\\error.txt"), "\u{feff}The disk is full.\r\n").unwrap();
        assert_eq!(ended(&u), (false, "The update did not work, so the old version is back. The disk is full.".to_string()));
        assert!(!root.join("update\\error.txt").exists(), "told once");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_damaged_download_is_refused() {
        let offer = Offer { version: "1.0.0".into(), notes: String::new(), size: 3, sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into() };
        assert!(check(b"abc", &offer).is_ok());
        assert!(check(b"abd", &offer).is_err());
        assert!(check(b"abcd", &offer).is_err());
    }
}
