// The card for keyboards and mice KB.Setup cannot use yet: download a file for them, learn one, or ask for one.
// Also the learn helper's steps, and mapping the keys by pressing the one that lights up.
const LEARN_STEPS = {
  lights: [['red', 'Red'], ['green', 'Green'], ['blue', 'Blue'], ['white', 'White']],
  dpi: [['lowest', 'the lowest DPI it allows'], ['highest', 'the highest DPI it allows'], ['between', 'a DPI in between, such as 1600']],
};
let others = null;      // what KB.Setup answered
let othersShape = '';   // what the card was last built from
let othersTimer = 0;
let removedFile = null;  // the file taken away last, which Undo brings back for a few seconds
let removedTimer = 0;
let needsUsbpcap = false; // "Learn it" was pressed, and the free program it takes is not here yet

const learning = () => others && !['idle', 'saved', 'mapped'].includes(others.learn.phase);

async function askOthers(body) {
  let done = true;
  try {
    others = await api('/api/devices', body);
    say('othersError', '');
  } catch (e) { say('othersError', e); done = false; }
  drawOthers();
  return done;
}

function drawOthers() {
  if (!others) return;
  const { unknown, files } = others;
  const learn = needsUsbpcap && others.learn.phase === 'idle' && !others.learn.usbpcap ? { phase: 'needs' } : others.learn;
  const shape = JSON.stringify([others, removedFile?.id, learn.phase]);
  if (shape === othersShape) return;
  othersShape = shape;
  // The card is always there, so that it can be found before anything is missing.
  $('othersNote').textContent = unknown.some((u) => !u.known) ? 'KB.Setup cannot use these yet. Get support if someone has made it, or let KB.Setup learn it from the maker’s own program.'
    : unknown.length ? 'KB.Setup can light this one already. If it stays dark, let KB.Setup learn it from the maker’s own program.'
    : 'Nothing to add now. A keyboard or mouse with lights of its own that KB.Setup does not know comes up here when you connect it.';
  $('othersNote').hidden = $('notHere').hidden = learn.phase !== 'idle';
  const list = $('others');
  list.replaceChildren();
  if (removedFile && learn.phase === 'idle') {
    const back = removedFile;
    list.append(el('div', { className: 'row undo', role: 'status' }, el('div', { className: 'name' }, `Removed the file for ${back.name}.`),
      el('button', { type: 'button', className: 'small', textContent: 'Undo', onclick: () => { removedFile = null; clearTimeout(removedTimer); askOthers({ do: 'restore', id: back.id }); } })));
  }
  const button = (text, body, main) => el('button', { type: 'button', className: `small${main ? ' main' : ''}`, textContent: text, onclick: () => askOthers(body) });
  if (learn.phase !== 'idle') { list.append(drawLearn(learn)); return; }
  for (const u of unknown) {
    const ids = { vid: u.vid, pid: u.pid, name: u.name };
    const learnButtons = !learn.usbpcap ? [el('button', { type: 'button', className: 'small', textContent: 'Learn it', onclick: () => needUsbpcap() })]
      : u.kind === 'mouse' ? [button('Learn lights', { do: 'start', what: 'lights' }), button('Learn DPI', { do: 'start', what: 'dpi' })]
        : [button('Learn it', { do: 'start', what: 'lights', ...(u.known && { vid: u.vid, pid: u.pid }) })];
    list.append(el('div', { className: 'row' }, icon(u.kind), el('div', { className: 'name' }, `${u.maker && !u.name.startsWith(u.maker) ? `${u.maker} ` : ''}${u.name}`,
      el('small', { textContent: u.known ? `Only if it stays dark · ${u.vid}:${u.pid}` : u.offer ? 'Support is ready to download' : `No support yet · ${u.vid}:${u.pid}` })),
    ...(u.offer ? [button('Get support', { do: 'get', ...ids }, !u.known)] : [...learnButtons, button('Ask for it', { do: 'ask', ...ids })])));
  }
  for (const f of files) {
    const what = [f.lights > 1 ? `${f.lights} lights` : f.lights ? 'Light' : '', f.dpi ? 'DPI' : '', f.lights > 1 && f.kind === 'keyboard' ? `${f.mapped} keys placed` : ''].filter(Boolean).join(', ');
    const about = [what, f.checked ? '' : f.own ? 'Made on this PC' : 'Not checked by the maker of KB.Setup', f.stored ? 'Keeps colours in its own memory, so it only gets calm colours' : '', f.here ? '' : 'Not connected'].filter(Boolean).join(' · ');
    const actions = [];
    if (f.here && f.lights > 1 && f.kind === 'keyboard') actions.push(button('Place keys', { do: 'map', id: f.id }));
    if (f.here && f.kind === 'mouse' && !f.dpi && learn.usbpcap) actions.push(button('Learn DPI', { do: 'start', what: 'dpi' }));
    actions.push(el('button', { type: 'button', className: 'small', textContent: 'Remove', aria: { label: `Remove the file for ${f.name}` },
      onclick: async () => {
        if (!await askOthers({ do: 'remove', id: f.id })) return;
        removedFile = { id: f.id, name: f.name };
        clearTimeout(removedTimer);
        removedTimer = setTimeout(() => { removedFile = null; othersShape = ''; drawOthers(); }, 10000);
        drawOthers();
      } }));
    list.append(el('div', { className: 'row' }, icon(f.kind === 'light' ? 'bulb' : f.kind), el('div', { className: 'name' }, f.name, el('small', { textContent: about })), ...actions));
  }
  for (const b of others.bad || []) list.append(el('p', { className: 'error' }, `This file is not used. ${b}`));
  if (files.length) list.append(el('p', { className: 'note' }, 'To share a file you made, send it with "Ask for it" on GitHub. ', el('button', { type: 'button', className: 'link', textContent: 'Open the folder', onclick: () => askOthers({ do: 'folder' }) })));
}

function needUsbpcap(needs = true) {
  needsUsbpcap = needs;
  drawOthers();
}

// One step of the helper: what to do, and the buttons for it.
function drawLearn(learn) {
  const box = el('div', { className: 'learn', role: 'status' });
  const line = (text) => el('p', { textContent: text });
  const go = (text, body, main = true) => el('button', { type: 'button', className: `small${main ? ' main' : ''}`, textContent: text, onclick: () => askOthers(body) });
  const cancel = go('Cancel', { do: 'stop' }, false);
  const buttons = (...b) => el('div', { className: 'buttons' }, ...b);
  const steps = LEARN_STEPS[learn.what] || LEARN_STEPS.lights;
  const care = el('p', { className: 'note', textContent: 'Do not type passwords until the last step is done: the recording also holds what is typed on USB keyboards, and what cameras and microphones on USB send. It stops after ten minutes, and is deleted as soon as it has been read.' });
  switch (learn.phase) {
    case 'needs':
      box.append(line('The helper needs USBPcap: a free program that lets KB.Setup see what the maker\'s own program sends to the device. Install it, restart the PC, then press Learn again.'),
        buttons(go('Get USBPcap', { do: 'usbpcap' }), el('button', { type: 'button', className: 'small', textContent: 'Back', onclick: () => needUsbpcap(false) })));
      break;
    case 'starting':
      box.append(line('Windows asks for permission to record what goes to and from your USB devices. Choose Yes.'), care, buttons(cancel));
      break;
    case 'step': {
      const [, words] = steps[learn.step] || steps[0];
      const lights = learn.what !== 'dpi';
      const input = el('input', { type: 'number', className: 'text', min: 50, max: 100000, step: 50, placeholder: 'DPI', ariaLabel: 'The DPI you set' });
      const done = el('button', { type: 'button', className: 'small main', textContent: 'Done', onclick: () => askOthers({ do: 'done', dpi: lights ? undefined : +input.value }) });
      if (!lights) input.onkeydown = (e) => { if (e.key === 'Enter') done.click(); };
      box.append(el('p', { className: 'stepcount', textContent: `Step ${learn.step + 1} of ${learn.steps}` }),
        line(lights ? `Open the program from the device's maker and make the whole device ${words.toLowerCase()}. If it has a mode where you colour each key yourself, use that one: then each light can be set on its own. Set it once, without dragging.`
          : `In the program from the mouse's maker, set ${words}. Then type it here.`),
        buttons(...(lights ? [] : [input]), done, cancel), care);
      if (!lights) setTimeout(() => input.focus());
      break;
    }
    case 'working': case 'trying':
      box.append(line('Looking at what the program sent…'));
      break;
    case 'close':
      box.append(line('Now close the maker\'s program completely, also from the corner of the taskbar, so it does not change the device back.'), buttons(go('Next', { do: 'closed' }), cancel));
      break;
    case 'try':
      box.append(line(learn.what === 'dpi' ? 'KB.Setup set the lowest DPI. Move the mouse: is the pointer much slower now?' : 'KB.Setup sent purple. Is the device purple now?'),
        buttons(go('Yes', { do: 'answer', yes: true }), go('No', { do: 'answer', yes: false }, false)));
      break;
    case 'stored':
      box.append(line('Unplug it and plug it back in, with the maker\'s program still closed. Is it still purple?'),
        el('p', { className: 'note', textContent: 'If it is, it keeps each colour in its own memory, which wears out with many changes. Then it only gets calm colours, never moving effects.' }),
        buttons(go('Yes, still purple', { do: 'answer', yes: true }), go('No', { do: 'answer', yes: false }, false)));
      break;
    case 'ready': {
      const name = el('input', { type: 'text', className: 'text', value: learn.name || '', maxLength: 60, ariaLabel: 'Name' });
      box.append(line(learn.what === 'dpi' ? 'It works. What should the mouse be called?' : `It works, with ${learn.lights === 1 ? 'one light' : `${learn.lights} lights`}. What should it be called?`),
        buttons(name, el('button', { type: 'button', className: 'small main', textContent: 'Save', onclick: () => askOthers({ do: 'save', name: name.value }) }), cancel));
      break;
    }
    case 'mapping':
      box.append(el('p', { className: 'stepcount', textContent: `Light ${learn.slot + 1} of ${learn.lights}` }),
        line('Press the key that is lit up on the keyboard.'),
        buttons(go('Nothing is lit', { do: 'key', code: 'none' }, false), go('It is no key', { do: 'key', code: 'light' }, false), go('Finish', { do: 'finish' }, false)),
        el('p', { className: 'note', textContent: 'Fn has no name of its own: choose Nothing is lit for it. Mapping can be stopped and done again later.' }));
      break;
    case 'failed':
      box.append(el('p', { className: 'error', textContent: sentence(learn.why || 'It did not work') }), buttons(go('Back', { do: 'stop' })));
      break;
    default: box.append(buttons(cancel));
  }
  return box;
}

// While keys are placed, a key press says which light is lit. Nothing else on the page reacts to it.
addEventListener('keydown', (e) => {
  if (others?.learn.phase !== 'mapping' || e.repeat || !e.code) return;
  e.preventDefault();
  e.stopImmediatePropagation();
  askOthers({ do: 'key', code: e.code });
}, true);
addEventListener('keyup', (e) => { // Windows gives only this for Print Screen
  if (others?.learn.phase !== 'mapping' || e.code !== 'PrintScreen') return;
  e.preventDefault();
  askOthers({ do: 'key', code: e.code });
}, true);

$('askAny').onclick = () => askOthers({ do: 'ask', name: '', vid: '', pid: '' });

async function pollOthers() {
  clearTimeout(othersTimer);
  if (typeof stopped !== 'undefined' && stopped) return;
  if (data && (tab === 'setup' || learning()) && !document.hidden) {
    try { others = await api('/api/devices'); drawOthers(); } catch { /* the page already says when KB.Setup is not running */ }
  }
  othersTimer = setTimeout(pollOthers, learning() ? 700 : 4000);
}
pollOthers();
