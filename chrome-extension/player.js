// Runs in YouTube's page, where the player can be asked to change its volume.
(() => {
  const player = () => {
    const found = document.querySelector(location.pathname.startsWith('/shorts') ? '#shorts-player' : '#movie_player');
    return found?.getVolume && found.querySelector('video')?.src ? found : null;
  };
  let last = '';
  function tell() {
    const p = player();
    const now = p ? JSON.stringify({ level: p.isMuted() ? 0 : Math.round(p.getVolume()), playing: !p.querySelector('video').paused }) : 'null';
    if (now === last) return;
    last = now;
    document.dispatchEvent(new CustomEvent('kbsetup-level', { detail: now }));
  }
  // YouTube updates its own numbers just after the video's.
  for (const name of ['volumechange', 'play', 'pause', 'loadeddata', 'emptied']) document.addEventListener(name, () => setTimeout(tell, 50), true);
  document.addEventListener('kbsetup-set', (e) => {
    const p = player();
    if (!p) return;
    p.setVolume(e.detail);
    if (e.detail > 0 && p.isMuted()) p.unMute();
    last = ''; // always answer, also when nothing changed
    tell();
  });
})();
