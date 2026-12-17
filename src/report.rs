//! The text for "Something is wrong": what someone who helps needs to know, and nothing about who asks.
//! The upper part is written from a fixed list of facts. Texts that programs made, such as lines of the log, are cleaned first.
use serde_json::Value;

/// Settings whose words are the same for everyone. The words of all others count as private, also those of settings that come later.
const COMMON: [&str; 15] = ["brand", "kind", "type", "theme", "effect", "flow", "action", "mode", "palette", "start", "way", "shown", "when", "use", "color"];

/// Every word a person may have chosen, or that belongs to their home, from the saved settings. The longest first.
pub fn private(settings: &[&Value], also: &[String]) -> Vec<String> {
    fn gather(v: &Value, found: &mut Vec<String>) {
        match v {
            Value::String(s) => found.push(s.clone()),
            Value::Array(a) => a.iter().for_each(|v| gather(v, found)),
            Value::Object(o) => for (key, v) in o { if !COMMON.contains(&key.as_str()) { gather(v, found); } },
            _ => {}
        }
    }
    let mut found: Vec<String> = also.to_vec();
    for v in settings { gather(v, &mut found); }
    // The log has a name as JSON writes it, with its quotes and tabs written out.
    let written: Vec<String> = found.iter().filter_map(|w| serde_json::to_string(w).ok()).map(|w| w[1..w.len() - 1].to_string()).collect();
    found.extend(written);
    found.iter_mut().for_each(|w| *w = w.trim().to_string());
    found.retain(|w| !w.is_empty());
    found.sort_by_key(|w| std::cmp::Reverse(w.chars().count()));
    let mut seen = std::collections::HashSet::new();
    found.retain(|w| seen.insert(w.clone()));
    found
}

/// The text with every one of these words as "[name]", in large and small letters. Only whole words, so that a lamp called "in" leaves "Windows" alone.
fn hide(text: &str, words: &[String]) -> String {
    let same = |a: &char, b: &char| a == b || a.to_lowercase().eq(b.to_lowercase());
    let mut line: Vec<char> = text.chars().collect();
    for word in words {
        let word: Vec<char> = word.chars().collect();
        let mut at = 0;
        while at + word.len() <= line.len() {
            let end = at + word.len();
            let alone = (at == 0 || !line[at - 1].is_alphanumeric() || !word[0].is_alphanumeric()) && (end == line.len() || !line[end].is_alphanumeric() || !word[word.len() - 1].is_alphanumeric());
            if alone && line[at..end].iter().zip(&word).all(|(a, b)| same(a, b)) { line.splice(at..end, "[name]".chars()); at += 6; } else { at += 1; }
        }
    }
    line.into_iter().collect()
}

/// What a piece without spaces is when it must not be shown: an address, a link, a key.
fn token(piece: &str) -> Option<&'static str> {
    let core = piece.trim_matches(|c: char| !c.is_alphanumeric());
    let count = |c: char| piece.matches(c).count();
    if piece.contains("://") || piece.contains("www.") { return Some("[link]"); }
    if piece.contains('@') { return Some("[name]"); }
    let numbers = piece.split(|c: char| !c.is_ascii_digit() && c != '.').any(|n| { let parts: Vec<&str> = n.trim_matches('.').split('.').collect(); parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok()) });
    let hex = |c: char| c.is_ascii_hexdigit() || ":-%.[]/(),".contains(c);
    if numbers || piece.contains("::") || count(':') > 2 && piece.chars().all(hex) || count('-') == 5 && core.len() == 17 { return Some("[address at home]"); }
    let lower = core.to_lowercase();
    if [".local", ".lan", ".home", ".internal"].iter().any(|end| lower.ends_with(end) || lower.contains(&format!("{end}:"))) { return Some("[address at home]"); }
    (core.chars().count() >= 20 && core.chars().any(|c| c.is_ascii_digit())).then_some("[key]")
}

/// One line that a program made, without anything that tells who or where.
pub fn clean(line: &str, private: &[String]) -> String {
    let line = hide(line, private); // first as they are, since names can have quotes, signs and addresses in them
    // A name can be in the log from before its lamp was removed, so what stands in quotes goes whatever it is.
    let (mut open, mut rest) = (String::new(), line.as_str());
    while let Some(start) = rest.find(['"', '“']) {
        open += &rest[..start];
        open += "[name]";
        let (mut end, mut skip) = (rest.len(), false);
        let (first, close) = if rest[start..].starts_with('“') { (3, '”') } else { (1, '"') };
        for (i, c) in rest[start + first..].char_indices() {
            if skip { skip = false; } else if c == '\\' { skip = true; } else if c == close { end = start + first + i + c.len_utf8(); break; }
        }
        rest = &rest[end..];
    }
    open += rest;
    // A device file may have been named by the one who made it.
    if let (Some(at), Some(end)) = (open.find("Device file not used: "), open.rfind(".json")) { if at + 22 <= end { open.replace_range(at + 22..end, "[name]"); } }
    // Folders have names with spaces, so nothing after the start of one is kept.
    let bytes = open.as_bytes();
    let folder = (0..bytes.len()).find(|&i| bytes[i..].starts_with(b"\\\\") || i + 2 < bytes.len() && bytes[i].is_ascii_alphabetic() && bytes[i + 1] == b':' && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/' && bytes.get(i + 3) != Some(&b'/')) && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()));
    if let Some(i) = folder { open.truncate(i); open += "[folder]"; }
    let open: String = open.split_inclusive(' ').map(|piece| { let word = piece.trim_end_matches(' '); token(word).map_or(piece.to_string(), |mark| format!("{mark}{}", &piece[word.len()..])) }).collect();
    open.replace(|c: char| c.is_control(), " ")
}

/// The last whole lines of a log. The first one is left out when it is cut, since half a name would not be known.
pub fn end_of(log: &[u8], most: usize) -> String {
    if log.len() <= most { return String::from_utf8_lossy(log).into_owned(); }
    let end = &log[log.len() - most..];
    end.iter().position(|b| *b == b'\n').map_or(String::new(), |at| String::from_utf8_lossy(&end[at + 1..]).into_owned())
}

fn yes(v: &Value) -> &'static str { if v == true { "yes" } else { "no" } }

/// The whole text. `facts` is put together in app.rs; what is not asked for here by name does not come out.
pub fn write(facts: &Value, logs: &[(&str, &str)], private: &[String]) -> String {
    let mut lines: Vec<String> = Vec::new();
    let said = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(|s| format!(": {}", clean(s, private))).unwrap_or_default();
    let plain = |v: &Value| v.as_str().filter(|s| s.len() < 40 && s.chars().all(|c| c.is_ascii_alphanumeric() || " .-_()".contains(c))).unwrap_or("unknown").to_string();
    lines.push(format!("KB.Setup {} on Windows {}, language {}", plain(&facts["version"]), plain(&facts["windows"]), plain(&facts["language"])));
    let screens: Vec<String> = facts["pc"]["screens"].as_array().into_iter().flatten().map(|s| format!("{} x {}", s[0], s[1])).collect();
    lines.push(format!("{}, screens: {}", if facts["pc"]["laptop"] == true { "Laptop" } else { "Desktop PC" }, if screens.is_empty() { "none".into() } else { screens.join(", ") }));
    lines.push(String::new());
    lines.push("Devices".into());
    let mut counts = std::collections::HashMap::<String, usize>::new();
    for d in facts["devices"].as_array().into_iter().flatten() {
        let what = plain(&d["what"]);
        let nth = counts.entry(what.clone()).or_default();
        *nth += 1;
        lines.push(format!("- {what} {nth}, {}: {}{}", plain(&d["from"]), plain(&d["status"]), said(&d["detail"])));
    }
    if counts.is_empty() { lines.push("- none".into()); }
    lines.push(String::new());
    lines.push("Keyboards and mice on USB".into());
    let usb = facts["usb"].as_array().map_or(&[][..], Vec::as_slice);
    let figures = |v: &Value| match v.as_str() { Some("") => "none", Some(s) if s.chars().all(|c| c.is_ascii_hexdigit() || " .-".contains(c)) => s, _ => "unknown" }.to_string();
    for d in usb { lines.push(format!("- {} {}, version {}, parts {}, its maker's own {}, run by {}", plain(&d["kind"]), figures(&d["usb"]), figures(&d["version"]), figures(&d["parts"]), figures(&d["own"]), plain(&d["by"]))); }
    if usb.is_empty() { lines.push("- none".into()); }
    lines.push(String::new());
    lines.push("In use".into());
    let s = &facts["state"];
    lines.push(format!("- Lights on: {}, effect: {}, brightness: {} %", yes(&s["power"]), plain(&s["effect"]), s["brightness"].as_i64().unwrap_or(0)));
    lines.push(format!("- Scenes: {}, groups: {}, times in the schedule: {}", facts["scenes"], facts["groups"], facts["times"]));
    lines.push(format!("- Game mode by itself: {}, running now: {}", yes(&facts["gameMode"]), yes(&facts["gameNow"])));
    lines.push(format!("- OpenRGB here: {}, running: {}, connected: {}{}", yes(&facts["openrgb"]["installed"]), yes(&facts["openrgb"]["running"]), yes(&facts["openrgb"]["connected"]), said(&facts["openrgb"]["error"])));
    lines.push(format!("- Philips Hue paired: {}, quick: {}, lamps: {}{}", yes(&facts["hue"]["paired"]), yes(&facts["hue"]["quick"]), facts["hue"]["lamps"], said(&facts["hue"]["error"])));
    lines.push(format!("- Home Assistant connected: {}, Spotify connected: {}{}", yes(&facts["home"]), yes(&facts["spotify"]["connected"]), said(&facts["spotify"]["error"])));
    for (what, key) in [("Screen colours", "helper"), ("Updates", "update")] { if facts[key].as_str().is_some_and(|e| !e.is_empty()) { lines.push(format!("- {what}{}", said(&facts[key]))); } }
    for (title, log) in logs {
        let all: Vec<&str> = log.lines().filter(|l| !l.trim().is_empty() && !l.starts_with("KB.Setup on ")).collect();
        lines.push(String::new());
        lines.push((*title).into());
        if all.is_empty() { lines.push("- nothing".into()); }
        // Cut after the cleaning, or half a name could be left.
        for l in &all[all.len().saturating_sub(20)..] { lines.push(format!("- {}", clean(l, private).chars().take(300).collect::<String>())); }
    }
    lines.join("\n")
}
