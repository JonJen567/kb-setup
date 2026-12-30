//! A first-generation Blauberg fan (Vento Expert and its relatives), straight over the home network.
//! It listens on UDP port 4000 and needs no password. Message layout from Blauberg's guide
//! "VENTO Expert (Duo) W Smart House v.1" and the pyEcovent and Homey "Blauberg Vento" projects.
//!   to the fan:    "mobile", command, value, CR LF
//!   from the fan:  "master", then pairs of field number and value
use crate::search::{fan_addresses, Patience};
use crate::state::whole;
use crate::util::{hear, is_ipv4, lock, sleep, text, ticks, Res};
use serde_json::{json, Map, Value};
use std::net::UdpSocket;
use std::sync::Mutex;

pub const PORT: u16 = 4000;
const POLL: u64 = 5000;
const SETTLED: u64 = 12; // its settings are read each minute, as only its remote control and the maker's app change them unseen
const READ: u8 = 1;
const SETTINGS: u8 = 2;
const POWER: u8 = 3;
const SPEED: u8 = 4;
const MANUAL: u8 = 5;
const MODE: u8 = 6;
const TIMER: u8 = 9;
const DAMP_FROM: u8 = 0x0b;
const NIGHT: u8 = 0x0f;
const PARTY: u8 = 0x10;
const AFTER: u8 = 0x11;
const DAMP: u8 = 0x15;
const FILTER_RESET: u8 = 30;
const KNOWN: [u8; 25] = [3, 4, 5, 6, 8, 9, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x19, 0x1a, 0x1b, 0x1c, 0x1f, 0x25];

/// How many bytes a value takes, the same both ways. Times are in seconds, the largest byte first.
fn size(id: u8) -> usize { match id { 0x0e..=0x11 => 3, 0x1b => 32, 0x1c => 4, _ => 1 } }

pub fn packet(command: u8, value: u32) -> Vec<u8> { [b"mobile".as_slice(), &[command], &value.to_be_bytes()[4 - size(command).min(4)..], &[13, 10]].concat() }

fn fields(data: &[u8]) -> Res<[Option<i64>; 256]> {
    if !data.starts_with(b"master") { return Err("This device does not answer like a Blauberg fan".into()); }
    let mut f = [None::<i64>; 256];
    let mut at = 6;
    while at < data.len() {
        let id = data[at];
        at += 1;
        let size = size(id);
        if !KNOWN.contains(&id) || at + size > data.len() { break; } // unknown field: its length is unknown too
        f[id as usize] = Some(data[at..at + size.min(4)].iter().fold(0, |n, b| n << 8 | *b as i64));
        at += size;
    }
    Ok(f)
}

pub fn parse(data: &[u8]) -> Res<Value> {
    let f = fields(data)?;
    let get = |id: u8| f[id as usize];
    let Some(power) = get(POWER) else { return Err("The fan sent an incomplete answer".into()) };
    Ok(json!({
        "on": power == 1,
        "speed": if get(SPEED) == Some(4) { "manual".into() } else { json!(get(SPEED)) },
        "manual": get(MANUAL), // 22 to 255
        "mode": get(MODE), // 0 ventilation, 1 heat recovery, 2 supply
        "timer": get(TIMER), // 0 none, 1 night, 2 party
        "left": get(0x0e), // seconds of that timer
        "humidity": get(8),
        "filter": get(0x12).unwrap_or(0) != 0,
        "alarm": get(0x0c).unwrap_or(0) != 0,
        "boost": get(0x14).unwrap_or(0) != 0, // runs faster by itself, because of damp air or another sensor
    }))
}

/// What it does in damp air, and how long its timers last. It has no thermometer and no heater, so there is no temperature to set.
pub fn parse_settings(data: &[u8]) -> Res<Value> {
    let f = fields(data)?;
    let get = |id: u8| f[id as usize];
    let Some(damp) = get(DAMP) else { return Err("The fan sent an incomplete answer".into()) };
    Ok(json!({ "damp": damp == 1, "dampFrom": get(DAMP_FROM), "night": get(NIGHT), "party": get(PARTY), "after": get(AFTER) }))
}

/// What a request asks for: the setting, its value, and the command to send.
pub fn command(wish: &Value) -> Res<(String, Value, u8, u32)> {
    let none = Map::new();
    let wish = wish.as_object().unwrap_or(&none);
    let found = wish.iter().next().filter(|_| wish.len() == 1).and_then(|(key, value)| {
        let number = |id: u8, from: i64, to: i64| whole(value).filter(|n| (from..=to).contains(n)).map(|n| (id, n as u32));
        match key.as_str() {
            "on" if value.is_boolean() => Some((POWER, 0)), // a toggle
            "speed" => number(SPEED, 1, 3),
            "manual" => number(MANUAL, 22, 255),
            "mode" => number(MODE, 0, 2),
            "timer" => number(TIMER, 0, 2),
            "damp" if value.is_boolean() => Some((DAMP, 0)), // a toggle
            "dampFrom" => number(DAMP_FROM, 40, 80),
            "night" => number(NIGHT, 60, 86400),
            "party" => number(PARTY, 60, 86400),
            "after" => number(AFTER, 0, 86400),
            "filter" if *value == false => Some((FILTER_RESET, 0)), // restarts its timer
            _ => None,
        }.map(|(id, send)| (key.clone(), whole(value).map_or(value.clone(), Value::from), id, send))
    });
    found.ok_or_else(|| "Unknown fan setting".into())
}

/// What an action in the schedule asks of the fan. None when it is about the lights. A timer needs the fan to run.
pub fn scheduled(action: &str) -> Option<Vec<Value>> {
    let on = json!({ "on": true });
    Some(match action {
        "fan-on" => vec![on],
        "fan-off" => vec![json!({ "on": false })],
        "fan-night" => vec![on, json!({ "timer": 1 })],
        "fan-party" => vec![on, json!({ "timer": 2 })],
        _ => return None,
    })
}

pub struct Fan { port: u16, pub ip: Mutex<String>, seen: Mutex<(Option<Value>, Option<String>)>, settings: Mutex<Option<Value>>, turn: Mutex<()> }

impl Fan {
    pub fn new(ip: &str, port: u16) -> Fan { Fan { port, ip: Mutex::new(ip.into()), seen: Mutex::default(), settings: Mutex::default(), turn: Mutex::default() } }
    pub fn snapshot(&self) -> Value {
        let (status, error) = lock(&self.seen).clone();
        json!({ "ip": *lock(&self.ip), "error": error, "status": status, "settings": *lock(&self.settings) })
    }

    fn exchange(&self, data: &[u8], parse: Option<fn(&[u8]) -> Res<Value>>) -> Res<Value> {
        let ip = lock(&self.ip).clone();
        let socket = UdpSocket::bind("0.0.0.0:0").map_err(text)?;
        socket.send_to(data, (ip.as_str(), self.port)).map_err(text)?;
        let Some(parse) = parse else { return Ok(Value::Null) }; // no answer is expected
        hear(&socket, &ip, 1500, |answer| Some(parse(answer)))?.unwrap_or_else(|| Err(format!("The fan does not answer at {ip}")))
    }

    fn ask(&self, page: u8, parse: fn(&[u8]) -> Res<Value>) -> Res<Value> {
        let mut answer = Err(String::new());
        for _ in 0..3 {
            answer = self.exchange(&packet(page, 0), Some(parse));
            if answer.is_ok() { break; }
        }
        answer
    }

    fn read(&self) -> Res<Value> {
        let answer = self.ask(READ, parse);
        *lock(&self.seen) = (answer.as_ref().ok().cloned(), answer.as_ref().err().cloned());
        answer
    }

    /// A fan that does not tell its settings works all the same, without those choices.
    fn read_settings(&self) -> Res<Value> {
        let settings = self.ask(SETTINGS, parse_settings)?;
        *lock(&self.settings) = Some(settings.clone());
        Ok(settings)
    }

    /// Sends a change once and waits for the fan to report it. Never repeated blindly: power and timers are toggles.
    pub fn set(&self, wish: &Value) -> Res<()> {
        let (key, value, id, send) = command(wish)?;
        let _turn = lock(&self.turn); // one thing at a time, so that a reading never lands in the middle of a change
        if lock(&self.ip).is_empty() { return Err("Enter the fan’s address first".into()); }
        let read = || if ["damp", "dampFrom", "night", "party", "after"].contains(&key.as_str()) { self.read_settings() } else { self.read() };
        let before = read()?;
        let done = |s: &Value| s[&key] == value && (key != "manual" || s["speed"] == "manual");
        if done(&before) { return Ok(()); }
        // Sending the running timer again ends it.
        let send = if key == "timer" && value == 0 { before["timer"].as_i64().unwrap_or(0) as u32 } else { send };
        self.exchange(&packet(id, send), None)?;
        for _ in 0..6 {
            sleep(250);
            if done(&read()?) { return Ok(()); }
        }
        Err("The fan did not accept the change".into())
    }

    /// Keeps an address only if a fan answers there.
    pub fn connect(&self, ip: &str) -> Res<()> {
        if !is_ipv4(ip) { return Err("Enter the address as four numbers, such as 192.168.1.20".into()); }
        let _turn = lock(&self.turn);
        let old = std::mem::replace(&mut *lock(&self.ip), ip.into());
        let answer = self.read();
        if answer.is_err() {
            *lock(&self.ip) = old;
            lock(&self.seen).1 = None;
        } else {
            *lock(&self.settings) = None; // those of the fan before
            let _ = self.read_settings();
        }
        answer.map(|_| ())
    }

    pub fn forget(&self) {
        lock(&self.ip).clear();
        *lock(&self.seen) = (None, None);
        *lock(&self.settings) = None;
    }

    /// The fan has a new address when the router gave it one. It says nothing that tells one fan from another, so only a
    /// single one is taken for it.
    fn find_again(&self, found: &[String]) -> bool {
        let old = lock(&self.ip).clone();
        matches!(found, [ip] if *ip != old && !old.is_empty() && self.connect(ip).is_ok())
    }

    pub fn run(&self) {
        let (mut silent, mut patience) = (0, Patience::default());
        for round in 0u64.. {
            if !lock(&self.ip).is_empty() {
                let answers = {
                    let _turn = lock(&self.turn);
                    let answers = self.read().is_ok();
                    if answers && (silent > 0 || round % SETTLED == 0) { let _ = self.read_settings(); }
                    answers
                };
                silent = if answers { 0 } else { silent + 1 };
                if answers { patience = Patience::default(); } else if silent >= 3 && patience.is_up(ticks()) && self.find_again(&fan_addresses()) { crate::app::save(); }
            }
            sleep(POLL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_found_at_a_new_address() {
        let there = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = there.local_addr().unwrap().port();
        std::thread::spawn(move || { let mut b = [0u8; 64]; while let Ok((_, who)) = there.recv_from(&mut b) { let _ = there.send_to(b"master\x03\x01\x04\x02", who); } });
        let fan = Fan::new("127.0.0.9", port);
        assert!(!fan.find_again(&[]) && !fan.find_again(&["127.0.0.1".into(), "127.0.0.2".into()]), "with two, it could be the wrong one");
        assert!(fan.find_again(&["127.0.0.1".into()]) && *lock(&fan.ip) == "127.0.0.1");
        fan.forget();
        assert!(!fan.find_again(&["127.0.0.1".into()]), "one that was removed stays away");
    }
}
