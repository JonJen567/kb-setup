//! Colour and effect maths. public/color.js computes the same for the preview on the page: change both together.
use serde_json::Value;
use std::f64::consts::PI;

pub type Rgb = [f64; 3];

pub const EFFECTS: [&str; 9] = ["static", "breathe", "candle", "cycle", "wave", "blend", "music", "screen", "movie"];

/// Rounds halves up, as JavaScript does.
pub fn round(v: f64) -> f64 { (v + 0.5).floor() }

pub fn hex_to_rgb(hex: &str) -> Rgb {
    let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    [(n >> 16 & 255) as f64, (n >> 8 & 255) as f64, (n & 255) as f64]
}

fn turn(turns: f64) -> f64 { ((turns % 1.0) + 1.0) % 1.0 }

pub fn hue_to_rgb(turns: f64) -> Rgb {
    let h = turn(turns) * 6.0;
    let x = round(255.0 * (1.0 - ((h % 2.0) - 1.0).abs()));
    [[255.0, x, 0.0], [x, 255.0, 0.0], [0.0, 255.0, x], [0.0, x, 255.0], [x, 0.0, 255.0], [255.0, 0.0, x]][h as usize % 6]
}

pub fn scale(rgb: Rgb, k: f64) -> Rgb { rgb.map(|c| round(c * k)) }
pub fn mix(a: Rgb, b: Rgb, k: f64) -> Rgb { std::array::from_fn(|i| round(a[i] + (b[i] - a[i]) * k)) }

/// Colour at `turns` around a loop through every colour of the palette.
pub fn palette_at(palette: &[Rgb], turns: f64) -> Rgb {
    let p = turn(turns) * palette.len() as f64;
    let i = p as usize % palette.len();
    let k = p - p.floor();
    mix(palette[i], palette[(i + 1) % palette.len()], k * k * (3.0 - 2.0 * k))
}

/// Seconds per full cycle: speed 1 = 30 s, speed 100 = 3 s.
fn period(speed: f64) -> f64 { 30.0 - ((speed - 1.0) / 99.0) * 27.0 }

/// Restless but smooth, from 0 to 1. Each position flickers on its own.
fn flicker(x: f64, t: f64) -> f64 {
    let s = x * 97.0;
    let v = (t * 2.1 + s).sin() + (t * 5.3 + s * 1.7).sin() * 0.6 + (t * 11.7 + s * 2.3).sin() * 0.35;
    (v + 1.95) / 3.9
}

/// What one light shows.
#[derive(Clone, Debug)]
pub struct Look { pub color: Rgb, pub brightness: f64, pub effect: String, pub speed: f64, pub palette: Vec<Rgb> }

/// Its own settings where it has them, the room's otherwise.
/// A light with its own colour but no effect of its own holds that colour steady.
pub fn look(state: &Value, own: &Value) -> Look {
    let either = |key: &str| if own[key].is_null() { &state[key] } else { &own[key] };
    Look {
        color: hex_to_rgb(either("color").as_str().unwrap_or("#000000")),
        brightness: either("brightness").as_f64().unwrap_or(100.0),
        effect: own["effect"].as_str().or(if own["color"].is_null() { state["effect"].as_str() } else { None }).unwrap_or("static").into(),
        speed: either("speed").as_f64().unwrap_or(40.0),
        palette: either("palette").as_array().map(|p| p.iter().map(|c| hex_to_rgb(c.as_str().unwrap_or("#000000"))).collect()).unwrap_or_default(),
    }
}

/// Readings of the PC, for the effects that follow it.
#[derive(Clone, Default, Debug)]
pub struct Live { pub screen: Option<Vec<Rgb>>, pub movie: Option<Vec<Rgb>>, pub level: f64 }

/// Colour at position x (0 = left of the desk, 1 = right) and time t in seconds.
pub fn color_at(look: &Look, x: f64, t: f64, live: &Live) -> Rgb {
    let phase = t / period(look.speed);
    let base = look.color;
    let blend = || if look.palette.is_empty() { base } else { palette_at(&look.palette, phase / 2.0 - x * 0.7) };
    match look.effect.as_str() {
        "cycle" => hue_to_rgb(phase),
        "wave" => hue_to_rgb(phase - x),
        "blend" => blend(),
        "music" => scale(blend(), 0.08 + 0.92 * live.level),
        "breathe" => scale(base, 0.12 + 0.88 * (0.5 + 0.5 * (2.0 * PI * phase).cos())),
        "candle" => {
            let f = flicker(x, t);
            scale(mix(base, [base[0], base[1] * 0.6, base[2] * 0.4], 1.0 - f), 0.45 + 0.55 * f)
        }
        "screen" | "movie" => {
            let Some(columns) = (if look.effect == "screen" { &live.screen } else { &live.movie }) else { return scale(base, 0.3) };
            let p = x.clamp(0.0, 1.0) * (columns.len() - 1) as f64;
            let i = (p as usize).min(columns.len() - 2);
            mix(columns[i], columns[i + 1], p - i as f64)
        }
        _ => base,
    }
}

/// Screen averages come out dull and dark: lift the colour away from grey and brighten it.
/// `richness` above 1 strengthens the colour; `lift` below 1 brightens dark pictures.
pub fn vivid(rgb: Rgb, richness: f64, lift: f64) -> Rgb {
    let grey = (rgb[0] + rgb[1] + rgb[2]) / 3.0;
    let rich = rgb.map(|c| (grey + (c - grey) * richness).max(0.0));
    let max = rich.iter().cloned().fold(0.0, f64::max);
    if max < 4.0 { return [0.0; 3]; }
    let gain = 255.0 * (max / 255.0).min(1.0).powf(lift) / max;
    rich.map(|c| round(c * gain).min(255.0))
}

/// sRGB to the CIE xy and brightness (0 to 1) Hue expects. Black has no colour.
pub fn rgb_to_hue(rgb: Rgb) -> (Option<(f64, f64)>, f64) {
    let max = rgb.iter().cloned().fold(0.0, f64::max);
    if max == 0.0 { return (None, 0.0); }
    let [r, g, b] = rgb.map(|c| {
        let v = c / max;
        if v > 0.04045 { ((v + 0.055) / 1.055).powf(2.4) } else { v / 12.92 }
    });
    let x = r * 0.4124 + g * 0.3576 + b * 0.1805;
    let y = r * 0.2126 + g * 0.7152 + b * 0.0722;
    let z = r * 0.0193 + g * 0.1192 + b * 0.9505;
    let sum = x + y + z;
    let short = |v: f64| round(v * 1e4) / 1e4;
    (Some((short(x / sum), short(y / sum))), max / 255.0)
}
