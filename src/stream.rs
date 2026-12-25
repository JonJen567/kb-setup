//! Hue lamps as quick as everything else. One by one over its ordinary way, the bridge takes about ten changes a second
//! for all lamps together. For effects that follow the PC, this sends all of them at once, 25 times a second, over the way
//! Philips made for it: an "entertainment area" on the bridge and an encrypted connection (dtls.rs).
//! It needs a second key that the bridge only gives while pairing. Without it, everything works as before.
use crate::color::{rgb_to_hue, Rgb};
use crate::dtls::Dtls;
use crate::engine::Engine;
use crate::hue::{fast_colors, following, Hue};
use crate::live::Live;
use crate::util::{lock, sleep, ticks, Res};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub const PORT: u16 = 2100;
pub const MOST: usize = 10; // lamps in one area
const TURN: u64 = 40;       // the bridge passes 25 changes a second on to the lamps
const REST: u64 = 60_000;   // after it failed, or another program took the lamps
const SLEPT: u64 = 5000;    // no message for so long: the PC was asleep. The bridge ends the connection by itself after ten seconds
pub const AREAS: &str = "/clip/v2/resource/entertainment_configuration";

/// One message: the colour of each channel as Hue's x, y and brightness, from 0 to 65535.
pub fn packet(area: &str, turn: u8, colors: &[(u8, Rgb)]) -> Vec<u8> {
    let mut out = [b"HueStream", &[2, 0, turn, 0, 0, 1, 0][..], area.as_bytes()].concat(); // version 2.0, its number, colours as x and y
    for (channel, rgb) in colors {
        let (xy, level) = rgb_to_hue(*rgb);
        let (x, y) = xy.unwrap_or((0.3127, 0.329)); // black has no colour: white, at no brightness
        out.push(*channel);
        for v in [x, y, level] { out.extend(((v.clamp(0.0, 1.0) * 65535.0) as u16).to_be_bytes()); }
    }
    out
}

/// Which of these lamps (by the name of their fast part) each channel of an area belongs to.
fn channels(area: &Value, lamps: &[Value]) -> Vec<(u8, usize)> {
    area["channels"].as_array().into_iter().flatten().filter_map(|c| {
        let lamp = lamps.iter().position(|l| c["members"].as_array().is_some_and(|m| m.iter().any(|m| m["service"]["rid"] == l["fast"])))?;
        Some((c["channel_id"].as_u64()? as u8, lamp))
    }).collect()
}

/// Whether an area has exactly these lamps. With fewer, some would lag; with more, we would hold lamps that are not ours.
fn has_just(area: &Value, lamps: &[Value]) -> bool {
    let within: BTreeSet<&str> = area["channels"].as_array().into_iter().flatten()
        .flat_map(|c| c["members"].as_array().into_iter().flatten()).filter_map(|m| m["service"]["rid"].as_str()).collect();
    within == lamps.iter().filter_map(|l| l["fast"].as_str()).collect()
}

impl Hue {
    /// The area on the bridge for these lamps: one the owner made, or our own.
    fn area(&self, lamps: &[Value]) -> Res<Value> {
        let list = self.request("GET", AREAS, "")?["data"].as_array().cloned().unwrap_or_default();
        if let Some(area) = list.iter().find(|a| has_just(a, lamps)) { return Ok(area.clone()); }
        let own = lock(&self.bridge)["area"].as_str().unwrap_or("").to_string();
        if list.iter().any(|a| a["id"] == own.as_str()) { self.request("DELETE", &format!("{AREAS}/{own}"), "")?; } // the one we made for other lamps
        let places: Vec<Value> = lamps.iter().enumerate().map(|(n, l)| {
            let at = json!({ "x": 2.0 * (n as f64 + 0.5) / lamps.len() as f64 - 1.0, "y": 0.8, "z": 0.0 }); // only apart: where they stand is our own map's work
            json!({ "service": { "rid": l["fast"], "rtype": "entertainment" }, "positions": [at] })
        }).collect();
        let body = json!({ "type": "entertainment_configuration", "metadata": { "name": "KB.Setup" }, "configuration_type": "screen",
            "stream_proxy": { "mode": "auto" }, "locations": { "service_locations": places } });
        let made = self.request("POST", AREAS, &body.to_string()).map_err(|_| "Make an entertainment area with these lamps in the Hue app, for quicker lamps")?;
        let id = made["data"][0]["rid"].as_str().ok_or("Unexpected answer from the bridge")?;
        lock(&self.bridge)["area"] = id.into();
        self.request("GET", &format!("{AREAS}/{id}"), "")?["data"].get(0).cloned().ok_or("Unexpected answer from the bridge".into())
    }

    /// Whether the area still listens to us. Someone may have chosen a scene on the wall, or started another program.
    pub fn still_fast(&self) -> Res<()> {
        let Some(area) = lock(&self.fast).area.clone() else { return Ok(()) };
        let answer = self.request("GET", &format!("{AREAS}/{area}"), "")?;
        if answer["data"][0]["status"] == "inactive" { lock(&self.fast).area = None; }
        Ok(())
    }

    /// Runs beside the ordinary way, which leaves the lamps alone that are in `fast.lamps`.
    pub fn run_fast(&self, engine: &Engine, live: &Live, port: u16, save: fn()) {
        let (mut wait, mut woke) = (0, None);
        while engine.running() {
            if ticks() < wait || !lock(&self.bridge)["stream"].is_string() { sleep(200); continue; }
            let lamps = self.fast_lamps(engine);
            if !self.wants_fast(engine, &lamps) { sleep(200); continue; }
            let before = lock(&self.bridge)["area"].clone();
            let end = self.hold(engine, live, &lamps, port);
            let held = std::mem::take(&mut *lock(&self.fast));
            for lamp in held.lamps { self.resend(Some(&lamp)); } // they went back to how they were
            lock(&self.fast).error = end.as_ref().err().cloned();
            match end {
                Ok(End::Slept) => woke = Some(ticks()),
                Ok(End::Done) => {}
                Err(_) => wait = ticks() + if woke.is_some_and(|w| ticks() < w + REST) { SLEPT } else { REST }, // after sleep, the network needs a moment
            }
            if lock(&self.bridge)["area"] != before { save(); }
        }
    }
    fn wants_fast(&self, engine: &Engine, lamps: &[Value]) -> bool { engine.with_state(|s| following(s, lamps)) && engine.dim(ticks()) > 0.0 }

    /// Whether the fast way ends before its next message, and why. `gap` is how long ago the last one went out.
    fn ends(&self, engine: &Engine, lamps: &[Value], key: &Value, turn: u8, gap: u64) -> Res<Option<End>> {
        if gap > SLEPT { return Ok(Some(End::Slept)); } // asked first: after sleep the bridge has let go as well, but no other program is to blame
        if lock(&self.fast).area.is_none() { return Err("Another program steers these lamps now".into()); }
        let done = turn % 8 == 0 && (self.fast_lamps(engine) != lamps || !self.wants_fast(engine, lamps) || lock(&self.bridge)["stream"] != *key);
        Ok(done.then_some(End::Done))
    }

    fn hold(&self, engine: &Engine, live: &Live, lamps: &[Value], port: u16) -> Res<End> {
        let area = self.area(lamps)?;
        if area["status"] == "active" { return Err("Another program steers these lamps now".into()); }
        let (id, channels) = (area["id"].as_str().unwrap_or("").to_string(), channels(&area, lamps));
        let path = format!("{AREAS}/{id}");
        self.request("PUT", &path, r#"{"action":"start"}"#)?;
        let end = self.stream(engine, live, lamps, &id, &channels, port);
        let _ = self.request("PUT", &path, r#"{"action":"stop"}"#);
        end
    }

    fn stream(&self, engine: &Engine, live: &Live, lamps: &[Value], area: &str, channels: &[(u8, usize)], port: u16) -> Res<End> {
        let bridge = lock(&self.bridge).clone();
        let text = bridge["stream"].as_str().unwrap_or("");
        let key: Vec<u8> = (0..text.len() / 2).filter_map(|i| u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok()).collect();
        let mut link = Dtls::connect(bridge["ip"].as_str().unwrap_or(""), port, &self.application()?, &key)?;
        *lock(&self.fast) = Fast { lamps: lamps.iter().filter_map(|l| l["id"].as_str()).map(String::from).collect(), area: Some(area.into()), error: None };
        let (mut turn, mut last) = (0u8, ticks());
        while engine.running() {
            let began = ticks();
            if let Some(end) = self.ends(engine, lamps, &bridge["stream"], turn, began - last)? { return Ok(end); }
            last = began;
            let colors = fast_colors(engine, lamps, &live.readings());
            link.send(&packet(area, turn, &channels.iter().map(|(channel, lamp)| (*channel, colors[*lamp])).collect::<Vec<_>>()))?;
            turn = turn.wrapping_add(1);
            sleep(TURN.saturating_sub(ticks().saturating_sub(began)).max(5));
        }
        Ok(End::Done)
    }
}
#[derive(Debug, PartialEq)]
enum End { Done, Slept }

/// What the fast way is doing.
#[derive(Default)]
pub struct Fast { pub lamps: Vec<String>, pub area: Option<String>, pub error: Option<String> }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_has_philips_shape() {
        let area = "1a8d99cc-967b-44f2-9202-43f976c0fa6b";
        let p = packet(area, 7, &[(0, [255.0, 0.0, 0.0]), (3, [0.0; 3])]);
        assert_eq!(p.len(), 16 + 36 + 2 * 7);
        assert_eq!(&p[..16], b"HueStream\x02\x00\x07\x00\x00\x01\x00");
        assert_eq!(&p[16..52], area.as_bytes());
        assert_eq!((p[52], p[59]), (0, 3));
        let at = |i: usize| u16::from_be_bytes([p[i], p[i + 1]]) as f64 / 65535.0;
        assert!((at(53) - 0.64).abs() < 0.01 && (at(55) - 0.33).abs() < 0.01 && at(57) == 1.0, "red, full");
        assert_eq!(at(64), 0.0, "black is dark");
    }

    #[test]
    fn an_area_fits_only_with_exactly_our_lamps() {
        let area = |ids: &[&str]| json!({ "channels": ids.iter().enumerate().map(|(n, id)| json!({ "channel_id": n, "members": [{ "service": { "rid": id, "rtype": "entertainment" }, "index": 0 }] })).collect::<Vec<_>>() });
        let lamps = [json!({ "id": "1", "fast": "a" }), json!({ "id": "2", "fast": "b" })];
        assert!(has_just(&area(&["b", "a"]), &lamps));
        assert!(!has_just(&area(&["a"]), &lamps) && !has_just(&area(&["a", "b", "c"]), &lamps));
        assert_eq!(channels(&area(&["b", "a", "a"]), &lamps), [(0, 1), (1, 0), (2, 0)], "a long strip has several channels");
    }

    #[test]
    fn sleep_is_no_other_program() {
        let hue = Hue::new(json!({ "stream": "ab" }));
        let engine = Engine::new(&json!({ "power": true }), Default::default());
        let ends = |gap| hue.ends(&engine, &[], &json!("ab"), 1, gap);
        assert_eq!(ends(40), Err("Another program steers these lamps now".into()));
        assert_eq!(ends(3_600_000), Ok(Some(End::Slept)), "the bridge let go during the night");
        lock(&hue.fast).area = Some("a".into());
        assert_eq!((ends(40), ends(3_600_000)), (Ok(None), Ok(Some(End::Slept))));
    }

    /// Against a stand-in for a bridge on this PC. Writes when each beat came, to compare with what the bridge heard.
    #[test]
    #[ignore]
    fn beats_for_a_stand_in() {
        use std::sync::Arc;
        let folder = std::env::var("STANDIN").unwrap();
        let cert = std::fs::read_to_string(format!("{folder}/cert.pem")).unwrap().replace('\r', "");
        let hue: &'static Hue = Box::leak(Box::new(Hue::new(json!({ "ip": "127.0.0.1", "cert": cert, "key": "k", "stream": std::env::var("QUICK").ok() }))));
        let lamps: serde_json::Map<String, Value> = (0..6).map(|n| (format!("lamp{n}"), json!({ "included": true }))).collect();
        let live: &'static Arc<Live> = Box::leak(Box::new(Arc::new(Live::default())));
        let engine: &'static Arc<Engine> = Box::leak(Box::new(Engine::new(&json!({ "power": true, "effect": "music", "brightness": 100, "hue": lamps }), live.clone())));
        std::thread::spawn(|| hue.run(engine, live));
        std::thread::spawn(|| hue.run_fast(engine, live, 2100, || {}));
        let mut beats = String::new();
        sleep(3000);
        for n in 0..40u64 {
            beats += &format!("{}\n", crate::util::now()); // the real time, as the bridge writes it too
            for k in 0..15 + n % 4 { live.pretend(if k == 0 { 1.0 } else { 0.0 }); sleep(40); }
        }
        std::fs::write(format!("{folder}/beats.txt"), beats).unwrap();
        engine.stop();
        sleep(1500);
    }
}
