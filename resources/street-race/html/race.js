// Street race HUD. The client script sends messages; this page only draws them. Names come from players, so every text
// goes in with textContent.
(() => {
  const resource = typeof GetParentResourceName === 'function' ? GetParentResourceName() : 'street-race';
  const $ = (id) => document.getElementById(id);
  const ROWS = 8;

  let words = {};
  let me = 0;
  let clock = null;      // performance.now() at the start while the race runs
  let countdownEnd = 0;
  let goUntil = 0;
  let lobbyEnd = 0;
  let lobby = null;

  const word = (key) => words[key] || key;
  const text = (id, value) => { $(id).textContent = value; };
  const el = (tag, cls, value) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (value !== undefined) e.textContent = value;
    return e;
  };
  // Lua's empty table arrives as an object.
  const list = (v) => (Array.isArray(v) ? v : []);

  function time(ms, digits = 3) {
    if (typeof ms !== 'number') return '-';
    const unit = 10 ** (3 - digits);
    const t = Math.floor(Math.max(0, ms) / unit);
    const perSecond = 10 ** digits;
    const s = Math.floor(t / perSecond);
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}.${String(t % perSecond).padStart(digits, '0')}`;
  }

  function only(id) {
    for (const s of ['lobby', 'race', 'results']) $(s).hidden = s !== id;
  }

  const kinds = {
    words(m) {
      if (!m.words) return;
      words = m.words;
      document.documentElement.lang = m.language || 'en';
      for (const e of document.querySelectorAll('[data-word]')) e.textContent = word(e.dataset.word);
    },
    lobby(m) {
      only('lobby');
      lobby = m;
      lobbyEnd = performance.now() + m.ms;
      const names = list(m.names);
      text('lobby-label', m.label);
      text('lobby-state', word(names.length < m.need ? 'waiting' : 'starting'));
      text('lobby-count', `${names.length}/${m.grid}`);
      $('lobby-names').replaceChildren(...names.map((n) => el('li', '', n)));
    },
    begin(m) {
      only('race');
      lobby = null;
      me = m.me;
      clock = null;
      countdownEnd = goUntil = 0;
      text('label', m.label);
      text('clock', time(0, 1));
      text('position', `-/${m.drivers}`);
      $('laps').hidden = true;
      text('last', '-');
      text('best', '-');
      $('standings').replaceChildren();
    },
    progress(m) {
      const all = m.checkpoints * m.laps;
      const done = m.passed >= all;
      text('lap', `${Math.min(Math.floor(m.passed / m.checkpoints) + 1, m.laps)}/${m.laps}`);
      text('checkpoint', `${done ? m.checkpoints : m.passed % m.checkpoints}/${m.checkpoints}`);
      $('progress').style.width = `${(100 * m.passed) / all}%`;
    },
    countdown(m) { countdownEnd = performance.now() + m.ms; },
    go(m) {
      const now = performance.now();
      countdownEnd = 0;
      clock = now - m.ms;
      if (m.ms < 1500) goUntil = now + 1200;
    },
    lap(m) {
      if (typeof m.lap === 'number') {
        $('laps').hidden = false;
        text('last', time(m.lap));
        text('best', time(m.best));
      }
      if (typeof m.time === 'number') {
        clock = null;
        text('clock', time(m.time));
      }
    },
    standings(m) {
      const rows = list(m.rows);
      const mine = rows.findIndex((r) => r.id === me);
      if (mine >= 0) text('position', `${mine + 1}/${rows.length}`);
      if (clock !== null) clock = performance.now() - m.ms;
      // The first ones, and always the player.
      const shown = rows.map((r, i) => [r, i]).slice(0, ROWS);
      if (mine >= ROWS) shown[ROWS - 1] = [rows[mine], mine];
      $('standings').replaceChildren(...shown.map(([r, i]) => {
        const li = el('li', r.id === me ? 'me' : '');
        const done = typeof r.time === 'number';
        li.append(el('span', 'place', i + 1), el('span', 'name', r.name), el('span', done ? 'done' : '', done ? time(r.time) : `${word('lap')} ${r.lap}`));
        return li;
      }));
    },
    results(m) {
      only('results');
      clock = null;
      countdownEnd = goUntil = 0;
      text('results-label', m.label);
      $('results-rows').replaceChildren(...list(m.rows).slice(0, 16).map((r, i) => {
        const tr = el('tr', r.id === me ? 'me' : '');
        const done = typeof r.time === 'number';
        tr.append(el('td', '', done ? i + 1 : '-'), el('td', 'name', r.name), el('td', done ? '' : 'dnf', done ? time(r.time) : word('dnf')), el('td', '', time(r.best)));
        return tr;
      }));
      text('record', m.record ? `${word('record')}: ${time(m.record.time)}, ${m.record.name}` : '');
    },
    over() {
      only(null);
      lobby = clock = null;
      countdownEnd = goUntil = 0;
    },
  };

  function draw() {
    const now = performance.now();
    if (lobby) text('lobby-left', time(lobbyEnd - now, 0).split('.')[0]);
    if (clock !== null) text('clock', time(now - clock, 1));
    const count = $('count');
    const left = countdownEnd - now;
    if (countdownEnd && left > 0) {
      const n = Math.ceil(left / 1000);
      count.hidden = false;
      count.className = n > 3 ? 'count words' : 'count';
      count.textContent = n > 3 ? word('getReady') : n;
    } else if (now < goUntil) {
      count.hidden = false;
      count.className = 'count go';
      count.textContent = word('go');
    } else {
      count.hidden = true;
    }
    requestAnimationFrame(draw);
  }

  const receive = (m) => { if (m && Object.hasOwn(kinds, m.type)) kinds[m.type](m); };

  // What comes while the answer is on its way waits for it.
  let waiting = [];
  window.addEventListener('message', (e) => { if (waiting) waiting.push(e.data); else receive(e.data); });
  fetch(`https://${resource}/ready`, { method: 'POST', headers: { 'Content-Type': 'application/json; charset=UTF-8' }, body: '{}' })
    .then((r) => r.json())
    .then((r) => {
      kinds.words(r);
      list(r.missed).forEach(receive);
    })
    .catch((e) => console.error(`street-race: ${e}`))
    .finally(() => {
      const came = waiting;
      waiting = null;
      came.forEach(receive);
    });
  requestAnimationFrame(draw);
})();
