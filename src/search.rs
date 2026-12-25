//! Looks for devices on the home network: when asked to on the Setup page, and for a Hue Bridge or fan that no longer
//! answers where it was, as routers hand out new addresses now and then. It takes about three seconds.
//! Each kind is asked in the way its maker meant it: by its name (mDNS), or by a call to everyone.
use crate::util::{is_home_ip, spawn, ticks};
use serde_json::{json, Value};
use std::net::UdpSocket;
use std::time::Duration;

const LISTEN: u64 = 2800;
const MOST: usize = 200; // nobody has more at home, but something that answers without end could fill the memory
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

/// What it calls itself in such an answer: the first part of the name that the first pointer leads to.
pub fn called(d: &[u8]) -> Option<String> {
    let number = |at: usize| Some(u16::from_be_bytes([*d.get(at)?, *d.get(at + 1)?]) as usize);
    // Past a name: part by part to its end, or to a jump to one that came before.
    let past = |mut at: usize| -> Option<usize> { loop { match *d.get(at)? { 0 => return Some(at + 1), n if n >= 0xc0 => return Some(at + 2), n => at += 1 + n as usize } } };
    let mut at = 12;
    for _ in 0..number(4)? { at = past(at)? + 4; } // the question comes back first
    for _ in 0..number(6)? {
        let head = past(at)?;
        let (data, size) = (head + 10, number(head + 8)?);
        if number(head)? == 12 { let n = *d.get(data)? as usize; return Some(String::from_utf8_lossy(d.get(data + 1..data + 1 + n)?).into_owned()); }
        at = data + size;
    }
    None
}

/// Each thing once, and only so many.
fn note(found: &mut Vec<Value>, v: Value) {
    if found.len() < MOST && !found.iter().any(|f| f["ip"] == v["ip"] && f["brand"] == v["brand"]) { found.push(v); }
}
/// Sends these messages and gives every answer, with its sender, to `read` until the time is up.
fn ask(from: &str, port: u16, messages: &[(Vec<u8>, &str, u16)], read: impl Fn(&[u8], &str) -> Option<Value>) -> Vec<Value> {
    let Ok(s) = UdpSocket::bind((from, port)) else { return Vec::new() };
    let _ = s.set_broadcast(true);
    let mut found: Vec<Value> = Vec::new();
    let (start, mut buf) = (ticks(), [0u8; 4096]);
    let mut again = 0;
    while ticks() < start + LISTEN {
        if ticks() >= start + again * 900 { again += 1; for (m, to, port) in messages { let _ = s.send_to(m, (*to, *port)); } } // some get lost
        let _ = s.set_read_timeout(Some(Duration::from_millis(250)));
        let Ok((n, who)) = s.recv_from(&mut buf) else { continue };
        let who = who.ip().to_string();
        if who == from || !is_home_ip(&who) { continue; }
        if let Some(v) = read(&buf[..n], &who) { note(&mut found, v); }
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
        let mut found = one(names.get(n)?.0, ip, "")?;
        found["called"] = called(d).into();
        Some(found)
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

/// The addresses where something like this may be now: where its kind answers. A Nanoleaf only answers with the key that was
/// made for us, so that is shown to none but those that have its name.
pub fn find(spec: &Value) -> Vec<String> {
    let Some(me) = own_address() else { return Vec::new() };
    let mine = |kinds: &[&str]| kinds.iter().any(|k| spec["brand"] == *k);
    addresses(jobs().into_iter().filter(|(kinds, _)| mine(kinds)).flat_map(|(_, job)| job(me.clone())).filter(|f| may_be(spec, f)).collect())
}
fn may_be(spec: &Value, found: &Value) -> bool {
    found["brand"] == spec["brand"] && (spec["brand"] != "nanoleaf" || spec["called"].is_string() && found["called"] == spec["called"])
}

pub fn run() -> Vec<Value> {
    let Some(me) = own_address() else { return Vec::new() };
    let running: Vec<_> = jobs().into_iter().map(|(_, job)| { let me = me.clone(); let (tx, rx) = std::sync::mpsc::channel(); spawn(move || { let _ = tx.send(job(me)); }); rx }).collect();
    running.into_iter().filter_map(|r| r.recv_timeout(Duration::from_secs(6)).ok()).flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer as a Nanoleaf gives it: the question, then a pointer to its own name.
    fn answer(name: &str) -> Vec<u8> {
        let mut d = question(0x4b02, "_nanoleafapi");
        (d[2], d[7]) = (0x84, 1);
        let data = [&[name.len() as u8], name.as_bytes(), &[0xc0, 12]].concat();
        d.extend([&[0xc0, 12, 0, 12, 0, 1, 0, 0, 0, 120, 0, data.len() as u8][..], &data].concat());
        d
    }

    #[test]
    fn a_key_is_only_shown_to_the_lamp_with_that_name() {
        let d = answer("Shapes 1A2B");
        assert_eq!(called(&d).as_deref(), Some("Shapes 1A2B"));
        for n in 0..d.len() - 2 { assert_eq!(called(&d[..n]), None, "cut off at {n}"); }
        assert_eq!(called(&question(0x4b02, "_nanoleafapi")), None);
        let found = |name: &str| json!({ "brand": "nanoleaf", "ip": "192.168.1.30", "called": name });
        let lamp = json!({ "brand": "nanoleaf", "name": "Above the sofa", "called": "Shapes 1A2B", "key": "k" });
        assert!(may_be(&lamp, &found("Shapes 1A2B")) && !may_be(&lamp, &found("Shapes 9")));
        assert!(!may_be(&json!({ "brand": "nanoleaf", "key": "k" }), &found("Shapes 1A2B")), "its name is not known yet");
        assert!(may_be(&json!({ "brand": "wled" }), &json!({ "brand": "wled", "called": "x" })), "the others are asked without a key");
    }

    #[test]
    fn there_is_an_end_to_what_is_found() {
        let mut found = Vec::new();
        for n in 0..300 { for _ in 0..2 { note(&mut found, json!({ "brand": "lifx", "ip": format!("10.0.{}.{}", n / 250, n % 250) })); } }
        assert_eq!(found.len(), MOST);
        assert_ne!(found[0]["ip"], found[1]["ip"]);
    }
}
