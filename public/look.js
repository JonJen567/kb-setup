// How the page looks and where its cards are. Everything chosen here is kept in data.view, and only what differs from the
// standard: { theme, accent, corners, size, menu, start, away: [pages], cards: { 'lights.left': [cards] }, hidden: [cards], columns: { page } }.
const LIGHT_THEMES = ['Pearl', 'Frost', 'Sand', 'Sakura', 'Mint', 'Lavender'];
const THEMES = ['Midnight', 'Black', 'Graphite', 'Ocean', 'Forest', 'Plum', 'Ember', 'Synthwave', 'Neon', 'Aurora', 'Sunset', 'Galaxy', 'Matrix', 'Crimson', 'Royal', 'Arctic', 'Coffee', 'Onyx', ...LIGHT_THEMES];
// The accent of a theme that has one of its own. The others follow the lights.
const OWN_ACCENTS = { Synthwave: '#ff5fc4', Neon: '#19e6ff', Aurora: '#5cf2b8', Sunset: '#ffa45c', Galaxy: '#a99cff', Matrix: '#3dff7a', Crimson: '#ff6b7a', Royal: '#f3c75a', Arctic: '#8fd0ea', Coffee: '#e6b98a', Onyx: '#5c9dff', Pearl: '#1f5fc7', Sakura: '#b82c62', Mint: '#0f7a52', Lavender: '#6a45c9' };
const ACCENTS = [['Orange', '#ff9f0a'], ['Yellow', '#ffd60a'], ['Green', '#30d158'], ['Cyan', '#64d2ff'], ['Blue', '#4098ff'], ['Purple', '#bf7bff'], ['Pink', '#ff5c8a'], ['Red', '#ff5a50'], ['White', '#ffffff']];
const LOOK_CHOICES = {
  corners: [['', 'Round'], ['soft', 'Soft'], ['square', 'Square']],
  size: [['', 'Normal'], ['large', 'Large'], ['larger', 'Extra large']],
  menu: [['', 'Left'], ['right', 'Right'], ['top', 'Top']],
};
const COLUMNS = [['', 'Wide left'], ['equal', 'Equal'], ['right', 'Wide right'], ['one', 'One column']];
const ZONES = [['top', 'Across the page'], ['left', 'Left column'], ['right', 'Right column']];

const items = {};         // every card by its id, in its frame
const homes = [];         // [id, page, zone] in the standard order
let placed = '';          // what the cards were last placed by
let arranging = null;     // what it was before, while the cards are being arranged
let viewBusy = 0;         // changes on their way
let held = null;          // the card being dragged

const pageOf = (node) => node.closest('[data-in]')?.dataset.in;
const pageNode = (name) => document.querySelector(`[data-in="${name}"]`);
const pageName = (name) => document.querySelector(`[data-tab="${name}"] span`).textContent;
const allPages = () => [...document.querySelectorAll('[data-tab]')].map((b) => b.dataset.tab);
const cardName = (id) => items[id].dataset.name;
const present = (item) => !item.classList.contains('off') && !item.firstElementChild.hidden;
// Whether one of these cards can be seen right now.
const shows = (...ids) => ids.some((id) => items[id] && present(items[id]) && pageOf(items[id]) === tab);

/* ---- Cards ---- */

// Puts a card in a frame that can be moved. `page` and `zone` are where it is as standard.
function frameCard(node, id, name, page, zone) {
  const item = el('div', { className: 'item', data: { item: id, name } });
  if (node.isConnected) node.replaceWith(item);
  item.append(node);
  items[id] = item;
  homes.push([id, page, zone]);
  return item;
}
document.querySelectorAll('[data-card]').forEach((node) => frameCard(node, node.dataset.card, node.dataset.name, pageOf(node), node.closest('.zone').dataset.zone));

// A card that comes and goes with its device.
function bringCard(node, id, name, page, zone) {
  if (!items[id]) frameCard(node, id, name, page, zone);
  items[id].dataset.name = name;
}
function dropCard(id) {
  items[id]?.remove();
  delete items[id];
  homes.splice(0, homes.length, ...homes.filter(([other]) => other !== id));
}

function placeCards() {
  const { cards: wanted = {}, hidden = [] } = data.view;
  const now = JSON.stringify([wanted, hidden, Object.keys(items)]);
  if (now === placed) return;
  placed = now;
  const zones = [...document.querySelectorAll('.zone')].map((node) => ({ node, key: `${pageOf(node)}.${node.dataset.zone}`, ids: [] }));
  const put = new Set();
  for (const zone of zones) for (const id of wanted[zone.key] || []) if (items[id] && !put.has(id)) { zone.ids.push(id); put.add(id); }
  // The rest, such as one that came with an update, goes after the card it follows as standard.
  homes.forEach(([id, page, zone], i) => {
    if (put.has(id)) return;
    const { ids } = zones.find((z) => z.key === `${page}.${zone}`);
    const before = homes.slice(0, i).reverse().find(([other, p, z]) => p === page && z === zone && ids.includes(other));
    ids.splice(before ? ids.indexOf(before[0]) + 1 : 0, 0, id);
    put.add(id);
  });
  for (const { node, ids } of zones) ids.forEach((id, i) => { if (node.children[i] !== items[id]) node.insertBefore(items[id], node.children[i] || null); });
  for (const [id, item] of Object.entries(items)) item.classList.toggle('off', hidden.includes(id));
}

// Pages without anything on them stay out of the menu, and empty columns leave their room to the other one.
function tidyPages() {
  for (const name of allPages()) {
    const page = pageNode(name);
    const full = {};
    for (const zone of page.querySelectorAll('.zone')) {
      full[zone.dataset.zone] = [...zone.children].some(present);
      zone.hidden = !arranging && !full[zone.dataset.zone];
      zone.classList.toggle('bare', !full[zone.dataset.zone]);
    }
    page.dataset.columns = arranging || (full.left && full.right) ? data.view.columns?.[name] || 'left' : 'one';
    const has = full.top || full.left || full.right;
    const button = document.querySelector(`[data-tab="${name}"]`);
    button.hidden = name !== 'setup' && (arranging ? !has && name !== 'own' && name !== 'lights' : !has || !!data.view.away?.includes(name));
  }
  if (document.querySelector(`[data-tab="${tab}"]`).hidden) tab = document.querySelector('[data-tab]:not([hidden])').dataset.tab;
}

/* ---- Saving ---- */

async function changeView(patch) {
  const next = { ...data.view, ...patch };
  for (const [k, v] of Object.entries(next)) if (v === '' || v == null || (typeof v === 'object' && !Object.keys(v).length)) delete next[k];
  data.view = next;
  render();
  if (arranging) return; // sent when it is done
  viewBusy += 1;
  try { await api('/api/view', next); banner(''); } catch (e) { banner(`Change not applied: ${e.message}`); } finally { viewBusy -= 1; }
}

// Where the cards are on the page now, with those of devices that are away kept where they were.
function readCards() {
  const cards = {};
  for (const zone of document.querySelectorAll('.zone')) {
    const key = `${pageOf(zone)}.${zone.dataset.zone}`;
    const away = (data.view.cards?.[key] || []).filter((id) => !items[id]);
    cards[key] = [...[...zone.children].map((i) => i.dataset.item), ...away];
  }
  return cards;
}

/* ---- Look ---- */

function dress() {
  const { theme, accent, corners = '', size = '', menu = '' } = data.view;
  const look = { theme: THEMES.includes(theme) ? theme : THEMES[0], corners, size, menu };
  const root = document.documentElement;
  for (const [k, v] of Object.entries(look)) if (root.dataset[k] !== v) root.dataset[k] = v;
  const kept = JSON.stringify(look);
  if (localStorage.look !== kept) localStorage.look = kept; // so that the page opens in it
  return accent ? ACCENTS.find(([name]) => name === accent)?.[1] : OWN_ACCENTS[look.theme];
}
const lightPage = () => LIGHT_THEMES.includes(data.view.theme);

function chooser(id, list, now, pick) {
  if (!$(id).children.length) $(id).append(...list.map(([value, textContent]) => el('button', { type: 'button', textContent, data: { value }, onclick: () => pick(value) })));
  for (const b of $(id).children) b.setAttribute('aria-pressed', b.dataset.value === now);
}

function renderLook() {
  const { view } = data;
  if (!$('themes').children.length) {
    $('themes').append(...THEMES.map((name) => el('button', { type: 'button', data: { pick: name }, onclick: () => changeView({ theme: name === THEMES[0] ? '' : name }) },
      el('span', { className: 'sample', data: { theme: name }, aria: { hidden: true } }, el('i'), el('i'), el('i')), name)));
    $('accents').append(...[['', ''], ['Lights', ''], ...ACCENTS].map(([name, color]) => {
      const says = { '': 'The theme’s own', Lights: 'Follows your lights' }[name] || name;
      const b = el('button', { type: 'button', className: `swatch ${{ '': 'own', Lights: 'rainbow' }[name] || ''}`, title: says, aria: { label: says }, data: { accent: name }, onclick: () => changeView({ accent: name }) });
      if (color) b.style.background = color;
      return b;
    }));
  }
  for (const b of $('themes').children) b.setAttribute('aria-pressed', b.dataset.pick === document.documentElement.dataset.theme);
  const own = OWN_ACCENTS[document.documentElement.dataset.theme];
  $('accents').firstElementChild.hidden = !own;
  for (const b of $('accents').children) b.setAttribute('aria-pressed', b.dataset.accent === (view.accent || (own ? '' : 'Lights')));
  for (const [key, list] of Object.entries(LOOK_CHOICES)) chooser(key, list, view[key] || '', (value) => changeView({ [key]: value }));

  // Every page that has something on it can be left out of the menu, except this way back.
  const pages = allPages().filter((name) => name !== 'setup' && [...pageNode(name).querySelectorAll('.item')].some(present));
  const named = JSON.stringify([pages.map((name) => [name, pageName(name)]), view.away, view.start]);
  if ($('pages').dataset.shape === named) return;
  $('pages').dataset.shape = named;
  const focused = document.activeElement?.id;
  $('pages').replaceChildren(...pages.map((name) => el('label', {}, el('input', { type: 'checkbox', id: `page-${name}`, checked: !view.away?.includes(name),
    onchange: (e) => changeView({ away: [...(view.away || []).filter((p) => p !== name), ...(e.target.checked ? [] : [name])] }) }), el('span', {}, pageName(name)))));
  $('start').replaceChildren(...[...pages.filter((name) => !view.away?.includes(name)), 'setup'].map((name) => el('option', { value: name, textContent: pageName(name) })));
  $('start').value = view.start || 'lights';
  if (focused && focused !== document.activeElement?.id) $(focused)?.focus();
}
$('start').onchange = (e) => changeView({ start: e.target.value === 'lights' ? '' : e.target.value });

/* ---- Arranging ---- */

function arrange(on) {
  if (on) arranging = JSON.stringify(data.view);
  document.body.classList.toggle('arranging', on);
  for (const [id, item] of Object.entries(items)) { if (on) addTools(id, item); else { item.querySelector(':scope > .tools')?.remove(); item.firstElementChild.inert = false; } }
  $('arrangeBar').hidden = !on;
}
function startArranging() { if (!data || arranging) return; arrange(true); render(); $('arrangeDone').focus(); }
function stopArranging(keep) {
  const before = JSON.parse(arranging);
  arranging = null;
  arrange(false);
  if (keep) changeView({}); else { data.view = before; render(); }
  $('arrange').focus();
}

function addTools(id, item) {
  item.firstElementChild.inert = true;
  if (item.querySelector(':scope > .tools')) return;
  const name = cardName(id);
  const button = (symbol, label, onclick) => el('button', { type: 'button', title: label, aria: { label: `${label}: ${name}` }, onclick }, icon(symbol));
  const to = el('select', { className: 'text', title: 'Move to', aria: { label: `Move ${name} to` }, onchange: () => { const [page, zone] = to.value.split('.'); moveCard(id, page, zone); } });
  item.append(el('div', { className: 'tools' }, el('span', { className: 'grip' }, icon('grip'), name),
    button('up', 'Move up', () => stepCard(id, -1)), button('down', 'Move down', () => stepCard(id, 1)), to,
    el('button', { type: 'button', textContent: 'Hide', aria: { label: `Hide ${name}` }, onclick: () => hideCard(id) })));
}

function renderArranging() {
  if (!arranging) return;
  for (const [id, item] of Object.entries(items)) {
    addTools(id, item);
    const to = item.querySelector(':scope > .tools select');
    const page = pageOf(item);
    const list = [...ZONES.map(([zone, name]) => [`${page}.${zone}`, name]), ...allPages().filter((p) => p !== page && !document.querySelector(`[data-tab="${p}"]`).hidden).map((p) => [`${p}.`, `${pageName(p)} page`])];
    const shape = JSON.stringify(list);
    if (to.dataset.shape !== shape) { to.dataset.shape = shape; to.replaceChildren(...options(list)); }
    to.value = `${page}.${item.parentElement.dataset.zone}`;
  }
  $('columns').hidden = !pageNode(tab).querySelector('[data-zone=left]');
  chooser('columns', COLUMNS, data.view.columns?.[tab] || '', (value) => { const { [tab]: _, ...rest } = data.view.columns || {}; changeView({ columns: value ? { ...rest, [tab]: value } : rest }); });
  const away = (data.view.hidden || []).filter((id) => items[id]);
  const shape = JSON.stringify(away.map(cardName));
  if ($('hiddenCards').dataset.shape !== shape) {
    $('hiddenCards').dataset.shape = shape;
    $('hiddenCards').replaceChildren(...(away.length ? [el('span', { className: 'note' }, 'Hidden:'), ...away.map((id) => el('button', { type: 'button', className: 'small', title: 'Show it on this page', textContent: cardName(id),
      onclick: () => showCard(id) }, icon('plus')))] : [el('span', { className: 'note' }, 'No card is hidden.')]));
  }
}

// Moves what changed place there smoothly.
function moving(change) {
  const seen = Object.values(items).filter((i) => i.offsetParent);
  const from = seen.map((i) => i.getBoundingClientRect());
  change();
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  seen.forEach((i, n) => {
    if (!i.offsetParent) return;
    const to = i.getBoundingClientRect();
    const [dx, dy] = [from[n].left - to.left, from[n].top - to.top];
    if (dx || dy) i.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: 'none' }], { duration: 350, easing: 'cubic-bezier(.32, .72, 0, 1)' });
  });
}
const tell = (text) => { $('arrangeSaid').textContent = text; };

// Puts a card in a column, in front of another card or at the end. Without a column it goes where that page has its main one.
function moveCard(id, page, zone, before = null) {
  const focus = items[id].contains(document.activeElement) ? document.activeElement : null;
  const own = homes.find(([other]) => other === id);
  const place = zone || (own[1] === page ? own[2] : page === 'air' ? 'top' : 'left');
  moving(() => {
    pageNode(page).querySelector(`[data-zone="${place}"]`).insertBefore(items[id], before);
    changeView({ cards: readCards() });
  });
  if (page === tab) focus?.focus();
  tell(page === tab ? `${cardName(id)} moved` : `${cardName(id)} is now on the page ${pageName(page)}`);
}
function stepCard(id, by) {
  const there = [...items[id].parentElement.children].filter(present);
  const at = there.indexOf(items[id]) + by;
  if (at >= 0 && at < there.length) moveCard(id, pageOf(items[id]), items[id].parentElement.dataset.zone, by < 0 ? there[at] : there[at].nextSibling);
}
function hideCard(id) {
  moving(() => changeView({ hidden: [...(data.view.hidden || []), id], cards: readCards() }));
  tell(`${cardName(id)} is hidden`);
  $('arrangeDone').focus();
}
function showCard(id) {
  data.view.hidden = data.view.hidden.filter((other) => other !== id);
  const page = pageOf(items[id]);
  if (page === tab) moving(() => changeView({})); else moveCard(id, tab);
  items[id].scrollIntoView({ block: 'nearest', behavior: 'smooth' });
}

/* ---- Dragging ---- */

function aim(x, y) {
  const under = document.elementFromPoint(x, y);
  const button = under?.closest('[data-tab]');
  document.querySelectorAll('.aim').forEach((b) => { if (b !== button) b.classList.remove('aim'); });
  $('dropLine').hidden = true;
  held.to = null;
  if (button) {
    if (button.dataset.tab !== pageOf(items[held.id])) { button.classList.add('aim'); held.to = { page: button.dataset.tab }; }
    return;
  }
  if (under?.closest('.bar, .side')) return;
  const away = (r) => Math.hypot(Math.max(r.left - x, 0, x - r.right), Math.max(r.top - y, 0, y - r.bottom));
  const near = (nodes) => nodes.map((node) => ({ node, r: node.getBoundingClientRect() })).sort((a, b) => away(a.r) - away(b.r))[0];
  const zone = near([...pageNode(tab).querySelectorAll('.zone')]);
  const there = [...zone.node.children].filter((i) => present(i) && i !== items[held.id]);
  held.to = { page: tab, zone: zone.node.dataset.zone, before: null };
  let line = [zone.r.left, zone.r.top + 4, zone.r.width, 4];
  if (there.length) {
    const { node, r } = near(there);
    const beside = getComputedStyle(zone.node).gridTemplateColumns.split(' ').length > 1;
    const first = beside ? x < r.left + r.width / 2 : y < r.top + r.height / 2;
    held.to.before = first ? node : node.nextSibling;
    line = beside ? [(first ? r.left - 12 : r.right + 8), r.top, 4, r.height] : [r.left, first ? r.top - 12 : r.bottom + 8, r.width, 4];
  }
  const s = $('dropLine').style;
  [s.left, s.top, s.width, s.height] = line.map((n) => `${n}px`);
  $('dropLine').hidden = false;
}
function follow(e) {
  if (!held) return;
  if (!held.moved && Math.hypot(e.clientX - held.x, e.clientY - held.y) < 6) return;
  if (!held.moved) {
    held.moved = true;
    items[held.id].classList.add('lifted');
    $('dragName').textContent = cardName(held.id);
    $('dragName').hidden = false;
    held.scroll = setInterval(() => {
      const edge = 90;
      const by = held.y < edge ? held.y - edge : held.y > innerHeight - edge ? held.y - innerHeight + edge : 0;
      if (by) { scrollBy(0, by / 4); aim(held.x, held.y); }
    }, 16);
  }
  [held.x, held.y] = [e.clientX, e.clientY];
  $('dragName').style.transform = `translate(${e.clientX + 14}px, ${e.clientY + 10}px)`;
  aim(e.clientX, e.clientY);
}
function letGo(put) {
  if (!held) return;
  const { id, to, moved, scroll } = held;
  clearInterval(scroll);
  held = null;
  items[id]?.classList.remove('lifted');
  $('dragName').hidden = $('dropLine').hidden = true;
  document.querySelectorAll('.aim').forEach((b) => b.classList.remove('aim'));
  if (put && moved && to && to.before !== items[id]) moveCard(id, to.page, to.zone, to.before);
}
document.body.append(el('div', { className: 'dropline', id: 'dropLine', hidden: true }), el('div', { className: 'dragname', id: 'dragName', hidden: true }));
document.querySelector('main').addEventListener('pointerdown', (e) => {
  const item = arranging && e.button === 0 && !e.target.closest('.tools button, .tools select') && e.target.closest('.item');
  if (!item) return;
  e.preventDefault();
  held = { id: item.dataset.item, x: e.clientX, y: e.clientY };
});
addEventListener('pointermove', follow);
addEventListener('pointerup', () => letGo(true));
addEventListener('pointercancel', () => letGo(false));
addEventListener('keydown', (e) => { if (e.key !== 'Escape' || !arranging) return; if (held) letGo(false); else stopArranging(false); });

$('arrange').onclick = startArranging;
$('arrangeToo').onclick = startArranging;
$('arrangeDone').onclick = () => stopArranging(true);
$('arrangeCancel').onclick = () => stopArranging(false);
$('arrangeReset').onclick = () => { moving(() => changeView({ cards: null, hidden: null, columns: null })); tell('All cards are where they are as standard'); };
