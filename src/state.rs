//! The room's settings: what is valid, how changes apply, and what a scene does.
use crate::color::{look, EFFECTS, FLOWS};
use serde_json::{json, Map, Value};

pub const LOOK: [&str; 6] = ["color", "brightness", "effect", "speed", "intensity", "palette"];

pub fn defaults() -> Value {
    json!({ "power": true, "color": "#ff7a2f", "brightness": 80, "effect": "static", "speed": 40, "intensity": 50, "palette": ["#ff5a1f", "#ff2d6b", "#8a2bff"],
        "scene": null, "devices": {}, "hue": {}, "groups": [], "scenes": [], "schedule": [], "places": {}, "flow": "right", "away": 0, "keys": true, "mic": "", "micLight": "all" })
}

/// The saved settings on top of the standard ones. What is of another kind than it should be, after a change by hand for example,
/// counts as not there, so that everything below can trust the shape.
pub fn from_saved(saved: &Value) -> Value {
    let mut state = defaults();
    for (key, value) in saved.as_object().into_iter().flatten() {
        let fits = match &state[key] { Value::Null => true, usual => std::mem::discriminant(usual) == std::mem::discriminant(value) };
        if !fits { continue; }
        let mut value = value.clone();
        if ["devices", "hue", "places"].contains(&key.as_str()) { value.as_object_mut().into_iter().for_each(|all| all.retain(|_, one| one.is_object())); }
        if ["groups", "scenes", "schedule"].contains(&key.as_str()) { value.as_array_mut().into_iter().for_each(|all| all.retain(Value::is_object)); }
        state[key] = value;
    }
    state
}

/// Gives a fan or strip that is new here what its whole device had: its own colour, its place, its groups and scenes. Only once,
/// so that what is changed later stays. The whole keeps its settings too, for when the parts are put together again.
pub fn inherit(state: &Value, base: &str, part: &str) -> Value {
    let mut next = state.clone();
    if next["devices"][part].is_object() { return next; }
    let own = next["devices"][base].clone();
    next["devices"][part] = if own.is_object() { own } else { json!({}) };
    let (whole, light) = (format!("devices/{base}"), format!("devices/{part}"));
    let place = next["places"][&whole].clone();
    if place.is_object() { next["places"][&light] = place; }
    for group in next["groups"].as_array_mut().into_iter().flatten() {
        if let Some(lights) = group["lights"].as_array_mut() { if lights.contains(&json!(whole)) && lights.len() < 100 { lights.push(json!(light)); } }
    }
    for scene in next["scenes"].as_array_mut().into_iter().flatten() {
        let own = scene["devices"][base].clone();
        if own.is_object() { scene["devices"][part] = own; }
    }
    next
}

/// Ready-made scenes, from the file the page uses too. Saved scenes have the same shape plus `devices` and `hue`,
/// the lights that had settings of their own.
pub fn built_in() -> Vec<Value> {
    include_str!("../public/scenes.js").lines().filter_map(|line| {
        let args = line.trim().strip_prefix("scene('")?.strip_suffix("),")?;
        let v: Vec<Value> = serde_json::from_str(&format!("[\"{}]", args.replace('\'', "\""))).expect("scenes.js");
        Some(json!({ "id": v[0], "name": v[1], "look": { "effect": v[2], "brightness": v[3], "speed": v[4], "palette": v[5], "color": v[5][0] } }))
    }).collect()
}

pub fn is_id(v: &Value) -> bool { v.as_str().is_some_and(is_id_text) }
pub fn is_id_text(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') && s != "__proto__"
}
fn is_hex(v: &Value) -> bool { v.as_str().is_some_and(|s| s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())) }
fn is_name(v: &Value) -> bool { v.as_str().is_some_and(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 40) }
pub fn is_whole(v: &Value, min: i64, max: i64) -> bool { whole(v).is_some_and(|n| (min..=max).contains(&n)) }
/// A whole number, also when written as 5.0.
pub fn whole(v: &Value) -> Option<i64> { v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 1e15).map(|f| f as i64)) }
fn list_of(v: &Value, min: usize, max: usize, valid: impl Fn(&Value) -> bool) -> bool {
    v.as_array().is_some_and(|a| (min..=max).contains(&a.len()) && a.iter().all(valid))
}

type Rule = fn(&str, &Value) -> Option<bool>; // None: no such setting

fn look_rule(key: &str, v: &Value) -> Option<bool> {
    Some(match key {
        "color" => is_hex(v),
        "brightness" | "speed" | "intensity" => is_whole(v, 1, 100),
        "effect" => v.as_str().is_some_and(|s| EFFECTS.contains(&s)),
        "palette" => list_of(v, 2, 6, is_hex),
        _ => return None,
    })
}
fn room_rule(key: &str, v: &Value) -> Option<bool> {
    match key { "power" | "keys" => Some(v.is_boolean()), "flow" => Some(v.as_str().is_some_and(|s| FLOWS.contains(&s))), "away" => Some(is_whole(v, 0, 240)),
        "mic" => Some(v == "" || v.as_str().is_some_and(|k| crate::mic::key(k).is_some())), "micLight" => Some(is_id(v)), // 'none', 'all' or a light on the desk
        _ => look_rule(key, v) }
}
fn light_rule(key: &str, v: &Value) -> Option<bool> {
    match key { "on" | "included" => Some(v.is_boolean()), _ => look_rule(key, v).map(|ok| ok || v.is_null()) }
}
/// How many lights are remembered, of each kind. Only a file from somebody else would bring more.
const MOST_LIGHTS: usize = 300;
fn is_light_map(v: &Value) -> bool {
    v.as_object().is_some_and(|m| m.len() <= MOST_LIGHTS && m.iter().all(|(id, own)| is_id_text(id) && own.as_object().is_some_and(|o| o.iter().all(|(k, v)| light_rule(k, v) == Some(true)))))
}
/// "devices/keyboard" or "hue/" and a lamp's id.
pub fn is_light(r: &str) -> bool { r.split_once('/').is_some_and(|(kind, id)| ["devices", "hue"].contains(&kind) && is_id_text(id)) }
/// Where a light is in the room. The desk is from 0 to 1 both ways, and the rest of the room lies around it.
fn is_place(v: &Value) -> bool {
    let within = |key: &str, min: f64, max: f64| v[key].as_f64().is_some_and(|n| (min..=max).contains(&n));
    within("x", -1.0, 2.0) && within("y", -1.0, 3.0) && (v["width"].is_null() || within("width", 0.0, 3.0)) && (v["turn"].is_null() || within("turn", 0.0, 360.0))
}
fn group_rule(key: &str, v: &Value) -> Option<bool> {
    let is_light = |r: &Value| r.as_str().is_some_and(is_light);
    Some(match key { "id" => is_id(v), "name" => is_name(v), "lights" => list_of(v, 0, 100, is_light), _ => return None })
}
fn scene_rule(key: &str, v: &Value) -> Option<bool> {
    Some(match key {
        "id" => is_id(v),
        "name" => is_name(v),
        "look" => LOOK.iter().all(|k| look_rule(k, &v[*k]) == Some(true) || (*k == "intensity" && v[*k].is_null())), // newer than the first scenes
        "devices" | "hue" => is_light_map(v),
        _ => return None,
    })
}
fn schedule_rule(key: &str, v: &Value) -> Option<bool> {
    let is_time = |s: &str| {
        let b = s.as_bytes();
        b.len() == 5 && b[2] == b':' && [0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit()) && &s[..2] < "24" && &s[3..] < "60"
    };
    Some(match key {
        "id" | "action" => is_id(v), // action: 'off', 'on', a scene id, or one of fan::scheduled
        "enabled" => v.is_boolean(),
        "time" => v.as_str().is_some_and(is_time),
        "days" => list_of(v, 1, 7, |d| is_whole(d, 0, 6)),
        "fade" => is_whole(v, 0, 60), // minutes
        "sun" => v == "up" || v == "down", // instead of the time, which is then worked out each day
        "shift" => is_whole(v, -120, 120), // minutes after the sun
        _ => return None,
    })
}
const LISTS: [(&str, Rule, &[&str]); 3] = [
    ("groups", group_rule, &["id", "name", "lights"]),
    ("scenes", scene_rule, &["id", "name", "look", "devices", "hue"]),
    ("schedule", schedule_rule, &["id", "enabled", "time", "days", "action", "fade"]),
];

/// The settings in `source` that exist. An invalid one is an error.
fn pick(source: &Value, rule: Rule) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    for (key, v) in source.as_object().into_iter().flatten() {
        match rule(key, v) {
            None => {}
            Some(true) => { out.insert(key.clone(), v.clone()); }
            Some(false) => return Err(format!("Invalid value for {key}")),
        }
    }
    Ok(out)
}

/// Returns a new state with the patch applied, or an error when it is malformed.
pub fn apply_patch(state: &Value, patch: &Value) -> Result<Value, String> {
    let mut next = state.clone();
    for (k, v) in pick(patch, room_rule)? { next[k] = v; }
    for kind in ["devices", "hue"] {
        let changes = &patch[kind];
        if !changes.is_null() && !changes.is_object() { return Err(format!("Invalid {kind}")); }
        for (id, change) in changes.as_object().into_iter().flatten() {
            if !is_id_text(id) { return Err("Invalid light id".into()); }
            let clean = pick(change, light_rule)?;
            if !next[kind][id].is_object() {
                if next[kind].as_object().is_some_and(|all| all.len() >= MOST_LIGHTS) { return Err(format!("There is room for {MOST_LIGHTS} lights")); }
                next[kind][id] = json!({});
            }
            for (k, v) in clean { next[kind][id][k] = v; }
        }
    }
    // null puts a light back where it is as standard.
    let places = &patch["places"];
    if !places.is_null() && !places.is_object() { return Err("Invalid places".into()); }
    for (light, place) in places.as_object().into_iter().flatten() {
        if !next["places"].is_object() { next["places"] = json!({}); }
        let all = next["places"].as_object_mut().expect("just made");
        if place.is_null() { all.remove(light); continue; }
        if !is_light(light) || !is_place(place) || all.len() >= MOST_LIGHTS && !all.contains_key(light) { return Err("Invalid place".into()); }
        let keep = ["x", "y", "width", "turn"].iter().filter(|k| !place[**k].is_null()).map(|k| (k.to_string(), place[*k].clone()));
        all.insert(light.clone(), Value::Object(keep.collect()));
    }
    for (list, rule, keys) in LISTS {
        let Some(items) = patch.get(list) else { continue };
        let Some(items) = items.as_array().filter(|a| a.len() <= 50) else { return Err(if items.is_array() { format!("There is room for 50 {}", if list == "schedule" { "times" } else { list }) } else { format!("Invalid {list}") }) };
        let mut clean = Vec::new();
        for item in items {
            let one = pick(item, rule)?;
            if !keys.iter().all(|k| one.contains_key(*k)) { return Err(format!("Something is missing in {list}")); }
            clean.push(Value::Object(one));
        }
        next[list] = clean.into();
    }
    if LOOK.iter().chain(&["devices", "hue"]).any(|k| patch.get(*k).is_some()) { next["scene"] = Value::Null; } // the look no longer matches the scene
    Ok(next)
}

pub fn all_scenes(state: &Value) -> Vec<Value> {
    let mut all = built_in();
    all.extend(state["scenes"].as_array().into_iter().flatten().cloned());
    all
}

/// Shows a scene: every light drops its own settings, then takes those the scene saved.
/// Which Hue lamps the app controls is not part of a scene and stays as it is.
pub fn apply_scene(state: &Value, id: &str) -> Result<Value, String> {
    let scene = all_scenes(state).into_iter().find(|s| s["id"] == id).ok_or("That scene no longer exists")?;
    let mut next = state.clone();
    for key in LOOK { if !scene["look"][key].is_null() { next[key] = scene["look"][key].clone(); } } // a scene without an intensity keeps the one there is
    next["power"] = true.into();
    next["scene"] = id.into();
    for kind in ["devices", "hue"] {
        let mut lights = Map::new();
        let ids = [&state[kind], &scene[kind]].into_iter().filter_map(Value::as_object).flat_map(|m| m.keys());
        for light in ids {
            if lights.contains_key(light) || !state[kind][light].is_object() && lights.len() >= MOST_LIGHTS { continue; } // the ones here come first
            let mut own = json!({ "color": null, "brightness": null, "effect": null, "speed": null, "intensity": null, "palette": null, "on": true });
            for (k, v) in scene[kind][light].as_object().into_iter().flatten() { own[k] = v.clone(); }
            own["included"] = (state[kind][light]["included"] == true).into();
            lights.insert(light.clone(), own);
        }
        next[kind] = lights.into();
    }
    Ok(next)
}

/// What has to be watched on the PC for the lights to show this state.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Needs { pub screen: bool, pub quick: bool, pub audio: bool, pub idle: bool, pub keys: bool, pub mic: Option<&'static str>, pub programs: bool }

pub fn live_needs(state: &Value, device_ids: &[String]) -> Needs {
    let mut used = Vec::new();
    if state["power"] == true {
        for id in device_ids { let own = &state["devices"][id]; if own["on"] != false { used.push(look(state, own).effect); } }
        for own in state["hue"].as_object().into_iter().flat_map(|m| m.values()) {
            if own["included"] == true && own["on"] != false { used.push(look(state, own).effect); }
        }
    }
    let has = |e: &str| used.iter().any(|u| u == e);
    Needs { screen: has("screen") || has("movie"), quick: has("screen"), audio: has("music"), idle: state["away"].as_f64().unwrap_or(0.0) > 0.0, keys: state["keys"] == true,
        mic: state["mic"].as_str().and_then(crate::mic::key), programs: false }
}

/// The newest entry whose time passed in the last `minutes`, without its slow fade: that moment is over.
pub fn missed(state: &Value, time: &str, day: i64, minutes: i64) -> Vec<Value> {
    let Some((h, m)) = time.split_once(':').and_then(|(h, m)| Some((h.parse::<i64>().ok()?, m.parse::<i64>().ok()?))) else { return Vec::new() };
    for back in 1..=minutes {
        let at = h * 60 + m - back;
        let (at, day) = (at.rem_euclid(1440), (day + at.div_euclid(1440)).rem_euclid(7));
        if let Some(mut entry) = due_now(state, &format!("{:02}:{:02}", at / 60, at % 60), day).pop() { entry["fade"] = 0.into(); return vec![entry]; }
    }
    Vec::new()
}

/// The schedule with today's clock time for what follows the sun. Such an entry waits while no town is known, and on days without a
/// sunset. On days without a sunrise both come at noon, and then only the sunset counts: it is dark all day.
pub fn with_sun(state: &Value, sun: Option<(i64, i64)>) -> Value {
    let list: Vec<Value> = state["schedule"].as_array().into_iter().flatten().filter_map(|s| {
        let mut s = s.clone();
        if let Some(which) = s["sun"].as_str() {
            let (up, down) = sun?;
            if which == "up" && up == down { return None; }
            let at = if which == "up" { up } else { down } + s["shift"].as_i64().unwrap_or(0).clamp(-1440, 1440);
            // An hour after a late sunset can be the next day by the clock.
            let days: Vec<i64> = s["days"].as_array().into_iter().flatten().filter_map(whole).filter(|d| (0..7).contains(d)).map(|d| (d + at.div_euclid(1440)).rem_euclid(7)).collect();
            s["days"] = days.into();
            s["time"] = crate::sun::clock(at).into();
        }
        Some(s)
    }).collect();
    serde_json::json!({ "schedule": list })
}

/// Schedule entries due at this minute. `time` is "07:00", `day` 0 is Sunday.
pub fn due_now(state: &Value, time: &str, day: i64) -> Vec<Value> {
    state["schedule"].as_array().into_iter().flatten()
        .filter(|s| s["enabled"] == true && s["time"] == time && s["days"].as_array().is_some_and(|d| d.iter().any(|x| whole(x) == Some(day)))).cloned().collect()
}
