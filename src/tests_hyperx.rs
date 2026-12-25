//! HyperX keyboards: what each model is sent, and who drives it.
use crate::devfile::{build, Kind, Part};
use crate::devices::LAST;
use crate::hyperx::{self, Model, MODELS};
use crate::learn::{self, Sent, COLOURS};
use crate::openrgb::{allowed, Program};
use serde_json::json;

fn named(name: &str) -> &'static Model { MODELS.iter().find(|m| m.name == name).unwrap() }
/// What goes out when each light shows its own number: red n, green 100 and blue 200.
fn numbered(name: &str) -> Vec<Vec<u8>> {
    let m = named(name);
    let lights: Vec<Option<usize>> = m.columns().iter().enumerate().map(|(n, c)| c.map(|_| n)).collect();
    let colours: Vec<[u8; 3]> = (0..lights.len()).map(|n| [n as u8, 100, 200]).collect();
    m.messages(&lights).iter().map(|m| build(m, &colours, 0, 255)).collect()
}

#[test]
fn every_light_has_a_place() {
    for (name, lights, unused) in [("HyperX Alloy Origins", 126, 19), ("HyperX Alloy Origins Core", 94, 4), ("HyperX Alloy Origins 60", 71, 8), ("HyperX Alloy Origins 65", 77, 8), ("HyperX Alloy Elite 2", 144, 16),
        ("HyperX Alloy Elite RGB", 128, 0), ("HyperX Alloy FPS RGB", 106, 0), ("HyperX Origins 2 65", 74, 4), ("HyperX Eve 1800", 10, 0)] {
        let m = named(name);
        let columns = m.columns();
        let words: Vec<&str> = m.words().collect();
        assert_eq!((columns.len(), columns.iter().filter(|c| c.is_none()).count()), (lights, unused), "{name}");
        for (word, column) in words.iter().zip(&columns) { assert_eq!(column.is_none(), *word == "-", "{name}: {word}"); } // a wrong name would leave a key dark
        let (places, messages) = m.plan();
        assert!(places.len() >= 10 && places.len() <= LAST + 1 && places.is_sorted_by(|a, b| a < b) && places.iter().all(|p| (0.1..=0.6).contains(p)), "{name}: {places:?}");
        let used: std::collections::HashSet<usize> = messages.iter().flat_map(|m| &m.parts).filter_map(|p| match p { Part::Red(s) => Some(*s), _ => None }).collect();
        assert_eq!(used.len(), places.len(), "{name}");
        let info = m.info("dev-1");
        assert!(info.kind.as_deref() == Some("keyboard") && info.keep_alive >= 50 && info.positions == places);
    }
    let all: Vec<_> = MODELS.iter().flat_map(|m| m.ids).collect();
    assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), all.len());
    for (vid, pid) in all { assert!(!crate::devices::own_driver(&format!("vid_{vid:04x}&pid_{pid:04x}"))); }
}

#[test]
fn only_the_keys_in_use_are_lit() {
    let used = ["KeyW", "Space"].map(str::to_string);
    for m in MODELS {
        let (places, all) = m.plan();
        assert_eq!(m.info("dev-1").keys, m.words().any(|w| w == "KeyW"));
        // Lit ones are white, and the others black.
        let shown = |messages: &[crate::devfile::Message]| -> Vec<Vec<u8>> { messages.iter().map(|m| build(m, &[vec![[255; 3]; places.len()], vec![[0; 3]; places.len()]].concat(), 0, 255)).collect() };
        let some = m.plan_with(Some(&used)).1;
        assert_eq!(shown(&m.plan_with(Some(&m.words().map(str::to_string).collect::<Vec<_>>())).1), shown(&all), "{}", m.name);
        let lit = |messages: &[crate::devfile::Message]| shown(messages).concat().iter().filter(|b| **b == 255).count();
        let keys = m.words().filter(|w| used.iter().any(|u| u == w)).count();
        assert_eq!(lit(&some) - lit(&m.plan_with(Some(&[])).1), 3 * keys, "{}", m.name);
    }
}

#[test]
fn what_each_model_is_sent() {
    // One that begins, then 16 lights in each.
    let sent = numbered("HyperX Alloy Origins");
    assert_eq!((sent.len(), sent[0][..11].to_vec()), (10, vec![0, 4, 0xf2, 0, 0, 0, 0, 0, 0, 9, 0]));
    assert!(sent.iter().all(|m| m.len() == 65 && m[0] == 0) && named("HyperX Alloy Origins").plan().1.iter().all(|m| m.kind == Kind::Feature));
    assert_eq!(sent[1][1..9], [0x81, 0, 100, 200, 0x81, 1, 100, 200]); // Escape, Backquote
    assert_eq!(sent[2][29..33], [0x81, 0, 0, 0]); // 23 is no light
    assert_eq!(sent[8][49..61], [0x81, 0, 0, 0, 0x81, 125, 100, 200, 0, 0, 0, 0]); // NumpadEnter is the last
    assert_eq!(sent[9][..9], [0, 0x81, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!((numbered("HyperX Alloy Origins 60").len(), numbered("HyperX Alloy Origins 60")[0][9], numbered("HyperX Alloy Elite 2").len(), numbered("HyperX Alloy Elite 2")[0][9]), (6, 5, 10, 0));

    // Greens, reds and blues in one long row.
    let sent = numbered("HyperX Alloy Origins Core");
    assert_eq!(sent.iter().map(|m| m[..5].to_vec()).collect::<Vec<_>>(), (0..7).map(|n| vec![0, 0xa2, n, 0, if n < 6 { 60 } else { 20 }]).collect::<Vec<_>>());
    let row: Vec<u8> = sent.iter().flat_map(|m| m[5..5 + m[4] as usize].to_vec()).collect();
    assert_eq!((row.len(), [row[5], row[21], row[37]], [row[8], row[24], row[40]]), (380, [100, 5, 200], [100, 6, 200]));
    assert_eq!([row[48 * 7 + 8 + 2], row[48 * 7 + 8 + 18], row[48 * 7 + 8 + 34]], [100, 92, 200]); // ArrowRight
    assert_eq!([row[48 * 3 + 8 + 2], row[48 * 3 + 8 + 18]], [0, 0]); // 44 is no light

    // 20 lights in each.
    let sent = numbered("HyperX Origins 2 65");
    assert_eq!((sent.len(), sent[0][..4].to_vec(), sent[2][..8].to_vec()), (5, vec![0x44, 1, 4, 0], vec![0x44, 2, 1, 0, 20, 100, 200, 21]));
    assert_eq!((sent[4][4 + 13 * 3..4 + 14 * 3].to_vec(), sent[4][4 + 14 * 3..].iter().all(|b| *b == 0)), (vec![73, 100, 200], true));
    assert_eq!(numbered("HyperX Eve 1800").len(), 2);

    // One for each colour.
    let sent = numbered("HyperX Alloy FPS RGB");
    assert_eq!(sent.iter().map(|m| (m.len(), m[..4].to_vec())).collect::<Vec<_>>(), (1..4).map(|n| (264, vec![7, 0x16, n, 0xa0])).collect::<Vec<_>>());
    assert_eq!((sent[0][8], sent[0][9], sent[0][0x95], sent[1][0x95], sent[2][0x95], sent[0][0x1f]), (0, 1, 105, 100, 200, 0));
    let sent = numbered("HyperX Alloy Elite RGB");
    assert_eq!((sent.len(), sent[3][..4].to_vec(), sent[3][0x08], sent[3][0x29], sent[3][0x39], sent[3][0x12]), (4, vec![7, 0x16, 4, 0xa0], 106, 100, 200, 127));
    assert_eq!(sent[3].iter().filter(|b| **b == 200).count(), 22); // no two lights on one spot
}

#[test]
fn who_drives_a_hyperx() {
    let (connected, coming) = (true, true);
    assert!(hyperx::ours(false, connected, coming, 10_000) && hyperx::ours(false, !connected, coming, 60_000) && hyperx::ours(true, !connected, !coming, 8_000));
    assert!(!hyperx::ours(true, connected, !coming, 1_000_000), "another OpenRGB has it");
    assert!(!hyperx::ours(false, connected, coming, 5_000) && !hyperx::ours(false, !connected, coming, 59_000) && !hyperx::ours(false, !connected, !coming, 7_000), "too early to know");
    assert!(!crate::devices::is_ours(Some("keyboard"), "HyperX Alloy Origins", r"HID: \\?\hid#vid_0951&pid_16e5&mi_03"), "what another OpenRGB has, it keeps");
    assert!(hyperx::at(r"HID: \\?\HID#VID_03F0&PID_0591&MI_03") && !hyperx::at(r"HID: \\?\hid#vid_046d&pid_c33f&mi_01"));
    assert!(hyperx::model(0x0951, 0x16e5).is_some() && hyperx::model(0x046d, 0xc33f).is_none());
}

#[test]
fn openrgb_is_told_to_leave_them() {
    let may = hyperx::in_openrgb();
    assert!(may.len() == 2 * MODELS.len() && may.contains(&("HyperX Alloy Origins (HP)".into(), false)));
    let old = json!({ "Detectors": { "detectors": { "Corsair K70": true, "HyperX Alloy Origins": true }, "hid_safe_mode": true }, "Server": { "default_port": 6742 } });
    let new = allowed(old, &may);
    assert_eq!((&new["Detectors"]["detectors"]["HyperX Alloy Origins"], &new["Detectors"]["detectors"]["Corsair K70"]), (&json!(false), &json!(true)));
    assert_eq!((&new["Detectors"]["hid_safe_mode"], &new["Server"]["default_port"]), (&json!(true), &json!(6742)));
    for broken in [json!(null), json!([1]), json!({ "Detectors": 4 }), json!({ "Detectors": { "detectors": [] } })] { assert_eq!(allowed(broken, &may)["Detectors"]["detectors"]["HyperX Alloy Origins Core"], false); }

    // In a folder of its own, and what OpenRGB adds there stays.
    let root = std::env::temp_dir().join(format!("kbsetup-hyperx-{}", std::process::id()));
    let program = Program::new(&root, &json!({}));
    let file = program.settings(&may).unwrap().join("OpenRGB.json");
    let read = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&file).unwrap()).unwrap();
    assert!(file.starts_with(root.join("openrgb")) && read()["Detectors"]["detectors"]["HyperX Alloy Origins"] == false);
    let mut more = read();
    more["Server"]["test"] = 5.into();
    std::fs::write(&file, more.to_string()).unwrap();
    program.settings(&[("HyperX Alloy Origins".into(), true)]).unwrap();
    assert!(read()["Server"]["test"] == 5 && read()["Detectors"]["detectors"]["HyperX Alloy Origins"] == true);
    assert!(!program.coming(), "there is no OpenRGB in it");
    std::fs::remove_dir_all(&root).unwrap();
}

/// What its maker's program sends when it repeats the same colours for as long as it is open: a round of messages every 20 ms, one
/// millisecond apart. Each step is cut off in the middle of a round, and the colour changes in the middle of one too.
fn repeated(model: &Model) -> (Vec<Sent>, Vec<u64>) {
    let (places, messages) = model.plan();
    let (mut sent, mut marks) = (Vec::new(), vec![1003]);
    for step in 0..4u64 { marks.push(1003 + (step + 1) * 2000 + step * 3); }
    for round in 0..500u64 {
        for (n, m) in messages.iter().enumerate() {
            let at = 1000 + round * 20 + n as u64;
            let colour = COLOURS[marks.iter().filter(|m| **m + 700 <= at).count().clamp(1, 4) - 1];
            sent.push(Sent { at, device: (1, 5), kind: m.kind, bytes: build(m, &vec![colour; places.len()], 0, 255) });
        }
    }
    (sent, marks)
}

#[test]
fn the_helper_learns_a_keyboard_that_is_sent_colours_all_the_time() {
    for model in MODELS {
        let (sent, marks) = repeated(model);
        let (_, learned) = learn::find(&sent, &marks, &|s| learn::learn_colour(s).map(|(m, _)| m)).unwrap_or_else(|e| panic!("{}: {e}", model.name));
        // From its first message, and with any colour just what the keyboard wants.
        let wanted = model.plan().1;
        assert_eq!(learned.len(), wanted.len(), "{}", model.name);
        for (l, w) in learned.iter().zip(&wanted) { assert_eq!(build(l, &[[160, 0, 255]; 200], 0, 255), build(w, &[[160, 0, 255]; 200], 0, 255), "{}", model.name); }
        assert_eq!(learn::again(&sent, (1, 5), &marks), Some(20), "{}", model.name);
        // What is sent once is learned as it is, also when the messages for two rows of keys are the same.
        let once: Vec<Sent> = (0..4).flat_map(|step| wanted.iter().enumerate().map(move |(n, m)| Sent { at: 2000 + step * 2000 + n as u64, device: (1, 5), kind: m.kind, bytes: build(m, &[COLOURS[step as usize]; 200], 0, 255) })).collect();
        let (_, learned) = learn::find(&once, &[1000, 3000, 5000, 7000, 9000], &|s| learn::learn_colour(s).map(|(m, _)| m)).unwrap_or_else(|e| panic!("{}: {e}", model.name));
        assert_eq!((learned.len(), learn::again(&once, (1, 5), &[1000, 3000, 5000, 7000, 9000])), (wanted.len(), None), "{}", model.name);
    }
}

#[test]
fn only_the_chosen_keyboard_is_learned() {
    let s = |device| Sent { at: 1, device, kind: Kind::Output, bytes: vec![1] };
    let ids = [((1, 5), (0x0951, 0x16e6)), ((1, 6), (0x0951, 0x16e4)), ((2, 5), (0x046d, 0xc33f))];
    let mut sent = vec![s((1, 5)), s((1, 6)), s((2, 5))];
    learn::only(&mut sent, &ids, (0x0951, 0x16e6)).unwrap();
    assert_eq!(sent, [s((1, 5))]);
    assert!(learn::only(&mut sent, &ids, (0x0951, 0x16e4)).unwrap_err().contains("Nothing was sent"));
    assert!(learn::only(&mut vec![s((1, 5))], &ids, (0x0951, 0x16e5)).unwrap_err().contains("does not have this keyboard"));
    assert!(!learn::busy_with("dev-095116e6"));
}

/// Four steps of eight seconds in which the program sends a frame every `period` ms. In each step the last one is cut off on its way.
fn now_and_then(model: &Model, period: u64) -> (Vec<Sent>, Vec<u64>) {
    let (places, messages) = model.plan();
    let mut sent = Vec::new();
    for step in 0..4u64 {
        let end = 9001 + step * 8000;
        for round in (0..6000 / period).rev() {
            for (n, m) in messages.iter().enumerate() { sent.push(Sent { at: end - round * period + n as u64 * 3, device: (1, 5), kind: m.kind, bytes: build(m, &vec![COLOURS[step as usize]; places.len()], 0, 255) }); }
        }
        sent.retain(|s| s.at < end + 2 || s.at >= end + 8000);
    }
    (sent, vec![1003, 9003, 17003, 25003, 33003])
}

#[test]
fn the_helper_sees_colours_that_are_sent_now_and_then() {
    for model in MODELS {
        for period in [450, 500, 1000, 2000] {
            let (sent, marks) = now_and_then(model, period);
            let (_, learned) = learn::find(&sent, &marks, &|s| learn::learn_colour(s).map(|(m, _)| m)).unwrap_or_else(|e| panic!("{} every {period} ms: {e}", model.name));
            assert_eq!((learned.len(), learn::again(&sent, (1, 5), &marks)), (model.plan().1.len(), Some(period)), "{}", model.name);
        }
        // Whatever was seen, the keyboard gets its colours as often as from our own driver.
        for (vid, pid) in model.ids {
            let file = |vid: u16, again: u64| crate::devfile::File::from_json(&json!({ "format": 1, "name": "a", "kind": "keyboard", "vid": format!("{vid:04x}"), "pid": format!("{pid:04x}"), "again": again, "colour": ["output: {rgb:0}"] })).unwrap().resend();
            assert_eq!((file(*vid, 3000), file(*vid, 50), file(0x1234, 3000)), (model.again, 50, 3000), "{}", model.name);
        }
    }
}

#[test]
fn the_helper_says_what_was_wrong() {
    let s = |at: u64, device: u16, bytes: &[u8]| Sent { at, device: (1, device), kind: Kind::Output, bytes: bytes.to_vec() };
    let learn = |sent: &[Sent]| learn::find(sent, &[1000, 3000, 5000, 7000, 9000], &|s| learn::learn_colour(s).map(|(m, _)| m)).unwrap_err();
    let steps = |device: u16, lengths: [usize; 4]| -> Vec<Sent> { lengths.iter().enumerate().flat_map(|(step, n)| (0..*n).map(move |i| (step, i))).map(|(step, i)| s(2000 + step as u64 * 2000 + i as u64, device, &[i as u8, step as u8 * 7])).collect() };
    assert!(learn(&[]).starts_with("Nothing was sent") && learn(&steps(5, [2, 2, 0, 2])).starts_with("Nothing was sent"));
    assert!(learn(&steps(5, [2, 2, 2, 3])).starts_with("Something was sent in every step"));
    // What is known about one device is not hidden by another, in either order.
    for (a, b) in [(4, 6), (6, 4)] { assert!(learn(&[steps(a, [2; 4]), steps(b, [2, 2, 2, 3])].concat()).starts_with("A byte changed")); }
}
