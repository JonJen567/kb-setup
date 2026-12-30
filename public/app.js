// The control page: shows the service's state and sends changes to it.
const $ = (id) => document.getElementById(id);
const SWATCHES = [['Candle', '#ff9a3d'], ['Warm white', '#ffc58a'], ['Daylight', '#fff4ea'], ['Red', '#ff1a1a'],
  ['Pink', '#ff2d92'], ['Purple', '#8a2bff'], ['Blue', '#1a4dff'], ['Cyan', '#00d5ff'], ['Green', '#12e05a']];
const EFFECT_NAMES = {
  static: 'Solid', breathe: 'Breathe', candle: 'Candle', cycle: 'Cycle', wave: 'Wave', blend: 'Blend', music: 'Music', screen: 'Screen', movie: 'Movie',
};
const EFFECT_NOTES = {
  music: 'Follows sound from music players and web browsers. Games and calls are ignored.',
  screen: 'Follows your screen quickly, for games. Nothing is recorded.',
  movie: 'Follows your screen slowly, for films. Cuts and flashes are smoothed out. Nothing is recorded.',
};
const OWN = { color: null, brightness: null, effect: null, speed: null, intensity: null, palette: null };
const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const WEEK = [1, 2, 3, 4, 5, 6, 0]; // Monday first
const RAINBOW = 'linear-gradient(to right, red, #ff0, lime, cyan, blue, #f0f, red)';

let data = null;
let pending = {};      // changes not yet sent
let sending = null;      // the sending that goes on now, which says whether all went well
let stopped = false;
let shape = '';        // what the lists were last built from
let target = 'room';   // 'room', a group id or one light: what the main controls change
let editing = null;    // the group being edited, or null
let choosing = false;  // whether the Hue list shows every lamp, to add or remove some
let timer = null;      // the schedule entry being edited, or null
let tab = ['own', 'air', 'sound', 'games', 'mouse', 'storage', 'setup'].find((t) => location.hash === `#${t}`) || (location.hash === '#fan' ? 'air' : 'lights');
let dragging = false;  // the fan's own-speed slider is held
let fanBusy = false;   // a change is on its way to the fan
let live = {};         // screen colours and sound level, for the preview

// One of the drawn icons in index.html.
function icon(name) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('class', 'i');
  svg.setAttribute('aria-hidden', 'true');
  svg.append(document.createElementNS('http://www.w3.org/2000/svg', 'use'));
  svg.firstChild.setAttribute('href', `#i-${name}`);
  return svg;
}
const DEVICE_ICONS = { keyboard: 'keyboard', mouse: 'mouse', mousepad: 'mousepad', controller: 'games', pclogo: 'tower', pc: 'tower', strip: 'strip', panels: 'panels', headset: 'headset', speaker: 'speaker' };
const deviceIcon = (d) => icon(DEVICE_ICONS[d.id] || DEVICE_ICONS[d.kind] || 'bulb');
// The part of the picture a device lights up.
const partOf = (d) => ({ pclogo: 'tower', pc: 'tower', speaker: 'speakers' }[d.kind || d.id] || d.kind || d.id);
const sentence = (words) => (/[.!?]$/.test(words) ? words : `${words}.`);
function say(id, error) { $(id).textContent = error ? sentence(error.message || error) : ''; $(id).hidden = !error; }

function el(tag, props = {}, ...children) {
  const { aria = {}, data: marks = {}, ...rest } = props;
  const node = Object.assign(document.createElement(tag), rest);
  for (const [k, v] of Object.entries(aria)) node.setAttribute(`aria-${k}`, v);
  Object.assign(node.dataset, marks);
  node.append(...children);
  return node;
}

async function api(path, body) {
  const res = await fetch(path, body && {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
  });
  const json = await res.json();
  if (!res.ok) throw new Error(json.error);
  return json;
}

function banner(text) { $('banner').textContent = text; $('banner').hidden = !text; }

/* ---- State ---- */

const ownOf = (ref) => { const [kind, id] = ref.split('/'); return data.state[kind][id] || {}; };
// Red while the microphone is muted, as the service shows it.
const signs = (ref) => data.mic?.muted && !!data.state.mic && ref.startsWith('devices/') && ['all', ref.slice(8)].includes(data.state.micLight);
const hasOwn = (own) => Object.keys(OWN).some((k) => own[k]);
const usedLamps = () => data.hue.lights.filter((l) => data.state.hue[l.id]?.included);
// Every light the app controls, as { ref, name }.
const allLights = () => [
  ...data.devices.map((d) => ({ ref: `devices/${d.id}`, name: d.name })),
  ...usedLamps().map((l) => ({ ref: `hue/${l.id}`, name: l.name })),
];
// What the main controls change when it is not the whole room: a group, or one light as a group of its own.
const group = () => {
  if (!target.includes('/')) return data.state.groups.find((g) => g.id === target);
  const one = allLights().find((l) => l.ref === target);
  return one && { id: target, name: one.name, lights: [target], single: true };
};
// A group remembers lamps that were removed from the app, but they take no part.
const members = () => allLights().filter((l) => group().lights.includes(l.ref)).map((l) => l.ref);
// The look the main controls display.
const targetLook = () => Color.look(data.state, (group() && members().length) ? ownOf(members()[0]) : {});

function merge(into, patch) {
  for (const [k, v] of Object.entries(patch)) {
    if (k === 'places') { into.places = { ...into.places, ...v }; continue; }
    if (k !== 'devices' && k !== 'hue') { into[k] = v; continue; }
    into[k] ??= {};
    for (const [id, values] of Object.entries(v)) into[k][id] = { ...into[k][id], ...values };
  }
}

// Shows a change at once and sends it. Fast drags are merged into fewer requests.
function change(patch) {
  merge(data.state, patch);
  if ([...Object.keys(OWN), 'devices', 'hue'].some((k) => patch[k] !== undefined)) data.state.scene = null;
  merge(pending, patch);
  render();
  sending ??= sendPending().finally(() => { sending = null; });
  return sending;
}
async function sendPending() {
  try {
    while (Object.keys(pending).length) {
      const body = pending;
      pending = {};
      await api('/api/state', body);
      await new Promise((r) => setTimeout(r, 60));
    }
    banner('');
    return true;
  } catch (e) { pending = {}; banner(`Change not applied: ${e.message}`); return false; } // what was changed meanwhile must not go out later with something else
}

const changeLight = (ref, values) => { const [kind, id] = ref.split('/'); return change({ [kind]: { [id]: values } }); };

// Changes the room, or every light in the selected group.
function changeTarget(values) {
  if (!group()) return change(values);
  const patch = { devices: {}, hue: {} };
  for (const ref of members()) { const [kind, id] = ref.split('/'); patch[kind][id] = values; }
  return change(patch);
}

// Some effects ignore the chosen colour, so picking one returns to Solid.
function pickColor(color) {
  const { effect } = targetLook();
  const keep = Color.USES_COLOR.includes(effect) ? effect : 'static';
  changeTarget({ color, effect: keep, ...(!group() && { power: true }) });
}

/* ---- Scenes ---- */

const allScenes = () => [...Scenes.BUILT_IN, ...data.state.scenes];

// What a scene looks like, as a CSS background.
function swatchOf({ look, devices, hue }) {
  const own = [...Object.values(devices || {}), ...Object.values(hue || {})].filter((l) => l.on !== false && l.color).map((l) => l.color);
  if (look.effect === 'movie') return 'linear-gradient(120deg, #283c78, #5a3c82 30%, #dc6e46 60%, #ffa050)';
  if (look.effect === 'screen') return 'linear-gradient(160deg, #8ba3c7, #7d9eac 45%, #4c7350 70%, #1f3d1d)';
  if (['cycle', 'wave'].includes(look.effect) && !own.length) return RAINBOW;
  const colors = [...new Set([...(Color.USES_PALETTE.includes(look.effect) ? look.palette : [look.color]), ...own])];
  const dim = (hex) => `rgb(${Color.scale(Color.hexToRgb(hex), 0.35 + 0.65 * look.brightness / 100).join()})`;
  return colors.length > 1 ? `linear-gradient(120deg, ${colors.map(dim).join()})` : dim(colors[0]);
}

async function showScene(id) {
  try { data = await api('/api/scene', { id }); render(); banner(''); } catch (e) { banner(`Scene not shown: ${e.message}`); }
}

// What was deleted last. Undo puts it back where it was, for as long as the line about it stands.
let lost = null, lostTimer = 0;
function showLost() {
  $('lost').hidden = !lost;
  if (lost) $('lostText').textContent = `${lost.what} is deleted.`;
}
function deleteFrom(list, id, what) {
  const all = data.state[list], at = all.findIndex((x) => x.id === id);
  if (at < 0) return;
  lost = { list, at, what, one: all[at] };
  clearTimeout(lostTimer); lostTimer = setTimeout(() => { lost = null; showLost(); }, 8000);
  showLost();
  change({ [list]: all.filter((x) => x.id !== id) });
}
$('lostBack').onclick = () => {
  const { list, at, one } = lost, now = data.state[list];
  lost = null; showLost();
  if (!now.some((x) => x.id === one.id)) change({ [list]: [...now.slice(0, at), one, ...now.slice(at)] });
  else render(); // it is back already, and the keyboard still needs a place to go
};

function buildScenes() {
  const card = (s, saved) => {
    const block = el('span', { className: 'look' });
    block.style.background = swatchOf(s);   // the scene's own colours
    const button = el('button', { type: 'button', data: { scene: s.id }, onclick: () => showScene(s.id) }, block, el('span', { className: 'label' }, s.name));
    const remove = el('button', { type: 'button', className: 'remove', textContent: 'Delete', aria: { label: `Delete ${s.name}` },
      onclick: () => deleteFrom('scenes', s.id, s.name) });
    const share = el('button', { type: 'button', className: 'remove share', textContent: 'Share', aria: { label: `Save ${s.name} as a file` }, onclick: () => shareScene(s) });
    return el('div', { className: saved ? 'card own' : 'card' }, button, ...(saved ? [share, remove] : []));
  };
  $('scenes').replaceChildren(
    ...Scenes.BUILT_IN.map((s) => card(s, false)), ...data.state.scenes.map((s) => card(s, true)),
    el('div', { className: 'card' }, el('button', { type: 'button', id: 'sceneNew',
      onclick: () => { noteScene(''); $('sceneForm').hidden = false; $('sceneName').value = ''; $('sceneName').focus(); } },
    el('span', { className: 'look add', textContent: '+', aria: { hidden: true } }), el('span', { className: 'label' }, 'Save this look'))),
  );
}

async function saveScene(name) {
  const { state } = data;
  const strip = (lights) => Object.fromEntries(Object.entries(lights).map(([id, { included, ...own }]) => [id, own]));
  const look = Object.fromEntries(Object.keys(OWN).map((k) => [k, state[k]]));
  const scene = { id: crypto.randomUUID(), name, look, devices: strip(state.devices), hue: strip(state.hue) };
  if (await change({ scenes: [...state.scenes, scene] })) await showScene(scene.id);
  else { state.scenes = state.scenes.filter((s) => s.id !== scene.id); render(); }
}

// One scene as a file, to give to someone else or to take from them.
const noteScene = (words) => { $('sceneNote').textContent = words; $('sceneNote').hidden = !words; };
async function shareScene({ id, devices, hue }) {
  const own = Object.keys({ ...devices, ...hue }).length ? ' Colours you gave single lights are not in it.' : '';
  try { noteScene(`Saved in your Downloads folder as \u201c${(await api('/api/scene/share', { id })).name}\u201d.${own}`); } catch (e) { noteScene(`${e.message}.`); }
}
async function addScene(file) {
  let read = null;
  try { read = file.size < 1e5 && JSON.parse(await file.text()); } catch { /* said below */ }
  const { name, look } = (read?.program === 'KB.Setup' && read.scene) || {};
  if (!name || !look) { noteScene('That file is not a scene from KB.Setup.'); return; }
  const scene = { id: crypto.randomUUID(), name, look: Object.fromEntries(Object.keys(OWN).map((k) => [k, look[k]])), devices: {}, hue: {} };
  // Checked before it is shown, as anyone can have written it.
  try { data = await api('/api/state', { scenes: [...data.state.scenes, scene] }); } catch (e) { noteScene(`${e.message}. The scene was not added.`); return; }
  $('sceneForm').hidden = true;
  render(); noteScene(`\u201c${name}\u201d was added.`);
}

/* ---- Schedule ---- */

function dayText(days) {
  if (days.length === 7) return 'Every day';
  const key = [...days].sort().join('');
  if (key === '12345') return 'Weekdays';
  if (key === '06') return 'Weekends';
  return WEEK.filter((d) => days.includes(d)).map((d) => DAYS[d]).join(', ');
}
const SHIFTS = [[-60, '1 hour before'], [-30, '30 min before'], [-15, '15 min before'], [0, 'At that moment'], [15, '15 min after'], [30, '30 min after'], [60, '1 hour after']];
// What follows the sun shows today's time, and a dash while the town is not known or there is no sunset today.
// Where the sun stays down all day both are at noon, and nothing happens at sunrise.
function timeOf(s) {
  if (!s.sun) return s.time;
  if (!data.sun[s.sun] || (s.sun === 'up' && data.sun.up === data.sun.down)) return '–';
  const [h, m] = data.sun[s.sun].split(':').map(Number);
  const at = (h * 60 + m + (s.shift || 0) + 1440) % 1440;
  return `${String(Math.floor(at / 60)).padStart(2, '0')}:${String(at % 60).padStart(2, '0')}`;
}
function sunText({ sun, shift }) {
  if (!sun) return '';
  const name = sun === 'up' ? 'Sunrise' : 'Sunset';
  const moved = shift ? (SHIFTS.find(([m]) => m === shift)?.[1] || `${Math.abs(shift)} min ${shift < 0 ? 'before' : 'after'}`).toLowerCase() : '';
  return `${moved ? `${moved.charAt(0).toUpperCase()}${moved.slice(1)} ${name.toLowerCase()}` : name}${data.sun.place ? '' : ', waits until you choose your town'}. `;
}
// What a time can do besides the lights. The names are those of fan::scheduled.
const FAN_TIMES = { 'fan-on': 'Fan on', 'fan-off': 'Fan off', 'fan-night': 'Fan: Night', 'fan-party': 'Fan: Party' };
function timerText({ days, action, fade }) {
  const what = { on: 'Turn on', off: 'Turn off', ...FAN_TIMES }[action] || allScenes().find((s) => s.id === action)?.name || 'Deleted scene';
  return [what, `${dayText(days)}${fade ? `, fading over ${fade} min` : ''}`];
}

function buildTimers() {
  const list = [...data.state.schedule].sort((a, b) => timeOf(a).localeCompare(timeOf(b)));
  $('timers').replaceChildren(...(list.length ? list.map((s) => {
    const [what, when] = timerText(s);
    const on = el('input', { type: 'checkbox', className: 'switch', checked: s.enabled, aria: { label: `${timeOf(s)} ${what}` },
      onchange: () => change({ schedule: data.state.schedule.map((x) => (x.id === s.id ? { ...x, enabled: on.checked } : x)) }) });
    return el('div', { className: `row${s.enabled ? '' : ' quietrow'}` }, el('span', { className: 'time' }, timeOf(s)),
      el('div', { className: 'name' }, what, el('small', {}, sunText(s) + when)),
      el('button', { type: 'button', className: 'small', textContent: 'Edit', aria: { label: `Edit ${timeOf(s)}` }, onclick: () => editTimer(s) }), on);
  }) : [el('p', { className: 'note', textContent: 'Nothing scheduled. Add a time to wake up to a slow sunrise or have the lights go off at night. The PC must be on and awake then.' })]));
}

function editTimer(s) {
  timer = s || { id: crypto.randomUUID(), enabled: true, time: '07:00', days: [1, 2, 3, 4, 5], action: 'on', fade: 20 };
  $('timerWhen').value = timer.sun || '';
  $('timerTime').value = timer.time;
  $('timerShift').value = timer.shift || 0;
  if (!$('timerShift').value) $('timerShift').value = 0;
  askTown = false;
  $('timerAction').replaceChildren(...[['on', 'Turn on'], ['off', 'Turn off'], ...allScenes().map((x) => [x.id, x.name]), ...(data.fan.ip || FAN_TIMES[timer.action] ? Object.entries(FAN_TIMES) : [])]
    .map(([value, textContent]) => el('option', { value, textContent })));
  $('timerAction').value = timer.action;
  if (!$('timerAction').value) $('timerAction').value = 'on';
  $('timerFade').value = timer.fade;
  showFade();
  document.querySelectorAll('#timerDays input').forEach((i) => { i.checked = timer.days.includes(+i.value); });
  $('timerDelete').hidden = !s;
  $('timerError').hidden = true;
  render();
  $(timer.sun ? 'timerWhen' : 'timerTime').focus();
}

const showFade = () => { $('timerFade').parentElement.hidden = $('timerAction').value in FAN_TIMES; }; // only lights fade

// The part of the form that goes with a clock time, or with the sun.
let askTown = false, whenShown = '';
function showWhen() {
  const sun = $('timerWhen').value, { place, up, down } = data.sun;
  const now = JSON.stringify([sun, data.sun, askTown]);
  if (now === whenShown) return; // or the button in it would lose the focus
  whenShown = now;
  $('timerTimeField').hidden = !!sun;
  $('timerTime').required = !sun; // or the browser refuses a form whose empty field cannot be seen
  $('timerShiftField').hidden = !sun;
  $('timerTown').hidden = !sun;
  $('townForm').hidden = !!place && !askTown;
  $('townNote').replaceChildren(...(place && !askTown ? [up && up === down ? `${place}: the sun does not rise today. Sunset counts as ${down}. ` : up ? `${place}: the sun rises at ${up} and sets at ${down} today. ` : `${place}: the sun does not set today. `,
    el('button', { type: 'button', className: 'link', textContent: 'Change town', onclick: () => { askTown = true; showWhen(); $('townName').focus(); } })]
    : ['The name is sent to open-meteo.com once, to learn where it is. The rest is worked out on this PC.']));
}
async function findTown() {
  $('townFind').disabled = true;
  $('timerError').hidden = true;
  try { data = await api('/api/place', { name: $('townName').value }); askTown = false; render(); } catch (e) { say('timerError', e); }
  $('townFind').disabled = false;
}

/* ---- Lists ---- */

// Brightness, a way to the other settings, and "Match room", under the name of one light.
function finer(ref, name, dimmable = true) {
  const level = el('input', { type: 'range', min: 1, max: 100, aria: { label: `Brightness of ${name}` }, data: { level: ref },
    oninput: () => changeLight(ref, { brightness: +level.value }) });
  return el('div', { className: 'finer' }, ...(dimmable ? [level, el('output')] : []),
    el('button', { type: 'button', className: 'small', textContent: 'Match room', data: { own: ref }, onclick: () => changeLight(ref, OWN) }),
    el('button', { type: 'button', className: 'small', textContent: 'Effects', title: 'Choose colours, effect and speed for only this light', aria: { label: `Effects of ${name}` },
      onclick: () => chooseLight(ref) }));
}
function chooseLight(ref) {
  target = ref;
  editing = null;
  render();
  if (shows('colour')) items.colour.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
}

// Colour and on/off for one light.
function controls(ref, name) {
  const color = el('input', { type: 'color', title: 'Give this light its own colour', aria: { label: `Colour of ${name}` },
    data: { follows: ref }, oninput: () => changeLight(ref, { color: color.value, effect: null }) });
  const on = el('input', { type: 'checkbox', className: 'switch', aria: { label: name }, data: { on: ref },
    onchange: () => changeLight(ref, { on: on.checked }) });
  return [color, on];
}

function buildLists() {
  $('devices').replaceChildren(...data.devices.map((d) => el('div', { className: 'row' },
    el('span', { className: 'kind' }, deviceIcon(d)),
    el('div', { className: 'name' }, d.name, el('small', { data: { status: d.id } })),
    ...controls(`devices/${d.id}`, d.name), finer(`devices/${d.id}`, d.name))));
  if (!data.devices.length) $('devices').append(el('div', { className: 'empty' }, el('p', { className: 'note', textContent: 'KB.Setup can search your network for lamps, learn a keyboard or mouse, and use OpenRGB for parts inside the PC.' }),
    el('button', { type: 'button', className: 'main', textContent: 'Add lights', onclick: () => { setupPart = 'devices'; document.querySelector('[data-tab="setup"]').click(); } })));

  const { lights, paired, error } = data.hue;
  const used = usedLamps();
  const all = choosing || !used.length;
  const out = [];
  if (paired && lights.length && all) {
    out.push(el('p', { className: 'note', textContent: 'Tick the lamps to keep here. The others are left alone and stay in your Hue app.' }));
  }
  if (paired && !lights.length && !error) out.push(el('p', { className: 'note', textContent: 'Reading lamps from the bridge…' }));
  let room = null;
  for (const l of all ? lights : used) {
    if (l.room !== room) { room = l.room; out.push(el('h3', { textContent: room })); }
    const detail = l.color ? [] : [el('small', { textContent: 'White only' })];
    if (!all) {
      out.push(el('div', { className: 'row' }, el('span', { className: 'kind' }, icon('bulb')), el('div', { className: 'name' }, l.name, ...detail), ...controls(`hue/${l.id}`, l.name), finer(`hue/${l.id}`, l.name, l.dimmable)));
      continue;
    }
    const tick = el('input', { type: 'checkbox', className: 'pick', id: `pick-${l.id}`, checked: used.includes(l),
      onchange: () => { choosing = true; change({ hue: { [l.id]: { included: tick.checked } } }); } });
    out.push(el('div', { className: 'row' }, tick, el('label', { className: 'name', htmlFor: tick.id }, l.name, ...detail)));
  }
  $('lamps').replaceChildren(...out);
  $('lampEdit').hidden = !paired || !used.length;
  $('lampEdit').textContent = choosing ? 'Done' : 'Choose lamps';

  $('targets').replaceChildren(
    ...[{ id: 'room', name: 'Whole room' }, ...data.state.groups, ...(group()?.single ? [group()] : [])].map((g) => el('button', {
      type: 'button', textContent: g.name, data: { target: g.id }, onclick: () => { target = g.id; editing = null; render(); } })),
    el('button', { type: 'button', className: 'new', textContent: 'New group', onclick: () => editGroup(null) }),
  );
}

// Opens the group form: for a new group when g is null.
function editGroup(g) {
  editing = g || { id: crypto.randomUUID(), name: '', lights: [] };
  $('groupName').value = editing.name;
  $('groupDelete').hidden = !g;
  $('groupError').hidden = true;
  $('groupLights').replaceChildren(...allLights().map(({ ref, name }) => el('div', { className: 'row' },
    el('input', { type: 'checkbox', className: 'pick', value: ref, id: `member-${ref}`, checked: editing.lights.includes(ref) }),
    el('label', { className: 'name', htmlFor: `member-${ref}` }, name))));
  render();
  $('groupName').focus();
}

/* ---- Drawing ---- */

// Cards for things that are not here stay away, and with them the pages that have no others.
const units = () => data.air || [];
const mouseHere = () => data.mouse.connected || data.devices.some((d) => d.id === 'mouse');
const litKeys = () => data.devices.some((d) => d.keys); // a keyboard of which it is known where each key is
const nothingYet = () => !data.devices.length && !data.hue.paired && !units().length && !data.fan.ip && !data.home.connected;

// What the picture shows: what was found, unless its owner decided otherwise.
const PARTS = [['screens', 'Screens'], ['keyboard', 'Keyboard'], ['mouse', 'Mouse'], ['mousepad', 'Mousepad'], ['tower', 'PC'], ['controller', 'Controller'],
  ['headset', 'Headset'], ['speakers', 'Speakers'], ['microphone', 'Microphone']];
// How those parts look. The first of each list is the standard, and is not kept.
const LOOKS = [
  ['pc', 'PC', [['auto', 'As found'], ['fans', 'Tower with fans'], ['plain', 'Plain tower'], ['small', 'Small PC'], ['laptop', 'Laptop']]],
  ['keys', 'Keyboard', [['full', 'Full size'], ['compact', 'Without number keys'], ['small', 'Small']]],
  ['pad', 'Controller', [['auto', 'As found'], ['ps5', 'PlayStation 5'], ['ps4', 'PlayStation 4'], ['xbox', 'Xbox']]],
  ['gear', 'Colour of your things', [['black', 'Black'], ['white', 'White']]],
  ['desk', 'Desk', [['dark', 'Dark'], ['walnut', 'Walnut'], ['oak', 'Oak'], ['white', 'White']]],
  ['wall', 'Wall', [['dark', 'Dark'], ['blue', 'Blue'], ['warm', 'Warm'], ['grey', 'Grey']]],
];
const hasLaptop = () => (data.picture.pc ? data.picture.pc === 'laptop' : data.pc.laptop);
function foundParts() {
  const here = new Set(data.devices.map(partOf));
  const laptop = hasLaptop();
  return { screens: true, keyboard: !laptop || here.has('keyboard'), mouse: !laptop || here.has('mouse'), mousepad: here.has('mousepad'), tower: !laptop || here.has('tower'),
    controller: here.has('controller'), headset: here.has('headset'), speakers: here.has('speakers'), microphone: false };
}
function buildPicture() {
  const has = { ...foundParts(), ...data.picture };
  const panels = data.devices.find((d) => d.kind === 'panels');
  const pad = data.devices.find((d) => partOf(d) === 'controller');
  has.pc ??= data.devices.some((d) => d.id === 'pclogo') ? 'logo' : 'fans';
  has.pad ??= !pad ? 'xbox' : /dualshock/i.test(pad.name) ? 'ps4' : /dualsense|playstation/i.test(pad.name) ? 'ps5' : 'xbox';
  Scene.build({ ...has, screens: has.screens ? data.pc.screens : [], laptop: hasLaptop(),
    strip: data.devices.some((d) => d.kind === 'strip'), panels: panels ? panels.positions.length : 0,
    ac: units().some((u) => u.kind === 'ac'), fan: units().some((u) => u.kind === 'fan'), vent: !!data.fan.ip });
}

// The keyboard keeps its place when something is drawn again, hidden or taken away: on the same thing, else on what came
// in its place, else in the same card, else on the page in the menu. Never on a button that takes something away.
const PRESSABLE = 'a[href], button, summary, input, select, textarea, [tabindex="0"]', TAKES_AWAY = /^(remove|delete|forget|disconnect|empty)/i;
const signOf = (e) => e.id || e.getAttribute('aria-label') || `${e.tagName} ${e.textContent}`;
const onPage = (e) => e.isConnected && e.getClientRects().length > 0;
let keysOn = null, byKey = false;
document.addEventListener('keydown', (e) => {
  byKey = true;
  if (e.repeat && e.key === 'Enter' && e.target.tagName !== 'TEXTAREA') e.preventDefault(); // held down it counts once, so it never answers "Press again"
}, true);
document.addEventListener('pointerdown', (e) => { byKey = false; if (!e.target.closest(PRESSABLE)) keysOn = null; }, true);
document.addEventListener('focusin', ({ target }) => {
  const home = target.parentElement?.closest('[id]') || document.body;
  let row = target;
  while (row.parentElement && row.parentElement !== home) row = row.parentElement;
  keysOn = { target, home, sign: signOf(target), row: [...home.children].indexOf(row), item: target.closest('.item') };
});
function holdPlace() {
  if (!keysOn) return;
  const { target, sign, item } = keysOn, at = document.activeElement;
  if (onPage(target) && target.disabled) { keysOn.busy = true; return; } // it gets the keyboard back when it is done
  if (at !== document.body && at !== target) return;
  if (onPage(target) && !keysOn.busy) { if (at !== target) keysOn = null; return; } // left on purpose
  const home = keysOn.home.isConnected ? keysOn.home : $(keysOn.home.id), row = home?.children[Math.min(keysOn.row, home.children.length - 1)];
  const same = home ? [...home.querySelectorAll(PRESSABLE)].filter((e) => signOf(e) === sign && onPage(e)) : [];
  let to = same.find((e) => row?.contains(e)) || same[0];
  if (to?.disabled) return;
  if (!to && byKey) {
    const first = (box) => box && [...box.querySelectorAll(PRESSABLE)].find((e) => onPage(e) && !e.disabled && !TAKES_AWAY.test(e.textContent));
    const back = $(home?.closest('[data-back]')?.dataset.back);
    to = (back && onPage(back) && back) || first(row) || first(home) || first(item) || document.querySelector('[data-tab][aria-selected=true]');
  }
  to?.focus({ preventScroll: true });
}

function render() {
  renderUpdate();
  const { state, devices, hue } = data;
  for (const id of ['dpi', 'dpinote']) items[id].firstElementChild.hidden = !mouseHere();
  const lit = allLights().length > 0;   // without a light there is nothing for these to steer
  for (const id of ['scenes', 'colour', 'schedule', 'more']) items[id].firstElementChild.hidden = !lit;
  $('power').parentElement.hidden = !lit;
  $('huePanel').hidden = !hue.paired;
  $('mapPanel').hidden = !lit;
  $('deskPanel').hidden = !devices.length && hue.paired;
  $('welcome').hidden = !nothingYet();
  renderFan();
  renderUnits();
  placeCards();
  renderStorage();
  tidyPages();
  const accent = dress();
  buildPicture();
  document.querySelectorAll('[data-in]').forEach((s) => { s.hidden = s.dataset.in !== tab; });
  document.querySelectorAll('[data-tab]').forEach((b) => b.setAttribute('aria-selected', b.dataset.tab === tab));
  mark();
  renderGames();
  renderPlayers();
  renderMic(state);
  renderSetup();
  if (data.unsaved) banner('Your last changes are not saved yet: another program holds config.json, or the disk is full. KB.Setup keeps trying.');
  else if ($('banner').textContent.startsWith('Your last changes')) banner('');
  // Rebuild the lists only when their contents change, so focus and open pickers survive.
  const now = JSON.stringify([devices.map((d) => [d.id, d.name]), hue.paired, hue.error, hue.lights, usedLamps().length,
    usedLamps().map((l) => l.id), choosing, state.groups, state.scenes, state.schedule, data.sun, group()?.single && target]);
  if (now !== shape) {
    shape = now;
    buildLists();
    buildScenes();
    buildTimers();
  }
  renderOwnControls(state);
  renderDeviceStatus(devices);
  $('power').checked = state.power;
  renderNow();

  renderTarget(state);

  renderColour(state, accent);

  $('timerForm').hidden = !timer;
  if (timer && document.activeElement?.id !== 'townName') showWhen();
  $('timerNew').hidden = !!timer;
  $('away').value = state.away;
  $('keys').checked = state.keys;
  $('helperError').textContent = data.helperError || '';
  $('helperError').hidden = !data.helperError;

  $('hueError').textContent = hue.error || '';
  $('hueError').hidden = !hue.error;
  renderMap();
  renderLook();
  renderArranging();
  holdPlace();
}

// The colour, level and on-switches of single lights, wherever they are shown.
function renderOwnControls(state) {
  document.querySelectorAll('[data-follows]').forEach((i) => {
    if (i !== document.activeElement) i.value = ownOf(i.dataset.follows).color || state.color;
  });
  document.querySelectorAll('[data-level]').forEach((i) => {
    const level = ownOf(i.dataset.level).brightness || state.brightness;
    if (i !== document.activeElement || +i.value !== level) i.value = level;
    i.style.setProperty('--at', `${level}%`);
    i.nextElementSibling.textContent = `${level}%`;
  });
  document.querySelectorAll('[data-own]').forEach((b) => { b.hidden = !hasOwn(ownOf(b.dataset.own)); });
  document.querySelectorAll('[data-on]').forEach((s) => { s.checked = ownOf(s.dataset.on).on !== false; });
}

// The state line under each device, with its battery.
function renderDeviceStatus(devices) {
  for (const d of devices) {
    const s = document.querySelector(`[data-status="${d.id}"]`);
    const b = d.battery;
    s.textContent = { connected: d.detail || 'Connected', connecting: 'Connecting…' }[d.status] || d.detail;
    if (b) s.textContent += b.charging ? `, charging (${b.percent}%)` : `, battery ${b.percent}%`;
    s.className = d.status === 'unavailable' || (b && !b.charging && b.percent <= 15) ? 'bad' : '';
  }
}

// The panel heading: the whole room or the chosen group, and the note under it.
function renderTarget(state) {
  if (target !== 'room' && !group()) target = 'room'; // its group was deleted
  const g = group();
  const refs = g ? members() : [];
  document.querySelectorAll('[data-target]').forEach((b) => b.setAttribute('aria-pressed', !editing && b.dataset.target === target));
  $('groupForm').hidden = !editing;
  $('look').hidden = !!editing;
  $('targetName').textContent = g ? g.name : 'Whole room';
  $('targetName').parentElement.hidden = !g; // the button above already says it
  $('targetEdit').hidden = !g || !!g.single;
  $('targetOn').hidden = !g;
  $('targetFollow').hidden = !refs.some((ref) => hasOwn(ownOf(ref)));
  $('targetOn').checked = refs.some((ref) => ownOf(ref).on !== false);
  $('targetOn').setAttribute('aria-label', g ? g.name : '');
  let note = '';
  if (g && !refs.length) note = 'None of this group’s lights are in the app any more. Edit the group to pick others.';
  else if (data.away) note = 'The lights are off because the PC is unused.';
  else if (data.fading) note = `The lights are slowly fading ${data.fading === 'up' ? 'in' : 'out'}. Any change here stops the fade.`;
  else if (data.counting && state.power) note = 'The lights get dimmer until the timer in KB.Home ends, and then blink once.';
  else if (g && !state.power) note = 'All lights are turned off. Changes show once you turn them on.';
  $('targetNote').textContent = note;
  $('targetNote').hidden = !note;
}

// Which screen Screen and Movie follow, where there is more than one.
let screensShown = '';
function showScreens(needed) {
  const { all, now, gone } = data.screens;
  $('screenField').hidden = !needed || all.length < 2;
  $('screenGone').hidden = !gone;
  if (screensShown !== JSON.stringify(all)) {
    screensShown = JSON.stringify(all);
    $('screenPick').replaceChildren(...options(all.map((s) => [s.id, s.name])));
  }
  if (document.activeElement !== $('screenPick')) $('screenPick').value = now;
}

// The colour picker, sliders and effect of what is chosen, and the accent colour that follows it.
function renderColour(state, accent) {
  const look = targetLook();
  $('color').value = look.color;
  const { hue: h, saturation } = Color.hexToHs(look.color);
  $('pin').style.left = `${h * 100}%`;
  $('pin').style.top = `${(1 - saturation) * 100}%`;
  const lit = litColour(look);
  document.documentElement.style.setProperty('--lit', lit.join(' '));
  const own = accent && readable(Color.hexToRgb(accent));
  document.documentElement.style.setProperty('--accent', `rgb(${(own || readable(lit)).join()})`);
  document.documentElement.style.setProperty('--from', `rgb(${(own || lit).join(' ')} / .45)`);
  $('brightness').style.setProperty('--accent', `rgb(${readable(lit).join()})`); // how bright the light is, in the light's own colour
  $('brightness').style.setProperty('--from', `rgb(${lit.join(' ')} / .45)`);
  for (const key of ['brightness', 'speed', 'intensity']) {
    $(key).value = look[key];
    $(key).style.setProperty('--at', `${look[key]}%`);
    $(`${key}Out`).textContent = `${look[key]}%`;
  }
  $('speedField').hidden = !Color.USES_SPEED.includes(look.effect);
  $('intensityField').hidden = !Color.USES_INTENSITY.includes(look.effect);
  const usesPalette = Color.USES_PALETTE.includes(look.effect);
  $('colorPart').hidden = usesPalette;
  $('palettePart').hidden = !usesPalette;
  renderPalette(look.palette);
  $('effectNote').textContent = EFFECT_NOTES[look.effect] || '';
  $('effectNote').hidden = !EFFECT_NOTES[look.effect];
  showScreens(['screen', 'movie'].includes(look.effect));
  document.querySelectorAll('[data-scene]').forEach((b) => b.setAttribute('aria-pressed', b.dataset.scene === state.scene));
  document.querySelectorAll('.swatch').forEach((b) => b.setAttribute('aria-pressed', b.dataset.color === look.color));
  document.querySelectorAll('[name=effect]').forEach((r) => { r.checked = r.value === look.effect; });
}

const litColour = (look) => Color.hexToRgb(Color.USES_PALETTE.includes(look.effect) ? look.palette[0] : look.color);

// The room's colour, made light enough to see on a dark page (at least 6:1), or dark enough on a light one. `least` and `most` are how
// light it has to be there, and may be here.
function readable(rgb, onLight = lightPage(), least = 0.31, most = 0.155) {
  const light = (c) => c.reduce((sum, v, i) => sum + [0.2126, 0.7152, 0.0722][i] * ((v / 255) ** 2.2), 0);
  let c = rgb;
  if (onLight) {
    for (let k = 0.1; light(c) > most && k <= 1; k += 0.05) c = Color.mix(rgb, [0, 0, 0], k);
    return c;
  }
  for (let k = 0.1; light(c) < least && k <= 1; k += 0.05) c = Color.mix(rgb, [255, 255, 255], k);
  return c;
}

// What the room shows right now, in words over the picture.
function renderNow() {
  const { state } = data;
  const lights = allLights();
  const on = lights.filter((l) => ownOf(l.ref).on !== false).length;
  const dark = !state.power || data.away || !on;
  $('nowName').textContent = !lights.length ? 'No lights yet' : dark ? 'Lights off' : allScenes().find((s) => s.id === state.scene)?.name || `${EFFECT_NAMES[state.effect]}`;
  $('nowNote').textContent = !lights.length ? (data.hue.paired ? 'Tick the lamps you want here.' : 'Your desk lights up here when you add some.') : dark ? `0 of ${lights.length} lights on` : `${on} of ${lights.length} lights on, at ${state.brightness}%`;
}

/* ---- Fan ---- */

const FAN_CHOICES = {
  fanSpeed: ['speed', [[1, 'Low'], [2, 'Medium'], [3, 'High'], ['manual', 'Own']]],
  fanMode: ['mode', [[1, 'Heat recovery'], [0, 'Ventilation'], [2, 'Supply']]],
  fanTimer: ['timer', [[0, 'None'], [1, 'Night'], [2, 'Party']]],
};
const percent = (manual) => `${Math.round((manual / 255) * 100)}%`;
const FAN_SLIDERS = { fanManual: ['manual', percent], fanDampFrom: ['dampFrom', (v) => `${v}%`], fanCoolAt: ['target', (v) => degrees(v)] };
// Kept in the fan, in seconds. One set to something else, with its remote control or the maker's app, is shown as it is.
const FAN_LASTS = { fanNight: ['night', [4, 6, 8, 10, 12].map((h) => h * 3600)], fanParty: ['party', [1, 2, 4, 6, 8].map((h) => h * 3600)], fanAfter: ['after', [0, 600, 1800, 3600, 7200]] };
function lasting(seconds) {
  const all = Math.ceil(seconds / 60), h = Math.floor(all / 60), min = all % 60;
  return [h && `${h} h`, (min || !h) && `${min} min`].filter(Boolean).join(' ');
}

function renderFan() {
  const { ip, error, status: s } = data.fan;
  $('fanPanel').hidden = !ip;
  $('fanNote').textContent = s ? '' : error || 'Reading the fan…';
  $('fanNote').hidden = !!s;
  $('fanOn').hidden = !s;
  $('fanControls').hidden = !s?.on;
  const kept = s?.on && data.fan.settings;
  $('fanSettings').hidden = !kept;
  $('fanCool').hidden = !s;
  $('fanFacts').replaceChildren(...(s ? [
    ...(s.on && s.timer && s.left ? [[`${s.timer === 1 ? 'Night' : 'Party'} ends in`, lasting(s.left)]] : []),
    ...(s.on && s.boost ? [['Speed', 'Faster for now, by itself']] : []),
    ['Humidity', `${s.humidity}%`], ['Filter', s.filter ? 'Needs cleaning or changing' : 'Fine'], ['Alarm', s.alarm ? 'Yes, check the fan' : 'None'],
  ] : []).map(([name, value]) => el('div', { className: 'row' }, el('span', { className: 'name' }, name), el('span', {}, value))));
  $('fanFilter').hidden = !s?.filter;
  $('fanFace').hidden = !s;
  if (!s) return;
  $('fanOn').checked = s.on;
  const pace = s.speed === 'manual' ? s.manual / 255 : { 1: 0.3, 2: 0.6, 3: 1 }[s.speed];
  $('fanFace').classList.toggle('still', !s.on);
  // Only when it changed, as the turning would otherwise jump.
  if ($('fanFace').dataset.pace !== String(pace)) { $('fanFace').dataset.pace = pace; $('fanFace').style.setProperty('--turn', `${(1.1 / pace).toFixed(2)}s`); }
  $('fanBig').textContent = !s.on ? 'Off' : s.speed === 'manual' ? percent(s.manual) : { 1: 'Low', 2: 'Medium', 3: 'High' }[s.speed];
  for (const [id, [key]] of Object.entries(FAN_CHOICES)) {
    [...$(id).children].forEach((b) => b.setAttribute('aria-pressed', b.dataset.value === String(s[key])));
  }
  $('fanManualField').hidden = s.speed !== 'manual';
  showFanSlider('fanManual', s.manual);
  renderCool(s);
  if (!kept) return;
  $('fanDamp').checked = kept.damp;
  $('fanDampField').hidden = !kept.damp;
  showFanSlider('fanDampFrom', kept.dampFrom);
  for (const [id, [key, choices]] of Object.entries(FAN_LASTS)) {
    const list = [...new Set([...choices, kept[key]])].sort((a, b) => a - b);
    if ($(id).dataset.list !== String(list)) { $(id).dataset.list = list; $(id).replaceChildren(...list.map((v) => el('option', { value: v, textContent: v ? lasting(v) : 'Stop at once' }))); }
    $(id).value = kept[key];
  }
  $('fanLastsNote').textContent = `Night ${lasting(kept.night)}, party ${lasting(kept.party)}`;
}

// The fan has no thermometer, so the setpoint goes by one in the room. They are looked for when the page opens.
let thermometers = null, coolShown = false;
function renderCool(s) {
  const { on, target, from, room, error, busy } = data.cool, some = !!(from || thermometers?.length);
  $('fanCoolNote').textContent = !some ? (thermometers ? 'The fan has no thermometer, so this needs one in the room: a Philips Hue motion sensor, an air conditioner on this page, or one in Home Assistant.' : 'Looking for a thermometer…')
    : on && error ? `${error}.`
    : on && !s.on ? 'Waits while the fan is off.'
    : on && s.timer ? 'Waits for the timer to end.'
    : on && room !== null ? `${degrees(Math.round(room * 10) / 10)} in the room now${busy ? ', so the fan runs faster' : ''}.`
    : 'The fan runs faster while the room is warmer than this. It only helps when it is colder outside.';
  $('fanCoolOn').checked = on;
  $('fanCoolOn').disabled = !some;
  $('fanCoolField').hidden = $('fanCoolWhere').hidden = !some;
  showFanSlider('fanCoolAt', target);
  const list = (thermometers || []).map(({ id, name, now }) => [id, `${name}, ${degrees(now)}`]);
  if (from && !list.some(([id]) => id === from)) list.unshift([from, thermometers ? 'Does not answer' : 'Looking…']);
  if ($('fanCoolFrom').dataset.list !== String(list)) { $('fanCoolFrom').dataset.list = list; $('fanCoolFrom').replaceChildren(...list.map(([value, textContent]) => el('option', { value, textContent }))); }
  if (from) $('fanCoolFrom').value = from;
}
async function findThermometers() {
  try { thermometers = await api('/api/thermometers'); render(); } catch { /* asked again the next time the page opens */ }
}

function showFanSlider(id, value, held) {
  if (!held && (dragging || (document.activeElement === $(id) && fanBusy))) return;
  const { min, max } = $(id);
  $(id).value = value;
  $(id).style.setProperty('--at', `${((value - min) / (max - min)) * 100}%`);
  $(`${id}Out`).textContent = FAN_SLIDERS[id][1](value);
}

// The fan confirms each change, which takes up to a couple of seconds. Until then the choice is shown as made.
function changeFan(wish) {
  if (fanBusy) return;
  Object.assign(Object.keys(wish)[0] in (data.fan.settings || {}) ? data.fan.settings : data.fan.status, wish, wish.manual && { speed: 'manual' });
  tellFan('/api/fan', wish);
}
function changeCool(...wishes) {
  if (fanBusy) return;
  Object.assign(data.cool, ...wishes);
  tellFan('/api/cool', ...wishes);
}
async function tellFan(path, ...wishes) {
  fanBusy = true;
  render();
  $('fanError').hidden = true;
  const take = ({ fan, cool }) => Object.assign(data, { fan, cool });
  try { for (const wish of wishes) take(await api(path, wish)); } catch (e) {
    $('fanError').textContent = e.message;
    $('fanError').hidden = false;
    await api('/api/state').then(take).catch(() => {});
  }
  fanBusy = false;
  render();
}

/* ---- Air conditioners, other fans and plugs ---- */

let airNow = {};         // what each one last said: { status } or { error }
const cards = {};        // their panels on the page, by id
let airHeld = 0;         // until when answers are ignored, after a change here
const watts = (v) => `${v < 10 ? +v.toFixed(1) : Math.round(v)} W`;
const degrees = (v) => `${Number.isInteger(v) ? v : v.toFixed(1)}°`;

async function sendAir(id, wish) {
  const held = airHeld = Date.now() + 1500; // another value once the answer is there: something was pressed since, and the answer is too old
  const now = airNow[id];
  if (now?.status) Object.assign(now.status, wish, wish.mode && { on: true });
  cards[id]?.draw();
  try {
    const list = await api('/api/air', { id, set: wish });
    if (airHeld === held) takeAir(list);
    cards[id]?.fail('');
  } catch (e) { if (airHeld === held) airHeld = 0; cards[id]?.fail(e); }
}
function takeAir(list) {
  for (const { id, ...now } of list) airNow[id] = now;
  for (const card of Object.values(cards)) card.draw();
}

// A row of choices, such as the modes. Returns its element and how to show what is chosen.
function choices(label, list, pick) {
  const buttons = list.map(([value, name]) => el('button', { type: 'button', textContent: name, onclick: () => pick(value) }));
  return { node: el('div', { className: 'choice', role: 'group', aria: { label } }, el('span', { className: 'caption' }, label), el('div', { className: 'choose' }, ...buttons)),
    show: (value) => buttons.forEach((b, i) => b.setAttribute('aria-pressed', list[i][0] === value)) };
}

function unitCard(unit) {
  const { id } = unit;
  const name = el('h2');
  const on = el('input', { type: 'checkbox', className: 'switch', onchange: () => sendAir(id, { on: on.checked }) });
  const note = el('p', { className: 'note' });
  const error = el('p', { className: 'error', role: 'alert', hidden: true });
  const body = el('div');
  const node = el('section', { className: 'panel unit' }, el('div', { className: 'head' }, name, on), note, body, error);
  let shape = '';
  let parts = [];        // what updates each control
  const build = (s) => {
    parts = [];
    body.replaceChildren();
    if (s.target !== undefined) {
      const value = el('span', { className: 'degrees' });
      const now = el('small');
      let timer = null;
      const step = (by) => () => {
        const { status } = airNow[id];
        const to = Math.min(status.max, Math.max(status.min, Math.round((status.target + by * status.step) / status.step) * status.step));
        airHeld = Date.now() + 1500;
        status.target = to;
        draw();
        clearTimeout(timer);
        timer = setTimeout(() => sendAir(id, { target: to }), 500);   // several presses become one order
      };
      body.append(el('div', { className: 'dial' }, el('button', { type: 'button', aria: { label: 'Cooler' }, onclick: step(-1) }, icon('minus')),
        el('p', { aria: { live: 'polite' } }, value, now), el('button', { type: 'button', aria: { label: 'Warmer' }, onclick: step(1) }, icon('plus'))));
      parts.push((x) => { value.textContent = degrees(x.target); now.textContent = x.now !== undefined ? `${degrees(x.now)} in the room` : 'Wanted temperature'; });
    }
    if (s.level !== undefined) {
      const slider = el('input', { type: 'range', min: 0, max: 100, aria: { label: `Speed of ${unit.name}` } });
      const out = el('output');
      const show = (v) => { slider.value = v; slider.style.setProperty('--at', `${v}%`); out.textContent = `${v}%`; };
      slider.oninput = () => { airHeld = Date.now() + 1500; show(+slider.value); };
      slider.onchange = () => sendAir(id, { level: +slider.value });
      body.append(el('div', { className: 'slider' }, el('span', {}, 'Speed'), out, slider));
      parts.push((x) => { if (Date.now() > airHeld) show(x.level); });
    }
    for (const [key, list, label] of [['mode', 'modes', 'Mode'], ['fan', 'fans', 'Fan']]) {
      if (!s[list]?.length) continue;
      const c = choices(label, s[list], (value) => sendAir(id, { [key]: value }));
      body.append(c.node);
      parts.push((x) => c.show(key === 'mode' && !x.on ? null : x[key]));
    }
    const rows = [];
    if (s.swing !== undefined) {
      const swing = el('input', { type: 'checkbox', className: 'switch', id: `swing-${id}`, onchange: () => sendAir(id, { swing: swing.checked }) });
      rows.push(el('div', { className: 'row' }, el('label', { className: 'name', htmlFor: swing.id }, 'Swing'), swing));
      parts.push((x) => { swing.checked = x.swing; });
    }
    for (const [key, label, words] of [...(s.target === undefined ? [['now', 'In the room', degrees]] : []), ['outside', 'Outside', degrees], ['humidity', 'Humidity', (v) => `${Math.round(v)}%`], ['watts', 'Uses now', (v, x) => watts(x.on ? v : 0)]]) {
      if (typeof s[key] !== 'number') continue;
      const value = el('span');
      rows.push(el('div', { className: 'row' }, el('span', { className: 'name' }, label), value));
      parts.push((x) => { value.textContent = words(x[key], x); });
    }
    if (rows.length) body.append(el('div', { className: 'list facts' }, ...rows));
  };
  const draw = () => {
    const now = airNow[id];
    const raw = now?.status;
    const s = raw && Object.fromEntries(Object.entries(raw).filter(([, v]) => v !== null));
    name.textContent = unit.name;
    on.setAttribute('aria-label', unit.name);
    on.hidden = body.hidden = !s;
    note.hidden = !!s;
    note.textContent = now?.error ? sentence(now.error) : `Reading ${unit.name}…`;
    if (!s) return;
    const fresh = JSON.stringify([Object.keys(s).sort(), s.modes, s.fans]);
    if (fresh !== shape) { shape = fresh; build(s); }
    on.checked = s.on;
    node.classList.toggle('resting', !s.on);
    for (const p of parts) p(s);
  };
  const fail = (e) => { error.textContent = e ? sentence(e.message) : ''; error.hidden = !e; };
  return { node, draw, fail, rename: (n) => { unit.name = n; draw(); } };
}

function renderUnits() {
  const list = units();
  const onlyFans = list.every((u) => u.kind === 'fan');
  $('airTitle').textContent = $('tabAir').querySelector('span').textContent = onlyFans ? 'Fan' : 'Air';
  $('tabAir').querySelector('use').setAttribute('href', onlyFans ? '#i-fan' : '#i-air');
  for (const id of Object.keys(cards)) if (!list.some((u) => u.id === id)) { dropCard(`unit-${id}`); delete cards[id]; delete airNow[id]; }
  for (const u of list) {
    cards[u.id] ??= unitCard({ ...u });
    const fresh = !items[`unit-${u.id}`];
    bringCard(cards[u.id].node, `unit-${u.id}`, u.name, 'air', 'top');
    if (fresh) { placeCards(); cards[u.id].draw(); }
    cards[u.id].rename(u.name);
  }
}

// Asks them only while their page is shown.
async function pollAir() {
  if (stopped) return;
  if (data && !document.hidden && shows(...units().map((u) => `unit-${u.id}`)) && Date.now() > airHeld) {
    const held = airHeld;
    try { const list = await api('/api/air'); if (airHeld === held) takeAir(list); } catch { /* the page already says when KB.Setup is not running */ }
  }
  const cool = !!data?.fan.ip && !document.hidden && shows('fan');
  if (cool && !coolShown) findThermometers();
  coolShown = cool;
  setTimeout(pollAir, 3000);
}

/* ---- Setup ---- */

const BRANDS = {
  hue: ['Philips Hue', 'bulb', 'Press the round button on the Hue Bridge, then choose Add within 30 seconds.'],
  wled: ['WLED', 'strip', 'Its address is in the WLED app.'],
  govee: ['Govee', 'bulb', 'First turn on LAN Control for the light, in its settings in the Govee app. Not every Govee light has it.'],
  nanoleaf: ['Nanoleaf', 'panels', 'Hold the power button on the panels for 5 to 7 seconds until its light blinks, then choose Add within 30 seconds.'],
  lifx: ['LIFX', 'bulb', 'Its address is in the LIFX app, or in your router’s.'],
  daikin: ['Daikin air conditioner', 'air', 'Works with the older Wi-Fi adapters. Newer ones work through Home Assistant.'],
  gree: ['Gree air conditioner', 'air', 'Also sold as Cooper & Hunter, Sinclair, Tosot and other names.'],
  blauberg: ['Blauberg or Vents fan', 'fan', 'Your router’s app lists its address.'],
  plug: ['Shelly or Tasmota plug', 'plug', 'For a fan or heater that hangs on a smart plug.'],
  ha: ['Home Assistant', 'home', ''],
};
const DOMAINS = { light: 'Lamps', climate: 'Air conditioning and heating', fan: 'Fans', humidifier: 'Humidifiers', switch: 'Plugs and switches' };
let found = null;        // what the last search found
let searching = false;
let adding = '';         // the one being added, as brand and address
let things = null;       // what Home Assistant has
let homeNext = 0;        // when that is read next
let renaming = null;     // the device being renamed
let rgbProblem = '';     // what went wrong with the last choice for OpenRGB
let setupShape = '';
let homeShape = '';

const has = ({ brand, ip }) => (brand === 'hue' ? data.hue.ip === ip && data.hue.paired : brand === 'blauberg' ? data.fan.ip === ip : brand === 'ha' ? data.home.connected
  : data.addresses.includes(`${brand} ${ip}`));

async function addDevice(brand, ip, errorAt = 'addError') {
  if (brand === 'ha') { $('homeConnect').open = true; $('homeUrl').value = `http://${ip}:8123`; $('homeToken').focus(); return false; }
  adding = `${brand}/${ip}`;
  say(errorAt, '');
  render();
  let done = false;
  try { data = await api('/api/add', { brand, ip }); done = true; } catch (e) { say(errorAt, e); }
  adding = '';
  render();
  return done;
}
async function removeDevice(id) {
  say('mineError', '');
  try { data = await api('/api/remove', { id }); homeNext = 0; if (id === 'home') things = null; } catch (e) { say('mineError', e); }
  render();
}
async function renameDevice(id, name) {
  if (renaming === id) renaming = null; // else another one is being renamed already
  say('mineError', '');
  if (name) try { data = await api('/api/rename', { id, name }); } catch (e) { say('mineError', e); }
  render();
}

// Everything that was found or added, with what can be done to it.
function myDevices() {
  const list = data.devices.map((d) => {
    const mine = data.added.includes(d.id);
    return { id: d.id, name: d.name, icon: deviceIcon(d), about: { connected: d.detail || 'Connected', connecting: 'Connecting…' }[d.status] || (mine ? `${d.detail} If the router gave it a new address, KB.Setup finds it again within some minutes. If not, add it again: it keeps its name, colours and scenes.` : d.detail), bad: d.status === 'unavailable',
      rename: true, remove: mine ? 'Remove' : d.status === 'unavailable' ? 'Forget' : '' };
  });
  if (data.hue.paired) list.push({ id: 'hue', name: 'Philips Hue', icon: icon('bulb'), about: hueAbout(), bad: !!data.hue.error, quicken: !data.hue.quick && !data.hue.error, remove: 'Remove' });
  if (data.fan.ip) list.push({ id: 'blauberg', name: 'Ventilation fan', icon: icon('fan'), about: data.fan.error || `At ${data.fan.ip}`, bad: !!data.fan.error, remove: 'Remove' });
  for (const u of units()) list.push({ id: u.id, name: u.name, icon: icon({ ac: 'air', plug: 'plug', humidifier: 'drop' }[u.kind] || 'fan'), about: u.brand === 'ha' ? 'Through Home Assistant' : BRANDS[u.brand][0], rename: true, remove: 'Remove' });
  if (data.home.connected) list.push({ id: 'home', name: 'Home Assistant', icon: icon('home'), about: data.home.url, remove: 'Disconnect' });
  return list;
}
function hueAbout() {
  const { error, lights, quick, quickError } = data.hue;
  if (error) return error;
  const used = `${usedLamps().length} of ${lights.length} lamps used. Their names come from the Hue app.`;
  return quick && quickError ? `${used} Slower than they can be: ${quickError}.` : used;
}
function deviceRow(d) {
  const row = el('div', { className: 'row' }, el('span', { className: 'kind' }, d.icon));
  if (renaming === d.id) {
    const input = el('input', { className: 'text rename', id: 'renameField', maxLength: 40, value: d.name, aria: { label: `New name for ${d.name}` } });
    let done = false;
    const finish = (keep) => { const next = input.value.trim(); if (!done) { done = true; renameDevice(d.id, keep && next !== d.name ? next : ''); } }; // left as it was: not a name somebody chose
    input.onkeydown = (e) => { if (e.key === 'Enter') finish(true); if (e.key === 'Escape') finish(false); };
    input.onblur = () => setTimeout(finish, 200, true); // after the press that left it: the list is made anew, and a button would be gone
    row.append(input);
    return row;
  }
  row.append(el('div', { className: 'name' }, d.name, el('small', { className: d.bad ? 'bad' : '' }, d.about)));
  const deeds = el('div', { className: 'deeds' });
  if (d.rename || d.remove) row.append(deeds);
  if (d.rename) deeds.append(el('button', { type: 'button', className: 'small', textContent: 'Rename', aria: { label: `Rename ${d.name}` }, onclick: () => { renaming = d.id; render(); $('renameField').select(); } }));
  if (d.rename && !d.remove) deeds.append(el('span', { className: 'gap' })); // Rename never stands where Remove is in the other rows
  if (d.remove) {
    // The second press does it, so nothing has to be paired again because of a slip.
    const b = el('button', { type: 'button', className: 'small', textContent: d.remove, aria: { label: `${d.remove} ${d.name}` }, onclick: (e) => {
      if (e.detail > 1) return; // a double click is a slip too
      if (b.dataset.sure) { removeDevice(d.id); return; }
      b.dataset.sure = 1; b.textContent = 'Press again'; b.setAttribute('aria-label', `Press again to ${d.remove.toLowerCase()} ${d.name}`);
      setTimeout(() => { delete b.dataset.sure; b.textContent = d.remove; b.setAttribute('aria-label', `${d.remove} ${d.name}`); }, 3000);
    } });
    deeds.append(b);
  }
  if (d.quicken) row.append(el('div', { className: 'more' }, el('small', {}, 'These lamps can follow the screen and music much faster. Press the round button on the bridge, then choose Make faster within 30 seconds.'),
    el('button', { type: 'button', className: 'small', textContent: adding ? 'Pairing…' : 'Make faster', disabled: !!adding, aria: { label: 'Make the Hue lamps faster' }, onclick: () => addDevice('hue', data.hue.ip, 'mineError') })));
  return row;
}

function renderSetup() {
  const mine = myDevices();
  const now = JSON.stringify([mine.map(({ icon: _, ...d }) => d), found, searching, adding, renaming, data.picture, foundParts(), data.added, data.home.connected]);
  // The list waits while a name is typed: without the field, half a name would be saved.
  if (now !== setupShape && !(renaming && document.activeElement?.id === 'renameField') && shows('mine', 'add', 'parts')) {
    setupShape = now;
    $('mine').replaceChildren(...(mine.length ? mine.map(deviceRow) : [el('p', { className: 'note' }, 'Nothing here yet. What KB.Setup finds and what you add comes up here.')]));
    $('search').disabled = searching;
    $('searchText').textContent = searching ? 'Searching…' : found ? 'Search again' : 'Search my network';
    const fresh = (found || []).filter((f) => !has(f));
    $('searchNote').textContent = searching ? 'This takes a few seconds.'
      : !found ? 'Finds Hue, WLED, Govee, Nanoleaf and LIFX lights, Daikin and Gree air conditioners, Blauberg and Vents fans, Shelly plugs and Home Assistant.'
        : fresh.length ? '' : found.length ? 'Everything that answered is already here.' : 'Nothing answered. Check that the devices are on the same network as this PC, or add one by its address.';
    $('searchNote').hidden = !$('searchNote').textContent;
    $('results').replaceChildren(...fresh.map((f) => {
      const [title, symbol, hint] = BRANDS[f.brand];
      const busy = adding === `${f.brand}/${f.ip}`;
      return el('div', { className: 'row' }, el('span', { className: 'kind' }, icon(symbol)),
        el('div', { className: 'name' }, f.name || title, el('small', {}, [f.name && title, `at ${f.ip}.`].filter(Boolean).join(' '), ...(['hue', 'nanoleaf', 'govee'].includes(f.brand) ? [` ${hint}`] : []))),
        el('button', { type: 'button', className: 'small', textContent: busy ? 'Adding…' : f.brand === 'ha' ? 'Connect' : 'Add', disabled: !!adding, aria: { label: `Add ${f.name || title}` }, onclick: () => addDevice(f.brand, f.ip) }));
    }));
    const parts = { ...foundParts(), ...data.picture };
    const choose = async (id, value, standard) => {
      const wish = { ...data.picture, [id]: value };
      if (value === standard) delete wish[id];   // as found, so it follows what is found again
      data.picture = wish;
      render();
      $(`part-${id}`).focus();
      try { data = await api('/api/picture', wish); render(); } catch (e) { banner(`Change not applied: ${e.message}`); }
    };
    $('parts').replaceChildren(...PARTS.map(([id, label]) => {
      const tick = el('input', { type: 'checkbox', id: `part-${id}`, checked: parts[id], onchange: () => choose(id, tick.checked, foundParts()[id]) });
      return el('label', {}, tick, el('span', {}, label));
    }));
    $('partLooks').replaceChildren(...LOOKS.map(([id, label, ways]) => {
      const pick = el('select', { className: 'text', id: `part-${id}`, onchange: () => choose(id, pick.value, ways[0][0]) }, ...options(ways));
      pick.value = data.picture[id] || ways[0][0];
      return el('div', { className: 'row' }, el('label', { className: 'name', htmlFor: `part-${id}` }, label), pick);
    }));
  }
  $('addGo').disabled = !!adding;

  const { connected, skipped, program: p } = data.openrgb;
  const others = data.devices.filter((d) => d.id.startsWith('rgb-') && d.status === 'connected').length;
  $('rgbGet').hidden = p.installed || connected || !p.possible;
  $('rgbGet').disabled = p.busy;
  $('rgbGet').textContent = p.busy ? 'Getting it…' : 'Get OpenRGB';
  $('rgbUse').hidden = !p.installed;
  if (p.installed) $('rgbUse').checked = p.use;
  $('rgbParts').hidden = !connected || !data.openrgb.several;
  $('rgbApart').checked = !data.openrgb.together;
  showConnectors(data.openrgb.connectors);
  $('rgbNow').textContent = (connected ? `OpenRGB is connected, with ${others} ${others === 1 ? 'light' : 'lights'} KB.Setup can’t reach by itself.`
    : p.running ? 'OpenRGB is starting…' : p.installed ? 'OpenRGB is here but not running. It stops by itself when it finds nothing KB.Setup needs it for.'
      : p.possible ? 'Not in use.' : 'To use it, install it from openrgb.org, open its SDK Server tab and choose Start Server.')
    + (skipped.length ? ` It cannot set colours on: ${skipped.join(', ')}.` : '');
  $('rgbError').textContent = rgbProblem || p.error || '';
  $('rgbError').hidden = !$('rgbError').textContent;

  $('homeConnect').hidden = data.home.connected;
  $('homeThings').hidden = !data.home.connected;
  $('homeNote').textContent = data.home.connected ? 'Tick what you want here. Lamps join your lights, the rest goes to the Air page.'
    : 'If you have Home Assistant, its lamps, air conditioners, fans and plugs of nearly any brand work here too.';
  if (shows('home') && data.home.connected && Date.now() > homeNext) loadHome();
  buildHome();
}

// How many lights are on each connector. Not drawn anew while someone types in it.
let connectors = '';
function showConnectors(list) {
  $('rgbSizes').hidden = !list.length;
  const now = JSON.stringify(list);
  if (now === connectors || $('rgbConnectors').contains(document.activeElement)) return;
  connectors = now;
  $('rgbConnectors').replaceChildren(...list.map((c) => {
    const count = el('input', { type: 'number', className: 'text', id: `rgb-${c.id}`, min: c.least, max: c.most, required: true, value: c.count, onchange: async () => {
      if (!count.reportValidity()) return;
      await askOpenRgb({ do: 'size', id: c.id, count: +count.value }, () => { count.value = c.count; });
    } });
    return el('div', { className: 'row' }, el('label', { className: 'name', htmlFor: count.id }, c.name, el('small', {}, `Room for ${c.most} lights`)), count);
  }));
}

async function askOpenRgb(wish, failed) {
  try { data = await api('/api/openrgb', wish); rgbProblem = ''; } catch (e) { rgbProblem = e.message; failed?.(); }
  render();
}

async function loadHome() {
  homeNext = Infinity;
  try {
    const list = await api('/api/home');
    if (list.error) throw new Error(list.error);
    things = list;
    say('homeError', '');
  } catch (e) { homeNext = Date.now() + 15000; say('homeError', e); }
  buildHome();
}
function buildHome() {
  const find = $('homeFind').value.trim().toLowerCase();
  const now = JSON.stringify([things || $('homeError').hidden, find]);
  if (now === homeShape) return;
  homeShape = now;
  const out = [];
  let domain = null;
  for (const t of (things || []).filter((x) => `${x.name} ${x.entity}`.toLowerCase().includes(find)).slice(0, 200)) {
    if (t.domain !== domain) { domain = t.domain; out.push(el('h3', { textContent: DOMAINS[domain] })); }
    const tick = el('input', { type: 'checkbox', className: 'switch', id: `use-${t.entity}`, checked: t.used, onchange: async () => {
      t.used = tick.checked;
      homeShape = JSON.stringify([things, find]);
      try { data = await api('/api/home/use', { entity: t.entity, use: t.used }); say('homeError', ''); } catch (e) { t.used = !t.used; tick.checked = t.used; say('homeError', e); }
      render();
    } });
    out.push(el('div', { className: 'row' }, el('label', { className: 'name', htmlFor: tick.id }, t.name, el('small', {}, t.entity)), tick));
  }
  const none = !things ? ($('homeError').hidden ? 'Reading your devices…' : '') : find ? 'Nothing with that name.' : 'Home Assistant has no lamps, air conditioners, fans or plugs.';
  $('homeList').replaceChildren(...(out.length ? out : none ? [el('p', { className: 'note' }, none)] : []));
}

/* ---- Sound ---- */

let icons = {};
const SYMBOLS = { '': '\uE767', 'Windows sounds': '\uE770' };   // from the Windows symbol font
const rows = {};   // the volume rows on the page, by program; '' is the speaker

async function sendSound(wish) {
  $('soundError').hidden = true;
  try { await api('/api/sound', wish); } catch (e) { $('soundError').textContent = e.message; $('soundError').hidden = false; }
}

function volumeRow(program, name) {
  const face = el('span', { className: 'face', aria: { hidden: true } });
  const slider = el('input', { type: 'range', min: 0, max: 100, aria: { label: program ? `Volume of ${name}` : name } });
  const out = el('output');
  const mute = el('button', { type: 'button', aria: { label: program ? `Mute ${name}` : 'Mute everything' } });
  const bar = el('i');
  const node = el('div', { className: 'volume' }, face,
    el('div', {}, el('div', { className: 'name' }, name), el('div', { className: 'slider' }, slider), el('div', { className: 'meter' }, bar)), out, mute);
  const row = { node, face, held: 0 };
  let timer = null;
  const send = () => { timer = null; sendSound({ program, level: slider.value / 100 }); };
  const draw = (level, muted) => {
    slider.value = level; out.textContent = `${level}%`;
    slider.style.setProperty('--at', `${level}%`);
    mute.textContent = muted ? 'Muted' : 'Mute';
    mute.setAttribute('aria-pressed', muted);
    node.classList.toggle('muted', muted);
  };
  // What was just set is kept on screen until Windows has had time to report it back.
  slider.oninput = () => { row.held = Date.now() + 600; draw(+slider.value, false); timer ??= setTimeout(send, 60); };
  mute.onclick = () => {
    const muted = mute.getAttribute('aria-pressed') !== 'true';
    row.held = Date.now() + 600;
    draw(+slider.value, muted);
    sendSound({ program, mute: muted });
  };
  row.show = ({ level, mute: muted, peak }) => {
    bar.style.transform = `scaleX(${muted ? 0 : Math.min(1, peak)})`;
    if (Date.now() > row.held) draw(Math.round(level * 100), muted);
    if (!face.firstChild || (icons[program] && face.firstChild.nodeName !== 'IMG')) {
      face.replaceChildren(icons[program] ? el('img', { src: `data:image/png;base64,${icons[program]}`, alt: '' }) : SYMBOLS[program] || name[0].toUpperCase());
    }
  };
  return row;
}

function renderSound(s) {
  const list = s.programs || [];
  if (s.main) {
    rows[''] ??= volumeRow('', 'Main volume');
    if (!rows[''].node.isConnected) $('mainVolume').append(rows[''].node);
    rows[''].show(s.main);
  }
  $('mainVolume').hidden = !s.main;
  for (const id of Object.keys(rows)) if (id && !list.some((p) => p.id === id)) { rows[id].node.remove(); delete rows[id]; }
  list.forEach((p, n) => {
    rows[p.id] ??= volumeRow(p.id, p.name);
    // Only moved when needed, so that a slider being dragged stays in place.
    if ($('programs').children[n] !== rows[p.id].node) $('programs').insertBefore(rows[p.id].node, $('programs').children[n] || null);
    rows[p.id].show(p);
  });
  $('soundNote').textContent = s.error || (s.speakers ? (s.main ? 'No program has sound open.' : 'No speaker or headphones connected.') : 'Reading the volumes…');
  $('soundNote').hidden = !s.error && list.length > 0 && !!s.main;

  const speakers = JSON.stringify([s.speaker, s.speakers]);
  if ($('speakers').dataset.shown === speakers) return;
  $('speakers').dataset.shown = speakers;
  $('speakers').replaceChildren(...(s.speakers || []).map(({ id, name }) => el('button', { type: 'button', textContent: name,
    aria: { pressed: id === s.speaker }, onclick: () => sendSound({ speaker: id }) })));
}

function renderPlayers() {
  const { spotify: s, youtube: y } = data;
  $('spotifyNow').textContent = s.connected ? 'Connected' : 'Not connected';
  $('spotifySteps').hidden = s.connected;
  $('spotifyBack').textContent = `${location.origin}/spotify/callback`;
  $('spotifyForget').hidden = !s.connected;
  if (document.activeElement !== $('spotifyId') && !$('spotifyId').value) $('spotifyId').value = s.clientId;
  if (s.error || s.connected) { $('spotifyError').textContent = s.error || ''; $('spotifyError').hidden = !s.error; }
  $('extension').textContent = data.extension;
  $('youtubeNow').textContent = y.connected ? 'Connected' : 'Not connected, or no video is open';
  $('youtubeSteps').hidden = y.connected;
}

const MIC_KEYS = [['', 'Off'], ['Pause', 'Pause'], ['ScrollLock', 'Scroll Lock'], ['CtrlAltM', 'Ctrl Alt M']];
let micLights = '';
let micBusy = false;
function renderMic(state) {
  const { here, muted, error } = data.mic;
  const on = !!state.mic;
  $('micNow').textContent = !on ? 'Choose a key to begin' : here === null ? (error ? 'Not known' : 'Looking…') : !here ? 'No microphone is connected' : muted ? 'Muted' : 'On';
  $('micTurn').hidden = !on || !here;
  $('micTurn').textContent = muted ? 'Unmute' : 'Mute';
  $('micTurn').disabled = micBusy;
  $('micKey').value = state.mic;
  $('micSign').hidden = !on || !data.devices.length;
  $('micHue').hidden = !data.hue.paired;
  const lights = [['all', 'All lights'], ...data.devices.map((d) => [d.id, d.name]), ['none', 'No light']];
  if (!lights.some(([id]) => id === state.micLight)) lights.push([state.micLight, 'A light that is not here now']);
  const shape = JSON.stringify(lights);
  if (shape !== micLights) { micLights = shape; $('micLight').replaceChildren(...options(lights)); }
  $('micLight').value = state.micLight;
  say('micError', on ? error : '');
}

// Asks only while the volumes are shown; the service then also stops reading volumes.
async function pollSound() {
  if (stopped) return;
  const shown = data && shows('volume', 'speakers') && !document.hidden;
  if (shown) {
    try {
      const s = await api('/api/sound');
      if (s.icons.some((id) => !icons[id])) icons = await api('/api/sound/icons');
      renderSound(s);
    } catch { /* the page already says when KB.Setup is not running */ }
  }
  setTimeout(pollSound, !shown ? 250 : resting() ? 330 : 120);
}

/* ---- Mouse ---- */

// The slider runs to 6400, or to what the mouse can, and gives low values more room. Higher ones can be typed.
const sliderTop = () => Math.min(6400, mouse.max || 6400);
let mouse = null;       // { dpi, min, max, step } as the mouse reported it
let mouseHeld = false;  // the slider is being dragged, or a change is on its way

const sliderAt = (dpi) => (dpi == null ? 0 : Math.round(1000 * Math.log(Math.min(dpi, sliderTop()) / mouse.min) / Math.log(sliderTop() / mouse.min)));
const dpiAt = (at) => Math.round((mouse.min * (sliderTop() / mouse.min) ** (at / 1000)) / mouse.step) * mouse.step;

function showDpi(dpi) {
  const at = sliderAt(dpi);
  $('dpi').value = at;
  $('dpi').style.setProperty('--at', `${at / 10}%`);
  $('dpi').setAttribute('aria-valuetext', `${dpi} DPI`);
  $('dpiOut').textContent = dpi ?? 'Choose';
  [...$('dpiChoices').children].forEach((b) => b.setAttribute('aria-pressed', +b.dataset.dpi === dpi));
}

function showMouse(now) {
  mouse = now.error ? null : now;
  $('mouseName').textContent = data.mouse.name || 'Mouse';
  $('mouseControls').hidden = !mouse;
  $('mouseNote').hidden = !!mouse;
  $('mouseNote').textContent = 'The mouse does not answer. Move it, or check that it is switched on.';
  if (!mouse) return;
  Object.assign($('dpiExact'), { min: mouse.min, max: mouse.max, step: mouse.step });
  for (const b of $('dpiChoices').children) b.hidden = +b.dataset.dpi > mouse.max;
  if (document.activeElement !== $('dpiExact')) $('dpiExact').value = mouse.dpi;
  showDpi(mouse.dpi);
}

async function setDpi(dpi) {
  mouseHeld = true;
  say('mouseError', '');
  showDpi(dpi);
  try { showMouse(await api('/api/mouse', { dpi })); } catch (e) {
    say('mouseError', e);
    if (mouse) showDpi(mouse.dpi);
  }
  mouseHeld = false;
}

// Asks only while this page is shown, to spare the mouse's battery.
async function pollMouse() {
  if (stopped) return;
  if (data && shows('dpi') && !document.hidden && !mouseHeld) {
    try { const now = await api('/api/mouse'); if (!mouseHeld) showMouse(now); } catch { /* the page already says when KB.Setup is not running */ }
  }
  setTimeout(pollMouse, 1000);
}

/* ---- Games ---- */

const MODE_NAMES = { multiplayer: 'Multiplayer', story: 'Story' };
const MODE_NOTES = { multiplayer: 'For games against or with other people.', story: 'For games you play on your own.' };
const SPEEDS = [400, 600, 800, 1000, 1200, 1600, 2000, 2400, 3200, 4000];
const VOLUMES = [['keep', 'Leave as it is'], [0, 'Silent'], ...[10, 20, 30, 40, 50, 60, 70, 80, 90].map((v) => [v, `At most ${v}%`])];
let library = null;   // the games on this PC and the programs that are open
const NEAR_WASD = ['Digit1', 'Digit2', 'Digit3', 'Digit4', 'Tab', 'KeyQ', 'KeyW', 'KeyE', 'KeyR', 'KeyA', 'KeyS', 'KeyD', 'KeyF', 'ShiftLeft', 'KeyC', 'ControlLeft', 'Space'];
const KEY_SETS = [['all', 'All keys', []], ['wasd', 'W A S D', ['KeyW', 'KeyA', 'KeyS', 'KeyD']], ['near', 'Around W A S D', NEAR_WASD],
  ['arrows', 'Arrow keys', ['ArrowUp', 'ArrowLeft', 'ArrowDown', 'ArrowRight']]];
// The small keyboard: the first column and the width of a key where it does not follow the one before, by row.
const letters = (keys) => [...keys].map((k) => `Key${k}`);
const KEY_ROWS = [
  Array.from({ length: 12 }, (_, n) => `F${n + 1}`), ['Escape', ...[...'1234567890'].map((n) => `Digit${n}`)], ['Tab', ...letters('QWERTYUIOP')], ['CapsLock', ...letters('ASDFGHJKL'), 'Enter'],
  ['ShiftLeft', ...letters('ZXCVBNM'), 'ShiftRight', 'ArrowUp'], ['ControlLeft', 'AltLeft', 'Space', 'AltRight', 'ControlRight', 'ArrowLeft', 'ArrowDown', 'ArrowRight']];
const KEY_WIDTHS = { Enter: 2, ShiftRight: 2, Space: 5 };
const KEY_NAMES = { Escape: ['Esc', 'Escape'], Tab: ['\u21B9', 'Tab'], CapsLock: ['\u21EA', 'Caps Lock'], Enter: ['\u21B5', 'Enter'], ShiftLeft: ['\u21E7', 'Left Shift'], ShiftRight: ['\u21E7', 'Right Shift'],
  ControlLeft: ['Ctrl', 'Left Ctrl'], ControlRight: ['Ctrl', 'Right Ctrl'], AltLeft: ['Alt', 'Left Alt'], AltRight: ['Alt', 'Right Alt'], Space: ['Space', 'Space'],
  ArrowUp: ['\u2191', 'Up'], ArrowLeft: ['\u2190', 'Left'], ArrowDown: ['\u2193', 'Down'], ArrowRight: ['\u2192', 'Right'] };
const opened = {}; // by mode: whether its list of programs to close is open
const chosenKeys = {}; // by mode: whether its own keys are being chosen, also when they are the same as a set
let keyLetters = null; // what the letters are called on this keyboard, as its language has them in other places
navigator.keyboard?.getLayoutMap?.().then((map) => { keyLetters = map; gamesShape = ''; }).catch(() => {});
let gamesShape = '';
let gameBusy = false; // a mode is being switched on or off from here
const ticksNext = {}; // by mode and kind: the programs to close and the keys as ticked here, until the answer to the last tick is in

const options = (list) => list.map(([value, textContent]) => el('option', { value, textContent }));

async function sendGames(path, body) {
  $('gameError').hidden = true;
  try { data = await api(path, body); } catch (e) { $('gameError').textContent = e.message; $('gameError').hidden = false; }
  render();
}
async function switchMode(path, body) {
  gameBusy = true;
  render();
  await sendGames(path, body);
  gameBusy = false;
  render();
}

// Ticks one of a list in a mode. Several fast ones follow each other.
async function tick(mode, kind, id, on) {
  const at = `${mode}-${kind}`;
  const others = (ticksNext[at] || data.games.modes[mode][kind]).filter((one) => one !== id);
  const list = ticksNext[at] = on ? [...others, id] : others;
  await sendGames('/api/games', { mode, [kind]: list });
  if (ticksNext[at] === list) delete ticksNext[at];
}

// The keys that stay lit in a mode: a set, or each chosen on a small keyboard.
function keyRow(mode, keys) {
  const id = `${mode}-keys`;
  const set = KEY_SETS.find(([, , list]) => list.length === keys.length && list.every((k) => keys.includes(k)));
  const own = chosenKeys[mode] || !set;
  const select = el('select', { id, className: 'text', onchange: () => {
    chosenKeys[mode] = select.value === 'own';
    const list = KEY_SETS.find(([name]) => name === select.value)?.[2] || (keys.length ? keys : KEY_SETS[1][2]);
    gamesShape = '';
    sendGames('/api/games', { mode, keys: list });
  } }, ...options([...KEY_SETS, ['own', 'My own choice']]));
  select.value = own ? 'own' : set[0];
  const row = el('div', { className: 'row' }, el('label', { className: 'name', htmlFor: id }, 'Keys that stay lit', el('small', {}, 'The others are dimmed')), select);
  if (!own) return [row];
  const all = KEY_ROWS.flatMap((codes, n) => codes.map((code, i) => {
    const [sign, name] = KEY_NAMES[code] || Array(2).fill((keyLetters?.get(code) || code.replace(/^(Key|Digit)/, '')).toUpperCase());
    const button = el('button', { type: 'button', id: `${id}-${code}`, textContent: sign, title: name, tabIndex: n + i ? -1 : 0, aria: { pressed: keys.includes(code), label: name }, onclick: () => {
      const on = button.getAttribute('aria-pressed') !== 'true';
      button.setAttribute('aria-pressed', on);
      tick(mode, 'keys', code, on);
    } });
    const before = codes.slice(0, i).reduce((sum, c) => sum + (KEY_WIDTHS[c] || 1), 0);
    button.style.gridArea = `${n + 1} / ${before + 1} / auto / span ${KEY_WIDTHS[code] || 1}`;
    return button;
  }));
  // One stop for the Tab key. The arrows go from key to key.
  const board = el('div', { className: 'keys', role: 'group', aria: { label: `Keys that stay lit in ${MODE_NAMES[mode]} mode` }, onkeydown: (e) => {
    const [x, y] = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key] || [];
    if (x === undefined || !all.includes(e.target)) return;
    e.preventDefault();
    const from = e.target.getBoundingClientRect();
    const [cx, cy] = [from.x + from.width / 2, from.y + from.height / 2];
    const far = (b) => { const r = b.getBoundingClientRect(); const [dx, dy] = [r.x + r.width / 2 - cx, r.y + r.height / 2 - cy]; const ahead = dx * x + dy * y; return ahead < 4 || (x && Math.abs(dy) > 4) ? Infinity : ahead + 2 * Math.abs(x ? dy : dx) / 9; };
    const next = all.reduce((best, b) => (far(b) < far(best) ? b : best));
    if (far(next) < Infinity) next.focus();
  }, onfocusin: (e) => all.forEach((b) => { b.tabIndex = b === e.target ? 0 : -1; }) }, ...all);
  return [row, board];
}

// A program that is not open has only the name of its file here.
const called = (id) => { const name = id.replace(/[_-]?(x?64|32)$/i, '') || id; return name[0].toUpperCase() + name.slice(1); };

// One mode: what happens to the lights, volumes and other programs.
function buildMode(mode) {
  const want = { ...data.games.modes[mode], ...(ticksNext[`${mode}-close`] && { close: ticksNext[`${mode}-close`] }), ...(ticksNext[`${mode}-keys`] && { keys: ticksNext[`${mode}-keys`] }) };
  const row = (key, label, choices, hint) => {
    const id = `${mode}-${key}`;
    const select = el('select', { id, className: 'text', onchange: () => {
      const picked = choices.find(([value]) => String(value) === select.value)[0];
      sendGames('/api/games', { mode, [key]: picked });
    } }, ...options(choices));
    select.value = want[key];
    return el('div', { className: 'row' }, el('label', { className: 'name', htmlFor: id }, label, ...(hint ? [el('small', {}, hint)] : [])), select);
  };
  const lights = [['keep', 'Leave as they are'], ['off', 'Turn off'], ...allScenes().map((s) => [s.id, s.name])];
  if (!lights.some(([id]) => id === want.light)) lights.push([want.light, 'Deleted scene']);
  const speeds = [...new Set([...SPEEDS.filter((dpi) => dpi <= (mouse?.max ?? Infinity)), ...(want.dpi === 'keep' ? [] : [want.dpi])])].sort((a, b) => a - b);
  const open = library?.apps || [];
  const programs = [...open, ...want.close.filter((id) => !open.some((a) => a.id === id)).map((id) => ({ id, name: called(id) }))];
  const size = (mb) => (mb >= 1000 ? `${+(mb / 1024).toFixed(1)} GB` : `${mb} MB`);
  const closing = el('div', { className: 'closing', role: 'group', aria: { label: `Programs to close in ${MODE_NAMES[mode]} mode` } }, ...programs.map((a) => {
    const box = el('input', { type: 'checkbox', id: `${mode}-close-${a.id}`, checked: want.close.includes(a.id), onchange: () => tick(mode, 'close', a.id, box.checked) });
    return el('label', {}, box, el('span', {}, a.name, ...(a.mb ? [' ', el('small', {}, size(a.mb))] : [])));
  }));
  // Folded to one row that says what is chosen: the list is the same in both modes, and long. It is built again after each tick, and
  // then it stays as it was, without unfolding once more.
  const ticked = programs.filter((a) => want.close.includes(a.id)).map((a) => a.name);
  const said = ticked.length > 3 ? `${ticked.slice(0, 2).join(', ')} and ${ticked.length - 2} more` : ticked.join(', ') || 'None';
  const fold = el('details', { className: 'fold still', open: !!opened[mode], ontoggle: () => { opened[mode] = fold.open; } },
    el('summary', { id: `${mode}-closing`, onclick: () => fold.classList.remove('still') }, 'Programs to close', el('small', {}, said)),
    closing, el('p', { className: 'note' }, programs.length ? 'A program that is playing sound stays open. If a video is playing in a browser, only its window stays. Nothing is opened again afterwards.' : 'Open the programs you want closed, then come back here to pick them.'));
  $(`mode-${mode}`).replaceChildren(
    el('div', { className: 'head' }, el('h2', {}, MODE_NAMES[mode]), el('button', { type: 'button', className: 'small', textContent: 'Turn on now', data: { start: mode },
      aria: { label: `Turn on ${MODE_NAMES[mode]} mode now` }, onclick: () => switchMode('/api/games/start', { mode }) })),
    el('p', { className: 'note' }, MODE_NOTES[mode]),
    el('div', { className: 'list' }, ...(allLights().length ? [row('light', 'Lights', lights)] : []), row('media', 'Music and browsers', VOLUMES, 'Spotify, Apple Music, YouTube and others'), row('voice', 'Calls', VOLUMES, 'Discord, Teams, TeamSpeak and others'),
      ...(mouseHere() ? [row('dpi', 'Mouse', [['keep', 'Leave as it is'], ...speeds.map((dpi) => [dpi, `${dpi} DPI`])], 'How fast it moves')] : []),
      ...(litKeys() ? keyRow(mode, want.keys) : []), fold),
  );
}

function buildLibrary() {
  if (!library) return;
  const find = $('gameFind').value.trim().toLowerCase();
  const found = library.library.filter((g) => g.name.toLowerCase().includes(find));
  $('library').replaceChildren(...(found.length ? found.map((g) => {
    const ways = [['multiplayer', 'Multiplayer'], ['story', 'Story'], ['none', 'None']].map(([type, textContent]) => el('button', { type: 'button', textContent, aria: { pressed: g.type === type, label: `${textContent} for ${g.name}` }, onclick: () => {
      g.type = type;
      ways.forEach((b, n) => b.setAttribute('aria-pressed', ['multiplayer', 'story', 'none'][n] === type));
      sendGames('/api/games', { game: { key: g.key, type } });
    } }));
    return el('div', { className: 'row' }, el('span', { className: 'name' }, g.name), el('div', { className: 'choose', role: 'group', aria: { label: `Mode for ${g.name}` } }, ...ways));
  }) : [el('p', { className: 'note' }, library.library.length ? 'No game with that name.' : 'No games found yet. A game is added here the first time you play it.')]));
}

const seeLibrary = () => { if (shows('library', 'multiplayer', 'story')) loadLibrary(); };
async function loadLibrary() {
  try { library = await api('/api/games'); } catch { return; } // the page already says when KB.Setup is not running
  gamesShape = '';
  buildLibrary();
  render();
}

function renderGames() {
  const { active, auto, modes, notes, busy } = data.games;
  const working = gameBusy || busy;
  $('gameNow').textContent = active ? `${MODE_NAMES[active.mode]} mode is on` : 'No game mode is on';
  $('gameNote').textContent = working ? 'Switching…' : active
    ? (active.manual ? 'You turned it on yourself, so it stays on until you turn it off.' : `${active.name} is running.`)
    : (auto ? 'Waiting for a game to start.' : 'Turn one on below when you want it.');
  if (notes.length && !working) $('gameNote').textContent += ` Something did not work. ${notes.join('. ')}.`;
  $('gameStop').hidden = !active;
  $('gameStop').disabled = working;
  $('gameAuto').checked = auto;
  const now = JSON.stringify([modes, data.state.scenes.map((s) => [s.id, s.name]), library?.apps, allLights().length > 0, mouseHere(), mouse?.max, litKeys()]);
  if (now !== gamesShape) {
    gamesShape = now;
    const at = document.activeElement?.id;
    Object.keys(MODE_NAMES).forEach(buildMode);
    if (at && document.activeElement?.id !== at) $(at)?.focus({ preventScroll: true }); // the one in use was built again
  }
  document.querySelectorAll('[data-start]').forEach((b) => { b.disabled = working; b.hidden = active?.mode === b.dataset.start; });
}

// The colours Blend and Music move through. Kept in place while editing, so open pickers survive.
function renderPalette(palette) {
  $('blend').style.background = `linear-gradient(to right, ${[...palette, palette[0]].join()})`;
  const inputs = [...$('palette').querySelectorAll('input')];
  if (inputs.length === palette.length) {
    inputs.forEach((i, n) => { if (i !== document.activeElement) i.value = palette[n]; });
    return;
  }
  const current = () => targetLook().palette;
  $('palette').replaceChildren(...palette.map((value, n) => {
    const color = el('input', { type: 'color', value, aria: { label: `Colour ${n + 1}` },
      oninput: () => changeTarget({ palette: current().map((c, i) => (i === n ? color.value : c)) }) });
    const remove = el('button', { type: 'button', textContent: 'Remove', aria: { label: `Remove colour ${n + 1}` },
      onclick: () => changeTarget({ palette: current().filter((_, i) => i !== n) }) });
    return el('div', { className: 'chip' }, color, ...(palette.length > 2 ? [remove] : []));
  }), ...(palette.length < 6 ? [el('button', { type: 'button', className: 'small', textContent: 'Add colour',
    onclick: () => changeTarget({ palette: [...current(), '#ffffff'] }) })] : []));
}

// For the effect buttons: what Music and Screen look like while they are not running.
const DEMO_SCREEN = [[139, 163, 199], [125, 158, 172], [90, 150, 120], [76, 140, 80], [60, 120, 60], [139, 163, 199]];
const DEMO_MOVIE = [[40, 60, 120], [90, 60, 130], [220, 110, 70], [255, 160, 80], [160, 80, 90], [50, 50, 110]];
const demoLive = (t) => ({ level: Math.abs(Math.sin(t * 4)) ** 3, screen: DEMO_SCREEN, movie: DEMO_MOVIE });

// The dot and the slider of each light in the lists have the colour it shows right now, not the one chosen for it. The dot has it as it
// is. In the slider it is as strong as it can be, and lifted or darkened until it can be told from what is not filled.
function paintList(at, lit, calm) {
  const onLight = lightPage();
  const across = (colors) => { const list = colors.map((c) => `rgb(${c.join()})`); return `linear-gradient(to right, ${[...list, list.at(-1)].join()})`; };
  for (const dot of document.querySelectorAll('[data-follows]')) {
    const ref = dot.dataset.follows;
    const [kind, id] = ref.split('/');
    const own = ownOf(ref);
    const on = lit(own) && (kind === 'hue' || data.devices.find((d) => d.id === id)?.status === 'connected');
    const spots = on ? spotsOf(ref) : [];
    const few = spots.length > 5 ? [0, 1, 2, 3, 4].map((n) => spots[Math.round(n * (spots.length - 1) / 4)]) : spots;
    const white = kind === 'hue' && data.hue.lights.find((l) => l.id === id)?.color === false;   // only its strength follows
    const seen = (rgb) => (white ? Color.scale([255, 214, 170], Math.max(...rgb) / 255) : rgb);
    const colors = few.map((spot) => seen(at(own, spot, kind === 'hue' ? calm : live, ref)));
    const shown = colors.length ? across(colors) : 'linear-gradient(#0008, #0008)';
    if (dot.dataset.shown === `${onLight} ${shown}`) continue;
    dot.dataset.shown = `${onLight} ${shown}`;
    const row = dot.closest('.row');
    row.style.setProperty('--shown', shown);
    row.style.setProperty('--level', colors.length ? across(colors.map((c) => readable(Color.scale(c, 255 / Math.max(...c, 1)), onLight, 0.26, 0.18))) : 'linear-gradient(var(--calm), var(--calm))');
    row.classList.toggle('dark', !colors.length);
  }
}

// What is scrolled out of sight is not drawn. The margin has it ready just before it comes into view.
const inSight = new Set();
const sight = new IntersectionObserver((cards) => cards.forEach(({ target, isIntersecting }) => inSight[isIntersecting ? 'add' : 'delete'](target.dataset.card)), { rootMargin: '120px' });
for (const id of ['picture', 'colour', 'map']) sight.observe(document.querySelector(`[data-card=${id}]`));
const drawn = (...ids) => ids.some((id) => shows(id) && inSight.has(id));
// A game runs and this window is not in use: then everything that moves here takes it slowly, to leave the PC to the game.
const resting = () => data?.games?.active && !document.hasFocus();

// Each change draws the soft glows of the desk and the map again, which is most of what this page costs. A slow effect moves a
// colour by 1 of 255 from one picture to the next, which nobody sees, so it waits until some colour has moved by STEP. Fast
// effects always have. `parts` are what would be drawn on: new ones are drawn at once.
const STEP = 3;
let last = { parts: [], colors: [], at: 0 };
function hasMoved(lights, parts) {
  const colors = lights.map((c) => (c ? c.flat() : []));
  const same = performance.now() - last.at < 500 && parts.every((p, i) => p === last.parts[i]) && colors.length === last.colors.length
    && colors.every((c, i) => c.length === last.colors[i].length && c.every((v, k) => Math.abs(v - last.colors[i][k]) < STEP));
  if (!same) last = { parts, colors, at: performance.now() };
  return !same;
}

// Runs the same colour code as the hardware loop, about 30 times a second, and less when only the background moves.
let lastGlow = 0;
let lastSeen = 0;
let nextPaint = 0;
function paint(now) {
  clearTimeout(nextPaint);
  // Asking for every frame keeps the graphics card awake. When resting, once a second is enough.
  nextPaint = setTimeout(requestAnimationFrame, resting() ? 1000 : drawn('picture', 'colour', 'map') ? 28 : 100, paint);
  if (!data) return;
  const { state, devices } = data;
  const t = Date.now() / 1000;
  const calm = { ...live, level: live.calm };   // Hue lamps are too slow for single beats
  const at = (own, spot, seen = live, ref = '') => {
    const look = Color.look(state, own);
    return Color.scale(signs(ref) ? [255, 0, 0] : Color.colorOnMap(look, spot, state.flow, t, seen), 0.5 + (0.5 * look.brightness) / 100);
  };
  const lit = (own) => state.power && !data.away && own.on !== false;
  const [picture, map] = [drawn('picture'), drawn('map')];
  if (picture || map) {   // only then the colour of every single light is worked out
    const shown = {};
    const onWall = [];   // lamps of any brand
    for (const d of devices) {
      const own = state.devices[d.id] || {};
      const colors = lit(own) && d.status === 'connected' ? spotsOf(`devices/${d.id}`).map((spot) => at(own, spot, live, `devices/${d.id}`)) : null;
      if (d.kind === 'lamp') onWall.push(colors && colors[0]); else shown[partOf(d)] ??= colors;
    }
    const used = usedLamps();
    const lamps = [...used.map((l) => (lit(state.hue[l.id]) ? at(state.hue[l.id], spotsOf(`hue/${l.id}`)[0], calm) : null)), ...onWall];
    if (hasMoved([...Object.values(shown), ...lamps], [Scene.svg.firstChild, $('mapFloor').firstChild, picture, map])) {
      if (picture) Scene.draw(shown, lamps);
      if (map) paintMap(at, lit);
    }
  }

  if (shows('desk', 'hue') && now - lastSeen > 90) { lastSeen = now; paintList(at, lit, calm); }

  if (now - lastGlow > 200) {
    lastGlow = now;
    [...$('ambient').children].forEach((glow, i) => {
      const on = state.power && !data.away;
      const c = `rgb(${at({}, { own: i / 2, x: i / 2, y: 0.5 }).join()})`;
      if (on && glow.style.color !== c) glow.style.color = c;
      glow.style.opacity = on ? '' : 0;
    });
  }
  if (!drawn('colour')) return;
  const look = targetLook();
  for (const strip of document.querySelectorAll('.strip')) {
    [...strip.children].forEach((cell, i) => {
      const c = `rgb(${Color.colorAt({ ...look, effect: strip.dataset.effect }, i / 8, t, demoLive(t)).join()})`;
      if (cell.dataset.c !== c) { cell.dataset.c = c; cell.style.background = c; }
    });
  }
}

addEventListener('focus', () => { clearTimeout(nextPaint); requestAnimationFrame(paint); });   // in use again: at once

// Reads screen colours and sound level only while a light is using them.
async function pollLive() {
  if (stopped) return;
  const following = data?.state.power && !document.hidden && [data.state, ...Object.values(data.state.devices), ...Object.values(data.state.hue)]
    .some((l) => ['music', ...Color.FOLLOWS_SCREEN].includes(l.effect));
  live = following ? await api('/api/live').catch(() => ({})) : {};
  // As often as they are shown: the glow behind the page takes them in 5 times a second, the lights drawn on it more often.
  setTimeout(pollLive, !following ? 500 : resting() ? 330 : drawn('picture', 'map') || shows('desk', 'hue') ? 90 : 200);
}

/* ---- Updates ---- */

let version = null; // of the service this page came from
let updating = 0;   // when the update was started

function renderUpdate() {
  const u = data.update;
  version ??= u.version;
  if (u.version !== version) { location.reload(); return; }
  if (u.error) updating = 0;
  $('updateLook').hidden = !u.possible;
  if (!$('versionNow').textContent.startsWith(u.version)) $('versionNow').textContent = u.version;
  $('update').hidden = !(u.new || u.error || updating);
  $('updateNow').hidden = !u.new || u.busy || !!updating;
  $('updateText').textContent = updating || u.busy ? 'Updating. KB.Setup restarts when it is done. Your settings are kept.'
    : [u.error, u.new && `Version ${u.new} is ready.`, u.new && u.notes].filter(Boolean).join('\n');
}
$('updateNow').onclick = async () => {
  updating = Date.now();
  renderUpdate();
  try { await api('/api/update', {}); } catch { updating = 0; } // the next look at the state says why
};
$('updateLook').onclick = async () => {
  $('updateLook').disabled = true;
  try {
    data = await api('/api/update/look', {});
    render();
    if (!data.update.new) $('versionNow').textContent = `${data.update.version}, the newest`;
  } catch (e) { banner(`Could not check for updates: ${e.message}`); }
  $('updateLook').disabled = false;
};

async function poll() {
  if (stopped) return;
  try {
    const fresh = await api('/api/state');
    if (stopped) return;
    if (fanBusy || dragging) ({ fan: fresh.fan, cool: fresh.cool } = data); // the fan is still taking in a change
    if (arranging || viewBusy) fresh.view = data.view;
    if (!sending && !gameBusy) {
      const first = !data;
      data = fresh;
      if (first && !location.hash) tab = nothingYet() ? 'setup' : data.view.start || tab;
      render();
    }
    if ($('banner').textContent.startsWith('KB.Setup is not')) banner('');
  } catch { if (!stopped && Date.now() - updating > 90000) banner('KB.Setup is not running. Close this window and open it again.'); }
  setTimeout(poll, document.hidden ? 5000 : 1500);
}

/* ---- Controls ---- */

for (const [name, color] of [...SWATCHES].reverse()) {
  const b = el('button', { type: 'button', className: 'swatch', title: name, aria: { label: name }, data: { color },
    onclick: () => pickColor(color) });
  b.style.background = color;
  $('swatches').prepend(b);
}
for (const id of Color.EFFECTS) {
  $('effects').append(el('label', {},
    el('input', { type: 'radio', name: 'effect', value: id, onchange: () => changeTarget({ effect: id }) }),
    el('span', { className: 'tile' },
      el('span', { className: 'strip', data: { effect: id } }, ...Array.from({ length: 8 }, () => el('i'))), EFFECT_NAMES[id])));
}

function pickFromField(e) {
  const r = $('field').getBoundingClientRect();
  const clamp = (v) => Math.min(1, Math.max(0, v));
  pickColor(Color.hsToHex(clamp((e.clientX - r.left) / r.width), 1 - clamp((e.clientY - r.top) / r.height)));
}
$('field').onpointerdown = (e) => { $('field').setPointerCapture(e.pointerId); pickFromField(e); };
$('field').onpointermove = (e) => { if ($('field').hasPointerCapture(e.pointerId)) pickFromField(e); };

Scene.svg.onclick = (e) => {
  const id = e.target.closest('[data-toggle]')?.dataset.toggle;
  const ones = id ? data.devices.filter((d) => partOf(d) === id) : [];
  if (!ones.length) return;
  const on = ones.every((d) => ownOf(`devices/${d.id}`).on === false);
  change({ devices: Object.fromEntries(ones.map((d) => [d.id, { on }])) });
};
$('color').oninput = (e) => pickColor(e.target.value);
$('brightness').oninput = (e) => changeTarget({ brightness: +e.target.value });
$('speed').oninput = (e) => changeTarget({ speed: +e.target.value });
$('intensity').oninput = (e) => changeTarget({ intensity: +e.target.value });
$('targetOn').onchange = (e) => changeTarget({ on: e.target.checked });
$('targetFollow').onclick = () => changeTarget(OWN);
$('targetEdit').onclick = () => editGroup(group());
$('lampEdit').onclick = () => { choosing = !choosing; render(); };
$('power').onchange = () => change({ power: $('power').checked });

$('sceneCancel').onclick = () => { $('sceneForm').hidden = true; holdPlace(); };
$('sceneAdd').onclick = () => { $('sceneFile').value = ''; $('sceneFile').click(); };
$('sceneFile').onchange = () => { const [file] = $('sceneFile').files; if (file) addScene(file); };
$('sceneForm').onsubmit = (e) => {
  e.preventDefault();
  const name = $('sceneName').value.trim();
  if (!name) return;
  $('sceneForm').hidden = true;
  saveScene(name);
};

for (const d of WEEK) {
  $('timerDays').append(el('label', {}, el('input', { type: 'checkbox', value: d }), el('span', {}, DAYS[d])));
}
for (const m of [0, 5, 10, 20, 30, 60]) $('timerFade').append(el('option', { value: m, textContent: m ? `Over ${m} min` : 'None' }));
for (const m of [0, 5, 10, 20, 30, 60]) $('away').append(el('option', { value: m, textContent: m ? `After ${m} min` : 'Never' }));
$('away').onchange = (e) => change({ away: +e.target.value });
$('keys').onchange = (e) => change({ keys: e.target.checked });
for (const [value, textContent] of SHIFTS) $('timerShift').append(el('option', { value, textContent }));
$('timerWhen').onchange = showWhen;
$('timerAction').onchange = showFade;
$('townFind').onclick = findTown;
$('townName').onkeydown = (e) => { if (e.key === 'Enter') { e.preventDefault(); findTown(); } };
$('timerNew').onclick = () => editTimer(null);
$('timerCancel').onclick = () => { timer = null; render(); };
$('timerDelete').onclick = () => {
  const { id } = timer;
  timer = null;
  deleteFrom('schedule', id, 'That time');
};
$('timerForm').onsubmit = (e) => {
  e.preventDefault();
  const days = [...document.querySelectorAll('#timerDays input:checked')].map((i) => +i.value);
  $('timerError').textContent = 'Pick at least one day.';
  $('timerError').hidden = days.length > 0;
  if (!days.length) return;
  const sun = $('timerWhen').value;
  if (sun && !data.sun.place) { say('timerError', 'Find your town first.'); $('townName').focus(); return; }
  const saved = { id: timer.id, enabled: timer.enabled, time: $('timerTime').value || '07:00', days, action: $('timerAction').value, fade: $('timerAction').value in FAN_TIMES ? 0 : +$('timerFade').value, ...(sun && { sun, shift: +$('timerShift').value }) };
  timer = null;
  change({ schedule: [...data.state.schedule.filter((s) => s.id !== saved.id), saved] });
};

$('groupCancel').onclick = () => { editing = null; render(); };
$('groupDelete').onclick = () => {
  const { id } = editing;
  editing = null;
  deleteFrom('groups', id, data.state.groups.find((g) => g.id === id)?.name);
};
$('groupForm').onsubmit = (e) => {
  e.preventDefault();
  const name = $('groupName').value.trim();
  const shown = [...$('groupLights').querySelectorAll('input')];
  // Keep members whose lamp is currently removed from the app and so not listed.
  const unlisted = editing.lights.filter((ref) => !shown.some((i) => i.value === ref));
  const ticked = shown.filter((i) => i.checked).map((i) => i.value);
  const problem = (!name && 'Give the group a name.') || (!ticked.length && 'Tick at least one light.') || '';
  $('groupError').textContent = problem;
  $('groupError').hidden = !problem;
  if (problem) return;
  const saved = { id: editing.id, name, lights: [...ticked, ...unlisted] };
  const { groups } = data.state;
  target = saved.id;
  editing = null;
  change({ groups: groups.some((g) => g.id === saved.id) ? groups.map((g) => (g.id === saved.id ? saved : g)) : [...groups, saved] });
};

document.querySelectorAll('[data-tab]').forEach((b) => {
  b.onclick = () => { const before = tab; tab = b.dataset.tab; history.replaceState(null, '', tab === 'lights' ? '#' : `#${tab}`); if (data) { storeAsk = ''; render(); arrive(tab, before); seeLibrary(); seeStorage(); } scrollTo(0, 0); };
});
// The program was asked to open on a page while its window was open already.
addEventListener('hashchange', () => document.querySelector(`[data-tab="${CSS.escape(location.hash.slice(1) || 'lights')}"]`)?.click());
document.querySelectorAll('[data-goto]').forEach((b) => { b.onclick = () => document.querySelector(`[data-tab=${b.dataset.goto}]`).click(); });
// The arrow keys walk through the pages, as in any list of tabs.
// Keys 1 to 9 open the pages in the menu, in their order. Ctrl+F finds a card or a setting by its name.
const typing = (node) => node?.closest?.('input, textarea, select, [contenteditable]');
addEventListener('keydown', (e) => {
  if (e.defaultPrevented || typing(e.target) || arranging) return;
  if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === 'f') { e.preventDefault(); openFinder(); return; }
  if (e.ctrlKey || e.metaKey || e.altKey || !/^[1-9]$/.test(e.key)) return;
  const all = [...document.querySelectorAll('[data-tab]')].filter((b) => !b.hidden);
  const b = all[+e.key - 1];
  if (!b) return;
  e.preventDefault();
  b.click();
  b.focus();
});

// The settings in a card that show, by the words beside them. Your games have a search of their own.
const wordsOf = (node) => [...node.childNodes].filter((n) => n.nodeType === 3).map((n) => n.data).join(' ').replace(/\s+/g, ' ').trim();
const settingsIn = (item) => [...item.querySelectorAll('.name, .caption, h3, summary, label')].filter((node) => {
  for (let n = node; n !== item; n = n.parentElement) if (n.hidden || n.id === 'library') return false;
  return wordsOf(node);
});

function openFinder() {
  const box = $('finder');
  const list = $('finderList');
  const field = $('finderField');
  const show = () => {
    const words = field.value.trim().toLowerCase();
    const here = Object.entries(items).filter(([, item]) => !item.classList.contains('off') && !item.firstElementChild.hidden && document.querySelector(`[data-tab="${pageOf(item)}"]:not([hidden])`));
    const found = here.filter(([, item]) => item.dataset.name.toLowerCase().includes(words)).map(([id, item]) => [id, item.dataset.name, pageName(pageOf(item))]);
    for (const [id, item] of words ? here : []) for (const name of new Set(settingsIn(item).map(wordsOf))) if (name !== item.dataset.name && name.toLowerCase().includes(words)) found.push([id, name, item.dataset.name, name]);
    list.replaceChildren(...found.slice(0, 12).map(([id, name, where, setting]) => el('li', {}, el('button', { type: 'button', onclick: () => go(id, setting) }, name, el('small', {}, where)))));
    if (!found.length) list.append(el('li', { className: 'note' }, 'Nothing here has that name.'));
  };
  const go = (id, setting) => {
    box.close();
    const item = items[id];
    if (pageOf(item) === 'setup') setupPart = PART_OF[id] || 'devices';
    document.querySelector(`[data-tab="${pageOf(item)}"]`).click();
    requestAnimationFrame(() => {
      const name = setting && settingsIn(item).find((n) => wordsOf(n) === setting), row = name?.closest('.row, .choice') || name;
      for (let n = name?.parentElement; n && n !== item; n = n.parentElement) if (n.tagName === 'DETAILS') n.open = true;
      (row || item).scrollIntoView({ block: 'center', behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });
      const to = name?.control || (name?.tagName === 'SUMMARY' ? name : row?.querySelector('input, select, button'));
      if (to && !(to.tagName === 'BUTTON' && (TAKES_AWAY.test(to.textContent) || /^(stop|turn off|move to)/i.test(to.textContent)))) to.focus({ preventScroll: true });
      item.classList.add('found'); setTimeout(() => item.classList.remove('found'), 1600);
    });
  };
  field.value = '';
  field.oninput = show;
  field.onkeydown = (e) => { if (e.key === 'Enter') list.querySelector('button')?.click(); };
  show();
  box.showModal();
  field.focus();
}

$('find').onclick = openFinder;
$('mapOpen').ontoggle = () => render(); // the map is measured, which it cannot be while folded

document.querySelector('.tabs').onkeydown = (e) => {
  const step = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key];
  if (!step) return;
  e.preventDefault();
  const all = [...document.querySelectorAll('[data-tab]')].filter((b) => !b.hidden);
  const next = all[(all.indexOf(document.activeElement) + step + all.length) % all.length];
  next.focus();
  next.click();
};
$('dpiChoices').append(...[400, 800, 1200, 1600, 2400, 3200].map((dpi) => el('button', { type: 'button', textContent: dpi, data: { dpi }, onclick: () => setDpi(dpi) })));
// Set when the slider is let go: changing it on the way would change how the slider itself moves.
$('dpi').oninput = (e) => { mouseHeld = true; showDpi(dpiAt(+e.target.value)); };
$('dpi').onchange = (e) => setDpi(dpiAt(+e.target.value));
$('dpiForm').onsubmit = (e) => { e.preventDefault(); setDpi(+$('dpiExact').value); $('dpiExact').blur(); };
$('spotifyForm').onsubmit = async (e) => {
  e.preventDefault();
  say('spotifyError', '');
  try { data = await api('/api/spotify/connect', { clientId: $('spotifyId').value }); render(); } catch (err) { say('spotifyError', err); }
};
$('spotifyForget').onclick = async () => { try { data = await api('/api/spotify/forget', {}); render(); } catch (err) { say('spotifyError', err); } };
$('micKey').append(...options(MIC_KEYS));
$('micKey').onchange = (e) => change({ mic: e.target.value });
$('micLight').onchange = (e) => change({ micLight: e.target.value });
$('micTurn').onclick = async () => {
  micBusy = true;
  render();
  try { data = await api('/api/mic', {}); } catch (e) { data.mic.error = e.message; }
  micBusy = false;
  render();
};
$('gameAuto').onchange = (e) => sendGames('/api/games', { auto: e.target.checked });
$('gameStop').onclick = () => switchMode('/api/games/stop', {});
$('gameFind').oninput = buildLibrary;
for (const [id, [key, choices]] of Object.entries(FAN_CHOICES)) {
  $(id).append(...choices.map(([value, textContent]) => el('button', { type: 'button', textContent, data: { value },
    onclick: () => changeFan(value === 'manual' ? { manual: data.fan.status.manual } : { [key]: value }) })));
}
$('fanFilter').onclick = () => changeFan({ filter: false });
$('fanOn').onchange = (e) => changeFan({ on: e.target.checked });
$('fanCoolOn').onchange = (e) => (data.cool.from || !e.target.checked ? changeCool({ on: e.target.checked }) : changeCool({ from: $('fanCoolFrom').value }, { on: true }));
$('fanCoolFrom').onchange = (e) => changeCool({ from: e.target.value });
$('fanDamp').onchange = (e) => changeFan({ damp: e.target.checked });
for (const [id, [key]] of Object.entries(FAN_LASTS)) $(id).onchange = (e) => changeFan({ [key]: +e.target.value });
for (const [id, [key]] of Object.entries(FAN_SLIDERS)) {
  $(id).oninput = (e) => { dragging = true; showFanSlider(id, +e.target.value, true); };
  $(id).onchange = (e) => { dragging = false; (id === 'fanCoolAt' ? changeCool : changeFan)({ [key]: +e.target.value }); };
  for (const end of ['pointerup', 'pointercancel', 'blur']) $(id).addEventListener(end, () => { dragging = false; }); // let go where it was: then no change comes
}
$('search').onclick = async () => {
  searching = true;
  say('addError', '');
  render();
  try { found = await api('/api/search', {}); } catch (e) { say('addError', e); }
  searching = false;
  render();
};
$('addBrand').append(...Object.entries(BRANDS).filter(([id]) => id !== 'ha').map(([value, [textContent]]) => el('option', { value, textContent })));
// A Help button on a card opens its text on the Setup page.
for (const button of document.querySelectorAll('[data-help]')) {
  button.setAttribute('aria-label', `Help: ${button.closest('[data-card]').dataset.name}`);
  button.onclick = () => {
    setupPart = 'help';
    document.querySelector('[data-tab="setup"]').click();
    document.querySelectorAll('.topic').forEach((t) => { t.open = t.id === `help-${button.dataset.help}`; });
    render();
    requestAnimationFrame(() => document.querySelector('.topic[open] summary')?.focus());
  };
}
$('addBrand').onchange = () => { $('addHint').textContent = BRANDS[$('addBrand').value][2]; };
$('addBrand').onchange();
$('addForm').onsubmit = async (e) => {
  e.preventDefault();
  if (await addDevice($('addBrand').value, $('addIp').value.trim())) $('addIp').value = '';
};
$('homeForm').onsubmit = async (e) => {
  e.preventDefault();
  const button = e.target.querySelector('button');
  button.disabled = true;
  say('homeError', '');
  try { data = await api('/api/home/connect', { url: $('homeUrl').value.trim(), token: $('homeToken').value.trim() }); $('homeToken').value = ''; things = null; homeNext = 0; render(); } catch (err) { say('homeError', err); }
  button.disabled = false;
};
$('homeFind').oninput = buildHome;
$('screenPick').onchange = async () => { try { data = await api('/api/screen', { id: $('screenPick').value }); } catch (e) { banner(`Change not applied: ${e.message}`); $('screenPick').blur(); } render(); };
for (const [id, wish] of [['rgbGet', () => 'get'], ['rgbUse', () => ($('rgbUse').checked ? 'on' : 'off')], ['rgbApart', () => ($('rgbApart').checked ? 'apart' : 'together')]]) {
  $(id).addEventListener(id === 'rgbGet' ? 'click' : 'change', () => askOpenRgb({ do: wish() }));
}

// A copy of the settings, as a file to keep or to take to another PC.
const copyNote = $('copyNote').textContent;
let copied = null; // a chosen copy that waits for a second press
// Something is wrong: the whole text is in view before it is copied.
let report = '';
const showReport = () => { const said = $('wrongSaid').value.trim(); $('wrongText').textContent = `${said ? `What happened: ${said}\n\n` : ''}${report}`; };
$('help-wrong').ontoggle = async () => {
  if (!$('help-wrong').open) return;
  $('wrongNote').textContent = '';
  try { report = (await api('/api/report')).text; } catch (e) { report = ''; $('wrongNote').textContent = `${e.message}.`; }
  $('wrongCopy').disabled = !report;
  showReport();
};
$('wrongSaid').oninput = () => { $('wrongNote').textContent = ''; showReport(); };
$('wrongCopy').onclick = async () => {
  try { await navigator.clipboard.writeText($('wrongText').textContent); $('wrongNote').textContent = 'Copied.'; }
  catch { getSelection().selectAllChildren($('wrongText')); $('wrongNote').textContent = 'Press Ctrl+C to copy the marked text.'; }
};
$('copySave').onclick = async () => {
  try { $('copyNote').textContent = `Saved in your Downloads folder as \u201c${(await api('/api/copy', {})).name}\u201d.`; } catch (e) { $('copyNote').textContent = `${e.message}.`; }
};
// Game modes can close programs, and a copy can be from someone else. So it is said which ones.
function closes(copy) {
  const names = [...new Set(Object.values(copy.games?.modes || {}).flatMap((m) => (Array.isArray(m?.close) ? m.close : [])))].map(String);
  return names.length ? ` Its game modes close ${names.slice(0, 8).join(', ')}${names.length > 8 ? ` and ${names.length - 8} more` : ''}.` : '';
}
function dropCopy(words) { copied = null; $('copyUse').textContent = 'Use a copy'; $('copyNote').textContent = words || copyNote; }
$('copyUse').onclick = async () => {
  if (!copied) { $('copyFile').value = ''; $('copyFile').click(); return; }
  try { data = await api('/api/copy/use', { copy: copied }); render(); dropCopy('The copy is in use.'); } catch (e) { dropCopy(`${e.message}.`); }
};
$('copyFile').onchange = async () => {
  const [file] = $('copyFile').files;
  if (!file) return;
  try { copied = file.size < 1e6 && JSON.parse(await file.text()); } catch { copied = null; }
  if (copied?.program !== 'KB.Setup') { dropCopy('That file is not a copy from KB.Setup.'); return; }
  $('copyUse').textContent = 'Press again';
  $('copyNote').textContent = `\u201c${file.name}\u201d takes the place of the scenes, colours, schedule and game modes you have now.${closes(copied)}`;
  setTimeout(() => { if (copied) dropCopy(); }, 15000);
};

$('quit').onclick = async () => {
  stopped = true;
  await api('/api/quit', {}).catch(() => {});
  data = null;
  document.querySelector('.side').remove();
  $('arrangeBar').remove();
  $('ambient').remove();
  document.body.classList.add('over');
  document.querySelector('main').replaceChildren(el('p', { className: 'stopped',
    textContent: 'KB.Setup has stopped. Keyboards, mice and strips are back to their own lighting, and lamps stay as they are. You can close this window.' }));
  window.close();
};

addEventListener('DOMContentLoaded', () => {
  poll().then(() => { if (data) { seeLibrary(); seeStorage(); } });
  pollLive();
  pollSound();
  pollMouse();
  pollAir();
  requestAnimationFrame(paint);
});
