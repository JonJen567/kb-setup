//! Lights on the home network that are not Philips Hue: WLED, Govee, Nanoleaf, LIFX and lamps in Home Assistant.
//! Each one is added by its owner and then driven like the devices on the desk. Nothing here runs before that.
//! Message layouts from the makers' own pages: kno.wled.ge (UDP realtime and JSON API), Govee's "WLAN API reference",
//! Nanoleaf's "OpenAPI" and lan.developer.lifx.com.
use crate::color::{round, sixths, Rgb};
use crate::engine::{Device, Info};
use crate::home::Home;
use crate::util::{hear, is_home_ip, lock, text, Res};
use crate::web::local;
use serde_json::{json, Value};
use std::net::UdpSocket;
use std::sync::{Arc, Mutex};

const SILENT: &str = "Does not answer. Is it switched on, and on the same network?";
const STEPS: usize = 48; // different places along one strip; more would only cost time

/// What a lamp is kept as: { id, brand, ip, name } and what its kind needs besides: `key`, `count` or `panels`.
pub fn title(brand: &str) -> &'static str {
    match brand { "wled" => "WLED", "govee" => "Govee", "nanoleaf" => "Nanoleaf", "lifx" => "LIFX", _ => "Home Assistant" }
}
pub fn knows(brand: &str) -> bool { ["wled", "govee", "nanoleaf", "lifx"].contains(&brand) }

/// Asks the lamp at this address what it is. Returns what to keep.
pub fn meet(brand: &str, ip: &str) -> Res<Value> {
    if !is_home_ip(ip) { return Err("Enter the address as four numbers, such as 192.168.1.20".into()); }
    let mut spec = json!({ "id": format!("{brand}-{}", ip.replace('.', "-")), "brand": brand, "ip": ip, "name": title(brand) });
    match brand {
        "wled" => {
            let about = wled_about(ip)?;
            spec["count"] = about["leds"]["count"].as_u64().unwrap_or(1).clamp(1, 4000).into();
            name(&mut spec, &about["name"]);
        }
        "govee" => { if let Ok(s) = Govee::new(ip).and_then(|mut g| g.status()) { name(&mut spec, &s["sku"]); } } // many answer only to a port the firewall keeps shut
        "nanoleaf" => {
            let answer = local("POST", ip, NANOLEAF, "/api/v1/new", &[], "").map_err(|_| format!("No Nanoleaf answers at {ip}"))?;
            if answer.code != 200 { return Err("Hold the power button on the Nanoleaf for 5 to 7 seconds until its light blinks, then add it within 30 seconds.".into()); }
            spec["key"] = serde_json::from_slice::<Value>(&answer.body).map_err(text)?["auth_token"].as_str().filter(|k| crate::state::is_id_text(k)).ok_or("The Nanoleaf refused")?.into();
            let about = nanoleaf(&spec, "GET", "", "")?;
            name(&mut spec, &about["name"]);
            spec["called"] = about["name"].clone(); // also when its owner calls it something else here: see search::find
            spec["panels"] = panels(&about["panelLayout"]["layout"]["positionData"]);
            if spec["panels"].as_array().is_none_or(Vec::is_empty) { return Err("The Nanoleaf reports no panels".into()); }
        }
        "lifx" => { let s = Lifx::new(ip)?.state()?; name(&mut spec, &s.name.into()); }
        _ => return Err("Unknown kind of light".into()),
    }
    Ok(spec)
}
/// The maker's own number of what is at this address.
pub fn maker_number(spec: &Value, ip: &str) -> Option<String> {
    let words = |v: &Value| v.as_str().map(str::to_string);
    match spec["brand"].as_str()? {
        "wled" => words(&wled_about(ip).ok()?["mac"]),
        "govee" => crate::search::govee_numbers().into_iter().find(|(at, _)| at == ip).map(|(_, number)| number),
        "nanoleaf" => { let mut s = spec.clone(); s["ip"] = ip.into(); words(&nanoleaf(&s, "GET", "", "").ok()?["serialNo"]) } // another one does not know our key
        "lifx" => Some(Lifx::new(ip).ok()?.state().ok()?.number),
        _ => None,
    }
}
/// What a Nanoleaf calls itself on the network.
pub fn called(spec: &Value) -> Option<String> {
    if spec["brand"] != "nanoleaf" { return None; }
    nanoleaf(spec, "GET", "", "").ok()?["name"].as_str().map(str::to_string)
}
fn name(spec: &mut Value, given: &Value) {
    let given: String = given.as_str().unwrap_or("").trim().chars().take(40).collect();
    if !given.is_empty() { spec["name"] = given.into(); }
}

/// How the engine drives it.
pub fn device(spec: &Value, home: &Arc<Home>) -> Res<(Info, Box<dyn Device>)> {
    let words = |k: &str| spec[k].as_str().unwrap_or("").to_string();
    let (ip, middle) = (words("ip"), vec![0.5]);
    let (kind, positions, interval, keep, device): (_, _, _, _, Box<dyn Device>) = match words("brand").as_str() {
        "wled" => {
            let count = spec["count"].as_u64().unwrap_or(1).max(1) as usize;
            let n = count.min(STEPS);
            (if count > 1 { "strip" } else { "lamp" }, (0..n).map(|i| (i as f64 + 0.5) / n as f64).collect(), 50, 1000, Box::new(Wled { ip, count, socket: None }))
        }
        "govee" => ("lamp", middle, 200, 20_000, Box::new(Govee::new(&ip)?)),
        "nanoleaf" => {
            let panels = spec["panels"].as_array().cloned().unwrap_or_default();
            ("panels", panels.iter().map(|p| p[1].as_f64().unwrap_or(0.5)).collect(), 100, 5000, Box::new(Nanoleaf { spec: spec.clone(), before: None, ours: Value::Null, lost: false, sent: Vec::new(), socket: None }))
        }
        "lifx" => ("lamp", middle, 150, 10_000, Box::new(Lifx::new(&ip)?)),
        "ha" => ("lamp", middle, 1000, u64::MAX, /* only changes: else a lamp switched off by hand would come on again */ Box::new(HomeLamp { home: home.clone(), entity: words("entity"), color: spec["color"] == true, dimmable: spec["dimmable"] == true, told: None, silent: false })),
        _ => return Err("Unknown kind of light".into()),
    };
    let mut info = Info::new(&words("id"), &words("name"), positions, interval, keep);
    info.kind = Some(kind.into());
    Ok((info, device))
}

fn bytes(rgb: &Rgb) -> [u8; 3] { rgb.map(|c| c as u8) }
/// The colour at full strength and how strong it is, from 0 to 1, for lamps that want these apart.
pub fn apart(rgb: &Rgb) -> (Rgb, f64) {
    let most = rgb.iter().copied().fold(0.0, f64::max);
    if most <= 0.0 { return ([0.0; 3], 0.0); }
    (rgb.map(|c| round(c * 255.0 / most)), most / 255.0)
}
fn udp() -> Res<UdpSocket> { UdpSocket::bind("0.0.0.0:0").map_err(text) }

// ---- WLED ----

const WLED: u16 = 21324;
struct Wled { ip: String, count: usize, socket: Option<UdpSocket> }

fn wled_about(ip: &str) -> Res<Value> {
    let answer = local("GET", ip, 80, "/json/info", &[], "").map_err(|_| SILENT)?;
    serde_json::from_slice::<Value>(&answer.body).ok().filter(|v| v["leds"].is_object()).ok_or_else(|| format!("The device at {ip} is not a WLED"))
}

/// The strip's colours in as many parts as needed: kind 4, seconds until WLED goes back to its own effect, the first
/// light's number, then the colours.
pub fn wled_packets(colors: &[Rgb], count: usize) -> Vec<Vec<u8>> {
    let all: Vec<[u8; 3]> = (0..count).map(|i| bytes(&colors[i * colors.len() / count])).collect();
    all.chunks(480).enumerate().map(|(n, part)| {
        let first = (n * 480) as u16;
        [&[4, 3, (first >> 8) as u8, first as u8], part.as_flattened()].concat()
    }).collect()
}
impl Device for Wled {
    fn connect(&mut self) -> Res<()> { self.check()?; self.socket = Some(udp()?); Ok(()) }
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let socket = self.socket.as_ref().ok_or(SILENT)?;
        for p in wled_packets(colors, self.count) { socket.send_to(&p, (self.ip.as_str(), WLED)).map_err(text)?; }
        Ok(())
    }
    fn check(&mut self) -> Res<()> { wled_about(&self.ip).map(|_| ()) }
    fn close(&mut self) { self.socket = None; } // WLED returns to its own effect three seconds after the last colours
}

// ---- Govee ----

const GOVEE: u16 = 4003;
const GOVEE_ANSWERS: u16 = 4002;
static ONE: Mutex<()> = Mutex::new(()); // only one can listen on that port
struct Govee { ip: String, socket: UdpSocket, on: Option<bool>, before: Option<Value>, answered: bool }

pub fn govee_message(cmd: &str, data: Value) -> Vec<u8> { json!({ "msg": { "cmd": cmd, "data": data } }).to_string().into_bytes() }
impl Govee {
    fn new(ip: &str) -> Res<Govee> { Ok(Govee { ip: ip.into(), socket: udp()?, on: None, before: None, answered: false }) }
    fn tell(&self, cmd: &str, data: Value) -> Res<()> { self.socket.send_to(&govee_message(cmd, data), (self.ip.as_str(), GOVEE)).map(|_| ()).map_err(text) }
    fn status(&mut self) -> Res<Value> {
        let _one = lock(&ONE);
        let ear = UdpSocket::bind(("0.0.0.0", GOVEE_ANSWERS)).map_err(text)?;
        self.tell("devStatus", json!({}))?;
        hear(&ear, &self.ip, 700, |b| serde_json::from_slice::<Value>(b).ok().filter(|v| v["msg"]["cmd"] == "devStatus").map(|v| v["msg"]["data"].clone()))?.ok_or(SILENT.into())
    }
}
impl Device for Govee {
    fn doubt(&self) -> &'static str { if !self.answered { "Added, but it did not answer. If it stays dark, check its address and LAN Control." } else { "" } }
    fn connect(&mut self) -> Res<()> {
        // Asked twice, as such a question can get lost on the way.
        if self.before.is_none() { self.before = self.status().or_else(|_| self.status()).ok(); self.answered = self.before.is_some(); }
        self.on = None;
        Ok(())
    }
    /// It never says that something went wrong. Until it has answered once, it is asked again, so that the page can stop doubting it.
    fn check(&mut self) -> Res<()> { if !self.answered { self.answered = self.status().is_ok(); } Ok(()) }
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let (color, level) = apart(&colors[0]);
        let on = level > 0.0;
        if self.on != Some(on) {
            self.tell("turn", json!({ "value": on as u8 }))?;
            self.on = Some(on);
        }
        if !on { return Ok(()); }
        let [r, g, b] = bytes(&color);
        self.tell("brightness", json!({ "value": (level * 100.0).round().max(1.0) as u8 }))?;
        self.tell("colorwc", json!({ "color": { "r": r, "g": g, "b": b }, "colorTemInKelvin": 0 }))
    }
    fn release(&mut self) -> Res<()> {
        let Some(b) = self.before.clone() else { return Ok(()) };
        self.tell("brightness", json!({ "value": b["brightness"] }))?;
        self.tell("colorwc", json!({ "color": b["color"], "colorTemInKelvin": b["colorTemInKelvin"] }))?;
        self.tell("turn", json!({ "value": b["onOff"] }))
    }
}

// ---- Nanoleaf ----

const NANOLEAF: u16 = 16021;
const NANOLEAF_STREAM: u16 = 60222;
const PANELS: usize = 500; // the largest set has far fewer
const TAKE: &str = r#"{"write":{"command":"display","animType":"extControl","extControlVersion":"v2"}}"#; // from now on it shows what is streamed
/// `before` is its saved effect, if it showed one, and its brightness and whether it was on. `ours` is what it says it shows
/// while it is ours, and `lost` that it says something else: someone chose a scene in its own app or on the panels.
struct Nanoleaf { spec: Value, before: Option<(Option<String>, Value)>, ours: Value, lost: bool, sent: Vec<Rgb>, socket: Option<UdpSocket> }

fn nanoleaf(spec: &Value, method: &str, path: &str, body: &str) -> Res<Value> {
    let words = |k: &str| spec[k].as_str().unwrap_or("");
    let answer = local(method, words("ip"), NANOLEAF, &format!("/api/v1/{}/{path}", words("key")), &[("Content-Type", "application/json")], body).map_err(|_| SILENT)?;
    match answer.code {
        200 | 204 => Ok(serde_json::from_slice(&answer.body).unwrap_or_default()),
        401 | 403 => Err("No longer paired. Remove it here and add it again".into()),
        code => Err(format!("The Nanoleaf refused with code {code}")),
    }
}
/// Each panel that lights up as [number, x, y], with x and y from 0 to 1. y runs downwards.
pub fn panels(list: &Value) -> Value {
    let lit: Vec<(u64, f64, f64)> = list.as_array().into_iter().flatten().filter(|p| ![1, 12].contains(&p["shapeType"].as_i64().unwrap_or(0))) // the sound sensor and the controller
        .filter_map(|p| Some((p["panelId"].as_u64()?, p["x"].as_f64()?, p["y"].as_f64()?))).take(PANELS).collect();
    let ends = |of: fn(&(u64, f64, f64)) -> f64| lit.iter().map(of).fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
    let ((left, right), (low, high)) = (ends(|p| p.1), ends(|p| p.2));
    let part = |v: f64, from: f64, to: f64| if to > from { ((v - from) / (to - from) * 1000.0).round() / 1000.0 } else { 0.5 };
    lit.iter().map(|(id, x, y)| json!([id, part(*x, left, right), 1.0 - part(*y, low, high)])).collect()
}
/// How many panels, then for each its number, colour, white and the time to change in tenths of a second.
pub fn nanoleaf_packet(panels: &[Value], colors: &[Rgb]) -> Vec<u8> {
    let mut out = (panels.len() as u16).to_be_bytes().to_vec();
    for (p, c) in panels.iter().zip(colors) {
        out.extend((p[0].as_u64().unwrap_or(0) as u16).to_be_bytes());
        out.extend(bytes(c));
        out.extend([0, 0, 1]);
    }
    out
}
impl Nanoleaf {
    fn take(&mut self) -> Res<()> {
        nanoleaf(&self.spec, "PUT", "effects", TAKE)?;
        self.ours = nanoleaf(&self.spec, "GET", "effects/select", "")?;
        self.lost = false;
        Ok(())
    }
}
impl Device for Nanoleaf {
    fn connect(&mut self) -> Res<()> {
        if self.before.is_none() {
            let (shows, state) = (nanoleaf(&self.spec, "GET", "effects/select", "")?, nanoleaf(&self.spec, "GET", "state", "").unwrap_or_default());
            let part = |k: &str| json!({ "value": state[k]["value"] });
            let state = if state["on"]["value"].is_boolean() && state["brightness"]["value"].is_number() { json!({ "on": part("on"), "brightness": part("brightness") }) } else { Value::Null };
            self.before = Some((shows.as_str().filter(|n| !n.starts_with('*')).map(str::to_string), state)); // names with stars are not saved effects
        }
        nanoleaf(&self.spec, "PUT", "state", r#"{"on":{"value":true},"brightness":{"value":100}}"#)?;
        self.take()?;
        self.socket = Some(udp()?);
        Ok(())
    }
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        // Taken back only for new colours. The same ones, sent again now and then, leave the scene that someone chose.
        if self.lost && self.sent != colors { self.take()?; }
        let packet = nanoleaf_packet(self.spec["panels"].as_array().map_or(&[], Vec::as_slice), colors);
        self.socket.as_ref().ok_or(SILENT)?.send_to(&packet, (self.spec["ip"].as_str().unwrap_or(""), NANOLEAF_STREAM)).map_err(text)?;
        self.sent = colors.to_vec();
        Ok(())
    }
    fn check(&mut self) -> Res<()> { self.lost = nanoleaf(&self.spec, "GET", "effects/select", "")? != self.ours; Ok(()) }
    fn release(&mut self) -> Res<()> {
        let Some((effect, state)) = &self.before else { return Ok(()) };
        if let Some(name) = effect { nanoleaf(&self.spec, "PUT", "effects", &json!({ "select": name }).to_string())?; }
        if state.is_object() { nanoleaf(&self.spec, "PUT", "state", &state.to_string())?; } // last, as choosing an effect may light it
        Ok(())
    }
    fn close(&mut self) { self.socket = None; }
}

// ---- LIFX ----

const LIFX: u16 = 56700;
const GET: u16 = 101;
const SET_COLOR: u16 = 102;
const STATE: u16 = 107;
const SET_POWER: u16 = 117;
struct Lifx { ip: String, socket: UdpSocket, on: Option<bool>, before: Option<LifxState> }
#[derive(Clone, Debug, PartialEq)]
pub struct LifxState { hsbk: [u16; 4], power: u16, pub name: String, number: String }

pub fn lifx_message(kind: u16, body: &[u8]) -> Vec<u8> {
    const SOURCE: u32 = 0x5350_424b; // any number but 0: the lamp then answers only this socket
    [&(36 + body.len() as u16).to_le_bytes()[..], &0x3400u16.to_le_bytes(), &SOURCE.to_le_bytes(), &[0; 16], &[0; 8], &kind.to_le_bytes(), &[0; 2], body].concat()
}
pub fn lifx_state(data: &[u8]) -> Option<LifxState> {
    let word = |at: usize| Some(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]));
    if word(32)? != STATE { return None; }
    let name = data.get(48..80)?;
    let name = String::from_utf8_lossy(&name[..name.iter().position(|b| *b == 0).unwrap_or(32)]).into_owned();
    Some(LifxState { hsbk: [word(36)?, word(38)?, word(40)?, word(42)?], power: word(46)?, name, number: data.get(8..14)?.iter().map(|b| format!("{b:02x}")).collect() })
}
/// Hue, saturation, brightness and the warmth of white, as LIFX writes them.
pub fn lifx_color(rgb: &Rgb) -> [u16; 4] {
    let (max, min) = (rgb.iter().copied().fold(0.0, f64::max), rgb.iter().copied().fold(255.0, f64::min));
    let span = max - min;
    let full = |k: f64| (k * 65535.0).round() as u16;
    [full(sixths(rgb, max, span) / 6.0), full(if max > 0.0 { span / max } else { 0.0 }), full(max / 255.0), 3500]
}
impl Lifx {
    fn new(ip: &str) -> Res<Lifx> { Ok(Lifx { ip: ip.into(), socket: udp()?, on: None, before: None }) }
    fn tell(&self, kind: u16, body: &[u8]) -> Res<()> { self.socket.send_to(&lifx_message(kind, body), (self.ip.as_str(), LIFX)).map(|_| ()).map_err(text) }
    fn color(&self, hsbk: [u16; 4], ms: u32) -> Res<()> { self.tell(SET_COLOR, &[&[0], hsbk.map(u16::to_le_bytes).as_flattened(), &ms.to_le_bytes()].concat()) }
    fn power(&self, level: u16) -> Res<()> { self.tell(SET_POWER, &[&level.to_le_bytes()[..], &300u32.to_le_bytes()].concat()) }
    fn state(&self) -> Res<LifxState> {
        for _ in 0..3 { // some messages get lost
            self.tell(GET, &[])?;
            if let Some(state) = hear(&self.socket, &self.ip, 700, lifx_state)? { return Ok(state); }
        }
        Err(SILENT.into())
    }
}
impl Device for Lifx {
    fn connect(&mut self) -> Res<()> {
        let now = self.state()?;
        self.before.get_or_insert(now);
        self.on = None;
        Ok(())
    }
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let hsbk = lifx_color(&colors[0]);
        let on = hsbk[2] > 0;
        if on { self.color(hsbk, 150)?; }
        if self.on != Some(on) { self.power(if on { 65535 } else { 0 })?; self.on = Some(on); }
        Ok(())
    }
    fn check(&mut self) -> Res<()> { self.state().map(|_| ()) }
    fn release(&mut self) -> Res<()> {
        let Some(b) = &self.before else { return Ok(()) };
        self.color(b.hsbk, 300)?;
        self.power(b.power)
    }
}

// ---- A lamp in Home Assistant, of any brand ----

/// Home Assistant passes each change on to the lamp, which takes a moment, so moving effects are slower here.
/// `told` is the last order that arrived, and `silent` that Home Assistant itself was gone since the lamp was last seen.
struct HomeLamp { home: Arc<Home>, entity: String, color: bool, dimmable: bool, told: Option<(&'static str, Value)>, silent: bool }
pub fn home_lamp_order(entity: &str, rgb: &Rgb, color: bool, dimmable: bool) -> (&'static str, Value) {
    let (full, level) = apart(rgb);
    if level <= 0.0 { return ("turn_off", json!({ "entity_id": entity })); }
    let mut order = json!({ "entity_id": entity });
    if color { order["rgb_color"] = json!(bytes(&full)); }
    if color || dimmable { order["brightness"] = json!((level * 255.0).round().max(1.0) as u8); order["transition"] = 0.8.into(); }
    ("turn_on", order)
}
impl Device for HomeLamp {
    fn connect(&mut self) -> Res<()> { self.check() }
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let order = home_lamp_order(&self.entity, &colors[0], self.color, self.dimmable);
        // Not said twice: when only Home Assistant was away, a lamp that was switched off by hand meanwhile stays off.
        if self.told.as_ref() == Some(&order) { return Ok(()); }
        self.told = None;
        self.home.call("light", order.0, &order.1)?;
        self.told = Some(order);
        Ok(())
    }
    fn check(&mut self) -> Res<()> {
        let state = self.home.state(&self.entity).inspect_err(|_| self.silent = true)?;
        if state["state"] == "unavailable" {
            if !self.silent { self.told = None; } // the lamp itself lost its power, and comes back as it likes
            return Err("Home Assistant cannot reach it".into());
        }
        self.silent = false;
        Ok(())
    }
}
