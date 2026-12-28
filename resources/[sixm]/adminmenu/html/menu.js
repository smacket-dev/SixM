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

  const state = { rights: {}, players: [], world: {}, me: 0, selected: null, tab: 'players', found: [], requests: [], record: null, noclip: false, spectating: null, dialog: null };
  const TARGET_ACTIONS = [
    ['spectate', 'Spectate'], ['goto', 'Go to'], ['bring', 'Bring'],
    ['heal', 'Heal'], ['revive', 'Revive'], ['freeze', 'Freeze'],
    ['warn', 'Warn'], ['kick', 'Kick'], ['ban', 'Ban'], ['screenshot', 'Screenshot'],
  ];
  const ASK = { note: 'Note on', undo: 'Undo', warn: 'Warn', kick: 'Kick', ban: 'Ban', screenshot: 'Screenshot' };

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
    // The Records page wants what it shows again, after the change.
    const page = state.tab === 'records' ? { page: state.record ? state.record.identifier : '', query: $('find').value.trim() } : {};
    post('action', { action, target, args: { ...args, ...page } });
  }

  const list = (v) => (Array.isArray(v) ? v : []); // an empty Lua table may arrive as {}
  const when = (unix) => new Date(unix * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
  const hours = (s) => (s < 3600 ? `${Math.floor(s / 60)} min` : `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`);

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
    const open = el('button', { type: 'button', text: 'Record', onclick: () => { document.querySelector('[data-tab="records"]').click(); post('show', { player: p.identifier }); } });
    open.disabled = !state.rights.records || !p.identifier;
    grid.append(open);
    d.replaceChildren(
      el('h2', { text: p.name }),
      el('div', { class: 'meta', text: `#${p.id} · bucket ${p.bucket} · ${p.identifier || 'no identifier'} · ${p.warnings} warnings` }),
      el('div', { text: `Health ${p.health}` }), health,
      el('div', { text: `Armour ${p.armour}` }), armour,
      grid);
  }

  // A record of someone who is away has no server ID: they are asked about by identifier.
  function renderFound() {
    const box = $('requests');
    box.hidden = !state.requests.length;
    box.replaceChildren(el('h3', { text: 'Asking to join' }), ...state.requests.map((r) => el('div', { class: 'request' },
      el('span', { class: 'pname', text: r.name, title: r.identifier }), el('code', { text: r.code }),
      el('button', { type: 'button', text: 'Accept', onclick: () => act('allowlist', 0, { code: r.code, accept: true }) }),
      el('button', { type: 'button', class: 'danger', text: 'Refuse', onclick: () => act('allowlist', 0, { code: r.code, accept: false }) }))));
    $('found').replaceChildren(...state.found.map((p) => {
      const li = el('li', { role: 'option', onclick: () => post('show', { player: p.identifier }) },
        el('span', { class: 'pname', text: p.name }),
        p.banned ? el('span', { class: 'badge dead', text: 'banned' }) : null,
        p.warnings > 0 ? el('span', { class: 'badge', text: `${p.warnings} warn` }) : null,
        el('span', { class: p.source ? 'badge frozen' : 'when', text: p.source ? `here #${p.source}` : when(p.lastVisit) }));
      if (state.record && state.record.identifier === p.identifier) li.classList.add('selected');
      return li;
    }));
    if (!state.found.length) $('found').append(el('li', { class: 'empty', text: 'Nobody found.' }));
  }

  function renderRecord() {
    const p = state.record;
    if (!p) return $('record').replaceChildren(el('p', { class: 'empty', text: 'Search for a player, here or away.' }));
    if (p.gone) return $('record').replaceChildren(el('p', { class: 'empty', text: 'There is no record of that player.' }));
    const target = { id: p.source || p.identifier, name: p.name };
    const grid = el('div', { class: 'actions four' });
    for (const [action, label] of [['note', 'Add a note'], ['warn', 'Warn'], ['kick', 'Kick'], ['ban', 'Ban']]) {
      const b = el('button', { type: 'button', text: label, class: action === 'note' ? '' : 'danger', onclick: () => ask(action, target) });
      b.disabled = !state.rights[action] || (action === 'kick' && !p.source);
      grid.append(b);
    }
    const WHAT = { note: 'Note', warn: 'Warning', kick: 'Kick', ban: 'Ban' };
    const history = el('ol', { class: 'history' }, ...[...list(p.actions)].reverse().map((a) => {
      const undo = el('button', { type: 'button', class: 'ghost', text: a.type === 'ban' && a.state !== 'over' ? 'Lift' : 'Undo', onclick: () => ask('undo', { id: 0, name: a.id }) });
      undo.disabled = !state.rights.undo || (a.type === 'ban' && !state.rights.ban);
      return el('li', { class: `${a.type}${a.revoked ? ' revoked' : ''}` },
        el('div', { class: 'what' }, el('b', { text: WHAT[a.type] || a.type }),
          el('span', { class: 'when', text: `${when(a.timestamp)} by ${a.author}${a.state ? ' · ' + a.state : ''}` })),
        a.revoked ? null : undo,
        a.reason ? el('p', { text: a.reason }) : null);
    }));
    $('record').replaceChildren(...[
      el('h2', { text: p.name }),
      el('div', { class: 'meta', text: p.identifier }),
      el('div', { class: 'facts', text: `${p.source ? `Here now, as #${p.source}` : `Last here ${when(p.lastVisit)}`} · first ${when(p.firstVisit)} · ${p.visits} visits · ${hours(p.playTime)} played` }),
      list(p.names).length > 1 ? el('div', { class: 'facts', text: `Names used: ${p.names.join(', ')}` }) : null,
      grid,
      list(p.actions).length ? history : el('p', { class: 'empty', text: 'No notes, warnings, kicks or bans.' }),
    ].filter(Boolean));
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
    document.querySelector('[data-tab="records"]').hidden = !state.rights.records;
  }

  function ask(action, p) {
    state.dialog = { action, target: p.id, name: p.name };
    $('dialog-title').textContent = `${ASK[action]} ${p.name}`;
    $('dialog-label').textContent = action === 'note' ? 'Note (the player doesn\'t see it)' : 'Reason';
    $('reason-row').hidden = action === 'undo';
    $('dialog-reason').maxLength = action === 'note' ? 500 : 200;
    $('dialog-ok').className = action === 'note' ? '' : 'danger';
    $('length-row').hidden = action !== 'ban';
    $('dialog-reason').value = '';
    $('dialog').hidden = false;
    $(action === 'undo' ? 'dialog-ok' : 'dialog-reason').focus();
  }

  $('dialog-form').addEventListener('submit', (e) => {
    e.preventDefault();
    const d = state.dialog;
    if (!d) return;
    act(d.action, d.target, d.action === 'undo' ? { id: d.name } : { reason: $('dialog-reason').value, length: $('dialog-length').value });
    state.dialog = null;
    $('dialog').hidden = true;
  });
  $('dialog-cancel').addEventListener('click', () => { state.dialog = null; $('dialog').hidden = true; });

  for (const t of document.querySelectorAll('.tab')) {
    t.addEventListener('click', () => {
      for (const x of document.querySelectorAll('.tab')) x.classList.toggle('active', x === t);
      state.tab = t.dataset.tab;
      for (const name of ['players', 'records', 'server']) $(`tab-${name}`).hidden = name !== state.tab;
      if (state.tab === 'records') post('find', { query: $('find').value.trim() });
    });
  }

  $('find-form').addEventListener('submit', (e) => { e.preventDefault(); post('find', { query: $('find').value.trim() }); });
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
      case 'records':
        state.found = list(m.players);
        state.requests = list(m.requests);
        if (state.record && !state.record.gone && !state.found.some((p) => p.identifier === state.record.identifier)) state.record = null;
        renderFound();
        renderRecord();
        break;
      case 'record':
        state.record = m.record;
        renderFound();
        renderRecord();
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
    if (!$('dialog').hidden) { $('dialog').hidden = true; state.dialog = null; return; }
    if (!$('menu').hidden) post('close');
  });
})();
