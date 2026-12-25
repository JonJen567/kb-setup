//! Follows lamps, air conditioners and plugs when the router gives them a new address. Each maker gives its things a number of
//! their own. It is kept beside the address, so a thing is known again at another one, and a stranger at the old address is not
//! taken for it. Its id stays, and with it its name, colours, groups, scenes and place on the map.
//! A Tasmota plug does not answer a search, so it is only known again when its owner adds it once more.
use crate::app::app;
use crate::engine::Device;
use crate::color::Rgb;
use crate::search::Patience;
use crate::util::{sleep, ticks, Res};
use crate::{air, lamps, search};
use serde_json::Value;
use std::collections::HashMap;

const ROUND: u64 = 30_000;
const SURE: u64 = 600_000; // one that answers is asked who it is this often, as another may have taken its address unseen

/// The maker's own number of what is at this address. None when nothing answers there, or it does not tell.
fn number(spec: &Value, ip: &str) -> Option<String> {
    let brand = spec["brand"].as_str()?;
    let told = if lamps::knows(brand) { lamps::maker_number(spec, ip) } else { air::maker_number(spec, ip) }?;
    let plain: String = told.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).take(40).collect();
    (plain.chars().any(|c| c != '0')).then_some(plain)
}

/// For something that its owner adds. One that is here already, at another address, stays the same thing. A new one at an
/// address that was another's gets an id of its own.
pub fn settle(mut spec: Value, kept: &[Value]) -> Value {
    let Some(number) = spec["ip"].as_str().and_then(|ip| number(&spec, ip)) else { return spec };
    spec["number"] = number.into();
    if let Some(same) = kept.iter().find(|k| k["brand"] == spec["brand"] && k["number"] == spec["number"]) {
        (spec["id"], spec["name"]) = (same["id"].clone(), same["name"].clone());
        return spec;
    }
    let plain = spec["id"].as_str().unwrap_or("").to_string();
    let taken = |id: &str| kept.iter().any(|k| k["id"] == id && k["number"].is_string());
    let free = (1..).map(|n| if n == 1 { plain.clone() } else { format!("{plain}-{n}") }).find(|id| !taken(id));
    spec["id"] = free.unwrap_or(plain).into();
    spec
}

#[derive(Debug, PartialEq)]
pub enum Who { Itself, First(String), Moved(String), Stranger, Silent }

/// Whether the thing is still where it was. `search` gives the addresses where its kind answers, and is only asked when it is not.
pub fn look(spec: &Value, search: impl FnOnce() -> Vec<String>) -> Who {
    let old = spec["ip"].as_str().unwrap_or("");
    let there = number(spec, old);
    let Some(own) = spec["number"].as_str() else { return there.map_or(Who::Silent, Who::First) };
    if there.as_deref() == Some(own) { return Who::Itself; }
    match search().into_iter().find(|ip| ip != old && number(spec, ip).as_deref() == Some(own)) {
        Some(ip) => Who::Moved(ip),
        None if there.is_some() => Who::Stranger,
        None => Who::Silent,
    }
}

/// Stands in for a lamp while another one has its address, so that the other is left alone.
pub struct Elsewhere;
impl Device for Elsewhere {
    fn connect(&mut self) -> Res<()> { Err("Another device has its address now.".into()) }
    fn send(&mut self, _: &[Rgb]) -> Res<()> { Ok(()) }
}

/// What is remembered of each thing between two rounds.
#[derive(Default)]
pub struct Known { asked: u64, aside: bool, patience: Patience }
#[derive(Debug, PartialEq)]
pub enum Act { Nothing, Keep(String), Start(String), LeaveAlone }

/// What to do about one thing at this moment. `answers` is whether it works as it is.
pub fn step(k: &mut Known, spec: &Value, answers: bool, now: u64, search: impl FnOnce() -> Vec<String>) -> Act {
    // Without a number there is nothing to look for.
    if if answers { k.asked > 0 && now < k.asked + SURE } else { !spec["number"].is_string() } { return Act::Nothing; }
    k.asked = now;
    match look(spec, || if k.patience.is_up(now) { search() } else { Vec::new() }) {
        Who::Itself => {
            k.patience = Patience::default();
            if std::mem::take(&mut k.aside) { Act::Start(spec["ip"].as_str().unwrap_or("").into()) } else { Act::Nothing }
        }
        Who::First(number) => Act::Keep(number),
        Who::Moved(ip) => { *k = Known::default(); Act::Start(ip) }
        Who::Stranger => if std::mem::replace(&mut k.aside, true) { Act::Nothing } else { Act::LeaveAlone },
        Who::Silent => Act::Nothing,
    }
}

pub fn run() {
    let mut known: HashMap<String, Known> = HashMap::new();
    loop {
        sleep(ROUND);
        let a = app();
        for (spec, answers) in a.things().into_iter().filter(|(s, _)| s["ip"].is_string()) {
            let (id, now) = (spec["id"].as_str().unwrap_or(""), ticks());
            let known = known.entry(id.into()).or_default();
            match step(known, &spec, answers, now, || search::find(&spec)) {
                Act::Keep(number) => a.keep_about(id, "number", &number),
                Act::Start(ip) => a.keep_about(id, "ip", &ip),
                Act::LeaveAlone => a.leave_alone(id),
                // It was just asked and is where it was. Its own name is kept too, which its owner may have changed there.
                Act::Nothing => if answers && known.asked == now && !known.aside {
                    if let Some(name) = lamps::called(&spec).filter(|n| spec["called"] != **n) { a.keep_about(id, "called", &name); }
                },
            }
        }
    }
}
