// Passes volumes between YouTube's page and the extension. Connects only once a player is open.
let port = null;
let last = null;
function connect() {
  if (port || !last) return;
  try { port = chrome.runtime.connect(); } catch { return; } // the extension was removed or updated: reload the page
  port.onMessage.addListener((level) => document.dispatchEvent(new CustomEvent('kbsetup-set', { detail: level })));
  port.onDisconnect.addListener(() => { port = null; setTimeout(connect, 2000); });
  port.postMessage(last);
}
document.addEventListener('kbsetup-level', (e) => {
  last = JSON.parse(e.detail);
  if (port) port.postMessage(last); else connect();
});
