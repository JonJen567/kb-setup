//! The volume slider inside Spotify, through Spotify's own web interface. It needs Premium and a free app
//! registration (its Client ID). Signing in happens on Spotify's page; only the key it hands out is kept here.
use crate::util::{base64url, escape, form, lock, now, random, sleep, spawn, Res};
use crate::web::{fetch, Answer};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const ACCOUNTS: &str = "https://accounts.spotify.com";
const API: &str = "https://api.spotify.com/v1";
const SCOPES: &str = "user-modify-playback-state user-read-playback-state";
const GAP: u64 = 400; // between two changes while the slider is dragged
const FRESH: u64 = 30_000; // how long a volume that was read stays good

/// Method, address, headers and body to an answer. Replaced in the tests.
type Web = Box<dyn Fn(&str, &str, &[(&str, &str)], &str) -> Res<Answer> + Send + Sync>;

struct Login { client_id: String, state: String, verifier: String }

#[derive(Default)]
struct Now {
    saved: Value, // { clientId, refresh } as kept in config.json
    login: Option<Login>,
    access: Option<(String, u64)>, // and when it ends
    volume: Option<i64>, // 0 to 100, or none while Spotify does not play on this PC
    error: Option<String>,
    want: Option<i64>,
    read_at: u64,
    quiet_until: u64,
    reading: bool,
    sending: bool,
    sent: Option<Res<()>>,
}

pub struct Spotify { now: Mutex<Now>, done: Condvar, redirect: String, save: Box<dyn Fn() + Send + Sync>, web: Web, renewing: Mutex<()> }

impl Spotify {
    pub fn new(saved: Value, redirect: String, save: Box<dyn Fn() + Send + Sync>) -> Spotify {
        Self::with(saved, redirect, save, Box::new(|method, url, headers, body| fetch(method, url, headers, body, Duration::from_secs(8), 1 << 20)))
    }
    fn with(saved: Value, redirect: String, save: Box<dyn Fn() + Send + Sync>, web: Web) -> Spotify {
        Spotify { now: Mutex::new(Now { saved, ..Default::default() }), done: Condvar::new(), redirect, save, web, renewing: Mutex::default() }
    }

    pub fn saved(&self) -> Value { lock(&self.now).saved.clone() }
    pub fn connected(&self) -> bool { lock(&self.now).saved["refresh"].is_string() }
    pub fn volume(&self) -> Option<i64> { let now = lock(&self.now); now.saved["refresh"].as_str().and(now.volume) }
    pub fn snapshot(&self) -> Value {
        let now = lock(&self.now);
        json!({ "clientId": now.saved["clientId"].as_str().unwrap_or(""), "connected": now.saved["refresh"].is_string(), "error": now.error })
    }

    /// The address of Spotify's sign-in page for this app.
    pub fn begin(&self, client_id: &str) -> Res<String> {
        if client_id.len() != 32 || !client_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("A Client ID is 32 letters and digits. Copy it from your app on Spotify’s dashboard".into());
        }
        let login = Login { client_id: client_id.into(), state: base64url(&random(48)), verifier: base64url(&random(48)) };
        let page = format!("{ACCOUNTS}/authorize?{}", form(&[
            ("client_id", client_id), ("response_type", "code"), ("redirect_uri", &self.redirect), ("state", &login.state), ("scope", SCOPES),
            ("code_challenge_method", "S256"), ("code_challenge", &base64url(&Sha256::digest(login.verifier.as_bytes()))),
        ]));
        lock(&self.now).login = Some(login);
        Ok(page)
    }

    /// Spotify sends the browser back here after the sign-in. `query` gives a value from the address.
    pub fn finish(&self, query: impl Fn(&str) -> Option<String>) -> Res<()> {
        let login = {
            let mut now = lock(&self.now);
            if now.login.as_ref().is_none_or(|l| query("state").as_deref() != Some(&l.state)) { return Err("This sign-in was not started from KB.Setup".into()); }
            now.login.take().unwrap()
        };
        let Some(code) = query("code").filter(|c| !c.is_empty()) else { return Err("Spotify was not connected, because access was not approved".into()) };
        let got = self.ask(&[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &self.redirect), ("client_id", &login.client_id), ("code_verifier", &login.verifier)])?;
        {
            let mut now = lock(&self.now);
            now.saved = json!({ "clientId": login.client_id, "refresh": got["refresh_token"] });
            now.error = None;
            now.read_at = 0;
        }
        (self.save)();
        Ok(())
    }

    pub fn forget(&self) {
        {
            let mut now = lock(&self.now);
            now.saved = json!({ "clientId": now.saved["clientId"].as_str().unwrap_or("") });
            now.access = None;
            now.volume = None;
            now.error = None;
        }
        (self.save)();
    }

    fn ask(&self, fields: &[(&str, &str)]) -> Res<Value> {
        let answer = (self.web)("POST", &format!("{ACCOUNTS}/api/token"), &[("Content-Type", "application/x-www-form-urlencoded")], &form(fields))?;
        let got: Value = serde_json::from_slice(&answer.body).unwrap_or_default();
        if !(200..300).contains(&answer.code) {
            if got["error"] == "invalid_grant" {
                if fields[0].1 == "refresh_token" && lock(&self.now).saved["refresh"] == fields[1].1 { self.forget(); } // ends after six months
                return Err("Connect Spotify again".into());
            }
            return Err(format!("Spotify refused the sign-in: {}", got["error_description"].as_str().or(got["error"].as_str()).map_or(answer.code.to_string(), str::to_string)));
        }
        let token = got["access_token"].as_str().ok_or("Spotify sent an incomplete answer")?.to_string();
        lock(&self.now).access = Some((token, now() + got["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60) * 1000));
        Ok(got)
    }

    fn call(&self, method: &str, path: &str) -> Res<Value> {
        if now() < lock(&self.now).quiet_until { return Err("Spotify asked for a pause".into()); }
        let fresh = || lock(&self.now).access.clone().filter(|(_, until)| now() <= *until).map(|(token, _)| token);
        let token = match fresh() {
            Some(token) => token,
            None => {
                let _turn = lock(&self.renewing); // each key to renew with works once, so one at a time
                if let Some(token) = fresh() { return self.with_token(method, path, &token); }
                let saved = lock(&self.now).saved.clone();
                let refresh = saved["refresh"].as_str().unwrap_or("");
                let got = self.ask(&[("grant_type", "refresh_token"), ("refresh_token", refresh), ("client_id", saved["clientId"].as_str().unwrap_or(""))])?;
                if let Some(newer) = got["refresh_token"].as_str().filter(|n| *n != refresh) {
                    lock(&self.now).saved["refresh"] = newer.into();
                    (self.save)();
                }
                got["access_token"].as_str().unwrap_or("").to_string()
            }
        };
        self.with_token(method, path, &token)
    }

    fn with_token(&self, method: &str, path: &str, token: &str) -> Res<Value> {
        let answer = (self.web)(method, &format!("{API}{path}"), &[("Authorization", &format!("Bearer {token}"))], "")?;
        let body: Value = serde_json::from_slice(&answer.body).unwrap_or_default();
        if (200..300).contains(&answer.code) { return Ok(body); }
        if answer.code == 401 { lock(&self.now).access = None; }
        if answer.code == 429 {
            lock(&self.now).quiet_until = now() + answer.header("retry-after").and_then(|s| s.parse().ok()).filter(|s| *s > 0).unwrap_or(30u64) * 1000;
        }
        Err(format!("Spotify: {}", body["error"]["message"].as_str().filter(|m| !m.is_empty()).map_or(answer.code.to_string(), str::to_string)))
    }

    /// Looks again when the last look is a while ago. Spotify playing on a phone or speaker is left alone.
    pub fn read(&self) {
        {
            let mut s = lock(&self.now);
            if !s.saved["refresh"].is_string() || s.reading || s.sending || now().saturating_sub(s.read_at) < FRESH { return; }
            s.reading = true;
            s.read_at = now();
        }
        let answer = self.call("GET", "/me/player");
        let mut s = lock(&self.now);
        match answer {
            Ok(player) => {
                let device = &player["device"];
                if !s.sending { s.volume = if device["type"] == "Computer" && device["supports_volume"] != false { device["volume_percent"].as_i64() } else { None }; }
                s.error = None;
            }
            Err(e) => { s.volume = None; s.error = Some(e); }
        }
        s.reading = false;
    }
    pub fn read_soon(self: &Arc<Self>) { let me = self.clone(); if me.connected() { spawn(move || me.read()); } }

    /// Returns once Spotify has the newest volume asked for. Those in between are skipped.
    pub fn set(&self, percent: i64) -> Res<()> {
        let mut s = lock(&self.now);
        s.want = Some(percent);
        if s.sending {
            while s.sending { s = self.done.wait(s).unwrap_or_else(|e| e.into_inner()); }
            return s.sent.clone().unwrap_or(Ok(()));
        }
        s.sending = true;
        let result = loop {
            let Some(percent) = s.want.take() else { break Ok(()) };
            drop(s);
            let answer = self.call("PUT", &format!("/me/player/volume?volume_percent={}", escape(&percent.to_string())));
            s = lock(&self.now);
            if let Err(e) = answer {
                s.want = None;
                s.volume = None;
                s.error = Some(e.clone());
                break Err(e);
            }
            s.volume = Some(percent);
            s.error = None;
            if s.want.is_some() { drop(s); sleep(GAP); s = lock(&self.now); }
        };
        s.sending = false;
        s.sent = Some(result.clone());
        self.done.notify_all();
        result
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

    pub fn fake(saved: Value, answer: impl Fn(&str, &str, &str) -> (u16, Value) + Send + Sync + 'static) -> (Arc<Spotify>, Seen) {
        let seen: Seen = Arc::default();
        let log = seen.clone();
        (Arc::new(Spotify::with(saved, "http://127.0.0.1:7817/spotify/callback".into(), Box::new(|| {}), Box::new(move |method, url, _, body| {
            lock(&log).push((method.into(), url.into(), body.into()));
            let (code, body) = answer(method, url, body);
            Ok(Answer { code, headers: vec![("retry-after".into(), "7".into())], body: body.to_string().into_bytes() })
        }))), seen)
    }

    #[test]
    fn two_questions_at_once_renew_only_once() {
        let good = Mutex::new((1, "r1".to_string())); // each key to renew with works one time
        let (s, seen) = fake(json!({ "clientId": "c", "refresh": "r1" }), move |_, url, body| {
            if !url.ends_with("/api/token") { return (200, json!({ "device": { "type": "Computer", "volume_percent": 55 } })); }
            let given = body.split('&').find_map(|f| f.strip_prefix("refresh_token=")).unwrap_or("").to_string();
            std::thread::sleep(Duration::from_millis(60));
            let mut good = lock(&good);
            if good.1 != given { return (400, json!({ "error": "invalid_grant" })); }
            *good = (good.0 + 1, format!("r{}", good.0 + 1));
            (200, json!({ "access_token": "a", "refresh_token": good.1, "expires_in": 3600 }))
        });
        std::thread::scope(|all| for _ in 0..4 { all.spawn(|| s.read()); });
        assert!(s.connected(), "and nobody has to sign in again");
        assert_eq!(s.saved()["refresh"], "r2");
        assert_eq!(lock(&seen).iter().filter(|q| q.1.ends_with("/api/token")).count(), 1);
    }

    #[test]
    fn signs_in_renews_and_stops_when_told() {
        let (s, seen) = fake(Value::Null, |_, url, _| match url {
            u if u.ends_with("/api/token") => (200, json!({ "access_token": "a", "refresh_token": "r2", "expires_in": 3600 })),
            u if u.ends_with("/me/player") => (200, json!({ "device": { "type": "Computer", "volume_percent": 55 } })),
            _ => (429, json!({ "error": { "message": "slow down" } })),
        });
        assert!(s.begin("short").is_err());
        let page = s.begin("0123456789abcdef0123456789abcdef").unwrap();
        let state = page.split("state=").nth(1).unwrap().split('&').next().unwrap().to_string();
        assert!(s.finish(|_| Some("wrong".into())).is_err());
        s.finish(|k| Some(if k == "state" { state.clone() } else { "code1".into() })).unwrap();
        let verifier = lock(&seen)[0].2.split("code_verifier=").nth(1).unwrap().to_string();
        assert!(page.contains(&format!("code_challenge={}", base64url(&Sha256::digest(verifier.as_bytes())))));
        assert!(s.connected());
        s.read();
        assert_eq!(s.volume(), Some(55));
        assert_eq!(s.set(20), Err("Spotify: slow down".into()));
        assert_eq!(s.set(30), Err("Spotify asked for a pause".into()));
        assert_eq!(s.volume(), None);
    }

    #[test]
    fn keeps_only_the_newest_volume() {
        let (s, seen) = fake(json!({ "clientId": "c", "refresh": "r" }), |_, url, _| {
            if url.contains("volume") { sleep(150); }
            (200, json!({ "access_token": "a", "expires_in": 3600 }))
        });
        let all: Vec<_> = (1..=5).map(|n| { let s = s.clone(); sleep(15); spawn(move || s.set(n * 10).unwrap()) }).collect();
        for t in all { t.join().unwrap(); }
        let sent: Vec<String> = lock(&seen).iter().filter_map(|(_, url, _)| url.split("percent=").nth(1).map(str::to_string)).collect();
        assert_eq!(sent, ["10", "50"]);
        assert_eq!(s.volume(), Some(50));
    }
}
