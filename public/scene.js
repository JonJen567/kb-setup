// Draws the desk of whoever uses this: the screens, devices and lights this PC has, in a plain room. Things on the desk are
// drawn from above in a 1000 x 400 space and then laid on the desk top in perspective.
const Scene = (() => {
  const NS = 'http://www.w3.org/2000/svg';
  const svg = document.getElementById('scene');
  const LAMPS = 8;     // lamps drawn on the wall; any beyond that share a place
  const COLUMNS = 23;  // columns of keys
  const OFF = [58, 60, 68];
  // What its owner can choose for the picture. Each list starts with the standard one.
  const DESKS = { dark: ['#23252c', '#3b3e48', '#101115'], walnut: ['#39241a', '#63402c', '#20130c'], oak: ['#80603c', '#bb905c', '#553c22'], white: ['#a9abb5', '#e2e3e8', '#83858f'] };
  const WALLS = { dark: ['#16171c', '#1e2026'], blue: ['#111a30', '#1b2744'], warm: ['#2a1f1a', '#3b2c24'], grey: ['#444751', '#5a5d69'] };
  const DARK = { metal: 'url(#metal)', side: '#0b0b0d', top: '#2c2d33', front: '#0e0f12', foot: '#0c0c0e', body: '#2b2b30', upper: '#33343b', wheel: '#17181b', band: '#3a3c44', cup: '#1a1b1f' };
  const WHITE = { metal: 'url(#shell)', side: '#8d8f99', top: '#fbfbfc', front: '#2a2c33', foot: '#8d8f99', body: '#dcdde3', upper: '#e9e9ee', wheel: '#8d8f99', band: '#d5d6dd', cup: '#b4b6bf' };
  let gear = DARK;

  function add(tag, attrs, parent = svg) {
    const node = document.createElementNS(NS, tag);
    for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
    parent.append(node);
    return node;
  }

  const DESK = { middle: 700, back: 268, front: 446, depth: 1.34 };
  function project(u, v) {
    const near = 1 / (DESK.depth - (DESK.depth - 1) * (v / 400)); // 1 at the front edge
    const far = 1 / DESK.depth;
    return [DESK.middle + (u - 500) * near, DESK.back + (DESK.front - DESK.back) * ((near - far) / (1 - far))];
  }
  const ruler = document.createElementNS(NS, 'path');
  // Turns a path seen from above into a polygon lying on the desk, `lift` px above it.
  function onDesk(d, attrs, parent, lift = 0) {
    ruler.setAttribute('d', d);
    const length = ruler.getTotalLength();
    const points = Array.from({ length: 90 }, (_, i) => {
      const p = ruler.getPointAtLength((length * i) / 90);
      const [x, y] = project(p.x, p.y);
      return `${x.toFixed(1)},${(y - lift).toFixed(1)}`;
    });
    return add('polygon', { points: points.join(' '), ...attrs }, parent);
  }
  const box = (x, y, w, h, r) => `M${x + r} ${y}h${w - 2 * r}a${r} ${r} 0 0 1 ${r} ${r}v${h - 2 * r}a${r} ${r} 0 0 1 ${-r} ${r}`
    + `h${2 * r - w}a${r} ${r} 0 0 1 ${-r} ${-r}v${2 * r - h}a${r} ${r} 0 0 1 ${r} ${-r}z`;
  const disc = (x, y, r) => `M${x - r} ${y}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0z`;
  const css = (rgb) => `rgb(${rgb.join()})`;

  // Touch the page only when a value changed, so a still room costs no drawing.
  const seen = new WeakMap();
  function set(node, name, value) {
    let known = seen.get(node);
    if (!known) seen.set(node, known = {});
    if (known[name] === value) return;
    known[name] = value;
    node.setAttribute(name, value);
  }

  let defs, lamps, picture, washed, wash, halo, painters;
  const stopsOf = (id, n, attrs = {}) => {
    const g = add('linearGradient', { id, ...attrs }, defs);
    return Array.from({ length: n }, (_, i) => add('stop', { offset: n > 1 ? i / (n - 1) : 0, 'stop-color': '#1b1e27' }, g));
  };
  // A part that can be switched by clicking it, and how it takes its colours.
  const part = (id, paint) => { const g = add('g', { 'data-toggle': id }); if (paint) painters[id] = paint; return g; };
  const glowing = (node, strength) => (colors) => { set(node, 'fill', css(colors ? colors[0] : OFF)); set(node, 'opacity', colors ? strength : 0); };

  /* ---- The room ---- */

  function room(has) {
    const wall = WALLS[has.wall] || WALLS.dark, desk = DESKS[has.desk] || DESKS.dark;
    defs = add('defs', {});
    defs.innerHTML = `
      <filter id="soft" x="-40%" y="-80%" width="180%" height="260%"><feGaussianBlur stdDeviation="13"/></filter>
      <filter id="haze" x="-40%" y="-60%" width="180%" height="220%"><feGaussianBlur stdDeviation="34"/></filter>
      <linearGradient id="wall" x2="0" y2="1"><stop offset="0" stop-color="${wall[0]}"/><stop offset="1" stop-color="${wall[1]}"/></linearGradient>
      <linearGradient id="floor" x2="0" y2="1"><stop offset="0" stop-color="#0c0d10"/><stop offset="1" stop-color="#15161a"/></linearGradient>
      <linearGradient id="glare" x2=".7" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".15"/><stop offset=".45" stop-color="#fff" stop-opacity="0"/></linearGradient>
      <linearGradient id="top" x2="0" y2="1"><stop offset="0" stop-color="${desk[0]}"/><stop offset="1" stop-color="${desk[1]}"/></linearGradient>
      <linearGradient id="shell" x2="0" y2="1"><stop offset="0" stop-color="#f4f4f6"/><stop offset="1" stop-color="#b9bac2"/></linearGradient>
      <linearGradient id="metal" x2="0" y2="1"><stop offset="0" stop-color="#34363d"/><stop offset="1" stop-color="#1b1c20"/></linearGradient>`;
    // Three colours across the desk: what the screens show and what falls on the desk top.
    picture = stopsOf('picture', 3, { x2: 1, y2: 0.5 });
    washed = stopsOf('washed', 3, { x2: 1, y2: 0 });

    add('rect', { width: 1400, height: 410, fill: 'url(#wall)' });
    lamps = Array.from({ length: LAMPS }, (_, i) => {
      const g = add('radialGradient', { id: `lamp${i}` }, defs);
      const stops = [[0, 0.95], [0.3, 0.5], [0.65, 0.16], [1, 0]].map(([offset, o]) => add('stop', { offset, 'stop-opacity': o }, g));
      return { stops, node: add('ellipse', { cy: 110, rx: 400, ry: 290, fill: `url(#lamp${i})`, opacity: 0 }) };
    });
    for (const x of [280, 700, 1120]) add('path', { d: `M${x} 0V396`, stroke: '#000', 'stroke-opacity': 0.22, 'stroke-width': 3 }); // the joints between wall panels
    add('rect', { y: 396, width: 1400, height: 64, fill: 'url(#floor)' });
    add('rect', { y: 388, width: 1400, height: 8, fill: '#24262c' });

    halo = add('rect', { x: 400, y: 70, width: 600, height: 200, fill: 'url(#picture)', filter: 'url(#haze)', opacity: 0 });
    return halo;
  }

  function deskTop(edge) {
    const corners = [[0, 0], [1000, 0], [1000, 400], [0, 400]].map(([u, v]) => project(u, v).join());
    for (const x of [232, 1150]) add('rect', { x, y: 452, width: 18, height: 8, fill: '#0b0c0e' });
    add('polygon', { points: corners.join(' '), fill: 'url(#top)' });
    add('rect', { x: 200, y: 446, width: 1000, height: 14, fill: edge });
    wash = add('polygon', { points: corners.join(' '), fill: 'url(#washed)', opacity: 0 });
    add('path', { d: `M${corners[0]}L${corners[1]}`, stroke: '#fff', 'stroke-opacity': 0.12, 'stroke-width': 1.5 });
  }

  /* ---- On the wall ---- */

  function airConditioner(x) {
    const g = add('g', { transform: `translate(${x} 34)` });
    add('rect', { y: 10, width: 244, height: 72, rx: 16, fill: '#000', opacity: 0.35, filter: 'url(#soft)' }, g);
    add('rect', { width: 244, height: 72, rx: 16, fill: 'url(#shell)' }, g);
    add('path', { d: 'M0 50h244v6a16 16 0 0 1-16 16h-212a16 16 0 0 1-16-16z', fill: '#8d8f99' }, g);
    add('path', { d: 'M18 60h208', stroke: '#5d5f68', 'stroke-width': 4, 'stroke-linecap': 'round' }, g);
    add('circle', { cx: 222, cy: 36, r: 3.5, fill: '#30d158' }, g);
  }
  function blades(parent, x, y, r, fill) {
    const d = 'M97 86C90 62 98 28 122 13c22 4 38 18 45 35-22-1-44 14-53 42z';
    for (let i = 0; i < 6; i++) add('path', { d, fill, transform: `translate(${x} ${y}) scale(${r / 100}) translate(-100 -100) rotate(${i * 60} 100 100)` }, parent);
  }
  function vent(x, y) {
    add('circle', { cx: x, cy: y + 8, r: 50, fill: '#000', opacity: 0.35, filter: 'url(#soft)' });
    add('circle', { cx: x, cy: y, r: 50, fill: 'url(#shell)' });
    add('circle', { cx: x, cy: y, r: 40, fill: '#1a1b20' });
    blades(svg, x, y, 38, '#8d909c');
    add('circle', { cx: x, cy: y, r: 8, fill: '#c9cad1' });
  }
  function standingFan(x) {
    add('rect', { x: x - 4, y: 180, width: 8, height: 238, fill: '#4b4e58' });
    add('ellipse', { cx: x, cy: 424, rx: 46, ry: 10, fill: '#33353d' });
    add('circle', { cx: x, cy: 168, r: 62, fill: '#1a1b20', stroke: '#6a6d79', 'stroke-width': 4 });
    blades(svg, x, 168, 52, '#7d808d');
    add('circle', { cx: x, cy: 168, r: 10, fill: '#c9cad1' });
  }
  // Panels on the wall, from left to right as they hang: each column of the honeycomb takes the next ones.
  function wallPanels(count, x0, y0, small) {
    const r = small || count > 12 ? 23 : 32, [dx, dy] = [r * 1.56, r * 1.8];
    const rows = count > 6 && !small ? 3 : 2, n = Math.min(count, 18);
    const shapes = Array.from({ length: n }, (_, i) => {
      const column = Math.floor(i / rows), [x, y] = [x0 + column * dx, y0 + (i % rows) * dy + (column % 2) * (dy / 2)];
      const d = Array.from({ length: 6 }, (__, k) => `${(x + (r - 2) * Math.cos((k * Math.PI) / 3)).toFixed(1)},${(y + (r - 2) * Math.sin((k * Math.PI) / 3)).toFixed(1)}`).join(' ');
      return { d, order: i };
    });
    const g = part('panels', (colors) => shapes.forEach((s, i) => {
      const c = css(colors ? colors[Math.floor((i / n) * colors.length)] : OFF);
      set(s.node, 'fill', c); set(s.glow, 'fill', c); set(s.glow, 'opacity', colors ? 0.5 : 0);
    }));
    for (const s of shapes) s.glow = add('polygon', { points: s.d, filter: 'url(#soft)' }, g);
    for (const s of shapes) s.node = add('polygon', { points: s.d, stroke: '#0b0c10', 'stroke-width': 2, 'stroke-linejoin': 'round' }, g);
  }

  /* ---- The screens ---- */

  // The width and height each gets on the desk, as they really are: wide, normal or standing on their side.
  function sizes(list, room) {
    const all = list.map(([w, h]) => (w >= h ? [Math.min(2.7, w / h) * 176, 176] : [(w / h) * 226, 226]));
    const total = all.reduce((sum, [w]) => sum + w, 0) + (all.length - 1) * 14;
    const fit = Math.min(1, room / total);
    return all.map(([w, h]) => [w * fit, h * Math.max(fit, 0.72)]);
  }
  function screen(number, x, w, h, bottom, stand) {
    // The outer side of a screen away from the middle is nearer, so it looks larger.
    const turn = Math.max(-1, Math.min(1, (x + w / 2 - DESK.middle) / 380)) * 0.07;
    const corners = (inset) => {
      const tall = (side) => h * (1 + turn * side) - 2 * inset;
      const edge = (side) => { const y = bottom - h / 2; const t = tall(side); return [y - t / 2, y + t / 2]; };
      const [[lt, lb], [rt, rb]] = [edge(-1), edge(1)];
      return `M${x + inset} ${lt}L${x + w - inset} ${rt}V${rb}L${x + inset} ${lb}z`;
    };
    if (stand) {
      const c = x + w / 2;
      add('path', { d: `M${c - 17} ${bottom - 14}h34l6 44h-46z`, fill: '#17181b' });
      add('ellipse', { cx: c, cy: bottom + 30, rx: Math.min(78, w * 0.3), ry: 9, fill: '#1d1e22' });
    }
    add('path', { d: corners(0), fill: '#111215', stroke: '#111215', 'stroke-width': 6, 'stroke-linejoin': 'round' });
    const clip = add('clipPath', { id: `screen${number}` }, defs);
    add('path', { d: corners(4) }, clip);
    const g = add('g', { 'clip-path': `url(#screen${number})` });
    const top = bottom - h;
    add('rect', { x, y: top - 20, width: w, height: h + 40, fill: 'url(#picture)', opacity: 0.92 }, g);
    const hills = (low, high, o) => add('path', { d: `M${x} ${top + h * low}Q${x + w * 0.2} ${top + h * high} ${x + w * 0.42} ${top + h * (low - 0.04)}T${x + w * 0.74} ${top + h * (low - 0.1)}T${x + w} ${top + h * (low - 0.04)}V${bottom + 20}H${x}z`, fill: '#05060a', opacity: o }, g);
    hills(0.68, 0.46, 0.35);
    hills(0.84, 0.66, 0.5);
    add('rect', { x, y: top - 20, width: w, height: h + 40, fill: 'url(#glare)' }, g);
  }
  function laptopBase(x, w, colors) {
    const near = 1 / DESK.depth, u = (px) => 500 + (px - DESK.middle) / near;
    const [a, b] = [u(x - 2), u(x + w + 2)];
    onDesk(box(a, 30, b - a, 170, 14), { fill: '#16171a' }, svg);
    onDesk(box(a, 30, b - a, 168, 14), { fill: '#3a3c44' }, svg, 4);
    onDesk(box(a + 22, 46, b - a - 44, 84, 5), { fill: '#17181c' }, svg, 4);
    onDesk(box((a + b) / 2 - 46, 138, 92, 50, 6), { fill: '#31333a' }, svg, 4);
    return [a, b];
  }

  /* ---- On and beside the desk ---- */

  function mousepad() {
    let glow, edge;
    const light = (c) => { glowing(glow, 0.85)(c); set(edge, 'fill', css(c ? c[0] : OFF)); };
    const g = part('mousepad', light);
    glow = onDesk(box(70, 108, 870, 272, 20), { filter: 'url(#soft)' }, g);
    edge = onDesk(box(70, 108, 870, 272, 20), {}, g);
    onDesk(box(75, 113, 860, 262, 16), { fill: '#19191b' }, g);
  }
  // Full size, without the number keys, or small.
  function keyboard(size) {
    const [columns, rows] = { compact: [18, 6], small: [15, 5] }[size] || [COLUMNS, 6];
    const w = columns * 20.2 + 15.4, h = rows * 22.8 + 13.2, x0 = size === 'compact' || size === 'small' ? 610 - w : 170, y0 = 274 - h;
    const light = stopsOf('keylight', columns);
    let glow, keys;
    const g = part('keyboard', (colors) => {
      keys.forEach((k, i) => { const c = css(colors ? colors[Math.floor(((i + 0.5) / columns) * colors.length)] : OFF); set(k, 'fill', c); set(light[i], 'stop-color', c); });
      set(glow, 'opacity', colors ? 0.6 : 0);
    });
    glow = onDesk(box(x0, y0, w, h, 12), { fill: 'url(#keylight)', filter: 'url(#soft)' }, g);
    onDesk(box(x0, y0 + 2, w, h + 2, 9), { fill: gear.foot }, g);
    onDesk(box(x0, y0, w, h, 9), { fill: gear.body }, g, 4);
    keys = Array.from({ length: columns }, (_, c) => {
      const column = add('g', {}, g);
      for (let r = 0; r < rows; r++) {
        const [x, y] = [x0 + 9 + c * 20.2, y0 + 9 + r * 22.8];
        const quad = [[x, y], [x + 16, y], [x + 16, y + 18], [x, y + 18]].map(([u, v]) => { const [px, py] = project(u, v); return `${px.toFixed(1)},${(py - 4).toFixed(1)}`; });
        add('polygon', { points: quad.join(' ') }, column);
      }
      return column;
    });
  }
  function mouse() {
    let logo, glow;
    const g = part('mouse', (c) => { glowing(glow, 0.45)(c); set(logo, 'fill', css(c ? c[0] : OFF)); });
    glow = onDesk(box(690, 176, 70, 124, 32), { filter: 'url(#soft)' }, g);
    onDesk(box(694, 182, 62, 112, 30), { fill: gear.foot }, g);
    onDesk(box(695, 176, 60, 112, 29), { fill: gear.upper }, g, 7);
    onDesk(box(720, 192, 10, 26, 5), { fill: gear.wheel }, g, 7);
    logo = onDesk(disc(725, 252, 11), {}, g, 7);
  }
  // For PlayStation 5 in white, for PlayStation 4 in black, or with the sticks of an Xbox controller.
  function controller(kind) {
    const xbox = kind === 'xbox', white = kind !== 'xbox' && kind !== 'ps4';
    const bar = 'M822 176h70l-4 36q-31 10-62 0z';
    const shell = 'M796 184q24-20 48-10h26q24-10 48 10 22 60 14 108-14 24-34 0l-16-28h-50l-16 28q-20 24-34 0-8-48 14-108z';
    let glow, edge;
    const g = part('controller', (c) => { glowing(glow, 0.8)(c); set(edge, 'stroke', css(c ? c[0] : OFF)); });
    glow = onDesk(box(806, 160, 102, 66, 12), { filter: 'url(#soft)' }, g);
    onDesk(shell, { fill: white ? '#6f7079' : '#0c0c0e' }, g);
    onDesk(shell, { fill: white ? '#dfe0e7' : '#34363d' }, g, 6);
    edge = onDesk(xbox ? disc(857, 196, 9) : bar, { 'stroke-width': xbox ? 4 : 5, 'stroke-linejoin': 'round', fill: white ? '#f5f5f8' : '#1b1c20' }, g, 6);
    for (const [x, y] of xbox ? [[824, 214], [878, 250]] : [[834, 250], [880, 250]]) onDesk(disc(x, y, 11), { fill: white ? '#29292d' : '#141518' }, g, 9);
    if (xbox) { onDesk('M832 240h8v8h8v8h-8v8h-8v-8h-8v-8h8z', { fill: '#141518' }, g, 8); for (const [x, y] of [[892, 204], [892, 226], [880, 215], [904, 215]]) onDesk(disc(x, y, 5), { fill: '#141518' }, g, 8); }
  }
  // Kinds: with three fans in front, closed with a line of light, small, or with a lit logo as HP's.
  function tower(kind) {
    const logo = kind === 'logo';
    let glow, light;
    const g = part('tower', (c) => { glowing(glow, 0.55)(c); set(light, 'stroke', css(c ? c[0] : OFF)); if (!logo) set(light, 'stroke-opacity', c ? 1 : 0.5); });
    const y0 = kind === 'small' ? 344 : 252;
    add('path', { d: `M1226 ${y0 - 12}L1204 ${y0 + 2}V460H1226z`, fill: gear.side }, g);
    add('path', { d: `M1204 ${y0 + 2}L1226 ${y0 - 12}H1376L1362 ${y0 + 2}z`, fill: gear.top }, g);
    add('rect', { x: 1214, y: y0, width: 154, height: 464 - y0, rx: 6, fill: gear.metal }, g);
    if (kind === 'small' || kind === 'plain') {
      const line = kind === 'small' ? 'M1238 440H1344' : 'M1240 272V444';
      glow = add('path', { d: line, stroke: '#000', 'stroke-width': 14, filter: 'url(#soft)' }, g);
      const under = glow;
      painters.tower = (c) => { set(under, 'stroke', css(c ? c[0] : OFF)); set(under, 'opacity', c ? 0.6 : 0); set(light, 'stroke', css(c ? c[0] : OFF)); };
      light = add('path', { d: line, fill: 'none', 'stroke-width': 5, 'stroke-linecap': 'round' }, g);
      add('circle', { cx: 1344, cy: y0 + 20, r: 5, fill: 'none', stroke: '#6a6d79', 'stroke-width': 2 }, g);
      return;
    }
    if (logo) {
      glow = add('path', { d: 'M1291 300L1329 338L1291 376L1253 338Z', filter: 'url(#soft)' }, g);
      light = add('path', { d: 'M1291 312L1317 338L1291 364L1265 338Z', fill: 'none', 'stroke-width': 8, 'stroke-linejoin': 'round' }, g);
    } else {
      glow = add('rect', { x: 1232, y: 274, width: 118, height: 180, rx: 12, filter: 'url(#soft)' }, g);
      add('rect', { x: 1228, y: 268, width: 126, height: 188, rx: 8, fill: gear.front }, g);
      light = add('path', { d: 'M1291 280a28 28 0 1 0 .01 0M1291 346a28 28 0 1 0 .01 0M1291 412a28 28 0 1 0 .01 0', fill: 'none', 'stroke-width': 5 }, g);
      for (const y of [308, 374, 440]) add('circle', { cx: 1291, cy: y, r: 6, fill: '#2c2d33' }, g);
    }
  }
  function headset(x) {
    let glow, rings;
    const g = part('headset', (c) => { glowing(glow, 0.5)(c); set(rings, 'stroke', css(c ? c[0] : OFF)); });
    glow = add('ellipse', { cx: x, cy: 246, rx: 42, ry: 26, filter: 'url(#soft)' }, g);
    add('path', { d: `M${x} 190v104M${x - 24} 296h48`, stroke: '#24262b', 'stroke-width': 8, 'stroke-linecap': 'round' }, g);
    add('path', { d: `M${x - 32} 242v-16a32 34 0 0 1 64 0v16`, fill: 'none', stroke: gear.band, 'stroke-width': 9, 'stroke-linecap': 'round' }, g);
    for (const s of [-1, 1]) add('rect', { x: x + s * 33 - 10, y: 228, width: 20, height: 40, rx: 9, fill: gear.cup }, g);
    rings = add('path', { d: `M${x - 44} 238v20M${x + 44} 238v20`, 'stroke-width': 4, 'stroke-linecap': 'round' }, g);
  }
  function speakers(left, right) {
    const glows = [], rings = [];
    const g = part('speakers', (c) => { glows.forEach((n) => glowing(n, 0.5)(c)); rings.forEach((n) => set(n, 'stroke', css(c ? c[0] : OFF))); });
    for (const x of [left, right]) {
      glows.push(add('rect', { x: x - 26, y: 180, width: 52, height: 110, filter: 'url(#soft)' }, g));
      add('rect', { x: x - 25, y: 178, width: 50, height: 112, rx: 8, fill: gear.metal }, g);
      add('circle', { cx: x, cy: 202, r: 9, fill: '#0c0d10' }, g);
      add('circle', { cx: x, cy: 250, r: 17, fill: '#0c0d10' }, g);
      rings.push(add('circle', { cx: x, cy: 250, r: 19, fill: 'none', 'stroke-width': 3 }, g));
    }
  }
  function microphone(x) {
    add('ellipse', { cx: x, cy: 330, rx: 34, ry: 8, fill: '#131417' });
    add('path', { d: `M${x} 328v-40M${x - 14} 276q14 16 28 0`, stroke: '#26282e', 'stroke-width': 6, fill: 'none' });
    add('rect', { x: x - 15, y: 204, width: 30, height: 76, rx: 15, fill: gear.metal });
    add('path', { d: `M${x - 15} 244h30`, stroke: '#0c0d10', 'stroke-width': 3 });
  }
  // A light strip along the back of the desk, shining up the wall.
  function strip() {
    const light = stopsOf('striplight', COLUMNS);
    let glow, line;
    const g = part('strip', (colors) => {
      light.forEach((s, i) => set(s, 'stop-color', css(colors ? colors[Math.floor(((i + 0.5) / COLUMNS) * colors.length)] : OFF)));
      set(glow, 'opacity', colors ? 0.75 : 0); set(line, 'opacity', colors ? 1 : 0.4);
    });
    glow = add('rect', { x: 316, y: 150, width: 768, height: 116, fill: 'url(#striplight)', filter: 'url(#haze)' }, g);
    line = add('rect', { x: 328, y: 262, width: 744, height: 5, rx: 2.5, fill: 'url(#striplight)' }, g);
  }

  // `has` says what there is: screens as [width, height], laptop, and each part as true, false or a number.
  let built = '';
  function build(has) {
    const key = JSON.stringify(has);
    if (key === built) return;
    built = key;
    svg.replaceChildren();
    painters = {};
    gear = has.gear === 'white' ? WHITE : DARK;
    room(has);
    // What moves the air hangs on the left. Panels go there too when that wall is free. The top right corner belongs to the switch.
    const air = has.ac || has.fan || has.vent;
    if (has.panels) wallPanels(has.panels, air ? 1120 : 78, air ? 112 : 56, air);
    if (has.ac) airConditioner(64);
    if (has.vent) vent(has.ac || has.fan ? (has.panels ? 352 : 1250) : 170, has.ac || has.fan ? (has.panels ? 70 : 150) : 104);
    if (has.fan) standingFan(186);
    if (has.strip) strip();
    deskTop((DESKS[has.desk] || DESKS.dark)[2]);

    const list = has.screens.length ? has.screens : [];
    const all = sizes(list, has.speakers ? 600 : 740);
    const total = all.reduce((sum, [w]) => sum + w, 0) + (all.length - 1) * 14;
    let x = DESK.middle - total / 2;
    const [left, right] = all.length ? [x, x + total] : [560, 840];
    for (const [name, value] of [['x', left], ['width', right - left]]) halo.setAttribute(name, value);
    all.forEach(([w, h], i) => {
      const own = has.laptop && i === 0;
      if (own) { laptopBase(x, w); screen(i, x, w, h, 274, false); } else screen(i, x, w, h, 254, true);
      x += w + 14;
    });
    if (has.speakers) speakers(left - 44, right + 44);
    if (has.headset) headset(has.speakers ? Math.min(right + 134, 1146) : Math.min(right + 60, 1070));
    if (has.tower) tower(has.pc);
    if (has.mousepad) mousepad();
    if (has.keyboard) keyboard(has.keys);
    if (has.mouse) mouse();
    if (has.controller) controller(has.pad);
    if (has.microphone) microphone(Math.max(290, left - (has.speakers ? 110 : 60)));
  }

  // `shown` maps each part to its colours, or null when dark. `lampColors` holds one entry per lamp in the same form.
  function draw(shown, lampColors) {
    if (!built) return;
    for (const [id, paint] of Object.entries(painters)) paint(shown[id]);
    const across = shown.keyboard || shown.strip || shown.mousepad || shown.mouse || shown.panels || lampColors.find(Boolean) && lampColors.filter(Boolean);
    [0, 0.5, 1].forEach((x, i) => {
      const c = across ? css(across[Math.round(x * (across.length - 1))]) : css([38, 42, 54]);
      set(picture[i], 'stop-color', c);
      set(washed[i], 'stop-color', c);
    });
    set(wash, 'opacity', across ? 0.28 : 0);
    set(halo, 'opacity', across ? 0.55 : 0.12);

    const places = Math.min(LAMPS, lampColors.length);
    lamps.forEach(({ node, stops }, i) => {
      const c = i < places ? lampColors[i] : null;
      set(node, 'opacity', c ? 0.72 : 0);
      if (!c) return;
      set(node, 'cx', Math.round(places === 1 ? 980 : 170 + (1060 * i) / (places - 1)));
      stops.forEach((s) => set(s, 'stop-color', css(c)));
    });
  }

  return { svg, build, draw };
})();

// Small pictures for the scene tiles.
const SceneArt = (() => {
  const W = 320, H = 210;
  const svg = (body) => `<svg viewBox="0 0 ${W} ${H}" preserveAspectRatio="xMidYMid slice" aria-hidden="true">${body}</svg>`;
  // A gradient; `stops` are [offset, colour, opacity].
  const ramp = (id, stops, across = false) => `<linearGradient id="${id}" ${across ? 'x2="1" y2="0"' : 'x2="0" y2="1"'}>${stops.map(([o, c, a = 1]) => `<stop offset="${o}" stop-color="${c}" stop-opacity="${a}"/>`).join('')}</linearGradient>`;
  const glow = (id, c, middle = 1) => `<radialGradient id="${id}"><stop offset="0" stop-color="${c}" stop-opacity="${middle}"/><stop offset="1" stop-color="${c}" stop-opacity="0"/></radialGradient>`;
  const all = (id) => `<rect width="${W}" height="${H}" fill="url(#${id})"/>`;
  // The same "chance" every time, so the pictures never change.
  const chance = (seed) => () => { seed = (seed * 16807) % 2147483647; return seed / 2147483647; };
  const pines = (base, tall, count, seed, colour) => {
    const r = chance(seed);
    let d = `M0 ${H}V${base}`;
    for (let i = 0; i < count; i++) {
      const x = ((i + 0.5) / count) * W + (r() - 0.5) * 12, h = tall * (0.65 + r() * 0.5), w = h * 0.2;
      for (let k = 0; k < 3; k++) { const y = base - h + h * k * 0.27; d += `M${x} ${y}L${x + w * (0.62 + k * 0.3)} ${y + h * 0.44}H${x - w * (0.62 + k * 0.3)}z`; }
    }
    return `<path d="M0 ${base - 6}H${W}V${H}H0z${d}" fill="${colour}"/>`;
  };
  const stars = (seed, count, low) => { const r = chance(seed); return Array.from({ length: count }, () => `<circle cx="${(r() * W).toFixed()}" cy="${(r() * low).toFixed()}" r="${(0.5 + r() * 0.9).toFixed(1)}" fill="#fff" opacity="${(0.35 + r() * 0.6).toFixed(2)}"/>`).join(''); };

  const sunset = svg(`${ramp('a1', [[0, '#3b1a78'], [0.35, '#b02a8c'], [0.62, '#ff5a4a'], [0.75, '#ffb35c']])}${ramp('a2', [[0, '#e2475a'], [0.4, '#7a2470'], [1, '#1f0f3d']])}${glow('a3', '#ffe6a3', 0.95)}
    ${all('a1')}<circle cx="196" cy="126" r="96" fill="url(#a3)"/><circle cx="196" cy="122" r="31" fill="#fff0c4"/>
    <path d="M0 132Q40 106 88 118T170 132z" fill="#6b1f66"/><path d="M228 132Q266 112 320 120V132z" fill="#7d2468"/>
    <rect y="131" width="320" height="79" fill="url(#a2)"/>
    <path d="M166 138h60M174 146h46M160 155h74M180 164h38M168 174h56M184 184h28" stroke="#ffd9a0" stroke-width="3" stroke-linecap="round" opacity=".8"/>`);

  const ocean = svg(`${ramp('b1', [[0, '#38e0ff'], [0.35, '#0a86f0'], [1, '#051a5c']])}${ramp('b2', [[0, '#fff', 0.5], [1, '#fff', 0]])}
    ${all('b1')}<path d="M70 0H110L60 210H-30zM150 0H172L166 210H120zM214 0H262L330 210H246z" fill="url(#b2)" opacity=".55"/>
    <path d="M0 0H320V16Q290 28 260 17T200 18T140 17T80 19T0 16z" fill="#c9faff" opacity=".75"/>
    <g fill="#04144a"><path d="M196 96q26-20 54 0-28 20-54 0l-17-13v26z"/><path d="M96 70q15-12 32 0-17 12-32 0l-10-8v16z" opacity=".7"/><path d="M132 98q12-9 25 0-13 9-25 0l-8-6v12z" opacity=".55"/></g>
    <path d="M0 210V168Q40 146 84 170T170 176T250 160T320 172V210z" fill="#030d38"/>
    <path d="M36 172q-10-22 2-40M52 172q8-18-2-34M282 168q-10-26 4-46M268 166q6-16-4-30" stroke="#030d38" stroke-width="6" stroke-linecap="round" fill="none"/>
    <g fill="none" stroke="#d5fbff" stroke-width="2" opacity=".8"><circle cx="262" cy="74" r="5"/><circle cx="270" cy="56" r="3.500"/><circle cx="264" cy="42" r="2.500"/></g>`);

  const forest = svg(`${ramp('c1', [[0, '#f2f7a0'], [0.4, '#9ee04a'], [1, '#128a4a']])}${glow('c2', '#fffde0', 0.95)}
    ${all('c1')}<circle cx="214" cy="46" r="90" fill="url(#c2)"/>
    ${pines(112, 62, 15, 7, '#5cbf4e')}${pines(146, 88, 10, 21, '#1f8a45')}${pines(190, 124, 7, 5, '#0a4a30')}`);

  const aurora = svg(`${ramp('d1', [[0, '#040a24'], [1, '#0c3050']])}${ramp('d2', [[0, '#9b2bff', 0], [0.35, '#a24bff', 0.75], [0.7, '#00d2ff', 0.85], [1, '#00ff9a', 0]])}${ramp('d3', [[0, '#00c2ff', 0], [0.4, '#1ee8d0', 0.8], [0.85, '#4dff9a', 0.95], [1, '#00ff8a', 0]])}
    <filter id="d4" x="-10%" y="-10%" width="120%" height="120%"><feGaussianBlur stdDeviation="5"/></filter>
    ${all('d1')}${stars(11, 46, 130)}
    <g filter="url(#d4)"><path d="M-10 20Q60 -10 120 34T240 24T330 0V96Q270 112 220 106T110 120T-10 96z" fill="url(#d2)"/><path d="M-10 70Q50 34 112 74T214 78T330 40V118Q270 140 208 138T96 146T-10 130z" fill="url(#d3)"/></g>
    <path d="M0 210V164L46 128 84 156 138 112 186 158 232 130 278 162 320 138V210z" fill="#061426"/><path d="M138 112l17 17-11 5-9-5-10 6zM46 128l12 9-9 4-8-4z" fill="#b6fff0" opacity=".7"/>`);

  const campfire = svg(`${ramp('e1', [[0, '#120c1c'], [1, '#3d1408']])}${glow('e2', '#ff8a2a', 0.95)}${ramp('e3', [[0, '#ff4a0a'], [0.6, '#ff8c1f'], [1, '#ffd066']])}
    ${all('e1')}${stars(5, 24, 80)}${pines(158, 104, 9, 33, '#0b0710')}<circle cx="160" cy="132" r="150" fill="url(#e2)" opacity=".75"/>
    <path d="M0 172Q80 160 160 166T320 172V210H0z" fill="#1c0a06"/>
    <path d="M160 46Q168 74 188 94T204 138Q202 170 160 172Q118 170 116 136Q116 114 132 98Q134 114 144 116Q140 76 160 46z" fill="url(#e3)"/>
    <path d="M162 94Q168 112 180 124T184 150Q180 168 160 168Q138 168 138 146Q138 132 148 122Q152 134 158 132Q154 110 162 94z" fill="#ffe9a8"/>
    <path d="M112 178L208 162M112 162L208 178" stroke="#5a2a14" stroke-width="13" stroke-linecap="round"/>
    <g fill="#ffc46b"><circle cx="120" cy="74" r="2.500"/><circle cx="206" cy="66" r="2"/><circle cx="188" cy="38" r="2.500"/><circle cx="138" cy="34" r="1.800"/><circle cx="222" cy="98" r="1.800"/></g>`);

  const movie = svg(`${ramp('f1', [[0, '#1b0f2a'], [1, '#08060f']])}${ramp('f2', [[0, '#3a56b0'], [0.45, '#b2609a'], [0.8, '#ff9a5a'], [1, '#ffd08a']])}${ramp('f3', [[0, '#ffb98a', 0.5], [1, '#ffb98a', 0]])}
    ${all('f1')}<path d="M44 24H276V124H44z" fill="url(#f2)"/><circle cx="196" cy="94" r="15" fill="#fff0cc"/><path d="M44 124V104Q90 80 130 100T210 98T276 92V124z" fill="#2a1840"/>
    <path d="M44 124H276L330 210H-10z" fill="url(#f3)"/>
    <path d="M44 24H276V124H44z" fill="none" stroke="#ffffff30" stroke-width="2"/>
    <g fill="#050409">${[10, 62, 114, 166, 218, 270].map((x) => `<rect x="${x}" y="152" width="42" height="70" rx="13"/>`).join('')}</g>
    <g fill="#000">${[-18, 46, 110, 174, 238, 302].map((x) => `<rect x="${x}" y="178" width="54" height="60" rx="16"/>`).join('')}</g>`);

  const focus = svg(`${ramp('g1', [[0, '#8b93a6'], [1, '#5b6275']])}${ramp('g2', [[0, '#fffaf0', 0.98], [1, '#fff4df', 0.3]])}${glow('g3', '#fffdf6', 1)}
    ${all('g1')}<path d="M128 74L196 74L286 168H38z" fill="url(#g2)"/><ellipse cx="162" cy="168" rx="150" ry="34" fill="url(#g3)"/>
    <rect y="168" width="320" height="42" fill="#3a3f4d"/><ellipse cx="162" cy="172" rx="126" ry="12" fill="#fff6e4" opacity=".75"/>
    <path d="M258 170V108L196 44" stroke="#23262f" stroke-width="7" stroke-linecap="round" stroke-linejoin="round" fill="none"/><rect x="232" y="164" width="52" height="9" rx="4.500" fill="#23262f"/>
    <path d="M196 40L128 74H200z" fill="#23262f" stroke="#23262f" stroke-width="8" stroke-linejoin="round"/>
    <path d="M96 168l46-9 20 5 20-5 46 9-46-3-20 5-20-5z" fill="#fff"/>`);

  const party = svg(`${ramp('h1', [[0, '#1a0b3a'], [1, '#3d0a4a']])}${['#ff1a7a', '#ffc21a', '#16d8ff', '#9a4bff', '#33ff99'].map((c, i) => ramp(`h${i + 2}`, [[0, c, 0.95], [1, c, 0]])).join('')}${glow('h9', '#fff', 0.8)}
    ${all('h1')}<g style="mix-blend-mode:screen"><path d="M156 62L-30 210H60z" fill="url(#h2)"/><path d="M158 62L70 210H138z" fill="url(#h3)"/><path d="M162 62L172 210H232z" fill="url(#h4)"/><path d="M164 62L262 210H350z" fill="url(#h5)"/><path d="M160 62L128 210H180z" fill="url(#h6)"/></g>
    <path d="M160 0V34" stroke="#cfd4ff" stroke-width="2"/><circle cx="160" cy="62" r="60" fill="url(#h9)" opacity=".5"/><circle cx="160" cy="62" r="29" fill="#b9bfe8"/>
    <path d="M133 52H187M131 62H189M133 72H187M139 82H181M139 42H181M160 33V91M148 35Q136 62 148 89M172 35Q184 62 172 89" stroke="#4a4580" stroke-width="2" fill="none"/><path d="M144 43h9v8h-9zM163 53h9v8h-9z" fill="#fff"/>
    <path d="M0 210V186q12-22 24 0q10-30 24-2q12-20 26 2q10-34 26-4q12-18 24 4q12-28 26-2q10-20 24 2q12-32 26-2q12-20 24 2q10-26 26-2q12-20 24 2q10-24 26-2q10-14 20 2V210z" fill="#0a0316"/>`);

  // Laid over the colours of a scene the user saved.
  const own = svg(`${glow('k1', '#fff', 0.7)}<circle cx="232" cy="62" r="78" fill="url(#k1)"/><circle cx="232" cy="62" r="20" fill="#fff" opacity=".85"/>
    <path d="M0 210V118Q60 84 120 116T240 112T320 96V210z" fill="#05060a" opacity=".28"/><path d="M0 210V154Q70 122 140 152T320 136V210z" fill="#05060a" opacity=".42"/>`);

  return { sunset, ocean, forest, aurora, campfire, movie, focus, party, own };
})();
