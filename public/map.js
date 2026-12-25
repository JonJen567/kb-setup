// The map of the room: where each light stands, so that effects move through the room the right way.
// The desk is from 0 to 1 both ways, twice as wide as deep. Whoever sits there is at 0.5,1, in the middle of the room.
// data.state.places has only the lights that were moved: { 'hue/<id>': { x, y, width, turn } }.
const FLOW_NAMES = [['right', 'To the right'], ['left', 'To the left'], ['up', 'Away from you'], ['down', 'Towards you'], ['out', 'Outwards']];
const LAMP_DEPTH = 0.1;    // as in engine.rs

let mapLight = null;       // the light chosen on the map
let mapDrag = null;        // { ref, dx, dy, moved } while one is dragged
let mapShape = '';

// What each view covers: from the left, the right, the far and the near side.
const MAP_VIEWS = { room: [-0.75, 1.75, -0.4, 2.4], desk: [0, 1, 0, 1] };
const MAP_NOTES = { room: 'Your room from above, with you in the middle. Drag each lamp to where it stands, so light and effects come from the right side.',
  desk: 'Your desk from above. Drag each light to its place, so effects move the right way.' };
let mapView = MAP_VIEWS[localStorage.mapView] ? localStorage.mapView : 'room';

const placeOf = (ref) => data.state.places?.[ref] || null;

// Where the points of a light are as standard. Hue lamps stand in a row, in the order of the list.
function standardOf(ref) {
  const [kind, id] = ref.split('/');
  if (kind === 'devices') {
    const d = data.devices.find((x) => x.id === id);
    return { positions: d.positions, depth: d.depth ?? LAMP_DEPTH };
  }
  const used = usedLamps();
  return { positions: [(used.findIndex((l) => l.id === id) + 0.5) / used.length], depth: LAMP_DEPTH };
}
function spotsOf(ref) {
  const { positions, depth } = standardOf(ref);
  return Color.spots(positions, depth, placeOf(ref));
}
// The middle, length and turn a light has now, moved or not. A light with one colour has no length.
function shapeOf(ref) {
  const { positions, depth } = standardOf(ref);
  const from = Math.min(...positions);
  const span = Math.max(...positions) - from;
  return { x: from + span / 2, y: depth, width: span, turn: 0, ...placeOf(ref) };
}

function movePlace(ref, values) {
  const { x, y, width, turn } = { ...shapeOf(ref), ...values };
  const within = (v, from, to) => Math.round(Math.min(to, Math.max(from, v)) * 1000) / 1000;
  const [left, right, far, near] = MAP_VIEWS[mapView];
  change({ places: { [ref]: { x: within(x, left, right), y: within(y, far, near), ...(width > 0 && { width: within(width, 0.03, right - left), turn }) } } });
}

const onDesk = ({ x, y }) => x >= 0 && x <= 1 && y >= 0 && y <= 1;
// What lies on the desk is only a dot in the picture of the whole room. Lamps and strips can be anywhere.
const isSmall = (ref) => mapView === 'room' && standardOf(ref).depth >= 0.5 && onDesk(shapeOf(ref));

// The desk with its screens and the one who sits there, 100 to the width of the desk.
function drawRoom() {
  const screens = hasLaptop() ? [[16, 10]] : data.pc.screens;
  const all = screens.reduce((sum, [w, h]) => sum + Math.max(0.6, w / h), 0) || 1;
  const wide = Math.min(hasLaptop() ? 22 : 26 * all / 1.78, 84);
  let x = 50 - wide / 2;
  const bars = screens.map(([w, h]) => { const part = wide * Math.max(0.6, w / h) / all; const bar = `<rect class="glass" x="${x + 0.6}" y="13" width="${part - 1.2}" height="2.4" rx="1"/>`; x += part; return bar; }).join('');
  const html = `<rect class="walls" x="-74.5" y="-19.5" width="249" height="139" rx="4"/><rect class="desk" x="4" y="8" width="92" height="37" rx="3"/>${bars}
    <rect class="chair" x="40.5" y="50" width="19" height="17" rx="6"/><ellipse class="you" cx="50" cy="56.5" rx="9" ry="4.6"/><circle class="you head" cx="50" cy="55.5" r="4"/><text x="50" y="74">You</text>`;
  if ($('mapRoom').dataset.html !== html) { $('mapRoom').dataset.html = html; $('mapRoom').innerHTML = html; }
}

// A name that would lie on another light or name goes above its own light. Where that is taken too, it waits until someone points at it.
let namesAt = '';
function clearNames() {
  const floor = $('mapFloor');
  const nodes = [...floor.children].filter((n) => !n.classList.contains('small-one'));
  const now = JSON.stringify([floor.clientWidth, mapView, mapLight, nodes.map((n) => [n.title, n.style.left, n.style.top, n.firstElementChild.style.cssText])]);
  if (now === namesAt || mapDrag || !floor.clientWidth) return;
  namesAt = now;
  const box = (e) => e.getBoundingClientRect();
  const hit = (a, b) => a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
  for (const n of nodes) n.classList.remove('above', 'quiet');
  const bodies = nodes.map((n) => box(n.firstElementChild));
  const taken = [];
  const order = nodes.map((n, i) => i).sort((a, b) => (nodes[b].dataset.spot === mapLight) - (nodes[a].dataset.spot === mapLight));   // the chosen one first
  for (const i of order) {
    const name = nodes[i].lastElementChild;
    const free = () => { const at = box(name); return !bodies.some((b, j) => j !== i && hit(at, b)) && !taken.some((t) => hit(at, t)); };
    if (!free()) { nodes[i].classList.add('above'); if (!free()) nodes[i].classList.replace('above', 'quiet'); }
    if (!nodes[i].classList.contains('quiet')) taken.push(box(name));
  }
}

function renderMap() {
  const everything = allLights();
  const [left, right, far, near] = MAP_VIEWS[mapView];
  const inView = ({ ref }) => { const { x, y } = shapeOf(ref); return ref === mapDrag?.ref || (x >= left && x <= right && y >= far && y <= near); };
  const lights = everything.filter(inView);
  if (!lights.some((l) => l.ref === mapLight && !isSmall(l.ref))) mapLight = null;
  chooser('mapView', [['room', 'Room'], ['desk', 'Desk']], mapView, (view) => { mapView = localStorage.mapView = view; mapLight = null; renderMap(); });
  $('map').dataset.view = mapView;
  const elsewhere = everything.length - lights.length;
  $('mapNote').textContent = MAP_NOTES[mapView] + (elsewhere ? ` ${elsewhere === 1 ? '1 light stands' : `${elsewhere} lights stand`} elsewhere in the room.` : '');
  $('mapNear').textContent = mapView === 'room' ? 'Behind you' : 'Where you sit';
  if (mapView === 'room') drawRoom();
  const names = JSON.stringify(lights);
  if (names !== mapShape) {
    mapShape = names;
    const focused = document.activeElement?.dataset?.spot;
    $('mapFloor').replaceChildren(...lights.map(({ ref, name }) => {
      const device = data.devices.find((d) => `devices/${d.id}` === ref);
      return el('button', { type: 'button', className: 'spot', title: name, data: { spot: ref }, aria: { label: `${name}: move with the arrow keys` } },
        el('span', { className: 'body' }), device ? deviceIcon(device) : icon('bulb'), el('span', { className: 'says' }, name));
    }));
    if (focused) document.querySelector(`[data-spot="${focused}"]`)?.focus();
  }
  for (const node of $('mapFloor').children) {
    const { spot: ref } = node.dataset;
    const s = shapeOf(ref);
    const small = isSmall(ref);
    node.style.left = `${(s.x - left) / (right - left) * 100}%`;
    node.style.top = `${(s.y - far) / (near - far) * 100}%`;
    node.classList.toggle('small-one', small);
    node.tabIndex = small ? -1 : 0;
    node.classList.toggle('long', s.width > 0);
    node.classList.toggle('away', data.devices.some((d) => `devices/${d.id}` === ref && d.status !== 'connected'));
    node.setAttribute('aria-pressed', ref === mapLight);
    // A button without a size of its own, so the length is measured on the floor around it.
    node.firstElementChild.style.width = s.width > 0 ? `max(${small ? 6 : 30}px, ${s.width / (right - left) * $('mapFloor').clientWidth}px)` : '';
    node.firstElementChild.style.setProperty('--turn', `${s.turn}deg`);
  }
  clearNames();
  $('mapReset').hidden = !everything.some((l) => placeOf(l.ref));
  $('mapTools').hidden = !mapLight;
  $('mapHint').hidden = !!mapLight;
  chooser('flow', FLOW_NAMES, data.state.flow || 'right', (flow) => change({ flow }));
  if (!mapLight) return;
  const s = shapeOf(mapLight);
  $('mapName').textContent = lights.find((l) => l.ref === mapLight).name;
  $('mapBack').hidden = !placeOf(mapLight);
  $('mapShape').hidden = !(s.width > 0);
  $('mapWidth').max = Math.round((right - left) * 100);
  $('mapWidth').value = Math.round(s.width * 100);
  $('mapWidth').style.setProperty('--at', `${(s.width * 100 - 3) / ($('mapWidth').max - 3) * 100}%`);
  $('mapWidthOut').textContent = `${Math.round(s.width * 100)}%`;
  $('mapTurn').value = s.turn;
  $('mapTurn').style.setProperty('--at', `${s.turn / 3.6}%`);
  $('mapTurnOut').textContent = `${s.turn}°`;
}

// Colours every light on the map, and the floor with what the effect does there.
function paintMap(at, lit) {
  for (const node of $('mapFloor').children) {
    const { spot: ref } = node.dataset;
    const own = ownOf(ref);
    const body = node.firstElementChild;
    let [look, glow] = ['', 'transparent'];
    if (lit(own)) {
      const { positions } = standardOf(ref);
      const from = Math.min(...positions);
      const span = Math.max(...positions) - from;
      const parts = spotsOf(ref).map((spot) => ({ k: span ? (spot.own - from) / span : 0, color: `rgb(${at(own, spot, undefined, ref).join()})` })).sort((a, b) => a.k - b.k);
      look = parts.length > 1 && span ? `linear-gradient(to right, ${parts.map((p) => `${p.color} ${(p.k * 100).toFixed(1)}%`).join()})` : parts[0].color;
      glow = parts[parts.length >> 1].color;
    }
    if (body.dataset.look !== look) { body.dataset.look = look; body.style.background = look; body.style.setProperty('--glow', glow); }
  }
  const field = $('mapField');
  const pen = field.getContext('2d');
  const [left, right, far, near] = MAP_VIEWS[mapView];
  if (!lit({})) { pen.clearRect(0, 0, field.width, field.height); return; }
  const picture = pen.createImageData(field.width, field.height);
  for (let i = 0; i < field.width * field.height; i++) {
    const x = left + (i % field.width + 0.5) / field.width * (right - left);
    const y = far + (Math.floor(i / field.width) + 0.5) / field.height * (near - far);
    picture.data.set([...at({}, { own: 0, x, y }), 255], i * 4);
  }
  pen.putImageData(picture, 0, 0);
}

// Where in the room the pointer is.
function mapAt(e, floor) {
  const [left, right, far, near] = MAP_VIEWS[mapView];
  return [left + (e.clientX - floor.left) / floor.width * (right - left), far + (e.clientY - floor.top) / floor.height * (near - far)];
}

$('mapFloor').addEventListener('pointerdown', (e) => {
  const node = e.target.closest('.spot');
  if (!node || e.button || node.classList.contains('small-one')) return;
  const floor = $('mapFloor').getBoundingClientRect();
  const { spot: ref } = node.dataset;
  const s = shapeOf(ref);
  mapDrag = { ref, node, dx: s.x - mapAt(e, floor)[0], dy: s.y - mapAt(e, floor)[1], x: e.clientX, y: e.clientY, moved: false };
  node.setPointerCapture(e.pointerId);
  mapLight = ref;
  renderMap();
});
$('mapFloor').addEventListener('pointermove', (e) => {
  if (!mapDrag) return;
  if (!mapDrag.moved && Math.hypot(e.clientX - mapDrag.x, e.clientY - mapDrag.y) < 4) return; // only a click so far
  mapDrag.moved = true;
  mapDrag.node.classList.add('lifted');
  const floor = $('mapFloor').getBoundingClientRect();
  const [x, y] = mapAt(e, floor);
  movePlace(mapDrag.ref, { x: x + mapDrag.dx, y: y + mapDrag.dy });
});
for (const end of ['pointerup', 'pointercancel']) $('mapFloor').addEventListener(end, () => { mapDrag?.node.classList.remove('lifted'); mapDrag = null; clearNames(); });
$('mapFloor').addEventListener('click', (e) => { const node = e.target.closest('.spot:not(.small-one)'); if (node && mapLight !== node.dataset.spot) { mapLight = node.dataset.spot; renderMap(); } }); // by keyboard
$('mapFloor').addEventListener('keydown', (e) => {
  const step = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
  const ref = e.target.closest('.spot')?.dataset.spot;
  if (!step || !ref) return;
  e.preventDefault();
  mapLight = ref;
  const { x, y } = shapeOf(ref);
  movePlace(ref, { x: x + step[0] * 0.02, y: y + step[1] * 0.04 });
});
$('mapWidth').oninput = (e) => movePlace(mapLight, { width: e.target.value / 100 });
$('mapTurn').oninput = (e) => movePlace(mapLight, { turn: +e.target.value });
$('mapBlink').onclick = () => api('/api/blink', { light: mapLight }).catch((e) => banner(`The light did not blink: ${e.message}`));
$('mapLook').onclick = () => chooseLight(mapLight);
$('mapBack').onclick = () => change({ places: { [mapLight]: null } });
$('mapReset').onclick = () => change({ places: Object.fromEntries(Object.keys(data.state.places).map((ref) => [ref, null])) });
addEventListener('resize', () => { if (data) renderMap(); });
