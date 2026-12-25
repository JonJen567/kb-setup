//! Device files and the learn helper, with recordings made up here in the format USBPcap writes.
use crate::devfile::{self, build, parse_message, write_message, File, Kind, Message, Part};
use crate::learn::{self, Sent, COLOURS};
use serde_json::json;

/// A USBPcap file. Each packet: time in ms, bus address, transfer type, endpoint, stage (control only), to the device, data.
fn pcap(packets: &[(u64, u16, u8, u8, u8, bool, Vec<u8>, u64)]) -> Vec<u8> {
    let mut f = vec![0xd4, 0xc3, 0xb2, 0xa1, 2, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 249, 0, 0, 0];
    for (at, device, transfer, endpoint, stage, to_device, data, irp) in packets {
        let header = if *transfer == 2 { 28 } else { 27 };
        let mut pk = vec![0u8; header];
        pk[0..2].copy_from_slice(&(header as u16).to_le_bytes());
        pk[2..10].copy_from_slice(&irp.to_le_bytes());
        pk[16] = if *to_device { 0 } else { 1 };
        pk[17..19].copy_from_slice(&1u16.to_le_bytes());
        pk[19..21].copy_from_slice(&device.to_le_bytes());
        pk[21] = *endpoint;
        pk[22] = *transfer;
        pk[23..27].copy_from_slice(&(data.len() as u32).to_le_bytes());
        if *transfer == 2 { pk[27] = *stage; }
        pk.extend(data);
        f.extend(((at / 1000) as u32).to_le_bytes());
        f.extend((((at % 1000) * 1000) as u32).to_le_bytes());
        f.extend((pk.len() as u32).to_le_bytes());
        f.extend((pk.len() as u32).to_le_bytes());
        f.extend(pk);
    }
    f
}
/// A feature report by SET_REPORT: setup, then the data in a stage of its own.
fn feature(at: u64, device: u16, id: u8, data: &[u8], irp: u64) -> Vec<(u64, u16, u8, u8, u8, bool, Vec<u8>, u64)> {
    let setup = vec![0x21, 0x09, id, 3, 1, 0, data.len() as u8, 0];
    vec![(at, device, 2, 0, 0, true, setup, irp), (at, device, 2, 0, 1, true, data.to_vec(), irp)]
}
/// The device descriptor, as USBPcap puts in for what was already connected.
fn descriptor(device: u16, vid: u16, pid: u16) -> Vec<(u64, u16, u8, u8, u8, bool, Vec<u8>, u64)> {
    let mut d = vec![18, 1, 0, 2, 0, 0, 0, 64];
    d.extend(vid.to_le_bytes());
    d.extend(pid.to_le_bytes());
    d.extend([0, 1, 1, 2, 0, 1]);
    vec![(0, device, 2, 0x80, 0, true, vec![0x80, 6, 0, 1, 0, 0, 18, 0], 99), (1, device, 2, 0x80, 3, false, d, 99)]
}

#[test]
fn messages_read_and_write_the_same() {
    let m = parse_message("feature: 07 0a {rgb:0-2} 00*6 {grb:3} {dpi:50} {dpi:50:hi} {sum:1}").unwrap();
    assert_eq!(m.parts.len(), 2 + 9 + 6 + 3 + 3);
    assert_eq!(m.parts[2], Part::Red(0));
    assert_eq!(m.parts[17], Part::Green(3));
    assert_eq!(write_message(&m), "feature: 07 0a {rgb:0-2} 00*6 {grb:3} {dpi:50} {dpi:50:hi} {sum:1}");
    let planar = parse_message("output: 01 {r:0-3} {g:0-3} {b:0-3}").unwrap();
    assert_eq!(write_message(&planar), "output: 01 {r:0-3} {g:0-3} {b:0-3}");
    assert!(parse_message("feature: 07 zz").is_err());
    assert!(parse_message("{rgb:0-1}").is_err());
    assert!(parse_message("feature: {rgb:5-1}").is_err());
}

#[test]
fn messages_are_built_with_colours_dpi_and_checksums() {
    let m = parse_message("feature: 07 {rgb:0-1} {sum:0} {neg:1} {xor:1}").unwrap();
    let b = build(&m, &[[10, 20, 30], [1, 2, 3]], 0, 255);
    assert_eq!(&b[..7], &[7, 10, 20, 30, 1, 2, 3]);
    assert_eq!(b[7], 7 + 10 + 20 + 30 + 1 + 2 + 3);
    let sum: u8 = b[1..8].iter().fold(0u8, |s, x| s.wrapping_add(*x));
    assert_eq!(b[8], 0u8.wrapping_sub(sum));
    let scaled = build(&parse_message("output: {rgb:0}").unwrap(), &[[255, 128, 0]], 0, 100);
    assert_eq!(scaled, vec![100, 50, 0]);
    let dpi = build(&parse_message("output: 05 {dpi:50} {dpi:50:hi} {dpi} {dpi::hi}").unwrap(), &[], 16000, 255);
    assert_eq!(dpi, vec![5, (320 & 0xff) as u8, 1, (16000 & 0xff) as u8, (16000 >> 8) as u8]);
}

#[test]
fn files_are_read_and_written() {
    let v = json!({ "format": 1, "name": "Test keyboard", "kind": "keyboard", "vid": "258a", "pid": "0049", "usage_page": "ff00",
        "colour": ["feature: 06 {rgb:0-2} 00*4"], "keys": ["Escape", null, "KeyG"], "stored": true,
        "dpi": { "messages": ["output: 05 {dpi:50}"], "min": 400, "max": 12000, "step": 50 } });
    let f = File::from_json(&v).unwrap();
    assert_eq!((f.vid, f.pid, f.usage_page, f.lights(), f.stored), (0x258a, 0x49, Some(0xff00), 3, true));
    assert_eq!(File::from_json(&f.to_json()).unwrap(), f);
    let places = f.places();
    assert!(places[0] < places[2] && places[1] == 0.35, "{places:?}");
    // How soon the same colours come again: only said when it is not the usual, and never so soon that nothing else gets through.
    assert!(f.again == devfile::AGAIN && f.to_json()["again"].is_null());
    let mut often = v.clone();
    (often["again"], often["stored"]) = (json!(60), json!(false));
    let often = File::from_json(&often).unwrap();
    assert_eq!((devfile::FileDevice::info(&often).keep_alive, File::from_json(&often.to_json()).unwrap()), (60, often.clone()));
    for (said, is) in [(0, devfile::SOONEST), (u64::MAX, devfile::AGAIN)] { let mut v = v.clone(); v["again"] = said.into(); assert_eq!(File::from_json(&v).unwrap().again, is); }
    assert_eq!(f.id(), "dev-258a0049");
    assert!(File::from_json(&json!({ "format": 2, "name": "x", "vid": 1, "pid": 1 })).is_err());
    assert!(File::from_json(&json!({ "format": 1, "name": "x", "vid": 1, "pid": 1 })).is_err(), "no messages");
}

#[test]
fn keys_have_their_places() {
    use crate::devices::{key_place, key_usage};
    assert_eq!(key_usage("KeyA"), Some(4));
    assert_eq!(key_usage("Digit0"), Some(39));
    assert_eq!(key_usage("F12"), Some(69));
    assert_eq!(key_usage("Numpad5"), Some(93));
    assert_eq!(key_usage("ShiftLeft"), Some(225));
    assert_eq!(key_usage("Nothing"), None);
    let (esc, g, enter, numpad) = (key_place("Escape").unwrap(), key_place("KeyG").unwrap(), key_place("Enter").unwrap(), key_place("Numpad6").unwrap());
    assert!(esc < g && g < enter && enter < numpad && numpad <= 0.6 && esc >= 0.1, "{esc} {g} {enter} {numpad}");
    assert!(key_place("ControlLeft").is_some());
}

#[test]
fn a_device_that_wears_only_gets_settled_colours() {
    let (mut sent, mut settling) = (None, None);
    let red = vec![[255u8, 0, 0]];
    assert!(!devfile::settled(&sent, &mut settling, &red, 0));
    assert!(!devfile::settled(&sent, &mut settling, &red, 4000));
    assert!(devfile::settled(&sent, &mut settling, &red, 5000));
    sent = Some(red.clone());
    assert!(!devfile::settled(&sent, &mut settling, &[[254, 1, 0]], 20000), "looks the same");
    // A moving effect: a new colour every frame never settles.
    for t in 0..100u64 { assert!(!devfile::settled(&sent, &mut settling, &[[(t * 20 % 256) as u8, 0, 0]], 30000 + t * 50)); }
}

/// What a maker's program sends for one colour: a header, the colours for 20 keys in two messages, and a checksum.
fn keyboard_frame(c: [u8; 3]) -> Vec<Vec<u8>> {
    let mut out = vec![vec![0x07, 0x01, 0x00, 0x00]];
    for part in 0..2u8 {
        let mut m = vec![0x07, 0x02, part];
        for _ in 0..10 { m.extend(c); }
        m.push(0x00); // a light that is not there
        let sum = m[1..].iter().fold(0u8, |s, x| s.wrapping_add(*x));
        m.push(sum);
        out.push(m);
    }
    out.push(vec![0x07, 0x03, 0x00, 0x00]);
    out
}

fn recording(frame: &dyn Fn(usize) -> Vec<Vec<u8>>, steps: usize) -> (Vec<u8>, Vec<u64>) {
    let mut packets = descriptor(5, 0x258a, 0x0049);
    packets.extend(descriptor(6, 0x046d, 0xc077));
    let mut marks = vec![1000];
    let mut irp = 1;
    for s in 0..steps {
        let base = 2000 + s as u64 * 3000;
        // A mouse moves all the time, and the program sends something in between as well.
        for t in 0..20 { packets.push((base + t * 100, 6, 1, 0x81, 0, false, vec![0, 1, 0, 0], 0)); }
        for (k, m) in keyboard_frame([9, 9, 9]).iter().enumerate() { packets.extend(feature(base + k as u64, 5, 7, m, irp)); irp += 1; }
        for (k, m) in frame(s).iter().enumerate() { packets.extend(feature(base + 1000 + k as u64 * 2, 5, 7, m, irp)); irp += 1; }
        marks.push(base + 2500);
    }
    packets.sort_by_key(|p| p.0);
    (pcap(&packets), marks)
}

#[test]
fn the_helper_learns_lights_with_a_checksum() {
    let (file, marks) = recording(&|s| keyboard_frame(COLOURS[s]), 4);
    let mut ids = Vec::new();
    let sent = learn::read_pcap(&file, &mut ids);
    assert!(ids.contains(&((1, 5), (0x258a, 0x0049))), "{ids:?}");
    assert!(sent.iter().all(|s| s.kind == Kind::Feature && s.device == (1, 5)), "the mouse sends nothing to itself");
    let (device, messages) = learn::find(&sent, &marks, &|s| learn::learn_colour(s).map(|(m, _)| m)).unwrap();
    assert_eq!(device, (1, 5));
    assert_eq!(messages.len(), 4);
    assert_eq!(write_message(&messages[1]), "feature: 07 02 00 {rgb:0-9} 00 {sum:1}");
    assert_eq!(write_message(&messages[2]), "feature: 07 02 01 {rgb:10-19} 00 {sum:1}");
    assert_eq!(learn::changing(&messages).len(), 2);
    // What it learned makes what the program would send for any colour.
    let purple = keyboard_frame([160, 0, 255]);
    for (m, want) in messages.iter().zip(&purple) { assert_eq!(&build(m, &[[160, 0, 255]; 20], 0, 255), want); }
}

#[test]
fn the_helper_learns_all_reds_then_greens_then_blues() {
    let frame = |s: usize| { let c = COLOURS[s]; let mut m = vec![0x09]; for k in 0..3 { m.extend([c[k]; 5]); } vec![m] };
    let (file, marks) = recording(&frame, 4);
    let sent = learn::read_pcap(&file, &mut Vec::new());
    let (_, messages) = learn::find(&sent, &marks, &|s| learn::learn_colour(s).map(|(m, _)| m)).unwrap();
    assert_eq!(write_message(&messages[0]), "feature: 09 {r:0-4} {g:0-4} {b:0-4}");
}

#[test]
fn the_helper_refuses_what_it_cannot_explain() {
    // A byte that counts up each time cannot be learned, and is not guessed.
    let frame = |s: usize| { let c = COLOURS[s]; vec![vec![0x09, c[0], c[1], c[2], s as u8 * 7 + 3, 0x11]] };
    let (file, marks) = recording(&frame, 4);
    let sent = learn::read_pcap(&file, &mut Vec::new());
    assert!(learn::find(&sent, &marks, &|s| learn::learn_colour(s).map(|(m, _)| m)).is_err());
}

#[test]
fn the_helper_learns_dpi() {
    let dpis = [400i64, 12000, 1600];
    let frame = |s: usize| { let v = (dpis[s] / 50) as u16; vec![vec![0x05, 0x01, v as u8, (v >> 8) as u8, 0x00, 0x03]] };
    let (file, marks) = recording(&frame, 3);
    let sent = learn::read_pcap(&file, &mut Vec::new());
    let (_, messages) = learn::find(&sent, &marks, &|s| learn::learn_dpi(s, &dpis)).unwrap();
    // 12000 / 50 fits in one byte, so the high byte stays 0 within the range the mouse has.
    assert_eq!(write_message(&messages[0]), "feature: 05 01 {dpi:50} 00 00 03");
}

#[test]
fn only_the_last_frame_counts() {
    let s = |at: u64, b: u8| Sent { at, device: (1, 1), kind: Kind::Output, bytes: vec![b, 1] };
    let early = [s(0, 1), s(10, 2)];
    let stream: Vec<Sent> = early.iter().cloned().chain([s(2000, 3), s(2010, 4), s(2030, 3), s(2040, 4), s(2060, 3), s(2070, 4)]).collect();
    let refs: Vec<&Sent> = stream.iter().collect();
    let (last, again) = learn::last_frame(&refs);
    assert_eq!(again, None, "only for a moment");
    assert_eq!(last.iter().map(|m| m.bytes[0]).collect::<Vec<_>>(), vec![3, 4]);
}

#[test]
fn a_report_without_id_gets_a_zero_in_front() {
    let mut packets = vec![(10, 3, 2, 0, 0, true, vec![0x21, 0x09, 0, 2, 0, 0, 3, 0, 0xaa, 0xbb, 0xcc], 1)]; // setup and data in one
    packets.push((20, 3, 1, 0x02, 0, true, vec![0x04, 0x05], 0)); // an interrupt transfer out
    let sent = learn::read_pcap(&pcap(&packets), &mut Vec::new());
    assert_eq!(sent[0], Sent { at: 10, device: (1, 3), kind: Kind::Output, bytes: vec![0, 0xaa, 0xbb, 0xcc] });
    assert_eq!(sent[1].bytes, vec![4, 5]);
    assert!(learn::read_pcap(b"not a recording at all, just some words", &mut Vec::new()).is_empty());
}

#[test]
fn the_shared_list_must_be_signed() {
    assert_eq!(devfile::shared_place("https://github.com/someone/kb-setup/releases/latest/download/").as_deref(), Some("https://raw.githubusercontent.com/someone/kb-setup/main/devices/"));
    assert_eq!(devfile::shared_place(""), None);
    let unsigned = br#"{"signed": "{\"devices\": [{\"vid\": \"258a\"}]}", "signature": "AAAA"}"#;
    assert!(devfile::read_list(unsigned, crate::update::KEY).is_err());
    assert!(devfile::read_list(b"[]", crate::update::KEY).is_err());
}

#[test]
fn an_unused_message_kind_is_kept() {
    let m = Message { kind: Kind::Output, parts: vec![Part::Byte(1), Part::Blue(0), Part::Green(0), Part::Red(0)] };
    assert_eq!(write_message(&m), "output: 01 {bgr:0}");
    assert_eq!(parse_message(&write_message(&m)).unwrap(), m);
}

#[test]
fn a_file_cannot_use_up_the_memory() {
    for bad in ["output: {r:4096}", "output: {rgb:18446744073709551615}", "output: {r:5-18446744073709551615}", "output: 00*4096 00", "output: 00*99999999999"] { assert!(parse_message(bad).is_err(), "{bad}"); }
    assert!(parse_message(&format!("output: {}", "00*4096 ".repeat(100_000))).is_err());
    assert_eq!(parse_message("output: {r:4095}").unwrap().parts.len(), 1);
    let with = |n: usize| File::from_json(&json!({ "format": 1, "name": "x", "vid": 1, "pid": 1, "colour": vec!["output: {rgb:0}"; n] }));
    assert!(with(200).is_ok() && with(201).is_err());
    let with = |n: usize| File::from_json(&json!({ "format": 1, "name": "x", "vid": 1, "pid": 1, "dpi": { "messages": vec!["output: {dpi}"; n], "min": 100, "max": 200 } }));
    assert!(with(200).is_ok() && with(201).is_err());
}

#[test]
fn a_file_cannot_call_itself_checked() {
    let folder = std::env::temp_dir().join(format!("kbsetup-test-checked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let one = File::from_json(&json!({ "format": 1, "name": "One", "vid": "1234", "pid": "0001", "colour": ["output: {rgb:0}"] })).unwrap();
    let two = File { pid: 2, ..one.clone() };
    devfile::write(&folder, &one, true).unwrap();
    devfile::write(&folder, &two, false).unwrap();
    let mut boasting = File { pid: 3, ..one.clone() }.to_json();
    (boasting["checked"], boasting["own"]) = (true.into(), true.into());
    std::fs::write(folder.join("1234-0003.json"), boasting.to_string()).unwrap();
    // Nor that it was made here: only the helper says so. What came from someone else stays that, also with its keys mapped.
    let made = |folder: &std::path::Path| devfile::load(folder).0.iter().map(|f| f.own).collect::<Vec<_>>();
    assert_eq!(made(&folder), [false, false, false]);
    devfile::write(&folder, &File { own: true, ..two.clone() }, false).unwrap();
    assert_eq!(made(&folder), [false, true, false]);
    devfile::write(&folder, &devfile::load(&folder).0[1], false).unwrap();
    assert_eq!(made(&folder), [false, true, false]);
    let said = |folder: &std::path::Path| devfile::load(folder).0.iter().map(|f| f.checked).collect::<Vec<_>>();
    assert_eq!(said(&folder), [true, false, false]);
    // Taken away and brought back it is still the checked one. Changed by hand it is not, and nor is the same file learned again.
    std::fs::create_dir_all(folder.join("removed")).unwrap();
    std::fs::rename(folder.join("1234-0001.json"), folder.join("removed/1234-0001.json")).unwrap();
    std::fs::rename(folder.join("removed/1234-0001.json"), folder.join("1234-0001.json")).unwrap();
    assert_eq!(said(&folder), [true, false, false]);
    devfile::write(&folder, &one, false).unwrap();
    assert_eq!(said(&folder), [false, false, false]);
    devfile::write(&folder, &one, true).unwrap();
    let words = std::fs::read_to_string(folder.join("1234-0001.json")).unwrap();
    std::fs::write(folder.join("1234-0001.json"), words.replace("One", "Two")).unwrap();
    assert_eq!(said(&folder), [false, false, false]);
    // One that is much too large is not even read.
    std::fs::write(folder.join("1234-0004.json"), boasting.to_string() + &" ".repeat(1_000_000)).unwrap();
    let (files, bad) = devfile::load(&folder);
    assert!(files.len() == 3 && bad.len() == 1 && bad[0].contains("too large"), "{bad:?}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_recording_cut_short_is_no_trouble() {
    // A control transfer that claims a longer header than there are bytes.
    let mut packet = vec![0u8; 27];
    packet[0] = 28;
    packet[22] = 2;
    let mut file = [0xa1b2c3d4u32.to_le_bytes().to_vec(), vec![0; 16], 249u32.to_le_bytes().to_vec(), vec![0; 8]].concat();
    for _ in 0..2 { file.extend((packet.len() as u32).to_le_bytes()); }
    file.extend(&packet);
    for size in 0..=file.len() { assert!(learn::read_pcap(&file[..size], &mut Vec::new()).is_empty()); }
}

#[test]
fn nothing_can_be_slipped_into_what_runs_as_administrator() {
    let sid = crate::win::my_sid().unwrap();
    assert!(sid.starts_with("S-1-5-") && sid.len() < 190 && sid[1..].chars().all(|c| c.is_ascii_digit() || c == '-'), "{sid}");
    let system = crate::win::system_folder().unwrap();
    let script = learn::recording(&system, "C:\\Program Files\\USBPcap\\USBPcapCMD.exe", &format!("C:\\Users\\{}\\AppData\\Local\\Temp\\KB.Setup learning 0123456789abcdef", "x".repeat(60)), "C:\\Program Files\\KB.Setup recording 0123456789abcdef", &sid);
    let line = learn::cmd_arguments(&system, &script);
    assert!(line.len() < 7000, "{}", line.len()); // cmd.exe takes 8191
    assert_eq!(line.matches('%').count(), 1, "between two of them a variable of another program could be put in");
    // No .NET program, which the person's registry can steer, and no second cmd.exe, which reads the person's own settings: not through a pipe either.
    assert!(!script.to_lowercase().contains("powershell") && !script.contains(['|', '\'', '`', '\n']), "{script}");
    // Windows' programs by their full path. What else is called is part of cmd.exe itself.
    for name in ["icacls", "findstr", "ping", "taskkill"] { assert_eq!(script.matches(name).count(), script.matches(&format!("\"{system}\\{name}.exe\"")).count(), "{name}"); }
    assert_eq!(script.matches(".exe").count(), script.matches(".exe\"").count());
}

/// Where Windows and its programs are is set again, whatever another program has said.
#[test]
fn settings_of_other_programs_do_not_reach_what_runs_as_administrator() {
    use std::os::windows::process::CommandExt;
    let system = crate::win::system_folder().unwrap();
    let windows = system.rsplit_once('\\').unwrap().0;
    let right = [("ComSpec", format!("{system}\\cmd.exe")), ("PATH", system.clone()), ("PATHEXT", ".COM;.EXE".into()), ("SystemDrive", windows[..2].into()), ("SystemRoot", windows.into()), ("windir", windows.into())];
    let mut cmd = std::process::Command::new(format!("{system}\\cmd.exe"));
    cmd.raw_arg(learn::cmd_arguments(&system, "set")).creation_flags(0x0800_0000).env("UNTOUCHED", "here");
    for (name, _) in &right { cmd.env(name, "C:\\not there"); }
    let said = String::from_utf8_lossy(&cmd.output().unwrap().stdout).to_string();
    for (name, value) in &right { assert!(said.lines().any(|l| l.split_once('=').is_some_and(|(n, v)| n.eq_ignore_ascii_case(name) && v == value)), "{name}: {said}"); }
    assert!(said.contains("UNTOUCHED=here") && !said.contains("not there"), "{said}");
}

/// The folder for the recording is made where this person cannot write from the first moment.
#[test]
fn only_administrators_write_where_the_recording_is_made() {
    let folder = crate::win::known_folder("ProgramFiles").unwrap();
    assert!(std::fs::create_dir(folder.join("KB.Setup test")).is_err() || { std::fs::remove_dir(folder.join("KB.Setup test")).unwrap(); true }, "a run as administrator is the only one that may");
}

#[test]
fn asking_for_a_device_works_with_and_without_a_name() {
    let one = devfile::ask_page("K70 <b>&title=x", "1b1c", "1b7c");
    assert!(one.contains("/issues/new?title=Support%20for%20K70%20btitlex%20%281b1c%3A1b7c%29&body="), "{one}");
    let none = devfile::ask_page("", "", "");
    assert!(none.contains("/issues/new?title=Support%20for%3A%20&body="), "{none}");
    assert_eq!(none.matches('&').count(), 1);
}

/// The whole recording, but without administrator rights: with a stand-in for USBPcap, and this person in the place of the administrators.
#[test]
fn the_recording_starts_stops_and_clears_up() {
    use std::os::windows::process::CommandExt;
    let there = std::env::temp_dir().join(format!("kbsetup-test-recording-{} it's (a) & b^c!", std::process::id()));
    let (watch, folder) = (there.join("watch"), there.join("the recording"));
    std::fs::create_dir_all(&watch).unwrap();
    std::fs::write(watch.join("go"), "").unwrap();
    let system = crate::win::system_folder().unwrap();
    // A program that says it has two hubs, writes down how it was started, and goes on until it is ended.
    let name = format!("kbsetup-stand-in-{}.exe", std::process::id()); // ended by its name, so it must be nobody else's
    let (stand_in, source) = (there.join(&name), there.join("a.cs"));
    std::fs::write(&source, r#"class A { static void Main(string[] a) {
        if (a[0] == "--extcap-interfaces") { System.Console.Write("extcap {version=1.5.4.0}{help=x}\r\ninterface {value=\\\\.\\USBPcap1}{display=USBPcap1}\r\ninterface {value=\\\\.\\USBPcap12}{display=USBPcap12}\r\n"); return; }
        System.IO.File.WriteAllText(a[3], string.Join(" ", a)); System.Threading.Thread.Sleep(60000); } }"#).unwrap();
    let compiler = format!("{}\\Microsoft.NET\\Framework64\\v4.0.30319\\csc.exe", system.rsplit_once('\\').unwrap().0);
    assert!(std::process::Command::new(compiler).arg("/nologo").arg(format!("/out:{}", stand_in.display())).arg(&source).creation_flags(0x0800_0000).status().unwrap().success());
    let sid = crate::win::my_sid().unwrap();
    let script = learn::recording(&system, &stand_in.to_string_lossy(), &watch.to_string_lossy(), &folder.to_string_lossy(), &sid).replace("S-1-5-32-544", &sid);
    let mut child = std::process::Command::new(format!("{system}\\cmd.exe")).raw_arg(learn::cmd_arguments(&system, &script)).creation_flags(0x0800_0000).spawn().unwrap();
    let wait = |what: &dyn Fn() -> bool| { for _ in 0..300 { if what() { return; } crate::util::sleep(100); } panic!("waited too long: {script}"); };
    let running = || crate::win::running_programs().iter().filter(|(_, n)| *n == name).count();
    wait(&|| folder.join("started").exists() && folder.join("USBPcap1.pcap").exists() && folder.join("USBPcap12.pcap").exists());
    crate::util::sleep(300);
    assert_eq!(std::fs::read_to_string(folder.join("USBPcap12.pcap")).unwrap(), format!("-d \\\\.\\USBPcap12 -o {} -A --inject-descriptors", folder.join("USBPcap12.pcap").display()));
    assert_eq!(std::fs::read_dir(&folder).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "pcap")).count(), 2);
    assert_eq!(running(), 2);
    assert!(!folder.join("stopped").exists());
    // Only the three it was given can do anything there. Here this person stands in for the administrators.
    let may = std::process::Command::new(format!("{system}\\icacls.exe")).arg(&folder).creation_flags(0x0800_0000).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&may.stdout).matches("(OI)(CI)").count(), 2, "{}", String::from_utf8_lossy(&may.stdout));
    std::fs::remove_file(watch.join("go")).unwrap();
    wait(&|| folder.join("stopped").exists());
    assert_eq!(running(), 0);
    crate::util::sleep(1500);
    assert!(folder.exists()); // until it has been read
    std::fs::remove_dir_all(&watch).unwrap();
    wait(&|| !folder.exists());
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(&there).unwrap();
}

/// A folder that is there already is somebody else's: then nothing is recorded and nothing is taken away.
#[test]
fn a_folder_that_is_there_already_is_left_alone() {
    use std::os::windows::process::CommandExt;
    let there = std::env::temp_dir().join(format!("kbsetup-test-there-{}", std::process::id()));
    std::fs::create_dir_all(&there).unwrap();
    std::fs::write(there.join("mine"), "").unwrap();
    let system = crate::win::system_folder().unwrap();
    let script = learn::recording(&system, "C:\\not there\\a.exe", "C:\\not there", &there.to_string_lossy(), &crate::win::my_sid().unwrap());
    assert!(!std::process::Command::new(format!("{system}\\cmd.exe")).raw_arg(learn::cmd_arguments(&system, &script)).creation_flags(0x0800_0000).status().unwrap().success());
    assert_eq!(std::fs::read_dir(&there).unwrap().count(), 1);
    std::fs::remove_dir_all(&there).unwrap();
}
