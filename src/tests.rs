//! Compares every calculation with what the Node version answered. tests/fixtures.json has the cases.
use crate::{color, devices, engine, fan, games, hue, live, openrgb, picture, sound, state, util};
use serde_json::{json, Value};
use std::sync::LazyLock;

static CASES: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("../tests/fixtures.json")).unwrap());
fn cases(name: &str) -> &'static Vec<Value> { CASES[name].as_array().unwrap() }

/// The same, apart from the last digits of numbers.
fn alike(a: &Value, b: &Value, slack: f64) -> bool {
    match (a, b) {
        (Value::Number(_), Value::Number(_)) => (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() <= slack,
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| alike(a, b, slack)),
        (Value::Object(x), Value::Object(y)) => x.keys().chain(y.keys()).all(|k| alike(&a[k], &b[k], slack)), // null and missing are the same
        _ => a == b,
    }
}
#[track_caller]
fn check(got: Value, want: &Value, slack: f64) { assert!(alike(&got, want, slack), "\n got {got}\nwant {want}"); }
fn result(r: Result<Value, String>) -> Value { r.map_or_else(|e| json!({ "error": e }), |v| json!({ "ok": v })) }
fn rgb(v: &Value) -> color::Rgb { std::array::from_fn(|i| v[i].as_f64().unwrap()) }
fn rgbs(v: &Value) -> Option<Vec<color::Rgb>> { v.as_array().map(|a| a.iter().map(rgb).collect()) }
fn readings(v: &Value) -> color::Live { color::Live { screen: rgbs(&v["screen"]), movie: rgbs(&v["movie"]), level: v["level"].as_f64().unwrap() } }
fn bytes(v: &Value) -> Vec<u8> { v.as_array().unwrap().iter().map(|b| b.as_u64().unwrap() as u8).collect() }
fn num(v: &Value) -> f64 { v.as_f64().unwrap() }

#[test]
fn colours() {
    for c in cases("colors") {
        check(json!(color::color_at(&color::look(&Value::Null, &c["look"]), num(&c["x"]), num(&c["t"]), &readings(&c["live"]))), &c["want"], 0.0);
    }
    for c in cases("vivid") {
        check(json!([color::vivid(rgb(&c["c"]), 1.7, 0.5), color::vivid(rgb(&c["c"]), 1.4, 0.75)]), &c["want"], 0.0);
        let (xy, level) = color::rgb_to_hue(rgb(&c["c"]).map(color::round));
        check(json!({ "xy": xy.map(|(x, y)| json!({ "x": x, "y": y })), "level": level }), &c["hue"], 1e-9);
    }
    for c in cases("glide") { check(json!(live::glide(rgb(&c["a"]), rgb(&c["b"]), num(&c["s"]))), &c["want"], 1e-9); }
}

#[test]
fn screen_colours() {
    for c in cases("pictures") {
        let before: Vec<i32> = c["before"].as_array().unwrap().iter().map(|h| h.as_i64().unwrap() as i32).collect();
        let (colors, hues) = picture::pick(&util::from_base64(c["p"].as_str().unwrap()), &before);
        check(json!({ "colors": colors, "hues": hues }), &c["want"], 1e-6);
    }
}

#[test]
fn settings() {
    for (n, c) in cases("patches").iter().enumerate() {
        let got = result(state::apply_patch(&c["before"], &c["patch"]));
        assert!(alike(&got, &c["want"], 0.0), "patch {n} {}\n got {got}\nwant {}", c["patch"], c["want"]);
    }
    for c in cases("scenes") { check(result(state::apply_scene(&c["state"], c["id"].as_str().unwrap())), &c["want"], 0.0); }
    check(state::built_in().into(), &CASES["builtIn"], 0.0);
    for c in cases("needs") {
        let n = state::live_needs(&c["state"], &["keyboard".into(), "mouse".into()]);
        check(json!({ "screen": n.screen, "audio": n.audio, "idle": n.idle, "keys": n.keys }), &c["want"], 0.0);
    }
    for c in cases("due") { check(state::due_now(&c["state"], c["time"].as_str().unwrap(), c["day"].as_i64().unwrap()).into(), &c["want"], 0.0); }
}

#[test]
fn what_devices_show() {
    let keyboard = devices::Keyboard::info();
    check(json!({ "columns": devices::key_columns(), "positions": keyboard.positions }), &CASES["keyboard"], 1e-12);
    for c in cases("frames") { check(json!(engine::frame(&c["state"], &keyboard, num(&c["t"]), &readings(&c["live"]), num(&c["dim"]))), &c["want"], 0.0); }
    for c in cases("hue") { check(hue::target(&c["state"], &c["light"], num(&c["x"]), num(&c["t"]), &readings(&c["live"]), num(&c["dim"])), &c["body"], 1e-9); }
    for c in CASES["mouse"]["percent"].as_array().unwrap() { assert_eq!(c[1], devices::percent_from(num(&c[0]))); }
    for c in CASES["mouse"]["ranges"].as_array().unwrap() {
        let (min, max, step) = devices::range_from(&bytes(&c[0])).unwrap();
        check(json!({ "min": min, "max": max, "step": step }), &c[1], 0.0);
    }
    assert!(devices::allowed_dpi(&json!(1225), (100, 25600, 50)).is_err() && devices::allowed_dpi(&json!(1250), (100, 25600, 50)) == Ok(1250));
    let p = &CASES["packets"];
    assert_eq!(bytes(&p["pad"]), devices::mat_packet(2, &[0, 0, 1, 0, 0, 1, 10, 20, 30]));
    assert_eq!(bytes(&p["ds"][0]), devices::pad_report(None));
    assert_eq!(bytes(&p["ds"][1]), devices::pad_report(Some([1, 2, 3])));
    assert_eq!(bytes(&p["omen"]), devices::logo_packet([9, 8, 7]));
    assert_eq!(bytes(&p["fan"]), fan::packet(4, 2));
}

#[test]
fn fan_answers_and_wishes() {
    for c in CASES["fan"]["answers"].as_array().unwrap() { check(result(fan::parse(&bytes(&c[0]))), &c[1], 0.0); }
    for c in CASES["fan"]["wishes"].as_array().unwrap() { check(result(fan::command(&c[0]).map(|(k, v, id, send)| json!([k, v, id, send]))), &c[1], 0.0); }
}

#[test]
fn fan_changes_are_sent_once_and_confirmed() {
    use std::sync::{Arc, Mutex};
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    let toggles = Arc::new(Mutex::new(0));
    let count = toggles.clone();
    util::spawn(move || {
        let (mut on, mut buf) = (0u8, [0u8; 64]);
        loop {
            let (_, from) = socket.recv_from(&mut buf).unwrap();
            if buf[6] == 3 { on = 1 - on; *util::lock(&count) += 1; }
            if buf[6] == 1 { socket.send_to(&[b"master".as_slice(), &[3, on, 4, 2, 5, 100, 6, 1, 9, 0]].concat(), from).unwrap(); }
        }
    });
    let f = fan::Fan::new("127.0.0.1", port);
    f.set(&json!({ "on": true })).unwrap();
    f.set(&json!({ "on": true })).unwrap();
    assert_eq!(*util::lock(&toggles), 1);
    assert_eq!(f.snapshot()["status"]["on"], true);
    assert!(f.set(&json!({ "speed": 3 })).is_err()); // this fan ignores it
}

#[test]
fn games_and_sound() {
    let g = &CASES["games"];
    let text = |v: &Value| v.as_str().unwrap().to_string();
    let steam: Vec<_> = g["steam"].as_array().unwrap().iter().map(|s| games::SteamGame { game: games::Game { key: text(&s["key"]), name: text(&s["name"]) }, folder: text(&s["folder"]) }).collect();
    for c in g["files"].as_array().unwrap() { check(json!(games::game_of(&text(&c[0]), &steam).map(|g| json!({ "key": g.key, "name": g.name }))), &c[1], 0.0); }
    for c in g["guesses"].as_array().unwrap() { assert_eq!(c[1], games::guess(&text(&c[0])), "{}", c[0]); }
    for c in CASES["sound"]["wishes"].as_array().unwrap() {
        let got = sound::check(&c[0], &CASES["sound"]["state"]).map(|w| match w {
            sound::Wish::Speaker(id) => format!("output\t{id}\n"),
            sound::Wish::Mute(p, m) => format!("mute\t{p}\t{}\n", m as u8),
            sound::Wish::Level(p, l) => format!("level\t{p}\t{l:.3}\n"),
        });
        check(result(got.map(Value::from)), &c[1], 0.0);
    }
}

#[test]
fn openrgb_messages() {
    for c in cases("openrgb") {
        let protocol = c["protocol"].as_u64().unwrap() as u32;
        let d = openrgb::parse(&bytes(&c["data"]), protocol).unwrap();
        check(json!({ "name": d.name, "places": d.places }), &json!({ "name": c["name"], "places": c["places"] }), 1e-12);
        let mode = openrgb::pick_mode(&d.modes);
        assert_eq!(json!(mode.map(|m| &m.name)), c["picked"]);
        if let Some(m) = mode {
            assert_eq!(openrgb::mode_data(m, &[[7.0, 8.0, 9.0]]), bytes(&c["mode"]));
            assert_eq!(openrgb::mode_data(m, &[]), bytes(&c["plain"]));
        }
        assert!(openrgb::parse(&bytes(&c["cut"]), protocol).is_err());
    }
    assert_eq!(openrgb::led_data(&[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]), bytes(&CASES["leds"]));
    assert_eq!(openrgb::packet(2, 1050, &[1, 2]), bytes(&CASES["packet"]));
}

/// A stand-in for OpenRGB: greets, lists one device, notes what it is sent, and can say that its list changed.
#[test]
fn openrgb_devices_join_and_get_their_lighting_back() {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};
    type Seen = Arc<Mutex<Vec<(u32, u32, Vec<u8>)>>>;
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let seen: Seen = Arc::default();
    let log = seen.clone();
    let socket: Arc<Mutex<Option<std::net::TcpStream>>> = Arc::default();
    let shared = socket.clone();
    let device = bytes(&cases("openrgb")[2]["data"]);
    util::spawn(move || {
        let (mut s, _) = server.accept().unwrap();
        *util::lock(&shared) = Some(s.try_clone().unwrap());
        loop {
            let mut head = [0u8; 16];
            if s.read_exact(&mut head).is_err() { return; }
            let word = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
            let mut data = vec![0u8; word(12) as usize];
            s.read_exact(&mut data).unwrap();
            let reply: Option<Vec<u8>> = match word(8) { 40 => Some(vec![5, 0, 0, 0]), 0 => Some(vec![1, 0, 0, 0]), 1 => Some(device.clone()), _ => None };
            if let Some(reply) = reply { s.write_all(&openrgb::packet(word(4), word(8), &reply)).unwrap(); } else { util::lock(&log).push((word(4), word(8), data)); }
        }
    });
    let engine = engine::Engine::new(&json!({ "effect": "static", "color": "#ff0000", "brightness": 100 }), Arc::default());
    let adding = engine.clone();
    let rgb = Arc::new(openrgb::OpenRgb::new(Box::new(move |i, d| adding.add(i, d)), Box::new(|_| {}), port));
    let running = rgb.clone();
    util::spawn(move || running.run());
    let wait = |what: &dyn Fn() -> bool| { for _ in 0..300 { if what() { return; } util::sleep(20); } panic!("waited too long"); };
    let sent = |id: u32| util::lock(&seen).iter().filter(|s| s.1 == id).count();
    wait(&|| sent(1050) > 0);
    assert_eq!(engine.ids(), ["rgb-k70-rgb-ser-1"]);
    assert_eq!(&util::lock(&seen).iter().find(|s| s.1 == 1050).unwrap().2[6..10], [255, 0, 0, 0]);
    let before = sent(1050);
    util::lock(&socket).as_mut().unwrap().write_all(&openrgb::packet(0, 100, &[])).unwrap();
    wait(&|| sent(1050) > before); // goes on after the list was read again
    assert_eq!(engine.ids().len(), 1);
    let modes = sent(1101);
    engine.stop();
    assert_eq!(sent(1101).max(modes + 1), modes + 1);
    wait(&|| sent(1101) == modes + 1); // the mode it had before
    rgb.stop();
}

#[test]
fn view_keeps_only_what_fits() {
    let good = json!({ "theme": "Frost", "menu": "top", "away": ["games"], "hidden": ["scenes"], "cards": { "own.left": ["volume", "fan"] }, "columns": { "lights": "one" } });
    assert_eq!(crate::server::view_of(&good), good);
    let bad = json!({ "theme": 5, "accent": "", "start": "x".repeat(65), "away": "games", "hidden": [1], "cards": { "own.left": "volume" }, "columns": { "lights": ["one"] }, "other": "x" });
    assert_eq!(crate::server::view_of(&bad), json!({}));
    assert_eq!(crate::server::view_of(&json!(null)), json!({}));
    // The window wears the colour the page has in each theme.
    let css = include_str!("../public/style.css");
    for name in ["Midnight", "Black", "Graphite", "Ocean", "Forest", "Plum", "Ember", "Frost", "Sand", "Synthwave", "Neon", "Aurora", "Sunset", "Galaxy", "Matrix", "Crimson", "Royal", "Arctic", "Coffee", "Sakura", "Mint", "Lavender"] {
        let start = css.find(&format!("[data-theme={name}] {{ --bg: #")).expect(name);
        let hex = css[start..].split('#').nth(1).unwrap().split(';').next().unwrap();
        let full: String = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.into() };
        let want = [0, 2, 4].map(|i| u8::from_str_radix(&full[i..i + 2], 16).unwrap());
        assert_eq!(crate::server::theme(&json!({ "theme": name })).0, want, "{name}");
    }
}
