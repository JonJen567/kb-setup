//! What moves, heats, cools or dries the air: air conditioners, fans and whatever hangs on a smart plug. Each one is added by
//! its owner, and is only asked how it is while its page is open.
//! Daikin: the local web pages of its Wi-Fi adapter, as described by the "daikin-control" project. Gree and its many other
//! names: JSON over UDP 7000, as described by the "gree-remote" project. Plugs: Shelly and Tasmota. All others: Home Assistant.
//! The first-generation Blauberg fan has a driver of its own, in fan.rs.
use crate::home::Home;
use crate::util::{base64, from_base64, is_home_ip, lock, now, text, Res};
use crate::web::local;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::net::UdpSocket;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FRESH: u64 = 2500;

/// A unit is kept as { id, brand, ip, name } and what its kind needs besides. What it says about itself has the same form for
/// all, with only what it can do: on, now, outside, humidity, target with min, max and step, mode with modes, fan with fans,
/// swing, and level in percent.
pub fn knows(brand: &str) -> bool { ["daikin", "gree", "plug"].contains(&brand) }

pub fn meet(brand: &str, ip: &str) -> Res<Value> {
    if !is_home_ip(ip) { return Err("Enter the address as four numbers, such as 192.168.1.20".into()); }
    let spec = |name: &str, kind: &str| json!({ "id": format!("{brand}-{}", ip.replace('.', "-")), "brand": brand, "ip": ip, "name": name.trim().chars().take(40).collect::<String>(), "kind": kind });
    match brand {
        "daikin" => {
            let about = daikin(ip, "/common/basic_info")?;
            let name = about.get("name").map(|n| crate::util::unescape(n)).filter(|n| !n.trim().is_empty());
            daikin(ip, "/aircon/get_control_info")?; // newer adapters have left this way out
            Ok(spec(name.as_deref().unwrap_or("Daikin"), "ac"))
        }
        "gree" => {
            let found = Gree::meet(ip)?;
            let mut s = spec(if found.1.is_empty() { "Air conditioner" } else { &found.1 }, "ac");
            (s["mac"], s["key"]) = (found.0.into(), found.2.into());
            Ok(s)
        }
        "plug" => {
            let (kind, name) = plug_kind(ip)?;
            let mut s = spec(&name, "plug");
            s["plug"] = kind.into();
            plug(&s, None)?;
            Ok(s)
        }
        _ => Err("Unknown kind of device".into()),
    }
}

/// The maker's own number of what is at this address.
pub fn maker_number(spec: &Value, ip: &str) -> Option<String> {
    match spec["brand"].as_str()? {
        "daikin" => daikin(ip, "/common/basic_info").ok()?.remove("mac"),
        "gree" => Gree::who(ip).ok()?["mac"].as_str().map(str::to_string),
        "plug" if spec["plug"] == "tasmota" => get(ip, "/cm?cmnd=Status%205")?["StatusNET"]["Mac"].as_str().map(str::to_string),
        "plug" => get(ip, "/shelly")?["mac"].as_str().map(str::to_string),
        _ => None,
    }
}

fn read(spec: &Value, home: &Home) -> Res<Value> {
    let ip = spec["ip"].as_str().unwrap_or("");
    match spec["brand"].as_str().unwrap_or("") {
        "daikin" => Ok(daikin_status(&daikin(ip, "/aircon/get_control_info")?, &daikin(ip, "/aircon/get_sensor_info").unwrap_or_default())),
        "gree" => Gree::of(spec).status(),
        "plug" => plug_status(spec),
        "ha" => home_status(&home.state(spec["entity"].as_str().unwrap_or(""))?),
        _ => Err("Unknown kind of device".into()),
    }
}

/// One wish at a time, as { target: 21 }. It has to be something the unit has just said it can do.
pub fn check(status: &Value, wish: &Value) -> Res<(String, Value)> {
    let none = Map::new();
    let wish = wish.as_object().unwrap_or(&none);
    let found = wish.iter().next().filter(|_| wish.len() == 1).filter(|(key, v)| {
        let known = |list: &str| status[list].as_array().is_some_and(|l| l.iter().any(|m| m[0] == **v));
        match key.as_str() {
            "on" | "swing" => v.is_boolean() && status[key.as_str()].is_boolean(),
            "target" => v.as_f64().is_some_and(|t| t >= status["min"].as_f64().unwrap_or(f64::MAX) && t <= status["max"].as_f64().unwrap_or(f64::MIN)),
            "level" => status["level"].is_number() && crate::state::is_whole(v, 0, 100),
            "mode" => known("modes"),
            "fan" => known("fans"),
            _ => false,
        }
    });
    found.map(|(k, v)| (k.clone(), v.clone())).ok_or_else(|| "It cannot do that".into())
}

fn write(spec: &Value, home: &Home, status: &Value, key: &str, value: &Value) -> Res<()> {
    let ip = spec["ip"].as_str().unwrap_or("");
    match spec["brand"].as_str().unwrap_or("") {
        "daikin" => {
            let before = daikin(ip, "/aircon/get_control_info")?;
            daikin(ip, &format!("/aircon/set_control_info?{}", daikin_order(&before, key, value))).map(|_| ())
        }
        "gree" => Gree::of(spec).set(key, value),
        "plug" => plug(spec, value.as_bool()).map(|_| ()),
        "ha" => {
            let (domain, service, order) = home_order(spec["entity"].as_str().unwrap_or(""), status, key, value);
            home.call(domain, service, &order)
        }
        _ => Err("Unknown kind of device".into()),
    }
}

type Seen = (u64, Res<Value>);
pub struct Air { pub units: Mutex<Vec<Value>>, seen: Mutex<HashMap<String, Seen>>, home: Arc<Home> }

impl Air {
    pub fn new(units: &Value, home: Arc<Home>) -> Air { Air { units: Mutex::new(units.as_array().cloned().unwrap_or_default()), seen: Mutex::default(), home } }
    /// Without the keys.
    pub fn list(&self) -> Value { lock(&self.units).iter().map(|u| json!({ "id": u["id"], "name": u["name"], "brand": u["brand"], "kind": u["kind"], "entity": u["entity"] })).collect() }

    fn look(&self, unit: &Value, fresh: u64) -> Res<Value> {
        let id = unit["id"].as_str().unwrap_or("").to_string();
        if let Some((at, answer)) = lock(&self.seen).get(&id) { if now().saturating_sub(*at) < fresh { return answer.clone(); } }
        let answer = read(unit, &self.home);
        lock(&self.seen).insert(id, (now(), answer.clone()));
        answer
    }

    /// Those that were asked how they are in the last two minutes, as their page is open, and whether they answered.
    pub fn asked(&self) -> Vec<(Value, bool)> {
        let units = lock(&self.units).clone();
        let seen = lock(&self.seen);
        units.into_iter().filter_map(|u| { let (at, answer) = seen.get(u["id"].as_str()?)?; (now() < at + 120_000).then_some((u, answer.is_ok())) }).collect()
    }

    /// Every unit with how it is now, all asked at the same time.
    pub fn read(&self) -> Value {
        let units = lock(&self.units).clone();
        std::thread::scope(|s| {
            let asked: Vec<_> = units.iter().map(|u| s.spawn(move || match self.look(u, FRESH) {
                Ok(status) => json!({ "id": u["id"], "status": status }),
                Err(e) => json!({ "id": u["id"], "error": e }),
            })).collect();
            asked.into_iter().filter_map(|a| a.join().ok()).collect()
        })
    }

    pub fn set(&self, id: &str, wish: &Value) -> Res<()> {
        let unit = lock(&self.units).iter().find(|u| u["id"] == id).cloned().ok_or("That device is no longer here")?;
        let status = self.look(&unit, 60_000)?;
        let (key, value) = check(&status, wish)?;
        write(&unit, &self.home, &status, &key, &value)?;
        // Shown as done until it is asked again: many take a few seconds to report a change.
        let mut status = status;
        status[&key] = value;
        if key == "mode" { status["on"] = true.into(); }
        lock(&self.seen).insert(id.into(), (now() + 2000, Ok(status)));
        Ok(())
    }
}

fn number(text: &str) -> Value { text.parse::<f64>().map_or(Value::Null, Value::from) } // "--" when there is none

// ---- Daikin ----

type Fields = HashMap<String, String>;
/// An answer is one line, as "ret=OK,pow=1,mode=3".
pub fn fields(line: &str) -> Fields { line.trim().split(',').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect() }
fn daikin(ip: &str, path: &str) -> Res<Fields> {
    let answer = local("GET", ip, 80, path, &[], "").map_err(|_| "The Daikin does not answer")?;
    let f = fields(&String::from_utf8_lossy(&answer.body));
    match f.get("ret").map(String::as_str) { Some("OK") => Ok(f), Some(_) => Err("The Daikin refused".into()), None => Err("This Daikin cannot be reached directly. Newer ones work through Home Assistant".into()) }
}
const DAIKIN_MODES: [(&str, &str); 5] = [("1", "Auto"), ("3", "Cool"), ("4", "Heat"), ("2", "Dry"), ("6", "Fan only")];
const DAIKIN_FANS: [(&str, &str); 7] = [("A", "Auto"), ("B", "Silent"), ("3", "1"), ("4", "2"), ("5", "3"), ("6", "4"), ("7", "5")];
fn choices(list: &[(&str, &str)]) -> Value { list.iter().map(|(id, name)| json!([id, name])).collect() }

pub fn daikin_status(c: &Fields, s: &Fields) -> Value {
    let get = |f: &Fields, k: &str| f.get(k).cloned().unwrap_or_default();
    let mode = match get(c, "mode").as_str() { "0" | "7" => "1".to_string(), m => m.to_string() };
    let (min, max) = match mode.as_str() { "3" => (18, 32), "4" => (10, 30), _ => (18, 30) };
    json!({ "on": get(c, "pow") == "1", "target": number(&get(c, "stemp")), "min": min, "max": max, "step": 0.5, "mode": mode, "modes": choices(&DAIKIN_MODES),
        "fan": get(c, "f_rate"), "fans": choices(&DAIKIN_FANS), "swing": get(c, "f_dir") != "0",
        "now": number(&get(s, "htemp")), "outside": number(&get(s, "otemp")), "humidity": number(&get(s, "hhum")) })
}
/// Every order names all settings. Each mode has its own last temperature, which the unit keeps as dt1 to dt7.
pub fn daikin_order(before: &Fields, key: &str, value: &Value) -> String {
    let get = |k: &str, or: &str| before.get(k).cloned().unwrap_or_else(|| or.into());
    let (mut pow, mut mode, mut temp, mut hum, mut rate, mut dir) = (get("pow", "0"), get("mode", "1"), get("stemp", "21.0"), get("shum", "0"), get("f_rate", "A"), get("f_dir", "0"));
    match key {
        "on" => pow = if value == true { "1" } else { "0" }.into(),
        "target" => temp = format!("{:.1}", value.as_f64().unwrap_or(21.0)),
        "mode" => {
            mode = value.as_str().unwrap_or("1").into();
            (temp, hum, pow) = (get(&format!("dt{mode}"), &temp), get(&format!("dh{mode}"), &hum), "1".into());
        }
        "fan" => rate = value.as_str().unwrap_or("A").into(),
        _ => dir = if value == true { "3" } else { "0" }.into(),
    }
    format!("pow={pow}&mode={mode}&stemp={temp}&shum={hum}&f_rate={rate}&f_dir={dir}")
}

// ---- Gree, Cooper & Hunter, Sinclair and others made by Gree ----

const GREE: u16 = 7000;
const GREE_KEY: &str = "a3K8Bx%2r8Y7#xDh"; // the same for all of them, until one gives its own
const GREE_MODES: [(&str, &str); 5] = [("0", "Auto"), ("1", "Cool"), ("4", "Heat"), ("2", "Dry"), ("3", "Fan only")];
const GREE_FANS: [(&str, &str); 6] = [("0", "Auto"), ("1", "1"), ("2", "2"), ("3", "3"), ("4", "4"), ("5", "5")];
const GREE_COLUMNS: [&str; 6] = ["Pow", "Mod", "SetTem", "WdSpd", "SwUpDn", "TemSen"];

/// AES-128 in its plainest form, as these units want it.
fn aes(key: &str, data: &[u8], lock_it: bool) -> Res<Vec<u8>> {
    use windows::Win32::Security::Cryptography::*;
    let mut handle = BCRYPT_KEY_HANDLE::default();
    let mut out = vec![0u8; data.len() + 16];
    let mut size = 0;
    unsafe {
        if BCryptGenerateSymmetricKey(BCRYPT_AES_ECB_ALG_HANDLE, &mut handle, None, key.as_bytes(), 0).is_err() { return Err("The device gave a key that does not fit".into()); }
        let done = if lock_it { BCryptEncrypt(handle, Some(data), None, None, Some(&mut out), &mut size, BCRYPT_BLOCK_PADDING) } else { BCryptDecrypt(handle, Some(data), None, None, Some(&mut out), &mut size, BCRYPT_BLOCK_PADDING) };
        let _ = BCryptDestroyKey(handle);
        if done.is_err() { return Err("The answer of the air conditioner cannot be read".into()); }
    }
    out.truncate(size as usize);
    Ok(out)
}
pub fn gree_pack(key: &str, v: &Value) -> Res<String> { Ok(base64(&aes(key, v.to_string().as_bytes(), true)?)) }
pub fn gree_open(key: &str, pack: &Value) -> Res<Value> { serde_json::from_slice(&aes(key, &from_base64(pack.as_str().unwrap_or("")), false)?).map_err(text) }

struct Gree { ip: String, port: u16, mac: String, key: String }
impl Gree {
    fn of(spec: &Value) -> Gree {
        let words = |k: &str| spec[k].as_str().unwrap_or("").to_string();
        Gree { ip: words("ip"), port: spec["port"].as_u64().map_or(GREE, |p| p as u16), mac: words("mac"), key: words("key") }
    }
    fn send(ip: &str, port: u16, message: &Value) -> Res<Value> {
        let socket = UdpSocket::bind("0.0.0.0:0").map_err(text)?;
        socket.set_read_timeout(Some(Duration::from_millis(900))).map_err(text)?;
        let mut buf = [0u8; 4096];
        for _ in 0..3 {
            socket.send_to(message.to_string().as_bytes(), (ip, port)).map_err(text)?;
            if let Ok((n, from)) = socket.recv_from(&mut buf) { if from.ip().to_string() == ip { return serde_json::from_slice(&buf[..n]).map_err(text); } }
        }
        Err("The air conditioner does not answer".into())
    }
    fn who(ip: &str) -> Res<Value> { gree_open(GREE_KEY, &Gree::send(ip, GREE, &json!({ "t": "scan" }))?["pack"]) }
    /// Its number, name and key.
    fn meet(ip: &str) -> Res<(String, String, String)> {
        let about = Gree::who(ip)?;
        let mac = about["mac"].as_str().or(about["cid"].as_str()).ok_or("The air conditioner did not say who it is")?.to_string();
        let unit = Gree { ip: ip.into(), port: GREE, mac: mac.clone(), key: GREE_KEY.into() };
        let bound = unit.exchange(&json!({ "mac": mac, "t": "bind", "uid": 0 }), 1).map_err(|_| "This air conditioner has newer software that only answers its own app. It may work through Home Assistant")?;
        let key = bound["key"].as_str().filter(|k| k.len() == 16).ok_or("The air conditioner refused")?.to_string();
        Ok((mac, about["name"].as_str().unwrap_or("").into(), key))
    }
    fn exchange(&self, order: &Value, first: u8) -> Res<Value> {
        let message = json!({ "cid": "app", "i": first, "t": "pack", "uid": 0, "tcid": self.mac, "pack": gree_pack(&self.key, order)? });
        gree_open(&self.key, &Gree::send(&self.ip, self.port, &message)?["pack"])
    }
    fn status(&self) -> Res<Value> { gree_status(&self.exchange(&json!({ "cols": GREE_COLUMNS, "mac": self.mac, "t": "status" }), 0)?) }
    fn set(&self, key: &str, value: &Value) -> Res<()> {
        let (names, values) = gree_order(key, value);
        let answer = self.exchange(&json!({ "opt": names, "p": values, "t": "cmd" }), 0)?;
        if answer["r"] == 200 { Ok(()) } else { Err("The air conditioner refused".into()) }
    }
}
pub fn gree_status(answer: &Value) -> Res<Value> {
    let get = |name: &str| answer["cols"].as_array()?.iter().position(|c| c == name).and_then(|i| answer["dat"][i].as_i64());
    let power = get("Pow").ok_or("The air conditioner sent an incomplete answer")?;
    // Newer ones add 40 so that frost needs no minus sign. 0 means there is no sensor.
    let here = get("TemSen").filter(|t| *t != 0).map(|t| if t > 40 { t - 40 } else { t });
    Ok(json!({ "on": power == 1, "target": get("SetTem"), "min": 16, "max": 30, "step": 1, "mode": get("Mod").map(|m| m.to_string()), "modes": choices(&GREE_MODES),
        "fan": get("WdSpd").map(|m| m.to_string()), "fans": choices(&GREE_FANS), "swing": get("SwUpDn").unwrap_or(0) == 1, "now": here }))
}
pub fn gree_order(key: &str, value: &Value) -> (Vec<&'static str>, Vec<i64>) {
    let number = value.as_str().and_then(|s| s.parse().ok()).or(value.as_f64().map(|f| f.round() as i64)).unwrap_or(0);
    let yes = (value == true) as i64;
    match key {
        "on" => (vec!["Pow"], vec![yes]),
        "target" => (vec!["TemUn", "SetTem"], vec![0, number]),
        "mode" => (vec!["Pow", "Mod"], vec![1, number]),
        "fan" => (vec!["WdSpd", "Quiet", "Tur"], vec![number, 0, 0]),
        _ => (vec!["SwUpDn"], vec![yes]),
    }
}

// ---- Smart plugs ----

fn get(ip: &str, path: &str) -> Option<Value> { local("GET", ip, 80, path, &[], "").ok().filter(|a| a.code == 200).and_then(|a| serde_json::from_slice(&a.body).ok()) }
fn plug_kind(ip: &str) -> Res<(&'static str, String)> {
    if let Some(s) = get(ip, "/shelly") {
        let name = s["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("Shelly plug").to_string();
        return Ok((if s["gen"].is_number() { "shelly2" } else { "shelly1" }, name));
    }
    if get(ip, "/cm?cmnd=Power").is_some_and(|v| v.as_object().is_some_and(|m| m.keys().any(|k| k.starts_with("POWER")))) { return Ok(("tasmota", "Tasmota plug".into())); }
    Err(format!("No Shelly or Tasmota plug answers at {ip}"))
}
/// Whether it is on, and what hangs on it uses now, in watts. Not every plug measures that.
fn plug_status(spec: &Value) -> Res<Value> {
    let ((on, answer), ip) = (plug(spec, None)?, spec["ip"].as_str().unwrap_or(""));
    let watts = match spec["plug"].as_str().unwrap_or("") {
        "shelly2" => answer["apower"].as_f64(),
        "shelly1" => get(ip, "/meter/0").filter(|m| m["is_valid"] != false).and_then(|m| m["power"].as_f64()),
        _ => get(ip, "/cm?cmnd=Status%208").and_then(|s| s["StatusSNS"]["ENERGY"]["Power"].as_f64()),
    };
    let mut status = json!({ "on": on });
    if let Some(w) = watts.filter(|w| *w >= 0.0) { status["watts"] = w.into(); }
    Ok(status)
}
/// Switches it when asked to. Returns whether it is on, and all that it answered.
fn plug(spec: &Value, want: Option<bool>) -> Res<(bool, Value)> {
    let ip = spec["ip"].as_str().unwrap_or("");
    let path = match (spec["plug"].as_str().unwrap_or(""), want) {
        ("shelly1", None) => "/relay/0".to_string(),
        ("shelly1", Some(on)) => format!("/relay/0?turn={}", if on { "on" } else { "off" }),
        ("shelly2", None) => "/rpc/Switch.GetStatus?id=0".into(),
        ("shelly2", Some(on)) => format!("/rpc/Switch.Set?id=0&on={on}"),
        (_, None) => "/cm?cmnd=Power".into(),
        (_, Some(on)) => format!("/cm?cmnd=Power%20{}", if on { "On" } else { "Off" }),
    };
    let answer = get(ip, &path).ok_or("The plug does not answer")?;
    if let (Some(on), true) = (want, answer["was_on"].is_boolean()) { return Ok((on, answer)); } // that one tells how it was before
    let on = answer["ison"].as_bool().or(answer["output"].as_bool()).or_else(|| answer.as_object()?.iter().find(|(k, _)| k.starts_with("POWER")).map(|(_, v)| v == "ON")).ok_or("The plug sent an unknown answer")?;
    Ok((on, answer))
}

// ---- Home Assistant ----

fn readable(id: &str) -> String {
    let words = match id { "heat_cool" => "Heat and cool".into(), "fan_only" => "Fan only".into(), other => other.replace('_', " ") };
    let mut c = words.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}
pub fn home_status(s: &Value) -> Res<Value> {
    let state = s["state"].as_str().unwrap_or("");
    if ["unavailable", "unknown", ""].contains(&state) { return Err("Home Assistant cannot reach it".into()); }
    let a = &s["attributes"];
    let named = |list: &str| -> Value { a[list].as_array().map_or(Value::Null, |l| l.iter().filter_map(Value::as_str).filter(|m| *m != "off" || list != "hvac_modes").map(|m| json!([m, readable(m)])).collect()) };
    let domain = s["entity_id"].as_str().unwrap_or("").split('.').next().unwrap_or("");
    let mut out = json!({ "on": state != "off" });
    match domain {
        "climate" => {
            out["mode"] = if state == "off" { Value::Null } else { state.into() };
            out["modes"] = named("hvac_modes");
            if a["temperature"].is_number() { for (to, from) in [("target", "temperature"), ("min", "min_temp"), ("max", "max_temp")] { out[to] = a[from].clone(); } out["step"] = a["target_temp_step"].as_f64().unwrap_or(0.5).into(); }
            out["now"] = a["current_temperature"].clone();
            out["humidity"] = a["current_humidity"].clone();
            (out["fan"], out["fans"]) = (a["fan_mode"].clone(), named("fan_modes"));
            if a["swing_modes"].as_array().is_some_and(|l| l.iter().any(|m| m == "off")) { out["swing"] = (a["swing_mode"] != "off").into(); out["swings"] = a["swing_modes"].clone(); }
        }
        "fan" => {
            if a["percentage"].is_number() { out["level"] = a["percentage"].clone(); }
            (out["mode"], out["modes"]) = (a["preset_mode"].clone(), named("preset_modes"));
        }
        "humidifier" => { out["humidity"] = a["current_humidity"].clone(); (out["mode"], out["modes"]) = (a["mode"].clone(), named("available_modes")); }
        _ => {}
    }
    if let Some(o) = out.as_object_mut() { o.retain(|_, v| !v.is_null()); }
    Ok(out)
}
pub fn home_order(entity: &str, status: &Value, key: &str, value: &Value) -> (&'static str, &'static str, Value) {
    let domain = match entity.split('.').next().unwrap_or("") { "climate" => "climate", "fan" => "fan", "humidifier" => "humidifier", _ => "switch" };
    let mut order = json!({ "entity_id": entity });
    let service = match (domain, key) {
        ("climate", "on") if value == true => {
            let modes: Vec<&Value> = status["modes"].as_array().into_iter().flatten().map(|m| &m[0]).collect();
            order["hvac_mode"] = ["heat_cool", "auto"].iter().find_map(|w| modes.iter().find(|m| **m == w)).or(modes.first()).map_or("auto".into(), |m| (*m).clone());
            "set_hvac_mode"
        }
        ("climate", "on") => { order["hvac_mode"] = "off".into(); "set_hvac_mode" }
        ("climate", "mode") => { order["hvac_mode"] = value.clone(); "set_hvac_mode" }
        (_, "target") => { order["temperature"] = value.clone(); "set_temperature" }
        (_, "fan") => { order["fan_mode"] = value.clone(); "set_fan_mode" }
        (_, "swing") => {
            let on = status["swings"].as_array().into_iter().flatten().find(|m| *m != "off").cloned().unwrap_or("on".into());
            order["swing_mode"] = if value == true { on } else { "off".into() };
            "set_swing_mode"
        }
        ("fan", "level") => { order["percentage"] = value.clone(); "set_percentage" }
        ("fan", "mode") => { order["preset_mode"] = value.clone(); "set_preset_mode" }
        (_, "mode") => { order["mode"] = value.clone(); "set_mode" }
        _ => if value == true { "turn_on" } else { "turn_off" },
    };
    (domain, service, order)
}
