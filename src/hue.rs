//! Philips Hue Bridge over its local HTTPS API (CLIP v2). Nothing goes to the cloud.
use crate::color::{color_on_map, look, rgb_to_hue, round, spots, Live};
use crate::engine::Engine;
use crate::search::{bridge_addresses, Patience};
use crate::util::{base64, compare, from_base64, is_ipv4, lock, now, sleep, text, Res};
use crate::web::{connect_unchecked, exchange, Request};
use native_tls::TlsStream;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const GAP: u64 = 110; // the bridge handles about 10 light commands a second
const REFRESH: u64 = 60_000;
const TIMEOUT: Duration = Duration::from_secs(4);
const SILENT: &str = "No Hue Bridge answers at";
const ANOTHER: &str = "This is not the bridge that was paired. Pair again.";

/// The bridge's certificate is not from a public authority, so it is read once
/// when pairing and every later connection must present the same one.
pub fn pem(der: &[u8]) -> String {
    let b64 = base64(der);
    let lines: Vec<&str> = b64.as_bytes().chunks(64).map(|l| std::str::from_utf8(l).unwrap_or("")).collect();
    format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", lines.join("\n"))
}
pub fn der(pem: &str) -> Vec<u8> { from_base64(&pem.lines().filter(|l| !l.starts_with("-----")).collect::<String>()) }

/// One connection to the bridge, opened when needed and kept for the next request.
#[derive(Default)]
struct Link(Option<(String, TlsStream<TcpStream>)>);
impl Link {
    fn request(&mut self, bridge: &Value, method: &str, path: &str, body: &str) -> Res<Value> {
        let ip = bridge["ip"].as_str().unwrap_or("");
        let kept = self.0.take().filter(|(to, _)| to == ip);
        let had = kept.is_some();
        let answer = self.once(kept, bridge, ip, method, path, body);
        if answer.is_err() && had && self.0.is_none() { return self.once(None, bridge, ip, method, path, body); } // the bridge had closed the old connection
        answer
    }

    fn once(&mut self, kept: Option<(String, TlsStream<TcpStream>)>, bridge: &Value, ip: &str, method: &str, path: &str, body: &str) -> Res<Value> {
        let mut stream = match kept {
            Some((_, stream)) => stream,
            None => {
                let (stream, certificate) = connect_unchecked(ip, TIMEOUT).map_err(|_| format!("{SILENT} {ip}"))?;
                if certificate != der(bridge["cert"].as_str().unwrap_or("")) { return Err(ANOTHER.into()); }
                stream
            }
        };
        let mut headers = vec![("Content-Type", "application/json")];
        if let Some(key) = bridge["key"].as_str() { headers.push(("hue-application-key", key)); }
        let answer = exchange(&mut stream, ip, &Request { method, path, headers: &headers, body }, 8 << 20).map_err(|_| "The bridge did not answer")?;
        if answer.header("connection").is_none_or(|c| !c.eq_ignore_ascii_case("close")) { self.0 = Some((ip.into(), stream)); }
        if answer.code == 403 { return Err("The bridge no longer accepts this app. Pair again.".into()); }
        if answer.code >= 400 { return Err(format!("Bridge error {}", answer.code)); }
        serde_json::from_slice(&answer.body).map_err(|_| "Unexpected answer from the bridge".into())
    }
}

/// Works only within 30 seconds of someone pressing the button on the bridge.
pub fn pair(ip: &str) -> Res<Value> {
    if !is_ipv4(ip) { return Err("Enter the bridge address as four numbers, such as 192.168.1.20".into()); }
    let (_, certificate) = connect_unchecked(ip, TIMEOUT).map_err(|_| format!("{SILENT} {ip}"))?;
    let mut bridge = json!({ "ip": ip, "cert": pem(&certificate) });
    let answer = Link::default().request(&bridge, "POST", "/api", r#"{"devicetype":"room_lights#pc"}"#)?;
    let answer = &answer[0];
    if answer["error"]["type"] == 101 { return Err("Press the round button on the bridge, then choose Pair within 30 seconds.".into()); }
    let Some(key) = answer["success"]["username"].as_str() else {
        return Err(answer["error"]["description"].as_str().unwrap_or("The bridge refused to pair").into());
    };
    bridge["key"] = key.into();
    Ok(bridge)
}

/// What a lamp should be doing right now, as a CLIP v2 body. `x` is its standard place among the lamps, from left to right.
pub fn target(state: &Value, light: &Value, x: f64, t: f64, live: &Live, dim: f64) -> Value {
    let own = &state["hue"][light["id"].as_str().unwrap_or("")];
    if state["power"] != true || own["on"] == false || dim <= 0.0 { return json!({ "on": { "on": false } }); }
    let mine = look(state, own);
    let spot = spots(&[x], crate::engine::LAMP_DEPTH, &state["places"][format!("hue/{}", light["id"].as_str().unwrap_or(""))])[0];
    let (xy, level) = rgb_to_hue(color_on_map(&mine, &spot, state["flow"].as_str().unwrap_or("right"), t, live));
    let mut body = json!({ "on": { "on": true } });
    // A dark moment in a moving effect stays at the lamp's minimum: switching off and on would flash.
    if light["dimmable"] == true { body["dimming"] = json!({ "brightness": round(level * mine.brightness * dim).max(1.0) as i64 }); }
    if let (true, Some((x, y))) = (light["color"] == true, xy) { body["color"] = json!({ "xy": { "x": x, "y": y } }); }
    body
}

#[derive(Default)]
pub struct Hue {
    pub bridge: Mutex<Value>, // { ip, cert, key } once paired
    lights: Mutex<Vec<Value>>,
    last: Mutex<HashMap<String, Value>>, // what each lamp was sent
    pub error: Mutex<Option<String>>,
    link: Mutex<Link>,
}

impl Hue {
    pub fn new(bridge: Value) -> Hue { Hue { bridge: Mutex::new(bridge), ..Default::default() } }

    pub fn snapshot(&self) -> Value {
        let bridge = lock(&self.bridge).clone();
        json!({ "paired": bridge["key"].is_string(), "ip": bridge["ip"].as_str().unwrap_or(""), "error": *lock(&self.error), "lights": *lock(&self.lights) })
    }

    pub fn forget(&self) {
        *lock(&self.bridge) = json!({});
        lock(&self.lights).clear();
        *lock(&self.error) = None;
        self.resend(None);
    }

    fn request(&self, method: &str, path: &str, body: &str) -> Res<Value> {
        let bridge = lock(&self.bridge).clone();
        lock(&self.link).request(&bridge, method, path, body)
    }

    pub fn refresh(&self) -> Res<()> {
        let get = |kind: &str| -> Res<Vec<Value>> {
            Ok(self.request("GET", &format!("/clip/v2/resource/{kind}"), "")?["data"].as_array().ok_or("Unexpected answer from the bridge")?.clone())
        };
        let (lights, rooms) = (get("light")?, get("room")?);
        let mut found: Vec<Value> = lights.iter().map(|l| {
            let room = rooms.iter().find(|r| r["children"].as_array().is_some_and(|c| c.iter().any(|c| c["rid"] == l["owner"]["rid"])));
            json!({ "id": l["id"], "name": l["metadata"]["name"], "room": room.and_then(|r| r["metadata"]["name"].as_str()).unwrap_or("No room"),
                "color": l["color"].is_object(), "dimmable": l["dimming"].is_object() })
        }).collect();
        let name = |l: &Value, key: &str| l[key].as_str().unwrap_or("").to_string();
        found.sort_by(|a, b| compare(&name(a, "room"), &name(b, "room")).then_with(|| compare(&name(a, "name"), &name(b, "name"))));
        *lock(&self.lights) = found;
        Ok(())
    }

    /// Forget what was sent to one lamp, or all, so the next pass sends it again.
    pub fn resend(&self, id: Option<&str>) {
        let mut last = lock(&self.last);
        match id { Some(id) => { last.remove(id); } None => last.clear() }
    }

    /// The bridge has a new address when the router gave it one. Only the one that was paired has its certificate, and
    /// nothing but that is read from the others.
    fn find_again(&self, addresses: Vec<String>, certificate_at: impl Fn(&str) -> Option<Vec<u8>>) -> bool {
        let old = lock(&self.bridge).clone();
        let paired = der(old["cert"].as_str().unwrap_or(""));
        let Some(ip) = addresses.into_iter().find(|ip| !paired.is_empty() && certificate_at(ip).as_ref() == Some(&paired)) else { return false };
        let mut bridge = lock(&self.bridge);
        if *bridge != old || old["ip"] == ip.as_str() { return false; } // paired or removed meanwhile, or it is back where it was
        bridge["ip"] = ip.into();
        true
    }

    pub fn run(&self, engine: &Arc<Engine>, live: &crate::live::Live) {
        let (mut refreshed, mut next, mut patience) = (0, 0, Patience::default());
        while engine.running() {
            if !lock(&self.bridge)["key"].is_string() { sleep(1000); continue; }
            match self.pass(engine, live, &mut refreshed, &mut next) {
                Ok(()) => { patience = Patience::default(); sleep(GAP); }
                Err(e) => {
                    let gone = e.starts_with(SILENT) || e == ANOTHER;
                    *lock(&self.error) = Some(text(e));
                    refreshed = 0;
                    if gone && patience.is_up(now()) && self.find_again(bridge_addresses(), |ip| connect_unchecked(ip, TIMEOUT).ok().map(|(_, certificate)| certificate)) {
                        eprintln!("{} The Hue Bridge has a new address", crate::win::clock().0);
                        self.resend(None);
                        crate::app::save();
                        continue;
                    }
                    sleep(3000);
                }
            }
        }
    }

    /// Updates the first lamp, after the one before, that shows something else than it should.
    fn pass(&self, engine: &Engine, live: &crate::live::Live, refreshed: &mut u64, next: &mut usize) -> Res<()> {
        if now() - *refreshed > REFRESH {
            self.refresh()?;
            *refreshed = now();
            *lock(&self.error) = None;
        }
        let (state, dim, calm) = (engine.state(), engine.dim(now()), live.calm_readings());
        let mine: Vec<Value> = lock(&self.lights).iter().filter(|l| state["hue"][l["id"].as_str().unwrap_or("")]["included"] == true).cloned().collect();
        for i in 0..mine.len() {
            let n = (*next + i) % mine.len();
            let id = mine[n]["id"].as_str().unwrap_or("");
            let blink = engine.blinking(&format!("hue/{id}"), now());
            let mut body = target(&state, &mine[n], (n as f64 + 0.5) / mine.len() as f64, now() as f64 / 1000.0, &calm, dim);
            if let Some(lit) = blink { // a lamp without brightness has only on and off
                body = json!({ "on": { "on": lit } });
                if lit && mine[n]["dimmable"] == true { body["dimming"] = json!({ "brightness": 100 }); }
            }
            if lock(&self.last).get(id) == Some(&body) { continue; }
            let moving = look(&state, &state["hue"][id]).effect != "static";
            let mut sent = body.clone();
            sent["dynamics"] = json!({ "duration": if blink.is_some() { 100 } else if moving { (mine.len() as u64 * GAP).max(400) } else { 300 } });
            lock(&self.last).insert(id.into(), body); // before sending, so that a change of mind meanwhile is not lost
            if let Err(e) = self.request("PUT", &format!("/clip/v2/resource/light/{id}"), &sent.to_string()) {
                lock(&self.last).remove(id);
                return Err(e);
            }
            *next = n + 1;
            break;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_paired_bridge_is_found_again() {
        let hue = Hue::new(json!({ "ip": "192.168.1.9", "cert": pem(b"mine"), "key": "k" }));
        let at = |ip: &str| match ip { "192.168.1.20" => Some(b"another".to_vec()), "192.168.1.30" => Some(b"mine".to_vec()), _ => None };
        assert!(!hue.find_again(vec!["192.168.1.10".into(), "192.168.1.20".into()], at));
        assert_eq!(lock(&hue.bridge)["ip"], "192.168.1.9");
        assert!(hue.find_again(vec!["192.168.1.20".into(), "192.168.1.30".into()], at));
        assert_eq!(*lock(&hue.bridge), json!({ "ip": "192.168.1.30", "cert": pem(b"mine"), "key": "k" }));
        assert!(!hue.find_again(vec!["192.168.1.30".into()], at), "it is there already");
        assert!(!Hue::new(json!({})).find_again(vec!["192.168.1.30".into()], |_| Some(Vec::new())));
        let mut patience = Patience::default();
        let looks = (0..1_000_000u64).step_by(1000).filter(|now| patience.is_up(*now)).count();
        assert!((8..=12).contains(&looks), "{looks}");
    }
}
