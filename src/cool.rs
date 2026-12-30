//! Keeps the room from getting warmer than wanted, with the ventilation fan. The fan has no thermometer, so one in the room is read:
//! a Philips Hue sensor, an air conditioner on the Air page, or one in Home Assistant. It can only cool, and only with air that is
//! colder than the room.
use crate::app::{app, save};
use crate::home::is_entity;
use crate::util::{compare, lock, sleep, ticks, Res};
use serde_json::{json, Value};
use std::sync::Mutex;

const LOOK: u64 = 60_000;
const PATIENCE: u64 = 30 * 60_000; // no colder after this long: the air outside is too warm
const REST: u64 = 120 * 60_000;
const LOST: u32 = 10; // looks without an answer before the fan goes back

/// `before`: the speed and airflow the fan had when it was made faster. `todo`: what it has not confirmed yet.
#[derive(Default)]
pub struct Work { before: Value, todo: Vec<Value>, began: Option<(f64, u64)>, rest: u64, silent: u32 }

impl Work {
    fn back(&mut self) {
        let b = std::mem::take(&mut self.before);
        if b.is_null() { return; }
        self.todo = vec![json!({ "mode": b["mode"] }), if b["speed"] == "manual" { json!({ "manual": b["manual"] }) } else { json!({ "speed": b["speed"] }) }];
    }

    /// Decides what the fan has to do, and leaves it in `todo`. `room`: None when the thermometer does not answer.
    pub fn step(&mut self, room: Option<f64>, target: f64, fan: &Value, now: u64) {
        if fan["on"] != true || fan["timer"] != 0 { return; } // off, or a timer such as Night: that counts more
        let fast = fan["speed"] == 3 && fan["mode"] == 0;
        if !self.before.is_null() && !fast { // changed by hand meanwhile: that counts too
            (self.before, self.rest) = (Value::Null, now + REST);
            return;
        }
        let Some(room) = room else {
            self.silent += 1;
            if self.silent >= LOST { self.back(); }
            return;
        };
        self.silent = 0;
        if self.before.is_null() {
            if room < target + 0.3 || now < self.rest || fast { return; }
            self.before = json!({ "speed": fan["speed"], "manual": fan["manual"], "mode": fan["mode"] });
            self.began = Some((room, now));
            self.todo = vec![json!({ "mode": 0 }), json!({ "speed": 3 })]; // straight through, without keeping the warmth
            return;
        }
        let (first, since) = *self.began.get_or_insert((room, now)); // none when KB.Setup was started again meanwhile
        let helpless = now >= since + PATIENCE && room >= first;
        if helpless { self.rest = now + REST; }
        if helpless || room <= target - 0.2 { self.back(); }
    }
}

struct Wish { on: bool, target: f64, from: String }
pub struct Cool { wish: Mutex<Wish>, work: Mutex<Work>, seen: Mutex<(Option<f64>, Option<String>)> }

fn degrees(v: &Value) -> Option<f64> { v.as_f64().filter(|t| (16.0..=28.0).contains(t)).map(|t| (t * 2.0).round() / 2.0) }

impl Cool {
    pub fn new(saved: &Value) -> Cool {
        let from = saved["from"].as_str().unwrap_or("").to_string();
        let work = Work { before: saved["before"].clone(), todo: saved["todo"].as_array().cloned().unwrap_or_default(), ..Work::default() };
        Cool { wish: Mutex::new(Wish { on: saved["on"] == true && !from.is_empty(), target: degrees(&saved["target"]).unwrap_or(22.0), from }), work: Mutex::new(work), seen: Mutex::default() }
    }
    /// With what the fan had before, so that it gets that back when KB.Setup was closed meanwhile.
    pub fn saved(&self) -> Value {
        let (wish, work) = (lock(&self.wish), lock(&self.work));
        json!({ "on": wish.on, "target": wish.target, "from": wish.from, "before": work.before, "todo": work.todo })
    }
    pub fn snapshot(&self) -> Value {
        let (room, error) = lock(&self.seen).clone();
        let busy = !lock(&self.work).before.is_null();
        let wish = lock(&self.wish);
        json!({ "on": wish.on, "target": wish.target, "from": wish.from, "room": room, "error": error, "busy": busy })
    }

    /// One setting at a time: on, target in degrees, or from: which thermometer. That one is only kept when it answers.
    pub fn set(&self, body: &Value) -> Res<()> {
        if let Some(from) = body["from"].as_str() {
            let room = read(from)?;
            *lock(&self.seen) = (Some(room), None);
            lock(&self.wish).from = from.into();
        } else if let Some(target) = degrees(&body["target"]) {
            lock(&self.wish).target = target;
        } else if let Some(on) = body["on"].as_bool() {
            let mut wish = lock(&self.wish);
            if on && wish.from.is_empty() { return Err("Choose a thermometer first".into()); }
            wish.on = on;
            drop(wish);
            let mut work = lock(&self.work);
            work.rest = 0;
            if !on { work.back(); }
        } else {
            return Err("Unknown setting".into());
        }
        Ok(())
    }

    pub fn forget(&self) { *lock(&self.work) = Work::default(); lock(&self.wish).on = false; }

    pub fn run(&self) {
        let mut next = 0;
        loop {
            sleep(5000);
            let fan = &app().fan;
            if lock(&fan.ip).is_empty() { continue; }
            // Sent again until the fan has it. Each is a wish for how it should be, so twice does no harm.
            let todo = lock(&self.work).todo.clone();
            if !todo.is_empty() {
                let sent = todo.iter().take_while(|w| fan.set(w).is_ok()).count();
                let mut work = lock(&self.work);
                if work.todo == todo { work.todo.drain(..sent); }
                drop(work);
                if sent > 0 { save(); } else { sleep(LOOK); }
                continue;
            }
            let from = { let w = lock(&self.wish); if !w.on || ticks() < next { continue; } w.from.clone() };
            next = ticks() + LOOK;
            let room = read(&from);
            *lock(&self.seen) = (room.as_ref().ok().copied(), room.as_ref().err().cloned());
            let status = fan.snapshot()["status"].clone();
            if status.is_null() { continue; }
            let wish = lock(&self.wish);
            if !wish.on { continue; } // turned off while the thermometer was read
            let mut work = lock(&self.work);
            let before = work.before.clone();
            work.step(room.ok(), wish.target, &status, ticks());
            if work.before != before { save(); }
        }
    }
}

// ---- Thermometers ----

/// In degrees Celsius, whatever Home Assistant shows.
pub fn home_degrees(s: &Value) -> Option<f64> {
    let a = &s["attributes"];
    if a["device_class"] != "temperature" { return None; }
    let t: f64 = s["state"].as_str()?.parse().ok().filter(|t: &f64| t.is_finite())?;
    Some(if a["unit_of_measurement"].as_str().is_some_and(|u| u.contains('F')) { (t - 32.0) / 1.8 } else { t })
}
pub fn hue_degrees(s: &Value) -> Option<f64> {
    let t = &s["temperature"];
    if t["temperature_valid"] == false || s["enabled"] == false { return None; }
    t["temperature_report"]["temperature"].as_f64().or(t["temperature"].as_f64())
}

fn hue(kind: &str) -> Res<Vec<Value>> { Ok(app().hue.request("GET", &format!("/clip/v2/resource/{kind}"), "")?["data"].as_array().cloned().unwrap_or_default()) }
fn units() -> Vec<(String, f64)> { app().air.read().as_array().into_iter().flatten().filter_map(|u| Some((u["id"].as_str()?.to_string(), u["status"]["now"].as_f64()?))).collect() }

fn read(from: &str) -> Res<f64> {
    let gone = || "The thermometer does not answer".to_string();
    match from.split_once(':') {
        Some(("hue", id)) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') => hue(&format!("temperature/{id}"))?.first().and_then(hue_degrees).ok_or_else(gone),
        Some(("ha", id)) if is_entity(id) => home_degrees(&app().home.state(id)?).ok_or_else(gone),
        Some(("air", id)) => units().into_iter().find(|u| u.0 == id).map(|u| u.1).ok_or_else(gone),
        _ => Err("Unknown thermometer".into()),
    }
}

/// Every thermometer that answers now. Asked for when the Air page opens.
pub fn thermometers() -> Value {
    let a = app();
    let mut all: Vec<(String, String, f64)> = Vec::new();
    if a.hue.snapshot()["paired"] == true {
        let devices = hue("device").unwrap_or_default();
        for s in hue("temperature").unwrap_or_default() {
            let (Some(id), Some(now)) = (s["id"].as_str(), hue_degrees(&s)) else { continue };
            let name = devices.iter().find(|d| d["id"] == s["owner"]["rid"]).and_then(|d| d["metadata"]["name"].as_str()).unwrap_or("Philips Hue sensor");
            all.push((format!("hue:{id}"), name.into(), now));
        }
    }
    let names = a.air.list();
    for (id, now) in units() {
        let name = names.as_array().into_iter().flatten().find(|u| u["id"] == id.as_str()).and_then(|u| u["name"].as_str()).unwrap_or("Air conditioner");
        all.push((format!("air:{id}"), name.into(), now));
    }
    if a.home.snapshot()["connected"] == true {
        for s in a.home.states().unwrap_or_default() {
            let (Some(id), Some(now)) = (s["entity_id"].as_str().filter(|id| id.starts_with("sensor.") && is_entity(id)), home_degrees(&s)) else { continue };
            all.push((format!("ha:{id}"), s["attributes"]["friendly_name"].as_str().unwrap_or(id).into(), now));
        }
    }
    all.sort_by(|a, b| compare(&a.1, &b.1));
    all.into_iter().map(|(id, name, now)| json!({ "id": id, "name": name.chars().take(60).collect::<String>(), "now": (now * 10.0).round() / 10.0 })).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    const MINUTE: u64 = 60_000;
    fn fan(speed: Value, mode: i64) -> Value { json!({ "on": true, "speed": speed, "manual": 90, "mode": mode, "timer": 0 }) }
    fn todo(w: &mut Work) -> String { json!(std::mem::take(&mut w.todo)).to_string() }

    #[test]
    fn a_warm_room_is_cooled_and_the_fan_gets_its_own_speed_back() {
        let mut w = Work::default();
        w.step(Some(22.2), 22.0, &fan(json!(1), 1), 0);
        assert_eq!(todo(&mut w), "[]", "not for a tenth or two");
        w.step(Some(22.4), 22.0, &fan(json!("manual"), 1), 0);
        assert_eq!(todo(&mut w), r#"[{"mode":0},{"speed":3}]"#);
        w.step(Some(22.0), 22.0, &fan(json!(3), 0), MINUTE);
        assert_eq!(todo(&mut w), "[]", "it goes on until it is a bit below");
        w.step(Some(21.8), 22.0, &fan(json!(3), 0), 2 * MINUTE);
        assert_eq!(todo(&mut w), r#"[{"mode":1},{"manual":90}]"#);
    }

    #[test]
    fn it_stops_when_the_air_outside_does_not_help() {
        let mut w = Work::default();
        w.step(Some(26.0), 22.0, &fan(json!(2), 1), 0);
        w.todo.clear();
        w.step(Some(26.1), 22.0, &fan(json!(3), 0), 29 * MINUTE);
        assert_eq!(todo(&mut w), "[]");
        w.step(Some(26.1), 22.0, &fan(json!(3), 0), 30 * MINUTE);
        assert_eq!(todo(&mut w), r#"[{"mode":1},{"speed":2}]"#);
        w.step(Some(26.1), 22.0, &fan(json!(2), 1), 149 * MINUTE);
        assert_eq!(todo(&mut w), "[]", "and rests");
        w.step(Some(26.1), 22.0, &fan(json!(2), 1), 150 * MINUTE);
        assert_eq!(todo(&mut w), r#"[{"mode":0},{"speed":3}]"#);
    }

    #[test]
    fn what_is_chosen_by_hand_counts_more() {
        let mut w = Work::default();
        for busy in [json!({ "on": false, "timer": 0 }), json!({ "on": true, "timer": 1, "speed": 1, "mode": 1 })] { w.step(Some(30.0), 22.0, &busy, 0); }
        assert_eq!(todo(&mut w), "[]", "off, and at night");
        w.step(Some(30.0), 22.0, &fan(json!(2), 1), 0);
        w.todo.clear();
        w.step(Some(30.0), 22.0, &fan(json!(1), 0), MINUTE);
        w.step(Some(30.0), 22.0, &fan(json!(1), 0), 2 * MINUTE);
        assert_eq!(todo(&mut w), "[]", "made slower by hand: it stays so");
        assert!(w.before.is_null());
    }

    #[test]
    fn a_thermometer_that_falls_silent_does_not_leave_the_fan_at_full_speed() {
        let mut w = Work::default();
        w.step(Some(25.0), 22.0, &fan(json!(2), 1), 0);
        w.todo.clear();
        for n in 1..LOST as u64 { w.step(None, 22.0, &fan(json!(3), 0), n * MINUTE); }
        assert_eq!(todo(&mut w), "[]");
        w.step(None, 22.0, &fan(json!(3), 0), 10 * MINUTE);
        assert_eq!(todo(&mut w), r#"[{"mode":1},{"speed":2}]"#);
    }

    #[test]
    fn thermometers_are_read_in_celsius() {
        let ha = |state: &str, unit: &str| home_degrees(&json!({ "state": state, "attributes": { "device_class": "temperature", "unit_of_measurement": unit } }));
        assert_eq!((ha("21.5", "°C"), ha("unavailable", "°C"), ha("NaN", "°C")), (Some(21.5), None, None));
        assert!((ha("71.6", "°F").unwrap() - 22.0).abs() < 0.01);
        assert_eq!(home_degrees(&json!({ "state": "50", "attributes": { "device_class": "humidity" } })), None);
        assert_eq!(hue_degrees(&json!({ "enabled": true, "temperature": { "temperature": 20.1, "temperature_valid": true, "temperature_report": { "temperature": 20.4 } } })), Some(20.4));
        assert_eq!(hue_degrees(&json!({ "temperature": { "temperature": 20.1, "temperature_valid": false } })), None);
    }

    #[test]
    fn it_needs_a_thermometer_and_keeps_what_the_fan_had() {
        let c = Cool::new(&json!({ "on": true, "target": 99, "before": { "speed": 2, "mode": 1 } }));
        assert_eq!(c.saved()["before"]["speed"], 2);
        assert_eq!((c.snapshot()["on"].clone(), c.snapshot()["target"].clone()), (json!(false), json!(22.0)));
        assert!(c.set(&json!({ "on": true })).is_err() && c.set(&json!({ "target": 40 })).is_err() && c.set(&json!({ "from": "hue:../light" })).is_err());
        c.set(&json!({ "target": 20.4 })).unwrap();
        assert_eq!(c.snapshot()["target"], 20.5);
    }
}
