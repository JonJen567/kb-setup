// The map of the room: where each light stands, so that effects move through the room the right way.
// data.state.places has only the lights that were moved: { 'hue/<id>': { x, y, width, turn } }.
const FLOW_NAMES = [['right', 'To the right'], ['left', 'To the left'], ['up', 'Away from you'], ['down', 'Towards you'], ['out', 'Outwards']];
const LAMP_DEPTH = 0.1;    // as in engine.rs

let mapLight = null;       // the light chosen on the map
let mapDrag = null;        // { ref, dx, dy, moved } while one is dragged
let mapShape = '';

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
  const within = (v) => Math.round(Math.min(1, Math.max(0, v)) * 1000) / 1000;
  change({ places: { [ref]: { x: within(x), y: within(y), ...(width > 0 && { width: within(width), turn }) } } });
}

function renderMap() {
  const lights = allLights();
  if (!lights.some((l) => l.ref === mapLight)) mapLight = null;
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
    node.style.left = `${s.x * 100}%`;
    node.style.top = `${s.y * 100}%`;
    node.classList.toggle('long', s.width > 0);
    node.classList.toggle('away', data.devices.some((d) => `devices/${d.id}` === ref && d.status !== 'connected'));
    node.setAttribute('aria-pressed', ref === mapLight);
    // A button without a size of its own, so the length is measured on the floor around it.
    node.firstElementChild.style.width = s.width > 0 ? `max(30px, ${s.width * $('mapFloor').clientWidth}px)` : '';
    node.firstElementChild.style.setProperty('--turn', `${s.turn}deg`);
  }
  $('mapReset').hidden = !lights.some((l) => placeOf(l.ref));
  $('mapTools').hidden = !mapLight;
  $('mapHint').hidden = !!mapLight;
  chooser('flow', FLOW_NAMES, data.state.flow || 'right', (flow) => change({ flow }));
  if (!mapLight) return;
  const s = shapeOf(mapLight);
  $('mapName').textContent = lights.find((l) => l.ref === mapLight).name;
  $('mapBack').hidden = !placeOf(mapLight);
  $('mapShape').hidden = !(s.width > 0);
  $('mapWidth').value = Math.round(s.width * 100);
  $('mapWidth').style.setProperty('--at', `${(s.width * 100 - 3) / 0.97}%`);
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
    let look = '';
    if (lit(own)) {
      const { positions } = standardOf(ref);
      const from = Math.min(...positions);
      const span = Math.max(...positions) - from;
      const parts = spotsOf(ref).map((spot) => ({ k: span ? (spot.own - from) / span : 0, color: `rgb(${at(own, spot).join()})` })).sort((a, b) => a.k - b.k);
      look = parts.length > 1 && span ? `linear-gradient(to right, ${parts.map((p) => `${p.color} ${(p.k * 100).toFixed(1)}%`).join()})` : parts[0].color;
    }
    if (body.dataset.look !== look) { body.dataset.look = look; body.style.background = look; }
  }
  const field = $('mapField');
  const pen = field.getContext('2d');
  if (!lit({})) { pen.clearRect(0, 0, field.width, field.height); return; }
  const picture = pen.createImageData(field.width, field.height);
  for (let i = 0; i < field.width * field.height; i++) {
    const [x, y] = [(i % field.width + 0.5) / field.width, (Math.floor(i / field.width) + 0.5) / field.height];
    picture.data.set([...at({}, { own: 0, x, y }), 255], i * 4);
  }
  pen.putImageData(picture, 0, 0);
}

$('mapFloor').addEventListener('pointerdown', (e) => {
  const node = e.target.closest('.spot');
  if (!node || e.button) return;
  const floor = $('mapFloor').getBoundingClientRect();
  const { spot: ref } = node.dataset;
  const s = shapeOf(ref);
  mapDrag = { ref, node, dx: s.x - (e.clientX - floor.left) / floor.width, dy: s.y - (e.clientY - floor.top) / floor.height, x: e.clientX, y: e.clientY, moved: false };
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
  movePlace(mapDrag.ref, { x: (e.clientX - floor.left) / floor.width + mapDrag.dx, y: (e.clientY - floor.top) / floor.height + mapDrag.dy });
});
for (const end of ['pointerup', 'pointercancel']) $('mapFloor').addEventListener(end, () => { mapDrag?.node.classList.remove('lifted'); mapDrag = null; });
$('mapFloor').addEventListener('click', (e) => { const node = e.target.closest('.spot'); if (node && mapLight !== node.dataset.spot) { mapLight = node.dataset.spot; renderMap(); } }); // by keyboard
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
