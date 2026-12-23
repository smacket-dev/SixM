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

async function get(path) {
  const r = await fetch(path, { credentials: "same-origin", cache: "no-store" });
  if (r.status === 401) { signedOut(); throw new Error("signed out"); }
  const body = await r.json();
  if (!r.ok) throw new Error(body.error || r.statusText);
  return body;
}

async function post(path, fields) {
  const headers = { "Content-Type": "application/x-www-form-urlencoded", "X-SixM-Dashboard": "1" };
  if (me) headers["X-CSRF-Token"] = me.csrf;
  const r = await fetch(path, { method: "POST", credentials: "same-origin", headers, body: new URLSearchParams(fields) });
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

function signedIn(m) {
  me = m;
  $("who-name").textContent = me.name;
  $("who-role").textContent = me.role;
  for (const b of document.querySelectorAll("#tabs button")) {
    b.hidden = b.hasAttribute("data-host") && me.role !== "host";
  }
  show("app");
  openTab("players");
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
  if (name === "screenshots") shotsKey = null;
  if (name === "crashes") crashesKey = null;
  refresh();
}

async function act(path, fields, done) {
  try {
    const r = await post(path, fields);
    const out = (r.output || []).join("\n");
    flash(out || "Done.", r.ok === false);
    if (done) done(r);
    refresh();
  } catch (e) {
    flash(e.message, true);
  }
}

const views = {
  async players() {
    const { players } = await get("/api/players");
    const body = $("players");
    body.replaceChildren(...players.map((p) => row([
      String(p.id), p.name, el("td", p.sixm || "?", "mono"), p.host,
      actions(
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
  for (const b of document.querySelectorAll("#tabs button")) b.addEventListener("click", () => openTab(b.dataset.tab));
  $("console-form").addEventListener("submit", (ev) => {
    ev.preventDefault();
    const line = ev.target.line.value.trim();
    if (!line) return;
    act("/api/console", { line }, () => { ev.target.reset(); });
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
