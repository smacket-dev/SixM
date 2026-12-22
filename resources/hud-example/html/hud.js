// SixM example HUD page. Messages from the resource's client script arrive as `message` events; the page
// calls the script back with fetch('https://<resource>/<name>'), as FiveM's NUI pages do.
(() => {
  const resource = typeof GetParentResourceName === 'function' ? GetParentResourceName() : 'hud-example';
  const $ = (id) => document.getElementById(id);
  const hud = $('hud');
  const panel = $('panel');

  const post = (name, data = {}) =>
    fetch(`https://${resource}/${name}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json; charset=UTF-8' },
      body: JSON.stringify(data),
    }).then((r) => (r.ok ? r.json() : Promise.reject(new Error(`${name}: HTTP ${r.status}`))));

  const pct = (v, max) => Math.max(0, Math.min(100, max > 0 ? (v / max) * 100 : 0));

  function applySettings(s) {
    if (!s) return;
    hud.classList.toggle('hidden', s.visible === false);
    hud.classList.toggle('compact', s.compact === true);
    $('visible').checked = s.visible !== false;
    $('compact').checked = s.compact === true;
  }

  function stats(m) {
    $('health').style.width = `${pct(m.health, m.maxHealth)}%`;
    $('health-value').textContent = String(m.health);
    $('armour').style.width = `${pct(m.armour, 100)}%`;
    $('armour-value').textContent = String(m.armour);
    $('clock').textContent = m.clock;
  }

  window.addEventListener('message', (e) => {
    const m = e.data || {};
    if (m.type === 'stats') stats(m);
    else if (m.type === 'panel') {
      panel.hidden = !m.open;
      applySettings(m.settings);
      if (m.open) $('close').focus();
    }
  });

  const change = () => post('settings', { visible: $('visible').checked, compact: $('compact').checked }).then((r) => applySettings(r.settings));
  $('visible').addEventListener('change', change);
  $('compact').addEventListener('change', change);
  $('close').addEventListener('click', () => post('close'));
  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && !panel.hidden) post('close');
  });

  post('ready')
    .then((r) => {
      applySettings(r.settings);
      $('who').textContent = r.name ? `Signed in as ${r.name}` : '';
    })
    .catch(() => {});
})();
