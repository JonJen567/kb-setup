//! Watches the PC for the effects and modes that follow it: the screen, sound level, idle time, global shortcuts and
//! open programs. Each is only watched while something needs it.
use crate::color::{self, vivid, Rgb};
use crate::picture::pick;
use crate::state::Needs;
use crate::util::{lock, now, sleep, spawn, stem};
use crate::{sound, win};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_HOTKEY, WM_QUIT};

/// The Movie effect glides: it needs about MOVIE_SECONDS to settle on a new picture, and no
/// colour channel may move faster than MOVIE_LIMIT per second. A cut from black to white thus
/// takes over two seconds, far slower than anything that counts as flashing.
const MOVIE_SECONDS: f64 = 1.2;
const MOVIE_LIMIT: f64 = 110.0;
const PROGRAMS_EVERY: u64 = 2000;
/// Copying the screen is the dear part, and Movie glides for over a second anyway, so alone it only looks every fourth turn.
const MOVIE_TURNS: u32 = 4;

/// Programs whose sound drives the Music effect. Games, calls and system sounds are ignored.
const MUSIC: [&str; 10] = ["Spotify", "chrome", "msedge", "firefox", "opera", "opera_gx", "brave", "vivaldi", "zen", "arc"];

pub fn glide(from: Rgb, to: Rgb, seconds: f64) -> Rgb {
    let k = 1.0 - (-seconds / MOVIE_SECONDS).exp();
    let most = MOVIE_LIMIT * seconds;
    std::array::from_fn(|i| from[i] + ((to[i] - from[i]) * k).clamp(-most, most))
}

#[derive(Default)]
struct Seen {
    now: color::Live, // twelve colours left to right, the same much slower, and the sound level from 0 to 1
    slow: f64, // the sound level smoothed, for Hue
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
    pub error: Mutex<Option<String>>,
    pub on_key: OnceLock<Box<dyn Fn(&str) + Send + Sync>>,
}

impl Live {
    pub fn readings(&self) -> color::Live { lock(&self.seen).now.clone() }
    /// For lamps that are too slow for single beats.
    pub fn calm_readings(&self) -> color::Live { let s = lock(&self.seen); color::Live { level: s.slow, ..s.now.clone() } }

    pub fn idle(&self) -> u64 { if lock(&self.needs).idle { win::idle_seconds() } else { 0 } }

    /// The files of all programs with a window, or none while nothing needs to know.
    pub fn programs(&self) -> Option<Vec<String>> {
        if !lock(&self.needs).programs { return None; }
        let mut known = lock(&self.programs);
        if known.1.is_none() || now() >= known.0 + PROGRAMS_EVERY { *known = (now(), Some(win::programs())); }
        known.1.clone()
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
            if needs.audio { spawn(move || me.watch_audio(turn)); } else { let mut s = lock(&self.seen); s.now.level = 0.0; s.slow = 0.0; }
        }
        if needs.keys != had.keys { self.watch_keys(needs.keys); }
        if !needs.programs { lock(&self.programs).1 = None; }
        *had = needs;
    }

    fn watch_screen(&self, turn: u64) {
        // Windows can refuse a copy, for example while the PC is locked or a monitor changes. Then try again from the start.
        let (mut screen, mut failing, mut skip) = (None, false, 0);
        while self.screen.load(Ordering::SeqCst) == turn {
            if skip > 0 && !lock(&self.needs).quick {
                skip -= 1;
                let mut s = lock(&self.seen);
                if self.screen.load(Ordering::SeqCst) != turn { return; }
                s.glide_on(now());
                drop(s);
                sleep(70);
                continue;
            }
            skip = MOVIE_TURNS - 1;
            if screen.is_none() { screen = win::Screen::new(); }
            let pixels = screen.as_ref().and_then(win::Screen::copy);
            if pixels.is_none() != failing {
                failing = !failing;
                eprintln!("{} Screen colours {}", win::clock().0, if failing { format!("stopped: {}", std::io::Error::last_os_error()) } else { "are back".into() });
            }
            let Some(pixels) = pixels else { (screen, skip) = (None, 0); sleep(500); continue };
            let mut s = lock(&self.seen);
            if self.screen.load(Ordering::SeqCst) != turn { return; }
            s.take_screen(&pixels, now());
            drop(s);
            sleep(70);
        }
    }

    fn watch_audio(&self, turn: u64) {
        win::use_com();
        let (mut meters, mut looked) = (Vec::new(), 0);
        while self.audio.load(Ordering::SeqCst) == turn {
            if now() >= looked + 2000 { // programs and outputs come and go
                meters = sound::meters(|file| MUSIC.iter().any(|m| m.eq_ignore_ascii_case(stem(file))));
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

    fn watch_keys(self: &Arc<Self>, on: bool) {
        let mut keys = lock(&self.keys);
        if let Some((id, thread)) = keys.take() {
            let _ = unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            let _ = thread.join();
        }
        if !on { return; }
        let me = self.clone();
        let (tell, told) = std::sync::mpsc::channel();
        let thread = spawn(move || unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE); // gives this thread a message queue
            let _ = tell.send(GetCurrentThreadId());
            let names = ["toggle", "brighter", "dimmer", "scene"];
            *lock(&me.error) = None;
            for (i, key) in [0x23, 0x21, 0x22, 0x24].into_iter().enumerate() { // End, Page Up, Page Down, Home
                if RegisterHotKey(None, i as i32, MOD_CONTROL | MOD_ALT, key).is_err() {
                    *lock(&me.error) = Some(format!("Another program already uses the shortcut for \"{}\"", names[i]));
                }
            }
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.message != WM_HOTKEY { continue; }
                // On a thread of its own: a key can lead to this one being stopped.
                let (me, name) = (me.clone(), names[msg.wParam.0 % 4]);
                spawn(move || if let Some(act) = me.on_key.get() { act(name) });
            }
            for i in 0..4 { let _ = UnregisterHotKey(None, i); }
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
        self.glide_on(at);
        let now: Vec<Rgb> = raw.iter().map(|rgb| vivid(*rgb, 1.7, 0.5)).collect();
        self.now.screen = Some(match &self.now.screen {
            Some(old) => old.iter().zip(&now).map(|(a, b)| std::array::from_fn(|k| a[k] + (b[k] - a[k]) * 0.45)).collect(),
            None => now,
        });
    }

    fn take_sound(&mut self, peak: f64) {
        self.peak = peak.max(0.05).max(self.peak * 0.998);
        self.now.level = (peak / self.peak).powf(1.6).max(self.now.level * 0.82); // jump up, fall back gently
        self.slow += (self.now.level - self.slow) * 0.12;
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
}
