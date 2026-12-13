// The Storage page: what takes space and has not been used for long. Nothing goes away before it is ticked and confirmed here.
const STORE_GROUPS = {
  games: ['Games', 'The shop or Windows uninstalls them, and asks once more. Saved games usually stay.'],
  leftovers: ['Left behind by removed games', 'Steam no longer knows these folders. They can still hold mods or saved games.'],
  downloads: ['Downloads', 'Installers and unpacked archives can nearly always be downloaded again.'],
  large: ['Large files', 'In your own folders, and not used for half a year or more.'],
  temp: ['Temporary files', 'What programs left behind and has not been used for a week.'],
};
const STORE_NOTES = { installer: 'Installer', unpacked: 'Already unpacked', folder: 'Folder', never: 'Never played', workshop: '' };
const STORE_BUSY = { looking: 'Looking… This takes a few seconds.', moving: 'Moving to the Recycle Bin…', emptying: 'Emptying the Recycle Bin…' };
const FIRST = 6; // lines shown of those that are not suggested, before "Show more"

let store = null;         // what KB.Setup found
let storeShape = '';      // what the lists were last built from
let storeAsk = '';        // the question that waits for an answer: 'bin' or 'empty'
let storeTimer = 0;
const storeTicked = new Set();
const storeOpen = new Set(); // the groups that show everything

const bytes = (n) => (n >= 2 ** 40 ? `${(n / 2 ** 40).toFixed(1)} TB` : n >= 2 ** 30 ? `${(n / 2 ** 30).toFixed(n < 100 * 2 ** 30 ? 1 : 0)} GB` : `${Math.max(1, Math.round(n / 2 ** 20))} MB`);
const countOf = (n) => (n === 1 ? '1 thing' : `${n} things`);
function ago(time) {
  const days = Math.floor((Date.now() - time) / 864e5);
  return days < 1 ? 'today' : days === 1 ? 'yesterday' : days < 31 ? `${days} days ago` : new Intl.DateTimeFormat('en-GB', { month: 'long', year: 'numeric' }).format(time);
}

async function askStore(path, body) {
  try {
    store = await api(path, body);
    for (const id of storeTicked) if (!store.things.some((t) => t.id === id)) storeTicked.delete(id);
    say('storeError', store.error);
  } catch (e) { if (store) say('storeError', e); } // the page already says when KB.Setup is not running
  clearTimeout(storeTimer);
  if (store?.busy) storeTimer = setTimeout(() => askStore('/api/storage'), 700);
  render();
}
const seeStorage = () => { if (shows('space', ...Object.keys(STORE_GROUPS))) askStore('/api/storage'); };

function storeRow(t) {
  const game = t.group === 'games';
  const used = t.used ? `${game ? 'Last played' : 'Last used'} ${ago(t.used)}` : t.note === 'never' ? '' : 'Windows does not know when it was played';
  const words = [STORE_NOTES[t.note], t.group === 'temp' ? '' : used, t.group === 'large' || t.group === 'leftovers' ? t.where : ''].filter(Boolean).join('. ');
  const name = el('span', {}, t.name, ...(t.suggested && t.group !== 'temp' ? [' ', el('em', { className: 'tag' }, 'Suggested')] : []));
  const small = [...(words ? [el('small', {}, words)] : []), ...(t.cloud ? [el('small', { className: 'bad' }, 'In OneDrive, so it also disappears from your other devices')] : [])];
  const button = (label, path) => el('button', { type: 'button', className: 'small', textContent: label, aria: { label: `${label}: ${t.name}` }, disabled: !!store.busy, onclick: () => askStore(path, { id: t.id }) });
  const tick = game ? null : el('input', { type: 'checkbox', className: 'pick', id: `store-${t.id}`, checked: storeTicked.has(t.id), disabled: !!store.busy, onchange: () => {
    storeTicked[tick.checked ? 'add' : 'delete'](t.id);
    storeAsk = '';
    render();
  } });
  return el('div', { className: 'row thing' }, ...(tick ? [tick] : []),
    tick ? el('label', { className: 'name', htmlFor: tick.id }, name, ...small) : el('div', { className: 'name' }, name, ...small),
    el('span', { className: 'size' }, bytes(t.size)),
    el('span', { className: 'acts' }, ...(game ? [button('Uninstall', '/api/storage/uninstall')] : []), button('Show', '/api/storage/show'), ...(t.group === 'temp' ? [] : [button('Keep', '/api/storage/keep')])));
}

function buildStore(group) {
  const all = store.things.filter((t) => t.group === group);
  const node = $(`store-${group}`);
  node.hidden = !all.length;
  if (!all.length) return;
  const [title, about] = STORE_GROUPS[group];
  const suggested = all.filter((t) => t.suggested);
  const most = Math.max(FIRST, Math.min(suggested.length, 12));
  const list = storeOpen.has(group) ? all : all.slice(0, most);
  const free = suggested.filter((t) => t.group !== 'games' && !storeTicked.has(t.id));
  node.replaceChildren(
    el('div', { className: 'head' }, el('h2', {}, title), ...(free.length && group !== 'temp' ? [el('button', { type: 'button', className: 'small', id: `storeAll-${group}`, textContent: 'Tick suggested', disabled: !!store.busy,
      onclick: () => { free.forEach((t) => storeTicked.add(t.id)); storeAsk = ''; render(); } })] : [])),
    el('p', { className: 'note' }, about),
    el('div', { className: 'list' }, ...list.map(storeRow)),
    ...(all.length > most ? [el('button', { type: 'button', className: 'small more', id: `storeMore-${group}`, textContent: storeOpen.has(group) ? 'Show fewer' : `Show ${all.length - most} more`,
      onclick: () => { storeOpen[storeOpen.has(group) ? 'delete' : 'add'](group); render(); } })] : []),
  );
}

// Called with every look at the state, so it only rebuilds what changed.
function renderStorage() {
  const bar = $('storeBar');
  if (!store) { bar.hidden = true; return; }
  const { busy, bin, drives, done, at } = store;
  const ticked = store.things.filter((t) => storeTicked.has(t.id));
  const sum = (list) => bytes(list.reduce((n, t) => n + t.size, 0));
  const now = JSON.stringify([store, [...storeTicked], [...storeOpen]]);
  if (now !== storeShape) {
    storeShape = now;
    const focused = document.activeElement?.id;
    $('drives').replaceChildren(...drives.map((d) => {
      const full = (d.total - d.free) / d.total;
      const meter = el('div', { className: `meter drive${full > .9 ? ' full' : ''}` }, el('i'));
      meter.firstChild.style.transform = `scaleX(${full})`;
      return el('div', { className: 'space' }, el('p', {}, el('b', {}, `Drive ${d.name}`), ` ${bytes(d.free)} free of ${bytes(d.total)}`), meter);
    }));
    const suggested = store.things.filter((t) => t.suggested);
    $('storeNote').textContent = busy ? STORE_BUSY[busy] : done ? `${bytes(+done)} is in the Recycle Bin. The space is free once you empty it.`
      : !at ? 'Finds games you stopped playing, old downloads, large files and leftovers. Nothing is deleted until you choose it.'
        : suggested.length ? `Suggested: ${countOf(suggested.length)}, ${sum(suggested)} in all. Nothing is deleted until you choose it.` : 'Nothing here needs to go.';
    $('storeLook').textContent = at ? 'Look again' : 'Look for unused things';
    $('binNote').textContent = bin.count ? `${countOf(bin.count)}, ${bytes(bin.size)}` : 'Empty';
    $('keptRow').hidden = !store.kept;
    $('keptNote').textContent = `${countOf(store.kept)} will not be suggested`;
    Object.keys(STORE_GROUPS).forEach(buildStore);
    if (focused) $(focused)?.focus();
  }
  $('storeLook').disabled = $('binEmpty').disabled = !!busy;
  $('binEmpty').hidden = !bin.count;
  bar.hidden = tab !== 'storage' || !!arranging || !!busy || !(ticked.length || storeAsk === 'empty');
  if (bar.hidden) return;
  const cloud = ticked.some((t) => t.cloud);
  $('storeAsk').textContent = storeAsk === 'empty' ? `Delete ${bytes(bin.size)} in the Recycle Bin for good? This cannot be undone.`
    : storeAsk ? `Move ${countOf(ticked.length)}, ${sum(ticked)}, to the Recycle Bin?${cloud ? ' Files in OneDrive disappear from your other devices too.' : ''}` : `${countOf(ticked.length)} ticked, ${sum(ticked)}`;
  $('storeYes').textContent = storeAsk === 'empty' ? 'Delete for good' : storeAsk ? 'Move' : 'Move to Recycle Bin';
  $('storeNo').textContent = storeAsk ? 'Cancel' : 'Untick all';
}

$('storeLook').onclick = () => { storeTicked.clear(); storeAsk = ''; askStore('/api/storage/look', {}); };
$('binEmpty').onclick = () => { storeAsk = 'empty'; render(); $('storeNo').focus(); };
$('keptForget').onclick = async () => { await askStore('/api/storage/forget', {}); askStore('/api/storage/look', {}); };
$('storeWindows').onclick = () => askStore('/api/storage/windows', {});
$('storeNo').onclick = () => { if (storeAsk) storeAsk = ''; else storeTicked.clear(); render(); };
$('storeYes').onclick = () => {
  if (!storeAsk) { storeAsk = 'bin'; render(); return; }
  const what = storeAsk;
  storeAsk = '';
  if (what === 'empty') askStore('/api/storage/empty', {}); else askStore('/api/storage/bin', { ids: [...storeTicked] });
};
