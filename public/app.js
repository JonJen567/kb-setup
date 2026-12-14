// The control page: shows the service's state and sends changes to it.
const $ = (id) => document.getElementById(id);
const SWATCHES = [['Candle', '#ff9a3d'], ['Warm white', '#ffc58a'], ['Daylight', '#fff4ea'], ['Red', '#ff1a1a'],
  ['Pink', '#ff2d92'], ['Purple', '#8a2bff'], ['Blue', '#1a4dff'], ['Cyan', '#00d5ff'], ['Green', '#12e05a']];
const EFFECT_NAMES = {
  static: 'Solid', breathe: 'Breathe', candle: 'Candle', cycle: 'Cycle', wave: 'Wave', blend: 'Blend', music: 'Music', screen: 'Screen', movie: 'Movie',
};
const EFFECT_NOTES = {
  music: 'The lights pulse with sound from music players and web browsers. Games, calls and other sounds are ignored.',
  screen: 'The lights follow your main screen quickly, left to right. Good for games. Nothing is recorded.',
  movie: 'The lights slowly glide along with the film on your main screen. Cuts and flashes are smoothed out. Nothing is recorded.',
};
const OWN = { color: null, brightness: null, effect: null, speed: null, intensity: null, palette: null };
const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const WEEK = [1, 2, 3, 4, 5, 6, 0]; // Monday first
const RAINBOW = 'linear-gradient(to right, red, #ff0, lime, cyan, blue, #f0f, red)';

let data = null;
let pending = {};      // changes not yet sent
let sending = false;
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
async function change(patch) {
  merge(data.state, patch);
  if ([...Object.keys(OWN), 'devices', 'hue'].some((k) => patch[k] !== undefined)) data.state.scene = null;
  merge(pending, patch);
  render();
  if (sending) return;
  sending = true;
  try {
    while (Object.keys(pending).length) {
      const body = pending;
      pending = {};
      await api('/api/state', body);
      await new Promise((r) => setTimeout(r, 60));
    }
    banner('');
  } catch (e) { banner(`Change not applied: ${e.message}`); } finally { sending = false; }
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

function buildScenes() {
  const card = (s, saved) => {
    const block = el('span', { className: 'look' });
    block.style.background = swatchOf(s);
    const art = el('span', { className: 'art' });
    art.innerHTML = saved ? SceneArt.own : SceneArt[s.id] || '';   // drawn in scene.js
    block.append(art);
    const button = el('button', { type: 'button', data: { scene: s.id }, onclick: () => showScene(s.id) }, block, el('span', { className: 'label' }, s.name));
    const remove = el('button', { type: 'button', className: 'remove', textContent: 'Delete', aria: { label: `Delete ${s.name}` },
      onclick: () => change({ scenes: data.state.scenes.filter((x) => x.id !== s.id) }) });
    return el('div', { className: 'card' }, button, ...(saved ? [remove] : []));
  };
  $('scenes').replaceChildren(
    ...Scenes.BUILT_IN.map((s) => card(s, false)), ...data.state.scenes.map((s) => card(s, true)),
    el('div', { className: 'card' }, el('button', { type: 'button', id: 'sceneNew',
      onclick: () => { $('sceneForm').hidden = false; $('sceneName').value = ''; $('sceneName').focus(); } },
    el('span', { className: 'look add', textContent: '+', aria: { hidden: true } }), el('span', { className: 'label' }, 'Save this look'))),
  );
}

async function saveScene(name) {
  const { state } = data;
  const strip = (lights) => Object.fromEntries(Object.entries(lights).map(([id, { included, ...own }]) => [id, own]));
  const look = Object.fromEntries(Object.keys(OWN).map((k) => [k, state[k]]));
  const scene = { id: crypto.randomUUID(), name, look, devices: strip(state.devices), hue: strip(state.hue) };
  await change({ scenes: [...state.scenes, scene] });
  await showScene(scene.id);
}

/* ---- Schedule ---- */

function dayText(days) {
  if (days.length === 7) return 'Every day';
  const key = [...days].sort().join('');
  if (key === '12345') return 'Weekdays';
  if (key === '06') return 'Weekends';
  return WEEK.filter((d) => days.includes(d)).map((d) => DAYS[d]).join(', ');
}
function timerText({ days, action, fade }) {
  const what = { on: 'Turn on', off: 'Turn off' }[action] || allScenes().find((s) => s.id === action)?.name || 'Deleted scene';
  return [what, `${dayText(days)}${fade ? `, fading over ${fade} min` : ''}`];
}

function buildTimers() {
  const list = [...data.state.schedule].sort((a, b) => a.time.localeCompare(b.time));
  $('timers').replaceChildren(...(list.length ? list.map((s) => {
    const [what, when] = timerText(s);
    const on = el('input', { type: 'checkbox', className: 'switch', checked: s.enabled, aria: { label: `${s.time} ${what}` },
      onchange: () => change({ schedule: data.state.schedule.map((x) => (x.id === s.id ? { ...x, enabled: on.checked } : x)) }) });
    return el('div', { className: `row${s.enabled ? '' : ' quietrow'}` }, el('span', { className: 'time' }, s.time),
      el('div', { className: 'name' }, what, el('small', {}, when)),
      el('button', { type: 'button', className: 'small', textContent: 'Edit', aria: { label: `Edit ${s.time}` }, onclick: () => editTimer(s) }), on);
  }) : [el('p', { className: 'note', textContent: 'Nothing scheduled. Add a time to wake up to a slow sunrise or have the lights go off at night.' })]));
}

function editTimer(s) {
  timer = s || { id: crypto.randomUUID(), enabled: true, time: '07:00', days: [1, 2, 3, 4, 5], action: 'on', fade: 20 };
  $('timerTime').value = timer.time;
  $('timerAction').replaceChildren(...[['on', 'Turn on'], ['off', 'Turn off'], ...allScenes().map((x) => [x.id, x.name])]
    .map(([value, textContent]) => el('option', { value, textContent })));
  $('timerAction').value = timer.action;
  if (!$('timerAction').value) $('timerAction').value = 'on';
  $('timerFade').value = timer.fade;
  document.querySelectorAll('#timerDays input').forEach((i) => { i.checked = timer.days.includes(+i.value); });
  $('timerDelete').hidden = !s;
  $('timerError').hidden = true;
  render();
  $('timerTime').focus();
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
  if (!data.devices.length) $('devices').append(el('p', { className: 'note', textContent: 'No lights found yet. Add yours on the Setup page.' }));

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

function render() {
  renderUpdate();
  const { state, devices, hue } = data;
  for (const id of ['dpi', 'dpinote']) items[id].firstElementChild.hidden = !mouseHere();
  $('huePanel').hidden = !hue.paired;
  $('mapPanel').hidden = !allLights().length;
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
  renderGames();
  renderPlayers();
  renderSetup();
  // Rebuild the lists only when their contents change, so focus and open pickers survive.
  const now = JSON.stringify([devices.map((d) => d.id), hue.paired, hue.error, hue.lights, usedLamps().length,
    usedLamps().map((l) => l.id), choosing, state.groups, state.scenes, state.schedule, group()?.single && target]);
  if (now !== shape) {
    const focused = document.activeElement?.id;
    shape = now;
    buildLists();
    buildScenes();
    buildTimers();
    if (focused) $(focused)?.focus();
  }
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
  for (const d of devices) {
    const s = document.querySelector(`[data-status="${d.id}"]`);
    const b = d.battery;
    s.textContent = { connected: 'Connected', connecting: 'Connecting…' }[d.status] || d.detail;
    if (b) s.textContent += b.charging ? `, charging (${b.percent}%)` : `, battery ${b.percent}%`;
    s.className = d.status === 'unavailable' || (b && !b.charging && b.percent <= 15) ? 'bad' : '';
  }
  $('power').checked = state.power;
  renderNow();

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
  else if (g && !state.power) note = 'All lights are turned off. Changes show once you turn them on.';
  $('targetNote').textContent = note;
  $('targetNote').hidden = !note;

  const look = targetLook();
  $('color').value = look.color;
  const { hue: h, saturation } = Color.hexToHs(look.color);
  $('pin').style.left = `${h * 100}%`;
  $('pin').style.top = `${(1 - saturation) * 100}%`;
  const lit = Color.hexToRgb(Color.USES_PALETTE.includes(look.effect) ? look.palette[0] : look.color);
  document.documentElement.style.setProperty('--lit', lit.join(' '));
  const own = accent && readable(Color.hexToRgb(accent));
  document.documentElement.style.setProperty('--accent', `rgb(${(own || readable(lit)).join()})`);
  document.documentElement.style.setProperty('--from', `rgb(${(own || lit).join(' ')} / .45)`);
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
  document.querySelectorAll('[data-scene]').forEach((b) => b.setAttribute('aria-pressed', b.dataset.scene === state.scene));

  $('timerForm').hidden = !timer;
  $('timerNew').hidden = !!timer;
  $('away').value = state.away;
  $('keys').checked = state.keys;
  $('helperError').textContent = data.helperError || '';
  $('helperError').hidden = !data.helperError;
  document.querySelectorAll('.swatch').forEach((b) => b.setAttribute('aria-pressed', b.dataset.color === look.color));
  document.querySelectorAll('[name=effect]').forEach((r) => { r.checked = r.value === look.effect; });

  $('hueError').textContent = hue.error || '';
  $('hueError').hidden = !hue.error;
  renderMap();
  renderLook();
  renderArranging();
}

// The room's colour, made light enough to see on a dark page (at least 6:1), or dark enough on a light one.
function readable(rgb) {
  const light = (c) => c.reduce((sum, v, i) => sum + [0.2126, 0.7152, 0.0722][i] * ((v / 255) ** 2.2), 0);
  let c = rgb;
  if (lightPage()) {
    for (let k = 0.1; light(c) > 0.155 && k <= 1; k += 0.05) c = Color.mix(rgb, [0, 0, 0], k);
    return c;
  }
  for (let k = 0.1; light(c) < 0.28 && k <= 1; k += 0.05) c = Color.mix(rgb, [255, 255, 255], k);
  return c;
}

// What the room shows right now, in words over the picture.
function renderNow() {
  const { state } = data;
  const lights = allLights();
  const on = lights.filter((l) => ownOf(l.ref).on !== false).length;
  const dark = !state.power || data.away || !on;
  $('nowName').textContent = dark ? 'Lights off' : allScenes().find((s) => s.id === state.scene)?.name || `${EFFECT_NAMES[state.effect]}`;
  $('nowNote').textContent = !lights.length ? 'Add your lights on the Setup page.' : dark ? 'Your lights are resting.' : `${on} of ${lights.length} lights on, at ${state.brightness}%`;
}

/* ---- Fan ---- */

const FAN_CHOICES = {
  fanSpeed: ['speed', [[1, 'Low'], [2, 'Medium'], [3, 'High'], ['manual', 'Own']]],
  fanMode: ['mode', [[1, 'Heat recovery'], [0, 'Ventilation'], [2, 'Supply']]],
  fanTimer: ['timer', [[0, 'None'], [1, 'Night'], [2, 'Party']]],
};
const percent = (manual) => `${Math.round((manual / 255) * 100)}%`;

function renderFan() {
  const { ip, error, status: s } = data.fan;
  $('fanPanel').hidden = !ip;
  $('fanNote').textContent = s ? '' : error || 'Asking the fan…';
  $('fanNote').hidden = !!s;
  $('fanOn').hidden = !s;
  $('fanControls').hidden = !s?.on;
  $('fanFacts').replaceChildren(...(s ? [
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
  if (document.activeElement !== $('fanManual') || !fanBusy) showManual(s.manual);
}

function showManual(value) {
  $('fanManual').value = value;
  $('fanManual').style.setProperty('--at', `${((value - 22) / 233) * 100}%`);
  $('fanManualOut').textContent = percent(value);
}

// The fan confirms each change, which takes up to a couple of seconds. Until then the choice is shown as made.
async function changeFan(wish) {
  if (fanBusy) return;
  fanBusy = true;
  Object.assign(data.fan.status, wish, wish.manual && { speed: 'manual' });
  render();
  $('fanError').hidden = true;
  try { data.fan = (await api('/api/fan', wish)).fan; } catch (e) {
    $('fanError').textContent = e.message;
    $('fanError').hidden = false;
    await api('/api/state').then((fresh) => { data.fan = fresh.fan; }).catch(() => {});
  }
  fanBusy = false;
  render();
}

/* ---- Air conditioners, other fans and plugs ---- */

let airNow = {};         // what each one last said: { status } or { error }
const cards = {};        // their panels on the page, by id
let airHeld = 0;         // until when answers are ignored, after a change here
const degrees = (v) => `${Number.isInteger(v) ? v : v.toFixed(1)}°`;

async function sendAir(id, wish) {
  airHeld = Date.now() + 1500;
  const now = airNow[id];
  if (now?.status) Object.assign(now.status, wish, wish.mode && { on: true });
  cards[id]?.draw();
  try { takeAir(await api('/api/air', { id, set: wish })); cards[id]?.fail(''); } catch (e) { airHeld = 0; cards[id]?.fail(e); }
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
    for (const [key, label, words] of [...(s.target === undefined ? [['now', 'In the room', degrees]] : []), ['outside', 'Outside', degrees], ['humidity', 'Humidity', (v) => `${Math.round(v)}%`]]) {
      if (typeof s[key] !== 'number') continue;
      const value = el('span');
      rows.push(el('div', { className: 'row' }, el('span', { className: 'name' }, label), value));
      parts.push((x) => { value.textContent = words(x[key]); });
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
    note.textContent = now?.error ? sentence(now.error) : `Asking ${unit.name}…`;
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
    try { const list = await api('/api/air'); if (Date.now() > airHeld) takeAir(list); } catch { /* the page already says when KB.Setup is not running */ }
  }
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
let renaming = null;     // the device being renamed
let setupShape = '';
let homeShape = '';

const has = ({ brand, ip }) => (brand === 'hue' ? data.hue.ip === ip && data.hue.paired : brand === 'blauberg' ? data.fan.ip === ip : brand === 'ha' ? data.home.connected
  : [...data.added, ...units().map((u) => u.id)].includes(`${brand}-${ip.replaceAll('.', '-')}`));

async function addDevice(brand, ip) {
  if (brand === 'ha') { $('homeConnect').open = true; $('homeUrl').value = `http://${ip}:8123`; $('homeToken').focus(); return false; }
  adding = `${brand}/${ip}`;
  say('addError', '');
  render();
  let done = false;
  try { data = await api('/api/add', { brand, ip }); done = true; } catch (e) { say('addError', e); }
  adding = '';
  render();
  return done;
}
async function removeDevice(id) {
  say('mineError', '');
  try { data = await api('/api/remove', { id }); if (id === 'home') things = null; } catch (e) { say('mineError', e); }
  render();
}
async function renameDevice(id, name) {
  renaming = null;
  say('mineError', '');
  if (name) try { data = await api('/api/rename', { id, name }); } catch (e) { say('mineError', e); }
  render();
}

// Everything that was found or added, with what can be done to it.
function myDevices() {
  const list = data.devices.map((d) => {
    const mine = data.added.includes(d.id);
    return { id: d.id, name: d.name, icon: deviceIcon(d), about: { connected: 'Connected', connecting: 'Connecting…' }[d.status] || d.detail, bad: d.status === 'unavailable',
      rename: mine || d.id.startsWith('rgb-'), remove: mine ? 'Remove' : d.status === 'unavailable' ? 'Forget' : '' };
  });
  if (data.hue.paired) list.push({ id: 'hue', name: 'Philips Hue', icon: icon('bulb'), about: data.hue.error || `${usedLamps().length} of ${data.hue.lights.length} lamps used`, bad: !!data.hue.error, remove: 'Remove' });
  if (data.fan.ip) list.push({ id: 'blauberg', name: 'Ventilation fan', icon: icon('fan'), about: data.fan.error || `At ${data.fan.ip}`, bad: !!data.fan.error, remove: 'Remove' });
  for (const u of units()) list.push({ id: u.id, name: u.name, icon: icon({ ac: 'air', plug: 'plug', humidifier: 'drop' }[u.kind] || 'fan'), about: u.brand === 'ha' ? 'Through Home Assistant' : BRANDS[u.brand][0], rename: true, remove: 'Remove' });
  if (data.home.connected) list.push({ id: 'home', name: 'Home Assistant', icon: icon('home'), about: data.home.url, remove: 'Disconnect' });
  return list;
}
function deviceRow(d) {
  const row = el('div', { className: 'row' }, el('span', { className: 'kind' }, d.icon));
  if (renaming === d.id) {
    const input = el('input', { className: 'text rename', id: 'renameField', maxLength: 40, value: d.name, aria: { label: `New name for ${d.name}` } });
    let done = false;
    const finish = (keep) => { if (!done) { done = true; renameDevice(d.id, keep ? input.value.trim() : ''); } };
    input.onkeydown = (e) => { if (e.key === 'Enter') finish(true); if (e.key === 'Escape') finish(false); };
    input.onblur = () => finish(true);
    row.append(input);
    return row;
  }
  row.append(el('div', { className: 'name' }, d.name, el('small', { className: d.bad ? 'bad' : '' }, d.about)));
  if (d.rename) row.append(el('button', { type: 'button', className: 'small', textContent: 'Rename', aria: { label: `Rename ${d.name}` }, onclick: () => { renaming = d.id; render(); $('renameField').select(); } }));
  if (d.remove) {
    // The second press does it, so nothing has to be paired again because of a slip.
    const b = el('button', { type: 'button', className: 'small', textContent: d.remove, aria: { label: `${d.remove} ${d.name}` }, onclick: () => {
      if (b.dataset.sure) { removeDevice(d.id); return; }
      b.dataset.sure = 1; b.textContent = 'Sure?'; b.setAttribute('aria-label', `Press again to ${d.remove.toLowerCase()} ${d.name}`);
      setTimeout(() => { delete b.dataset.sure; b.textContent = d.remove; b.setAttribute('aria-label', `${d.remove} ${d.name}`); }, 3000);
    } });
    row.append(b);
  }
  return row;
}

function renderSetup() {
  const mine = myDevices();
  const now = JSON.stringify([mine.map(({ icon: _, ...d }) => d), found, searching, adding, renaming, data.picture, foundParts(), data.added, data.home.connected]);
  if (now !== setupShape && shows('mine', 'add', 'parts')) {
    setupShape = now;
    $('mine').replaceChildren(...(mine.length ? mine.map(deviceRow) : [el('p', { className: 'note' }, 'Nothing yet.')]));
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
  $('rgbNow').textContent = (connected ? `OpenRGB is connected, with ${others} ${others === 1 ? 'light' : 'lights'} KB.Setup can’t reach by itself.`
    : p.running ? 'OpenRGB is starting…' : p.installed ? 'OpenRGB is here but not running. It stops by itself when it finds nothing KB.Setup needs it for.'
      : p.possible ? 'Not in use.' : 'To use it, install it from openrgb.org, open its SDK Server tab and choose Start Server.')
    + (skipped.length ? ` It cannot set colours on: ${skipped.join(', ')}.` : '');
  $('rgbError').textContent = p.error || '';
  $('rgbError').hidden = !p.error;

  $('homeConnect').hidden = data.home.connected;
  $('homeThings').hidden = !data.home.connected;
  $('homeNote').textContent = data.home.connected ? 'Tick what you want here. Lamps join your lights, the rest goes to the Air page.'
    : 'If you have Home Assistant, its lamps, air conditioners, fans and plugs of nearly any brand work here too.';
  buildHome();
  if (shows('home') && data.home.connected && !things) loadHome();
}

async function loadHome() {
  things = [];
  try {
    const list = await api('/api/home');
    if (list.error) throw new Error(list.error);
    things = list;
    say('homeError', '');
  } catch (e) { say('homeError', e); }
  buildHome();
}
function buildHome() {
  const find = $('homeFind').value.trim().toLowerCase();
  const now = JSON.stringify([things, find]);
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
  $('homeList').replaceChildren(...(out.length ? out : [el('p', { className: 'note' }, find ? 'Nothing with that name.' : 'Reading your devices…')]));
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
  setTimeout(pollSound, shown ? 120 : 250);
}

/* ---- Mouse ---- */

// The slider runs to SLIDER_TOP and gives low values more room. Higher ones can be typed.
const SLIDER_TOP = 6400;
let mouse = null;       // { dpi, min, max, step } as the mouse reported it
let mouseHeld = false;  // the slider is being dragged, or a change is on its way

const sliderAt = (dpi) => Math.round(1000 * Math.log(Math.min(dpi, SLIDER_TOP) / mouse.min) / Math.log(SLIDER_TOP / mouse.min));
const dpiAt = (at) => Math.round((mouse.min * (SLIDER_TOP / mouse.min) ** (at / 1000)) / mouse.step) * mouse.step;

function showDpi(dpi) {
  const at = sliderAt(dpi);
  $('dpi').value = at;
  $('dpi').style.setProperty('--at', `${at / 10}%`);
  $('dpi').setAttribute('aria-valuetext', `${dpi} DPI`);
  $('dpiOut').textContent = dpi;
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
  if (document.activeElement !== $('dpiExact')) $('dpiExact').value = mouse.dpi;
  showDpi(mouse.dpi);
}

async function setDpi(dpi) {
  mouseHeld = true;
  $('mouseError').hidden = true;
  showDpi(dpi);
  try { showMouse(await api('/api/mouse', { dpi })); } catch (e) {
    $('mouseError').textContent = `${e.message}.`;
    $('mouseError').hidden = false;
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
const VOLUMES = [['keep', 'Leave as it is'], [0, 'Silent'], ...[10, 20, 30, 40, 50, 60, 70, 80, 90].map((v) => [v, `At most ${v}%`])];
let library = null;   // the games on this PC and the programs that are open
let gamesShape = '';
let gameBusy = false; // a mode is being switched on or off from here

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

// One mode: what happens to the lights, volumes and other programs.
function buildMode(mode) {
  const want = data.games.modes[mode];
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
  const open = library?.apps || [];
  const programs = [...open, ...want.close.filter((id) => !open.some((a) => a.id === id)).map((id) => ({ id, name: id }))];
  const size = (mb) => (mb >= 1000 ? `${(mb / 1024).toFixed(1)} GB` : `${mb} MB`);
  const closing = el('div', { className: 'closing', role: 'group', aria: { label: `Programs to close in ${MODE_NAMES[mode]} mode` } }, ...programs.map((a) => {
    const tick = el('input', { type: 'checkbox', id: `${mode}-close-${a.id}`, checked: want.close.includes(a.id), onchange: () => {
      const others = data.games.modes[mode].close.filter((id) => id !== a.id);
      sendGames('/api/games', { mode, close: tick.checked ? [...others, a.id] : others });
    } });
    return el('label', {}, tick, el('span', {}, a.name, ...(a.mb ? [' ', el('small', {}, size(a.mb))] : [])));
  }));
  $(`mode-${mode}`).replaceChildren(
    el('div', { className: 'head' }, el('h2', {}, MODE_NAMES[mode]), el('button', { type: 'button', className: 'small', textContent: 'Turn on now', data: { start: mode },
      aria: { label: `Turn on ${MODE_NAMES[mode]} mode now` }, onclick: () => switchMode('/api/games/start', { mode }) })),
    el('p', { className: 'note' }, MODE_NOTES[mode]),
    el('div', { className: 'list' }, row('light', 'Lights', lights), row('media', 'Music and browsers', VOLUMES, 'Spotify, Apple Music, YouTube and others'), row('voice', 'Calls', VOLUMES, 'Discord, Teams, TeamSpeak and others')),
    el('h3', {}, 'Close these programs when a game starts'),
    closing,
    el('p', { className: 'note' }, programs.length ? 'A program that is playing sound stays open. If a video is playing in a browser, only its window stays. Nothing is opened again afterwards.' : 'Open the programs you want closed, then come back here to pick them.'),
  );
}

function buildLibrary() {
  if (!library) return;
  const find = $('gameFind').value.trim().toLowerCase();
  const found = library.library.filter((g) => g.name.toLowerCase().includes(find));
  $('library').replaceChildren(...(found.length ? found.map((g) => {
    const select = el('select', { className: 'text', aria: { label: `Mode for ${g.name}` }, onchange: () => {
      g.type = select.value;
      sendGames('/api/games', { game: { key: g.key, type: g.type } });
    } }, ...options([['multiplayer', 'Multiplayer'], ['story', 'Story'], ['none', 'No mode']]));
    select.value = g.type;
    return el('div', { className: 'row' }, el('span', { className: 'name' }, g.name), select);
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
  const now = JSON.stringify([modes, data.state.scenes.map((s) => [s.id, s.name]), library?.apps]);
  if (now !== gamesShape) {
    const focused = document.activeElement?.id;
    gamesShape = now;
    Object.keys(MODE_NAMES).forEach(buildMode);
    if (focused) $(focused)?.focus();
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

// The dot and the slider of each light in the lists have the colour it shows right now, not the one chosen for it.
function paintList(at, lit, calm) {
  for (const dot of document.querySelectorAll('[data-follows]')) {
    const ref = dot.dataset.follows;
    const [kind, id] = ref.split('/');
    const own = ownOf(ref);
    const on = lit(own) && (kind === 'hue' || data.devices.find((d) => d.id === id)?.status === 'connected');
    const spots = on ? spotsOf(ref) : [];
    const few = spots.length > 5 ? [0, 1, 2, 3, 4].map((n) => spots[Math.round(n * (spots.length - 1) / 4)]) : spots;
    const white = kind === 'hue' && data.hue.lights.find((l) => l.id === id)?.color === false;   // only its strength follows
    const seen = (rgb) => (white ? Color.scale([255, 214, 170], Math.max(...rgb) / 255) : rgb);
    const colors = few.map((spot) => `rgb(${seen(at(own, spot, kind === 'hue' ? calm : live)).join()})`);
    const shown = colors.length ? `linear-gradient(to right, ${[...colors, colors.at(-1)].join()})` : 'linear-gradient(#0008, #0008)';
    if (dot.dataset.shown === shown) continue;
    dot.dataset.shown = shown;
    const row = dot.closest('.row');
    row.style.setProperty('--shown', shown);
    row.classList.toggle('dark', !colors.length);
  }
}

// Runs the same colour code as the hardware loop, about 30 times a second.
let lastPaint = 0;
let lastGlow = 0;
let lastSeen = 0;
function paint(now) {
  requestAnimationFrame(paint);
  if (!data || (!shows('picture', 'colour', 'map') && now - lastGlow < 200) || now - lastPaint < 32) return;
  lastPaint = now;
  const { state, devices } = data;
  const t = Date.now() / 1000;
  const calm = { ...live, level: live.calm };   // Hue lamps are too slow for single beats
  const at = (own, spot, seen = live) => {
    const look = Color.look(state, own);
    return Color.scale(Color.colorOnMap(look, spot, state.flow, t, seen), 0.5 + (0.5 * look.brightness) / 100);
  };
  const lit = (own) => state.power && !data.away && own.on !== false;
  const shown = {};
  const onWall = [];   // lamps of any brand
  for (const d of devices) {
    const own = state.devices[d.id] || {};
    const colors = lit(own) && d.status === 'connected' ? spotsOf(`devices/${d.id}`).map((spot) => at(own, spot)) : null;
    if (d.kind === 'lamp') onWall.push(colors && colors[0]); else shown[partOf(d)] ??= colors;
  }
  const used = usedLamps();
  if (shows('picture')) Scene.draw(shown, [...used.map((l) => (lit(state.hue[l.id]) ? at(state.hue[l.id], spotsOf(`hue/${l.id}`)[0], calm) : null)), ...onWall]);
  if (shows('map')) paintMap(at, lit);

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
  if (!shows('colour')) return;
  const look = targetLook();
  for (const strip of document.querySelectorAll('.strip')) {
    [...strip.children].forEach((cell, i) => {
      const c = `rgb(${Color.colorAt({ ...look, effect: strip.dataset.effect }, i / 8, t, demoLive(t)).join()})`;
      if (cell.dataset.c !== c) { cell.dataset.c = c; cell.style.background = c; }
    });
  }
}

// Reads screen colours and sound level only while a light is using them.
async function pollLive() {
  if (stopped) return;
  const following = data?.state.power && !document.hidden && [data.state, ...Object.values(data.state.devices), ...Object.values(data.state.hue)]
    .some((l) => ['music', ...Color.FOLLOWS_SCREEN].includes(l.effect));
  live = following ? await api('/api/live').catch(() => ({})) : {};
  setTimeout(pollLive, following ? 90 : 500);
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
  $('updateText').textContent = updating || u.busy ? 'Updating. KB.Setup restarts by itself in a moment, and your settings stay.'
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
    if (fanBusy || dragging) fresh.fan = data.fan; // the fan is still taking in a change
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

$('sceneCancel').onclick = () => { $('sceneForm').hidden = true; };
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
$('timerNew').onclick = () => editTimer(null);
$('timerCancel').onclick = () => { timer = null; render(); };
$('timerDelete').onclick = () => {
  const { id } = timer;
  timer = null;
  change({ schedule: data.state.schedule.filter((s) => s.id !== id) });
};
$('timerForm').onsubmit = (e) => {
  e.preventDefault();
  const days = [...document.querySelectorAll('#timerDays input:checked')].map((i) => +i.value);
  $('timerError').textContent = 'Pick at least one day.';
  $('timerError').hidden = days.length > 0;
  if (!days.length) return;
  const saved = { id: timer.id, enabled: timer.enabled, time: $('timerTime').value, days, action: $('timerAction').value, fade: +$('timerFade').value };
  timer = null;
  change({ schedule: [...data.state.schedule.filter((s) => s.id !== saved.id), saved] });
};

$('groupCancel').onclick = () => { editing = null; render(); };
$('groupDelete').onclick = () => {
  const { id } = editing;
  editing = null;
  change({ groups: data.state.groups.filter((g) => g.id !== id) });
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
  b.onclick = () => { tab = b.dataset.tab; history.replaceState(null, '', tab === 'lights' ? '#' : `#${tab}`); if (data) { storeAsk = ''; render(); seeLibrary(); seeStorage(); } scrollTo(0, 0); };
});
document.querySelectorAll('[data-goto]').forEach((b) => { b.onclick = () => document.querySelector(`[data-tab=${b.dataset.goto}]`).click(); });
// The arrow keys walk through the pages, as in any list of tabs.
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
  $('spotifyError').hidden = true;
  try { data = await api('/api/spotify/connect', { clientId: $('spotifyId').value }); render(); } catch (err) {
    $('spotifyError').textContent = `${err.message}.`;
    $('spotifyError').hidden = false;
  }
};
$('spotifyForget').onclick = async () => { data = await api('/api/spotify/forget', {}); render(); };
$('gameAuto').onchange = (e) => sendGames('/api/games', { auto: e.target.checked });
$('gameStop').onclick = () => switchMode('/api/games/stop', {});
$('gameFind').oninput = buildLibrary;
for (const [id, [key, choices]] of Object.entries(FAN_CHOICES)) {
  $(id).append(...choices.map(([value, textContent]) => el('button', { type: 'button', textContent, data: { value },
    onclick: () => changeFan(value === 'manual' ? { manual: data.fan.status.manual } : { [key]: value }) })));
}
$('fanFilter').onclick = () => changeFan({ filter: false });
$('fanOn').onchange = (e) => changeFan({ on: e.target.checked });
$('fanManual').oninput = (e) => { dragging = true; showManual(+e.target.value); };
$('fanManual').onchange = (e) => { dragging = false; changeFan({ manual: +e.target.value }); };
$('search').onclick = async () => {
  searching = true;
  say('addError', '');
  render();
  try { found = await api('/api/search', {}); } catch (e) { say('addError', e); }
  searching = false;
  render();
};
$('addBrand').append(...Object.entries(BRANDS).filter(([id]) => id !== 'ha').map(([value, [textContent]]) => el('option', { value, textContent })));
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
  try { data = await api('/api/home/connect', { url: $('homeUrl').value.trim(), token: $('homeToken').value.trim() }); $('homeToken').value = ''; things = null; render(); } catch (err) { say('homeError', err); }
  button.disabled = false;
};
$('homeFind').oninput = buildHome;
for (const [id, wish] of [['rgbGet', () => 'get'], ['rgbUse', () => ($('rgbUse').checked ? 'on' : 'off')], ['rgbApart', () => ($('rgbApart').checked ? 'apart' : 'together')]]) {
  $(id).addEventListener(id === 'rgbGet' ? 'click' : 'change', async () => { try { data = await api('/api/openrgb', { do: wish() }); } catch (e) { data.openrgb.program.error = e.message; } render(); });
}

$('quit').onclick = async () => {
  stopped = true;
  await api('/api/quit', {}).catch(() => {});
  data = null;
  document.querySelector('.side').remove();
  $('arrangeBar').remove();
  $('ambient').remove();
  document.body.classList.add('over');
  document.querySelector('main').replaceChildren(el('p', { className: 'stopped',
    textContent: 'KB.Setup has stopped. Your devices are back to their own lighting. You can close this window.' }));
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
