//! Lights, air conditioners and plugs on the network, against stand-ins on this PC that speak as the makers describe.
//! Each stand-in has an address of its own (127.0.0.x), so they can all use the ports the real ones use.
use crate::home::Home;
use crate::util::{self, lock, sleep, spawn};
use crate::{air, devices, home, lamps, search};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::sync::{Arc, Mutex};

type Log = Arc<Mutex<Vec<String>>>;

/// A web server that notes every request as "METHOD path body" and answers with what `reply` says.
fn web(address: &str, reply: impl Fn(&str, &str, &str) -> (u16, String) + Send + 'static) -> (Log, u16) {
    let server = TcpListener::bind(address).unwrap_or_else(|e| panic!("{address}: {e}"));
    let port = server.local_addr().unwrap().port();
    let log: Log = Arc::default();
    let seen = log.clone();
    spawn(move || for stream in server.incoming() {
        let mut s = stream.unwrap();
        let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let (mut data, mut part) = (Vec::new(), [0u8; 4096]);
        let (head, start) = loop {
            let n = s.read(&mut part).unwrap_or(0);
            if n == 0 { break (String::new(), 0); }
            data.extend(&part[..n]);
            if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") { break (String::from_utf8_lossy(&data[..at]).into_owned(), at + 4); }
        };
        if head.is_empty() { continue; }
        let size = head.lines().filter_map(|l| l.split_once(": ")).find(|(k, _)| k.eq_ignore_ascii_case("content-length")).map_or(0, |(_, v)| v.parse().unwrap());
        while data.len() < start + size { let n = s.read(&mut part).unwrap(); data.extend(&part[..n]); }
        let body = String::from_utf8_lossy(&data[start..]).into_owned();
        let mut first = head.split(' ');
        let (method, path) = (first.next().unwrap(), first.next().unwrap());
        lock(&seen).push(format!("{method} {path} {body}").trim().to_string());
        let (code, text) = reply(method, path, &body);
        let _ = s.write_all(format!("HTTP/1.1 {code} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes());
    });
    (log, port)
}
fn wait(what: impl Fn() -> bool) { for _ in 0..200 { if what() { return; } sleep(10); } panic!("waited too long"); }
fn no_home() -> Arc<Home> { Arc::new(Home::new(json!({}))) }
fn units(list: Value, home: Arc<Home>) -> air::Air { air::Air::new(&list, home) }
/// What the unit says about itself, or why not.
fn status(a: &air::Air) -> Value { let v = a.read(); if v[0]["error"].is_null() { v[0]["status"].clone() } else { v[0]["error"].clone() } }

#[test]
fn wled_strip() {
    let colors: Vec<_> = (0..48).map(|i| [i as f64, 0.0, 255.0]).collect();
    let parts = lamps::wled_packets(&colors, 600);
    assert_eq!(parts.len(), 2);
    assert_eq!((&parts[0][..4], parts[0].len()), (&[4, 3, 0, 0][..], 4 + 480 * 3));
    assert_eq!((&parts[1][..4], parts[1].len()), (&[4, 3, 1, 224][..], 4 + 120 * 3)); // goes on at light 480
    assert_eq!(&parts[1][parts[1].len() - 3..], [47, 0, 255]);

    let (_, _) = web("127.0.0.11:80", |_, path, _| (if path == "/json/info" { 200 } else { 404 }, json!({ "name": " Shelf ", "leds": { "count": 30 } }).to_string()));
    let ear = UdpSocket::bind("127.0.0.11:21324").unwrap();
    let spec = lamps::meet("wled", "127.0.0.11").unwrap();
    assert_eq!((&spec["id"], &spec["name"], &spec["count"]), (&json!("wled-127-0-0-11"), &json!("Shelf"), &json!(30)));
    let (info, mut d) = lamps::device(&spec, &no_home()).unwrap();
    assert_eq!((info.kind.as_deref(), info.positions.len()), (Some("strip"), 30));
    d.connect().unwrap();
    d.send(&vec![[1.0, 2.0, 3.0]; 30]).unwrap();
    let mut buf = [0u8; 2000];
    let n = ear.recv(&mut buf).unwrap();
    assert_eq!((n, &buf[..7]), (4 + 90, &[4, 3, 0, 0, 1, 2, 3][..]));
    assert!(lamps::meet("wled", "8.8.8.8").is_err()); // nothing outside the home is asked
}

#[test]
fn nanoleaf_panels() {
    let layout = json!([{ "panelId": 7, "x": 0, "y": 0, "shapeType": 7 }, { "panelId": 300, "x": 100, "y": 50, "shapeType": 7 }, { "panelId": 0, "x": 50, "y": 10, "shapeType": 12 }]);
    assert_eq!(lamps::panels(&layout), json!([[7, 0.0, 1.0], [300, 1.0, 0.0]])); // the controller is not a light
    assert_eq!(lamps::nanoleaf_packet(json!([[7, 0.0, 1.0], [300, 1.0, 0.0]]).as_array().unwrap(), &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]),
        [0, 2, 0, 7, 1, 2, 3, 0, 0, 1, 1, 44, 4, 5, 6, 0, 0, 1]);

    let (log, _) = web("127.0.0.16:16021", move |_, path, _| match path {
        "/api/v1/new" => (200, json!({ "auth_token": "abc123" }).to_string()),
        "/api/v1/abc123/" => (200, json!({ "name": "Shapes", "panelLayout": { "layout": { "positionData": layout } } }).to_string()),
        "/api/v1/abc123/effects/select" => (200, "\"Northern Lights\"".into()),
        _ => (204, String::new()),
    });
    let ear = UdpSocket::bind("127.0.0.16:60222").unwrap();
    let spec = lamps::meet("nanoleaf", "127.0.0.16").unwrap();
    let (info, mut d) = lamps::device(&spec, &no_home()).unwrap();
    assert_eq!((info.name.as_str(), info.positions.as_slice()), ("Shapes", &[0.0, 1.0][..]));
    d.connect().unwrap();
    d.send(&[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]).unwrap();
    let mut buf = [0u8; 100];
    assert_eq!((ear.recv(&mut buf).unwrap(), buf[1]), (18, 2));
    d.release().unwrap();
    assert_eq!(lock(&log).last().unwrap(), r#"PUT /api/v1/abc123/effects {"select":"Northern Lights"}"#); // what it showed before

    // An answer without an end is not taken as it is.
    let many: Vec<Value> = (0..2000).map(|n| json!({ "panelId": n, "x": n, "y": 0, "shapeType": 7 })).collect();
    assert_eq!(lamps::panels(&many.into()).as_array().unwrap().len(), 500);
}

/// Someone chooses a scene in the lamp's own app while KB.Setup drives it.
#[test]
fn nanoleaf_is_taken_back_for_new_colours_only() {
    let shows = Arc::new(Mutex::new("Forest".to_string()));
    let now = shows.clone();
    let (log, _) = web("127.0.0.50:16021", move |method, path, body| match (method, path) {
        ("GET", "/api/v1/key/effects/select") => (200, json!(*lock(&now)).to_string()),
        ("GET", "/api/v1/key/state") => (200, json!({ "on": { "value": false }, "brightness": { "value": 40, "max": 100, "min": 0 }, "hue": { "value": 1 } }).to_string()),
        ("PUT", "/api/v1/key/effects") => { if body.contains("extControl") { *lock(&now) = "*ExtControl*".into(); } (204, String::new()) }
        _ => (204, String::new()),
    });
    let ear = UdpSocket::bind("127.0.0.50:60222").unwrap();
    ear.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
    let spec = json!({ "id": "nanoleaf-1", "brand": "nanoleaf", "ip": "127.0.0.50", "key": "key", "name": "Shapes", "panels": [[7, 0.0, 0.5]] });
    let (_, mut d) = lamps::device(&spec, &no_home()).unwrap();
    let taken = || lock(&log).iter().filter(|l| l.contains("extControl")).count();
    let (red, blue) = ([[255.0, 0.0, 0.0]], [[0.0, 0.0, 255.0]]);
    d.connect().unwrap();
    d.send(&red).unwrap();
    d.check().unwrap();
    d.send(&blue).unwrap();
    assert_eq!(taken(), 1, "still ours, so nothing is asked for again");

    *lock(&shows) = "Northern Lights".into();
    d.check().unwrap();
    d.send(&blue).unwrap(); // sent again now and then: the scene that someone chose stays
    assert_eq!(taken(), 1);
    d.send(&red).unwrap();
    assert_eq!((taken(), lock(&shows).as_str()), (2, "*ExtControl*"));
    d.check().unwrap();
    d.send(&blue).unwrap();
    assert_eq!(taken(), 2, "once is enough");

    // It connects again after a while without network. What it showed at first is what it gets back, as bright, and off.
    d.close();
    d.connect().unwrap();
    d.release().unwrap();
    let last: Vec<String> = lock(&log).iter().rev().take(2).cloned().collect();
    assert_eq!(last[1], r#"PUT /api/v1/key/effects {"select":"Forest"}"#);
    let state: Value = serde_json::from_str(last[0].strip_prefix("PUT /api/v1/key/state ").unwrap()).unwrap();
    assert_eq!(state, json!({ "on": { "value": false }, "brightness": { "value": 40 } }));
}

/// A lamp that was switched off by hand must not come on because Home Assistant started again.
#[test]
fn a_lamp_in_home_assistant_is_not_told_twice() {
    let way = Arc::new(Mutex::new("off".to_string())); // what is said about the lamp, or nothing: Home Assistant itself is not there
    let now = way.clone();
    let (log, port) = web("127.0.0.1:0", move |_, path, _| match (lock(&now).as_str(), path) {
        ("", _) => (502, "{}".into()),
        (state, "/api/states/light.desk") => (200, json!({ "entity_id": "light.desk", "state": state, "attributes": {} }).to_string()),
        _ => (200, "[]".into()),
    });
    let h = Arc::new(Home::new(json!({ "url": format!("http://127.0.0.1:{port}"), "token": "a-token-that-is-long-enough" })));
    let (_, mut d) = lamps::device(&json!({ "id": "ha-light-desk", "brand": "ha", "entity": "light.desk", "name": "Desk", "color": true, "dimmable": true }), &h).unwrap();
    let told = || lock(&log).iter().filter(|l| l.contains("/turn_")).count();
    let red = [[255.0, 0.0, 0.0]];
    d.connect().unwrap();
    d.send(&red).unwrap();
    assert_eq!(told(), 1);
    lock(&way).clear();
    assert!(d.check().is_err());
    d.close();
    *lock(&way) = "unavailable".into(); // it has just started, and does not know its lamps yet
    assert!(d.connect().is_err());
    *lock(&way) = "off".into();
    d.connect().unwrap();
    d.send(&red).unwrap();
    assert_eq!(told(), 1, "nothing new to say");
    d.send(&[[0.0, 0.0, 255.0]]).unwrap();
    assert_eq!(told(), 2);
    // The lamp itself lost its power: it comes back as it likes, so it is told.
    *lock(&way) = "unavailable".into();
    assert!(d.check().is_err());
    d.close();
    *lock(&way) = "on".into();
    d.connect().unwrap();
    d.send(&[[0.0, 0.0, 255.0]]).unwrap();
    assert_eq!(told(), 3);
    // An order that did not arrive is given again.
    lock(&way).clear();
    assert!(d.send(&red).is_err());
    *lock(&way) = "on".into();
    d.connect().unwrap();
    d.send(&red).unwrap();
    assert_eq!(lock(&log).iter().filter(|l| l.contains("/turn_") && l.contains("[255,0,0]")).count(), 3);
}

#[test]
fn lifx_bulb() {
    // The example in LIFX' own documentation: green, for 1024 ms.
    let green = lamps::lifx_color(&[0.0, 255.0, 0.0]);
    assert_eq!(green, [0x5555, 0xffff, 0xffff, 3500]);
    let body = [&[0u8][..], green.map(u16::to_le_bytes).as_flattened(), &1024u32.to_le_bytes()].concat();
    let m = lamps::lifx_message(102, &body);
    assert_eq!((&m[..4], m.len(), &m[32..]), (&[0x31, 0, 0, 0x34][..], 0x31, &[0x66, 0, 0, 0, 0, 0x55, 0x55, 0xff, 0xff, 0xff, 0xff, 0xac, 0x0d, 0, 4, 0, 0][..]));

    let bulb = UdpSocket::bind("127.0.0.14:56700").unwrap();
    let heard: Arc<Mutex<Vec<(u16, Vec<u8>)>>> = Arc::default();
    let seen = heard.clone();
    spawn(move || {
        let mut buf = [0u8; 500];
        loop {
            let (n, from) = bulb.recv_from(&mut buf).unwrap();
            let kind = u16::from_le_bytes([buf[32], buf[33]]);
            lock(&seen).push((kind, buf[36..n].to_vec()));
            if kind == 101 {
                let mut name = b"Reading lamp".to_vec();
                name.resize(32, 0);
                let state = [&[1, 0, 2, 0, 3, 0, 4, 0, 0, 0, 255, 255][..], &name, &[0; 8]].concat();
                bulb.send_to(&lamps::lifx_message(107, &state), from).unwrap();
            }
        }
    });
    let spec = lamps::meet("lifx", "127.0.0.14").unwrap();
    assert_eq!(spec["name"], "Reading lamp");
    let (_, mut d) = lamps::device(&spec, &no_home()).unwrap();
    d.connect().unwrap();
    d.send(&[[0.0, 255.0, 0.0]]).unwrap();
    d.send(&[[0.0; 3]]).unwrap();
    d.release().unwrap();
    wait(|| lock(&heard).len() >= 7);
    let sent: Vec<_> = lock(&heard).iter().filter(|(k, _)| *k != 101).cloned().collect();
    assert_eq!(sent.iter().map(|s| s.0).collect::<Vec<_>>(), [102, 117, 117, 102, 117]); // colour, on, off, then as it was
    assert_eq!((&sent[1].1[..2], &sent[2].1[..2], &sent[3].1[1..9]), (&[255, 255][..], &[0, 0][..], &[1, 0, 2, 0, 3, 0, 4, 0][..]));
}

#[test]
fn govee_lamp() {
    let lamp = UdpSocket::bind("127.0.0.17:4003").unwrap();
    let heard: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = heard.clone();
    spawn(move || {
        let mut buf = [0u8; 1000];
        let mut asked = 0;
        loop {
            let (n, _) = lamp.recv_from(&mut buf).unwrap();
            let v: Value = serde_json::from_slice(&buf[..n]).unwrap();
            if v["msg"]["cmd"] == "devStatus" {
                asked += 1;
                if asked == 1 { continue; } // the first question gets lost
                let answer = lamps::govee_message("devStatus", json!({ "onOff": 1, "brightness": 55, "color": { "r": 9, "g": 8, "b": 7 }, "colorTemInKelvin": 0 }));
                lamp.send_to(&answer, "127.0.0.1:4002").unwrap();
            } else { lock(&seen).push(v["msg"].clone()); }
        }
    });
    let spec = lamps::meet("govee", "127.0.0.17").unwrap();
    let (_, mut d) = lamps::device(&spec, &no_home()).unwrap();
    d.connect().unwrap();
    assert_eq!(d.doubt(), "");
    d.send(&[[127.5, 0.0, 0.0]]).unwrap();
    d.release().unwrap();
    wait(|| lock(&heard).len() >= 6);
    let h = lock(&heard).clone();
    assert_eq!((&h[0], &h[1]["data"], &h[2]["data"]), (&json!({ "cmd": "turn", "data": { "value": 1 } }), &json!({ "value": 50 }), &json!({ "color": { "r": 255, "g": 0, "b": 0 }, "colorTemInKelvin": 0 })));
    assert_eq!((&h[3]["data"], &h[4]["data"]["color"]), (&json!({ "value": 55 }), &json!({ "r": 9, "g": 8, "b": 7 })));
}

#[test]
fn daikin() {
    let state = Arc::new(Mutex::new("ret=OK,pow=1,mode=3,stemp=22.0,shum=0,dt3=22.0,dh3=0,dt4=25.0,dh4=0,f_rate=A,f_dir=0".to_string()));
    let shared = state.clone();
    let (log, _) = web("127.0.0.12:80", move |_, path, _| (200, match path.split('?').next().unwrap() {
        "/common/basic_info" => "ret=OK,type=aircon,name=%4c%69%76%69%6e%67".into(),
        "/aircon/get_control_info" => lock(&shared).clone(),
        "/aircon/get_sensor_info" => "ret=OK,htemp=23.5,hhum=-,otemp=-4.0,err=0,cmpfreq=0".into(),
        _ => "ret=OK,adv=".to_string(),
    }));
    let spec = air::meet("daikin", "127.0.0.12").unwrap();
    assert_eq!((&spec["name"], &spec["kind"]), (&json!("Living"), &json!("ac")));
    let a = units(json!([spec]), no_home());
    let s = status(&a);
    assert_eq!((&s["on"], &s["target"], &s["mode"], &s["now"], &s["outside"], &s["humidity"], &s["swing"]), (&json!(true), &json!(22.0), &json!("3"), &json!(23.5), &json!(-4.0), &Value::Null, &json!(false)));
    a.set("daikin-127-0-0-12", &json!({ "mode": "4" })).unwrap(); // each mode keeps its own temperature
    assert_eq!(lock(&log).last().unwrap(), "GET /aircon/set_control_info?pow=1&mode=4&stemp=25.0&shum=0&f_rate=A&f_dir=0");
    a.set("daikin-127-0-0-12", &json!({ "target": 20.5 })).unwrap();
    assert_eq!(lock(&log).last().unwrap(), "GET /aircon/set_control_info?pow=1&mode=3&stemp=20.5&shum=0&f_rate=A&f_dir=0");
    for wrong in [json!({ "target": 60 }), json!({ "mode": "9" }), json!({ "level": 5 }), json!({ "on": true, "swing": true }), json!({})] { assert!(a.set("daikin-127-0-0-12", &wrong).is_err(), "{wrong}"); }
    *lock(&state) = "ret=PARAM NG".into();
    assert!(air::meet("daikin", "127.0.0.12").is_err());
}

#[test]
fn gree() {
    const FIRST: &str = "a3K8Bx%2r8Y7#xDh";
    const OWN: &str = "0123456789abcdef";
    let words = json!({ "t": "status", "cols": ["Pow"] });
    assert_eq!(air::gree_open(FIRST, &air::gree_pack(FIRST, &words).unwrap().into()).unwrap(), words);
    assert!(air::gree_open(OWN, &air::gree_pack(FIRST, &words).unwrap().into()).is_err());

    let unit = UdpSocket::bind("127.0.0.15:7000").unwrap();
    let orders: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = orders.clone();
    spawn(move || {
        let mut buf = [0u8; 4000];
        loop {
            let (n, from) = unit.recv_from(&mut buf).unwrap();
            let m: Value = serde_json::from_slice(&buf[..n]).unwrap();
            let (key, answer) = if m["t"] == "scan" { (FIRST, json!({ "t": "dev", "cid": "f4911e", "mac": "f4911e", "name": "Bedroom" })) } else {
                let key = if m["i"] == 1 { FIRST } else { OWN };
                let o = air::gree_open(key, &m["pack"]).unwrap();
                (key, match o["t"].as_str().unwrap() {
                    "bind" => json!({ "t": "bindok", "mac": "f4911e", "key": OWN, "r": 200 }),
                    "status" => json!({ "t": "dat", "mac": "f4911e", "r": 200, "cols": o["cols"], "dat": [1, 4, 23, 0, 1, 62] }),
                    _ => { lock(&seen).push(o); json!({ "t": "res", "mac": "f4911e", "r": 200 }) }
                })
            };
            unit.send_to(json!({ "t": "pack", "i": 1, "uid": 0, "cid": "f4911e", "tcid": "", "pack": air::gree_pack(key, &answer).unwrap() }).to_string().as_bytes(), from).unwrap();
        }
    });
    let spec = air::meet("gree", "127.0.0.15").unwrap();
    assert_eq!((&spec["name"], &spec["key"]), (&json!("Bedroom"), &json!(OWN)));
    let a = units(json!([spec]), no_home());
    assert_eq!(a.list()[0].get("key"), None); // the page never gets it
    let s = status(&a);
    assert_eq!((&s["on"], &s["mode"], &s["target"], &s["now"], &s["swing"]), (&json!(true), &json!("4"), &json!(23), &json!(22), &json!(true)));
    for wish in [json!({ "on": false }), json!({ "target": 25 }), json!({ "fan": "3" })] { a.set("gree-127-0-0-15", &wish).unwrap(); }
    let o = lock(&orders).clone();
    assert_eq!((&o[0]["opt"], &o[0]["p"], &o[1]["opt"], &o[1]["p"], &o[2]["p"]), (&json!(["Pow"]), &json!([0]), &json!(["TemUn", "SetTem"]), &json!([0, 25]), &json!([3, 0, 0])));
}

#[test]
fn plugs() {
    let on = Arc::new(Mutex::new(false));
    let shared = on.clone();
    let _ = web("127.0.0.13:80", move |_, path, _| match path {
        "/shelly" => (200, json!({ "gen": 2, "name": null }).to_string()),
        "/rpc/Switch.GetStatus?id=0" => (200, json!({ "id": 0, "output": *lock(&shared) }).to_string()),
        "/rpc/Switch.Set?id=0&on=true" => { *lock(&shared) = true; (200, json!({ "was_on": false }).to_string()) }
        _ => (404, "{}".into()),
    });
    let a = units(json!([air::meet("plug", "127.0.0.13").unwrap()]), no_home());
    assert_eq!(status(&a), json!({ "on": false }));
    a.set("plug-127-0-0-13", &json!({ "on": true })).unwrap();
    assert_eq!((*lock(&on), status(&a)), (true, json!({ "on": true })));

    let _ = web("127.0.0.18:80", |_, path, _| match path { "/cm?cmnd=Power" => (200, r#"{"POWER":"ON"}"#.into()), _ => (404, String::new()) });
    assert_eq!(status(&units(json!([air::meet("plug", "127.0.0.18").unwrap()]), no_home())), json!({ "on": true }));
    // What hangs on it uses, where the plug measures that. Each make tells it in its own place.
    let uses = |ip: &str| status(&units(json!([air::meet("plug", ip).unwrap()]), no_home()));
    let _ = web("127.0.0.31:80", |_, path, _| match path {
        "/shelly" => (200, r#"{"gen":3,"name":"Heater"}"#.into()),
        "/rpc/Switch.GetStatus?id=0" => (200, r#"{"id":0,"output":true,"apower":1204.6}"#.into()),
        _ => (404, "{}".into()),
    });
    assert_eq!(uses("127.0.0.31"), json!({ "on": true, "watts": 1204.6 }));
    let valid = Arc::new(Mutex::new(true));
    let shared = valid.clone();
    let _ = web("127.0.0.32:80", move |_, path, _| match path {
        "/shelly" => (200, r#"{"type":"SHPLG-S"}"#.into()),
        "/relay/0" => (200, r#"{"ison":true}"#.into()),
        "/meter/0" => (200, json!({ "power": 8.25, "is_valid": *lock(&shared) }).to_string()),
        _ => (404, "{}".into()),
    });
    assert_eq!(uses("127.0.0.32"), json!({ "on": true, "watts": 8.25 }));
    *lock(&valid) = false;
    assert_eq!(uses("127.0.0.32"), json!({ "on": true }), "a meter that does not trust itself is not shown");
    for (ip, energy, want) in [("127.0.0.33", r#"{"ENERGY":{"Power":42}}"#, json!({ "on": true, "watts": 42.0 })), ("127.0.0.34", r#"{"ENERGY":{"Power":[3,4]}}"#, json!({ "on": true })), ("127.0.0.35", r#"{"ENERGY":{"Power":-5}}"#, json!({ "on": true }))] {
        let _ = web(&format!("{ip}:80"), move |_, path, _| match path {
            "/cm?cmnd=Power" => (200, r#"{"POWER":"ON"}"#.into()),
            "/cm?cmnd=Status%208" => (200, format!(r#"{{"StatusSNS":{energy}}}"#)),
            _ => (404, String::new()),
        });
        assert_eq!(uses(ip), want);
    }

    let _ = web("127.0.0.19:80", |_, _, _| (200, "<html>a router</html>".into()));
    assert!(air::meet("plug", "127.0.0.19").is_err());
}

#[test]
fn home_assistant() {
    const TOKEN: &str = "a-token-that-is-long-enough";
    let climate = json!({ "entity_id": "climate.bedroom", "state": "off", "attributes": { "friendly_name": "Bedroom", "hvac_modes": ["off", "heat", "cool", "heat_cool"], "temperature": 21, "min_temp": 16, "max_temp": 30, "current_temperature": 19.5, "fan_modes": ["auto", "low"], "fan_mode": "low" } });
    let lamp = json!({ "entity_id": "light.desk", "state": "on", "attributes": { "friendly_name": "Desk", "supported_color_modes": ["color_temp", "xy"] } });
    let all = json!([climate, lamp, { "entity_id": "sensor.power", "state": "5", "attributes": {} }]);
    let (log, port) = web("127.0.0.1:0", move |_, path, _| match path {
        "/api/" => (200, r#"{"message":"API running."}"#.into()),
        "/api/states" => (200, all.to_string()),
        "/api/states/climate.bedroom" => (200, climate.to_string()),
        "/api/states/light.desk" => (200, lamp.to_string()),
        p if p.starts_with("/api/services/") => (200, "[]".into()),
        _ => (404, "{}".into()),
    });
    let h = Arc::new(Home::new(json!({})));
    assert!(h.connect(&format!("http://127.0.0.1:{port}"), "short").is_err());
    h.connect(&format!("http://127.0.0.1:{port}/"), TOKEN).unwrap();
    assert!(!h.snapshot().to_string().contains(TOKEN));
    let things = home::useful(&h.states().unwrap());
    assert_eq!(json!(things), json!([{ "entity": "climate.bedroom", "domain": "climate", "name": "Bedroom", "color": false, "dimmable": false }, { "entity": "light.desk", "domain": "light", "name": "Desk", "color": true, "dimmable": true }]));

    let a = units(json!([{ "id": "ha-climate-bedroom", "brand": "ha", "entity": "climate.bedroom", "name": "Bedroom", "kind": "ac" }]), h.clone());
    let s = status(&a);
    assert_eq!((&s["on"], &s["target"], &s["now"], &s["modes"][0], &s["fan"], s.get("mode")), (&json!(false), &json!(21), &json!(19.5), &json!(["heat", "Heat"]), &json!("low"), None));
    for (wish, want) in [(json!({ "on": true }), r#"set_hvac_mode {"entity_id":"climate.bedroom","hvac_mode":"heat_cool"}"#), (json!({ "target": 22.5 }), r#"set_temperature {"entity_id":"climate.bedroom","temperature":22.5}"#),
        (json!({ "fan": "auto" }), r#"set_fan_mode {"entity_id":"climate.bedroom","fan_mode":"auto"}"#)] {
        a.set("ha-climate-bedroom", &wish).unwrap();
        assert_eq!(lock(&log).last().unwrap(), &format!("POST /api/services/climate/{want}"));
    }

    let (_, mut d) = lamps::device(&json!({ "id": "ha-light-desk", "brand": "ha", "entity": "light.desk", "name": "Desk", "color": true, "dimmable": true }), &h).unwrap();
    d.connect().unwrap();
    d.send(&[[0.0, 51.0, 0.0]]).unwrap();
    assert_eq!(lock(&log).last().unwrap(), r#"POST /api/services/light/turn_on {"entity_id":"light.desk","rgb_color":[0,255,0],"brightness":51,"transition":0.8}"#);
    d.send(&[[0.0; 3]]).unwrap();
    assert_eq!(lock(&log).last().unwrap(), r#"POST /api/services/light/turn_off {"entity_id":"light.desk"}"#);

    assert_eq!(home::parts("https://home.example.org"), Some((true, "home.example.org".into(), 443)));
    assert_eq!(home::parts("homeassistant.local"), Some((false, "homeassistant.local".into(), 8123)));
    for wrong in ["", "http://", "http://a b", "http://a:port", "http://a/../b"] { assert_eq!(home::parts(wrong), None, "{wrong}"); }
    assert!(home::is_entity("light.desk_2") && !home::is_entity("light.desk/../../x") && !home::is_entity("light"));
}

#[test]
fn who_is_asked_and_who_drives() {
    let q = search::question(0x4b01, "_wled");
    assert_eq!(q, [&[0x4b, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0][..], b"\x05_wled\x04_tcp\x05local\x00", &[0, 12, 0, 1]].concat());
    assert!(devices::is_ours(Some("mouse"), "Logitech G Pro Wireless (wired)", "HID: \\\\?\\hid#vid_046d&pid_c088&mi_02"));
    assert!(devices::is_ours(Some("mousepad"), "Razer Goliathus", "HID: \\\\?\\HID#VID_1532&PID_0C01&MI_00"));
    assert!(!devices::is_ours(Some("keyboard"), "Corsair K70", "HID: \\\\?\\hid#vid_1b1c&pid_1b13"));
    assert!(!devices::is_ours(Some("pc"), "Some memory", "I2C: 0x58"));
    for (ip, home) in [("192.168.1.4", true), ("10.0.0.9", true), ("172.16.3.2", true), ("8.8.8.8", false), ("example.org", false), ("192.168.1", false)] { assert_eq!(util::is_home_ip(ip), home, "{ip}"); }
}

/// A thing that got a new address from the router is the same thing, and a stranger at its old address is not.
#[test]
fn a_new_address_is_followed() {
    use crate::again::{look, settle, step, Act, Known, Who};
    let wled = |ip: &str, mac: Value| web(&format!("{ip}:80"), move |_, _, _| (200, json!({ "name": "WLED", "mac": mac, "leds": { "count": 30 } }).to_string()));
    let _old = wled("127.0.0.41", json!("AA:BB:CC:00:00:01"));
    let _new = wled("127.0.0.42", json!("aabbcc000002"));
    let _mute = wled("127.0.0.43", Value::Null);
    let spec = |ip: &str, number: Value| json!({ "id": "wled-127-0-0-41", "brand": "wled", "ip": ip, "name": "Shelf", "number": number });
    let nobody = || -> Vec<String> { panic!("one that is where it was is not looked for") };

    assert_eq!(look(&spec("127.0.0.41", Value::Null), nobody), Who::First("aabbcc000001".into()));
    assert_eq!(look(&spec("127.0.0.41", json!("aabbcc000001")), nobody), Who::Itself);
    let both = || vec!["127.0.0.43".to_string(), "127.0.0.41".into(), "127.0.0.42".into()];
    assert_eq!(look(&spec("127.0.0.41", json!("aabbcc000002")), both), Who::Moved("127.0.0.42".into()));
    assert_eq!(look(&spec("127.0.0.44", json!("aabbcc000002")), both), Who::Moved("127.0.0.42".into()), "nothing is left at the old one");
    assert_eq!(look(&spec("127.0.0.41", json!("aabbcc000009")), both), Who::Stranger);
    assert_eq!(look(&spec("127.0.0.44", json!("aabbcc000009")), both), Who::Silent);
    assert_eq!(look(&spec("127.0.0.43", Value::Null), nobody), Who::Silent, "one that does not tell who it is stays as it is");

    // The same over time. One that works is asked at first and then every ten minutes, and one that is gone is not looked for each time.
    let (minute, mut k) = (60_000, Known::default());
    assert_eq!(step(&mut k, &spec("127.0.0.41", Value::Null), true, 1, nobody), Act::Keep("aabbcc000001".into()));
    assert_eq!(step(&mut k, &spec("127.0.0.44", json!("aabbcc000002")), true, minute, nobody), Act::Nothing, "it works, so it is left in peace");
    assert_eq!(step(&mut k, &spec("127.0.0.44", Value::Null), false, 2 * minute, nobody), Act::Nothing, "gone, and it never told who it is");
    let ours = spec("127.0.0.41", json!("aabbcc000002"));   // and another one answers there
    assert_eq!(step(&mut k, &ours, true, 11 * minute, Vec::new), Act::LeaveAlone);
    assert_eq!(step(&mut k, &ours, false, 11 * minute + 1000, nobody), Act::Nothing, "already left alone, and looked for a moment ago");
    assert_eq!(step(&mut k, &ours, false, 12 * minute, both), Act::Start("127.0.0.42".into()));
    let back = spec("127.0.0.41", json!("aabbcc000001"));
    assert_eq!(step(&mut k, &spec("127.0.0.41", json!("aabbcc000009")), false, 13 * minute, both), Act::LeaveAlone);
    assert_eq!(step(&mut k, &back, false, 14 * minute, nobody), Act::Start("127.0.0.41".into()), "it is back where it was");
    assert_eq!(step(&mut k, &back, false, 15 * minute, nobody), Act::Nothing);

    // Added by hand: the same strip keeps its id and the name its owner gave it, another one at an old address gets its own.
    let kept = [spec("127.0.0.44", json!("aabbcc000002"))];
    let again = settle(lamps::meet("wled", "127.0.0.42").unwrap(), &kept);
    assert_eq!((&again["id"], &again["name"], &again["ip"]), (&json!("wled-127-0-0-41"), &json!("Shelf"), &json!("127.0.0.42")));
    let other = settle(lamps::meet("wled", "127.0.0.41").unwrap(), &kept);
    assert_eq!((&other["id"], &other["name"]), (&json!("wled-127-0-0-41-2"), &json!("WLED")));
    assert_eq!(settle(lamps::meet("wled", "127.0.0.43").unwrap(), &kept)["id"], "wled-127-0-0-43");
}
