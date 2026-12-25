// The Storage page: every installed game, what removed programs seem to have left behind, and what else takes space and has
// not been used for long. Nothing goes away before it is ticked and confirmed here.
const STORE_GROUPS = {
  games: ['Installed games', 'Uninstall opens the shop or Windows’ list of programs, which asks once more. Saved games usually stay. Suggested are games you never played, or not for half a year.'],
  leftovers: ['Probably left behind', 'Folders that no installed program or game seems to use. KB.Setup cannot know for certain, so read why it thinks so before you tick one.'],
  caches: ['Folders that fill up again', 'Copies that programs keep to open faster, and make again by themselves. Without them the next start is slower, some things are downloaded again, and in time the space is used again.'],
  downloads: ['Downloads', 'Installers and unpacked archives can nearly always be downloaded again.'],
  large: ['Large files', 'In your own folders, and not used for half a year or more.'],
  temp: ['Temporary files', 'What programs left behind and has not been used for a week.'],
};
const STORE_NOTES = { installer: 'Installer', unpacked: 'Already unpacked', folder: 'Folder' };
const STORE_BUSY = { looking: 'Looking through your games, programs and folders. This can take a while on a full PC, and you can use the other pages meanwhile. Nothing is changed.',
  moving: 'Moving to the Recycle Bin…', emptying: 'Emptying the Recycle Bin…' };
const STORE_SHOPS = ['Steam', 'Epic Games', 'EA', 'Ubisoft', 'Battle.net']; // named when none of their games are here, so that nobody has to wonder
const STORE_ORDERS = { size: 'Largest first', unused: 'Longest unused first' };
const FIRST = 6; // lines shown before "Show more"

let store = null;         // what KB.Setup found
let storeText = '';       // the same as text, to see whether an answer says anything new
let storeTurn = 0;        // goes up with every answer that does
let storeDrawn = 0;       // the answer that is on the page
let storeShape = '';      // what the lists were last drawn from, without the ticks
let storeTicks = '';      // the ticks that are on the page
let storeAsk = '';        // what the bar is for: '' the ticked things, 'bin' or 'empty' a question that waits for an answer, 'told' what came of it, 'wrong' why it did not happen
let storeWrong = '';      // that reason
let storeDoing = '';      // what was just asked for in the bar and has no answer yet
let storeTimer = 0;
let storeShop = '';       // the shop whose games are shown, or '' for all
let storeOrder = 'size';
const storeShapes = {};   // what each list was last built from
let storeCalled = new Map(); // what a screen reader calls each thing
const storeTicked = new Set();
const storeShown = new Map(); // how many lines a list shows, when it is more than the first ones

const bytes = (n) => (n >= 2 ** 40 ? `${+(n / 2 ** 40).toFixed(1)} TB` : n >= 2 ** 30 ? `${+(n / 2 ** 30).toFixed(n < 100 * 2 ** 30 ? 1 : 0)} GB` : n >= 2 ** 20 ? `${Math.round(n / 2 ** 20)} MB` : `${Math.ceil(n / 1024)} KB`);
// A game may have no size, because its shop did not say and its folder could not be read. The sum then says that there is more.
function sumOf(list) {
  const sum = list.reduce((n, t) => n + t.size, 0), more = list.some((t) => t.group === 'games' && !t.size);
  return !sum && more ? 'size not known' : `${more ? 'over ' : ''}${bytes(sum)}`;
}
const countOf = (n, what = 'thing') => (n === 1 ? `1 ${what}` : `${n} ${what}s`);
const shopOf = (t) => t.shop || 'Other';
function ago(time) {
  const days = Math.floor((Date.now() - time) / 864e5);
  return days < 1 ? 'today' : days === 1 ? 'yesterday' : days < 31 ? `${days} days ago` : new Intl.DateTimeFormat('en-GB', { month: 'long', year: 'numeric' }).format(time);
}

// Says what went wrong, or nothing.
async function askStore(path, body) {
  let wrong = '';
  try {
    const fresh = await api(path, body), text = JSON.stringify(fresh);
    if (text !== storeText) {
      [store, storeText] = [fresh, text];
      storeTurn += 1;
      const here = new Set(store.things.map((t) => t.id));
      for (const id of storeTicked) if (!here.has(id)) storeTicked.delete(id);
    }
    say('storeError', store.error);
  } catch (e) { wrong = sentence(e.message); if (store) say('storeError', e); } // the page already says when KB.Setup is not running
  clearTimeout(storeTimer);
  if (store?.busy) storeTimer = setTimeout(() => askStore('/api/storage'), 700);
  render();
  return wrong;
}
const seeStorage = () => { if (shows('space', ...Object.keys(STORE_GROUPS))) askStore('/api/storage'); };

/* ---- Lists ---- */

// What stands under a name: why it is here, where it lies, and what to know before it goes. Each on a line of its own.
function storeLines(t) {
  const why = (t.why || []).map(sentence).join(' ');
  if (t.group === 'games') return [[t.shop, t.used ? `Last played ${ago(t.used)}` : t.note === 'never' ? 'Never played' : 'Not known when it was last played', !t.size && 'Size not known'].filter(Boolean).join('. ')];
  const own = t.group === 'temp' ? '' : [STORE_NOTES[t.note], t.used && `Last used ${ago(t.used)}`].filter(Boolean).join('. ');
  return [why || own, ['leftovers', 'caches', 'large'].includes(t.group) && t.where, t.admin && 'Windows will ask for administrator rights.'].filter(Boolean);
}
const storeWarnings = (t) => [t.saves && 'May hold saved games or settings', t.cloud && 'In OneDrive, so it also disappears from your other devices'].filter(Boolean);
// A long path breaks after a \ and not in the middle of a name.
const breakable = (text) => text.split(/(?<=\\)/).flatMap((part, i) => (i ? [el('wbr'), part] : [part]));

function storeRow(t) {
  const called = storeCalled.get(t.id);
  const button = (label, path) => el('button', { type: 'button', className: 'small', id: `store${label}-${t.id}`, textContent: label, aria: { label: `${label}: ${called}` }, onclick: async (e) => {
    const wrong = await askStore(path, { id: t.id });
    if (!wrong) return;
    [storeAsk, storeWrong] = ['wrong', wrong]; // said where the person is, not only at the top
    $('storeBar').dataset.back = e.target.id;
    render();
  } });
  const name = [el('span', {}, t.name, ...(t.suggested && t.group !== 'temp' ? [' ', el('em', { className: 'tag' }, 'Suggested')] : [])),
    ...storeLines(t).map((line) => el('small', {}, ...breakable(line))), ...storeWarnings(t).map((line) => el('small', { className: 'bad' }, line))];
  const size = el('span', { className: 'size', id: `storeSize-${t.id}` }, t.size ? bytes(t.size) : '');
  const acts = (...all) => el('span', { className: 'acts' }, ...all);
  if (t.group === 'games') return el('div', { className: 'row thing', role: 'listitem' }, el('div', { className: 'name' }, ...name), size,
    acts(...(t.suggested ? [button('Keep', '/api/storage/keep')] : []), button('Show', '/api/storage/show'), button('Uninstall', '/api/storage/uninstall')));
  const tick = el('input', { type: 'checkbox', className: 'pick', id: `store-${t.id}`, aria: { describedby: size.id }, onchange: () => {
    storeTicked[tick.checked ? 'add' : 'delete'](t.id);
    storeAsk = '';
    $('storeBar').dataset.back = tick.id;
    render();
  } });
  return el('div', { className: 'row thing', role: 'listitem' }, tick, el('label', { className: 'name', htmlFor: tick.id }, ...name), size,
    acts(button('Show', '/api/storage/show'), ...(t.group === 'temp' ? [] : [button('Keep', '/api/storage/keep')])));
}

// What a screen reader calls each thing. The same name can be on the page more than once, and is then told apart by its shop
// or list, and by where it lies.
function callThings() {
  const times = new Map(), more = (key) => times.set(key, (times.get(key) || 0) + 1);
  const place = (t) => `${t.name}, ${t.shop || STORE_GROUPS[t.group]?.[0]}`;
  for (const t of store.things) { more(t.name); more(place(t)); }
  storeCalled = new Map(store.things.map((t) => [t.id, times.get(t.name) < 2 ? t.name : times.get(place(t)) < 2 ? place(t) : `${place(t)}, ${t.where}`]));
}

// The shops with how many games each has and how much they take. It shows at a glance what was found, and chooses what is listed.
function shopChoice(all) {
  const shops = new Map();
  for (const t of all) shops.set(shopOf(t), [...(shops.get(shopOf(t)) || []), t]);
  const total = (list) => list.reduce((n, t) => n + t.size, 0);
  const list = [...shops].sort(([a, x], [b, y]) => (a === 'Other') - (b === 'Other') || total(y) - total(x));
  if (!shops.has(storeShop)) storeShop = '';
  if (list.length < 2) return { shops: list };
  return { shops: list, choice: el('div', { className: 'choose shops', id: 'storeShops', role: 'group', aria: { label: 'Shop' } },
    ...[['', all], ...list].map(([shop, games], i) => el('button', { type: 'button', id: `storeShop-${i}`, aria: { pressed: storeShop === shop }, onclick: () => { storeShop = shop; render(); } },
      shop || 'All', el('small', {}, [countOf(games.length, 'game'), total(games) && bytes(total(games))].filter(Boolean).join(', '))))) };
}
const byOrder = { size: (a, b) => b.size - a.size, unused: (a, b) => (b.note === 'never') - (a.note === 'never') || (a.used || Infinity) - (b.used || Infinity) || b.size - a.size };

function buildStore(group) {
  const node = $(`store-${group}`), games = group === 'games';
  const all = store.things.filter((t) => t.group === group);
  node.hidden = !store.at || (!all.length && !games); // people look for their games, so an empty list of them says so
  const shape = node.hidden ? '' : JSON.stringify([all, all.map((t) => storeCalled.get(t.id)), storeShown.get(group), games && [storeShop, storeOrder]]);
  if (shape === storeShapes[group]) return;
  storeShapes[group] = shape;
  if (node.hidden) { node.replaceChildren(); return; }
  const [title, about] = STORE_GROUPS[group];
  const suggested = all.filter((t) => t.suggested);
  const { shops, choice } = games ? shopChoice(all) : {};
  const chosen = games ? all.filter((t) => !storeShop || shopOf(t) === storeShop).sort(byOrder[storeOrder]) : all;
  const least = chosen.length < FIRST + 3 ? chosen.length : FIRST; // no button for one or two
  const list = chosen.slice(0, Math.max(least, storeShown.get(group) || 0));

  const button = games ? all.length > FIRST && el('div', { className: 'choose', id: 'storeOrders', role: 'group', aria: { label: 'Order' } }, ...Object.entries(STORE_ORDERS).map(([value, words]) =>
    el('button', { type: 'button', id: `storeOrder-${value}`, textContent: words, aria: { pressed: storeOrder === value }, onclick: () => { storeOrder = value; render(); } })))
    : suggested.length > 0 && group !== 'temp' && el('button', { type: 'button', className: 'small', id: `storeAll-${group}`, onclick: () => {
      const on = suggested.some((t) => !storeTicked.has(t.id));
      for (const t of suggested) storeTicked[on ? 'add' : 'delete'](t.id);
      if (on) storeShown.set(group, Math.max(list.length, chosen.findLastIndex((t) => t.suggested) + 1)); // nothing is ticked out of sight
      storeAsk = '';
      $('storeBar').dataset.back = `storeAll-${group}`;
      render();
    } });
  const few = games && all.length ? shops.length > 1 ? ` from ${shops.length} shops` : shops[0][0] === 'Other' ? '' : ` from ${shops[0][0]}` : '';
  const sum = all.length > 1 || (games && all.length) ? `${countOf(all.length, games ? 'game' : 'thing')}${few}, ${sumOf(all)}.${suggested.length && group !== 'temp' ? ` Suggested: ${suggested.length}, ${sumOf(suggested)}.` : ''}` : '';
  const others = STORE_SHOPS.filter((shop) => shops?.[0]?.[0] !== shop).join(', ');
  const missing = !games || shops.length > 1 ? '' : all.length ? `Games from ${others} and other shops were looked for too, and none were found.`
    : `No installed games were found. KB.Setup looked for games from ${others} and other shops.`;
  const more = chosen.length > least && el('button', { type: 'button', className: 'small more', id: `storeMore-${group}`, onclick: () => {
    const open = list.length < chosen.length;
    // Folded up again, what is ticked stays in sight.
    storeShown.set(group, open ? chosen.length : chosen.findLastIndex((t) => storeTicked.has(t.id)) + 1);
    render();
    if (!open) $(`storeMore-${group}`)?.scrollIntoView({ block: 'nearest' });
    else if (byKey) $(`storeList-${group}`).children[list.length].querySelector('input, button').focus({ preventScroll: true });
  } }, list.length < chosen.length ? `Show ${chosen.length - list.length} more` : 'Show fewer');
  if (more) more.setAttribute('aria-label', `${more.textContent}: ${title}`);
  node.replaceChildren(...[
    el('div', { className: 'head' }, el('h2', {}, title), ...(button ? [button] : [])),
    sum && el('p', { className: 'sum' }, sum),
    missing && el('p', { className: 'note' }, missing),
    all.length > 0 && el('p', { className: 'note' }, about),
    choice,
    list.length > 0 && el('div', { className: 'list things', id: `storeList-${group}`, role: 'list', aria: { label: title } }, ...list.map(storeRow)),
    more,
  ].filter(Boolean));
}

/* ---- The page ---- */

// The one line that says how it stands.
function storeSays() {
  const { busy, bin, done, at, things } = store;
  const suggested = things.filter((t) => t.suggested), safe = 'Nothing is deleted until you choose it.';
  if (busy) return [STORE_BUSY[busy]];
  if (!at) return [`Finds your installed games, folders that removed programs may have left behind, old downloads and large files. ${safe}`];
  const moved = done && bin.count ? `${bytes(+done)} is in the Recycle Bin. The space is free once you empty it. ` : '';
  const old = ago(at) === 'today' ? '' : ` This list is from ${ago(at)}.`;
  if (!things.length) return [`${moved}Nothing here needs to go.${old}`];
  return [moved, el('b', {}, suggested.length ? `Suggested: ${countOf(suggested.length)}, ${sumOf(suggested)}.` : 'Nothing is suggested.'),
    ` You can look through ${countOf(things.length)}, ${sumOf(things)}, below. ${safe}${old}`];
}

function drawSpace() {
  const { busy, bin, drives, at } = store;
  $('drives').replaceChildren(...drives.map((d) => {
    const full = (d.total - d.free) / d.total;
    const meter = el('div', { className: `meter drive${full > .9 ? ' full' : ''}` }, el('i'));
    meter.firstChild.style.transform = `scaleX(${full})`;
    return el('div', { className: 'space' }, el('p', {}, el('b', {}, `Drive ${d.name}`), ` ${bytes(d.free)} free of ${bytes(d.total)}`), meter);
  }));
  $('storeNote').replaceChildren(...storeSays());
  $('storeLook').textContent = busy === 'looking' ? 'Looking…' : at ? 'Look again' : 'Look for unused things';
  $('binNote').textContent = bin.count ? `${countOf(bin.count)}, ${bytes(bin.size)}` : 'Empty';
  $('binEmpty').hidden = !bin.count;
  $('keptRow').hidden = !store.kept;
  $('keptNote').textContent = `${countOf(store.kept)} will not be suggested`;
}

// Ticks are set on the lines that are there, so that a long list is not made again for one of them.
function drawTicks() {
  for (const tick of document.querySelectorAll('.thing .pick')) tick.checked = storeTicked.has(tick.id.slice(6));
  for (const group of Object.keys(STORE_GROUPS)) {
    const all = $(`storeAll-${group}`);
    if (!all) continue;
    all.textContent = store.things.some((t) => t.group === group && t.suggested && !storeTicked.has(t.id)) ? 'Tick suggested' : 'Untick suggested';
    all.setAttribute('aria-label', `${all.textContent}: ${STORE_GROUPS[group][0]}`);
  }
}
function drawLists() {
  Object.keys(STORE_GROUPS).forEach(buildStore);
  for (const e of document.querySelectorAll('.thing :is(button, input), [id^=storeAll-], #storeLook, #binEmpty, #keptForget')) e.disabled = !!store.busy;
}

// What came of moving things to the Recycle Bin, or of emptying it.
function storeCame() {
  const { bin, done, error } = store, moved = done ? `${bytes(+done)} is in the Recycle Bin.` : '';
  if (error) return `${moved} ${error.length < 160 ? sentence(error) : 'Some things were left alone. Why stands at the top of the page.'}`.trim();
  return moved ? `${moved} The space is free once you empty it.` : bin.count ? 'Done.' : 'The Recycle Bin is empty.';
}

function drawStoreBar() {
  const bar = $('storeBar'), { bin } = store, busy = store.busy || storeDoing;
  const ticked = store.things.filter((t) => storeTicked.has(t.id)), ending = storeAsk === 'told' || storeAsk === 'wrong';
  bar.hidden = !shows('space', ...Object.keys(STORE_GROUPS)) || !!arranging || !(ending || (!busy && (ticked.length || storeAsk === 'empty')));
  if (bar.hidden) return;
  const saves = ticked.filter((t) => t.saves).length;
  const extra = [saves && `${saves === ticked.length ? (saves === 1 ? 'It' : 'They') : `${saves} of them`} may hold saved games or settings.`, ticked.some((t) => t.cloud) && 'Files in OneDrive disappear from your other devices too.',
    ticked.some((t) => t.admin) && 'Windows will ask for administrator rights.'].filter(Boolean).map((words) => ` ${words}`).join('');
  const says = {
    '': () => `${countOf(ticked.length)} ticked, ${sumOf(ticked)}`,
    bin: () => `Move ${countOf(ticked.length)}, ${sumOf(ticked)}, to the Recycle Bin?${extra}`,
    empty: () => `Delete ${bytes(bin.size)} in the Recycle Bin for good? This cannot be undone.`,
    told: () => (busy ? STORE_BUSY[busy] : storeCame()),
    wrong: () => storeWrong,
  }[storeAsk]();
  if ($('storeAsk').textContent !== says) $('storeAsk').textContent = says;
  $('storeYes').textContent = storeAsk === 'empty' ? 'Delete for good' : storeAsk ? 'Move' : 'Move to Recycle Bin';
  $('storeYes').hidden = ending;
  $('storeNo').textContent = ending ? 'Close' : storeAsk ? 'Cancel' : 'Untick all';
}

// Called with every look at the state, so it only draws what changed.
function renderStorage() {
  if (!store) { $('storeBar').hidden = true; return; }
  if (storeDrawn !== storeTurn) { storeDrawn = storeTurn; callThings(); drawSpace(); }
  const shape = JSON.stringify([storeTurn, [...storeShown], storeShop, storeOrder]), ticks = shape + [...storeTicked];
  if (shape !== storeShape) { storeShape = shape; drawLists(); }
  if (ticks !== storeTicks) { storeTicks = ticks; drawTicks(); }
  drawStoreBar();
}

$('storeLook').onclick = () => { storeTicked.clear(); storeShown.clear(); storeAsk = ''; askStore('/api/storage/look', {}); };
$('binEmpty').onclick = () => { storeAsk = 'empty'; $('storeBar').dataset.back = 'binEmpty'; render(); $('storeNo').focus(); };
// The button goes away with its line, so the keyboard goes to where it looks again.
$('keptForget').onclick = async () => { $('storeLook').focus({ preventScroll: true }); await askStore('/api/storage/forget', {}); askStore('/api/storage/look', {}); };
$('storeWindows').onclick = () => askStore('/api/storage/windows', {});
$('storeNo').onclick = () => {
  if (storeAsk) storeAsk = ''; else storeTicked.clear();
  render();
  if (byKey) document.activeElement?.scrollIntoView({ block: 'nearest' }); // the keyboard is back where it came from
};
$('storeYes').onclick = async (e) => {
  if (e.detail > 1) return; // the second half of a double click does not answer the question that the first half asked
  if (!storeAsk) { storeAsk = 'bin'; render(); return; }
  const emptying = storeAsk === 'empty';
  [storeAsk, storeDoing] = ['told', emptying ? 'emptying' : 'moving'];
  $('storeBar').dataset.back = 'storeLook'; // what was ticked is gone by then
  render();
  $('storeNo').focus();
  const wrong = await (emptying ? askStore('/api/storage/empty', {}) : askStore('/api/storage/bin', { ids: [...storeTicked] }));
  storeDoing = '';
  if (wrong && storeAsk) [storeAsk, storeWrong] = ['wrong', wrong];
  render();
};
