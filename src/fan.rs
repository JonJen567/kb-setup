//! A first-generation Blauberg fan (Vento Expert and its relatives), straight over the home network.
//! It listens on UDP port 4000 and needs no password. Message layout from Blauberg's guide
//! "VENTO Expert (Duo) W Smart House v.1" and the pyEcovent and Homey "Blauberg Vento" projects.
//!   to the fan:    "mobile", command, value, CR LF
//!   from the fan:  "master", then pairs of field number and value
use crate::search::{fan_addresses, Patience};
use crate::state::whole;
use crate::util::{is_ipv4, lock, now, sleep, text, Res};
use serde_json::{json, Map, Value};
use std::net::UdpSocket;
use std::sync::Mutex;
use std::time::Duration;

pub const PORT: u16 = 4000;
const POLL: u64 = 5000;
const READ: u8 = 1;
const POWER: u8 = 3;
const SPEED: u8 = 4;
const MANUAL: u8 = 5;
const MODE: u8 = 6;
const TIMER: u8 = 9;
const FILTER_RESET: u8 = 30;
const KNOWN: [u8; 25] = [3, 4, 5, 6, 8, 9, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x19, 0x1a, 0x1b, 0x1c, 0x1f, 0x25];

pub fn packet(command: u8, value: u8) -> Vec<u8> { [b"mobile".as_slice(), &[command, value, 13, 10]].concat() }

pub fn parse(data: &[u8]) -> Res<Value> {
    if !data.starts_with(b"master") { return Err("This device does not answer like a Blauberg fan".into()); }
    let mut f = [None::<i64>; 256];
    let mut at = 6;
    while at < data.len() {
        let id = data[at];
        at += 1;
        let size = match id { 0x0e..=0x11 => 3, 0x1b => 32, 0x1c => 4, _ => 1 };
        if !KNOWN.contains(&id) || at + size > data.len() { break; } // unknown field: its length is unknown too
        f[id as usize] = Some(data[at] as i64);
        at += size;
    }
    let get = |id: u8| f[id as usize];
    let Some(power) = get(POWER) else { return Err("The fan sent an incomplete answer".into()) };
    Ok(json!({
        "on": power == 1,
        "speed": if get(SPEED) == Some(4) { "manual".into() } else { json!(get(SPEED)) },
        "manual": get(MANUAL), // 22 to 255
        "mode": get(MODE), // 0 ventilation, 1 heat recovery, 2 supply
        "timer": get(TIMER), // 0 none, 1 night, 2 party
        "humidity": get(8),
        "filter": get(0x12).unwrap_or(0) != 0,
        "alarm": get(0x0c).unwrap_or(0) != 0,
    }))
}

/// What a request asks for: the setting, its value, and the command to send.
pub fn command(wish: &Value) -> Res<(String, Value, u8, u8)> {
    let none = Map::new();
    let wish = wish.as_object().unwrap_or(&none);
    let found = wish.iter().next().filter(|_| wish.len() == 1).and_then(|(key, value)| {
        let number = |id: u8, from: i64, to: i64| whole(value).filter(|n| (from..=to).contains(n)).map(|n| (id, n as u8));
        match key.as_str() {
            "on" if value.is_boolean() => Some((POWER, 0)), // a toggle
            "speed" => number(SPEED, 1, 3),
            "manual" => number(MANUAL, 22, 255),
            "mode" => number(MODE, 0, 2),
            "timer" => number(TIMER, 0, 2),
            "filter" if *value == false => Some((FILTER_RESET, 0)), // restarts its timer
            _ => None,
        }.map(|(id, send)| (key.clone(), whole(value).map_or(value.clone(), Value::from), id, send))
    });
    found.ok_or_else(|| "Unknown fan setting".into())
}

pub struct Fan { port: u16, pub ip: Mutex<String>, seen: Mutex<(Option<Value>, Option<String>)>, turn: Mutex<()> }

impl Fan {
    pub fn new(ip: &str, port: u16) -> Fan { Fan { port, ip: Mutex::new(ip.into()), seen: Mutex::default(), turn: Mutex::default() } }
    pub fn snapshot(&self) -> Value {
        let (status, error) = lock(&self.seen).clone();
        json!({ "ip": *lock(&self.ip), "error": error, "status": status })
    }

    fn exchange(&self, data: &[u8], wants_answer: bool) -> Res<Value> {
        let ip = lock(&self.ip).clone();
        let socket = UdpSocket::bind("0.0.0.0:0").map_err(text)?;
        socket.send_to(data, (ip.as_str(), self.port)).map_err(text)?;
        if !wants_answer { return Ok(Value::Null); }
        let until = now() + 1500;
        let mut buf = [0u8; 2048];
        while now() < until {
            socket.set_read_timeout(Some(Duration::from_millis(until.saturating_sub(now()).max(1)))).map_err(text)?;
            match socket.recv_from(&mut buf) {
                Ok((n, from)) if from.ip().to_string() == ip => return parse(&buf[..n]),
                Ok(_) => {}
                Err(_) => sleep(20), // nothing yet, or Windows says nobody listens there
            }
        }
        Err(format!("The fan does not answer at {ip}"))
    }

    fn read(&self) -> Res<Value> {
        let mut answer = Err(String::new());
        for _ in 0..3 {
            answer = self.exchange(&packet(READ, 0), true);
            if answer.is_ok() { break; }
        }
        *lock(&self.seen) = (answer.as_ref().ok().cloned(), answer.as_ref().err().cloned());
        answer
    }

    /// Sends a change once and waits for the fan to report it. Never repeated blindly: power and timers are toggles.
    pub fn set(&self, wish: &Value) -> Res<()> {
        let (key, value, id, send) = command(wish)?;
        let _turn = lock(&self.turn); // one thing at a time, so that a reading never lands in the middle of a change
        if lock(&self.ip).is_empty() { return Err("Enter the fan’s address first".into()); }
        let before = self.read()?;
        let done = |s: &Value| s[&key] == value && (key != "manual" || s["speed"] == "manual");
        if done(&before) { return Ok(()); }
        // Sending the running timer again ends it.
        let send = if key == "timer" && value == 0 { before["timer"].as_i64().unwrap_or(0) as u8 } else { send };
        self.exchange(&packet(id, send), false)?;
        for _ in 0..6 {
            sleep(250);
            if done(&self.read()?) { return Ok(()); }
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
        }
        answer.map(|_| ())
    }

    pub fn forget(&self) {
        lock(&self.ip).clear();
        *lock(&self.seen) = (None, None);
    }

    /// The fan has a new address when the router gave it one. It says nothing that tells one fan from another, so only a
    /// single one is taken for it.
    fn find_again(&self, found: &[String]) -> bool {
        let old = lock(&self.ip).clone();
        matches!(found, [ip] if *ip != old && !old.is_empty() && self.connect(ip).is_ok())
    }

    pub fn run(&self) {
        let (mut silent, mut patience) = (0, Patience::default());
        loop {
            if !lock(&self.ip).is_empty() {
                let answers = { let _turn = lock(&self.turn); self.read().is_ok() };
                silent = if answers { 0 } else { silent + 1 };
                if answers { patience = Patience::default(); } else if silent >= 3 && patience.is_up(now()) && self.find_again(&fan_addresses()) { crate::app::save(); }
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
