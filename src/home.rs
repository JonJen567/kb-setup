//! Home Assistant (home-assistant.io), for owners who have it: it knows air conditioners, fans, plugs and lamps of nearly
//! every brand, and this app then needs no driver of its own for them. Its REST API, with a token its owner makes.
use crate::util::{lock, text, Res};
use crate::web::{connect, exchange, local_at, Request};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);

/// "http://homeassistant.local:8123" in parts: whether it is encrypted, the name and the port.
pub fn parts(url: &str) -> Option<(bool, String, u16)> {
    let (safe, rest) = url.trim().trim_end_matches('/').split_once("://").map(|(s, r)| (s.eq_ignore_ascii_case("https"), r)).unwrap_or((false, url.trim().trim_end_matches('/')));
    let (host, port) = match rest.split_once(':') { Some((h, p)) => (h, p.parse().ok()?), None => (rest, if safe { 443 } else { 8123 }) };
    let fine = !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    fine.then(|| (safe, host.to_string(), port))
}

#[derive(Default)]
pub struct Home { pub place: Mutex<Value> } // { url, token } once connected

impl Home {
    pub fn new(place: Value) -> Home { Home { place: Mutex::new(place) } }
    pub fn snapshot(&self) -> Value { let p = lock(&self.place); json!({ "connected": p["token"].is_string(), "url": p["url"].as_str().unwrap_or("") }) } // never the token

    fn ask(place: &Value, method: &str, path: &str, body: &str) -> Res<Value> {
        let (url, token) = (place["url"].as_str().unwrap_or(""), place["token"].as_str().ok_or("Home Assistant is not connected")?);
        let (safe, host, port) = parts(url).ok_or("Enter the address as http://homeassistant.local:8123")?;
        let key = format!("Bearer {token}");
        let headers = [("Connection", "close"), ("Authorization", key.as_str()), ("Content-Type", "application/json")];
        let request = Request { method, path, headers: &headers, body };
        const MOST: usize = 20_000_000;
        let silent = |_| "Home Assistant does not answer".to_string();
        let answer = if safe { exchange(&mut connect_at(&host, port).map_err(silent)?, &format!("{host}:{port}"), &request, MOST) } else { local_at(&host, port, &request, TIMEOUT, MOST) }.map_err(silent)?;
        match answer.code {
            200 | 201 => serde_json::from_slice(&answer.body).map_err(text),
            401 => Err("Home Assistant refused the token".into()),
            404 => Err("Home Assistant no longer knows it".into()),
            code => Err(format!("Home Assistant refused with code {code}")),
        }
    }

    /// Keeps the address and token only when they work.
    pub fn connect(&self, url: &str, token: &str) -> Res<()> {
        if parts(url).is_none() { return Err("Enter the address as http://homeassistant.local:8123".into()); }
        if token.len() < 20 || !token.bytes().all(|b| b.is_ascii_graphic()) { return Err("Paste the whole token".into()); }
        let place = json!({ "url": url.trim().trim_end_matches('/'), "token": token });
        Home::ask(&place, "GET", "/api/", "")?;
        *lock(&self.place) = place;
        Ok(())
    }
    fn now(&self) -> Value { lock(&self.place).clone() }
    pub fn state(&self, entity: &str) -> Res<Value> { Home::ask(&self.now(), "GET", &format!("/api/states/{entity}"), "") }
    pub fn states(&self) -> Res<Vec<Value>> { Ok(Home::ask(&self.now(), "GET", "/api/states", "")?.as_array().cloned().unwrap_or_default()) }
    pub fn call(&self, domain: &str, service: &str, order: &Value) -> Res<()> { Home::ask(&self.now(), "POST", &format!("/api/services/{domain}/{service}"), &order.to_string()).map(|_| ()) }
}
fn connect_at(host: &str, port: u16) -> Res<native_tls::TlsStream<std::net::TcpStream>> { connect(host, port, TIMEOUT) }

/// What this app can use of it: lamps for the lights, the rest for the air.
pub fn useful(states: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = states.iter().filter_map(|s| {
        let entity = s["entity_id"].as_str()?;
        let domain = entity.split('.').next()?;
        if !["light", "climate", "fan", "humidifier", "switch"].contains(&domain) || !is_entity(entity) { return None; }
        let modes: Vec<&str> = s["attributes"]["supported_color_modes"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let name: String = s["attributes"]["friendly_name"].as_str().unwrap_or(entity).chars().take(40).collect();
        Some(json!({ "entity": entity, "domain": domain, "name": name,
            "color": modes.iter().any(|m| ["hs", "xy", "rgb", "rgbw", "rgbww"].contains(m)), "dimmable": modes.iter().any(|m| *m != "onoff") }))
    }).collect();
    out.sort_by(|a, b| (a["domain"].as_str(), a["name"].as_str()).cmp(&(b["domain"].as_str(), b["name"].as_str())));
    out
}
pub fn is_entity(id: &str) -> bool { id.len() <= 120 && id.split_once('.').is_some_and(|(d, n)| [d, n].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))) }
