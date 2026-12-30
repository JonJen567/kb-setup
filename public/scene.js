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
  const DARK = { metal: 'url(#metal)', face: 'url(#face)', side: '#0b0b0d', lit: '#26282f', line: '#0c0c0e', top: '#2c2d33', front: '#0e0f12', foot: '#0c0c0e', body: '#2b2b30', upper: '#33343b', wheel: '#17181b', band: '#3a3c44', cup: '#1a1b1f' };
  const WHITE = { metal: 'url(#shell)', face: 'url(#whiteface)', side: '#8d8f99', lit: '#d9dae0', line: '#c4c6ce', top: '#fbfbfc', front: '#2a2c33', foot: '#8d8f99', body: '#dcdde3', upper: '#e9e9ee', wheel: '#8d8f99', band: '#d5d6dd', cup: '#b4b6bf' };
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
  // `at` places a part drawn in its own small space: [x, y, scale, turn in degrees, and the point it turns around].
  const spot = ([x0, y0, size = 1, turn = 0, cx = 0, cy = 0], x, y) => {
    const a = (turn * Math.PI) / 180, [dx, dy] = [x - cx, y - cy];
    return project(x0 + (cx + dx * Math.cos(a) - dy * Math.sin(a)) * size, y0 + (cy + dx * Math.sin(a) + dy * Math.cos(a)) * size);
  };
  const moved = ([x, y, ...rest], dx, dy) => [x + dx, y + dy, ...rest];
  // Walking along a path is slow, so each outline is walked once and kept.
  const outlines = new Map();
  function outline(d) {
    if (!outlines.has(d)) {
      ruler.setAttribute('d', d);
      const length = ruler.getTotalLength(), count = Math.round(Math.min(420, Math.max(24, length / 5)));
      outlines.set(d, Array.from({ length: count }, (_, i) => { const p = ruler.getPointAtLength((length * i) / count); return [p.x, p.y]; }));
    }
    return outlines.get(d);
  }
  function sample(d, at = [0, 0, 1]) {
    return outline(d).map(([x, y]) => spot(at, x, y));
  }
  const points = (list, lift = 0) => list.map(([x, y]) => `${x.toFixed(1)},${(y - lift).toFixed(1)}`).join(' ');
  function onDesk(d, attrs, parent, lift = 0, at) {
    return add('polygon', { points: points(sample(d, at), lift), ...attrs }, parent);
  }
  // Something `height` px tall standing on the desk: its sides, then its top, which is returned.
  function solid(d, side, top, parent, height, at, base = 0) {
    const ring = sample(d, at);
    const walls = add('g', { fill: side, stroke: side, 'stroke-width': 2.2, 'stroke-linejoin': 'round' }, parent);
    for (let lift = base; lift < base + height; lift += 2) add('polygon', { points: points(ring, lift) }, walls);
    return add('polygon', { points: points(ring, base + height), fill: top }, parent);
  }
  // A line on the desk through points seen from above.
  function trace(list, lift = 0, at = [0, 0, 1]) {
    return list.map(([u, v, own = lift], i) => { const [x, y] = spot(at, u, v); return `${i ? 'L' : 'M'}${x.toFixed(1)},${(y - own).toFixed(1)}`; }).join('');
  }
  const nearAt = (v) => 1 / (DESK.depth - (DESK.depth - 1) * (v / 400));
  const deskU = (x, v) => 500 + (x - DESK.middle) / nearAt(v);   // where a point of the picture lies on the desk, seen from above
  // Upright things run away from the viewer towards the same point as the sides of the desk, far above its middle.
  const VANISH = (() => { const [a, b] = [project(0, 400), project(0, 0)]; return [DESK.middle, a[1] + ((b[1] - a[1]) * (DESK.middle - a[0])) / (b[0] - a[0])]; })();
  const away = ([x, y], t) => [x + (VANISH[0] - x) * t, y + (VANISH[1] - y) * t];
  const poly = (list) => list.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(' ');
  // An upright box: its front from x0 to x1 and y0 to y1, `deep` of the way to the vanishing point. The side that faces the middle shows.
  function upright(x0, x1, y0, y1, deep) {
    const edge = (x0 + x1) / 2 > DESK.middle ? x0 : x1;
    return {
      front: [[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
      side: [[edge, y0], away([edge, y0], deep), away([edge, y1], deep), [edge, y1]],
      top: [[x0, y0], [x1, y0], away([x1, y0], deep), away([x0, y0], deep)],
      shade: edge === x0 ? gear.lit : gear.side,   // the light comes from the left
    };
  }
  // Boxes and ovals seen from above. Their outlines are worked out here, which is much quicker than walking along the path.
  const shape = (name, make) => { if (!outlines.has(name)) outlines.set(name, make()); return name; };
  const arc = (x, y, rx, ry, from, to, count) => Array.from({ length: count }, (_, i) => { const a = from + ((to - from) * i) / (count - 1); return [x + rx * Math.cos(a), y + ry * Math.sin(a)]; });
  const box = (x, y, w, h, r) => shape(`box ${[x, y, w, h, r]}`, () => [[x + w - r, y + r, -1], [x + w - r, y + h - r, 0], [x + r, y + h - r, 1], [x + r, y + r, 2]]
    .flatMap(([cx, cy, quarter]) => arc(cx, cy, r, r, (quarter * Math.PI) / 2, ((quarter + 1) * Math.PI) / 2, r > 8 ? 9 : 5)));
  const oval = (x, y, rx, ry) => shape(`oval ${[x, y, rx, ry]}`, () => { const count = Math.round(Math.min(64, Math.max(16, rx * 2.4))); return arc(x, y, rx, ry, 0, 2 * Math.PI, count + 1).slice(0, count); });
  const disc = (x, y, r) => oval(x, y, r, r);
  const css = (rgb) => `rgb(${rgb.join()})`;
  const mix = (a, b, share) => a.map((v, i) => Math.round(v + (b[i] - v) * share));

  // Touch the page only when a value changed, so a still room costs no drawing.
  const seen = new WeakMap();
  function set(node, name, value) {
    let known = seen.get(node);
    if (!known) seen.set(node, known = {});
    if (known[name] === value) return;
    known[name] = value;
    node.setAttribute(name, value);
  }

  let defs, lamps, picture, washed, wash, washing, halo, painters, tinted;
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
    shades = 0;
    defs.innerHTML = `
      <filter id="soft" x="-40%" y="-80%" width="180%" height="260%"><feGaussianBlur stdDeviation="13"/></filter>
      <filter id="haze" x="-40%" y="-60%" width="180%" height="220%"><feGaussianBlur stdDeviation="34"/></filter>
      <linearGradient id="wall" x2="0" y2="1"><stop offset="0" stop-color="${wall[0]}"/><stop offset="1" stop-color="${wall[1]}"/></linearGradient>
      <linearGradient id="floor" x2="0" y2="1"><stop offset="0" stop-color="#0c0d10"/><stop offset="1" stop-color="#15161a"/></linearGradient>
      <linearGradient id="glare" x2=".7" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".15"/><stop offset=".45" stop-color="#fff" stop-opacity="0"/></linearGradient>
      <linearGradient id="top" x2="0" y2="1"><stop offset="0" stop-color="${desk[0]}"/><stop offset="1" stop-color="${desk[1]}"/></linearGradient>
      <linearGradient id="shell" x2="0" y2="1"><stop offset="0" stop-color="#f4f4f6"/><stop offset="1" stop-color="#b9bac2"/></linearGradient>
      <linearGradient id="metal" x2="0" y2="1"><stop offset="0" stop-color="#34363d"/><stop offset="1" stop-color="#1b1c20"/></linearGradient>
      <linearGradient id="face" x2="0" y2="1"><stop offset="0" stop-color="#2a2c32"/><stop offset="1" stop-color="#141518"/></linearGradient>
      <linearGradient id="whiteface" x2="0" y2="1"><stop offset="0" stop-color="#e4e5ea"/><stop offset="1" stop-color="#a9abb4"/></linearGradient>
      <linearGradient id="blade" x2="0" y2="1"><stop offset="0" stop-color="#4a4d58"/><stop offset="1" stop-color="#9a9daa"/></linearGradient>
      <filter id="shine" x="-150%" y="-200%" width="400%" height="500%"><feGaussianBlur stdDeviation="2.5"/></filter>
      <filter id="under" x="-20%" y="-40%" width="140%" height="180%"><feGaussianBlur stdDeviation="5"/></filter>
      <linearGradient id="fromleft"><stop offset="0" stop-color="#fff" stop-opacity=".55"/><stop offset=".4" stop-color="#fff" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".16"/></linearGradient>
      <linearGradient id="above"><stop offset="0" stop-color="#fdfdfe"/><stop offset=".9" stop-color="#cfd0d7"/><stop offset="1" stop-color="#8d8f99"/></linearGradient>
      <filter id="contact" x="-20%" y="-30%" width="140%" height="160%"><feGaussianBlur stdDeviation="2.5"/></filter>
      <linearGradient id="capsule" x2="1" y2="0"><stop offset="0" stop-color="#101114"/><stop offset=".32" stop-color="#4a4c55"/><stop offset=".62" stop-color="#25272c"/><stop offset="1" stop-color="#0c0d10"/></linearGradient>
      <linearGradient id="glass" x2="1" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".11"/><stop offset=".3" stop-color="#fff" stop-opacity=".02"/><stop offset=".5" stop-color="#fff" stop-opacity=".08"/><stop offset=".58" stop-color="#fff" stop-opacity="0"/></linearGradient>
      <linearGradient id="barrel" x2="1" y2="0"><stop offset="0" stop-color="#000" stop-opacity=".25"/><stop offset=".35" stop-color="#fff" stop-opacity=".22"/><stop offset=".65" stop-color="#fff" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".45"/></linearGradient>
      <linearGradient id="neck" x2="1" y2="0"><stop offset="0" stop-color="#2a2b31"/><stop offset="1" stop-color="#121316"/></linearGradient>`;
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
    wash = add('g', { fill: 'url(#washed)', opacity: 0 });
    add('polygon', { points: corners.join(' ') }, wash);
    add('rect', { x: 200, y: 446, width: 1000, height: 14 }, wash);
    add('path', { d: `M${corners[0]}L${corners[1]}`, stroke: '#fff', 'stroke-opacity': 0.12, 'stroke-width': 1.5 });
  }

  /* ---- On the wall ---- */

  function airConditioner(x) {
    const g = add('g', { class: 'beside', transform: `translate(${x} 34)` });
    add('rect', { y: 10, width: 244, height: 72, rx: 16, fill: '#000', opacity: 0.35, filter: 'url(#soft)' }, g);
    for (let back = 9; back > 0; back--) add('rect', { x: back, y: -back * 0.8, width: 244, height: 72, rx: 16, fill: 'url(#above)' }, g);   // its top, and the end towards the middle
    add('rect', { width: 244, height: 72, rx: 16, fill: 'url(#shell)' }, g);
    add('rect', { width: 244, height: 72, rx: 16, fill: 'url(#fromleft)' }, g);
    add('path', { d: 'M0 50h244', stroke: '#000', 'stroke-opacity': 0.14, 'stroke-width': 1.5 }, g);
    add('rect', { x: 16, y: 56, width: 212, height: 8, rx: 4, fill: '#2a2c33' }, g);   // where the air comes out
    add('circle', { cx: 222, cy: 36, r: 3.5, fill: '#30d158' }, g);
  }
  function blades(parent, x, y, r, fill) {
    const d = 'M97 86C90 62 98 28 122 13c22 4 38 18 45 35-22-1-44 14-53 42z';
    for (let i = 0; i < 6; i++) add('path', { d, fill, transform: `translate(${x} ${y}) scale(${r / 100}) translate(-100 -100) rotate(${i * 60} 100 100)` }, parent);
  }
  function vent(x, y) {
    const g = add('g', { class: 'beside' });
    add('circle', { cx: x, cy: y + 8, r: 50, fill: '#000', opacity: 0.35, filter: 'url(#soft)' }, g);
    add('circle', { cx: x + (x < DESK.middle ? 6 : -6), cy: y - 4, r: 49, fill: '#8d8f99' }, g);   // its side, towards the wall
    add('circle', { cx: x, cy: y, r: 50, fill: 'url(#shell)' }, g);
    add('circle', { cx: x, cy: y, r: 40, fill: '#1a1b20' }, g);
    blades(g, x, y, 38, 'url(#blade)');
    add('circle', { cx: x, cy: y, r: 39, fill: 'none', stroke: '#000', 'stroke-opacity': 0.4, 'stroke-width': 4 }, g);
    add('circle', { cx: x, cy: y, r: 8, fill: 'url(#shell)' }, g);
  }
  function standingFan(x) {
    const g = add('g', { class: 'beside' });
    const y = 206;
    add('ellipse', { cx: x + 3, cy: 428, rx: 44, ry: 22, fill: '#000', opacity: 0.5, filter: 'url(#contact)' }, g);
    add('ellipse', { cx: x, cy: 424, rx: 42, ry: 20, fill: '#1c1d22' }, g);
    add('ellipse', { cx: x, cy: 420, rx: 42, ry: 20, fill: '#3a3c45' }, g);
    add('rect', { x: x - 4, y, width: 8, height: 216, fill: 'url(#capsule)' }, g);
    add('circle', { cx: x + 6, cy: y - 4, r: 50, fill: '#111216', stroke: '#3c3e47', 'stroke-width': 4 }, g);   // the back of the cage
    add('circle', { cx: x, cy: y, r: 52, fill: '#1a1b20', stroke: '#6a6d79', 'stroke-width': 4 }, g);
    blades(g, x, y, 44, 'url(#blade)');
    for (const r of [20, 36]) add('circle', { cx: x, cy: y, r, fill: 'none', stroke: '#8a8d99', 'stroke-opacity': 0.45, 'stroke-width': 1.5 }, g);
    add('circle', { cx: x, cy: y, r: 9, fill: 'url(#shell)' }, g);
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
    const all = list.map(([w, h]) => (w >= h ? [Math.min(2.7, w / h) * 212, 212] : [(w / h) * 236, 236]));
    const total = all.reduce((sum, [w]) => sum + w, 0) + (all.length - 1) * 14;
    const fit = Math.min(1, room / total);
    return all.map(([w, h]) => [w * fit, h * Math.max(fit, 0.72)]);
  }
  // `left` and `right` are where the first screen starts and the last one ends: the picture runs on across all of them.
  function screen(number, x, w, h, bottom, stand, left, right) {
    // The outer side of a screen away from the middle is nearer, so it looks larger.
    const turn = Math.max(-1, Math.min(1, (x + w / 2 - DESK.middle) / 380)) * 0.07;
    const corners = (inset) => {
      const tall = (side) => h * (1 + turn * side) - 2 * inset;
      const edge = (side) => { const y = bottom - h / 2; const t = tall(side); return [y - t / 2, y + t / 2]; };
      const [[lt, lb], [rt, rb]] = [edge(-1), edge(1)];
      return `M${x + inset} ${lt}L${x + w - inset} ${rt}V${rb}L${x + inset} ${lb}z`;
    };
    const top0 = bottom - h / 2 - (h * (1 - turn)) / 2, top1 = bottom - h / 2 - (h * (1 + turn)) / 2;
    add('rect', { x: x + 14, y: bottom - h + 18, width: w - 28, height: h - 12, fill: '#000', opacity: 0.4, filter: 'url(#soft)' });   // its shadow on the wall
    if (stand) {
      const c = x + w / 2, v = 40, u = deskU(c, v), foot = Math.min(150, w * 0.42) / nearAt(v);
      const [fx, fy] = project(u, v);
      onDesk(box(u - foot / 2 - 4, v - 12, foot + 8, 30, 12), { fill: '#000', opacity: 0.5, filter: 'url(#contact)' }, svg);
      solid(box(u - foot / 2, v - 16, foot, 28, 11), '#0a0a0c', 'url(#metal)', svg, 3);
      add('path', { d: `M${c - 13} ${bottom - 44}H${c + 13}L${fx + 11} ${fy - 4}H${fx - 11}z`, fill: 'url(#neck)' });
    }
    // The top edge of the screen, seen from a little above.
    add('polygon', { points: poly([[x - 1, top0 - 1], [x + w + 1, top1 - 1], [x + w - 5, top1 - 7], [x + 5, top0 - 7]]), fill: '#2b2c32' });
    add('path', { d: corners(0), fill: '#111215', stroke: '#111215', 'stroke-width': 6, 'stroke-linejoin': 'round' });
    const clip = add('clipPath', { id: `screen${number}` }, defs);
    add('path', { d: corners(4) }, clip);
    const g = add('g', { 'clip-path': `url(#screen${number})` });
    const top = bottom - h;
    add('rect', { x, y: top - 20, width: w, height: h + 40, fill: 'url(#picture)', opacity: 0.78 }, g);
    const land = (line, o) => add('path', { d: `${line.replace(/(-?[\d.]+),(-?[\d.]+)/g, (_, u, v) => `${(left + u * (right - left)).toFixed(1)},${(top + v * h).toFixed(1)}`)}V${bottom + 20}H${left}z`, fill: '#05060a', opacity: o }, g);
    land('M0,.70C.16,.58 .30,.56 .44,.64S.74,.72 1,.56', 0.35);
    land('M0,.88C.20,.80 .36,.90 .54,.86S.82,.74 1,.80', 0.5);
    add('rect', { x, y: top - 20, width: w, height: h + 40, fill: 'url(#glare)' }, g);
  }
  function laptopBase(x, w) {
    const near = 1 / DESK.depth, u = (px) => 500 + (px - DESK.middle) / near;
    const [a, b] = [u(x - 2), u(x + w + 2)];
    onDesk(box(a, 30, b - a, 170, 14), { fill: '#16171a' }, svg);
    onDesk(box(a, 30, b - a, 168, 14), { fill: '#3a3c44' }, svg, 4);
    onDesk(box(a + 22, 46, b - a - 44, 84, 5), { fill: '#17181c' }, svg, 4);
    onDesk(box((a + b) / 2 - 46, 138, 92, 50, 6), { fill: '#31333a' }, svg, 4);
  }

  /* ---- On and beside the desk ---- */

  // With a laptop at the back, what is used by hand lies further to the front.
  function mousepad(laptop) {
    let glow, edge;
    const light = (c) => { glowing(glow, 0.85)(c); set(edge, 'fill', css(c ? c[0] : OFF)); };
    const g = part('mousepad', light);
    const [back, deep] = laptop ? [208, 176] : [108, 272], pad = box(70, back, 870, deep, 20);
    glow = onDesk(pad, { filter: 'url(#soft)' }, g);
    onDesk(pad, { fill: '#000', opacity: 0.6, filter: 'url(#contact)' }, g, -3);
    edge = onDesk(pad, {}, g);
    onDesk(box(75, back + 5, 860, deep - 10, 16), { fill: '#19191b' }, g);
  }

  // The keys of each row of the main block, as widths in keys; a negative width is a gap.
  const MAIN = [
    [1, -1, 1, 1, 1, 1, -0.5, 1, 1, 1, 1, -0.5, 1, 1, 1, 1],
    [1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2],
    [1.5, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1.5],
    [1.75, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2.25],
    [2.25, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2.75],
    [1.25, 1.25, 1.25, 6.25, 1.25, 1.25, 1.25, 1.25],
  ];
  // Every key as x, y, width and height in keys: small has no function keys, compact adds the arrows, full size the number keys.
  function keysOf(size) {
    const keys = [];
    (size === 'small' ? MAIN.slice(1) : MAIN).forEach((row, y) => {
      let x = 0;
      for (const w of row) { if (w > 0) keys.push({ x, y, w, h: 1 }); x += Math.abs(w); }
    });
    if (size === 'small') return { keys, width: 15, height: 5 };
    for (const y of [0, 1, 2]) for (const x of [15.5, 16.5, 17.5]) keys.push({ x, y, w: 1, h: 1 });
    keys.push({ x: 16.5, y: 4, w: 1, h: 1 });
    for (const x of [15.5, 16.5, 17.5]) keys.push({ x, y: 5, w: 1, h: 1 });
    if (size === 'compact') return { keys, width: 18.5, height: 6 };
    for (const y of [1, 2, 3, 4]) for (const x of [19, 20, 21]) keys.push({ x, y, w: 1, h: 1 });
    keys.push({ x: 22, y: 1, w: 1, h: 1 }, { x: 22, y: 2, w: 1, h: 2 }, { x: 22, y: 4, w: 1, h: 2 }, { x: 19, y: 5, w: 2, h: 1 }, { x: 21, y: 5, w: 1, h: 1 });
    return { keys, width: 23, height: 6 };
  }
  // Full size, without the number keys, or small.
  function keyboard(size, laptop) {
    const { keys, width, height } = keysOf(size);
    const [KX, KY] = [17.2, 19.4];
    const w = width * KX + 13, h = height * KY + 11.2, x0 = size === 'compact' || size === 'small' ? 599 - w : 190, y0 = (laptop ? 340 : 290) - h;
    const white = gear === WHITE, cap = white ? [236, 237, 242] : [58, 60, 68];
    const light = stopsOf('keylight', COLUMNS);
    let glow, plate;
    const colourAt = (colors, share) => colors && colors[Math.min(colors.length - 1, Math.floor(share * colors.length))];
    const g = part('keyboard', (colors) => {
      for (const k of keys) {
        const c = colourAt(colors, k.share);
        set(k.top, 'fill', css(c ? mix(cap, c, white ? 0.35 : 0.5) : cap));
        set(k.rim, 'fill', css(c || OFF));
        set(k.rim, 'opacity', c ? 0.85 : 0);
        set(k.mark, 'fill', css(c ? mix(c, [255, 255, 255], 0.4) : mix(cap, white ? [90, 92, 100] : [150, 152, 160], white ? 0.5 : 0.25)));
      }
      light.forEach((s, i) => set(s, 'stop-color', css(colourAt(colors, (i + 0.5) / COLUMNS) || OFF)));
      set(glow, 'opacity', colors ? 0.45 : 0);
      set(plate, 'opacity', colors ? 0.25 : 0);
    });
    const quad = (x, y, qw, qh, lift) => poly([[x, y], [x + qw, y], [x + qw, y + qh], [x, y + qh]].map(([u, v]) => { const [px, py] = project(u, v); return [px, py - lift]; }));
    glow = onDesk(box(x0, y0, w, h, 12), { fill: 'url(#keylight)', filter: 'url(#soft)' }, g);
    onDesk(box(x0 + 3, y0 + 7, w, h, 9), { fill: '#000', opacity: 0.55, filter: 'url(#contact)' }, g);
    solid(box(x0, y0, w, h, 9), gear.foot, gear.body, g, 5);
    onDesk(box(x0 + 6, y0 + 6, w - 12, h - 12, 4), { fill: white ? '#8f929c' : '#111216' }, g, 5);
    plate = onDesk(box(x0 + 6, y0 + 6, w - 12, h - 12, 4), { fill: 'url(#keylight)', opacity: 0 }, g, 5);
    for (const k of keys) {
      const [x, y, kw, kh] = [x0 + 7.6 + k.x * KX, y0 + 7.6 + k.y * KY, k.w * KX - 3.6, k.h * KY - 4.1];
      k.share = (k.x + k.w / 2) / width;
      k.rim = add('polygon', { points: quad(x - 1.2, y - 1.2, kw + 2.4, kh + 2.4, 5.5), opacity: 0 }, g);
      add('polygon', { points: quad(x, y, kw, kh, 6), fill: white ? '#a3a5ae' : '#121317', stroke: white ? '#a3a5ae' : '#121317', 'stroke-width': 1.2, 'stroke-linejoin': 'round' }, g);
      k.top = add('polygon', { points: quad(x + 1.4, y + 0.4, kw - 2.7, kh - 3.6, 9) }, g);
      k.mark = add('polygon', { points: quad(x + 2.9, y + 2.2, Math.min(4.3, kw - 6), 1.7, 9) }, g);
    }
  }
  /* ---- Bodies that are round all over ---- */

  // Flat shapes with gradients cannot show the mouse and the controller: what makes them look solid is that every part of the shell
  // faces another way. So they are worked out as surfaces, lit from the far left, and made into a small picture, which is kept.
  const TILT = 0.74;                 // how much of a height shows from where one sits
  const CELLS = devicePixelRatio > 1.3 ? 3 : 2;   // points worked out for each step in the part's own space: more only where the screen can show it
  const FINE = CELLS;                // points of the picture for each px of the scene. Each is the middle of two by two
  const TINT = [0.97, 0.98, 1.04];   // everything grey is a little blue
  const ON_PAPER = { willReadFrequently: true };   // keeps the small drawings off the graphics card, which takes much longer to start
  const unit = (v) => { const l = Math.sqrt(v.reduce((sum, n) => sum + n * n, 0)); return v.map((n) => n / l); };
  const far = (x, y) => Math.sqrt(x * x + y * y);
  const ramp = (from, to, v) => { const k = Math.min(1, Math.max(0, (v - from) / (to - from))); return k * k * (3 - 2 * k); };
  const groove = (off, width) => Math.exp(-((off / width) ** 2));

  // How far a soft skin over this outline would rise if it were blown up: 0 at the edge, 1 where it is widest.
  function inflate(d, w, h) {
    const pad = 3, W = w + pad * 2, H = h + pad * 2, skin = new Float32Array(W * H), cells = [], ring = outline(d);
    for (let j = 0; j < H; j++) {   // the cells inside the outline, row by row
      const y = j + 0.5 - pad, cuts = [];
      ring.forEach(([x1, y1], n) => { const [x2, y2] = ring[(n + 1) % ring.length]; if (y1 <= y !== y2 <= y) cuts.push(x1 + ((x2 - x1) * (y - y1)) / (y2 - y1) + pad); });
      cuts.sort((one, other) => one - other);
      for (let n = 0; n + 1 < cuts.length; n += 2) for (let k = Math.ceil(cuts[n] - 0.5); k + 0.5 < cuts[n + 1]; k++) cells.push(j * W + k);
    }
    for (let round = 0; round < 110; round++) for (const i of cells) skin[i] += 1.9 * ((skin[i - 1] + skin[i + 1] + skin[i - W] + skin[i + W] + 1) / 4 - skin[i]);
    const most = skin.reduce((top, rise) => Math.max(top, rise), 0);
    return (x, y) => {
      const u = Math.min(W - 1.001, Math.max(0, x + pad - 0.5)), v = Math.min(H - 1.001, Math.max(0, y + pad - 0.5)), i = Math.floor(v) * W + Math.floor(u), a = u % 1, b = v % 1;
      const rise = ((skin[i] * (1 - a) + skin[i + 1] * a) * (1 - b) + (skin[i + W] * (1 - a) + skin[i + W + 1] * a) * b) / most;
      return Math.max(0, (rise - 0.03) / 0.97);   // a little inside the edge the skin is smooth
    };
  }

  // `surface(skin, x, y)` answers [top, bottom, how light the underside is, how light the top is, its gloss] for a point seen from
  // above. What it is made of is from 0 (black) to 1 (white). Returns how many px above the desk the surface is at a point.
  const sculpted = new Map();
  function sculpt(name, d, { at, w, h, surface }, parent) {
    const key = JSON.stringify([name, at]);
    if (!sculpted.has(key)) sculpted.set(key, carve(inflate(d, w, h), at, w, h, surface));
    const { href, room, x, y, width, height, up } = sculpted.get(key);
    add('image', { href, x, y, width, height }, parent);
    // The room's colour on it, through a second picture that says how much of it reaches each place.
    const mask = add('mask', { id: `room${tinted.length}`, maskUnits: 'userSpaceOnUse', x, y, width, height, style: 'mask-type:alpha' }, defs);
    add('image', { href: room, x, y, width, height }, mask);
    tinted.push({ node: add('rect', { x, y, width, height, mask: `url(#${mask.id})`, opacity: 0 }, parent), at: Math.min(1, Math.max(0, (x - 200) / 1000)) });
    return up;
  }
  function carve(skin, at, w, h, surface) {
    const pad = 2, W = (w + pad * 2) * CELLS, H = (h + pad * 2) * CELLS, list = () => new Float32Array(W * H);
    const high = list().fill(-1), low = list(), under = list(), tone = list(), gloss = list(), lit = list(), near = list(), tint = list(), tintUnder = list();
    let tall = 0;
    for (let j = 0, i = 0; j < H; j++) for (let k = 0; k < W; k++, i++) {
      const x = k / CELLS - pad, y = j / CELLS - pad, s = skin(x, y);
      if (!s) continue;
      [high[i], low[i], under[i], tone[i], gloss[i]] = surface(s, x, y);
      near[i] = 1 - ramp(0.05, 0.4, s);
      tall = Math.max(tall, high[i]);
    }

    // The light and the eye in the part's own space, which may be turned.
    const [ax, ay, , turn = 0, cx = 0, cy = 0] = at, cos = Math.cos((turn * Math.PI) / 180), sin = Math.sin((turn * Math.PI) / 180);
    const own = ([x, y, z]) => unit([x * cos + y * sin, y * cos - x * sin, z]);
    const sun = own([-0.55, -0.5, 0.67]), eye = own([0, 0.82, 0.57]), half = unit(sun.map((n, i) => n + eye[i])), room = own([0.35, 0.9, 0.35]), wall = own([0, -0.95, 0.3]);
    const around = [1.6, 4].flatMap((r) => Array.from({ length: 8 }, (_, n) => [Math.round(Math.cos((n * Math.PI) / 4) * r * CELLS), Math.round(Math.sin((n * Math.PI) / 4) * r * CELLS), r * 1.6]));
    const margin = pad * CELLS - 1;
    for (let j = margin; j < H - margin; j++) for (let k = margin; k < W - margin; k++) {
      const i = j * W + k, z = high[i];
      if (z < 0) continue;
      const z0 = (n) => (high[n] < 0 ? low[i] : high[n]);
      const sx = (z0(i - 1) - z0(i + 1)) / 2, sy = (z0(i - W) - z0(i + W)) / 2, long = Math.sqrt((sx * sx + sy * sy) * CELLS * CELLS + 1), nx = (sx * CELLS) / long, ny = (sy * CELLS) / long, nz = 1 / long;
      const facing = (v) => Math.max(0, nx * v[0] + ny * v[1] + nz * v[2]);
      let hidden = 0, shadow = 1;
      for (const [x, y, r] of around) {   // what stands above the slope close by, as beside a button
        const o = (j + y) * W + k + x;
        if (k + x >= 0 && k + x < W && high[o] >= 0) hidden += Math.min(1, Math.max(0, high[o] - z + sx * x + sy * y) / r);
      }
      for (let step = 1; step < 10; step++) {   // and what stands between here and the light
        if (high[Math.round(j + sun[1] * step * CELLS) * W + Math.round(k + sun[0] * step * CELLS)] > z + sun[2] * step + 0.6) { shadow = 0.35; break; }
      }
      const open = 1 - Math.min(0.85, (hidden / around.length) * 1.5), mirror = facing(half);
      lit[i] = tone[i] * (open * (0.07 + 0.13 * nz + 0.13 * facing(room)) + shadow * 0.92 * facing(sun)) + shadow * open * gloss[i] * (0.55 * mirror ** 26 + 0.12 * mirror ** 5);
      // The wall behind the desk shines most, and the desk sends some of it up from below.
      tint[i] = tone[i] ** 0.45 * open * (0.22 + 0.7 * facing(wall) + 0.35 * (1 - nz));
      tintUnder[i] = tone[i] ** 0.45 * 0.5;
    }
    // Near the edge the surface falls so steeply that cells side by side differ by chance: there each takes the middle of those around it.
    const around5 = [-2, -1, 0, 1, 2].flatMap((y) => [-2, -1, 0, 1, 2].map((x) => y * W + x));
    for (const l of [lit, under, tint]) {
      const sharp = l.slice();
      for (let i = W * 2; i < W * (H - 2); i++) if (high[i] >= 0 && near[i] > 0) {
        let sum = 0, count = 0;
        for (const o of around5) if (high[i + o] >= 0) { sum += sharp[i + o]; count++; }
        l[i] += (sum / count - l[i]) * near[i];
      }
    }
    // One cell more all the way around, so that the edge can be read between the cells.
    const inside = Uint8Array.from(high, (z) => (z < 0 ? 0 : 1));
    for (let i = W; i < W * (H - 1); i++) if (!inside[i]) {
      const n = [i - 1, i + 1, i - W, i + W, i - W - 1, i - W + 1, i + W - 1, i + W + 1].find((o) => inside[o]);
      if (n !== undefined) for (const l of [high, low, under, lit, tint, tintUnder]) l[i] = l[n];
    }

    // Seen from where one sits: each column of the picture is walked from the far end to the near one, and what is nearer covers the rest.
    // First the underside, then the top.
    const reach = far(w, h) / 2 + pad, rows = [];
    for (let v = ay + cy - reach; v <= ay + cy + reach; v += 0.4) rows.push([v, nearAt(v), project(0, v)[1]]);
    const corners = [[-pad, -pad], [w + pad, -pad], [-pad, h + pad], [w + pad, h + pad]].map(([x, y]) => spot(at, x, y)), xs = corners.map((p) => p[0]), ys = corners.map((p) => p[1]);
    const x0 = Math.floor(Math.min(...xs)), y0 = Math.floor(Math.min(...ys) - tall * TILT), width = Math.ceil(Math.max(...xs)) - x0, height = Math.ceil(Math.max(...ys)) - y0;
    const dense = FINE * 2, PW = width * dense, PH = height * dense, seenAt = new Float32Array(PW * PH).fill(-1), roomAt = new Float32Array(PW * PH);
    for (const [lift, light, coat] of [[low, under, tintUnder], [high, lit, tint]]) for (let column = 0; column < PW; column++) {
      const x = x0 + column / dense;
      let before = -1, last = 0, lastCoat = 0, edge = -1;
      const fillTo = (y, colour, coated) => {   // from where the column was to here, from the one colour to the next
        const from = before < 0 ? y : before, span = y - from, end = Math.min(PH - 1, Math.floor(Math.max(y, from)));
        for (let row = Math.max(0, Math.floor(Math.min(y, from))); row <= end; row++) {
          const k = span ? Math.min(1, Math.max(0, (row - from) / span)) : 1;
          seenAt[row * PW + column] = last + (colour - last) * k;
          roomAt[row * PW + column] = lastCoat + (coated - lastCoat) * k;
        }
        before = y; last = colour; lastCoat = coated;
      };
      for (const [v, near, py] of rows) {
        const dx = 500 + (x - DESK.middle) / near - ax - cx, dy = v - ay - cy;
        const gx = (cx + dx * cos + dy * sin + pad) * CELLS, gy = (cy - dx * sin + dy * cos + pad) * CELLS, k = Math.floor(gx), j = Math.floor(gy);
        const there = gx >= 1 && gy >= 1 && gx < W - 2 && gy < H - 2 && skin(gx / CELLS - pad, gy / CELLS - pad) > 0;
        if (!there) {
          if (edge >= 0 && lift === high) fillTo((py - low[edge] * TILT * near - y0) * dense, under[edge], tintUnder[edge]);   // down to the widest line, where the underside begins
          before = edge = -1;
          continue;
        }
        const i = j * W + k, a = gx - k, b = gy - j, p = (1 - a) * (1 - b), q = a * (1 - b), r = (1 - a) * b, s = a * b;
        const z = lift[i] * p + lift[i + 1] * q + lift[i + W] * r + lift[i + W + 1] * s, colour = light[i] * p + light[i + 1] * q + light[i + W] * r + light[i + W + 1] * s;
        const coated = coat[i] * p + coat[i + 1] * q + coat[i + W] * r + coat[i + W + 1] * s;
        if (edge < 0) { last = colour; lastCoat = coated; }
        edge = Math.round(gy) * W + Math.round(gx);
        fillTo((py - z * TILT * near - y0) * dense, colour, coated);
      }
    }
    const canvas = document.createElement('canvas');
    canvas.width = PW / 2; canvas.height = PH / 2;
    const pen = canvas.getContext('2d', ON_PAPER), out = pen.createImageData(PW / 2, PH / 2), coat = pen.createImageData(PW / 2, PH / 2);
    for (let row = 0, o = 0; row < PH; row += 2) for (let column = 0; column < PW; column += 2, o += 4) {
      let count = 0, sum = 0, room = 0;
      for (let n = 0; n < 4; n++) { const i = (row + (n >> 1)) * PW + column + (n & 1); if (seenAt[i] >= 0) { count++; sum += seenAt[i]; room += roomAt[i]; } }
      if (!count) continue;
      for (let c = 0; c < 3; c++) out.data[o + c] = 255 * Math.min(1, (sum / count) * TINT[c]) ** (1 / 2.2);
      out.data[o + 3] = (255 * count) / 4;
      coat.data[o + 3] = 255 * Math.min(1, room / 4);
    }
    const [href, room_] = [out, coat].map((data) => { pen.putImageData(data, 0, 0); return canvas.toDataURL(); });
    return { href, room: room_, x: x0, y: y0, width, height, up: (x, y) => Math.max(0, high[Math.round((y + pad) * CELLS) * W + Math.round((x + pad) * CELLS)]) * TILT * nearAt(ay + y) };
  }

  const MOUSE = 'M31,0C43,0 51,6 54,20C57,34 57,48 59,64C62,82 61,94 57,104C52,115 43,121 31,121C19,121 10,115 5,104C1,94 0,82 3,64C5,48 5,34 8,20C11,6 19,0 31,0Z';
  function mouse(laptop) {
    const at = [648, laptop ? 240 : 182, 1, 6, 31, 60];
    const white = gear === WHITE, shell = white ? 0.72 : 0.05;
    let logo, shine, glow;
    const g = part('mouse', (c) => { glowing(glow, 0.15)(c); glowing(shine, 0.6)(c); set(logo, 'fill', css(c ? c[0] : OFF)); });
    glow = onDesk(MOUSE, { filter: 'url(#soft)' }, g, 0, at);
    onDesk(MOUSE, { fill: '#000', opacity: 0.75, filter: 'url(#contact)' }, g, 0, moved(at, 4, 5));
    const up = sculpt(`mouse ${white}`, MOUSE, { at, w: 62, h: 121, surface: (s, x, y) => {
      const q = 1 - (1 - Math.sqrt(s)) ** 2.6;
      const back = y < 78 ? 20 + 10 * ramp(-8, 78, y) : 30 * Math.sqrt(Math.max(0, 1 - ((y - 78) / 60) ** 2));
      let z = 6 + (back - 6) * q, tone = shell, gloss = 0.22;
      const seam = 70 + 5 * Math.cos(((x - 31) / 31) * 1.5);                       // where the buttons end and the palm begins
      const cut = Math.max(y < seam ? groove(x - 31, 0.55) : 0, groove(y - seam, 0.55));
      z -= 1.1 * cut; tone *= 1 - 0.8 * cut;
      const slot = far(Math.max(0, Math.abs(x - 31) - 1), Math.max(0, Math.abs(y - 36) - 8));
      if (slot < 4.6) { z -= 5; tone = 0.006; gloss = 0; }
      if (Math.abs(x - 31) < 2.9 && Math.abs(y - 36) < 10) {                        // the wheel
        z += 5 - 8 + Math.sqrt(144 - (y - 36) ** 2) - 0.12 * (x - 31) ** 2;
        tone = (white ? 0.25 : 0.05) * (0.55 + 0.45 * Math.sin(y * 3.1)); gloss = 0.15;
      }
      return [z, 6 - 5 * q, shell * 0.2 * (1 - (5 * q) / 6) ** 1.3, tone, gloss];
    } }, g);
    shine = onDesk(oval(31, 97, 6.5, 7.5), { filter: 'url(#shine)' }, g, up(31, 97), at);
    logo = onDesk(oval(31, 97, 4.6, 5.4), {}, g, up(31, 97), at);
  }

  // For PlayStation 5 in white, for PlayStation 4 in black, or with the sticks of an Xbox controller. All are 150 wide.
  const DUALSENSE = 'M75,0C95,0 104,-0.5 112,0.5C122,1.5 131,3 135.5,7C140,12 142,22 144,31C146.5,42 148,51 148.5,60C149.5,70 150.5,78 149,86C147.5,92 143,95 137,95.2C132,95.3 129.5,94.5 128.5,93C125,84 121,74 116.5,66.3C113,61.5 110,60.2 106,60L44,60C40,60.2 37,61.5 33.5,66.3C29,74 25,84 21.5,93C20.5,94.5 18,95.3 13,95.2C7,95 2.5,92 1,86C-0.5,78 0.5,70 1.5,60C2,51 3.5,42 6,31C8,22 10,12 14.5,7C19,3 28,1.5 38,0.5C46,-0.5 55,0 75,0Z';
  const PAD = 'M75,3C96,3 112,2 122,8C134,15 140,35 145,58C149,77 150,93 142,101C134,108 123,104 116,93C110,84 105,75 95,73L55,73C45,75 40,84 34,93C27,104 16,108 8,101C0,93 1,77 5,58C10,35 16,15 28,8C38,2 54,3 75,3Z';
  // How far from the middle the black of a DualSense ends, as [how far down, how far out]. It runs down the inside of both grips.
  const BLACK = [[20, 27], [26, 29.5], [36, 35.5], [52, 43], [65, 50.6], [83, 59.7], [96, 64]];
  const blackTo = (y) => { const i = Math.max(1, BLACK.findIndex((p) => p[0] >= y)), [a, b] = [BLACK[i - 1], BLACK[i]]; return a[1] + ((b[1] - a[1]) * (y - a[0])) / (b[0] - a[0]); };
  function controller(kind, laptop) {
    const xbox = kind === 'xbox', ps5 = kind !== 'xbox' && kind !== 'ps4';
    const d = ps5 ? DUALSENSE : PAD, h = ps5 ? 96 : 106, at = [758, laptop ? 250 : ps5 ? 196 : 190, 1, 4, 75, h / 2];
    let glow, shine, edge;
    const g = part('controller', (c) => {
      glowing(glow, 0.2)(c);
      const colour = css(c ? c[0] : OFF);
      set(edge, 'stroke', colour); set(shine, 'stroke', colour); set(shine, 'opacity', c ? 0.6 : 0);
    });
    glow = onDesk(d, { filter: 'url(#soft)' }, g, 0, at);
    // It rests on its grips: there the shadow is dark and sharp, and under the middle, which is in the air, it is soft.
    onDesk(d, { fill: '#000', opacity: 0.55, filter: 'url(#under)' }, g, 0, moved(at, 6, 8));
    for (const x of [13, 137]) onDesk(oval(x, h - 14, 13, 15), { fill: '#000', opacity: 0.8, filter: 'url(#contact)' }, g, 0, moved(at, 3, 4));
    const sticks = ps5 ? [[51, 46], [99, 46]] : xbox ? [[33, 34], [97, 55]] : [[52, 55], [98, 55]], arrows = ps5 ? [28, 25.5] : xbox ? [53, 55] : [28, 35], buttons = ps5 ? [122, 25.5] : xbox ? [119, 35] : [122, 35];
    const apart = ps5 ? 10.4 : 8.8, keys = [[0, -apart], [apart, 0], [0, apart], [-apart, 0]].map(([dx, dy]) => [buttons[0] + dx, buttons[1] + dy]), cap = ps5 ? 8.8 : 10;
    const shell = ps5 ? 0.76 : 0.05, plate = 0.018, key = ps5 ? 0.6 : 0.02;
    const up = sculpt(`controller ${kind}`, d, { at, w: 150, h, surface: (s, x, y) => {
      const q = 1 - (1 - Math.sqrt(s)) ** 3.6, grip = ramp(h * 0.46, h * 0.98, y), middle = 17 - 7 * grip, side = Math.abs(x - 75);
      let z = middle + (33 - 9 * grip - middle) * q, tone = shell, gloss = 0.16, off = 9;
      const bottom = middle - (middle - 5 * (1 - grip)) * q, dark = ps5 && y > 20 && side < blackTo(y);
      const below = (dark ? plate : shell) * 0.2 * (bottom / middle) ** 1.3;
      if (ps5) {
        const gap = y > 24 ? groove(side - blackTo(y), 0.6) : 0;
        if (dark) { tone = plate; gloss = 0.22; }
        z -= 0.8 * gap; tone *= 1 - 0.6 * gap;
        off = Math.max(side - (30.6 - 0.235 * y), y - 29.5);                          // the touch pad narrows towards the one who holds it
        if (y > 24) off = Math.max(off, far(Math.max(0, side - 18.6), Math.max(0, y - 24.5)) - 5);
        for (let row = 0; row < 2; row++) if (far(((side + (row ? 1.6 : 0)) % 3.2) - 1.6, y - 34 - row * 2.6) < 0.8 && side < (row ? 4.8 : 6.4)) { z -= 0.6; tone = 0.002; }
        if (far(x - 75, y - 44.5) < 3.4) { z += 0.4; tone = 0.006; }
        if (far(Math.max(0, side - 2.4), y - 53.5) < 1) tone = 0.05;
      } else if (!xbox) {
        off = far(Math.max(0, side - 22), Math.max(0, Math.abs(y - 22) - 11)) - 5;
        if (far(x - 75, y - 62) < 4) { z += 0.4; tone = 0.012; }
      } else for (const c of [62, 88]) if (far(x - c, y - 34) < 2.6) { z += 0.6; tone = 0.015; }
      if (!xbox) {
        const gap = groove(off - 0.6, 0.6);
        if (off < 0.6) { tone = ps5 ? 0.8 : 0.035; gloss = 0.08; z += 0.5; }
        z -= 1.2 * gap; tone *= 1 - 0.8 * gap;
        if (far(Math.max(0, Math.abs(side - (ps5 ? 35.2 : 33)) - 0.2), Math.max(0, Math.abs(y - (ps5 ? 9.5 : 15)) - 2.2)) < 1.4) { z += 0.7; tone = key * 0.6; }
      }
      // The arrows: one cross, or the four petals of a DualSense.
      const ex = Math.abs(x - arrows[0]), ey = Math.abs(y - arrows[1]), long = ps5 ? 12 : 10, wide = ps5 ? 4.3 : 3.6;
      const cross = Math.max(Math.min(Math.max(ex - wide, ey - long), Math.max(ex - long, ey - wide)), ps5 ? 1.1 - Math.abs(ex - ey) : -9);
      if (cross < 0.9 && ex < long + 1 && ey < long + 1 && Math.min(ex, ey) < wide + 1) {
        if (cross > 0) { z -= 0.8; tone *= ps5 ? 0.5 : 0.25; } else { z += 2.4 * ramp(0, 1.6, -cross); tone = key; gloss = 0.12; }
      }
      for (const [kx, ky] of keys) {
        const r = far(x - kx, y - ky);
        if (r < 5.4) { if (r > 4.6) { z -= 0.9; tone *= ps5 ? 0.45 : 0.25; } else { z += 2.4 * Math.sqrt(1 - (r / 4.7) ** 2) ** 0.5; tone = key; gloss = 0.25; } }
      }
      // Sticks: a ring, a dark well and a cap that stands up, with a dip in its middle.
      for (const [sx, sy] of sticks) {
        const r = far(x - sx, y - sy);
        if (r > cap + 3.2) continue;
        if (r > cap) { z -= 2.4 * ramp(cap + 3.2, cap + 2, r); tone = r > cap + 2 ? 0.03 : 0.003; gloss = r > cap + 2 ? 0.25 : 0; }
        else { z += 4.8 - 1.6 * ramp(cap * 0.78, cap * 0.2, r) - 1.8 * ramp(cap - 1.8, cap, r); tone = r > cap * 0.78 ? 0.035 : 0.022; gloss = 0.14; }
      }
      return [z, bottom, below, tone, gloss];
    } }, g);
    // The light: along the sides of the touch pad on a PlayStation 5, along the back on a PlayStation 4, the round button on an Xbox.
    const lamp = (attrs, parent) => {
      if (xbox) return onDesk(disc(75, 17, 6), { fill: 'none', ...attrs }, parent, up(75, 17) + 0.5, at);
      const lines = ps5 ? [-1, 1].map((k) => [[75 + k * 30.4, 5.5], [75 + k * 29, 12], [75 + k * 26.8, 21], [75 + k * 25, 26.5]]) : [[[52, 6], [75, 6], [98, 6]]];
      return add('path', { d: lines.map((line) => trace(line.map(([x, y]) => [x, y, up(x, y) + 0.4]), 0, at)).join(''), fill: 'none', 'stroke-linecap': 'round', 'stroke-linejoin': 'round', ...attrs }, parent);
    };
    shine = lamp({ 'stroke-width': 5, filter: 'url(#shine)', opacity: 0 }, g);
    edge = lamp({ 'stroke-width': xbox ? 2.4 : ps5 ? 1.3 : 3, ...(xbox ? { fill: '#0e0f12' } : {}) }, g);
    if (xbox) keys.forEach(([x, y], i) => onDesk(disc(x, y, 1.8), { fill: ['#f2c02e', '#e2483a', '#4cb85a', '#3f86e0'][i] }, g, up(x, y), at));
  }
  // Kinds: with three fans in front, closed with a line of light, small, or with a lit logo as HP's.
  function tower(kind) {
    const small = kind === 'small', logo = kind === 'logo', glass = !small && !logo;
    const [x0, x1, y0, y1] = [1218, 1340, small ? 344 : 214, 458];
    const { front, side, top, shade } = upright(x0, x1, y0, y1, small ? 0.06 : 0.085);
    // A point on the side panel: `s` from the front to the back, `t` from the top to the bottom.
    const on = (s, t) => { const [a, b] = [[side[0], side[1]], [side[3], side[2]]].map(([p, q]) => [p[0] + (q[0] - p[0]) * s, p[1] + (q[1] - p[1]) * s]); return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]; };
    const pane = (s0, s1, t0, t1) => poly([on(s0, t0), on(s1, t0), on(s1, t1), on(s0, t1)]);
    let glow, light, inside, ram, card;
    const g = part('tower', (c) => {
      const colour = css(c ? c[0] : OFF);
      glowing(glow, 0.55)(c);
      set(light, 'stroke', colour);
      if (!logo) set(light, 'stroke-opacity', c ? 1 : 0.5);
      if (kind === 'fans') { set(light, 'fill', colour); set(light, 'fill-opacity', c ? 0.14 : 0); }
      if (inside) { glowing(inside, 0.4)(c); set(ram, 'fill', css(c ? c[c.length > 1 ? 1 : 0] : [42, 43, 49])); set(card, 'stroke', colour); set(card, 'stroke-opacity', c ? 1 : 0.3); }
    });
    add('polygon', { points: poly([[x0 - 8, y1 + 2], [x1 + 8, y1 + 2], away([x1, y1], 0.085), away([x0, y1], 0.085)]), fill: '#000', opacity: 0.55, filter: 'url(#contact)' }, g);
    add('polygon', { points: poly(side), fill: shade, stroke: shade, 'stroke-width': 2, 'stroke-linejoin': 'round' }, g);
    add('polygon', { points: poly(top), fill: gear.top, stroke: gear.top, 'stroke-width': 2, 'stroke-linejoin': 'round' }, g);
    if (glass) {
      // The glass side shows what is inside: the main board, the cooler, memory, the graphics card and the cover over the power supply.
      add('polygon', { points: pane(0.05, 0.95, 0.04, 0.96), fill: '#0b0c0f' }, g);
      inside = add('polygon', { points: pane(0.08, 0.92, 0.08, 0.74), filter: 'url(#soft)', opacity: 0 }, g);
      add('polygon', { points: pane(0.16, 0.9, 0.08, 0.62), fill: '#15161a' }, g);
      add('polygon', { points: pane(0.4, 0.66, 0.16, 0.32), fill: '#26272d' }, g);
      ram = add('polygon', { points: pane(0.7, 0.8, 0.12, 0.34) }, g);
      add('polygon', { points: pane(0.12, 0.92, 0.47, 0.6), fill: '#202127' }, g);
      card = add('path', { d: `M${poly([on(0.12, 0.6), on(0.92, 0.6)]).replace(' ', 'L')}`, 'stroke-width': 2.5 }, g);
      add('polygon', { points: pane(0.05, 0.95, 0.74, 0.96), fill: '#08080a' }, g);
      add('polygon', { points: pane(0.05, 0.95, 0.04, 0.96), fill: 'url(#glass)', stroke: '#2c2d33', 'stroke-width': 2 }, g);
    } else {
      for (let i = 0; i < 6; i++) add('path', { d: `M${poly([on(0.3, 0.18 + i * 0.05), on(0.75, 0.18 + i * 0.05)]).replace(' ', 'L')}`, stroke: '#000', 'stroke-opacity': 0.35, 'stroke-width': 2 }, g);
    }
    add('polygon', { points: poly(front), fill: gear.face, stroke: gear.line, 'stroke-width': 1.5, 'stroke-linejoin': 'round' }, g);
    add('path', { d: `M${x0 + 2} ${y0 + 1}H${x1 - 2}`, stroke: '#fff', 'stroke-opacity': 0.12, 'stroke-width': 1.5 }, g);
    for (const x of [x0 + 14, x1 - 30]) add('rect', { x, y: y1 - 1, width: 16, height: 4, fill: '#0b0b0d' }, g);
    const mid = (x0 + x1) / 2;
    if (small || kind === 'plain') {
      const line = small ? `M${x0 + 24} ${y1 - 18}H${x1 - 24}` : `M${x0 + 24} ${y0 + 20}V${y1 - 14}`;
      glow = add('path', { d: line, stroke: '#000', 'stroke-width': 14, filter: 'url(#soft)' }, g);
      const under = glow;
      glow = { setAttribute() {} };
      painters.tower = ((paint) => (c) => { paint(c); set(under, 'stroke', css(c ? c[0] : OFF)); set(under, 'opacity', c ? 0.6 : 0); })(painters.tower);
      light = add('path', { d: line, fill: 'none', 'stroke-width': 5, 'stroke-linecap': 'round' }, g);
      add('circle', { cx: x1 - 22, cy: y0 + 20, r: 5, fill: 'none', stroke: '#6a6d79', 'stroke-width': 2 }, g);
      return;
    }
    if (logo) {
      const cy = y0 + (y1 - y0) * 0.42;
      glow = add('path', { d: `M${mid} ${cy - 38}L${mid + 38} ${cy}L${mid} ${cy + 38}L${mid - 38} ${cy}Z`, filter: 'url(#soft)' }, g);
      light = add('path', { d: `M${mid} ${cy - 26}L${mid + 26} ${cy}L${mid} ${cy + 26}L${mid - 26} ${cy}Z`, fill: 'none', 'stroke-width': 8, 'stroke-linejoin': 'round' }, g);
      return;
    }
    glow = add('rect', { x: x0 + 16, y: y0 + 22, width: x1 - x0 - 32, height: y1 - y0 - 36, rx: 12, filter: 'url(#soft)' }, g);
    add('rect', { x: x0 + 12, y: y0 + 14, width: x1 - x0 - 24, height: y1 - y0 - 26, rx: 7, fill: gear.front }, g);
    const fans = [y0 + 53, y0 + 123, y0 + 193];
    for (const y of fans) blades(g, mid, y, 28, gear === WHITE ? '#565a66' : '#31343d');
    light = add('path', { d: fans.map((y) => `M${mid} ${y - 29}a29 29 0 1 0 .01 0`).join(''), fill: 'none', 'stroke-width': 5 }, g);
    for (const y of fans) add('circle', { cx: mid, cy: y, r: 7, fill: '#2c2d33' }, g);
  }
  // On a stand at the back of the desk, or on a hook on the wall when the screens and speakers take the whole desk.
  function headset(x, hung, lift = 110) {
    let glow, rings;
    const v = 44, u = deskU(x, v), [, foot] = project(u, v);
    const g = part('headset', (c) => { glowing(glow, 0.45)(c); set(rings, 'stroke', css(c ? c[0] : OFF)); });
    g.setAttribute('transform', hung ? `translate(0 ${-lift})` : `translate(${x} ${foot}) scale(1.3) translate(${-x} ${-foot})`);
    glow = add('path', { d: `M${x - 58} 243a14 20 0 1 0 28 0a14 20 0 1 0 -28 0M${x + 30} 243a14 20 0 1 0 28 0a14 20 0 1 0 -28 0`, filter: 'url(#soft)' }, g);
    if (hung) {
      add('path', { d: `M${x - 26} 270v-40a32 31 0 0 1 64 0v40`, fill: 'none', stroke: '#000', 'stroke-width': 14, opacity: 0.35, filter: 'url(#contact)' }, g);   // its shadow on the wall
      add('rect', { x: x - 7, y: 188, width: 14, height: 26, rx: 4, fill: 'url(#capsule)' }, g);
    } else {
      onDesk(disc(u + 3, v + 5, 30), { fill: '#000', opacity: 0.5, filter: 'url(#contact)' }, g);
      solid(disc(u, v, 27), '#0a0a0c', '#2a2b31', g, 4);
      add('rect', { x: x - 4, y: 192, width: 8, height: foot - 196, rx: 2, fill: 'url(#capsule)' }, g);
    }
    add('path', { d: `M${x - 15} 197q15 -9 30 0`, fill: 'none', stroke: '#34363d', 'stroke-width': 7, 'stroke-linecap': 'round' }, g);
    // The band with its padding underneath and light along the top, then the arms that hold the cups.
    const band = (r, up) => `M${x - r} 228v-8a${r} ${up} 0 0 1 ${2 * r} 0v8`;
    add('path', { d: band(27, 24), fill: 'none', stroke: '#0c0d10', 'stroke-width': 7 }, g);
    add('path', { d: band(32, 31), fill: 'none', stroke: gear.band, 'stroke-width': 6, 'stroke-linecap': 'round' }, g);
    add('path', { d: `M${x - 29} 207a33 32 0 0 1 40 -18`, fill: 'none', stroke: '#fff', 'stroke-opacity': 0.28, 'stroke-width': 1.5, 'stroke-linecap': 'round' }, g);
    for (const s of [-1, 1]) {
      const cup = { x: x + s * 34 - 8, y: 222, width: 16, height: 42, rx: 8 };
      add('rect', { x: x + s * 23 - 6, y: 225, width: 12, height: 36, rx: 6, fill: '#0c0d10' }, g);   // the cushion, towards the ear
      add('rect', { ...cup, fill: gear.cup }, g);
      add('rect', { ...cup, fill: 'url(#barrel)' }, g);
    }
    rings = add('path', { d: `M${x - 42} 234v18M${x + 42} 234v18`, 'stroke-width': 3, 'stroke-linecap': 'round' }, g);
  }
  function speakers(left, right) {
    const glows = [], rings = [], shines = [];
    const g = part('speakers', (c) => { glows.forEach((n) => glowing(n, 0.15)(c)); rings.forEach((n) => set(n, 'stroke', css(c ? c[0] : OFF))); shines.forEach((n) => set(n, 'opacity', c ? 0.6 : 0)); });
    for (const x of [left, right]) {
      const { side, top, shade } = upright(x - 25, x + 25, 178, 290, 0.035);
      glows.push(add('rect', { x: x - 26, y: 180, width: 52, height: 110, filter: 'url(#soft)' }, g));
      add('ellipse', { cx: x, cy: 291, rx: 34, ry: 5, fill: '#000', opacity: 0.5, filter: 'url(#contact)' }, g);
      add('polygon', { points: poly(side), fill: shade }, g);
      add('polygon', { points: poly(top), fill: gear.top }, g);
      add('rect', { x: x - 25, y: 178, width: 50, height: 112, rx: 2, fill: gear.metal }, g);
      shines.push(add('circle', { cx: x, cy: 250, r: 19, fill: 'none', 'stroke-width': 8, filter: 'url(#shine)', opacity: 0 }, g));
      rings.push(shines[shines.length - 1]);
      add('circle', { cx: x, cy: 202, r: 9, fill: '#0c0d10' }, g);
      add('circle', { cx: x, cy: 250, r: 17, fill: '#0c0d10' }, g);
      add('circle', { cx: x, cy: 250, r: 7, fill: '#1c1d22' }, g);
      rings.push(add('circle', { cx: x, cy: 250, r: 19, fill: 'none', 'stroke-width': 3 }, g));
    }
  }
  function microphone() {
    const [u, v] = [36, 230], white = gear === WHITE;   // left of the mat
    const [bx, by] = project(u, v);
    onDesk(disc(u + 3, v + 6, 27), { fill: '#000', opacity: 0.5, filter: 'url(#contact)' }, svg);
    solid(disc(u, v, 24), '#0a0a0c', white ? '#d5d6dd' : '#2a2b31', svg, 4);
    const foot = by - 4;
    add('path', { d: `M${bx} ${foot}V${foot - 40}`, stroke: '#1c1d21', 'stroke-width': 6, 'stroke-linecap': 'round' });
    add('path', { d: `M${bx - 19} ${foot - 52}q19 22 38 0`, stroke: '#26282e', 'stroke-width': 5, fill: 'none', 'stroke-linecap': 'round' });
    const [cx, cy, cw, ch] = [bx - 16, foot - 128, 32, 82];
    add('rect', { x: cx, y: cy, width: cw, height: ch, rx: 16, fill: white ? 'url(#shell)' : 'url(#capsule)' });
    for (let i = 0; i < 6; i++) add('path', { d: `M${cx + 6} ${cy + 13 + i * 6}h${cw - 12}`, stroke: '#000', 'stroke-opacity': 0.35, 'stroke-width': 1.5 });
    add('rect', { x: cx, y: cy + 50, width: cw, height: 5, fill: '#0c0d10', opacity: 0.8 });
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
    tinted = [];
    gear = has.gear === 'white' ? WHITE : DARK;
    room(has);
    const list = has.screens.length ? has.screens : [];
    const all = sizes(list, has.speakers ? 600 : 740);
    const total = all.reduce((sum, [w]) => sum + w, 0) + (all.length - 1) * 14;
    let x = DESK.middle - total / 2;
    const [left, right] = all.length ? [x, x + total] : [560, 840];

    // What moves the air hangs on the left. Panels go there too when that wall is free. The top right corner belongs to the switch.
    const air = has.ac || has.fan || has.vent;
    const hung = has.headset && (has.speakers || right > 995);   // no room for a stand beside the screens
    const both = has.ac || has.fan;                              // something else already hangs or stands where the wall fan would be
    if (has.panels) wallPanels(has.panels, air ? 1120 : 78, air ? 78 : 56, air);
    if (has.ac) airConditioner(64);
    if (has.vent && !both) vent(170, 104);
    else if (has.vent && !(hung && has.panels)) vent(252, has.ac ? 172 : 96);    // with everything at once there is no place left for it
    if (has.fan) standingFan(130);
    if (has.strip) strip();
    deskTop((DESKS[has.desk] || DESKS.dark)[2]);
    washing = { white: 0.2, oak: 0.13, walnut: 0.13 }[has.desk] || 0.28;   // wood keeps its own colour under the light

    if (all.length) for (const [name, value] of [['x', left], ['width', right - left]]) halo.setAttribute(name, value);
    else halo.remove();   // no screens, so nothing shines on the wall behind them
    for (const [name, value] of Object.entries({ gradientUnits: 'userSpaceOnUse', x1: left, y1: 78, x2: right, y2: 254 })) picture[0].parentNode.setAttribute(name, value);
    all.forEach(([w, h], i) => {
      const own = has.laptop && i === 0;
      if (own) { laptopBase(x, w); screen(i, x, w, h, 274, false, left, right); } else screen(i, x, w, h, 254, true, left, right);
      x += w + 14;
    });
    if (has.speakers) speakers(left - 44, right + 44);
    if (has.headset && !hung) headset(right + 80);
    else if (hung && has.panels && air) headset(276, true, has.ac ? 70 : 110);
    else if (hung) headset(Math.min(right + 134, 1128), true);
    if (has.tower) tower(has.pc);
    if (has.mousepad) mousepad(has.laptop);
    if (has.keyboard) keyboard(has.keys, has.laptop);
    if (has.mouse) mouse(has.laptop);
    if (has.controller) controller(has.pad, has.laptop);
    if (has.microphone) microphone();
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
    set(wash, 'opacity', across ? washing : 0);
    for (const { node, at } of tinted) { if (across) set(node, 'fill', css(across[Math.round(at * (across.length - 1))])); set(node, 'opacity', across ? 0.5 : 0); }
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
