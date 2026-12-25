//! Philips Hue Bridge over its local HTTPS API (CLIP v2). Nothing goes to the cloud.
use crate::color::{color_on_map, look, rgb_to_hue, round, spots, Live, Rgb};
use crate::engine::Engine;
use crate::search::{bridge_addresses, Patience};
use crate::util::{base64, compare, effect_time, from_base64, is_ipv4, lock, sleep, text, ticks, Res};
use crate::stream::{Fast, AREAS, MOST};
use crate::web::{connect_unchecked, exchange, Answer, Request};
use native_tls::TlsStream;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const GAP: u64 = 100; // the bridge handles about 10 light commands a second
const LOOK_EVERY: u64 = 10_000;
const REFRESH: u64 = 60_000;
const TIMEOUT: Duration = Duration::from_secs(4);
const SILENT: &str = "No Hue Bridge answers at";
const REFUSED: &str = "Bridge error";
/// Whether the bridge could not do what it was asked, such as for a lamp without power. A remark about a lamp that was off is no refusal.
fn refuses(answer: &Value) -> bool { answer["errors"].as_array().into_iter().flatten().any(|e| !e["description"].as_str().unwrap_or("").contains("soft off")) }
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
        serde_json::from_slice(&self.answer(bridge, method, path, body)?.body).map_err(|_| "Unexpected answer from the bridge".into())
    }

    fn answer(&mut self, bridge: &Value, method: &str, path: &str, body: &str) -> Res<Answer> {
        let ip = bridge["ip"].as_str().unwrap_or("");
        let kept = self.0.take().filter(|(to, _)| to == ip);
        let had = kept.is_some();
        let answer = self.once(kept, bridge, ip, method, path, body);
        if answer.is_err() && had && self.0.is_none() { return self.once(None, bridge, ip, method, path, body); } // the bridge had closed the old connection
        answer
    }

    fn once(&mut self, kept: Option<(String, TlsStream<TcpStream>)>, bridge: &Value, ip: &str, method: &str, path: &str, body: &str) -> Res<Answer> {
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
        if answer.code >= 400 { return Err(format!("{REFUSED} {}", answer.code)); }
        Ok(answer)
    }
}

/// Works only within 30 seconds of someone pressing the button on the bridge.
pub fn pair(ip: &str) -> Res<Value> {
    if !is_ipv4(ip) { return Err("Enter the bridge address as four numbers, such as 192.168.1.20".into()); }
    let (_, certificate) = connect_unchecked(ip, TIMEOUT).map_err(|_| format!("{SILENT} {ip}"))?;
    let mut bridge = json!({ "ip": ip, "cert": pem(&certificate) });
    let answer = Link::default().request(&bridge, "POST", "/api", r#"{"devicetype":"room_lights#pc","generateclientkey":true}"#)?;
    let answer = &answer[0];
    if answer["error"]["type"] == 101 { return Err("Press the round button on the bridge, then try again within 30 seconds.".into()); }
    let Some(key) = answer["success"]["username"].as_str() else {
        return Err(answer["error"]["description"].as_str().unwrap_or("The bridge refused to pair").into());
    };
    bridge["key"] = key.into();
    if let Some(fast) = answer["success"]["clientkey"].as_str() { bridge["stream"] = fast.into(); } // for stream.rs; an old bridge has none
    Ok(bridge)
}

/// The colour of a lamp right now, and how bright in percent. None while it is off.
fn shown(state: &Value, id: &str, x: f64, t: f64, live: &Live, dim: f64) -> Option<(Rgb, f64)> {
    let own = &state["hue"][id];
    if state["power"] != true || own["on"] == false || dim <= 0.0 { return None; }
    let mine = look(state, own);
    let spot = spots(&[x], crate::engine::LAMP_DEPTH, &state["places"][format!("hue/{id}")])[0];
    Some((color_on_map(&mine, &spot, state["flow"].as_str().unwrap_or("right"), t, live), mine.brightness * dim))
}

/// What a lamp should be doing right now, as a CLIP v2 body. `x` is its standard place among the lamps, from left to right.
pub fn target(state: &Value, light: &Value, x: f64, t: f64, live: &Live, dim: f64) -> Value {
    let Some((rgb, strength)) = shown(state, light["id"].as_str().unwrap_or(""), x, t, live, dim) else { return json!({ "on": { "on": false } }) };
    let (xy, level) = rgb_to_hue(rgb);
    let mut body = json!({ "on": { "on": true } });
    // A dark moment in a moving effect stays at the lamp's minimum: switching off and on would flash.
    if light["dimmable"] == true { body["dimming"] = json!({ "brightness": round(level * strength).max(1.0) as i64 }); }
    if let (true, Some((x, y))) = (light["color"] == true, xy) { body["color"] = json!({ "xy": { "x": x, "y": y } }); }
    body
}

/// The same for all the lamps of the fast way, with their brightness in the colour. Each has `at`, its standard place.
pub fn fast_colors(engine: &Engine, lamps: &[Value], live: &Live) -> Vec<Rgb> {
    let ids: Vec<&str> = lamps.iter().map(|l| l["id"].as_str().unwrap_or("")).collect();
    let (now, t) = (ticks(), effect_time());
    let mut colors = engine.glide(now, |state, dim| lamps.iter().zip(&ids).map(|(l, id)| {
        shown(state, id, l["at"].as_f64().unwrap_or(0.5), t, live, dim).map_or([0.0; 3], |(rgb, strength)| rgb.map(|c| c * strength / 100.0))
    }).collect());
    for (color, id) in colors.iter_mut().zip(&ids) {
        if let Some(lit) = engine.blinking(&format!("hue/{id}"), now) { *color = if lit { [255.0; 3] } else { [0.0; 3] }; }
    }
    colors
}

fn used(state: &Value, light: &Value) -> bool { state["hue"][light["id"].as_str().unwrap_or("")]["included"] == true }

/// Whether one of these lamps shows what happens on the PC. Only that is worth the fast way: while it is used, switches
/// and other programs can't steer the lamps.
pub fn following(state: &Value, lamps: &[Value]) -> bool {
    state["power"] == true && lamps.iter().any(|l| {
        let own = &state["hue"][l["id"].as_str().unwrap_or("")];
        own["on"] != false && ["music", "screen", "movie"].contains(&look(state, own).effect.as_str())
    })
}

/// How much a lamp would change, from nothing to a few hundred.
fn change(from: &Value, to: &Value) -> f64 {
    let gap = |part: &str, key: &str| (from[part][key].as_f64().unwrap_or(0.0) - to[part][key].as_f64().unwrap_or(0.0)).abs();
    let tint = |key: &str| (from["color"]["xy"][key].as_f64().unwrap_or(0.0) - to["color"]["xy"][key].as_f64().unwrap_or(0.0)).abs();
    if from["on"] != to["on"] { 200.0 } else { gap("dimming", "brightness") + 300.0 * (tint("x") + tint("y")) }
}

#[derive(Default)]
pub struct Hue {
    pub bridge: Mutex<Value>, // { ip, cert, key } once paired, and for stream.rs { stream: its second key, area }
    lights: Mutex<Vec<Value>>,
    last: Mutex<HashMap<String, (Value, u64)>>, // what each lamp was sent, and when
    resting: Mutex<HashMap<String, u64>>, // lamps that the bridge could not reach or refused, and until when they are left alone
    pub fast: Mutex<Fast>, // the lamps that stream.rs takes care of now
    pub error: Mutex<Option<String>>,
    link: Mutex<Link>,
}

impl Hue {
    pub fn new(bridge: Value) -> Hue { Hue { bridge: Mutex::new(bridge), ..Default::default() } }

    pub fn snapshot(&self) -> Value {
        let bridge = lock(&self.bridge).clone();
        let fast = lock(&self.fast);
        json!({ "paired": bridge["key"].is_string(), "ip": bridge["ip"].as_str().unwrap_or(""), "error": *lock(&self.error), "lights": *lock(&self.lights),
            "quick": bridge["stream"].is_string(), "quickError": fast.error })
    }
    pub fn is_fast(&self) -> bool { lock(&self.fast).area.is_some() }

    pub fn forget(&self) {
        let old = std::mem::replace(&mut *lock(&self.bridge), json!({}));
        if let Some(area) = old["area"].as_str().map(String::from) { // what we made there goes too, when the bridge still answers
            crate::util::spawn(move || { let _ = Link::default().request(&old, "DELETE", &format!("{AREAS}/{area}"), ""); });
        }
        lock(&self.lights).clear();
        *lock(&self.error) = None;
        self.resend(None);
    }

    pub fn request(&self, method: &str, path: &str, body: &str) -> Res<Value> {
        let bridge = lock(&self.bridge).clone();
        lock(&self.link).request(&bridge, method, path, body)
    }

    /// The name that goes with the second key.
    pub fn application(&self) -> Res<String> {
        let bridge = lock(&self.bridge).clone();
        let answer = lock(&self.link).answer(&bridge, "GET", "/auth/v1", "")?;
        Ok(answer.header("hue-application-id").or(bridge["key"].as_str()).unwrap_or("").to_string())
    }

    /// The lamps used here that can be steered the fast way, with their places among all that are used.
    pub fn fast_lamps(&self, engine: &Engine) -> Vec<Value> {
        let lights = lock(&self.lights);
        let mine: Vec<&Value> = engine.with_state(|state| lights.iter().filter(|l| used(state, l)).collect());
        mine.iter().enumerate().filter(|(_, l)| l["fast"].is_string()).take(MOST)
            .map(|(n, l)| json!({ "id": l["id"], "fast": l["fast"], "at": (n as f64 + 0.5) / mine.len() as f64 })).collect()
    }

    pub fn refresh(&self) -> Res<()> {
        let get = |kind: &str| -> Res<Vec<Value>> {
            Ok(self.request("GET", &format!("/clip/v2/resource/{kind}"), "")?["data"].as_array().ok_or("Unexpected answer from the bridge")?.clone())
        };
        let (lights, rooms) = (get("light")?, get("room")?);
        let quick = if lock(&self.bridge)["stream"].is_string() { get("entertainment").unwrap_or_default() } else { Vec::new() };
        let mut found: Vec<Value> = lights.iter().map(|l| {
            let room = rooms.iter().find(|r| r["children"].as_array().is_some_and(|c| c.iter().any(|c| c["rid"] == l["owner"]["rid"])));
            json!({ "id": l["id"], "name": l["metadata"]["name"], "room": room.and_then(|r| r["metadata"]["name"].as_str()).unwrap_or("No room"),
                "color": l["color"].is_object(), "dimmable": l["dimming"].is_object(),
                "fast": quick.iter().find(|q| q["renderer"] == true && q["owner"]["rid"] == l["owner"]["rid"]).map(|q| &q["id"]) })
        }).collect();
        let name = |l: &Value, key: &str| l[key].as_str().unwrap_or("").to_string();
        found.sort_by(|a, b| compare(&name(a, "room"), &name(b, "room")).then_with(|| compare(&name(a, "name"), &name(b, "name"))));
        *lock(&self.lights) = found;
        Ok(())
    }

    /// Forget what was sent to one lamp, or all, so the next pass sends it again.
    pub fn resend(&self, id: Option<&str>) {
        let mut last = lock(&self.last);
        match id { Some(id) => { last.remove(id); lock(&self.resting).remove(id); } None => { last.clear(); lock(&self.resting).clear(); } }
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
        let (mut refreshed, mut looked, mut patience) = (0, 0, Patience::default());
        while engine.running() {
            if !lock(&self.bridge)["key"].is_string() { sleep(1000); continue; }
            let began = ticks();
            match self.pass(engine, live, &mut refreshed, &mut looked) {
                Ok(()) => { patience = Patience::default(); sleep(GAP.saturating_sub(ticks().saturating_sub(began)).max(5)); } // what the bridge needed counts too
                Err(e) => {
                    let gone = e.starts_with(SILENT) || e == ANOTHER;
                    *lock(&self.error) = Some(text(e));
                    refreshed = 0;
                    if gone && patience.is_up(ticks()) && self.find_again(bridge_addresses(), |ip| connect_unchecked(ip, TIMEOUT).ok().map(|(_, certificate)| certificate)) {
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

    /// Updates the lamp that is furthest from what it should show, or has waited longest for it.
    fn pass(&self, engine: &Engine, live: &crate::live::Live, refreshed: &mut u64, looked: &mut u64) -> Res<()> {
        if ticks() - *refreshed > REFRESH {
            self.refresh()?;
            *refreshed = ticks();
            *lock(&self.error) = None;
        }
        if self.is_fast() && ticks() - *looked > LOOK_EVERY { *looked = ticks(); self.still_fast()?; }
        let Some((id, body, sent)) = self.furthest(engine, &live.held_readings()) else { return Ok(()) };
        lock(&self.last).insert(id.clone(), (body, ticks())); // before sending, so that a change of mind meanwhile is not lost
        let answer = self.request("PUT", &format!("/clip/v2/resource/light/{id}"), &sent.to_string());
        let refused = match &answer { Ok(a) => refuses(a), Err(e) => e.starts_with(REFUSED) && !e.ends_with("429") && !e.ends_with("503") }; // those two: the bridge itself is busy
        if refused || answer.is_err() { lock(&self.last).remove(&id); }
        if refused { lock(&self.resting).insert(id, ticks() + REFRESH); } else { answer?; } // one without power must not hold up the others
        Ok(())
    }

    /// The lamp that has to be told something first: its id, what it should show, and the message that says so.
    fn furthest(&self, engine: &Engine, held: &Live) -> Option<(String, Value, Value)> {
        let (now, t, dim) = (ticks(), effect_time(), engine.dim(ticks()));
        let quick = lock(&self.fast).lamps.clone();
        let lights = lock(&self.lights);
        engine.with_state(|state| {
            let mine: Vec<&Value> = lights.iter().filter(|l| used(state, l)).collect();
            let mut worst: Option<(f64, &str, Value, Value)> = None;
            for (n, light) in mine.iter().enumerate() {
                let id = light["id"].as_str().unwrap_or("");
                if quick.iter().any(|q| q == id) || lock(&self.resting).get(id).is_some_and(|until| now < *until) { continue; }
                let blink = engine.blinking(&format!("hue/{id}"), now);
                let mut body = target(state, light, (n as f64 + 0.5) / mine.len() as f64, t, held, dim);
                if let Some(lit) = blink { // a lamp without brightness has only on and off
                    body = json!({ "on": { "on": lit } });
                    if lit && light["dimmable"] == true { body["dimming"] = json!({ "brightness": 100 }); }
                }
                let need = match lock(&self.last).get(id) {
                    Some((last, _)) if *last == body => continue,
                    Some((last, at)) => change(last, &body) + now.saturating_sub(*at) as f64 / 25.0,
                    None => 1000.0,
                };
                if worst.as_ref().is_some_and(|w| w.0 >= need) { continue; }
                let effect = look(state, &state["hue"][id]).effect;
                let mut sent = body.clone();
                sent["dynamics"] = json!({ "duration": if blink.is_some() || effect == "music" { 100 } else if effect != "static" { (mine.len() - quick.len().min(mine.len() - 1)) as u64 * GAP } else { 300 } }); // moving ones glide until their next turn
                worst = Some((need, id, body, sent));
            }
            worst.map(|(_, id, body, sent)| (id.to_string(), body, sent))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_counts_as_refused() {
        let said = |words: &[&str]| refuses(&json!({ "data": [], "errors": words.iter().map(|w| json!({ "description": w })).collect::<Vec<_>>() }));
        assert!(!said(&[]));
        assert!(!refuses(&json!({})));
        assert!(!said(&["device (light) is \"soft off\", command (.dimming.brightness) may not have effect"]));
        assert!(said(&["device (light) has communication issues, command (.on) may not have effect"]));
    }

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
