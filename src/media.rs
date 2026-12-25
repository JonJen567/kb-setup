//! The volume of Spotify and YouTube as you hear it: the slider inside the player times the one Windows has for the
//! program. A change moves the slider inside the player and leaves Windows' own at full, or moves Windows' own when the
//! player cannot be reached.
use crate::sound::Sound;
use crate::spotify::Spotify;
use crate::util::{lock, now, Res};
use serde_json::{json, Value};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const HOLD: u64 = 20_000; // Chrome stops an extension that has been idle for 30 seconds
const LOST: u64 = 5000; // a waiting request is renewed well within this time
const ANSWER: u64 = 1500;

struct Player {
    number: u64, // goes up with each new volume
    wanted: Option<i64>,
    waiting: usize,
    level: Option<i64>, // 0 to 100, or none while no player is open
    program: &'static str,
    seen_at: u64,
}
impl Player { fn connected(&self) -> bool { self.waiting > 0 || now().saturating_sub(self.seen_at) < LOST } }

/// The volume slider inside YouTube's player, through the small extension in chrome-extension\.
/// While a video page is open, the extension keeps one request waiting here, which is answered when there is a new volume.
pub struct YouTube { now: Mutex<Player>, change: Condvar }

impl YouTube {
    pub fn new() -> YouTube {
        YouTube { now: Mutex::new(Player { number: now(), wanted: None, waiting: 0, level: None, program: "chrome", seen_at: 0 }), change: Condvar::new() }
    }
    pub fn connected(&self) -> bool { lock(&self.now).connected() }
    /// The browser it plays in and its volume.
    pub fn volume(&self) -> Option<(&'static str, i64)> { let p = lock(&self.now); p.level.filter(|_| p.connected()).map(|l| (p.program, l)) }

    pub fn report(&self, told: &Value) -> Res<()> {
        let level = crate::state::whole(&told["level"]).filter(|l| (0..=100).contains(l));
        if level.is_none() && told.get("level") != Some(&Value::Null) { return Err("Invalid volume".into()); }
        let mut p = lock(&self.now);
        p.level = level;
        p.program = if told["program"] == "msedge" { "msedge" } else { "chrome" };
        p.seen_at = now();
        self.change.notify_all();
        Ok(())
    }

    /// `gone` tells whether the browser has hung up.
    pub fn wait(&self, seen: &Value, gone: impl Fn() -> bool) -> Value {
        let mut p = lock(&self.now);
        p.seen_at = now();
        let seen = crate::state::whole(seen).unwrap_or(0) as u64;
        if seen != p.number { return json!({ "number": p.number, "level": if seen != 0 { p.wanted } else { None } }); } // a new extension starts with the number only, not with an old volume
        p.waiting += 1;
        let until = now() + HOLD;
        let mut level = None;
        while now() < until {
            p = self.change.wait_timeout(p, Duration::from_millis(250)).unwrap_or_else(|e| e.into_inner()).0;
            if p.number != seen { level = p.wanted; break; }
            if gone() { p.level = None; break; }
        }
        p.waiting -= 1;
        p.seen_at = now();
        json!({ "number": p.number, "level": level })
    }

    /// Returns once the player reports the volume, and fails when it does not.
    pub fn set(&self, percent: i64) -> Res<()> {
        let mut p = lock(&self.now);
        p.number += 1;
        p.wanted = Some(percent);
        let (number, until) = (p.number, now() + ANSWER);
        self.change.notify_all();
        while p.level != Some(percent) && p.number == number {
            if now() >= until { p.level = None; return Err("YouTube did not answer".into()); }
            p = self.change.wait_timeout(p, Duration::from_millis(until.saturating_sub(now()).max(1))).unwrap_or_else(|e| e.into_inner()).0;
        }
        Ok(())
    }
}

pub struct Media { pub sound: Sound, pub spotify: Arc<Spotify>, pub youtube: YouTube }

impl Media {
    /// Programs whose own slider can be moved now, with its volume from 0 to 100.
    pub fn levels(&self) -> Vec<(&'static str, i64)> { self.spotify.volume().map(|v| ("Spotify", v)).into_iter().chain(self.youtube.volume()).collect() }
    pub fn levels_json(&self) -> Value { Value::Object(self.levels().into_iter().map(|(p, v)| (p.to_string(), v.into())).collect()) }

    /// Moves the sliders inside these programs, or all. Returns those that took it; nothing is made louder in Windows before that.
    pub fn set_inside(&self, percent: &Value, only: Option<&str>) -> Res<Vec<&'static str>> {
        let percent = crate::state::whole(percent).filter(|p| (0..=100).contains(p)).ok_or("Invalid volume")?;
        let able: Vec<&'static str> = self.levels().into_iter().map(|(p, _)| p).filter(|p| only.is_none_or(|o| o == *p)).collect();
        Ok(std::thread::scope(|s| {
            let tries: Vec<_> = able.into_iter().map(|p| s.spawn(move || if p == "Spotify" { self.spotify.set(percent) } else { self.youtube.set(percent) }.ok().map(|()| p))).collect();
            tries.into_iter().filter_map(|t| t.join().ok().flatten()).collect()
        }))
    }

    /// The programs with sound as (id, volume as heard, how loud now), for the game modes.
    pub fn heard(&self) -> Res<Vec<(String, f64, f64)>> {
        self.spotify.read();
        let inside = self.levels();
        let state = self.sound.ready()?;
        Ok(state["programs"].as_array().into_iter().flatten().map(|p| {
            let id = p["id"].as_str().unwrap_or("").to_string();
            let share = inside.iter().find(|(name, _)| *name == id).map_or(1.0, |(_, v)| *v as f64 / 100.0);
            (id, p["level"].as_f64().unwrap_or(0.0) * share, p["peak"].as_f64().unwrap_or(0.0))
        }).collect())
    }

    /// The slider inside a program's player from 0 to 1, or none while it can't be moved. Looks again soon when the last look is old.
    pub fn inside(&self, program: &str) -> Option<f64> {
        self.spotify.read_soon();
        self.levels().into_iter().find(|(name, _)| *name == program).map(|(_, v)| v as f64 / 100.0)
    }

    /// For the game modes. A program that is muted stays muted.
    pub fn set(&self, program: &str, level: f64) -> Res<()> {
        let done = self.set_inside(&json!((level * 100.0).round() as i64), Some(program))?;
        self.sound.ready()?; // a slow player takes longer than the mixer waits for the next question
        self.sound.set_level(program, if done.is_empty() { level } else { 1.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::{sleep, spawn};

    #[test]
    fn a_volume_is_handed_over_at_once_and_counts_when_the_player_has_it() {
        let y = Arc::new(YouTube::new());
        let first = y.wait(&Value::Null, || false);
        assert_eq!(first["level"], Value::Null);
        assert!(y.report(&json!({ "level": 101 })).is_err() && y.report(&json!({})).is_err());
        y.report(&json!({ "level": 80, "program": "chrome" })).unwrap();
        assert_eq!(y.volume(), Some(("chrome", 80)));
        let waiting = { let y = y.clone(); let n = first["number"].clone(); spawn(move || { let a = y.wait(&n, || false); assert_eq!(a["level"], 30); y.report(&json!({ "level": 30 })).unwrap(); }) };
        sleep(50);
        y.set(30).unwrap();
        waiting.join().unwrap();
        assert_eq!(y.set(10), Err("YouTube did not answer".into()));
        assert_eq!(y.volume(), None);
    }

    /// The mixer stops when nobody has asked for a while, and Spotify may take longer than that to answer.
    #[test]
    fn a_slow_player_does_not_break_off_a_change() {
        let (spotify, _) = crate::spotify::tests::fake(json!({ "clientId": "c", "refresh": "r" }), |method, _, _| {
            if method == "PUT" { sleep(3 * crate::sound::tests::QUIET); }
            (200, json!({ "access_token": "a", "expires_in": 3600, "device": { "type": "Computer", "volume_percent": 80 } }))
        });
        let m = Media { sound: crate::sound::tests::stand_in("Spotify", 1.0, true), spotify, youtube: YouTube::new() };
        assert!(same(&m.heard().unwrap(), "Spotify", 0.8));
        assert_eq!((m.inside("Spotify"), m.inside("chrome")), (Some(0.8), None));
        m.set("Spotify", 0.4).unwrap();
        assert!(same(&m.heard().unwrap(), "Spotify", 0.4));
        assert_eq!(m.sound.ready().unwrap()["programs"][0]["mute"], true, "and what was muted stays muted");
    }
    fn same(heard: &[(String, f64, f64)], program: &str, level: f64) -> bool { heard.len() == 1 && heard[0].0 == program && (heard[0].1 - level).abs() < 1e-9 }
}
