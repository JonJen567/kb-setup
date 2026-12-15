//! When the sun rises and sets, worked out on this PC. Only finding out where a town is asks the internet, once.
use crate::util::Res;
use serde_json::{json, Value};
use std::time::Duration;

/// Sunrise and sunset in minutes after midnight in London's winter time. None on days when the sun stays up all night.
/// Where it stays down all day both are at noon, when it comes nearest. Right to a minute or two, after NOAA's formulas.
pub fn times(latitude: f64, longitude: f64, day_of_year: u32) -> Option<(f64, f64)> {
    let g = std::f64::consts::TAU / 365.0 * (day_of_year as f64 - 0.5);
    let ahead = 229.18 * (0.000075 + 0.001868 * g.cos() - 0.032077 * g.sin() - 0.014615 * (2.0 * g).cos() - 0.040849 * (2.0 * g).sin()); // of a sundial, in minutes
    let tilt = 0.006918 - 0.399912 * g.cos() + 0.070257 * g.sin() - 0.006758 * (2.0 * g).cos() + 0.000907 * (2.0 * g).sin() - 0.002697 * (3.0 * g).cos() + 0.00148 * (3.0 * g).sin();
    let lat = latitude.clamp(-89.9, 89.9).to_radians();
    let turn = 90.833f64.to_radians().cos() / (lat.cos() * tilt.cos()) - lat.tan() * tilt.tan(); // the edge of the sun, bent by the air
    if turn < -1.0 { return None; }
    let half = turn.min(1.0).acos().to_degrees();
    Some((720.0 - 4.0 * (longitude + half) - ahead, 720.0 - 4.0 * (longitude - half) - ahead))
}

/// The same for today, in whole minutes after midnight on this PC's clock. Less than 0 or more than 1439 is the day before or after.
pub fn today(place: &Value) -> Option<(i64, i64)> {
    let (day, ahead) = crate::win::day_of_year();
    let (up, down) = times(place["latitude"].as_f64()?, place["longitude"].as_f64()?, day)?;
    Some(on_the_day(up.round() as i64 + ahead, down.round() as i64 + ahead))
}

/// The same times, moved by whole days until noon is within the day. The clock's distance from London is told without a date, so in
/// New Zealand and Hawaii it can be a day off, and Samoa keeps the date of the other side.
fn on_the_day(up: i64, down: i64) -> (i64, i64) {
    let days = (up + down).div_euclid(2).div_euclid(1440) * 1440;
    (up - days, down - days)
}

pub fn clock(minutes: i64) -> String { let minutes = minutes.rem_euclid(1440); format!("{:02}:{:02}", minutes / 60, minutes % 60) }

/// What the page shows: the town, and today's times.
pub fn snapshot(place: &Value) -> Value {
    let now = today(place);
    json!({ "place": place["name"], "up": now.map(|t| clock(t.0)), "down": now.map(|t| clock(t.1)) })
}

/// Where a town is, from open-meteo.com. Nothing but the name is sent.
pub fn find(name: &str) -> Res<Value> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 { return Err("Write the name of a town".into()); }
    let url = format!("https://geocoding-api.open-meteo.com/v1/search?count=1&language=en&name={}", crate::util::escape(name));
    let answer = crate::web::fetch("GET", &url, &[], "", Duration::from_secs(8), 200_000).map_err(|_| "open-meteo.com did not answer. Is the PC online?")?;
    if answer.code != 200 { return Err("open-meteo.com did not answer. Try again later".into()); }
    place_of(&serde_json::from_slice(&answer.body).unwrap_or_default())
}

fn place_of(answer: &Value) -> Res<Value> {
    let first = &answer["results"][0];
    let (Some(name), Some(latitude), Some(longitude)) = (first["name"].as_str(), first["latitude"].as_f64(), first["longitude"].as_f64()) else { return Err("There is no town with that name".into()) };
    if latitude.abs() > 90.0 || longitude.abs() > 180.0 { return Err("There is no town with that name".into()); }
    let name: String = [Some(name), first["country"].as_str()].into_iter().flatten().collect::<Vec<_>>().join(", ").chars().take(80).collect();
    let near = |v: f64| (v * 10.0).round() / 10.0; // more than enough: a tenth of a degree is less than half a minute
    Ok(json!({ "name": name, "latitude": near(latitude), "longitude": near(longitude) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_is_right_to_a_few_minutes() {
        let near = |got: Option<(f64, f64)>, up: f64, down: f64| { let (a, b) = got.unwrap(); assert!((a - up).abs() < 3.0 && (b - down).abs() < 3.0, "{a} {b}, not {up} {down}"); };
        let at = |h: f64, m: f64| h * 60.0 + m;
        near(times(51.5, -0.1, 79), at(6.0, 4.0), at(18.0, 13.0)); // London, 20 March
        near(times(51.5, -0.1, 172), at(3.0, 43.0), at(20.0, 22.0)); // and 21 June
        near(times(-33.9, 151.2, 172), at(-3.0, 0.0), at(6.0, 54.0)); // Sydney the same day, ten hours ahead
        near(times(40.7, -74.0, 355), at(12.0, 17.0), at(21.0, 32.0)); // New York, 21 December
        assert_eq!(times(78.2, 15.6, 172), None); // Longyearbyen: up all night
        let (up, down) = times(78.2, 15.6, 355).unwrap(); // and down all day
        assert!(up == down && (up - at(10.0, 56.0)).abs() < 5.0, "{up}");
        for day in 1..=366 { for lat in [-90.0, -66.0, 0.0, 66.0, 90.0] { if let Some((up, down)) = times(lat, 0.0, day) { assert!(up <= down && down - up <= 1440.0, "{lat} {day}"); } } }
    }

    #[test]
    fn noon_is_always_within_the_day() {
        assert_eq!(on_the_day(554, 912), (554, 912));
        assert_eq!(on_the_day(-999, -279), (441, 1161), "Auckland in the morning, when the clock seems to be behind London");
        assert_eq!(on_the_day(1795, 2572), (355, 1132), "Samoa, which keeps the date of the west");
        assert_eq!(on_the_day(190, 1450), (190, 1450), "a sunset after midnight stays there");
        assert_eq!(on_the_day(-10, 1390), (-10, 1390), "and a sunrise before midnight");
    }

    #[test]
    fn a_town_is_kept_roughly() {
        let found = json!({ "results": [{ "name": "Paris", "country": "France", "latitude": 48.85341, "longitude": 2.3488 }] });
        assert_eq!(place_of(&found).unwrap(), json!({ "name": "Paris, France", "latitude": 48.9, "longitude": 2.3 }));
        assert_eq!(place_of(&json!({ "results": [{ "name": "X", "latitude": 1.0, "longitude": 2.0 }] })).unwrap()["name"], "X");
        for wrong in [json!(null), json!({}), json!({ "results": [] }), json!({ "results": [{ "name": "X", "latitude": 500, "longitude": 2 }] })] { assert!(place_of(&wrong).is_err()); }
        assert!(find("  ").is_err() && find(&"x".repeat(81)).is_err()); // without asking anyone
        assert_eq!(snapshot(&json!(null)), json!({ "place": null, "up": null, "down": null }));
    }
}
