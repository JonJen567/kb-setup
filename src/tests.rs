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
fn intensity_makes_an_effect_calmer_or_stronger() {
    let seen = color::Live { screen: Some(vec![[200.0, 100.0, 50.0]; 12]), movie: Some(vec![[40.0, 60.0, 120.0]; 12]), level: 0.0 };
    let at = |effect: &str, intensity: Value, level: f64| {
        let look = color::look(&Value::Null, &json!({ "color": "#ffffff", "effect": effect, "intensity": intensity, "palette": ["#ffffff", "#ffffff"] }));
        color::color_at(&look, 0.4, 0.0, &color::Live { level, ..seen.clone() })
    };
    for effect in ["music", "screen", "movie"] { assert_eq!(at(effect, Value::Null, 0.5), at(effect, json!(50), 0.5)); }
    assert_eq!(at("screen", json!(50), 0.0), [200.0, 100.0, 50.0]);
    let (calm, strong) = (at("movie", json!(1), 0.0), at("movie", json!(100), 0.0));
    let span = |c: color::Rgb| c.iter().cloned().fold(0.0, f64::max) - c.iter().cloned().fold(255.0, f64::min);
    assert!(span(calm) < 40.0 && span(strong) > 120.0 && calm[2] > calm[0] && strong[2] > strong[0], "{calm:?} {strong:?}");
    assert!(at("screen", json!(100), 0.0).iter().all(|c| (0.0..=255.0).contains(c)));
    // Music: nearly still at 1, dark between the beats at 100.
    assert!(at("music", json!(1), 0.0)[0] > 170.0 && at("music", json!(100), 0.0)[0] == 0.0 && at("music", json!(1), 1.0)[0] == 255.0);

    let state = state::defaults();
    let set = |v: Value| state::apply_patch(&state, &json!({ "intensity": v }));
    assert_eq!(set(json!(80)).unwrap()["intensity"], 80);
    assert!(set(json!(0)).is_err() && set(json!(101)).is_err());
    // Scenes saved before there was an intensity still work, and leave it alone.
    let old = json!({ "id": "a", "name": "Old", "look": { "color": "#112233", "brightness": 50, "effect": "movie", "speed": 40, "palette": ["#112233", "#445566"] }, "devices": {}, "hue": {} });
    let mut new = old.clone();
    (new["id"], new["look"]["intensity"]) = (json!("b"), json!(20));
    let saved = state::apply_patch(&set(json!(80)).unwrap(), &json!({ "scenes": [old, new] })).unwrap();
    assert_eq!(state::apply_scene(&saved, "a").unwrap()["intensity"], 80);
    assert_eq!(state::apply_scene(&saved, "b").unwrap()["intensity"], 20);
}

/// Writes answers for the page's own copy of the maths to be compared with.
#[test]
#[ignore]
fn intensity_answers() {
    let columns: Vec<color::Rgb> = (0..12).map(|i| [(i * 23 % 256) as f64, (i * 71 % 256) as f64, (i * 151 % 256) as f64]).collect();
    for effect in ["music", "screen"] { for intensity in [1, 20, 50, 77, 100] { for x in [0.0, 0.13, 0.5, 0.91] {
        let look = json!({ "color": "#ff8040", "effect": effect, "speed": 40, "intensity": intensity, "palette": ["#ff5a1f", "#2d6bff"] });
        let live = color::Live { screen: Some(columns.clone()), movie: None, level: 0.37 };
        println!("CASE {}", json!({ "look": look, "x": x, "want": color::color_at(&color::look(&Value::Null, &look), x, 3.3, &live) }));
    } } }
}

#[test]
fn places_on_the_map() {
    for c in cases("map") {
        let positions: Vec<f64> = c["positions"].as_array().unwrap().iter().map(num).collect();
        let spots = color::spots(&positions, num(&c["depth"]), &c["place"]);
        check(json!(spots.iter().map(|s| json!([s.own, s.x, s.y])).collect::<Vec<_>>()), &c["spots"], 1e-9);
        let (flow, look) = (c["flow"].as_str().unwrap(), color::look(&Value::Null, &c["look"]));
        check(json!(spots.iter().map(|s| color::along(flow, s)).collect::<Vec<_>>()), &c["along"], 1e-9);
        check(json!(spots.iter().map(|s| color::color_on_map(&look, s, flow, num(&c["t"]), &readings(&c["live"]))).collect::<Vec<_>>()), &c["colors"], 1.0);
    }
    let state = state::defaults();
    let put = |state: &Value, place: Value| state::apply_patch(state, &json!({ "places": { "hue/a": place } }));
    let moved = put(&state, json!({ "x": 0.2, "y": 1, "turn": 90, "other": 1 })).unwrap();
    assert_eq!(moved["places"], json!({ "hue/a": { "x": 0.2, "y": 1, "turn": 90 } }));
    assert_eq!(put(&moved, Value::Null).unwrap()["places"], json!({}));
    for wrong in [json!({ "x": 2, "y": 0 }), json!({ "x": 0.5 }), json!({ "x": 0, "y": 0, "turn": 400 }), json!(3)] { assert!(put(&state, wrong).is_err()); }
    assert!(state::apply_patch(&state, &json!({ "places": { "keyboard": { "x": 0, "y": 0 } } })).is_err());
    assert!(state::apply_patch(&state, &json!({ "places": [] })).is_err() && state::apply_patch(&state, &json!({ "flow": "round" })).is_err());
    let kept = state::apply_patch(&json!({ "scene": "ocean", "devices": {}, "hue": {} }), &json!({ "flow": "out", "places": {} })).unwrap();
    assert_eq!((&kept["scene"], &kept["flow"]), (&json!("ocean"), &json!("out")));
    // A lamp that was moved to the far right shows what is there.
    let lamp = json!({ "id": "a", "color": true, "dimmable": true });
    let mut room = json!({ "power": true, "effect": "wave", "brightness": 100, "speed": 40, "color": "#ffffff", "palette": [], "hue": {} });
    let there = hue::target(&room, &lamp, 1.0, 5.0, &readings(&json!({ "level": 0 })), 1.0);
    room["places"] = json!({ "hue/a": { "x": 1, "y": 0.5 } });
    assert_eq!(hue::target(&room, &lamp, 0.1, 5.0, &readings(&json!({ "level": 0 })), 1.0), there);
}

#[test]
fn it_fits_anyones_desk() {
    let wish = json!({ "tower": false, "pc": "laptop", "keys": "small", "pad": "xbox", "gear": "white", "desk": "oak", "wall": "pink", "headset": "yes", "other": true });
    assert_eq!(crate::server::picture_of(&wish), json!({ "tower": false, "pc": "laptop", "keys": "small", "pad": "xbox", "gear": "white", "desk": "oak" }));
    for music in ["Spotify", "AppleMusic", "TIDAL", "Amazon Music", "chrome", "vlc"] { assert!(games::is_music(music), "{music}"); }
    for other in ["Discord", "ms-teams", "game", "explorer", ""] { assert!(!games::is_music(other), "{other}"); }
    for (game, kind) in [("Marvel Rivals", "multiplayer"), ("Tom Clancy's Rainbow Six Siege", "multiplayer"), ("The Witcher 3", "story"), ("Cyberpunk 2077", "story")] { assert_eq!(games::guess(game), kind, "{game}"); }
}

#[test]
fn a_light_can_show_itself() {
    let engine = engine::Engine::new(&json!({}), Default::default());
    engine.blink("devices/keyboard");
    let now = util::now();
    assert_eq!(engine.blinking("devices/mouse", now), None);
    assert_eq!([0, 800, 1500, 2300, 3000].map(|later| engine.blinking("devices/keyboard", now + later)), [Some(true), Some(false), Some(true), Some(false), None]);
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

/// A controller as OpenRGB describes it, in protocol 3, with a mode named Direct and one the device has of its own.
fn controller(kind: u32, name: &str, zones: &[(&str, u32)], flags: u32) -> Vec<u8> {
    let word = |v: u32| v.to_le_bytes().to_vec();
    let short = |v: usize| (v as u16).to_le_bytes().to_vec();
    let words = |s: &str| [short(s.len() + 1), s.as_bytes().to_vec(), vec![0]].concat();
    let mut d = [word(kind), words(name), words("Maker"), words(""), words("1"), words("S1"), words("HID: x"), short(2), word(1)].concat();
    for (mode, flags, color) in [("Direct", flags, 1), ("Rainbow", 0, 0)] { d.extend([words(mode), word(0), word(flags), vec![0; 36], word(color), short(0)].concat()); }
    d.extend(short(zones.len()));
    for (zone, count) in zones { d.extend([words(zone), word(1), word(0), word(60), word(*count), short(0)].concat()); }
    let leds: u32 = zones.iter().map(|z| z.1).sum();
    d.extend(short(leds as usize));
    for _ in 0..leds { d.extend([words("LED"), word(0)].concat()); }
    d.extend([short(leds as usize), vec![0; 4 * leds as usize]].concat());
    [word(d.len() as u32 + 4), d].concat()
}

#[test]
fn fans_and_strips_become_lights_of_their_own() {
    let split = |kind, zones: &[(&str, u32)], flags| {
        let d = openrgb::parse(&controller(kind, "Hub", zones, flags), 3).unwrap();
        let mode = openrgb::pick_mode(&d.modes).unwrap();
        openrgb::pieces(&d, mode).into_iter().map(|p| format!("{} {:?} {:?}", p.name, p.zone, p.leds)).collect::<Vec<_>>()
    };
    assert_eq!(split(3, &[("Fan 1", 2), ("Fan 2", 3)], 32), ["Fan 1 \u{b7} Hub Some(0) [0, 1]", "Fan 2 \u{b7} Hub Some(1) [2, 3, 4]"]);
    // Nothing connected to the first header, and two single lights that belong to the board itself.
    assert_eq!(split(0, &[("Header", 0), ("Logo", 1), ("Header", 2), ("Back", 1), ("", 2)], 32),
        ["Header \u{b7} Hub Some(2) [1, 2]", "Part 5 \u{b7} Hub Some(4) [4, 5]", "Hub None [0, 3]"]);
    assert_eq!(split(4, &[("Channel", 2), ("Channel", 2)], 32), ["Channel \u{b7} Hub Some(0) [0, 1]", "Channel 2 \u{b7} Hub Some(1) [2, 3]"]);
    assert_eq!(split(3, &[("Fan 1", 2), ("", 0)], 32), ["Hub None [0, 1]"]); // only one
    assert_eq!(split(5, &[("Keys", 2), ("Edge", 2)], 32), ["Hub None [0, 1, 2, 3]"]); // a keyboard is one thing
    assert_eq!(split(3, &[("Fan 1", 2), ("Fan 2", 2)], 32 | 1 << 9), ["Hub None [0, 1, 2, 3]"]); // saved in the device each time

    // What the whole had goes to its parts, once.
    let state = json!({ "devices": { "rgb-hub": { "color": "#112233" } }, "places": { "devices/rgb-hub": { "x": 0.2, "y": 0.3 } }, "groups": [{ "lights": ["devices/rgb-hub"] }, { "lights": ["hue/1"] }], "scenes": [{ "devices": { "rgb-hub": { "on": false } } }, { "devices": {} }] });
    let next = state::inherit(&state, "rgb-hub", "rgb-hub-z0");
    assert_eq!(next["devices"]["rgb-hub-z0"], state["devices"]["rgb-hub"]);
    assert_eq!(next["places"]["devices/rgb-hub-z0"], state["places"]["devices/rgb-hub"]);
    assert_eq!(next["groups"], json!([{ "lights": ["devices/rgb-hub", "devices/rgb-hub-z0"] }, { "lights": ["hue/1"] }]));
    assert_eq!(next["scenes"], json!([{ "devices": { "rgb-hub": { "on": false }, "rgb-hub-z0": { "on": false } } }, { "devices": {} }]));
    let mut later = next.clone();
    later["groups"][0]["lights"] = json!(["devices/rgb-hub"]);
    assert_eq!(state::inherit(&later, "rgb-hub", "rgb-hub-z0"), later);
    let plain = state::inherit(&state::defaults(), "rgb-hub", "rgb-hub-z0");
    assert_eq!((&plain["devices"], &plain["places"]), (&json!({ "rgb-hub-z0": {} }), &json!({})));
}

/// The whole way: two fans with a colour each travel in one message, are put together and taken apart, and get their own lighting back.
#[test]
fn fans_on_one_controller_show_their_own_colours() {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<(u32, Vec<u8>)>>> = Arc::default();
    let log = seen.clone();
    let device = controller(3, "Hub", &[("Fan 1", 2), ("Fan 2", 2)], 32);
    util::spawn(move || {
        let (mut s, _) = server.accept().unwrap();
        loop {
            let mut head = [0u8; 16];
            if s.read_exact(&mut head).is_err() { return; }
            let word = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
            let mut data = vec![0u8; word(12) as usize];
            s.read_exact(&mut data).unwrap();
            let reply: Option<Vec<u8>> = match word(8) { 40 => Some(vec![3, 0, 0, 0]), 0 => Some(vec![1, 0, 0, 0]), 1 => Some(device.clone()), _ => None };
            if let Some(reply) = reply { s.write_all(&openrgb::packet(word(4), word(8), &reply)).unwrap(); } else { util::lock(&log).push((word(8), data)); }
        }
    });
    let engine = engine::Engine::new(&json!({ "effect": "static", "color": "#ff0000", "brightness": 100, "devices": { "rgb-hub-s1-z1": { "color": "#0000ff", "effect": "static" } } }), Arc::default());
    let (adding, dropping) = (engine.clone(), engine.clone());
    let rgb = Arc::new(openrgb::OpenRgb::new(Box::new(move |i, d| adding.add(i, d)), Box::new(move |id| dropping.remove(id)), port));
    rgb.remember(&json!({ "names": { "rgb-hub-s1-z1": "Back fan" } }));
    let running = rgb.clone();
    util::spawn(move || running.run());
    let wait = |why: &str, what: &dyn Fn() -> bool| { for _ in 0..500 { if what() { return; } util::sleep(20); } panic!("waited too long: {why}"); };
    let last = || util::lock(&seen).iter().rev().find(|s| s.0 == 1050).map(|s| s.1[6..].to_vec());
    let (red, blue) = ([255u8, 0, 0, 0], [0u8, 0, 255, 0]);
    let apart = [red, red, blue, blue].concat();
    wait("both fans", &|| last().as_ref() == Some(&apart));
    assert_eq!(engine.ids(), ["rgb-hub-s1-z0", "rgb-hub-s1-z1"]);
    let names = || engine.entries().iter().map(|e| util::lock(&e.info).name.clone()).collect::<Vec<_>>();
    assert_eq!(names(), ["Fan 1 \u{b7} Hub", "Back fan"]);
    assert_eq!((rgb.snapshot()["several"].clone(), rgb.count()), (json!(true), 2));
    rgb.keep_together(true);
    wait("together", &|| engine.ids() == ["rgb-hub-s1"] && last() == Some(red.repeat(4)));
    rgb.keep_together(false);
    wait("apart again", &|| engine.ids().len() == 2 && last().as_ref() == Some(&apart));
    util::sleep(700);
    assert_eq!(last(), Some(apart), "and it stays so");
    let rainbow = || util::lock(&seen).iter().filter(|s| s.0 == 1101 && s.1.windows(7).any(|w| w == b"Rainbow")).count();
    assert_eq!(rainbow(), 0, "its own lighting does not come back in between");
    engine.stop();
    wait("its own lighting", &|| rainbow() == 1);
    util::sleep(200);
    assert_eq!((rainbow(), util::lock(&seen).last().unwrap().0), (1, 1101), "once, and last");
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
    for name in ["Midnight", "Black", "Graphite", "Ocean", "Forest", "Plum", "Ember", "Frost", "Sand", "Synthwave", "Neon", "Aurora", "Sunset", "Galaxy", "Matrix", "Crimson", "Royal", "Arctic", "Coffee", "Onyx", "Pearl", "Sakura", "Mint", "Lavender"] {
        let start = css.find(&format!("[data-theme={name}] {{ --bg: #")).expect(name);
        let hex = css[start..].split('#').nth(1).unwrap().split(';').next().unwrap();
        let full: String = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.into() };
        let want = [0, 2, 4].map(|i| u8::from_str_radix(&full[i..i + 2], 16).unwrap());
        assert_eq!(crate::server::theme(&json!({ "theme": name })).0, want, "{name}");
    }
}
