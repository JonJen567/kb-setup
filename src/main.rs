//! KB.Setup. Started without anything it opens the window, with the service in the background if that isn't running yet.
//!   --background   the service only, without a window (used at Windows sign-in)
//!   --serve        is the service
//!   --get-openrgb  fetches OpenRGB, for the installer
//! KBSETUP_TEST=port runs a copy on another port that touches no devices, beside the one in use.
#![windows_subsystem = "windows"]

mod again;
mod air;
mod app;
mod backup;
mod color;
mod cool;
mod devfile;
mod devices;
mod dtls;
mod engine;
mod fan;
mod games;
mod home;
mod hue;
mod hyperx;
mod lamps;
mod learn;
mod live;
mod media;
mod mic;
mod openrgb;
mod picture;
mod report;
mod screen;
mod search;
mod server;
mod sound;
mod spotify;
mod state;
mod shops;
mod leftovers;
mod storage;
mod sun;
mod stream;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_net;
#[cfg(test)]
mod tests_devfile;
#[cfg(test)]
mod tests_hyperx;
mod update;
mod util;
mod web;
mod win;
mod window;

use std::fs::File;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

const PORT: u16 = 7817;

/// Settings, log and the browser extension lie beside the program.
fn root() -> PathBuf {
    std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."))
}

fn is_up(port: u16) -> bool {
    let Ok(mut s) = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_secs(1)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    let req = web::Request { method: "GET", path: "/api/state", headers: &[("Connection", "close")], body: "" };
    web::exchange(&mut s, &format!("127.0.0.1:{port}"), &req, 1 << 24).is_ok_and(|a| a.code == 200)
}

fn message(words: &str) {
    use windows::{core::PCWSTR, Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING}};
    let (words, title) = (util::wide(words), util::wide("KB.Setup"));
    unsafe { MessageBoxW(None, PCWSTR(words.as_ptr()), PCWSTR(title.as_ptr()), MB_ICONWARNING) };
}

fn start_service(port: u16) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let log = root().join("room-lights.log");
    let _ = std::fs::rename(&log, root().join("room-lights.old.log")); // what went wrong last time
    let log = File::create(log).ok();
    let out = || log.as_ref().and_then(|f| f.try_clone().ok()).map_or_else(Stdio::null, Stdio::from);
    const ON_ITS_OWN: u32 = 0x0000_0008 | 0x0000_0200; // detached, and in a group of its own
    if Command::new(exe).arg("--serve").current_dir(root()).stdin(Stdio::null()).stdout(out()).stderr(out()).creation_flags(ON_ITS_OWN).spawn().is_err() { return false; }
    (0..40).any(|_| { util::sleep(125); is_up(port) })
}

fn main() {
    let test = std::env::var("KBSETUP_TEST").ok().and_then(|p| p.parse().ok());
    let port = test.unwrap_or(PORT);
    let has = |word: &str| std::env::args().any(|a| a == word);
    if has("--serve") {
        let _ = unsafe { windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if let Err(e) = app::serve(root(), port, test.is_none()) { eprintln!("{e}"); std::process::exit(1); }
        return;
    }
    if has("--get-openrgb") {
        if let Err(e) = openrgb::Program::new(&root(), &serde_json::Value::Null).get() { message(&format!("OpenRGB was not installed: {e}. KB.Setup works without it.")); std::process::exit(1); }
        return;
    }
    if !is_up(port) && !start_service(port) {
        if !has("--background") { message("KB.Setup did not start. room-lights.log beside the program says why."); }
        std::process::exit(1);
    }
    let page = window::page(std::env::args());
    if has("--background") || window::show_open(port, page) || window::run(port, &root(), page) { return; }
    // Without WebView2, Edge shows the page in a window that at least looks like one.
    let url = format!("http://127.0.0.1:{port}/");
    let edge = ["ProgramFiles(x86)", "ProgramFiles"].iter().filter_map(|v| std::env::var(v).ok())
        .map(|dir| PathBuf::from(dir).join("Microsoft\\Edge\\Application\\msedge.exe")).find(|p| p.exists());
    let opened = edge.is_some_and(|edge| Command::new(edge).args([&format!("--app={url}"), "--window-size=1240,860"]).spawn().is_ok());
    if !opened { win::open(&url, ""); }
}
