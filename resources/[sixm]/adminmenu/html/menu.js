// SixM admin menu page. It only shows what the server sent and asks the client script, which asks the server:
// buttons the server says this admin may not use are disabled, and the server checks every request again.
(() => {
  const resource = typeof GetParentResourceName === 'function' ? GetParentResourceName() : 'adminmenu';
  const $ = (id) => document.getElementById(id);
  const post = (name, data = {}) =>
    fetch(`https://${resource}/${name}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json; charset=UTF-8' },
      body: JSON.stringify(data),
    }).catch(() => {});

  const state = { rights: {}, players: [], world: {}, me: 0, selected: null, noclip: false, spectating: null, dialog: null };
  const TARGET_ACTIONS = [
    ['spectate', 'Spectate'], ['goto', 'Go to'], ['bring', 'Bring'],
    ['heal', 'Heal'], ['revive', 'Revive'], ['freeze', 'Freeze'],
    ['warn', 'Warn'], ['kick', 'Kick'], ['ban', 'Ban'], ['screenshot', 'Screenshot'],
  ];
  const ASK = { warn: 'Warn', kick: 'Kick', ban: 'Ban', screenshot: 'Screenshot' };

  const el = (tag, props = {}, ...kids) => {
    const e = document.createElement(tag);
    for (const [k, v] of Object.entries(props)) {
      if (k === 'class') e.className = v;
      else if (k === 'text') e.textContent = v;
      else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
      else e.setAttribute(k, v);
    }
    for (const k of kids) if (k) e.append(k);
    return e;
  };

  function status(message, ok) {
    const s = $('status');
    s.textContent = message || '';
    s.className = ok === undefined ? '' : ok ? 'ok' : 'bad';
  }

  function act(action, target, args = {}) {
    post('action', { action, target, args });
  }

  function renderList() {
    const q = $('search').value.trim().toLowerCase();
    const ul = $('players');
    ul.replaceChildren();
    for (const p of state.players) {
      if (q && !String(p.id).startsWith(q) && !p.name.toLowerCase().includes(q)) continue;
      const li = el('li', { role: 'option', onclick: () => { state.selected = p.id; renderList(); renderDetail(); } },
        el('span', { class: 'pid', text: `#${p.id}` }),
        el('span', { class: 'pname', text: p.name }),
        p.dead ? el('span', { class: 'badge dead', text: 'dead' }) : null,
        p.frozen ? el('span', { class: 'badge frozen', text: 'frozen' }) : null,
        p.warnings > 0 ? el('span', { class: 'badge', text: `${p.warnings} warn` }) : null,
        p.id === state.me ? el('span', { class: 'badge', text: 'you' }) : null);
      if (p.id === state.selected) li.classList.add('selected');
      ul.append(li);
    }
  }

  function renderDetail() {
    const d = $('detail');
    const p = state.players.find((x) => x.id === state.selected);
    if (!p) {
      d.replaceChildren(el('p', { class: 'empty', text: state.selected ? 'That player has left.' : 'Pick a player.' }));
      return;
    }
    const pct = (v, max) => `${Math.max(0, Math.min(100, (v / max) * 100))}%`;
    const health = el('div', { class: 'bar' }, el('i', { style: `width:${pct(p.health, 200)}` }));
    const armour = el('div', { class: 'bar armour' }, el('i', { style: `width:${pct(p.armour, 100)}` }));
    const grid = el('div', { class: 'actions' });
    for (const [action, label] of TARGET_ACTIONS) {
      let text = label;
      if (action === 'freeze' && p.frozen) text = 'Unfreeze';
      if (action === 'spectate' && state.spectating === p.id) text = 'Stop spectating';
      const b = el('button', { type: 'button', text, class: ASK[action] ? 'danger' : '' });
      b.disabled = !state.rights[action] || (action === 'spectate' && p.id === state.me);
      b.addEventListener('click', () => {
        if (ASK[action]) return ask(action, p);
        act(action, p.id, action === 'freeze' ? { on: !p.frozen } : {});
      });
      grid.append(b);
    }
    d.replaceChildren(
      el('h2', { text: p.name }),
      el('div', { class: 'meta', text: `#${p.id} · bucket ${p.bucket} · ${p.identifier || 'no identifier'} · ${p.warnings} warnings` }),
      el('div', { text: `Health ${p.health}` }), health,
      el('div', { text: `Armour ${p.armour}` }), armour,
      grid);
  }

  function renderServer() {
    const r = state.rights;
    const noclip = $('noclip');
    noclip.disabled = !r.noclip;
    noclip.textContent = state.noclip ? 'Noclip: on' : 'Noclip: off';
    noclip.classList.toggle('on', state.noclip);
    document.querySelector('[data-self="announce"]').disabled = !r.announce;
    for (const b of document.querySelectorAll('[data-self="time"], [data-self="time-reset"]')) b.disabled = !r.time;
    const chips = $('weathers');
    chips.replaceChildren();
    for (const w of state.world.weathers || []) {
      const b = el('button', { type: 'button', text: w, 'data-weather': w });
      b.classList.toggle('on', state.world.weather === w);
      chips.append(b);
    }
    for (const b of document.querySelectorAll('[data-weather]')) b.disabled = !r.weather;
    if (state.world.time) {
      const [h, m] = state.world.time.split(':');
      $('hour').value = Number(h);
      $('minute').value = Number(m);
    }
  }

  function render() {
    renderList();
    renderDetail();
    renderServer();
  }

  function ask(action, p) {
    state.dialog = { action, target: p.id };
    $('dialog-title').textContent = `${ASK[action]} ${p.name}`;
    $('length-row').hidden = action !== 'ban';
    $('dialog-reason').value = '';
    $('dialog').hidden = false;
    $('dialog-reason').focus();
  }

  $('dialog-form').addEventListener('submit', (e) => {
    e.preventDefault();
    const d = state.dialog;
    if (!d) return;
    act(d.action, d.target, { reason: $('dialog-reason').value, length: $('dialog-length').value });
    state.dialog = null;
    $('dialog').hidden = true;
  });
  $('dialog-cancel').addEventListener('click', () => { state.dialog = null; $('dialog').hidden = true; });

  for (const t of document.querySelectorAll('.tab')) {
    t.addEventListener('click', () => {
      for (const x of document.querySelectorAll('.tab')) x.classList.toggle('active', x === t);
      $('tab-players').hidden = t.dataset.tab !== 'players';
      $('tab-server').hidden = t.dataset.tab !== 'server';
    });
  }

  $('search').addEventListener('input', renderList);
  $('close').addEventListener('click', () => post('close'));
  $('noclip').addEventListener('click', () => act('noclip', 0, { on: !state.noclip }));
  document.querySelector('[data-self="announce"]').addEventListener('click', () => {
    act('announce', 0, { text: $('announce-text').value });
    $('announce-text').value = '';
  });
  document.querySelector('[data-self="time"]').addEventListener('click', () =>
    act('time', 0, { hour: Number($('hour').value), minute: Number($('minute').value) }));
  document.querySelector('[data-self="time-reset"]').addEventListener('click', () => act('time', 0, { reset: true }));
  document.addEventListener('click', (e) => {
    const w = e.target.closest && e.target.closest('[data-weather]');
    if (w && !w.disabled) act('weather', 0, { weather: w.dataset.weather });
  });

  $('warning-ok').addEventListener('click', () => { $('warning').hidden = true; post('ackWarning'); });

  let announceTimer = 0;
  let refreshTimer = 0;

  window.addEventListener('message', (e) => {
    const m = e.data || {};
    switch (m.type) {
      case 'data':
        Object.assign(state, { rights: m.rights || {}, players: m.players || [], world: m.world || {}, me: m.me, noclip: !!m.noclip, spectating: m.spectating || null });
        render();
        status('');
        break;
      case 'show':
        $('menu').hidden = false;
        clearInterval(refreshTimer);
        refreshTimer = setInterval(() => post('refresh'), 3000);
        break;
      case 'hide':
        $('menu').hidden = true;
        $('dialog').hidden = true;
        clearInterval(refreshTimer);
        break;
      case 'players':
        state.players = m.players || [];
        renderList();
        renderDetail();
        break;
      case 'result':
        if (m.players) state.players = m.players;
        if (m.world) state.world = m.world;
        if ('noclip' in m) state.noclip = !!m.noclip;
        if ('spectating' in m) state.spectating = m.spectating || null;
        render();
        status(m.message, !!m.ok);
        break;
      case 'warning':
        $('warning-by').textContent = `From ${m.by}`;
        $('warning-reason').textContent = m.reason;
        $('warning').hidden = false;
        $('warning-ok').focus();
        break;
      case 'announce':
        $('announce-by').textContent = m.by;
        $('announce-body').textContent = m.text;
        $('announce').hidden = false;
        clearTimeout(announceTimer);
        announceTimer = setTimeout(() => { $('announce').hidden = true; }, 10000);
        break;
    }
  });

  window.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return;
    if (!$('warning').hidden) return; // the warning needs its button
    if (!$('dialog').hidden) { $('dialog').hidden = true; state.dialog = null; return; }
    if (!$('menu').hidden) post('close');
  });
})();
