//! Watches the PC for the effects and modes that follow it: the screen, sound level, idle time, global shortcuts and
//! open programs. Each is only watched while something needs it.
use crate::color::{self, vivid, Rgb};
use crate::picture::pick;
use crate::screen::{self, Place, Screen};
use crate::state::Needs;
use crate::util::{lock, now, sleep, spawn, stem, Res};
use crate::{sound, win};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_HOTKEY, WM_QUIT};

/// The Movie effect glides: it needs about MOVIE_SECONDS to settle on a new picture, and no
/// colour channel may move faster than MOVIE_LIMIT per second. A cut from black to white thus
/// takes over two seconds, far slower than anything that counts as flashing.
const MOVIE_SECONDS: f64 = 1.2;
const MOVIE_LIMIT: f64 = 110.0;
/// The Screen effect follows at once, and only smooths what would otherwise flicker.
const SCREEN_SECONDS: f64 = 0.07;
const PROGRAMS_EVERY: u64 = 2000;
const SCREENS_EVERY: u64 = 5000;
/// Movie glides for over a second anyway, so alone it only looks at the screen every fourth turn.
const MOVIE_TURNS: u32 = 4;

pub fn glide(from: Rgb, to: Rgb, seconds: f64) -> Rgb {
    let k = 1.0 - (-seconds / MOVIE_SECONDS).exp();
    let most = MOVIE_LIMIT * seconds;
    std::array::from_fn(|i| from[i] + ((to[i] - from[i]) * k).clamp(-most, most))
}

#[derive(Default)]
struct Seen {
    now: color::Live, // twelve colours left to right, the same much slower, and the sound level from 0 to 1
    held: f64, // the sound level for lamps that are told one by one: up with the beat, and down slowly enough that each hears of it
    peak: f64, // recent loudest, so quiet music still moves the lights
    hues: Vec<i32>,
    film: Vec<Rgb>, // the colours Movie is gliding to
    at: u64,
}

#[derive(Default)]
pub struct Live {
    needs: Mutex<Needs>,
    seen: Mutex<Seen>,
    screen: AtomicU64, // raised each time the watching starts or stops, which ends the thread that had the number before
    audio: AtomicU64,
    keys: Mutex<Option<(u32, JoinHandle<()>)>>,
    programs: Mutex<(u64, Option<Vec<String>>)>,
    places: Mutex<(u64, Vec<Place>)>,
    follow: Mutex<String>, // the id of the screen that Screen and Movie follow, empty for the main one
    pub error: Mutex<Option<String>>,
    pub mic_taken: AtomicBool, // another program has the key for the microphone
    pub on_key: OnceLock<Box<dyn Fn(&str) + Send + Sync>>,
}

impl Live {
    #[cfg(test)]
    pub fn pretend(&self, level: f64) { lock(&self.seen).take_sound(level); }
    pub fn readings(&self) -> color::Live { lock(&self.seen).now.clone() }
    /// For lamps that are told one by one.
    pub fn held_readings(&self) -> color::Live { let s = lock(&self.seen); color::Live { level: s.held, ..s.now.clone() } }

    pub fn idle(&self) -> u64 { if lock(&self.needs).idle { win::idle_seconds() } else { 0 } }

    /// The files of all programs with a window, or none while nothing needs to know.
    pub fn programs(&self) -> Option<Vec<String>> {
        if !lock(&self.needs).programs { return None; }
        let mut known = lock(&self.programs);
        if known.1.is_none() || now() >= known.0 + PROGRAMS_EVERY { *known = (now(), Some(win::programs())); }
        known.1.clone()
    }

    /// The screens of this PC, looked up now and then.
    fn places(&self) -> Vec<Place> {
        let mut known = lock(&self.places);
        if known.1.is_empty() || now() >= known.0 + SCREENS_EVERY { *known = (now(), screen::places()); }
        known.1.clone()
    }
    pub fn followed(&self) -> String { lock(&self.follow).clone() }
    /// As it was saved, also when that screen is not connected now.
    pub fn remember(&self, id: &str) { *lock(&self.follow) = id.into(); }
    pub fn follow(&self, id: &str) -> Res<()> {
        let all = self.places();
        let place = all.iter().find(|p| p.id == id).ok_or("This screen is not connected")?;
        self.remember(if place.main { "" } else { id }); // the main one stays the main one, whichever that is
        Ok(())
    }
    /// For the page: what there is to choose from, and what they follow now.
    pub fn screens(&self) -> Value {
        let (all, follow) = (self.places(), self.followed());
        let list: Vec<Value> = all.iter().zip(screen::names(&all)).map(|(p, name)| json!({ "id": p.id, "name": name })).collect();
        json!({ "all": list, "now": screen::chosen(&all, &follow).map(|p| p.id.clone()), "gone": !follow.is_empty() && !all.iter().any(|p| p.id == follow) })
    }

    pub fn need(self: &Arc<Self>, needs: Needs) {
        let mut had = lock(&self.needs);
        if needs.screen != had.screen {
            let turn = self.screen.fetch_add(1, Ordering::SeqCst) + 1;
            let me = self.clone();
            if needs.screen { spawn(move || me.watch_screen(turn)); } else { let mut s = lock(&self.seen); s.now.screen = None; s.now.movie = None; s.at = 0; }
        }
        if needs.audio != had.audio {
            let turn = self.audio.fetch_add(1, Ordering::SeqCst) + 1;
            let me = self.clone();
            if needs.audio { spawn(move || me.watch_audio(turn)); } else { let mut s = lock(&self.seen); s.now.level = 0.0; s.held = 0.0; }
        }
        if (needs.keys, needs.mic) != (had.keys, had.mic) { self.watch_keys(needs.keys, needs.mic); }
        if !needs.programs { lock(&self.programs).1 = None; }
        *had = needs;
    }

    fn watch_screen(&self, turn: u64) {
        // Windows can refuse a copy, for example while the PC is locked or a monitor changes. Then try again from the start.
        let (mut screen, mut failing, mut skip, mut failures, mut since) = (None, false, 0, 0, 0);
        let (mut place, mut kept) = (None, None); // kept: the graphics card, between two connections to the screen
        while self.screen.load(Ordering::SeqCst) == turn {
            let wanted = screen::chosen(&self.places(), &lock(&self.follow)).cloned();
            if wanted != place { (kept, place, screen, skip) = (screen.and_then(Screen::leave).or(kept), wanted, None, 0); } // another one was chosen, plugged in or moved
            if skip > 0 && !lock(&self.needs).quick {
                skip -= 1;
                let mut s = lock(&self.seen);
                if self.screen.load(Ordering::SeqCst) != turn { return; }
                s.glide_on(now());
                drop(s);
                sleep(40);
                continue;
            }
            skip = MOVIE_TURNS - 1;
            // What kept the graphics card from answering may be over, such as a locked PC. Its way costs much less, so it gets one try a minute.
            if matches!(screen, Some(Screen::Points(..))) && now() > since + 60_000 { (screen, failures) = (None, 3); }
            if screen.is_none() { (screen, since) = (place.as_ref().and_then(|p| Screen::new(p, failures > 3, &mut kept)), now()); }
            let pixels = screen.as_mut().and_then(Screen::copy);
            if pixels.is_none() != failing && failures != 3 { // the one try a minute is not worth a word
                failing = !failing;
                eprintln!("{} Screen colours {}", win::clock().0, if failing { format!("stopped: {}", std::io::Error::last_os_error()) } else { "are back".into() });
            }
            let Some(pixels) = pixels else {
                failures += 1;
                // For the tries that follow at once: getting the card ready again would take half a second. The older way can go on for hours, so then it is let go.
                (kept, screen, skip) = (screen.and_then(Screen::leave).or(kept).filter(|_| failures < 4), None, 0);
                sleep(if failures == 1 || failures == 4 { 20 } else { 500 }); // a game that takes the whole screen ends it once, so start again right away. After 4 comes the older way
                continue;
            };
            (failures, kept) = (0, None);
            let mut s = lock(&self.seen);
            if self.screen.load(Ordering::SeqCst) != turn { return; }
            s.take_screen(&pixels, now());
            drop(s);
            sleep(if matches!(screen, Some(Screen::Card(_))) { 40 } else { 70 }); // the older way costs much more
        }
    }

    fn watch_audio(&self, turn: u64) {
        win::use_com();
        let (mut meters, mut looked) = (Vec::new(), 0);
        while self.audio.load(Ordering::SeqCst) == turn {
            if now() >= looked + 2000 { // programs and outputs come and go
                meters = sound::meters(|file| crate::games::is_music(stem(file)));
                looked = now();
            }
            let loudest = sound::loudest(&meters);
            let mut s = lock(&self.seen);
            if self.audio.load(Ordering::SeqCst) != turn { return; }
            s.take_sound(loudest);
            drop(s);
            sleep(40);
        }
    }

    /// `mic`: the key for the microphone, as `mic::KEYS` calls it.
    fn watch_keys(self: &Arc<Self>, on: bool, mic: Option<&str>) {
        let mut keys = lock(&self.keys);
        if let Some((id, thread)) = keys.take() {
            let _ = unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            let _ = thread.join();
        }
        // Each with its name, its number in Windows, and what is held with it.
        let (both, alone) = (MOD_CONTROL | MOD_ALT, HOT_KEY_MODIFIERS(0));
        let mut wanted: Vec<(&'static str, u32, HOT_KEY_MODIFIERS)> = Vec::new();
        if on { wanted.extend([("toggle", 0x23, both), ("brighter", 0x21, both), ("dimmer", 0x22, both), ("scene", 0x24, both)]); } // End, Page Up, Page Down, Home
        if let Some((_, key, held)) = crate::mic::KEYS.iter().find(|k| Some(k.0) == mic) { wanted.push(("mic", *key, MOD_NOREPEAT | if *held { both } else { alone })); }
        *lock(&self.error) = None;
        self.mic_taken.store(false, Ordering::Relaxed);
        if wanted.is_empty() { return; }
        let me = self.clone();
        let (tell, told) = std::sync::mpsc::channel();
        let thread = spawn(move || unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE); // gives this thread a message queue
            let _ = tell.send(GetCurrentThreadId());
            for (i, (name, key, held)) in wanted.iter().enumerate() {
                if RegisterHotKey(None, i as i32, *held, *key).is_ok() { continue; }
                if *name == "mic" { me.mic_taken.store(true, Ordering::Relaxed); } else { *lock(&me.error) = Some(format!("Another program already uses the shortcut for \"{name}\"")); }
            }
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.message != WM_HOTKEY { continue; }
                // On a thread of its own: a key can lead to this one being stopped.
                let Some((name, ..)) = wanted.get(msg.wParam.0).copied() else { continue };
                let me = me.clone();
                spawn(move || if let Some(act) = me.on_key.get() { act(name) });
            }
            for i in 0..wanted.len() { let _ = UnregisterHotKey(None, i as i32); }
        });
        if let Ok(id) = told.recv() { *keys = Some((id, thread)); }
    }
}

impl Seen {
    fn glide_on(&mut self, at: u64) {
        let seconds = (at.saturating_sub(if self.at == 0 { at } else { self.at }) as f64 / 1000.0).min(0.25); // after a pause, don't jump
        self.at = at;
        self.now.movie = Some(match &self.now.movie {
            Some(old) => old.iter().zip(&self.film).map(|(a, b)| glide(*a, *b, seconds)).collect(),
            None => self.film.iter().map(|_| [0.0; 3]).collect(),
        });
    }

    fn take_screen(&mut self, pixels: &[u8], at: u64) {
        let (raw, hues) = pick(pixels, &self.hues);
        self.hues = hues;
        self.film = raw.iter().map(|rgb| vivid(*rgb, 1.4, 0.75)).collect();
        let k = 1.0 - (-(at.saturating_sub(self.at) as f64) / 1000.0 / SCREEN_SECONDS).exp();
        self.glide_on(at);
        let now: Vec<Rgb> = raw.iter().map(|rgb| vivid(*rgb, 1.7, 0.65)).collect(); // a dark scene stays dark
        self.now.screen = Some(match &self.now.screen {
            Some(old) => old.iter().zip(&now).map(|(a, b)| std::array::from_fn(|c| a[c] + (b[c] - a[c]) * k)).collect(),
            None => now,
        });
    }

    fn take_sound(&mut self, peak: f64) {
        self.peak = peak.max(0.05).max(self.peak * 0.998);
        self.now.level = (peak / self.peak).powf(1.6).max(self.now.level * 0.82); // jump up, fall back gently
        self.held = self.now.level.max(self.held * 0.92);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::{HEIGHT, WIDTH};

    #[test]
    fn the_movie_effect_cannot_flash() {
        for look_every in [1, MOVIE_TURNS as u64] {
            let mut s = Seen::default();
            let mut before: Option<Vec<Rgb>> = None;
            let mut brightest = 0.0f64;
            for n in 0..200u64 {
                let white = (n / 4) % 2 == 0; // a picture that switches about three times a second
                if n % look_every == 0 { s.take_screen(&vec![if white { 255 } else { 0 }; WIDTH * HEIGHT * 4], 1000 + n * 70); } else { s.glide_on(1000 + n * 70); }
                let movie = s.now.movie.clone().unwrap();
                if let Some(old) = before { for (a, b) in old.iter().zip(&movie) { for k in 0..3 { assert!((a[k] - b[k]).abs() <= MOVIE_LIMIT * 0.07 + 0.001); } } }
                brightest = brightest.max(movie[0][0]);
                before = Some(movie);
            }
            assert!(brightest > 10.0, "it does follow the picture");
        }
    }

    /// Windows ends the connection each time a game takes or gives back the whole screen. How long the lights then stand still,
    /// and whether anything stays behind. Reads the screen, keeps nothing, sends nothing.
    #[test]
    #[ignore]
    fn games_come_and_go() {
        use crate::screen::{tests::spent, LOSE};
        let live = Arc::new(Live::default());
        println!("before {:?}", spent());
        live.need(Needs { screen: true, quick: true, ..Needs::default() });
        let at = || lock(&live.seen).at;
        let next = || { let before = at(); while at() == before { sleep(1); } at() - before };
        next(); sleep(1000);
        let (mut still, mut early, mut most) = (Vec::new(), spent(), 0.0f64);
        println!("following {early:?}");
        for n in 1..=60 {
            LOSE.store(true, Ordering::SeqCst);
            while LOSE.load(Ordering::SeqCst) { sleep(1); }
            still.push(next());
            sleep(200);
            let now = spent();
            most = most.max(now.0);
            if n == 5 { early = now; }
            if n % 20 == 0 { println!("{n} times {now:?}"); }
        }
        live.need(Needs::default());
        still.sort();
        println!("stood still for {} ms half of the time, {} at most, and at most {most:.1} MB", still[30], still[59]);
        sleep(10_000);
        println!("let go {:?}", spent());
        assert!(most < early.0 + 10.0, "{most} MB, and {early:?} after five");
    }
}
