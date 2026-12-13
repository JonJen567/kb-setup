// Ready-made scenes. Saved scenes have the same shape plus `devices` and `hue`,
// the lights that had settings of their own.
(function (root) {
  const scene = (id, name, effect, brightness, speed, palette, color = palette[0]) => (
    { id, name, look: { effect, brightness, speed, palette, color } });
  const BUILT_IN = [
    scene('sunset', 'Sunset', 'blend', 80, 25, ['#ff5a1f', '#ff2d6b', '#8a2bff']),
    scene('ocean', 'Ocean', 'blend', 75, 25, ['#003cff', '#00b7ff', '#00ffc8']),
    scene('forest', 'Forest', 'blend', 70, 20, ['#0fae3a', '#9be01f', '#00a07a']),
    scene('aurora', 'Aurora', 'blend', 85, 50, ['#00ff8a', '#00c2ff', '#9b2bff']),
    scene('campfire', 'Campfire', 'candle', 70, 40, ['#ff7a1a', '#ff4a0a', '#ffb04a']),
    scene('movie', 'Movie night', 'movie', 60, 40, ['#ff6a1a', '#5a1a00', '#ff6a1a']),
    scene('focus', 'Focus', 'static', 100, 40, ['#fff4ea', '#dfeaff', '#fff4ea']),
    scene('party', 'Party', 'music', 100, 80, ['#ff1a5e', '#ffb800', '#00d5ff', '#8a2bff']),
  ];
  if (typeof module !== 'undefined') module.exports = { BUILT_IN }; else root.Scenes = { BUILT_IN };
})(this);
