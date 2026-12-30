//! Serves the control page and its API, to this computer only.
use crate::app::{app, save, save_now, set_power, show_scene};
use crate::state::LOOK;
use crate::util::{lock, sleep, spawn, text, unescape, Res};
use crate::{games, search, state, win};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::Duration;

/// The extension in chrome-extension\, known by the key in its manifest. It may only use /api/youtube.
const EXTENSION: &str = "chrome-extension://ncjilendccfpaiokcopleknleaggiljk";
const LARGEST: usize = 1 << 20; // fifty scenes of a house full of lamps fit

macro_rules! file { ($name:literal) => { include_bytes!(concat!("../", $name)).as_slice() }; }
fn page(path: &str) -> Option<(&'static [u8], &'static str)> {
    const JS: &str = "text/javascript";
    const SVG: &str = "image/svg+xml";
    Some(match path {
        "/" => (file!("public/index.html"), "text/html"),
        "/logo.svg" => (file!("logo/kbsetup-logo-on-dark.svg"), SVG),
        "/logo-light.svg" => (file!("logo/kbsetup-logo-on-light.svg"), SVG),
        "/icon.svg" => (file!("logo/kblys-icon.svg"), SVG),
        "/style.css" => (file!("public/style.css"), "text/css"),
        "/color.js" => (file!("public/color.js"), JS),
        "/scenes.js" => (file!("public/scenes.js"), JS),
        "/scene.js" => (file!("public/scene.js"), JS),
        "/look.js" => (file!("public/look.js"), JS),
        "/map.js" => (file!("public/map.js"), JS),
        "/storage.js" => (file!("public/storage.js"), JS),
        "/devices.js" => (file!("public/devices.js"), JS),
        "/app.js" => (file!("public/app.js"), JS),
        _ => return None,
    })
}

struct Request { method: String, path: String, host: String, origin: String, foreign: bool, keep: bool, body: Vec<u8> } // foreign: another website asks, says the browser
impl Request {
    fn for_extension(&self) -> bool { self.path == "/api/youtube" || self.path.starts_with("/api/youtube/") }
    /// Another website cannot read an answer, but some take a while to make, and could be asked for again and again.
    fn not_for_them(&self) -> bool { self.foreign && self.path.starts_with("/api/") && !self.for_extension() }
}

/// Reads one request. None when the browser closed the connection or sent nonsense.
fn read(stream: &mut TcpStream, buf: &mut Vec<u8>) -> Option<Request> {
    let mut part = [0u8; 8192];
    let end = loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break end; }
        if buf.len() > LARGEST { return None; }
        match stream.read(&mut part) { Ok(n) if n > 0 => buf.extend(&part[..n]), _ => return None }
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    buf.drain(..end + 4);
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let mut r = Request { method: first.next()?.into(), path: first.next()?.into(), host: String::new(), origin: String::new(), foreign: false, keep: true, body: Vec::new() };
    let mut size = 0;
    for (name, value) in lines.filter_map(|l| l.split_once(':')) {
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "host" => r.host = value.into(),
            "origin" => r.origin = value.into(),
            "sec-fetch-site" => r.foreign = value.eq_ignore_ascii_case("cross-site"),
            "connection" => r.keep = !value.eq_ignore_ascii_case("close"),
            "content-length" => size = value.parse().ok()?,
            "transfer-encoding" => return None, // browsers never use it here
            "expect" => stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok()?,
            _ => {}
        }
    }
    if size > LARGEST { return None; }
    while buf.len() < size { match stream.read(&mut part) { Ok(n) if n > 0 => buf.extend(&part[..n]), _ => return None } }
    r.body = buf.drain(..size).collect();
    Some(r)
}

/// What a browser may do with the page: run its own scripts and nothing else, ask only this server, and never show it
/// inside another page, where someone could be tricked into pressing its buttons. The one script that is written in the page
/// itself is known by its SHA-256.
static RULES: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    use sha2::{Digest, Sha256};
    let html = include_str!("../public/index.html");
    let inside: Vec<String> = html.split("<script>").skip(1).filter_map(|s| s.split("</script>").next()).map(|s| format!(" 'sha256-{}'", crate::util::base64(&Sha256::digest(s.replace("\r\n", "\n").as_bytes())))).collect();
    format!("Content-Security-Policy: default-src 'none'; script-src 'self'{}; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n\
        X-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Resource-Policy: same-origin\r\n", inside.concat())
});

struct Reply { code: u16, body: Vec<u8>, kind: &'static str }
fn json_reply(code: u16, body: &Value) -> Reply { Reply { code, body: body.to_string().into_bytes(), kind: "application/json" } }
fn failed(code: u16, why: &str) -> Reply { json_reply(code, &json!({ "error": why })) }

fn serve(mut stream: TcpStream) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut buf = Vec::new();
    while let Some(r) = read(&mut stream, &mut buf) {
        let reply = answer(&r, &stream);
        let status = match reply.code { 200 => "OK", 400 => "Bad Request", 403 => "Forbidden", _ => "Not Found" };
        let head = format!("HTTP/1.1 {} {status}\r\nContent-Type: {}; charset=utf-8\r\nCache-Control: no-store\r\n{}Content-Length: {}\r\nConnection: {}\r\n\r\n",
            reply.code, reply.kind, *RULES, reply.body.len(), if r.keep { "keep-alive" } else { "close" });
        if stream.write_all(&[head.as_bytes(), &reply.body].concat()).is_err() || !r.keep { return; }
    }
}

/// Whether the browser has hung up while its request is still being answered.
fn hung_up(stream: &TcpStream) -> bool {
    let _ = stream.set_nonblocking(true);
    let gone = match stream.peek(&mut [0u8; 1]) { Ok(0) => true, Ok(_) => false, Err(e) => e.kind() != std::io::ErrorKind::WouldBlock };
    let _ = stream.set_nonblocking(false);
    gone
}

fn answer(r: &Request, stream: &TcpStream) -> Reply {
    let a = app();
    let ours = |origin: &str| origin == format!("http://127.0.0.1:{}", a.port) || origin == format!("http://localhost:{}", a.port);
    // Other websites open in a browser must not be able to drive the lights.
    if !ours(&format!("http://{}", r.host)) { return failed(403, "Wrong host"); }
    if r.not_for_them() { return failed(403, "Wrong website"); }
    if r.method == "GET" {
        if let Some(query) = r.path.strip_prefix("/spotify/callback?") {
            let value = |key: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| unescape(v));
            let words = match a.media.spotify.finish(value) {
                Ok(()) => { a.media.spotify.read_soon(); "Spotify is connected. You can close this tab.".to_string() }
                Err(e) => format!("{e}."),
            };
            return Reply { code: 200, body: words.into_bytes(), kind: "text/plain" };
        }
        if let Some((body, kind)) = page(&r.path) { return Reply { code: 200, body: body.to_vec(), kind }; }
        return match look_up(&r.path) { Some(body) => json_reply(200, &body), None => failed(404, "Not found") };
    }
    if r.method != "POST" { return failed(404, "Not found"); }
    if if r.for_extension() { r.origin != EXTENSION } else { !ours(&r.origin) } { return failed(403, "Wrong origin"); }
    let body = if r.body.is_empty() { json!({}) } else { serde_json::from_slice(&r.body).unwrap_or_default() };
    if !body.is_object() { return failed(400, "Expected an object"); }
    if r.path == "/api/youtube/wait" { return json_reply(200, &a.media.youtube.wait(&body["seen"], || hung_up(stream))); }
    match act(&r.path, &body) {
        None => failed(404, "Not found"),
        Some(Err(e)) => failed(400, &e),
        Some(Ok(found)) => json_reply(200, &found.unwrap_or_else(|| a.snapshot())),
    }
}

fn look_up(path: &str) -> Option<Value> {
    let a = app();
    Some(match path {
        "/api/state" => a.snapshot(),
        "/api/games" => {
            let apps: Vec<Value> = win::apps().into_iter().filter(|(id, ..)| games::closable(id)).map(|(id, name, mb)| json!({ "id": id, "name": name, "mb": mb })).collect();
            json!({ "library": a.games.library(), "apps": apps })
        }
        "/api/mouse" => a.mouse.dpi().or_else(|e| crate::devfile::dpi().map_err(|_| e)).unwrap_or_else(|e| json!({ "error": e })),
        "/api/devices" => crate::devfile::snapshot(),
        "/api/media" => json!({ "levels": a.media.levels_json() }),
        "/api/media?playing" => { a.media.spotify.read_soon(); json!({ "levels": a.media.levels_json() }) } // answers with what is known; the next look has the newer volume
        "/api/sound" => a.media.sound.read(),
        "/api/air" => a.air.read(),
        "/api/thermometers" => crate::cool::thermometers(),
        "/api/report" => json!({ "text": a.report() }),
        "/api/storage" => a.storage.read(),
        "/api/home" => crate::app::home_things().unwrap_or_else(|e| json!({ "error": e })),
        "/api/sound/icons" => json!(*lock(&a.media.sound.icons)),
        "/api/live" => { let l = a.live.readings(); json!({ "screen": l.screen, "movie": l.movie, "level": l.level, "calm": if a.hue.is_fast() { l.level } else { a.live.held_readings().level } }) }
        _ => return None,
    })
}

/// What a request does. None: no such request. Without an answer of its own, the page gets the whole state.
fn act(path: &str, body: &Value) -> Option<Res<Option<Value>>> {
    let a = app();
    let words = |key: &str| body[key].as_str().unwrap_or("").trim().to_string();
    let done = |r: Res<()>| r.map(|()| None);
    Some(match path {
        "/api/state" => done(change(body)),
        "/api/scene" => done(show_scene(&words("id"))),
        "/api/blink" => { let light = words("light"); if state::is_light(&light) { a.engine.blink(&light); Ok(Some(json!({}))) } else { Err("Invalid light".into()) } }
        "/api/search" => Ok(Some(json!(search::run()))),
        "/api/add" => done(crate::app::add(&words("brand"), &words("ip"))),
        "/api/remove" => done(crate::app::remove(&words("id"))),
        "/api/rename" => done(crate::app::rename(&words("id"), &words("name"))),
        "/api/home/connect" => done(a.home.connect(&words("url"), &words("token")).map(|()| save_now())),
        "/api/home/use" => done(crate::app::use_home_thing(&words("entity"), body["use"] == true)),
        "/api/air" => a.air.set(&words("id"), &body["set"]).map(|()| Some(a.air.read())),
        "/api/picture" => { *lock(&a.picture) = picture_of(body); save(); Ok(None) }
        "/api/view" => { let view = view_of(body); crate::window::tint(a.port, theme(&view)); *lock(&a.view) = view; save(); Ok(None) }
        "/api/place" => done(crate::sun::find(&words("name")).map(|place| { *lock(&a.place) = place; save(); })),
        "/api/screen" => done(a.live.follow(&words("id")).map(|()| save())),
        "/api/openrgb" => match words("do").as_str() {
            how @ ("together" | "apart") => { a.openrgb.keep_together(how == "together"); save(); Ok(None) }
            "size" => done(a.openrgb.resize(&words("id"), body["count"].as_u64().unwrap_or(u64::MAX))),
            wish => done(a.rgb_program.want(wish)),
        },
        "/api/games" => done(a.games.change(body).map(|()| a.watch_live())),
        "/api/games/start" => done(a.games.start(&words("mode"))),
        "/api/games/stop" => { a.games.stop(); Ok(None) }
        "/api/mouse" => if a.mouse.connected() { a.mouse.set_dpi(&body["dpi"]) } else { crate::devfile::set_dpi(&body["dpi"]) }.map(|now| { save(); Some(now) }),
        "/api/devices" => match words("do").as_str() {
            "get" => crate::devfile::download(&words("vid"), &words("pid")).map(|()| Some(crate::devfile::snapshot())),
            "remove" => crate::devfile::remove_file(&words("id")).map(|()| Some(crate::devfile::snapshot())),
            "restore" => crate::devfile::restore_file(&words("id")).map(|()| Some(crate::devfile::snapshot())),
            "usbpcap" => { win::open("https://desowin.org/usbpcap/", ""); Ok(Some(crate::devfile::snapshot())) }
            "folder" => { let _ = std::fs::create_dir_all(a.root.join("devices")); win::open(&a.root.join("devices").to_string_lossy(), ""); Ok(Some(crate::devfile::snapshot())) }
            "ask" => { win::open(&crate::devfile::ask_page(&words("name"), &words("vid"), &words("pid")), ""); Ok(Some(crate::devfile::snapshot())) }
            _ => crate::learn::act(body).map(|()| Some(crate::devfile::snapshot())),
        },
        // For the second monitor's slider. Answers with the programs whose own slider moved.
        "/api/media" => a.media.set_inside(&body["level"], None).map(|done| Some(json!({ "done": done, "levels": a.media.levels_json() }))),
        "/api/spotify/connect" => done(a.media.spotify.begin(&words("clientId")).map(|page| win::open(&page, ""))), // in the usual browser, where you are probably signed in
        "/api/spotify/forget" => { a.media.spotify.forget(); Ok(None) }
        "/api/youtube" => a.media.youtube.report(body).map(|()| Some(json!({}))),
        "/api/sound" => done(a.media.sound.set(body)),
        "/api/mic" => done(a.mic.press()),
        "/api/fan" => done(a.fan.set(body)),
        "/api/cool" => done(a.cool.set(body).map(|()| save())),
        "/api/storage/look" => a.storage.look().map(|()| Some(a.storage.read())),
        "/api/storage/bin" => a.storage.bin(&body["ids"]).map(|()| Some(a.storage.read())),
        "/api/storage/empty" => a.storage.empty().map(|()| Some(a.storage.read())),
        "/api/storage/uninstall" => a.storage.uninstall(&words("id")).map(|()| Some(a.storage.read())),
        "/api/storage/show" => a.storage.show(&words("id")).map(|()| Some(a.storage.read())),
        "/api/storage/keep" => a.storage.keep(&words("id")).map(|()| { save(); Some(a.storage.read()) }),
        "/api/storage/windows" => { win::open("ms-settings:storagesense", ""); Ok(Some(a.storage.read())) }
        "/api/storage/forget" => { a.storage.forget_kept(); save(); Ok(Some(a.storage.read())) }
        "/api/update/look" => done(a.updates.look()),
        "/api/update" => done(a.updates.install()),
        "/api/fade" => match state::whole(&body["minutes"]) { // to dark and off, as before the PC goes to sleep. 0 takes it back
            Some(0) => { a.engine.stop_dimming(); Ok(None) }
            Some(minutes @ 1..=60) => { a.engine.dim_out(minutes); Ok(None) }
            _ => Err("Choose from 0 to 60 minutes".into()),
        },
        "/api/timer" => match (state::whole(&body["left"]), state::whole(&body["whole"])) { // in seconds. 0 left takes it back
            (Some(left @ 0..=36_000), Some(whole @ 1..=36_000)) => { a.engine.count(left as u64, whole as u64); Ok(None) }
            _ => Err("Choose up to ten hours".into()),
        },
        "/api/copy" => crate::app::copy_settings().map(Some),
        "/api/scene/share" => crate::app::share_scene(&body["id"]).map(Some),
        "/api/copy/use" => done(crate::app::put_back(&body["copy"])),
        "/api/quit" => { spawn(|| { sleep(100); crate::app::quit(); }); Ok(None) }
        _ => return None,
    })
}

/// The parts of the picture that are drawn or left out whatever is found, and how they look.
pub fn picture_of(wish: &Value) -> Value {
    const PARTS: [&str; 9] = ["screens", "keyboard", "mouse", "mousepad", "tower", "controller", "headset", "speakers", "microphone"];
    const LOOKS: [(&str, &[&str]); 6] = [("pc", &["fans", "plain", "small", "laptop"]), ("keys", &["compact", "small"]), ("pad", &["ps5", "ps4", "xbox"]), ("gear", &["white"]),
        ("desk", &["walnut", "oak", "white"]), ("wall", &["blue", "warm", "grey"])];
    let parts = PARTS.iter().copied().filter(|p| wish[*p].is_boolean());
    let looks = LOOKS.iter().filter(|(key, ways)| wish[*key].as_str().is_some_and(|w| ways.contains(&w))).map(|(key, _)| *key);
    parts.chain(looks).map(|key| (key.to_string(), wish[key].clone())).collect::<serde_json::Map<_, _>>().into()
}

/// How the page looks and where its cards are. The page decides what the words mean, so only their shape is checked here.
pub fn view_of(wish: &Value) -> Value {
    let word = |v: &Value| v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 64);
    let words = |v: &Value| v.as_array().is_some_and(|l| l.len() <= 200 && l.iter().all(word));
    let map = |v: &Value, fits: &dyn Fn(&Value) -> bool| v.as_object().is_some_and(|m| m.len() <= 40 && m.iter().all(|(k, v)| k.len() <= 64 && fits(v)));
    let fits = |key: &str, v: &Value| match key {
        "theme" | "accent" | "corners" | "size" | "menu" | "motion" | "start" => word(v),
        "away" | "hidden" => words(v),
        "cards" => map(v, &words),
        "columns" => map(v, &word),
        _ => false,
    };
    wish.as_object().into_iter().flatten().filter(|(k, v)| fits(k, v)).map(|(k, v)| (k.clone(), v.clone())).collect::<serde_json::Map<_, _>>().into()
}
/// The page's background in the chosen theme, as in style.css, and whether that is a light one. The window wears it too.
pub fn theme(view: &Value) -> ([u8; 3], bool) {
    match view["theme"].as_str().unwrap_or("") {
        "Black" => ([0, 0, 0], false),
        "Graphite" => ([28, 28, 30], false),
        "Ocean" => ([6, 19, 31], false),
        "Forest" => ([7, 19, 15], false),
        "Plum" => ([17, 10, 26], false),
        "Ember" => ([22, 10, 9], false),
        "Synthwave" => ([15, 6, 38], false),
        "Neon" => ([5, 9, 18], false),
        "Aurora" => ([7, 19, 24], false),
        "Sunset" => ([23, 10, 26], false),
        "Galaxy" => ([7, 5, 24], false),
        "Matrix" => ([2, 7, 4], false),
        "Crimson" => ([20, 5, 8], false),
        "Royal" => ([7, 10, 26], false),
        "Arctic" => ([22, 28, 39], false),
        "Coffee" => ([20, 14, 10], false),
        "Onyx" => ([14, 15, 18], false),
        "Pearl" => ([234, 238, 244], true),
        "Sakura" => ([249, 227, 234], true),
        "Mint" => ([223, 241, 232], true),
        "Lavender" => ([233, 225, 249], true),
        "Lagoon" => ([5, 23, 27], false),
        "Dusk" => ([18, 17, 31], false),
        "Storm" => ([15, 19, 22], false),
        "Venom" => ([10, 6, 18], false),
        "Peach" => ([250, 228, 215], true),
        "Paper" => ([238, 236, 230], true),
        "Frost" => ([236, 238, 243], true),
        "Sand" => ([239, 230, 216], true),
        _ => ([8, 8, 10], false),
    }
}

fn change(patch: &Value) -> Res<()> {
    let a = app();
    let has = |key: &str| patch.get(key).is_some();
    let room_wide = has("power") || LOOK.iter().any(|k| has(k));
    if !room_wide && !has("devices") && !has("hue") { // settings, not lights
        a.engine.adjust(|s| state::apply_patch(s, patch))?;
    } else {
        a.engine.set(has("power"), |s| state::apply_patch(s, patch))?;
        if room_wide { a.hue.resend(None); } else { for id in patch["hue"].as_object().into_iter().flat_map(|m| m.keys()) { a.hue.resend(Some(id)); } }
    }
    a.watch_live();
    save();
    Ok(())
}

/// Global keyboard shortcuts.
pub fn on_key(name: &str) {
    let a = app();
    let state = a.engine.state();
    match name {
        "toggle" => set_power(state["power"] != true),
        "mic" => { let _ = a.mic.press(); } // the Sound page says what went wrong
        "brighter" | "dimmer" => {
            let step = if name == "brighter" { 10 } else { -10 };
            let _ = a.engine.set(true, |s| { let mut s = s.clone(); s["brightness"] = (s["brightness"].as_i64().unwrap_or(80) + step).clamp(1, 100).into(); Ok(s) });
            a.watch_live();
            save();
        }
        _ => {
            let scenes = state::all_scenes(&state);
            let next = scenes.iter().position(|s| s["id"] == state["scene"]).map_or(0, |i| (i + 1) % scenes.len());
            let _ = show_scene(scenes[next]["id"].as_str().unwrap_or(""));
        }
    }
}

pub fn listen(port: u16) -> Res<TcpListener> { TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(text) }
pub fn run(listener: &TcpListener) {
    for stream in listener.incoming().flatten() { spawn(move || serve(stream)); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_website_is_told_nothing() {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let asked = |path: &str, site: &str| {
            let mut page = TcpStream::connect(door.local_addr().unwrap()).unwrap();
            page.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:1\r\n{site}\r\n").as_bytes()).unwrap();
            read(&mut door.accept().unwrap().0, &mut Vec::new()).unwrap().not_for_them()
        };
        assert!(asked("/api/state", "Sec-Fetch-Site: cross-site\r\n") && asked("/api/youtubes", "sec-fetch-site: cross-site\r\n"));
        for site in ["", "Sec-Fetch-Site: same-origin\r\n", "Sec-Fetch-Site: none\r\n"] { assert!(!asked("/api/state", site), "{site}"); }
        // A link to the page, the way back from Spotify, and the browser extension, which shows who it is itself.
        for path in ["/", "/spotify/callback?code=1", "/api/youtube", "/api/youtube/wait"] { assert!(!asked(path, "Sec-Fetch-Site: cross-site\r\n"), "{path}"); }
    }
}
