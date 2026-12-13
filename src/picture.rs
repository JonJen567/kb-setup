//! Chooses light colours from a small copy of the screen. An average of green leaves, white
//! sky and brown earth is grey, so this looks for the strongest colour around each place instead.
use crate::color::Rgb;

pub const WIDTH: usize = 64;
pub const HEIGHT: usize = 36;
pub const COLUMNS: usize = 12; // results, evenly spread from the left edge to the right
const HUES: usize = 24;
const REACH: f64 = 0.15; // how far to each side a place looks, as a share of the screen width
const BLACK: u8 = 12; // darker than this is black bars or shadow
const LOYALTY: f64 = 1.25; // lead a new colour needs, so two equal ones don't take turns

fn smooth(from: f64, to: f64, v: f64) -> f64 {
    let k = ((v - from) / (to - from)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}
fn most(rgb: &Rgb) -> f64 { rgb.iter().cloned().fold(0.0, f64::max) }

/// pixels: WIDTH x HEIGHT x 4 bytes, blue green red unused. before: the hues the previous call settled on, or -1.
/// Returns the colours and the hues each place settled on.
pub fn pick(pixels: &[u8], before: &[i32]) -> (Vec<Rgb>, Vec<i32>) {
    // For every pixel column: weight, r, g, b per hue, then the same for all lit pixels together.
    let mut strips = vec![[[0.0f64; 4]; HUES + 1]; WIDTH];
    for (x, strip) in strips.iter_mut().enumerate() {
        for y in 0..HEIGHT {
            let i = (y * WIDTH + x) * 4;
            let (bb, gb, rb) = (pixels[i], pixels[i + 1], pixels[i + 2]);
            let maxb = rb.max(gb).max(bb);
            if maxb < BLACK { continue; }
            let (r, g, b, max) = (rb as f64, gb as f64, bb as f64, maxb as f64);
            let mut add = |slot: usize, weight: f64| {
                for (k, v) in [1.0, r, g, b].into_iter().enumerate() { strip[slot][k] += v * weight; }
            };
            add(HUES, 1.0);
            let span = max - r.min(g).min(b);
            if span == 0.0 { continue; }
            let hue = if max == r { ((g - b) / span + 6.0) % 6.0 } else if max == g { (b - r) / span + 2.0 } else { (r - g) / span + 4.0 };
            add(((hue / 6.0) * HUES as f64) as usize % HUES, (span / 255.0).powi(2) * (span / max)); // a small flame beats a large dark sky
        }
    }

    let (mut colors, mut hues) = (Vec::with_capacity(COLUMNS), Vec::with_capacity(COLUMNS));
    for c in 0..COLUMNS {
        let mut sum = [[0.0f64; 4]; HUES + 1];
        let mut area = 0.0;
        for (x, strip) in strips.iter().enumerate() {
            let near = 1.0 - (x as f64 / (WIDTH - 1) as f64 - c as f64 / (COLUMNS - 1) as f64).abs() / REACH;
            if near <= 0.0 { continue; }
            area += near * HEIGHT as f64;
            for (s, v) in sum.iter_mut().flatten().zip(strip.iter().flatten()) { *s += v * near; }
        }
        let lit = sum[HUES][0];
        let old = before.get(c).copied().unwrap_or(-1);
        if lit == 0.0 { colors.push([0.0; 3]); hues.push(old); continue; }

        let slot = |h: i32| sum[h.rem_euclid(HUES as i32) as usize];
        let at = |h: i32| slot(h)[0];
        let (mut best, mut top, mut colourful) = (0, -1.0, 0.0);
        for h in 0..HUES as i32 {
            colourful += at(h);
            let score = (at(h) + (at(h - 1) + at(h + 1)) * 0.75 + (at(h - 2) + at(h + 2)) * 0.4) * if h == old { LOYALTY } else { 1.0 };
            if score > top { top = score; best = h; }
        }
        hues.push(best);

        let average: Rgb = std::array::from_fn(|k| sum[HUES][k + 1] / lit);
        let weight = at(best - 1) + at(best) + at(best + 1);
        let strongest: Rgb = if weight != 0.0 { std::array::from_fn(|k| (slot(best - 1)[k + 1] + slot(best)[k + 1] + slot(best + 1)[k + 1]) / weight) } else { average };
        // A picture without real colour, such as snow or a text page, keeps its plain average.
        let k = smooth(0.015, 0.08, (colourful / lit).sqrt());
        let color: Rgb = std::array::from_fn(|i| average[i] + (strongest[i] - average[i]) * k);
        // As bright as the picture there. Black bars don't dim it, a mostly black picture does.
        let level = (most(&average) + most(&strongest)) / 2.0 * (lit / area / 0.5).min(1.0);
        let gain = level / most(&color);
        colors.push(color.map(|v| v * gain));
    }
    (colors, hues)
}
