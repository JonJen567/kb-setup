//! The microphone: one key mutes it for every program at once, and the lights can show that it is muted. This is Windows' own mute, the
//! one in its sound settings. So it holds whatever program listens, and it stays when KB.Setup is closed. Nothing is listened to here.
use crate::app::{app, save};
use crate::util::{lock, sleep, spawn, Res};
use crate::win::use_com;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

/// The keys to choose from: how the settings call them, their number in Windows, and whether they go with Ctrl and Alt. The first two
/// do nothing in most programs, and the last is for keyboards that have neither.
pub const KEYS: [(&str, u32, bool); 3] = [("Pause", 0x13, false), ("ScrollLock", 0x91, false), ("CtrlAltM", 0x4d, true)];
pub fn key(name: &str) -> Option<&'static str> { KEYS.iter().find(|k| k.0 == name).map(|k| k.0) }

const LOOK: u64 = 700; // it can be muted in Windows too, and headsets come and go

/// A microphone. `usual`: one that Windows gives a program that does not ask for another.
#[derive(Clone, Debug, PartialEq)]
pub struct Ear { pub id: String, pub muted: bool, pub usual: bool }
/// The microphones of this PC. A test, and the copy of KB.Setup that touches no devices, have others.
pub trait Ears {
    fn all(&self) -> Res<Vec<Ear>>;
    fn mute(&self, id: &str, muted: bool) -> Res<()>;
}

/// Only when none of them listens. The lights must never say so while one still does.
pub fn muted(all: &[Ear]) -> bool { !all.is_empty() && all.iter().all(|e| e.muted) }

/// Mutes every microphone, or opens them when all are muted. `held`: those that were muted from here, so that one its owner had muted
/// before stays muted.
pub fn turn(ears: &dyn Ears, held: &mut Vec<String>) -> Res<()> {
    let all = ears.all()?;
    if all.is_empty() { return Err("No microphone is connected".into()); }
    if muted(&all) { return open(ears, &all, held); }
    let mut end = Ok(());
    for ear in all.iter().filter(|e| !e.muted) {
        match ears.mute(&ear.id, true) { Ok(()) => if !held.contains(&ear.id) { held.push(ear.id.clone()); }, Err(e) => end = Err(e) } // the others are still muted
    }
    end
}
/// Opens what was muted from here. When that is none of them, it is the one that programs get, and without such a one all.
fn open(ears: &dyn Ears, all: &[Ear], held: &mut Vec<String>) -> Res<()> {
    let mut these: Vec<&Ear> = all.iter().filter(|e| held.contains(&e.id)).collect();
    if these.is_empty() { these = all.iter().filter(|e| e.usual).collect(); }
    if these.is_empty() { these = all.iter().collect(); }
    let mut end = Ok(());
    for ear in these { match ears.mute(&ear.id, false) { Ok(()) => held.retain(|h| *h != ear.id), Err(e) => end = Err(e) } }
    end
}
/// The key is given up: nothing that it muted stays muted without a way back. One that is away now is opened by Windows' settings.
pub fn let_go(ears: &dyn Ears, held: &mut Vec<String>) -> Res<()> {
    let here: Vec<Ear> = ears.all()?.into_iter().filter(|e| e.muted && held.contains(&e.id)).collect();
    let end = if here.is_empty() { Ok(()) } else { open(ears, &here, held) };
    held.clear();
    end
}

/// `here`: whether there is a microphone, once it is known. `error`: what went wrong with the last look, and `failed`: with the last press.
#[derive(Default, Clone)]
struct Now { here: Option<bool>, muted: bool, error: Option<String>, failed: Option<String> }

#[derive(Default)]
pub struct Mic {
    pretend: AtomicBool, // in the copy that touches no devices
    watched: AtomicBool,
    round: AtomicU64, // raised each time the watching starts or stops, which ends the thread that had the number before
    now: Mutex<Now>,
    held: Mutex<Vec<String>>, // held while microphones are muted or opened, so that two presses follow each other
}

impl Mic {
    pub fn new(saved: &Value, pretend: bool) -> Mic {
        let held = saved["held"].as_array().into_iter().flatten().filter_map(|h| h.as_str().map(str::to_string)).take(50).collect();
        Mic { pretend: pretend.into(), held: Mutex::new(held), ..Mic::default() }
    }
    pub fn saved(&self) -> Value { json!({ "held": *lock(&self.held) }) }
    pub fn pretends(&self) -> bool { self.pretend.load(Ordering::Relaxed) }
    /// `taken`: another program has the key.
    pub fn snapshot(&self, taken: bool) -> Value {
        let n = lock(&self.now).clone();
        let taken = taken.then(|| "Another program already uses this key. Choose another one".to_string());
        json!({ "here": n.here, "muted": n.muted, "error": n.failed.or(n.error).or(taken) })
    }

    fn ears(&self) -> Box<dyn Ears> { if self.pretends() { Box::new(Pretend) } else { use_com(); Box::new(crate::sound::Microphones) } }

    /// Looked at only while a key is chosen for it.
    pub fn watch(&self, on: bool) {
        if self.watched.swap(on, Ordering::SeqCst) == on { return; }
        let round = self.round.fetch_add(1, Ordering::SeqCst) + 1;
        if on {
            spawn(move || {
                let me = &app().mic;
                let ears = me.ears();
                while me.round.load(Ordering::SeqCst) == round { me.look(&*ears, round); sleep(LOOK); }
            });
        } else {
            { let mut now = lock(&self.now); *now = Now::default(); app().engine.show_muted(false); }
            spawn(|| {
                let me = &app().mic;
                let mut held = lock(&me.held);
                if held.is_empty() { return; }
                if let Err(e) = let_go(&*me.ears(), &mut held) { eprintln!("Microphone: {e}"); }
                drop(held);
                save();
            });
        }
    }

    fn look(&self, ears: &dyn Ears, round: u64) {
        let all = ears.all();
        let mut now = lock(&self.now);
        if self.round.load(Ordering::SeqCst) != round { return; }
        (now.here, now.muted, now.error) = match all { Ok(all) => (Some(!all.is_empty()), muted(&all), None), Err(e) => (None, false, Some(e)) };
        app().engine.show_muted(now.muted); // before anyone else can say otherwise
    }

    pub fn press(&self) -> Res<()> {
        if !self.watched.load(Ordering::SeqCst) { return Err("Choose a key for the microphone first".into()); }
        let ears = self.ears();
        let end = { let mut held = lock(&self.held); turn(&*ears, &mut held) };
        lock(&self.now).failed = end.as_ref().err().cloned();
        self.look(&*ears, self.round.load(Ordering::SeqCst));
        save();
        end
    }
}

struct Pretend;
static PRETENDED: AtomicBool = AtomicBool::new(false);
impl Ears for Pretend {
    fn all(&self) -> Res<Vec<Ear>> { Ok(vec![Ear { id: "one".into(), muted: PRETENDED.load(Ordering::Relaxed), usual: true }]) }
    fn mute(&self, _: &str, muted: bool) -> Res<()> { PRETENDED.store(muted, Ordering::Relaxed); Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Microphones that are no real ones. `stuck`: one that can't be changed.
    struct Desk { ears: Mutex<Vec<Ear>>, stuck: &'static str }
    impl Desk {
        fn new(ears: &[(&str, bool, bool)]) -> Desk { Desk { ears: Mutex::new(ears.iter().map(|(id, muted, usual)| Ear { id: id.to_string(), muted: *muted, usual: *usual }).collect()), stuck: "" } }
        fn open(&self) -> Vec<String> { lock(&self.ears).iter().filter(|e| !e.muted).map(|e| e.id.clone()).collect() }
    }
    impl Ears for Desk {
        fn all(&self) -> Res<Vec<Ear>> { Ok(lock(&self.ears).clone()) }
        fn mute(&self, id: &str, muted: bool) -> Res<()> {
            if id == self.stuck { return Err("stuck".into()); }
            lock(&self.ears).iter_mut().find(|e| e.id == id).ok_or("gone")?.muted = muted;
            Ok(())
        }
    }

    #[test]
    fn one_key_mutes_all_and_opens_what_it_muted() {
        let (desk, mut held) = (Desk::new(&[("headset", false, true), ("camera", true, false), ("table", false, false)]), Vec::new());
        turn(&desk, &mut held).unwrap();
        assert!(muted(&desk.all().unwrap()) && held == ["headset", "table"]);
        turn(&desk, &mut held).unwrap();
        assert_eq!(desk.open(), ["headset", "table"], "the camera's was muted before, and stays so");
        assert!(held.is_empty());
    }

    #[test]
    fn it_never_says_muted_while_one_listens() {
        assert!(!muted(&[]), "without a microphone there is nothing to say");
        let ear = |muted| Ear { id: "x".into(), muted, usual: true };
        assert!(muted(&[ear(true), ear(true)]) && !muted(&[ear(true), ear(false)]));
        let (desk, mut held) = (Desk { stuck: "table", ..Desk::new(&[("table", false, false), ("headset", false, true)]) }, Vec::new());
        assert!(turn(&desk, &mut held).is_err());
        assert_eq!(desk.open(), ["table"], "the others are muted all the same");
        assert!(!muted(&desk.all().unwrap()) && held == ["headset"]);
        assert!(turn(&Desk::new(&[]), &mut held).is_err(), "no microphone");
    }

    #[test]
    fn what_windows_muted_opens_too() {
        let (desk, mut held) = (Desk::new(&[("camera", true, false), ("headset", true, true)]), vec!["one that is away".to_string()]);
        turn(&desk, &mut held).unwrap();
        assert_eq!(desk.open(), ["headset"], "the one that programs get");
        assert_eq!(held, ["one that is away"]);
        let desk = Desk::new(&[("a", true, false), ("b", true, false)]);
        turn(&desk, &mut Vec::new()).unwrap();
        assert_eq!(desk.open(), ["a", "b"], "Windows has no usual one, so all");
    }

    #[test]
    fn without_a_key_nothing_stays_muted() {
        let (desk, mut held) = (Desk::new(&[("camera", true, false), ("headset", false, true)]), Vec::new());
        turn(&desk, &mut held).unwrap();
        let_go(&desk, &mut held).unwrap();
        assert_eq!(desk.open(), ["headset"]);
        let_go(&desk, &mut held).unwrap();
        assert_eq!(desk.open(), ["headset"], "nothing was muted from here, so nothing is opened");
        assert!(held.is_empty() && key("Pause").is_some() && key("KeyA").is_none());
    }
}
