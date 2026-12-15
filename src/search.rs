//! Looks for devices on the home network: when asked to on the Setup page, and for a Hue Bridge or fan that no longer
//! answers where it was, as routers hand out new addresses now and then. It takes about three seconds.
//! Each kind is asked in the way its maker meant it: by its name (mDNS), or by a call to everyone.
use crate::util::{is_home_ip, now, spawn};
use serde_json::{json, Value};
use std::net::UdpSocket;
use std::time::Duration;

const LISTEN: u64 = 2800;
const NAMES: [(&str, &str); 5] = [("hue", "_hue"), ("wled", "_wled"), ("nanoleaf", "_nanoleafapi"), ("ha", "_home-assistant"), ("plug", "_shelly")];

/// The address this PC has at home, so that a virtual network card is not asked instead. Nothing is sent to find out.
fn own_address() -> Option<String> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    Some(s.local_addr().ok()?.ip().to_string()).filter(|ip| is_home_ip(ip))
}

/// "Who is _hue._tcp.local?" The number comes back with the answer.
pub fn question(number: u16, service: &str) -> Vec<u8> {
    let mut q = [&number.to_be_bytes()[..], &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0]].concat();
    for part in [service, "_tcp", "local"] { q.push(part.len() as u8); q.extend(part.as_bytes()); }
    q.extend([0, 0, 12, 0, 1]); // its pointers, on the internet
    q
}

/// Sends these messages and gives every answer, with its sender, to `read` until the time is up.
fn ask(from: &str, port: u16, messages: &[(Vec<u8>, &str, u16)], read: impl Fn(&[u8], &str) -> Option<Value>) -> Vec<Value> {
    let Ok(s) = UdpSocket::bind((from, port)) else { return Vec::new() };
    let _ = s.set_broadcast(true);
    let mut found: Vec<Value> = Vec::new();
    let (start, mut buf) = (now(), [0u8; 4096]);
    let mut again = 0;
    while now() < start + LISTEN {
        if now() >= start + again * 900 { again += 1; for (m, to, port) in messages { let _ = s.send_to(m, (*to, *port)); } } // some get lost
        let _ = s.set_read_timeout(Some(Duration::from_millis(250)));
        let Ok((n, who)) = s.recv_from(&mut buf) else { continue };
        let who = who.ip().to_string();
        if who == from || !is_home_ip(&who) { continue; }
        if let Some(v) = read(&buf[..n], &who) { if !found.iter().any(|f| f["ip"] == v["ip"] && f["brand"] == v["brand"]) { found.push(v); } }
    }
    found
}

const ALL: &str = "255.255.255.255";
fn one(brand: &str, ip: &str, name: &str) -> Option<Value> { Some(json!({ "brand": brand, "ip": ip, "name": name.trim().chars().take(40).collect::<String>() })) }

/// Those that answer to one of these names.
fn named(me: &str, names: &[(&str, &str)]) -> Vec<Value> {
    let asked: Vec<_> = names.iter().enumerate().map(|(n, (_, s))| (question(0x4b00 + n as u16, s), "224.0.0.251", 5353)).collect();
    ask(me, 0, &asked, |d, ip| {
        let n = (d.len() > 12 && d[6..8] != [0, 0]).then(|| u16::from_be_bytes([d[0], d[1]]).wrapping_sub(0x4b00) as usize)?;
        one(names.get(n)?.0, ip, "")
    })
}
fn fans(me: &str) -> Vec<Value> { ask(me, 0, &[(crate::fan::packet(1, 0), ALL, crate::fan::PORT)], |d, ip| crate::fan::parse(d).ok().and_then(|_| one("blauberg", ip, ""))) }

fn addresses(found: Vec<Value>) -> Vec<String> { found.iter().filter_map(|f| f["ip"].as_str().map(str::to_string)).collect() }
pub fn bridge_addresses() -> Vec<String> { own_address().map_or_else(Vec::new, |me| addresses(named(&me, &NAMES[..1]))) }
pub fn fan_addresses() -> Vec<String> { own_address().map_or_else(Vec::new, |me| addresses(fans(&me))) }

/// When to look again for something that is gone: often at first, as the network may just be starting, then rarely.
#[derive(Default)]
pub struct Patience { tries: u64, next: u64 }
impl Patience {
    pub fn is_up(&mut self, now: u64) -> bool {
        if now < self.next { return false; }
        self.tries += 1;
        self.next = now + if self.tries < 6 { 15_000 } else { 180_000 };
        true
    }
}

type Job = Box<dyn FnOnce(String) -> Vec<Value> + Send>;
/// Which kinds each search finds, and the search.
fn jobs() -> Vec<(&'static [&'static str], Job)> {
    vec![
        (&["hue", "wled", "nanoleaf", "ha", "plug"], Box::new(|me| named(&me, &NAMES))),
        (&["govee"], Box::new(|me| govees(&me))),
        (&["lifx"], Box::new(|me| ask(&me, 0, &[(crate::lamps::lifx_message(101, &[]), ALL, 56700)], |d, ip| one("lifx", ip, &crate::lamps::lifx_state(d)?.name)))),
        (&["daikin"], Box::new(|me| ask(&me, 0, &[(b"DAIKIN_UDP/common/basic_info".to_vec(), ALL, 30050)], |d, ip| {
            let f = crate::air::fields(&String::from_utf8_lossy(d));
            (f.get("ret")? == "OK").then(|| one("daikin", ip, &crate::util::unescape(f.get("name").map_or("", |n| n))))?
        }))),
        (&["gree"], Box::new(|me| ask(&me, 0, &[(br#"{"t":"scan"}"#.to_vec(), ALL, 7000)], |d, ip| serde_json::from_slice::<Value>(d).ok().filter(|v| v["pack"].is_string()).and_then(|_| one("gree", ip, ""))))),
        (&["blauberg"], Box::new(|me| fans(&me))),
    ]
}
fn govees(me: &str) -> Vec<Value> {
    ask(me, 4002, &[(crate::lamps::govee_message("scan", json!({ "account_topic": "reserve" })), "239.255.255.250", 4001)], |d, ip| {
        let v: Value = serde_json::from_slice(d).ok()?;
        let about = &v["msg"]["data"];
        let mut found = (v["msg"]["cmd"] == "scan").then(|| one("govee", ip, about["sku"].as_str().unwrap_or("")))??;
        found["number"] = about["device"].clone();
        Some(found)
    })
}
/// Govee lamps tell their maker's number only here: each address with its number.
pub fn govee_numbers() -> Vec<(String, String)> {
    let found = own_address().map_or_else(Vec::new, |me| govees(&me));
    found.iter().filter_map(|f| Some((f["ip"].as_str()?.to_string(), f["number"].as_str()?.to_string()))).collect()
}

/// The addresses where this kind answers.
pub fn find(brand: &str) -> Vec<String> {
    let Some(me) = own_address() else { return Vec::new() };
    let found = jobs().into_iter().filter(|(kinds, _)| kinds.contains(&brand)).flat_map(|(_, job)| job(me.clone()));
    addresses(found.filter(|f| f["brand"] == brand).collect())
}

pub fn run() -> Vec<Value> {
    let Some(me) = own_address() else { return Vec::new() };
    let running: Vec<_> = jobs().into_iter().map(|(_, job)| { let me = me.clone(); let (tx, rx) = std::sync::mpsc::channel(); spawn(move || { let _ = tx.send(job(me)); }); rx }).collect();
    running.into_iter().filter_map(|r| r.recv_timeout(Duration::from_secs(6)).ok()).flatten().collect()
}
