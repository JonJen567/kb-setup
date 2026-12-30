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
fn a_time_that_was_slept_through() {
    let at = |time: &str, days: Value| json!({ "enabled": true, "time": time, "days": days, "action": "off", "fade": 20 });
    let state = json!({ "schedule": [at("22:40", json!([1])), at("23:50", json!([1])), at("00:10", json!([1]))] });
    let found = |time: &str, day: i64, minutes: i64| state::missed(&state, time, day, minutes).first().map(|e| (e["time"].as_str().unwrap().to_string(), e["fade"].clone()));
    assert_eq!(found("00:05", 2, 240), Some(("23:50".into(), json!(0))), "the newest, from the evening before, at once");
    assert_eq!(found("23:00", 1, 240), Some(("22:40".into(), json!(0))));
    assert_eq!(found("23:00", 1, 10), None, "that was before it slept");
    assert_eq!(found("00:30", 2, 30), None, "00:10 is for Mondays");
    assert_eq!(found("00:05", 0, 240), None);
}

#[test]
fn the_schedule_follows_the_sun() {
    let at = |id: &str, sun: &str, shift: i64| json!({ "id": id, "enabled": true, "time": "07:00", "days": [1], "action": "on", "fade": 0, "sun": sun, "shift": shift });
    let mut list = vec![at("a", "up", 0), at("b", "down", -30), at("c", "down", 60), json!({ "id": "d", "enabled": true, "time": "15:11", "days": [1], "action": "off", "fade": 0 })];
    let state = state::apply_patch(&state::defaults(), &json!({ "schedule": list })).unwrap();
    let times = |sun| state::with_sun(&state, sun)["schedule"].as_array().unwrap().iter().map(|s| format!("{} {}", s["id"].as_str().unwrap(), s["time"].as_str().unwrap())).collect::<Vec<_>>();
    assert_eq!(times(Some((554, 1400))), ["a 09:14", "b 22:50", "c 00:20", "d 15:11"]);
    assert_eq!(times(None), ["d 15:11"], "no town yet");
    assert_eq!(state::due_now(&state::with_sun(&state, Some((554, 912))), "09:14", 1).len(), 1);
    assert_eq!(state["schedule"][0]["time"], "07:00", "what is saved stays as it was");
    let late = state::with_sun(&state, Some((190, 1410)));
    assert!(state::due_now(&late, "00:30", 1).is_empty(), "an hour after a late sunset on Monday is not early on Monday");
    assert_eq!(state::due_now(&late, "00:30", 2)[0]["id"], "c", "but the night after it");
    assert_eq!(times(Some((-10, 1450)))[..2], ["a 23:50", "b 23:40"], "a sun that rises before midnight, or sets after it");
    assert_eq!(times(Some((720, 720))), ["b 11:30", "c 13:00", "d 15:11"], "where the sun stays down nothing happens at sunrise");
    for (key, wrong) in [("sun", json!("noon")), ("shift", json!(121)), ("shift", json!(1.5))] { list[0] = at("a", "up", 0); list[0][key] = wrong; assert!(state::apply_patch(&state::defaults(), &json!({ "schedule": list })).is_err()); }
}

#[test]
fn when_a_device_that_stores_its_colours_is_written_to() {
    let still = |state: Value| engine::Engine::new(&state, Default::default());
    assert!(still(json!({ "power": true, "effect": "static" })).still("keyboard"));
    assert!(!still(json!({ "power": true, "effect": "blend" })).still("keyboard"), "it would never stop writing");
    assert!(still(json!({ "power": false, "effect": "blend" })).still("keyboard"), "dark is held too");
    assert!(still(json!({ "power": true, "effect": "blend", "devices": { "keyboard": { "on": false } } })).still("keyboard"));
    assert!(still(json!({ "power": true, "effect": "blend", "devices": { "keyboard": { "color": "#ff0000" } } })).still("keyboard"));
    let engine = still(json!({ "power": true, "effect": "static" }));
    engine.dim_out(10);
    assert_eq!(engine.fading(), "down");
    engine.stop_dimming();
    assert_eq!(engine.fading(), Value::Null, "taken back");
    engine.start_ramp(true, 30);
    engine.stop_dimming();
    assert_eq!(engine.fading(), "up", "a sunrise is not a dimming");
    assert!(!engine.still("keyboard"), "a sunrise is written once, at its end");
    engine.set_away(true);
    assert!(engine.still("keyboard"));
}

#[test]
fn the_lights_show_a_timer() {
    let engine = engine::Engine::new(&json!({ "power": true, "effect": "static" }), Default::default());
    let near = |after: i64, want: f64| { let dim = engine.dim((crate::util::ticks() as i64 + after * 1000) as u64); assert!((dim - want).abs() < 0.02, "{dim} and not {want}"); };
    engine.count(0, 60);
    assert!(!engine.counting(), "nothing to take back");
    engine.count(600, 600);
    assert!(engine.counting() && !engine.still("keyboard"));
    near(0, 1.0); near(300, 0.675); near(599, 0.35); near(601, 0.02); near(602, 1.0);
    engine.set(true, |s| Ok(s.clone())).unwrap();
    assert!(engine.counting(), "another colour does not stop it");
    engine.count(150, 600); // paused, and started again
    near(0, 0.5125);
    engine.count(1200, 600); // more time
    near(0, 1.0);
    engine.start_ramp(true, 10);
    near(60, 0.1 * 0.9675);
    engine.set_away(true);
    near(0, 0.0);
    engine.set_away(false);
    engine.settle(crate::util::ticks() + 1_200_500);
    assert!(engine.counting(), "not before it has blinked");
    engine.settle(crate::util::ticks() + 1_202_000);
    assert!(!engine.counting() && engine.state()["power"] == true, "done, and the lights are on");
    engine.count(60, 60);
    engine.count(0, 60);
    assert!(!engine.counting(), "taken back");
}

#[test]
fn a_dimming_starts_where_the_light_is() {
    let engine = engine::Engine::new(&json!({ "power": true, "effect": "static" }), Default::default());
    let minute = 60_000;
    let near = |at: u64, want: f64| { let dim = engine.dim(crate::util::ticks() + at); assert!((dim - want).abs() < 0.02, "{dim} and not {want}"); };
    engine.start_ramp(true, 10);
    near(minute, 0.1);
    engine.dim_out(10); // the sunrise has only just begun
    near(0, 0.0);
    near(5 * minute, 0.0);
    engine.stop_dimming();
    near(0, 1.0);
    engine.dim_out(10);
    near(0, 1.0);
    near(5 * minute, 0.5);
    engine.dim_out(20);
    near(0, 1.0);
    near(10 * minute, 0.5);
}

#[test]
fn adding_something_never_waits_for_itself() {
    let list = std::sync::Arc::new(std::sync::Mutex::new(vec![json!({ "id": "plug-1", "brand": "plug", "name": "Old" })]));
    let (tell, told) = std::sync::mpsc::channel();
    let other = list.clone();
    std::thread::spawn(move || {
        let spec = crate::app::known(&other, json!({ "id": "plug-1", "brand": "plug", "name": "New" }));
        crate::app::keep(&other, spec);
        let _ = tell.send(());
    });
    assert!(told.recv_timeout(std::time::Duration::from_secs(5)).is_ok(), "the list is locked for good");
    assert_eq!(*list.lock().unwrap(), [json!({ "id": "plug-1", "brand": "plug", "name": "New" })]);
}

#[test]
fn a_plugged_in_device_keeps_the_name_it_was_given() {
    struct Still;
    impl engine::Device for Still {
        fn connect(&mut self) -> crate::util::Res<()> { Err("not here".into()) }
        fn send(&mut self, _: &[color::Rgb]) -> crate::util::Res<()> { Ok(()) }
    }
    let engine = engine::Engine::new(&state::defaults(), Default::default());
    let info = || std::sync::Arc::new(std::sync::Mutex::new(engine::Info::new("keyboard", "G815", vec![0.0, 1.0], 50, 0)));
    engine.add(info(), Box::new(Still));
    let shown = || engine.snapshot(&["keyboard".into()])[0]["name"].clone();
    assert_eq!(shown(), "G815");
    engine.call("keyboard", "Big keyboard");
    engine.call("nobody", "X");
    assert_eq!(shown(), "Big keyboard");
    assert_eq!(engine.names(), json!({ "keyboard": "Big keyboard" }), "only what is there gets a name");
    engine.remember_names(&json!({ "keyboard": "Desk", "a": "", "b": 5, "c": "x".repeat(41) }));
    assert_eq!((shown(), engine.names().as_object().unwrap().len()), (json!("Desk"), 1));
    engine.forget_name("keyboard");
    assert_eq!(shown(), "G815");
    engine.call("keyboard", "Desk");
    engine.call("keyboard", "G815");
    assert_eq!((shown(), engine.names()), (json!("G815"), json!({})), "its own name is not kept as one that was chosen");
    engine.stop();
}

/// config.json can be changed by hand, or come from another version. Nothing in it may stop the lights or the timers.
#[test]
fn settings_of_the_wrong_kind_stop_nothing() {
    fn roll(dice: &mut u64) -> u64 { *dice = dice.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); *dice >> 33 }
    fn odd(dice: &mut u64, deep: u32) -> Value {
        match roll(dice) % if deep > 2 { 9 } else { 12 } {
            0 => Value::Null, 1 => true.into(), 2 => (-1).into(), 3 => i64::MAX.into(), 4 => 0.5.into(), 5 => "".into(), 6 => "Nonsense".into(), 7 => "#12".into(), 8 => "\u{e6}".repeat(300).into(),
            9 => (0..4).map(|_| odd(dice, deep + 1)).collect(),
            10 => json!({ "id": odd(dice, deep + 1), "look": odd(dice, deep + 1), "x": odd(dice, deep + 1) }),
            _ => json!({ "keyboard": odd(dice, deep + 1), "devices/keyboard": odd(dice, deep + 1) }),
        }
    }
    fn spoil(v: &Value, dice: &mut u64) -> Value {
        if roll(dice) % 5 == 0 { return odd(dice, 0); }
        match v {
            Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), spoil(x, dice))).collect()),
            Value::Array(a) => a.iter().map(|x| spoil(x, dice)).collect(),
            other => other.clone(),
        }
    }
    let look = json!({ "color": "#ff7a2f", "brightness": 50, "effect": "movie", "speed": 40, "palette": ["#ff5a1f", "#ff2d6b"] });
    let mut good = state::defaults();
    good["groups"] = json!([{ "id": "g1", "name": "Desk", "lights": ["devices/keyboard"], "look": look }]);
    good["places"] = json!({ "devices/keyboard": { "x": 0.5, "y": 0.7, "w": 0.2, "turn": 90 } });
    good["devices"] = json!({ "keyboard": { "on": true, "color": "#ff0000", "effect": "wave" } });
    good["scenes"] = json!([{ "id": "own-1", "name": "E", "look": look, "devices": { "keyboard": look }, "hue": {} }]);
    good["schedule"] = json!([{ "id": "t1", "enabled": true, "time": "07:00", "days": [1, 2], "action": "on", "fade": 10, "sun": "up", "shift": 30 }]);
    assert_eq!(state::from_saved(&good), good, "nothing that is right is changed");
    assert_eq!(state::from_saved(&json!({ "brightness": "much", "devices": { "a": 5 }, "groups": [null], "scenes": {}, "scene": "ocean" }))["scene"], "ocean");
    let (mut dice, live) = (7, color::Live::default());
    for _ in 0..1500 {
        let state = state::from_saved(&spoil(&good, &mut dice));
        for effect in color::EFFECTS {
            let mut state = state.clone();
            if roll(&mut dice) % 2 == 0 { state["effect"] = effect.into(); }
            assert_eq!(engine::frame(&state, &engine::Info::new("keyboard", "K", vec![0.0, 0.5, 1.0], 50, 0), 12.3, &live, 1.0).len(), 3);
        }
        state::live_needs(&state, &["keyboard".into()]);
        state::inherit(&state, "keyboard", "keyboard-1");
        let _ = (state::apply_scene(&state, "own-1"), state::apply_scene(&state, "ocean"), state::apply_patch(&state, &json!({ "brightness": 40, "devices": { "keyboard": { "on": true }, "mouse": { "on": true } }, "places": { "devices/mouse": { "x": 0.1, "y": 0.2 } } })));
        for timers in [state::with_sun(&state, Some((400, 1200))), state::with_sun(&state, None)] { state::due_now(&timers, "07:00", 1); state::missed(&timers, "07:05", 1, 10); }
    }
}

#[test]
fn there_is_an_end_to_how_many_lights_are_remembered() {
    let many = |n: usize| json!({ "devices": (0..n).map(|i| (format!("wled-{i}"), json!({ "on": false }))).collect::<serde_json::Map<_, _>>() });
    let full = state::apply_patch(&state::defaults(), &many(300)).unwrap();
    assert!(state::apply_patch(&full, &many(300)).is_ok(), "the ones there are can be changed");
    assert!(state::apply_patch(&full, &many(301)).is_err());
    // Nor does a scene from somebody else bring more, by itself or together with the lights there are.
    let scene = |n: usize| json!({ "scenes": [{ "id": "own-1", "name": "A", "look": { "color": "#112233", "brightness": 50, "effect": "movie", "speed": 40, "palette": ["#112233", "#445566"] }, "devices": (0..n).map(|i| (format!("else-{i}"), json!({ "on": false }))).collect::<serde_json::Map<_, _>>(), "hue": {} }] });
    assert!(state::apply_patch(&state::defaults(), &scene(301)).is_err());
    let with = state::apply_patch(&full, &scene(300)).unwrap();
    let shown = state::apply_scene(&with, "own-1").unwrap();
    assert_eq!(shown["devices"].as_object().unwrap().len(), full["devices"].as_object().unwrap().len().max(300));
    assert!(full["devices"].as_object().unwrap().keys().all(|id| shown["devices"][id].is_object()), "the ones here stay");
}

#[test]
fn lists_have_room_for_fifty() {
    let groups = |n: usize| json!({ "groups": (0..n).map(|i| json!({ "id": format!("g{i}"), "name": "A", "lights": [] })).collect::<Vec<_>>() });
    assert!(state::apply_patch(&state::defaults(), &groups(50)).is_ok());
    assert_eq!(state::apply_patch(&state::defaults(), &groups(51)).unwrap_err(), "There is room for 50 groups");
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
    assert!(put(&state, json!({ "x": -0.6, "y": 2.2, "width": 2 })).is_ok(), "behind the one who sits there");
    for wrong in [json!({ "x": 2.5, "y": 0 }), json!({ "x": 0, "y": -2 }), json!({ "x": 0.5 }), json!({ "x": 0, "y": 0, "turn": 400 }), json!(3)] { assert!(put(&state, wrong).is_err()); }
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
    let now = util::ticks();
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

/// What a keyboard answers about the keys it has: three parts, with the bits from the third byte on.
fn told(keys: &[u8]) -> Vec<Vec<u8>> {
    (0..3).map(|part| {
        let mut answer = vec![0u8; 16];
        for id in keys { let (byte, bit) = (*id as usize / 8, id % 8); if byte / 14 == part { answer[2 + byte % 14] |= 1 << bit; } }
        answer
    }).collect()
}

#[test]
fn other_logitech_keyboards() {
    let full = devices::key_columns();
    let every: Vec<u8> = full.concat();
    let (columns, places) = devices::columns_of(&told(&every)).unwrap();
    assert_eq!((&columns, &places), (&full, &devices::Keyboard::info().positions), "one with every key is as before");
    let pad = [80, 81, 82, 83, 92, 93, 94, 84, 89, 90, 91, 86, 87, 88, 85, 95, 96, 158, 155, 157, 156];
    let g = [180, 181, 182, 183, 184, 210];
    let small: Vec<u8> = every.iter().copied().filter(|id| !pad.contains(id) && !g.contains(id)).collect();
    let (columns, places) = devices::columns_of(&told(&[&small[..], &[200]].concat())).unwrap();
    assert_eq!(columns.len(), places.len());
    assert!(places[0] > 0.1 && *places.last().unwrap() < 0.52, "without G keys and a number pad: {places:?}");
    assert!(places.windows(2).all(|w| w[0] < w[1]));
    let mut all = columns.concat();
    all.sort();
    let mut want = [&small[..], &[200]].concat();
    want.sort();
    assert_eq!(all, want, "each key once, also one that nobody knows, and none that it lacks");
    assert!(devices::columns_of(&told(&[1, 2, 3])).is_none() && devices::columns_of(&[]).is_none() && devices::columns_of(&[vec![], vec![1]]).is_none(), "no sense in it");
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

/// The settings page of the maker's guide, with its own example, and a change to it that a made-up fan keeps.
#[test]
fn fan_settings_are_read_and_changed() {
    let page = |from: u8, damp: u8, night: &[u8]| [b"master".as_slice(), &[11, from, 21, damp, 22, 1, 23, 1, 15], night, &[16, 0, 0x38, 0x40, 17, 0, 7, 8, 25, 50]].concat();
    assert_eq!(fan::parse_settings(&page(70, 1, &[0, 0x70, 0x80])).unwrap(), json!({ "damp": true, "dampFrom": 70, "night": 8 * 3600, "party": 4 * 3600, "after": 1800 }));
    assert!(fan::parse_settings(b"master\x03\x01").is_err());
    assert_eq!(fan::packet(15, 28800), b"mobile\x0f\x00\x70\x80\r\n");

    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    util::spawn(move || {
        let (mut from, mut damp, mut night, mut buf) = (70, 1, [0, 0x70, 0x80], [0u8; 64]);
        loop {
            let (_, who) = socket.recv_from(&mut buf).unwrap();
            match buf[6] {
                1 => { socket.send_to(b"master\x03\x01\x09\x01\x0e\x00\x0e\x10\x14\x01", who).unwrap(); }
                2 => { socket.send_to(&page(from, damp, &night), who).unwrap(); }
                11 => from = buf[7],
                15 => night.copy_from_slice(&buf[7..10]),
                21 => damp = 1 - damp,
                _ => {}
            }
        }
    });
    let f = fan::Fan::new("", port);
    f.connect("127.0.0.1").unwrap();
    assert_eq!((&f.snapshot()["settings"]["dampFrom"], &f.snapshot()["status"]["left"], &f.snapshot()["status"]["boost"]), (&json!(70), &json!(3600), &json!(true)));
    for wish in [json!({ "dampFrom": 55 }), json!({ "damp": false }), json!({ "damp": false }), json!({ "night": 6 * 3600 })] { f.set(&wish).unwrap(); }
    let s = &f.snapshot()["settings"];
    assert_eq!((&s["dampFrom"], &s["damp"], &s["night"]), (&json!(55), &json!(false), &json!(21600)));
    assert!(f.set(&json!({ "party": 3600 })).is_err()); // this fan ignores it
    f.forget();
    assert!(f.snapshot()["settings"].is_null());
}

#[test]
fn the_schedule_can_ask_the_fan() {
    assert_eq!(fan::scheduled("fan-night").unwrap(), [json!({ "on": true }), json!({ "timer": 1 })]);
    assert!(["on", "off", "s1"].iter().all(|a| fan::scheduled(a).is_none()));
    // What the page can choose is what the fan understands, and what the settings on disk may hold.
    for action in ["fan-on", "fan-off", "fan-night", "fan-party"] {
        assert!(fan::scheduled(action).unwrap().iter().all(|w| fan::command(w).is_ok()) && state::is_id_text(action));
    }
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
fn openrgb_says_which_key_a_light_is_under() {
    for (light, key) in [("Key: W", "KeyW"), ("Key: 1", "Digit1"), ("Key: F12", "F12"), ("Key: Left Shift", "ShiftLeft"), ("Key: Enter (ISO)", "Enter"), ("Key: Up Arrow", "ArrowUp"), ("Key: Space", "Space")] {
        assert_eq!(openrgb::key_called(light).as_deref(), Some(key));
        assert!(crate::devices::key_usage(key).is_some());
    }
    for light in ["Key: F13", "Key: F0", "Key: Number Pad 8", "Key: \u{c6}", "Logo", "W", "Key: "] { assert_eq!(openrgb::key_called(light), None, "{light}"); }
    let mut d = openrgb::parse(&controller(5, "Board", &[("Keyboard", 3)], 32), 3).unwrap();
    assert_eq!(d.keys, [None, None, None]);
    let white = [[250.0; 3]];
    assert_eq!(openrgb::painted(&d, &white, None), (false, vec![[250.0; 3]; 3]));
    d.keys = vec![Some("KeyW".into()), Some("KeyG".into()), None];
    assert_eq!(openrgb::painted(&d, &white, Some(vec!["KeyW".into()])), (true, vec![[250.0; 3], [15.0; 3], [15.0; 3]]));
}

#[test]
fn a_muted_microphone_is_shown() {
    let state = json!({ "power": true, "effect": "static", "color": "#0000ff", "brightness": 100, "micLight": "all" });
    let engine = engine::Engine::new(&state, Default::default());
    let seen = Notes::default();
    let (info, device) = stands(0, &seen, 0, 0);
    engine.add(info, device);
    let last = || util::lock(&seen).iter().rev().find(|(_, s)| s.contains("shows")).map(|(_, s)| s.clone()).unwrap_or_default();
    wait_for(|| last() == "first shows 0");
    let turn = |key: &str, value: Value| { engine.set(false, |s| { let mut s = s.clone(); s[key] = value.clone(); Ok(s) }).unwrap(); };
    engine.show_muted(true);
    wait_for(|| last() == "first shows 255");
    turn("micLight", json!("none"));
    wait_for(|| last() == "first shows 0");
    turn("micLight", json!("lamp"));
    wait_for(|| last() == "first shows 255");
    turn("power", json!(false));
    wait_for(|| last() == "first shows 0"); // what is off stays off
    turn("power", json!(true));
    wait_for(|| last() == "first shows 255");
    engine.show_muted(false);
    wait_for(|| last() == "first shows 0");
    engine.stop();
    for (patch, fine) in [(json!({ "mic": "Pause" }), true), (json!({ "mic": "" }), true), (json!({ "mic": "KeyA" }), false), (json!({ "mic": null }), false), (json!({ "micLight": "none" }), true), (json!({ "micLight": 3 }), false)] {
        assert_eq!(state::apply_patch(&state::defaults(), &patch).is_ok(), fine, "{patch}");
    }
    assert_eq!(state::live_needs(&state::defaults(), &[]).mic, None, "off from the start");
}

#[test]
fn connectors_tell_how_much_room_they_have() {
    // The invented controllers have room for 60 on each part.
    let board = |kind| openrgb::connectors(2, &openrgb::parse(&controller(kind, "Board", &[("Header", 0), ("Header", 9), ("", 0), ("Board logo", 1)], 32), 3).unwrap());
    let found = board(0);
    assert_eq!(found.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Header 1 \u{b7} Board", "Header 2 \u{b7} Board", "Part 3 \u{b7} Board", "Board logo"]);
    assert_eq!(found.iter().map(|c| (c.count, c.least, c.most)).collect::<Vec<_>>(), [(0, 0, 60), (9, 0, 60), (0, 0, 60), (1, 0, 60)]);
    assert_eq!((found[0].id.as_str(), found[1].id.as_str()), ("board-s1-2-0", "board-s1-2-1"));
    assert_eq!(board(5), []); // the keys of a keyboard are its own matter
}

/// A controller with nothing on it: no light, until someone says how many there are.
#[test]
fn an_empty_connector_gets_its_lights() {
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let (count, orders) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
    let (held, heard) = (count.clone(), orders.clone());
    util::spawn(move || {
        let (mut s, _) = server.accept().unwrap();
        loop {
            let mut head = [0u8; 16];
            if s.read_exact(&mut head).is_err() { return; }
            let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
            let mut data = vec![0u8; word(&head, 12) as usize];
            s.read_exact(&mut data).unwrap();
            if word(&head, 8) == 1000 { assert_eq!((word(&head, 4), word(&data, 0), data.len()), (0, 1, 8)); held.store(word(&data, 4), Ordering::SeqCst); heard.fetch_add(1, Ordering::SeqCst); }
            let reply = match word(&head, 8) { 40 => vec![3, 0, 0, 0], 0 => vec![1, 0, 0, 0], 1 => controller(0, "Board", &[("Header", 0), ("Header", held.load(Ordering::SeqCst))], 32), _ => continue };
            s.write_all(&openrgb::packet(word(&head, 4), word(&head, 8), &reply)).unwrap();
        }
    });
    let engine = engine::Engine::new(&json!({ "effect": "static", "color": "#ff0000", "brightness": 100 }), Arc::default());
    let (adding, dropping) = (engine.clone(), engine.clone());
    let rgb = Arc::new(openrgb::OpenRgb::new(Box::new(move |i, d| adding.add(i, d)), Box::new(move |id| dropping.remove(id)), port));
    assert!(rgb.resize("board-s1-0-1", 5).is_err(), "not connected yet");
    let running = rgb.clone();
    util::spawn(move || running.run());
    let wait = |why: &str, what: &dyn Fn() -> bool| { for _ in 0..500 { if what() { return; } util::sleep(20); } panic!("waited too long: {why}"); };
    wait("the connectors", &|| rgb.snapshot()["connectors"].as_array().unwrap().len() == 2);
    assert_eq!((rgb.count(), rgb.useful()), (0, true), "no light yet, but worth keeping");
    assert_eq!(rgb.snapshot()["connectors"][1], json!({ "id": "board-s1-0-1", "name": "Header 2 \u{b7} Board", "count": 0, "least": 0, "most": 60 }));
    for wrong in [61, u64::MAX] { assert!(rgb.resize("board-s1-0-1", wrong).is_err()); }
    assert!(rgb.resize("board-s1-1-1", 5).is_err(), "another device");
    assert_eq!(orders.load(Ordering::SeqCst), 0);
    wait("an order", &|| rgb.resize("board-s1-0-1", 5).is_ok());
    wait("the new light", &|| rgb.count() == 1);
    assert_eq!((count.load(Ordering::SeqCst), engine.ids()), (5, vec!["rgb-board-s1".to_string()]));
    assert_eq!(util::lock(&engine.entries()[0].info).positions.len(), 5);
    assert_eq!(rgb.snapshot()["connectors"][1]["count"], 5);
    engine.stop();
    rgb.stop();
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
    for name in ["Midnight", "Black", "Graphite", "Ocean", "Forest", "Plum", "Ember", "Frost", "Sand", "Synthwave", "Neon", "Aurora", "Sunset", "Galaxy", "Matrix", "Crimson", "Royal", "Arctic", "Coffee", "Onyx", "Pearl", "Sakura", "Mint", "Lavender", "Lagoon", "Dusk", "Storm", "Venom", "Peach", "Paper"] {
        let start = css.find(&format!("[data-theme={name}] {{ --bg: #")).expect(name);
        let hex = css[start..].split('#').nth(1).unwrap().split(';').next().unwrap();
        let full: String = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.into() };
        let want = [0, 2, 4].map(|i| u8::from_str_radix(&full[i..i + 2], 16).unwrap());
        assert_eq!(crate::server::theme(&json!({ "theme": name })).0, want, "{name}");
    }
}

#[test]
fn battery_warns_once_when_low() {
    use crate::engine::low_battery;
    assert!(low_battery(15, false, false));
    assert!(!low_battery(16, false, false));
    assert!(!low_battery(10, true, false), "not while charging");
    assert!(!low_battery(10, false, true), "only once");
    assert!(!low_battery(-1, false, false), "an unknown level");
}

/// Many programs leave out their name or the languages they have it in.
#[test]
fn a_program_without_a_name_is_no_trouble() {
    let folder = crate::win::system_folder().unwrap();
    let files: Vec<String> = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.path().display().to_string()).filter(|f| f.ends_with(".exe")).collect();
    let named = files.iter().filter(|f| crate::win::description(f).is_some_and(|name| !name.contains('\0'))).count();
    assert!(named > 100 && named < files.len(), "{named} of {}", files.len());
}

/// Lists show what people call a program, not what its file is called.
#[test]
fn programs_have_names_that_can_be_read() {
    let name = |file: &str, description: &str, product: &str| crate::util::program_name(&format!("C:\\Programs\\{file}"), Some(description), Some(product));
    for (file, description, product, wanted) in [
        ("editor.exe", "Photo Editor", "Photo Suite", "Photo Editor"),
        ("BlockStudioBeta.exe", "BlockStudio", "Block Studio", "Block Studio"),   // the same words, written better
        ("Chatter.exe", "ChatterApp", "Something Else", "ChatterApp"),
        ("Player.exe", "Player.exe", "", "Player"),
        ("scenery32.exe", "", "Scenery Engine", "Scenery Engine"),
        ("SearchHost.exe", "", "Microsoft® Windows® Operating System", "Search Host"),
        ("Feed.exe", " ", "Maker\\Feed", "Feed"),
        ("StardustValley64.exe", "", "", "Stardust Valley"),
        ("game_x64.exe", "", "", "Game"),
        ("deep_forest.exe", "", "", "Deep forest"),
        ("tModMaker.exe", "", "", "TModMaker"),   // one word, whatever it looks like
        ("x64.exe", "", "", "X64"),
        ("7z.exe", "", "", "7z"),
        ("2064.exe", "", "", "2064"),
        ("寝室.exe", "", "", "寝室"),
        ("editor.exe", "A description that goes on for much longer than a name does", "Editor Pro", "Editor Pro"),
    ] { assert_eq!(name(file, description, product), wanted, "{file}"); }
    assert_eq!(crate::util::program_name("C:\\a\\notes.exe", None, None), "Notes");
    assert_eq!(crate::util::program_name("", None, None), "");
}

#[test]
fn the_report_tells_nothing_about_who_asks() {
    use crate::report;
    let names = ["Annas rom", "Kjøkken \"oppe\"", "TV", "Bestemors lampe 2", "寝室", "C:\\lampe", "Ola 192.168.1.20", "İSTANBUL", "Überlampe", "x", "a-b", "🙂 lampe", "Stue/gang", "lampe: bad", "%s {} \\", "Windows", "[name]"];
    let settings = json!({
        "hue": { "key": "Qm3xT9vLkP0aZs8dFg7hJ2", "ip": "192.168.1.77", "stream": "ABCDEF0123456789ABCDEF0123456789", "brand": "hue" },
        "lamps": names.iter().enumerate().map(|(i, n)| json!({ "id": format!("wled-{i}"), "name": n, "ip": format!("10.0.0.{i}"), "brand": "wled" })).collect::<Vec<_>>(),
        "home": { "url": "http://annas-hus.local:8123", "token": "eyJhbGciOi.J9.kkk" }, "place": { "name": "Bodø, Nordland", "latitude": 67.28 },
        "games": { "types": { "Hemmelig spill": "story" }, "seen": { "C:/Spill/hemmelig.exe": 1 }, "modes": {} }, "spotify": { "clientId": "0123456789abcdef0123456789abcdef", "refresh": "hemmelignokkel" },
    });
    let own = ["anna".to_string(), "ANNAS-PC".to_string()];
    let private = report::private(&[&settings], &own);
    let count = |text: &str, word: &str| text.to_lowercase().matches(&word.to_lowercase()).count();
    // As the log has them: in quotes, bare, at the ends, beside signs, and in other letters.
    for name in names.iter().filter(|n| !["x", "Windows", "[name]"].contains(n)) {
        for line in [format!("{}: no answer", json!(name)), format!("{name}: no answer"), format!("no answer from {name}"), format!("({name}) gone"), format!("{} gone", name.to_uppercase()), format!("{name}")] {
            let clean = report::clean(&line, &private);
            assert_eq!(count(&clean, name), 0, "{line} became {clean}");
            for part in ["anna", "kjøkken", "oppe", "bestemor", "寝", "lampe", "ola", "192.168", "istanbul", "stue"] { assert_eq!(count(&clean, part), 0, "{line} became {clean}"); }
        }
    }
    // A lamp that was removed since is in no list.
    assert_eq!(report::clean("\"Gamle Olgas lampe\": no answer", &[]), "[name]: no answer");
    assert_eq!(report::clean("\"never closed Olga", &[]), "[name]");
    for (line, wanted) in [
        ("connect to 192.168.1.20:80 failed", "connect to [address at home] failed"), ("fe80::1c2b:aaff:fe12:3456%12 is silent", "[address at home] is silent"), ("AA:BB:CC:DD:EE:FF left", "[address at home] left"), ("aa-bb-cc-dd-ee-ff left", "[address at home] left"),
        ("http://annas-hus.local:8123/api refused", "[link] refused"), ("annas-hus.local:8123 refused", "[address at home] refused"), ("mail anna@example.com now", "mail [name] now"), ("key Zq8vLkP0aZs8dFg7hJ2mmm bad", "key [key] bad"),
        (r"cannot read C:\\Users\\Anna Berg\\lys.json: denied", "cannot read [folder]"), (r"cannot read \\\\annas\\felles\\a b", "cannot read [folder]"), ("Device file not used: olgas: tastatur.json: no colour", "Device file not used: [name].json: no colour"),
        ("12:30:05 The Hue Bridge has a new address", "12:30:05 The Hue Bridge has a new address"), ("Screen colours stopped: Access is denied. (os error 5)", "Screen colours stopped: Access is denied. (os error 5)"), ("version 1.4.3 is out", "version 1.4.3 is out"),
    ] { assert_eq!(report::clean(line, &[]), wanted); }
    // The whole text, with a made-up word in every field there is.
    let facts = json!({ "version": "1.4.4", "windows": "11 25H2 (26200.1)", "language": "nb-NO", "pc": { "screens": [[2560, 1440]], "laptop": false, "name": "ANNAS-PC" },
        "devices": [{ "what": "lamp", "from": "wled", "status": "searching", "detail": "Annas rom at 10.0.0.3 is silent", "name": "Annas rom" }, { "what": "Kjøkken", "from": "kjøkken", "status": "connected", "detail": "" }],
        "usb": [{ "kind": "keyboard", "usb": "0951-16e6", "version": "1.07", "parts": "0 1 2", "own": "2", "by": "KB.Setup", "name": "Annas tastatur" }, { "kind": "mouse", "usb": "Annas mus", "own": "", "by": "nothing (it refused)" }],
        "state": { "power": true, "effect": "static", "brightness": 70, "scene": "Annas kveld" }, "scenes": 2, "groups": 0, "times": 1, "gameMode": true, "gameNow": false,
        "openrgb": {}, "hue": { "paired": true, "quick": false, "lamps": 3, "error": "192.168.1.77 refused Qm3xT9vLkP0aZs8dFg7hJ2", "key": "Qm3xT9vLkP0aZs8dFg7hJ2" }, "home": true, "spotify": { "connected": false, "error": null }, "helper": null, "update": "annas-hus.local is silent" });
    let long = format!("{} Annas rom", "y".repeat(293));
    let text = report::write(&facts, &[("Now", &long), ("Before", "")], &private);
    for part in ["anna", "kjøkken", "192.168", "10.0.0", "Qm3x", "kveld"] { assert_eq!(count(&text, part), 0, "{part} in\n{text}"); }
    assert!(text.contains("KB.Setup 1.4.4 on Windows 11 25H2 (26200.1), language nb-NO") && text.contains("- lamp 1, wled: searching: [name] at [name] is silent") && text.contains("2560 x 1440"), "{text}");
    assert!(text.contains("- keyboard 0951-16e6, version 1.07, parts 0 1 2, its maker's own 2, run by KB.Setup\n- mouse unknown, version unknown, parts unknown, its maker's own none, run by nothing (it refused)"), "{text}");
    // Names made of anything, in lines made of anything. The middle of each is a word that must not come out.
    let mut seed = 20261215u64;
    let mut next = |most: usize| { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) as usize % most };
    let odd = ["\"", "\\", "“", "”", " ", "  ", ":", "/", "C:\\", "http://", "@", ".", "192.168.0.", "ø", "寝", "🙂", "'", "[", "]", "[name]", "-", "é", "e\u{301}", "7", "\t", ".json", "Device file not used: ", "ß", "İ"];
    for _ in 0..20_000 {
        let mut part = |most: usize| (0..next(most)).map(|_| odd[next(odd.len())]).collect::<String>();
        let name = format!("{}qzvxk{}", part(4), part(4));
        let line = match part(3).len() % 3 { 0 => format!("{}{}: {}", part(3), json!(name), part(3)), 1 => format!("{} {name} {}", part(3), part(3)), _ => format!("{name}: {}", part(3)) };
        let private = report::private(&[&json!({ "lamps": [{ "name": name }] })], &[]);
        let clean = report::clean(&line, &private);
        assert!(!clean.contains("qzvxk"), "{name:?} in {line:?} became {clean:?}");
    }
    assert_eq!(report::end_of(b"first Annas\nsecond\nthird", 18), "second\nthird");
    assert_eq!(report::end_of("ø\nå".as_bytes(), 4), "å");
    assert_eq!(report::end_of(b"all", 18), "all");
}

/// How much of one processor core this program has used so far, in milliseconds.
fn used() -> f64 {
    use windows::Win32::{Foundation::FILETIME, System::Threading::{GetCurrentProcess, GetProcessTimes}};
    let mut t = [FILETIME::default(); 4];
    let [made, ended, inside, own] = &mut t;
    unsafe { GetProcessTimes(GetCurrentProcess(), made, ended, inside, own).unwrap() };
    [t[2], t[3]].iter().map(|t| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 10_000.0).sum()
}

/// What the lights cost, to compare before and after a change: cargo test what_the_lights_cost -- --ignored --nocapture
#[test]
#[ignore]
fn what_the_lights_cost() {
    use std::sync::{atomic::{AtomicU64, Ordering::Relaxed}, Arc, Mutex};
    struct Counts(Arc<AtomicU64>);
    impl engine::Device for Counts {
        fn connect(&mut self) -> util::Res<()> { Ok(()) }
        fn send(&mut self, _: &[color::Rgb]) -> util::Res<()> { self.0.fetch_add(1, Relaxed); Ok(()) }
    }
    for (what, saved) in [("off", json!({ "power": false })), ("one colour", json!({ "power": true, "effect": "static" })), ("moving", json!({ "power": true, "effect": "wave" }))] {
        let engine = engine::Engine::new(&saved, Arc::new(live::Live::default()));
        let sent = Arc::new(AtomicU64::new(0));
        let desk = [(23, 80, 5000), (1, 60, 3000), (1, 250, 30000), (1, 50, 3000), (24, 50, 3000), (24, 50, 3000), (48, 50, 1000), (1, 150, 10000)];
        for (n, (places, interval, again)) in std::iter::repeat_n(desk, 10).flatten().enumerate() { // ten desks, as one costs too little to measure
            let info = engine::Info::new(&format!("lamp{n}"), "Lamp", (0..places).map(|i| i as f64 / places as f64).collect(), interval, again);
            engine.add(Arc::new(Mutex::new(info)), Box::new(Counts(sent.clone())));
        }
        util::sleep(1500);
        let (before, frames) = (used(), sent.load(Relaxed));
        util::sleep(10_000);
        println!("{what}: {:.2} ms of a core each second for one desk, {:.1} messages a second", (used() - before) / 100.0, (sent.load(Relaxed) - frames) as f64 / 100.0);
        engine.stop();
    }
}

/// A stand-in for a light: it notes what happens to it, and when. `slow`: ms it takes to say goodbye. `faults`: how often it breaks down first.
struct Stand { name: &'static str, seen: Notes, slow: u64, faults: u32 }
type Notes = std::sync::Arc<std::sync::Mutex<Vec<(u64, String)>>>;
impl Stand {
    fn note(&self, what: &str) { util::lock(&self.seen).push((util::ticks(), format!("{} {what}", self.name))); }
}
impl engine::Device for Stand {
    fn connect(&mut self) -> util::Res<()> { self.note("connects"); Ok(()) }
    fn holds(&mut self, _: bool) { self.note("looks"); }
    fn send(&mut self, colors: &[color::Rgb]) -> util::Res<()> {
        if self.faults > 0 { self.faults -= 1; panic!("a fault that the test makes"); }
        self.note(&format!("shows {}", colors[0][0].round()));
        Ok(())
    }
    fn release(&mut self) -> util::Res<()> { util::sleep(self.slow); self.note("says goodbye"); Ok(()) }
}
fn stands(n: u64, seen: &Notes, slow: u64, faults: u32) -> (std::sync::Arc<std::sync::Mutex<engine::Info>>, Box<Stand>) {
    let names = ["first", "second"];
    (std::sync::Arc::new(std::sync::Mutex::new(engine::Info::new("lamp", "Lamp", vec![0.5], 50, 400))), Box::new(Stand { name: names[n as usize], seen: seen.clone(), slow, faults }))
}
fn wait_for(what: impl Fn() -> bool) { for _ in 0..800 { if what() { return; } util::sleep(10); } panic!("waited too long"); }

#[test]
fn a_light_at_rest_does_little_and_still_answers_at_once() {
    let engine = engine::Engine::new(&json!({ "power": true, "effect": "static", "color": "#ff0000", "brightness": 100 }), Default::default());
    let seen = Notes::default();
    let (info, device) = stands(0, &seen, 0, 0);
    engine.add(info, device);
    let count = |what: &str| util::lock(&seen).iter().filter(|(_, s)| s.contains(what)).count();
    wait_for(|| count("shows") > 0);
    util::sleep(300);
    let (looks, shows) = (count("looks"), count("shows"));
    util::sleep(2000);
    // Forty times without the rest. The same colours still go out as often as this light needs them.
    let (looks, shows) = (count("looks") - looks, count("shows") - shows);
    assert!(looks <= 12 && (3..=6).contains(&shows), "looked {looks} times, sent {shows} times");
    for n in 0..5u64 {
        util::sleep(130 + n * 37); // somewhere in its rest
        let (color, want) = if n % 2 == 0 { ("#0000ff", "shows 0") } else { ("#ff0000", "shows 255") };
        let at = util::ticks();
        engine.set(false, |s| { let mut s = s.clone(); s["color"] = color.into(); Ok(s) }).unwrap();
        wait_for(|| util::lock(&seen).iter().any(|(t, s)| *t >= at && s.ends_with(want)));
        let took = util::lock(&seen).iter().find(|(t, s)| *t >= at && s.ends_with(want)).unwrap().0 - at;
        assert!(took < 120, "{took} ms");
    }
    // A light that shows itself: at once, and it goes on by itself. It is blue now, and white and dark in turn meanwhile.
    let at = util::ticks();
    engine.blink("devices/lamp");
    util::sleep(1000);
    let after: Vec<(u64, String)> = util::lock(&seen).iter().filter(|(t, s)| *t >= at && s.contains("shows")).map(|(t, s)| (t - at, s.clone())).collect();
    let lit = after.iter().position(|(_, s)| s.ends_with("255")).unwrap();
    assert!(after[lit].0 < 120 && after[lit..].iter().any(|(_, s)| s.ends_with("shows 0")), "{after:?}");
    engine.stop();
}

#[test]
fn a_light_that_is_replaced_says_goodbye_first() {
    let engine = engine::Engine::new(&json!({ "power": true, "effect": "static" }), Default::default());
    let seen = Notes::default();
    let (info, device) = stands(0, &seen, 300, 0);
    engine.add(info, device);
    wait_for(|| util::lock(&seen).iter().any(|(_, s)| s.contains("shows")));
    engine.remove("lamp");
    let (info, device) = stands(1, &seen, 0, 0);
    engine.add(info, device);
    wait_for(|| util::lock(&seen).iter().any(|(_, s)| s.contains("second shows")) && util::lock(&seen).iter().any(|(_, s)| s.contains("goodbye")));
    let order: Vec<String> = util::lock(&seen).iter().map(|(_, s)| s.clone()).filter(|s| s == "first says goodbye" || s.starts_with("second")).collect();
    assert_eq!(order[..2], ["first says goodbye", "second connects"]);
    engine.stop();
}

#[test]
fn a_fault_in_one_driver_is_seen_and_gets_over() {
    let engine = engine::Engine::new(&json!({ "power": true, "effect": "static" }), Default::default());
    let seen = Notes::default();
    let (info, device) = stands(0, &seen, 0, 1);
    engine.add(info, device);
    wait_for(|| engine.entries().iter().any(|e| util::lock(&e.status).status == "unavailable"));
    assert!(!engine.connected("lamp"));
    wait_for(|| engine.connected("lamp"));
    engine.stop();
}

#[test]
fn another_program_can_ask_for_a_page() {
    let page = |words: &[&str]| crate::window::page(words.iter().map(|w| w.to_string()));
    assert_eq!(page(&["KB.Setup.exe", "--page=storage"]), Some(6));
    assert_eq!(page(&["--page=lights"]), Some(0));
    for other in ["--page=", "--page=nothing", "--page=storage#x", "page=storage", "--page"] { assert_eq!(page(&["KB.Setup.exe", other]), None, "{other}"); }
    // Each of them is in the menu of the page itself.
    let html = include_str!("../public/index.html");
    for name in crate::window::PAGES { assert!(html.contains(&format!("data-tab=\"{name}\"")), "{name}"); }
    assert_eq!(html.matches("data-tab=\"").count(), crate::window::PAGES.len());
}
