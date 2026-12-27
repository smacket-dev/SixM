// SixM dashboard: plain JavaScript, no libraries. Every value from the server is shown with
// textContent, never as HTML.
"use strict";

let me = null;          // {name, role, csrf}
let tab = "players";
let consoleSeq = 0;
let timer = null;

const $ = (id) => document.getElementById(id);

function el(tag, text, cls) {
  const e = document.createElement(tag);
  if (text !== undefined && text !== null) e.textContent = String(text);
  if (cls) e.className = cls;
  return e;
}

function row(cells) {
  const tr = document.createElement("tr");
  for (const c of cells) tr.appendChild(c instanceof Node ? c : el("td", c));
  return tr;
}

function button(text, cls, onClick) {
  const b = el("button", text, cls);
  b.type = "button";
  b.addEventListener("click", onClick);
  return b;
}

function actions(...buttons) {
  const td = el("td", null, "actions");
  buttons.forEach((b) => td.appendChild(b));
  return td;
}

function time(unix) {
  return new Date(unix * 1000).toLocaleString();
}

function flash(text, bad) {
  const f = $("flash");
  f.textContent = text || "";
  f.className = bad ? "error" : "ok";
}

const NO_ANSWER = "The server doesn't answer. If it is restarting, this page comes back by itself.";

async function get(path) {
  const r = await fetch(path, { credentials: "same-origin", cache: "no-store" }).catch(() => { throw new Error(NO_ANSWER); });
  if (r.status === 401) { signedOut(); throw new Error("signed out"); }
  const body = await r.json();
  if (!r.ok) throw new Error(body.error || r.statusText);
  return body;
}

async function post(path, fields) {
  const headers = { "Content-Type": "application/x-www-form-urlencoded", "X-SixM-Dashboard": "1" };
  if (me) headers["X-CSRF-Token"] = me.csrf;
  const r = await fetch(path, { method: "POST", credentials: "same-origin", headers, body: new URLSearchParams(fields) })
    .catch(() => { throw new Error(NO_ANSWER); });
  const body = await r.json().catch(() => ({}));
  if (r.status === 401 && me) { signedOut(); }
  if (!r.ok) throw new Error(body.error || r.statusText);
  return body;
}

function show(id) {
  for (const s of ["signin", "setup", "app"]) $(s).hidden = s !== id;
  $("who").hidden = id !== "app";
}

function signedOut() {
  me = null;
  clearInterval(timer);
  start();
}

async function signedIn(m) {
  me = m;
  $("who-name").textContent = me.name;
  $("who-role").textContent = me.role;
  for (const b of document.querySelectorAll("#tabs button")) {
    b.hidden = b.hasAttribute("data-host") && me.role !== "host";
  }
  show("app");
  restartNote(null);
  wizardLoaded = null;
  settingsLoaded = null;
  // The launcher links to #setup. A server nobody set up yet starts there too.
  const wanted = { "#setup": "wizard", "#settings": "settings", "#backups": "backups" }[location.hash];
  let first = "players";
  if (me.role === "host") {
    first = wanted || first;
    try {
      const w = await get("/api/wizard");
      restartNote(w);
      if (w.fresh && !wanted) first = "wizard";
    } catch (e) { /* the page itself says what is wrong */ }
    if (!me) return;
  }
  openTab(first);
  clearInterval(timer);
  timer = setInterval(refresh, 2000);
}

async function start() {
  const s = await fetch("/api/state", { credentials: "same-origin", cache: "no-store" }).then((r) => r.json());
  if (s.me) return signedIn(s.me);
  show(s.setup ? "setup" : "signin");
}

function openTab(name) {
  tab = name;
  for (const b of document.querySelectorAll("#tabs button")) b.classList.toggle("active", b.dataset.tab === name);
  for (const t of document.querySelectorAll(".tab")) t.classList.toggle("active", t.id === "tab-" + name);
  flash("");
  if (name === "console") { consoleSeq = 0; $("console-out").textContent = ""; }
  if (name === "history") { historyKey = null; historyShows(); }
  if (name === "screenshots") shotsKey = null;
  if (name === "crashes") crashesKey = null;
  if (name === "backups") { backupsKey = null; $("restore-form").hidden = true; }
  refresh();
}

async function act(path, fields, done, said = "Done.") {
  try {
    const r = await post(path, fields);
    const out = (r.output || []).join("\n");
    flash(out || said, r.ok === false);
    if (done) done(r);
    refresh();
  } catch (e) {
    flash(e.message, true);
  }
}

// ---------- Setup, Settings and Backups (hosts only) ----------

let wizardLoaded = null;   // the answers the form started from
let settingsLoaded = null; // {file, base, text}
let settingsFile = "config";
let undoShown = false;     // the review on the page is of an undo
let backupsKey = null;

// Says that saved changes wait for a restart. `s`: any answer with restart_needed and supervised.
function restartNote(s) {
  const on = !!s && s.restart_needed;
  $("restart-note").hidden = !on;
  if (!on) return;
  $("restart-text").textContent = "Saved changes wait for a restart of the server." +
    (s.supervised ? "" : " Stop and start it yourself: nothing would start it again after a restart from here (docs/sixm/monitoring.md, --supervise).");
  $("restart-now").hidden = !s.supervised;
}

async function restart() {
  const delay = prompt("Restart the server in how many minutes? Players are warned. (0: now)", "0");
  if (delay !== null) act("/api/restart", { delay: delay.trim(), reason: "New settings" });
}

function findings(review) {
  const ul = el("ul");
  const line = ([n, text]) => (n ? `Line ${n}: ` : "") + text;
  for (const e of review.errors) ul.appendChild(el("li", line(e), "error"));
  for (const w of review.warnings) ul.appendChild(el("li", line(w), "warning"));
  return ul;
}

function diffView(lines) {
  const box = el("div", null, "diff");
  const cls = { "+": "added", "-": "removed", "~": "gap" };
  for (const [op, text] of lines) box.appendChild(el("div", op === "~" ? "⋯" : `${op} ${text}`, cls[op]));
  return box;
}

// One file's review: mistakes, warnings and the diff.
function reviewView(title, review) {
  const box = el("div", null, "review");
  box.appendChild(el("h4", title));
  if (review.errors.length + review.warnings.length) box.appendChild(findings(review));
  box.appendChild(review.diff.length ? diffView(review.diff) : el("p", review.errors.length ? "Not saved." : "No change.", "muted"));
  return box;
}

function wizardFields() {
  const f = $("wizard-form");
  const fields = formFields(f);
  for (const k of Object.keys(fields)) if (k.startsWith("stock:")) delete fields[k];
  fields.stock = [...f.querySelectorAll("[data-stock]")].filter((c) => c.checked).map((c) => c.dataset.stock).join(",");
  if (fields.password_mode !== "new") delete fields.password;
  fields.base = wizardLoaded.base;
  return fields;
}

function wizardShows() {
  const f = $("wizard-form");
  $("wizard-password").hidden = f.password_mode.value !== "new";
  f.password.required = f.password_mode.value === "new";
  $("wizard-directory").hidden = f.lobby.value === "local";
  f.directory.required = f.lobby.value !== "local";
}

function wizardFill(w) {
  const f = $("wizard-form");
  f.reset();
  wizardLoaded = w;
  $("wizard-title").textContent = w.fresh ? "Set up this server" : "Change this server's setup";
  f.elements.name.value = w.name;
  f.description.value = w.description;
  f.max_players.value = w.max_players;
  f.max_players.max = w.most_players;
  f.password_mode.options[0].hidden = f.password_mode.options[0].disabled = !w.has_password;
  f.password_mode.value = w.has_password ? "keep" : w.fresh ? "new" : "none";
  f.lobby.value = w.lobby;
  f.directory.value = w.directory;
  f.elements.template.value = w.template;
  $("wizard-stock").replaceChildren(...w.stock.map((s) => {
    const label = el("label", null, "pick");
    const box = el("input");
    box.type = "checkbox";
    box.dataset.stock = s.name;
    box.checked = s.on;
    const text = el("span");
    text.append(el("b", s.name), " " + s.about);
    label.append(box, text);
    return label;
  }));
  wizardShows();
  wizardStep(false);
}

function wizardStep(review) {
  $("wizard-form").hidden = review;
  $("wizard-review").hidden = !review;
}

async function wizardSend(verb) {
  flash("");
  try {
    const r = await post("/api/wizard/" + verb, wizardFields());
    const p = r.plan;
    if (r.saved) {
      wizardLoaded = null;
      settingsLoaded = null;
      await views.wizard();
      flash("Saved.");
      return;
    }
    const parts = [reviewView("Server config", p.config), reviewView(p.startup_name + (p.startup_new ? " (new)" : ""), p.startup)];
    if (p.adds.length) {
      const box = el("div", null, "review");
      box.appendChild(el("h4", "New resources"));
      const ul = el("ul");
      p.adds.forEach((a) => ul.appendChild(el("li", a)));
      box.appendChild(ul);
      parts.push(box);
    }
    $("wizard-changes").replaceChildren(...parts);
    $("wizard-save").disabled = !p.ok || !(p.config.diff.length || p.startup.diff.length || p.adds.length);
    wizardStep(true);
    if (!p.ok) flash("Fix the mistakes below first.", true);
  } catch (e) { flash(e.message, true); }
}

function settingsReviewed(review) {
  undoShown = false;
  $("settings-undo").textContent = "Undo the last save";
  $("settings-review").replaceChildren(...(review ? [reviewView("What changes", review)] : []));
  $("settings-save").disabled = !review || review.errors.length > 0 || review.diff.length === 0;
}

async function settingsLoad(file) {
  const s = await get("/api/settings?file=" + file);
  settingsFile = file;
  settingsLoaded = s;
  $("settings-name").textContent = s.name;
  $("settings-text").value = s.text;
  s.text = $("settings-text").value; // with the line ends a text area has
  $("settings-undo").disabled = !s.can_undo;
  settingsReviewed(null);
  restartNote(s);
}

// Whether text typed since the file was loaded may be thrown away.
function settingsLeave() {
  return !settingsLoaded || $("settings-text").value === settingsLoaded.text || confirm("Throw away the changes you didn't save?");
}

async function settingsSend(verb, more) {
  flash("");
  try {
    const fields = { file: settingsFile, base: settingsLoaded.base, ...more };
    if (verb !== "undo") fields.text = $("settings-text").value;
    const r = await post("/api/settings/" + verb, fields);
    if (r.saved) {
      wizardLoaded = null;
      await settingsLoad(settingsFile);
      flash(r.review.restart ? "Saved. The server uses it after a restart." : "Saved.");
      return r;
    }
    settingsReviewed(r.review);
    if (r.review.errors.length) flash("Not saved: fix the mistakes below first.", true);
    return r;
  } catch (e) { flash(e.message, true); }
}

function openRestore(file) {
  const f = $("restore-form");
  f.reset();
  f.dataset.file = file;
  $("restore-file").textContent = file;
  f.hidden = false;
  f.scrollIntoView({ block: "nearest" });
}

const views = {
  // Loaded once, so the refresh doesn't undo what is being typed.
  async wizard() {
    if (wizardLoaded) return;
    const w = await get("/api/wizard");
    wizardFill(w);
    restartNote(w);
  },

  async settings() {
    for (const b of document.querySelectorAll("[data-file]")) b.classList.toggle("active", b.dataset.file === settingsFile);
    if (!settingsLoaded) await settingsLoad(settingsFile);
  },

  async backups() {
    const b = await get("/api/backups");
    restartNote(b);
    $("backups-plan").textContent = (b.hours ? `Every ${b.hours} h by itself` : "No schedule") + `, the newest ${b.keep} are kept in ${b.folder}`;
    $("backup-make").disabled = !!b.busy;
    const last = $("backups-last");
    last.textContent = b.busy ? b.busy : b.last ? `${time(b.last.at)}: ${b.last.text}` : "";
    last.className = b.busy || !b.last ? "muted" : b.last.ok ? "ok" : "error";
    $("backups-notes").replaceChildren(...(b.busy || !b.last ? [] : b.last.notes.map((n) => el("li", n))));
    $("backups-pending").hidden = !b.pending;
    if (b.pending) {
      $("backups-pending-text").textContent = `${b.pending.file} is checked and goes in at the next restart (${b.pending.parts.join(", ")}).` +
        (b.supervised ? "" : " Stop and start the server yourself.");
      if (b.supervised) restartNote({ restart_needed: true, supervised: true });
    }
    const key = JSON.stringify([b.backups, !!b.busy]);
    if (key === backupsKey) return; // unchanged: keep the rows and the keyboard focus
    backupsKey = key;
    const why = { manual: "asked for", scheduled: "schedule", "before-restore": "before a restore" };
    $("backups").replaceChildren(...b.backups.map((x) => row([
      time(x.at), why[x.kind] || x.kind, x.bytes < 1048576 ? `${Math.ceil(x.bytes / 1024)} KiB` : `${(x.bytes / 1048576).toFixed(1)} MiB`,
      el("td", x.file, "mono"),
      actions(...[
        button("Check", "", () => act("/api/backups/check", { file: x.file }, null, "Checking the backup.")),
        button("Restore", "", () => openRestore(x.file)),
        button("Delete", "danger", () => { if (confirm(`Delete ${x.file}?`)) act("/api/backups/delete", { file: x.file }); }),
      ].map((c) => { c.disabled = !!b.busy; return c; })),
    ])));
    $("backups-empty").hidden = b.backups.length > 0;
  },

  async players() {
    const { players } = await get("/api/players");
    const body = $("players");
    body.replaceChildren(...players.map((p) => row([
      String(p.id), p.name, el("td", p.sixm || "?", "mono"), p.host,
      actions(
        ...(p.sixm ? [button("History", "", () => openHistory(p.sixm))] : []),
        button("Kick", "", () => {
          const reason = prompt(`Kick #${p.id} ${p.name}? Reason (optional):`, "");
          if (reason !== null) act("/api/kick", { id: p.id, reason });
        }),
        button("Screenshot", "", () => {
          const reason = prompt(`Take a screenshot of #${p.id} ${p.name}'s screen? They will see a notice. Reason (optional):`, "");
          if (reason !== null) act("/api/screenshot", { id: p.id, reason });
        }),
        button("Ban", "danger", () => {
          const length = prompt(`Ban #${p.id} ${p.name} for how long? (perm, 30m, 12h, 7d, 2w)`, "perm");
          if (length === null) return;
          const reason = prompt("Reason (optional):", "");
          if (reason !== null) act("/api/ban", { target: p.id, length, reason });
        }),
      ),
    ])));
    $("players-empty").hidden = players.length > 0;
  },

  async console() {
    const r = await get("/api/console?after=" + consoleSeq);
    const out = $("console-out");
    const atEnd = out.scrollTop + out.clientHeight >= out.scrollHeight - 4;
    for (const [n, line] of r.lines) { out.appendChild(document.createTextNode(line + "\n")); consoleSeq = n; }
    while (out.childNodes.length > 1000) out.removeChild(out.firstChild);
    if (atEnd) out.scrollTop = out.scrollHeight;
  },

  async resources() {
    const { resources } = await get("/api/resources");
    const mib = (b) => b / 1048576;
    const meter = (used, limit, text, title) => {
      const td = el("td", undefined, "usage");
      td.title = title;
      td.appendChild(el("span", text));
      const share = used / limit;
      const m = el("i", undefined, share > 1 ? "bad" : share >= 0.75 ? "warn" : "");
      m.style.setProperty("--share", Math.min(1, share));
      td.appendChild(m);
      return td;
    };
    const usage = (u) => u == null ? [el("td", "–", "muted"), el("td", "–", "muted"), el("td", "–", "muted"), el("td", "–", "muted")] : [
      meter(u.tick_us, u.tick_limit_us, `${(u.tick_us / 1000).toFixed(2)} of ${u.tick_limit_us / 1000} ms`, `Longest tick: ${(u.tick_max_us / 1000).toFixed(2)} ms`),
      meter(u.memory_bytes, u.memory_limit_bytes, `${mib(u.memory_bytes).toFixed(1)} of ${mib(u.memory_limit_bytes)} MiB`, `${u.memory_bytes} bytes`),
      String(u.pending), String(u.budget_overruns),
    ];
    $("resources").replaceChildren(...resources.map((r) => row([
      r.name,
      el("td", r.blocked ? "blocked: " + r.blocked : !r.running ? "stopped" : r.runtime?.over ? "over its limits" : "running",
        r.blocked || r.runtime?.over ? "failed" : r.running ? "ok" : "muted"),
      ...usage(r.runtime),
      actions(
        ...(r.running
          ? [button("Restart", "", () => act("/api/resource", { action: "restart", name: r.name })),
             button("Stop", "danger", () => act("/api/resource", { action: "stop", name: r.name }))]
          : [button("Start", "", () => act("/api/resource", { action: "start", name: r.name }))]),
      ),
    ])));
    $("resources-empty").hidden = resources.length > 0;
  },

  async perf() {
    const h = await get("/api/perf");
    const mb = (b) => (b == null ? "n/a" : (b / 1048576).toFixed(1) + " MB");
    const items = [
      ["Players", `${h.players} / ${h.max_players}`],
      ["Uptime", `${Math.floor(h.uptime_s / 3600)} h ${Math.floor((h.uptime_s % 3600) / 60)} m`],
      ["Tick mean", `${(h.tick.mean_us / 1000).toFixed(2)} ms`],
      ["Tick p99", `${(h.tick.p99_us / 1000).toFixed(2)} ms`],
      ["Tick max", `${(h.tick.max_us / 1000).toFixed(2)} ms`],
      ["Late ticks", `${h.tick.late} of ${h.tick.window}`],
      ["Resources", `${h.resources.started} running of ${h.resources.found}`],
      ["Lua memory", mb(h.resources.lua_memory_bytes)],
      ["Process memory", mb(h.memory_bytes)],
      ["Received", mb(h.traffic.bytes_in)],
      ["Sent", mb(h.traffic.bytes_out)],
      ["Next restart", h.restart.in_s == null ? "none planned" : `in ${Math.ceil(h.restart.in_s / 60)} min`],
      ["Version", `${h.version} (protocol ${h.proto})`],
    ];
    $("perf").replaceChildren(...items.map(([k, v]) => {
      const d = el("div"); d.appendChild(el("dt", k)); d.appendChild(el("dd", v)); return d;
    }));
  },

  async updates() {
    const u = await get("/api/updates");
    const items = [
      ["Running", u.running + (u.trial ? " (new, on trial)" : "")],
      ["Protocol", String(u.protocol)],
      ["Newest build", !u.on ? "updates are off" : u.available || "none newer seen"],
      ["Installs", { notify: "when you ask", restart: "at a planned restart", empty: "when nobody is on" }[u.mode] || u.mode],
      ["Waiting for a restart", u.pending || "nothing"],
      ["Next restart", u.restart_in_s == null ? "none planned" : `in ${Math.ceil(u.restart_in_s / 60)} min`],
    ];
    $("updates").replaceChildren(...items.map(([k, v]) => {
      const d = el("div"); d.appendChild(el("dt", k)); d.appendChild(el("dd", v)); return d;
    }));
    $("updates-text").textContent = !u.on
      ? "Set update_source and update_key in the server config to get updates."
      : !u.switchable ? "Start the server with --supervise to install updates."
      : [u.downloading ? "Downloading now." : u.busy ? "Checking now." : "", u.last ? `Last: ${u.last}.` : "", u.note ? `Before: ${u.note}.` : ""].filter(Boolean).join(" ");
    // Rebuilt only when something changed, so a button keeps the keyboard focus between refreshes.
    const key = JSON.stringify([u.on, u.switchable, u.available, u.pending, u.downloading, u.can_roll_back]);
    const box = $("updates-actions");
    if (box.dataset.key === key) return;
    box.dataset.key = key;
    const delayed = (action, question) => {
      const delay = prompt(question + " Players are warned this many minutes before the restart (0: now):", "5");
      if (delay !== null) act("/api/update", { action, delay: delay.trim() });
    };
    box.replaceChildren(...[
      u.on && button("Check now", "", () => act("/api/update", { action: "check" })),
      u.on && u.switchable && u.available && !u.pending && !u.downloading && button(`Update to ${u.available}`, "", () => delayed("now", `Update to ${u.available}?`)),
      (u.pending || u.downloading) && button("Cancel", "", () => act("/api/update", { action: "cancel" })),
      u.can_roll_back && !u.pending && button("Go back a build", "danger", () => delayed("rollback", `Go back from ${u.running} to the build before it?`)),
    ].filter(Boolean));
  },

  async history() {
    if (historyOpen) return historyOne(historyOpen);
    const [asking, found] = await Promise.all([get("/api/requests").catch(() => ({ requests: [] })), get("/api/records?q=" + encodeURIComponent($("history-form").q.value.trim()))]);
    if (historyOpen) return; // opened while this was loading
    const key = JSON.stringify([asking, found]);
    if (key === historyKey) return; // unchanged: keep the rows and the keyboard focus
    historyKey = key;
    $("requests-box").hidden = !asking.requests.length;
    $("requests").replaceChildren(...asking.requests.map((r) => row([
      el("td", r.code, "mono"), r.name, el("td", r.identifier, "mono"), time(r.at),
      actions(
        button("Accept", "", () => act("/api/requests/answer", { code: r.code, answer: "accept" })),
        button("Refuse", "danger", () => act("/api/requests/answer", { code: r.code, answer: "refuse" })),
      ),
    ])));
    $("history").replaceChildren(...found.players.map((p) => {
      const who = el("td", p.name);
      if (p.online !== null) who.append(" ", el("span", `here, #${p.online}`, "badge"));
      if (p.banned) who.append(" ", el("span", "banned", "badge bad"));
      who.appendChild(el("div", p.identifier, "mono muted"));
      return row([who, p.online !== null ? "now" : time(p.last), played(p.played), String(p.warnings), String(p.kicks), String(p.bans), String(p.notes),
        actions(button("Open", "", () => openHistory(p.identifier)))]);
    }));
    $("history-text").textContent = !found.on ? "Player records are off (player_records in the server config)."
      : (found.total === 0 ? "Nobody found. " : found.total > found.players.length ? `The first ${found.players.length} of ${found.total}. ` : "")
        + (found.days ? `A record is deleted ${found.days} days after the player's last visit, unless a ban still holds.` : "Records are kept until someone deletes them.");
  },

  async bans() {
    const { bans } = await get("/api/bans");
    $("bans").replaceChildren(...bans.map((b) => row([
      el("td", b.identifier, "mono"), b.term, b.by, b.reason,
      actions(button("Unban", "", () => { if (confirm(`Unban ${b.identifier}?`)) act("/api/unban", { identifier: b.identifier }); })),
    ])));
    $("bans-empty").hidden = bans.length > 0;
  },

  async cheats() {
    const { settings, detections } = await get("/api/anticheat");
    $("cheats-settings").textContent = "Checks: " + settings;
    $("cheats").replaceChildren(...detections.map((d) => row([
      time(d.at),
      el("td", `#${d.id} ${d.name}` + (d.identifier ? ` (${d.identifier})` : ""), "mono"),
      d.check, d.detail, String(d.strikes),
      el("td", d.exempt ? "logged (exempt)" : d.action === "log" ? "logged" : d.action === "kick" ? "kicked" : "banned",
        d.action === "log" ? "muted" : "failed"),
      actions(...(d.identifier && !d.identifier.startsWith("ip:") && d.action !== "ban"
        ? [button("Ban", "danger", () => { if (confirm(`Ban ${d.identifier}?`)) act("/api/ban", { target: d.identifier, length: "perm", reason: `cheating (${d.check})` }); })]
        : [])),
    ])));
    $("cheats-empty").hidden = detections.length > 0;
  },

  async screenshots() {
    const { screenshots } = await get("/api/screenshots");
    const key = screenshots.map((x) => x.file).join(",");
    if (key === shotsKey) return; // unchanged: keep the rows (and what is open)
    shotsKey = key;
    $("screenshots").replaceChildren(...screenshots.map((x) => row([
      time(x.at),
      el("td", x.player + (x.identifier ? ` (${x.identifier})` : ""), "mono"),
      x.by, x.reason, `${Math.ceil(x.bytes / 1024)} KiB`,
      actions(button("View", "", () => viewShot(x))),
    ])));
    $("screenshots-empty").hidden = screenshots.length > 0;
  },

  async crashes() {
    const { reports } = await get("/api/crashes");
    const key = reports.map((x) => x.file).join(",");
    if (key === crashesKey) return;
    crashesKey = key;
    $("crashes").replaceChildren(...reports.map((x) => row([
      el("td", x.file, "mono"), `${Math.ceil(x.bytes / 1024)} KiB`,
      actions(button("View", "", () => viewCrash(x.file))),
    ])));
    $("crashes-empty").hidden = reports.length > 0;
  },

  async audit() {
    const { records } = await get("/api/audit");
    $("audit").replaceChildren(...records.map((r) => row([time(r.at), r.operator, r.action, el("td", r.outcome, r.outcome), r.detail])));
  },

  async operators() {
    const { operators, sessions } = await get("/api/operators");
    $("operators").replaceChildren(...operators.map((o) => row([
      o.name, o.role,
      actions(
        button("End sessions", "", () => act("/api/sessions/revoke", { operator: o.name })),
        button("Remove", "danger", () => { if (confirm(`Remove ${o.name}?`)) act("/api/operators/remove", { name: o.name }); }),
      ),
    ])));
    $("sessions").replaceChildren(...sessions.map((s) => row([
      `${s.operator} (${s.role})${s.current ? " · this browser" : ""}`, time(s.created), time(s.seen),
      actions(button("Revoke", "danger", () => act("/api/sessions/revoke", { id: s.id }))),
    ])));
  },
};

let historyOpen = null; // the identifier of the player on the page, or null for the list
let historyKey = null;  // what the page shows, so an unchanged answer keeps its rows

function openHistory(id) {
  historyOpen = id;
  historyKey = null;
  openTab("history");
}

function played(seconds) {
  const m = Math.floor(seconds / 60);
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

// Asks for a reason that has to be there; null when cancelled.
function askFor(question) {
  const text = prompt(question, "");
  if (text === null) return null;
  if (text.trim()) return text.trim();
  flash("Write what it is about.", true);
  return null;
}

async function historyOne(id) {
  const p = await get("/api/record?id=" + encodeURIComponent(id)).catch((e) => { historyOpen = historyKey = null; historyShows(); throw e; });
  if (historyOpen !== id) return;
  historyShows();
  // Time played moves while they are here: it must not rebuild the buttons.
  $("history-facts").replaceChildren(...[
    ["Names used", p.names.join(", ")], ["First here", time(p.first_visit)],
    ["Last here", p.online !== null ? `now, as #${p.online}` : time(p.last_visit)], ["Visits", p.visits], ["Played", played(p.played_seconds)],
  ].map(([k, v]) => { const d = el("div"); d.append(el("dt", k), el("dd", v)); return d; }));
  const key = JSON.stringify([p.identifier, p.name, p.online, p.history]);
  if (key === historyKey) return;
  historyKey = key;
  $("history-name").textContent = p.name;
  $("history-id").textContent = p.identifier;
  const record = (verb, text) => act("/api/record/" + verb, { id, text });
  $("history-actions").replaceChildren(...[
    button("Add a note", "quiet", () => { const t = askFor("Note for moderators (the player doesn't see it):"); if (t) record("note", t); }),
    button("Warn", "quiet", () => {
      const t = askFor(`Warn ${p.name}? They must confirm it${p.online !== null ? "" : " when they next join"}. Reason:`);
      if (t) record("warn", t);
    }),
    p.online !== null && button("Kick", "quiet", () => {
      const reason = prompt(`Kick ${p.name}? Reason (optional):`, "");
      if (reason !== null) act("/api/kick", { id: p.online, reason });
    }),
    button("Ban", "danger", () => {
      const length = prompt(`Ban ${p.name} for how long? (perm, 30m, 12h, 7d, 2w)`, "perm");
      if (length === null) return;
      const reason = prompt("Reason (optional):", "");
      if (reason !== null) act("/api/ban", { target: id, length, reason });
    }),
    me.role === "host" && button("Export", "quiet", () => exportRecord(id)),
    me.role === "host" && button("Delete the record", "danger", () => {
      if (confirm(`Delete everything on record about ${p.name}? This can't be undone. A ban stays in the ban list.`)) act("/api/record/delete", { id });
    }),
  ].filter(Boolean));
  const what = { note: "Note", warn: "Warning", kick: "Kick", ban: "Ban" };
  $("history-entries").replaceChildren(...[...p.history].reverse().map((a) => row([
    time(a.at), el("td", what[a.type] || a.type, a.undone ? "muted" : "kind-" + a.type), a.by, a.reason, a.state, el("td", a.id, "mono"),
    actions(...(a.undone ? [] : [button(a.type === "ban" && a.state !== "over" ? "Lift" : "Undo", "", () => {
      if (confirm(`Undo ${a.id}? The entry stays, marked with your name.`)) act("/api/record/undo", { action: a.id });
    })])),
  ])));
  $("history-none").hidden = p.history.length > 0;
}

function historyShows() {
  $("history-list").hidden = !!historyOpen;
  $("history-one").hidden = !historyOpen;
}

// A file of everything on record, for a player who asks what the server knows about them.
async function exportRecord(id) {
  try {
    const data = await get("/api/record/export?id=" + encodeURIComponent(id));
    const url = URL.createObjectURL(new Blob([JSON.stringify(data, null, 2) + "\n"], { type: "application/json" }));
    const a = el("a");
    a.href = url;
    a.download = `player-${id.replace(/^sixm:/, "").slice(0, 12)}.json`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 10000);
  } catch (e) { flash(e.message, true); }
}

let shotsKey = null;
let crashesKey = null;
let shotUrl = null;

// Fetched once per click (each opening is an audit record), shown from a local blob.
async function viewShot(x) {
  try {
    const r = await fetch("/api/screenshot?file=" + encodeURIComponent(x.file), { credentials: "same-origin", cache: "no-store" });
    if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || r.statusText);
    if (shotUrl) URL.revokeObjectURL(shotUrl);
    shotUrl = URL.createObjectURL(await r.blob());
    $("shot-img").src = shotUrl;
    $("shot-caption").textContent = `${x.player} at ${time(x.at)}, asked by ${x.by}${x.reason ? ": " + x.reason : ""}`;
    $("shot-view").hidden = false;
  } catch (e) { flash(e.message, true); }
}

async function viewCrash(file) {
  try {
    const r = await fetch("/api/crash?file=" + encodeURIComponent(file), { credentials: "same-origin", cache: "no-store" });
    if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || r.statusText);
    $("crash-view").textContent = await r.text();
    $("crash-view").hidden = false;
  } catch (e) { flash(e.message, true); }
}

async function refresh() {
  if (!me) return;
  try {
    await views[tab]();
  } catch (e) {
    if (me) flash(e.message, true);
  }
}

function formFields(form) {
  return Object.fromEntries(new FormData(form).entries());
}

document.addEventListener("DOMContentLoaded", () => {
  $("login-form").addEventListener("submit", async (ev) => {
    ev.preventDefault();
    $("login-error").textContent = "";
    try {
      const r = await post("/api/login", formFields(ev.target));
      ev.target.reset();
      signedIn(r.me);
    } catch (e) { $("login-error").textContent = e.message; }
  });
  $("setup-form").addEventListener("submit", async (ev) => {
    ev.preventDefault();
    $("setup-error").textContent = "";
    try {
      const r = await post("/api/setup", formFields(ev.target));
      ev.target.reset();
      signedIn(r.me);
    } catch (e) { $("setup-error").textContent = e.message; }
  });
  $("to-login").addEventListener("click", () => show("signin"));
  $("logout").addEventListener("click", async () => {
    try { await post("/api/logout", {}); } catch (e) { /* signed out either way */ }
    signedOut();
  });
  for (const b of document.querySelectorAll("#tabs button")) b.addEventListener("click", () => {
    historyOpen = null; // the tab opens the list
    openTab(b.dataset.tab);
  });
  $("history-form").addEventListener("submit", (ev) => { ev.preventDefault(); refresh(); });
  let typing = 0; // each search is an audit record: not one per letter
  $("history-form").addEventListener("input", () => { clearTimeout(typing); typing = setTimeout(refresh, 400); });
  $("history-back").addEventListener("click", () => { historyOpen = null; openTab("history"); });
  $("console-form").addEventListener("submit", (ev) => {
    ev.preventDefault();
    const line = ev.target.line.value.trim();
    if (!line) return;
    act("/api/console", { line }, () => { ev.target.reset(); });
  });
  $("restart-now").addEventListener("click", restart);
  $("wizard-form").addEventListener("change", wizardShows);
  $("wizard-form").addEventListener("submit", (ev) => { ev.preventDefault(); wizardSend("check"); });
  $("wizard-save").addEventListener("click", () => wizardSend("apply"));
  $("wizard-back").addEventListener("click", () => wizardStep(false));
  for (const b of document.querySelectorAll("[data-file]")) b.addEventListener("click", async () => {
    if (!settingsLeave()) return;
    flash("");
    try { await settingsLoad(b.dataset.file); } catch (e) { flash(e.message, true); }
    refresh();
  });
  $("settings-text").addEventListener("input", () => settingsReviewed(null));
  $("settings-check").addEventListener("click", () => settingsSend("check"));
  $("settings-save").addEventListener("click", () => settingsSend("save"));
  $("settings-reload").addEventListener("click", async () => {
    if (!settingsLeave()) return;
    flash("");
    settingsLoaded = null;
    refresh();
  });
  // The first press shows what going back changes, the second does it.
  $("settings-undo").addEventListener("click", async () => {
    if (undoShown) return settingsSend("undo", { confirm: "1" });
    if (!settingsLeave()) return;
    $("settings-text").value = settingsLoaded.text;
    const r = await settingsSend("undo");
    $("settings-save").disabled = true;
    undoShown = !!r && !r.review.errors.length;
    if (undoShown) $("settings-undo").textContent = "Go back to this version";
  });
  $("backup-make").addEventListener("click", () => act("/api/backups/make", {}, null, "Making a backup."));
  $("backup-cancel").addEventListener("click", () => act("/api/backups/cancel", {}));
  $("restore-close").addEventListener("click", () => { $("restore-form").hidden = true; });
  $("restore-form").addEventListener("submit", (ev) => {
    ev.preventDefault();
    const f = ev.target;
    const parts = ["config", "resources", "bans", "kvp", "key"].filter((p) => f.elements[p].checked).join(",");
    act("/api/backups/restore", { file: f.dataset.file, parts }, () => { f.hidden = true; }, "Checking the backup before the restore.");
  });
  $("ban-form").addEventListener("submit", (ev) => {
    ev.preventDefault();
    act("/api/ban", formFields(ev.target), () => ev.target.reset());
  });
  $("operator-form").addEventListener("submit", (ev) => {
    ev.preventDefault();
    act("/api/operators/put", formFields(ev.target), () => ev.target.reset());
  });
  start();
});
