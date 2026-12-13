// Talks to KB.Setup on this PC, and only while a YouTube player is open.
const APP = 'http://127.0.0.1:7817/api/youtube';
const program = navigator.userAgent.includes('Edg/') ? 'msedge' : 'chrome';
const players = new Map(); // port to { level, playing }
let running = false;
let seen = 0;

async function post(path, body) {
  const res = await fetch(APP + path, { method: 'POST', body: JSON.stringify(body) });
  if (!res.ok) throw new Error(res.status);
  return res.json();
}

// The volume of the player that is playing, or else of any.
function report() {
  const all = [...players.values()].filter(Boolean);
  const level = (all.find((p) => p.playing) || all[0])?.level ?? null;
  return post('', { level, program }).catch(() => {});
}

async function run() {
  if (running) return;
  running = true;
  let lost = true;
  while (players.size) {
    try {
      const { number, level } = await post('/wait', { seen });
      seen = number;
      if (lost) { lost = false; report(); }
      if (level !== null) for (const port of players.keys()) port.postMessage(level);
    } catch {
      lost = true; // KB.Setup is not running
      seen = 0;
      await new Promise((r) => setTimeout(r, 10000));
    }
  }
  running = false;
}

chrome.runtime.onConnect.addListener((port) => {
  players.set(port, null);
  port.onMessage.addListener((state) => { players.set(port, state); report(); });
  port.onDisconnect.addListener(() => { players.delete(port); report(); });
  run();
});
