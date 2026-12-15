// Colour and effect maths. Shared by the service and the page, so the on-screen
// preview computes exactly what the hardware is sent.
(function (root) {
  const EFFECTS = ['static', 'breathe', 'candle', 'cycle', 'wave', 'blend', 'music', 'screen', 'movie'];
  const USES_COLOR = ['static', 'breathe', 'candle'];
  const USES_PALETTE = ['blend', 'music'];
  const FOLLOWS_SCREEN = ['screen', 'movie'];
  const USES_SPEED = ['breathe', 'cycle', 'wave', 'blend', 'music'];
  const USES_INTENSITY = ['music', 'screen', 'movie'];

  function hexToRgb(hex) {
    const n = parseInt(hex.slice(1), 16);
    return [n >> 16, (n >> 8) & 255, n & 255];
  }

  function hueToRgb(turns) {
    const h = (((turns % 1) + 1) % 1) * 6;
    const x = Math.round(255 * (1 - Math.abs((h % 2) - 1)));
    return [[255, x, 0], [x, 255, 0], [0, 255, x], [0, x, 255], [x, 0, 255], [255, 0, x]][Math.floor(h)];
  }

  // Full-brightness colour from hue and saturation (both 0 to 1), and back.
  function hsToHex(hue, saturation) {
    const rgb = hueToRgb(hue).map((c) => Math.round(255 - (255 - c) * saturation));
    return `#${rgb.map((c) => c.toString(16).padStart(2, '0')).join('')}`;
  }
  function hexToHs(hex) {
    const [r, g, b] = hexToRgb(hex);
    const max = Math.max(r, g, b);
    const span = max - Math.min(r, g, b);
    if (!span) return { hue: 0, saturation: 0 };
    let h = (r - g) / span + 4;
    if (max === r) h = ((g - b) / span + 6) % 6; else if (max === g) h = (b - r) / span + 2;
    return { hue: h / 6, saturation: span / max };
  }

  const scale = (rgb, k) => rgb.map((c) => Math.round(c * k));
  const mix = (a, b, k) => a.map((c, i) => Math.round(c + (b[i] - c) * k));

  // Colour at `turns` around a loop through every colour of the palette.
  function paletteAt(palette, turns) {
    const p = (((turns % 1) + 1) % 1) * palette.length;
    const i = Math.floor(p) % palette.length;
    const k = p - Math.floor(p);
    return mix(hexToRgb(palette[i]), hexToRgb(palette[(i + 1) % palette.length]), k * k * (3 - 2 * k));
  }

  // Seconds per full cycle: speed 1 = 30 s, speed 100 = 3 s.
  const period = (speed) => 30 - ((speed - 1) / 99) * 27;

  // Restless but smooth, from 0 to 1. Each position flickers on its own.
  function flicker(x, t) {
    const s = x * 97;
    const v = Math.sin(t * 2.1 + s) + Math.sin(t * 5.3 + s * 1.7) * 0.6 + Math.sin(t * 11.7 + s * 2.3) * 0.35;
    return (v + 1.95) / 3.9;
  }

  // What one light shows: its own settings where it has them, the room's otherwise.
  // A light with its own colour but no effect of its own holds that colour steady.
  function look(state, own = {}) {
    return {
      color: own.color || state.color,
      brightness: own.brightness || state.brightness,
      effect: own.effect || (own.color ? 'static' : state.effect),
      speed: own.speed || state.speed,
      intensity: own.intensity || state.intensity,
      palette: own.palette || state.palette,
    };
  }

  // The picture's colour, made stronger or calmer: 50 leaves it as it is.
  function intense(rgb, intensity) {
    const k = (intensity - 50) / 50;
    if (!k) return rgb.map(Math.round);
    const grey = (rgb[0] + rgb[1] + rgb[2]) / 3;
    const rich = rgb.map((c) => Math.max(0, grey + (c - grey) * (1 + k * (k > 0 ? 0.8 : 0.6))) * (1 + 0.5 * k));
    const over = Math.max(255, ...rich) / 255; // all three together, so the colour stays the same one
    return rich.map((c) => Math.round(c / over));
  }

  // How bright Music is at a sound level. A low intensity only sways, a high one goes dark between the beats.
  function beat(level, intensity) {
    const k = (intensity - 50) / 50;
    const least = k < 0 ? 0.08 - 0.62 * k : 0.08 * (1 - k);
    return least + (1 - least) * Math.min(1, level * (1 + 0.5 * Math.max(0, k)));
  }

  // Colour at position x (0 = left of the desk, 1 = right) and time t in seconds.
  // `live` carries { screen, movie, level } for the effects that follow the PC.
  function colorAt({ color, effect, speed, intensity = 50, palette }, x, t, live = {}) {
    const phase = t / period(speed);
    const base = hexToRgb(color);
    switch (effect) {
      case 'cycle': return hueToRgb(phase);
      case 'wave': return hueToRgb(phase - x);
      case 'blend': return paletteAt(palette, phase / 2 - x * 0.7);
      case 'music': return scale(paletteAt(palette, phase / 2 - x * 0.7), beat(live.level || 0, intensity));
      case 'breathe': return scale(base, 0.12 + 0.88 * (0.5 + 0.5 * Math.cos(2 * Math.PI * phase)));
      case 'candle': {
        const f = flicker(x, t);
        return scale(mix(base, [base[0], base[1] * 0.6, base[2] * 0.4], 1 - f), 0.45 + 0.55 * f);
      }
      case 'screen':
      case 'movie': {
        const columns = live[effect];
        if (!columns) return scale(base, 0.3);
        const p = Math.min(1, Math.max(0, x)) * (columns.length - 1);
        const i = Math.min(columns.length - 2, Math.floor(p));
        const k = p - i;
        return intense(columns[i].map((c, n) => c + (columns[i + 1][n] - c) * k), intensity);
      }
      default: return base;
    }
  }

  // Where a light's points are. From 0,0, far to the left, to 1,1, near to the right, is the desk, twice as wide as deep.
  // The one who uses it sits at 0.5,1, and the rest of the room lies around that. `positions` are their standard places and `depth` how near they are; `place` is where its owner put the light.
  function spots(positions, depth, place) {
    const from = Math.min(...positions);
    const span = Math.max(...positions) - from;
    if (!place) return positions.map((p) => ({ own: p, x: p, y: depth }));
    const { x, y, width = span, turn = 0 } = place;
    const angle = turn * Math.PI / 180;
    return positions.map((p) => {
      const k = span > 0 ? ((p - from) / span - 0.5) * width : 0;
      return { own: p, x: x + k * Math.cos(angle), y: y + k * Math.sin(angle) * 2 };
    });
  }

  // How far along the effect's way a spot is.
  function along(flow, { x, y }) {
    switch (flow) {
      case 'left': return 1 - x;
      case 'up': return 1 - y;
      case 'down': return y;
      case 'out': return Math.hypot(x - 0.5, (y - 0.5) / 2) / Math.hypot(0.5, 0.25);
      default: return x;
    }
  }

  // Colour of one spot. The screen's colours always lie from left to right, with the nearest edge for what stands beside the
  // desk and a calm mix of all for what stands behind the one who sits there. A candle flickers on its own wherever it stands.
  function colorOnMap(look, spot, flow, t, live) {
    const x = look.effect === 'candle' ? spot.own : FOLLOWS_SCREEN.includes(look.effect) ? spot.x : along(flow, spot);
    const color = colorAt(look, x, t, live);
    const behind = FOLLOWS_SCREEN.includes(look.effect) ? Math.min(1, Math.max(0, spot.y - 1)) : 0;
    if (!behind) return color;
    const all = [0, 1, 2, 3, 4].map((i) => colorAt(look, i / 4, t, live));
    return mix(color, color.map((_, c) => all.reduce((sum, one) => sum + one[c], 0) / 5), behind);
  }

  // Screen averages come out dull and dark: lift the colour away from grey and brighten it.
  // `richness` above 1 strengthens the colour; `lift` below 1 brightens dark pictures.
  function vivid(rgb, richness = 1.7, lift = 0.5) {
    const grey = (rgb[0] + rgb[1] + rgb[2]) / 3;
    const rich = rgb.map((c) => Math.max(0, grey + (c - grey) * richness));
    const max = Math.max(...rich);
    if (max < 4) return [0, 0, 0];
    const gain = (255 * Math.min(1, max / 255) ** lift) / max;
    return rich.map((c) => Math.min(255, Math.round(c * gain)));
  }

  // sRGB to the CIE xy + brightness pair Hue expects.
  function rgbToHue(rgb) {
    const max = Math.max(...rgb);
    if (max === 0) return { xy: null, level: 0 };
    const [r, g, b] = rgb.map((c) => {
      const v = c / max;
      return v > 0.04045 ? ((v + 0.055) / 1.055) ** 2.4 : v / 12.92;
    });
    const X = r * 0.4124 + g * 0.3576 + b * 0.1805;
    const Y = r * 0.2126 + g * 0.7152 + b * 0.0722;
    const Z = r * 0.0193 + g * 0.1192 + b * 0.9505;
    const sum = X + Y + Z;
    const round = (v) => Math.round(v * 1e4) / 1e4;
    return { xy: { x: round(X / sum), y: round(Y / sum) }, level: max / 255 };
  }

  const api = {
    EFFECTS, USES_COLOR, USES_PALETTE, USES_SPEED, USES_INTENSITY, FOLLOWS_SCREEN, hexToRgb, hueToRgb, hsToHex, hexToHs, period, paletteAt,
    look, colorAt, spots, along, colorOnMap, scale, mix, vivid, rgbToHue,
  };
  if (typeof module !== 'undefined') module.exports = api; else root.Color = api;
})(this);
