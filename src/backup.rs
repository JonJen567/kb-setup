//! A copy of what a person has set up here: scenes, colours, schedule, places, game modes and the look of the page.
//! Keys and sign-ins are never in it, so that a copy that gets lost opens nothing. It does name the lamps, and the name of some
//! is made of their address at home, so the page says to keep it to oneself.
use crate::state;
use crate::util::{text, Res};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const WAY: u64 = 1; // how the copy is written. A later way gets a higher number

pub fn copy_of(room: &Value, view: &Value, picture: &Value, games: &Value) -> Value {
    json!({ "program": "KB.Setup", "copy": WAY, "room": room, "view": view, "picture": picture,
        "games": { "auto": games["auto"], "types": games["types"], "modes": games["modes"] } })
}

/// The room as it was copied, when everything in it is valid. Whether the lights are on stays as it is now.
pub fn room_of(copy: &Value, now: &Value) -> Res<Value> {
    if copy["program"] != "KB.Setup" || !copy["copy"].is_u64() || !copy["room"].is_object() { return Err("That file is not a copy from KB.Setup".into()); }
    if copy["copy"].as_u64() > Some(WAY) { return Err("That copy is from a newer KB.Setup. Update this one first".into()); }
    let mut room = state::apply_patch(&state::defaults(), &copy["room"]).map_err(|e| format!("The copy is damaged: {e}"))?;
    room["power"] = now["power"].clone();
    let scene = &copy["room"]["scene"];
    if state::all_scenes(&room).iter().any(|s| s["id"] == *scene) { room["scene"] = scene.clone(); }
    Ok(room)
}

/// One scene to give away: its name and look. Colours of single lights stay out, as they name devices only this person has.
pub fn scene_of(scene: &Value) -> Value { json!({ "program": "KB.Setup", "scene": { "name": scene["name"], "look": scene["look"] } }) }

/// The name of a scene as part of a file name.
pub fn plain(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c }).collect();
    name.trim_matches(|c: char| c == '.' || c.is_whitespace()).into()
}

/// Writes a file into a folder, never over one that is there.
pub fn write(folder: &Path, name: &str, copy: &Value) -> Res<PathBuf> {
    use std::io::Write;
    let words = serde_json::to_string_pretty(copy).map_err(text)?;
    for n in 1..100 {
        let file = folder.join(if n == 1 { format!("{name}.json") } else { format!("{name} ({n}).json") });
        match std::fs::File::create_new(&file) {
            Ok(mut f) => { f.write_all(words.as_bytes()).map_err(text)?; return Ok(file); }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("The file could not be written: {e}")),
        }
    }
    Err(format!("There are too many files called \u{201c}{name}\u{201d} already"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> Value {
        state::apply_patch(&state::defaults(), &json!({ "color": "#102030", "brightness": 40, "away": 15,
            "devices": { "keyboard": { "color": "#ff0000", "on": true } }, "hue": { "a-1": { "included": true } }, "places": { "devices/keyboard": { "x": 0.5, "y": 0.7 } },
            "groups": [{ "id": "g1", "name": "Desk", "lights": ["devices/keyboard"] }],
            "scenes": [{ "id": "s1", "name": "Evening", "look": { "color": "#ff7a2f", "brightness": 50, "effect": "static", "speed": 40, "intensity": 50, "palette": ["#ff5a1f", "#ff2d6b"] }, "devices": {}, "hue": {} }],
            "schedule": [{ "id": "t1", "enabled": true, "time": "07:00", "days": [1, 2], "action": "s1", "fade": 10 }] })).unwrap()
    }

    #[test]
    fn a_copy_comes_back_the_same() {
        let mut before = room();
        before["scene"] = "s1".into();
        let copy = copy_of(&before, &json!({}), &json!({}), &json!({ "auto": true, "active": { "mode": "story" }, "seen": { "a": "b" } }));
        assert!(copy["games"].get("active").is_none() && copy["games"].get("seen").is_none());
        let read: Value = serde_json::from_str(&copy.to_string()).unwrap();
        let mut other = state::defaults();
        other["power"] = false.into();
        let after = room_of(&read, &other).unwrap();
        assert_eq!(after["power"], false, "putting back does not switch the lights");
        before["power"] = false.into();
        assert_eq!(after, before);
    }

    #[test]
    fn other_files_change_nothing() {
        let now = state::defaults();
        for bad in [json!({}), json!([1]), json!({ "program": "KB.Home", "copy": 1, "room": {} }), json!({ "program": "KB.Setup", "copy": 1 }), json!({ "program": "KB.Setup", "copy": "1", "room": {} })] {
            assert!(room_of(&bad, &now).unwrap_err().contains("not a copy"), "{bad}");
        }
        assert!(room_of(&json!({ "program": "KB.Setup", "copy": 2, "room": {} }), &now).unwrap_err().contains("newer"));
        for bad in [json!({ "color": "red" }), json!({ "places": { "x": 1 } }), json!({ "scenes": [{ "id": "s1" }] }), json!({ "hue": { "../a": {} } })] {
            assert!(room_of(&json!({ "program": "KB.Setup", "copy": 1, "room": bad }), &now).unwrap_err().contains("damaged"), "{bad}");
        }
    }

    #[test]
    fn a_shared_scene_names_no_device() {
        let file = scene_of(&room()["scenes"][0]);
        assert_eq!(file["scene"]["name"], "Evening");
        assert_eq!(file["scene"].as_object().unwrap().len(), 2, "{file}");
        assert!(!file.to_string().contains("keyboard") && !file.to_string().contains("s1"));
        assert_eq!([plain("Evening"), plain("a/b\\c: d?"), plain(" ..\\x.. ")], ["Evening", "a-b-c- d-", "-x"]);
    }

    #[test]
    fn a_copy_never_replaces_another() {
        let folder = std::env::temp_dir().join(format!("kbsetup-copy-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let names: Vec<String> = (0..3).map(|n| write(&folder, "KB.Setup copy 2026-01-02", &json!(n)).unwrap().file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["KB.Setup copy 2026-01-02.json", "KB.Setup copy 2026-01-02 (2).json", "KB.Setup copy 2026-01-02 (3).json"]);
        assert_eq!(std::fs::read_to_string(folder.join(&names[0])).unwrap(), "0");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
