//! SixM v0.4: links the server-side Lua runtime (`crates/sixm-lua`) to the running server.
//!
//! The runtime lives inside the resource manager, inside the console, so it never holds the
//! server. Instead, once per main-loop pass, [`Scripting::pump`]:
//!
//! - runs the threads and timeouts that are due,
//! - applies scripts' `GlobalState` and `Player(id).state` writes to the server's state bags
//!   (a refused write is logged and scripts read the server's value again),
//! - gives every accepted state bag change (from scripts, the server or clients) back to the
//!   runtime, which runs `AddStateBagChangeHandler` handlers,
//! - runs `ExecuteCommand` lines as the console, as far as the operator lets the resource,
//! - tells the server which `/commands` scripts registered, so players' chat reaches them,
//! - (protocol 5) runs players' `TriggerServerEvent`s through the handlers of resources that called
//!   `RegisterNetEvent` for them (with `source` set; an unregistered event is dropped and logged, as
//!   FiveM's documentation requires registration), and sends scripts' `TriggerClientEvent`s.
//!
//! - (protocol 6) tells the server which running resources have client or shared scripts, so players
//!   download and run them (`server/src/delivery.rs`). A resource is read again on every start.
//! - (SixM v0.4) applies scripts' entity, player and routing bucket calls (`CreateVehicle`,
//!   `SetPlayerRoutingBucket`, ...) through [`crate::script_world`], then tells the runtime what the server holds.
//!
//! - (SixM v0.2, protocol 7) runs players' hits, explosions and projectiles through `weaponDamageEvent`,
//!   `explosionEvent` and `startProjectileEvent` handlers (cancelable with `CancelEvent`) before the server
//!   applies or relays them ([`crate::weapons`]), and applies `GiveWeaponToPed` and the other weapon calls.
//!
//! Joins and leaves become `playerJoining` and `playerDropped` through [`Scripting::player_event`]; deaths
//!
//! - (protocol 8) a proven join becomes `playerConnecting` with deferrals ([`Scripting::player_event`]); `pump`
//!   passes scripts' progress text and verdicts to the server ([`Server::connect_update`], [`Server::connect_done`]),
//!   which refuses a join whose scripts take longer than `deferral_timeout`.
//! become `sixm:playerDied`.

use std::collections::BTreeMap;
use std::sync::mpsc;

use revived_net::proto::netevent::{pack, Arg, FUNC_CALL_EVENT, FUNC_DROP_EVENT, FUNC_REPLY_EVENT, FUNC_RESET_EVENT, HANDOVER_EVENT, HANDOVER_PART, MAX_HANDOVER_JSON};
use revived_net::proto::BagId;
use sixm_lua::{Bag, ConnectOutcome, ConsoleCall, ConvarKind, LuaRuntime, ScriptValue, WorldOp};

use crate::console::{Console, Source};
use crate::convar::Kind;
use crate::config::perms::ace::{resource_principal, CONSOLE};
use crate::delivery::ClientResource;
use crate::netevent::EventTarget;
use crate::statebag::StateChange;
use crate::{LogLine, Server};

/// SixM v0.4 (protocol 33): the runtime's events about functions that crossed the network (`sixm_lua_core`'s netref).
const FUNCTION_EVENTS: [&str; 4] = [FUNC_CALL_EVENT, FUNC_REPLY_EVENT, FUNC_DROP_EVENT, FUNC_RESET_EVENT];

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Rounds of writes, changes and commands one pump may run (a handler that writes state, whose
/// change runs a handler that writes state, and so on).
const MAX_ROUNDS: usize = 8;

/// SixM v0.4: the net event the stock `chat` resource registers to receive players' typed lines
/// (FiveM's chat client sends the same name).
pub const CHAT_ENTERED: &str = "_chat:messageEntered";

/// The server's side of the script runtime.
pub struct Scripting {
    changes: mpsc::Receiver<StateChange>,
    /// Network events from players that no resource registered (dropped).
    pub unregistered_events: u64,
    /// Network events from players whose arguments didn't unpack (dropped).
    pub malformed_events: u64,
    /// The running client resources last given to the server: (name, start number).
    client_sig: Vec<(String, u64)>,
    /// What each of those sends, with the copy it was read for ([`sixm_resources::Manager::copy_id`]).
    client_files: BTreeMap<String, (u64, Result<Vec<sixm_resources::Source>, String>)>,
    /// SixM v0.4: scripts' entity handles and the server's entities behind them.
    pub world: crate::script_world::ScriptWorld,
    /// The newest server clock `pump` was given, in microseconds.
    now_us: u64,
    /// SixM v0.3: whether the server was told scripts check joins.
    deferrals: bool,
    /// SixM v0.4: requests for resources' `SetHttpHandler` handlers, from the local listener (health.rs).
    http: Option<mpsc::Receiver<sixm_lua::HttpIncoming>>,
    /// SixM v0.4: the asset server, when it runs (crate::assets).
    pub assets: Option<crate::assets::Assets>,
    /// SixM v0.6: where `SixM.AuditLog` records go (the dashboard's and anticheat's audit log). `None`: logged only.
    pub audit: Option<crate::dashboard::audit::SharedAudit>,
    /// SixM v0.6: moderation screenshots and players' crash reports (needs [`Scripting::assets`] for uploads).
    pub captures: crate::captures::Captures,
    /// SixM: `sv_proxyIPRanges`, and whether `files_address` is set (docs/sixm/proxies.md).
    pub proxies: sixm_assets::IpRanges,
    pub files_elsewhere: bool,
    /// SixM v0.6: the permissions revision and players `IsPlayerAceAllowed`'s copy of the access list was made for.
    ace_key: Option<(u64, Vec<(u8, String)>)>,
    /// SixM v0.4: the convars' revision the server was last given.
    convars_at: u64,
    /// SixM: the blocked game events it was last given.
    blocked_at: crate::limiters::Blocked,
    /// SixM: when the public pages were last written (info_pages.rs).
    pages_at: Option<u64>,
}

/// SixM v0.6: scripts' copy of the access list and each player's principals.
struct AceView {
    acl: std::cell::RefCell<crate::config::perms::ace::Acl>,
    held: BTreeMap<u8, Vec<String>>,
}

impl sixm_lua::AceCheck for AceView {
    fn player(&self, id: u8, object: &str) -> bool {
        let Some(held) = self.held.get(&id) else { return false };
        let held: Vec<&str> = held.iter().map(String::as_str).collect();
        self.acl.borrow().allowed(&held, object)
    }

    fn principal(&self, principal: &str, object: &str) -> bool {
        // The console may do everything.
        principal.eq_ignore_ascii_case(CONSOLE) || self.acl.borrow().allowed(&[principal], object)
    }

    fn resource(&self, resource: &str, object: &str) -> bool {
        self.acl.borrow().allowed(&[&resource_principal(resource)], object)
    }

    fn asked(&self, resource: &str, line: &str) {
        // The console says what is wrong with it when it gets there.
        let Ok(words) = crate::console::tokenize(line) else { return };
        let word = words.first().map(|w| w.to_ascii_lowercase()).unwrap_or_default();
        if matches!(word.as_str(), "add_ace" | "remove_ace" | "add_principal" | "remove_principal") && self.resource(resource, &format!("command.{word}")) {
            let _ = self.acl.borrow_mut().command(line);
        }
    }
}

/// SixM v0.6: what `SixM.FindPlayers` and its kin read.
struct ScriptRecords {
    records: crate::records::Shared,
    access: crate::admin::Shared,
}

impl sixm_lua::PlayerRecords for ScriptRecords {
    fn find(&self, query: &str, limit: usize) -> ScriptValue {
        let r = self.records.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::records::list(r.find(query, limit).1.iter().map(|f| r.found_value(f)))
    }

    fn get(&self, target: &str) -> Option<ScriptValue> {
        let r = self.records.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let who = target.parse::<u8>().ok().and_then(|id| r.who(id)).or_else(|| crate::records::Who::parse(target))?;
        r.script_value(who)
    }

    fn requests(&self) -> ScriptValue {
        use crate::records::{list, table, text};
        let Ok(a) = self.access.lock() else { return list([]) };
        let all: Vec<_> = a.requests().map(|r| table(vec![("code", text(&r.code)), ("name", text(&r.name)), ("identifier", text(&r.identifier)), ("timestamp", ScriptValue::Int(r.at as i64))])).collect();
        list(all)
    }
}

/// Player scope changes, for server scripts (player_scope.rs): entered, left.
const SCOPE_EVENTS: [&str; 2] = ["playerEnteredScope", "playerLeftScope"];

/// Sends the loading screens of players who just joined their `deferrals.handover` data and which screens show a cursor.
/// Nothing goes out while no running resource has a loading screen.
fn hand_over(console: &Console<LuaRuntime>, server: &mut Server, joined: &[u8], out: &mut Vec<String>) {
    let Some(m) = &console.resources else { return };
    let screens = || m.running().into_iter().filter(|n| m.deployed(n).and_then(|r| r.manifest.as_ref()).is_some_and(|m| m.loadscreen.is_some()));
    if screens().next().is_none() {
        return;
    }
    let cursor: Vec<&str> = screens().filter(|n| m.deployed(n).and_then(|r| r.manifest.as_ref()).is_some_and(|m| m.loadscreen_cursor)).collect();
    for &id in joined {
        // Whoever joined may be gone and the ID taken again, with scripts not told yet: this is the last player's data then.
        // The next player's turn comes with their own `Joined` line.
        if server.log.iter().any(|l| matches!(l, LogLine::Left { id: gone, .. } if *gone == id)) {
            continue;
        }
        let mut json = m.runtime().handover_json(Some(id), &cursor);
        if json.len() > MAX_HANDOVER_JSON {
            out.push(format!("player {id}: deferrals.handover data takes {} bytes as JSON, at most {MAX_HANDOVER_JSON} reach the loading screen; it gets none", json.len()));
            json = m.runtime().handover_json(None, &cursor);
        }
        let mut parts = Vec::new();
        let mut rest = json.as_str();
        while !rest.is_empty() {
            let (part, after) = rest.split_at(rest.floor_char_boundary(HANDOVER_PART));
            parts.push(part);
            rest = after;
        }
        for (n, part) in parts.iter().enumerate() {
            let payload = pack(&[Arg::Int(n as i64), Arg::Int(parts.len() as i64), Arg::Str(part.as_bytes().to_vec())]);
            if let Err(why) = server.trigger_client_event(EventTarget::Player(id), HANDOVER_EVENT, &payload) {
                out.push(format!("player {id}: the loading screen's handover data was not sent: {why}"));
                break;
            }
        }
    }
}

impl Scripting {
    /// Starts listening to `server`'s state bag changes.
    pub fn attach(server: &mut Server) -> Self {
        let (tx, rx) = mpsc::channel();
        server.add_state_handler(None, None, move |c| {
            let _ = tx.send(c.clone());
        });
        // SixM v0.2 (protocol 7): hits, explosions and projectiles wait for the scripts' verdict (one pass).
        server.set_script_gate(true);
        Self { changes: rx, unregistered_events: 0, malformed_events: 0, client_sig: Vec::new(), client_files: BTreeMap::new(), world: Default::default(), now_us: 0, deferrals: false, http: None, assets: None, audit: None, captures: Default::default(), proxies: Default::default(), files_elsewhere: false, ace_key: None, convars_at: 0, blocked_at: Default::default(), pages_at: None }
    }

    /// SixM v0.4: passes requests from `rx` to resources' `SetHttpHandler` handlers on every pump.
    pub fn set_http(&mut self, rx: mpsc::Receiver<sixm_lua::HttpIncoming>) {
        self.http = Some(rx);
    }

    /// Tells scripts about a join or a leave. Call with every server log line, before printing it.
    pub fn player_event(&self, console: &mut Console<LuaRuntime>, line: &LogLine) {
        let Some(m) = &mut console.resources else { return };
        match line {
            LogLine::Joined { id, name, identifiers, temp, .. } => {
                m.runtime_mut().player_identifiers(*id, identifiers.clone()); // SixM v0.5: GetPlayerIdentifiers
                m.runtime_mut().player_joined_from(*id, name, *temp);
            }
            LogLine::Left { id, why, .. } => m.runtime_mut().player_dropped(*id, why),
            // FiveM's `onPlayerBucketChange(player, bucket, oldBucket)`: the player as a string, like GetPlayers gives.
            LogLine::Moved { id, from, to } => {
                let args = vec![ScriptValue::str(&id.to_string()), ScriptValue::Int(i64::from(*to)), ScriptValue::Int(i64::from(*from))];
                m.runtime_mut().trigger_player_event(*id, "onPlayerBucketChange", args);
            }
            // FiveM's `playerEnteredScope` and `playerLeftScope`: one table with both players as strings, and no `source`.
            LogLine::Scope { entered, id, of } => {
                let pair = |k, v: u8| (ScriptValue::str(k), ScriptValue::str(&v.to_string()));
                let data = ScriptValue::Table(vec![pair("player", *id), pair("for", *of)]);
                m.runtime_mut().trigger_event(SCOPE_EVENTS[usize::from(!entered)], vec![data]);
            }
            // SixM v0.3 (protocol 8): playerConnecting with deferrals, and the end of a join that never got in.
            LogLine::Connecting { temp, name, identifiers, .. } => m.runtime_mut().player_connecting(*temp, name, identifiers.clone()),
            // SixM (protocol 38): deferrals.presentCard's callback.
            LogLine::CardAnswer { temp, card, data } => m.runtime_mut().card_answered(*temp, *card, data),
            LogLine::ConnectEnded { temp, .. } => m.runtime_mut().connect_ended(*temp),
            // SixM v0.2 (protocol 7): `sixm:playerDied` (source = the dead player; killer's id or 0, weapon hash).
            LogLine::Died { id, killer, weapon } => {
                let args = vec![ScriptValue::Int(i64::from(*killer)), ScriptValue::Int(i64::from(*weapon as i32))];
                m.runtime_mut().trigger_player_event(*id, "sixm:playerDied", args);
            }
            _ => {}
        }
    }

    /// SixM v0.8: `sixm:cheatDetected(check, detail, action)` for server scripts, with `source` the player.
    pub fn cheat_event(&self, console: &mut Console<LuaRuntime>, d: &crate::anticheat::Detection) {
        console.cheat_judged(d); // SixM v0.6: on the player's record
        let Some(m) = &mut console.resources else { return };
        let args = vec![ScriptValue::str(d.check.name()), ScriptValue::str(&d.detail), ScriptValue::str(d.action.name())];
        m.runtime_mut().trigger_player_event(d.id, "sixm:cheatDetected", args);
    }

    /// SixM v0.6: player records (docs/sixm/player-records.md): warnings to players' games and their confirmations
    /// (`read`), new allowlist requests, and what scripts' handlers hear of it all.
    fn records_pump(&mut self, console: &mut Console<LuaRuntime>, server: &mut Server, read: Vec<crate::netevent::ScriptEventIn>, out: &mut Vec<String>) {
        use crate::records::Tell;
        use revived_net::proto::netevent::{pack, unpack, Arg, WARNING_EVENT, WARNING_GONE_EVENT};
        if let Some(m) = &mut console.resources {
            if !m.runtime().has_player_records() {
                m.runtime_mut().set_player_records(std::rc::Rc::new(ScriptRecords { records: console.records.clone(), access: console.access.clone() }));
            }
        }
        for (who, outcome, line) in std::mem::take(&mut console.audits) {
            if let Some(Ok(mut a)) = self.audit.as_ref().map(|a| a.lock()) {
                out.extend(a.record(unix_now(), &who, "command", outcome, &line));
            }
        }
        let asked = console.access.lock().map(|mut a| a.take_new_requests()).unwrap_or_default();
        let mut records = console.records.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for r in asked {
            out.push(format!("allowlist: {:?} ({}) asks for a place: `allowlist accept {}` or `allowlist refuse {}`", r.name, r.identifier, r.code, r.code));
            records.request_event("requested", &r, None);
        }
        for e in read {
            let action = match unpack(&e.payload).as_deref() {
                Ok([Arg::Str(id)]) => String::from_utf8_lossy(id).chars().filter(|c| !c.is_control()).take(16).collect(),
                _ => String::new(),
            };
            match records.confirm(e.source, &action) {
                Ok(()) => {
                    let who = records.who(e.source).map(|w| w.to_string()).unwrap_or_default();
                    out.push(format!("player records: #{} confirmed warning {action}", e.source));
                    if let Some(Ok(mut a)) = self.audit.as_ref().map(|a| a.lock()) {
                        out.extend(a.record(unix_now(), "server", "warning confirmed", crate::dashboard::audit::Outcome::Ok, &format!("{action} by {who}")));
                    }
                }
                // Also what is left of one undone a moment ago, so it is no sign of cheating.
                Err(why) => out.push(format!("player records: #{} can't confirm warning {action:?}: {why}", e.source)),
            }
        }
        for t in records.tick() {
            let str = |s: String| Arg::Str(s.into_bytes());
            let (id, name, args) = match t {
                Tell::Warning { id, action, by, reason } => (id, WARNING_EVENT, vec![str(action), str(by), str(reason)]),
                Tell::Gone { id, action } => (id, WARNING_GONE_EVENT, vec![str(action)]),
            };
            // One who has too much waiting gets it with the next reminder.
            let _ = server.trigger_client_event(EventTarget::Player(id), name, &pack(&args));
        }
        out.extend(records.take_log());
        let events = records.take_events();
        drop(records); // handlers may read them
        if let Some(m) = &mut console.resources {
            for (name, data) in events {
                m.runtime_mut().trigger_event(name, vec![data]);
            }
        }
    }

    /// SixM v0.6: screenshot requests from the console, players' answers and uploads (`crate::captures`). Each
    /// outcome is a log line and an audit record.
    fn captures_pump(&mut self, console: &mut Console<LuaRuntime>, server: &mut Server, internal: Vec<crate::netevent::ScriptEventIn>, out: &mut Vec<String>) {
        use crate::captures::Who;
        let uploads = self.assets.as_ref().map(|a| a.uploads());
        let uploads = uploads.as_deref();
        // A plain UDP proxy hides who plays, and a files address can be IPv6 for someone who plays over IPv4: then the
        // ticket itself, which only the player's encrypted session carries, has to do.
        let (proxies, elsewhere) = (self.proxies.clone(), self.files_elsewhere);
        let who = |console: &Console<LuaRuntime>, id: u8| {
            console.online().find(|(i, _)| *i == id).map(|(_, p)| Who {
                name: p.name.clone(),
                any_address: elsewhere || p.endpoint.parse::<std::net::SocketAddr>().is_ok_and(|a| proxies.contains(a.ip())),
                endpoint: p.endpoint.clone(),
                identifiers: p.identifiers.clone(),
            })
        };
        let mut notes = Vec::new();
        let online: std::collections::BTreeSet<u8> = console.online().map(|(id, _)| id).collect();
        self.captures.sync_players(&online, uploads, &mut notes);
        for e in &internal {
            let w = who(console, e.source);
            self.captures.internal_event(server, uploads, e, w, &mut notes);
        }
        for r in std::mem::take(&mut console.screenshots) {
            let w = who(console, r.id);
            notes.push(self.captures.request(server, uploads, &r, w));
        }
        notes.extend(self.captures.poll(uploads));
        for n in notes {
            out.push(n.line());
            if let Some(a) = &self.audit {
                let outcome = if n.ok { crate::dashboard::audit::Outcome::Ok } else { crate::dashboard::audit::Outcome::Failed };
                if let Ok(mut a) = a.lock() {
                    if let Some(e) = a.record(unix_now(), &n.operator, n.action, outcome, &n.detail) {
                        out.push(e);
                    }
                }
            }
        }
    }

    /// One main-loop pass. `now_ms` (the server clock) runs due threads when given. Returns lines
    /// for the server log.
    pub fn pump(&mut self, console: &mut Console<LuaRuntime>, server: &mut Server, now_ms: Option<u64>) -> Vec<String> {
        let mut out = Vec::new();
        self.sync_convars(console, server);
        // SixM: /info.json, /players.json and /dynamic.json (info_pages.rs).
        if let (Some(a), Some(now)) = (&self.assets, now_ms) {
            let now_us = now.saturating_mul(1000);
            if self.pages_at.is_none_or(|t| now_us.saturating_sub(t) >= crate::info_pages::EVERY_US) {
                self.pages_at = Some(now_us);
                a.pages().set(crate::info_pages::content(server, console, now_us));
            }
        }
        // SixM v0.3 (protocol 9): server scripts' voice natives reach the server's channels.
        if let Some(m) = &mut console.resources {
            if !m.runtime_mut().has_voice_host() {
                m.runtime_mut().set_voice_host(std::rc::Rc::new(crate::voice::ScriptVoice(server.voice_channels())));
            }
        }
        // SixM v0.3: with resources, scripts check joins (playerConnecting) before they reach the queue.
        let gate = console.resources.is_some();
        if gate != self.deferrals {
            self.deferrals = gate;
            server.set_deferrals(gate);
        }
        if let Some(now) = now_ms {
            self.now_us = self.now_us.max(now.saturating_mul(1000));
        }
        if let Some(m) = &mut console.resources {
            crate::script_world::sync_observations(m.runtime_mut(), server, self.now_us);
        }
        self.sync_ace(console, server);
        // Retire host-removed entities before any Lua dispatch, including HTTP handlers.
        if let Some(m) = &mut console.resources {
            self.world.retire_missing(m.runtime_mut(), server);
        }
        // SixM v0.4 (protocol 21): what scripts read as their latent events' progress.
        if let Some(m) = &mut console.resources {
            if m.runtime().has_latent() {
                m.runtime_mut().sync_latent(&server.latent_progress());
            }
        }
        // Players' network events. Without resources nobody registered them: they are dropped unseen.
        let incoming = server.take_script_events();
        // SixM v0.6: the runtime's own events (screenshots, crash reports) never reach scripts.
        let (internal, incoming): (Vec<_>, Vec<_>) = incoming.into_iter()
            .partition(|e| e.name.starts_with(sixm_lua::INTERNAL_EVENT_PREFIX) && !FUNCTION_EVENTS.contains(&e.name.as_str()));
        let (read, internal): (Vec<_>, Vec<_>) = internal.into_iter().partition(|e| e.name == revived_net::proto::netevent::WARNING_READ_EVENT);
        self.records_pump(console, server, read, &mut out);
        self.captures_pump(console, server, internal, &mut out);
        // SixM v0.4: HTTP requests for resources' handlers (a server without resources has none).
        if let Some(rx) = &self.http {
            while let Ok(req) = rx.try_recv() {
                match &mut console.resources {
                    Some(m) => m.runtime_mut().http_incoming(req),
                    None => {
                        let _ = req.reply.send(sixm_lua::HttpReply::text(404, "no handler: this server runs no resources"));
                    }
                }
            }
        }
        // SixM v0.2 (protocol 7): game events waiting for handlers. Without resources nobody can cancel them.
        let game = server.take_game_events();
        // SixM v0.4: plain chat lines wait for the stock `chat` resource while one registered
        // `_chat:messageEntered`; without it they are relayed as before.
        let chat = server.take_script_chat();
        let chat_hook = console.resources.as_ref().is_some_and(|m| m.runtime().is_net_event(CHAT_ENTERED));
        server.set_chat_to_scripts(chat_hook);
        if console.resources.is_none() {
            server.set_ambient_gate(false); // SixM v0.2: nobody handles entityCreating
            for ev in game {
                server.resolve_game_event(ev, false, now_ms.unwrap_or(0).saturating_mul(1000));
            }
            for (id, text) in chat {
                server.relay_chat(id, text);
            }
            return out;
        }
        if let (Some(now), Some(m)) = (now_ms, &mut console.resources) {
            m.runtime_mut().tick(now);
            self.enforce_limits(m, server, &mut out);
        }
        // Players' network events, in arrival order.
        for e in incoming {
            let Some(m) = &mut console.resources else { break };
            let rt = m.runtime_mut();
            // SixM v0.4 (protocol 33): functions that crossed the network, called, answered and let go.
            if e.name == FUNC_RESET_EVENT {
                rt.net_reset(e.source);
                continue;
            }
            if FUNCTION_EVENTS.contains(&e.name.as_str()) {
                if let Err(why) = rt.net_function(e.source, &e.name, &e.payload) {
                    self.malformed_events += 1;
                    out.push(format!("a function call or answer from player {} was refused: {why}", e.source));
                    server.report_cheat(e.source, crate::anticheat::Check::Events, format!("network function: {why}"), self.now_us);
                }
                continue;
            }
            if !rt.is_net_event(&e.name) {
                // Read all the same: the player is told that nobody here holds the functions in it.
                let _ = rt.net_args(e.source, &e.payload);
                self.unregistered_events += 1;
                out.push(format!("network event {} from player {} was dropped: no resource called RegisterNetEvent for it", e.name, e.source));
                // SixM v0.8: a client triggering events no resource listens for is probing (anticheat.rs).
                server.report_cheat(e.source, crate::anticheat::Check::Events, format!("sent unregistered network event {:?}", e.name), self.now_us);
                continue;
            }
            match rt.net_args(e.source, &e.payload) {
                Ok(args) => {
                    rt.trigger_net_event(e.source, &e.name, args);
                }
                Err(sixm_lua::NetArgsError::TooMany(why)) => {
                    out.push(format!("network event {} from player {} was dropped: {why}", e.name, e.source));
                }
                Err(sixm_lua::NetArgsError::Malformed(why)) => {
                    self.malformed_events += 1;
                    out.push(format!("network event {} from player {} was dropped: {why}", e.name, e.source));
                    server.report_cheat(e.source, crate::anticheat::Check::Events, format!("sent network event {:?} with malformed arguments", e.name), self.now_us);
                }
            }
        }
        // SixM v0.4: chat lines go to the chat resource as FiveM's client sends them: (author, color, message).
        if !chat.is_empty() {
            let names = server.player_names();
            for (id, text) in chat {
                let Some(m) = &mut console.resources else { break };
                let rt = m.runtime_mut();
                let Some((_, name)) = names.iter().find(|(p, _)| *p == id) else { continue };
                if !rt.is_net_event(CHAT_ENTERED) {
                    server.relay_chat(id, text);
                    continue;
                }
                let white = ScriptValue::Table((1..=3).map(|i| (ScriptValue::Int(i), ScriptValue::Int(255))).collect());
                rt.trigger_net_event(id, CHAT_ENTERED, vec![ScriptValue::str(name), white, ScriptValue::str(&text)]);
            }
        }
        // SixM v0.2 (protocol 7): handlers read the health and weapons the server holds now.
        if !game.is_empty() {
            if let Some(m) = &mut console.resources {
                crate::script_world::sync_combat(m.runtime_mut(), server);
            }
        }
        for ev in game {
            let Some(m) = &mut console.resources else { break };
            let rt = m.runtime_mut();
            // SixM v0.2 (protocol 26): a pickup scripts took away since, or take away while they are asked, stays
            // ungiven, although the server hears of that only after this loop.
            let there = |rt: &LuaRuntime| match &ev {
                crate::weapons::GameEvent::Pickup { bucket, pickup, .. } => rt.world_pickup_lies(*bucket, *pickup),
                _ => true,
            };
            let canceled = !there(rt) || {
                let (name, data) = crate::weapons::script_data(&ev);
                rt.trigger_game_event(ev.sender(), name, data)
            } || !there(rt);
            server.resolve_game_event(ev, canceled, self.now_us);
        }
        // SixM v0.2 (protocol 26): what was collected, with the reward given.
        let collected = server.take_pickups_collected();
        if let (Some(m), false) = (&mut console.resources, collected.is_empty()) {
            let rt = m.runtime_mut();
            crate::script_world::sync_combat(rt, server);
            for ev in collected {
                if let crate::weapons::GameEvent::Pickup { pickup, .. } = ev {
                    rt.world_pickup_taken(pickup);
                }
                rt.trigger_game_event(ev.sender(), "sixm:pickupCollected", crate::weapons::script_data(&ev).1);
            }
        }
        // SixM v0.2: a host's new NPCs and cars wait for `entityCreating` handlers while a resource has one.
        if let Some(m) = &mut console.resources {
            let rt = m.runtime_mut();
            server.set_ambient_gate(rt.has_handler("entityCreating"));
            for (bucket, c) in server.take_ambient_creating() {
                let e = &c.entity;
                let (sz, cw) = (f64::from(e.rot[2]), f64::from(e.rot[3]));
                // Vehicles carry a quaternion; peds' yaw sits in the same two slots (their x/y carry the activity).
                let heading = (2.0 * sz.atan2(cw)).to_degrees().rem_euclid(360.0) as f32;
                let kind = match e.kind {
                    revived_net::proto::AmbientKind::Ped => revived_net::proto::net_kind::PED,
                    revived_net::proto::AmbientKind::Vehicle => revived_net::proto::net_kind::VEHICLE,
                };
                let info = sixm_lua::EntityInfo { kind, model: e.model, pos: e.pos, heading, bucket, net_id: 0, owner: c.host, vehicle: None };
                let canceled = rt.ambient_creating(info, c.population_type());
                server.resolve_ambient_creating(bucket, &c, canceled);
            }
        }
        for _ in 0..MAX_ROUNDS {
            let mut busy = false;
            let Some(m) = &mut console.resources else { break };
            let rt = m.runtime_mut();
            // SixM v0.4: entities and routing buckets first, so state written to a new entity's bag finds it.
            let mut ops = rt.take_world_ops();
            let mut writes = rt.take_ordered_state_writes();
            busy |= !ops.is_empty() || !writes.is_empty();
            let moved = !ops.is_empty();
            // SixM: what a stopping resource last wrote to its saved entities comes before they are noted and go.
            let mut last: std::collections::BTreeMap<u32, Vec<_>> = ops.iter().filter_map(|op| if let WorldOp::Release { handle } = op { Some((*handle, Vec::new())) } else { None }).collect();
            if !last.is_empty() {
                let (going, rest): (Vec<_>, Vec<_>) = writes.into_iter().partition(|w| matches!(w.write.bag, Bag::Entity(h) if last.contains_key(&h)));
                writes = rest;
                for w in going {
                    if let Bag::Entity(h) = w.write.bag {
                        last.entry(h).or_default().push(w);
                    }
                }
                for op in std::mem::take(&mut ops) {
                    if let WorldOp::Release { handle } = op {
                        // All before it first: the entity may be made there.
                        out.extend(self.world.apply_ops(std::mem::take(&mut ops), rt, server, self.now_us));
                        self.state_writes(last.remove(&handle).unwrap_or_default(), rt, server, &mut out);
                    }
                    ops.push(op);
                }
            }
            out.extend(self.world.apply_ops(ops, rt, server, self.now_us));
            if moved { crate::script_world::sync_observations(rt, server, self.now_us); }
            self.state_writes(writes, rt, server, &mut out);
            self.world.save_fresh(server); // SixM: with the state just written
            while let Ok(c) = self.changes.try_recv() {
                busy = true;
                let bag = match c.bag {
                    BagId::Global => Bag::Global,
                    BagId::Player(id) => {
                        // The callback can be queued across a true departure and numeric ID reuse.
                        // Check the occupation across all buckets: a move is not a departure.
                        if !server.worlds().any(|(_, world)| world.players.get(&id)
                            .is_some_and(|player| Some(player.occupation) == c.occupation))
                        {
                            continue;
                        }
                        Bag::Player(id)
                    }
                    BagId::Entity(_) => {
                        // A move changes the wire location, not the accepted change's identity.
                        let Some(handle) = c.occupation.and_then(|identity| self.world.live_script_handle(identity, server)) else {
                            continue;
                        };
                        if !rt.has_script_entity(handle) { continue }
                        Bag::Entity(handle)
                    }
                };
                rt.state_changed(bag, &c.key, c.value.as_ref().map(ScriptValue::from_state), c.replicated);
            }
            // SixM v0.5: DropPlayer, applied by the caller with the console's kicks.
            for (id, reason) in rt.take_drops() {
                busy = true;
                let reason = crate::admin::clean_reason(&reason); // no control characters in the log; 200 bytes
                let why = if reason.is_empty() { "dropped by a script".to_string() } else { format!("dropped by a script: {reason}") };
                console.drops.push(crate::console::Drop { id, reason, why });
            }
            let rt = console.resources.as_mut().expect("checked above").runtime_mut();
            let joined = rt.take_joined();
            if !joined.is_empty() {
                busy = true;
                hand_over(console, server, &joined, &mut out);
            }
            let rt = console.resources.as_mut().expect("checked above").runtime_mut();
            for e in rt.take_client_events() {
                busy = true;
                // SixM v0.6: runtime-owned names (screenshot requests...) can't be sent by scripts.
                if e.name.starts_with(sixm_lua::INTERNAL_EVENT_PREFIX) && !e.out.is_internal() {
                    out.push(format!("[{}] TriggerClientEvent {} was not sent: names starting {} belong to SixM", e.resource, e.name, sixm_lua::INTERNAL_EVENT_PREFIX));
                    continue;
                }
                let target = match e.target {
                    sixm_lua::ClientEventTarget::All => EventTarget::All,
                    sixm_lua::ClientEventTarget::Player(id) => EventTarget::Player(id),
                    sixm_lua::ClientEventTarget::Bucket(bucket) => EventTarget::Bucket(bucket),
                };
                let sent = match e.latent {
                    Some(l) => server.send_latent_client_event(target, l.id, &e.name, e.payload, l.bps),
                    None => server.send_client_event(target, &e.name, &e.payload),
                };
                let internal = e.out.is_internal();
                rt.net_sent(e.out, sent.as_deref().unwrap_or_default());
                // A function's caller hears that it couldn't be asked; an answer to a player who left matters to nobody.
                if let (Err(why), false) = (sent, internal) {
                    let who = match e.target {
                        sixm_lua::ClientEventTarget::All => "everyone".to_owned(),
                        sixm_lua::ClientEventTarget::Player(id) => format!("player {id}"),
                        sixm_lua::ClientEventTarget::Bucket(bucket) => format!("bucket {bucket}"),
                    };
                    let helper = if matches!(e.target, sixm_lua::ClientEventTarget::Bucket(_)) {
                        "SixM.TriggerBucketClientEvent"
                    } else if e.latent.is_some() { "TriggerLatentClientEvent" } else { "TriggerClientEvent" };
                    out.push(format!("[{}] {helper} {} to {who} was not sent: {why}", e.resource, e.name));
                }
            }
            for id in rt.take_latent_cancels() {
                server.cancel_latent(id);
            }
            // SixM v0.3: deferral progress and verdicts.
            for o in rt.take_connect_outcomes() {
                busy = true;
                match o {
                    ConnectOutcome::Update { temp, text } => {
                        server.connect_update(temp, &text);
                    }
                    ConnectOutcome::Card { temp, json, text } => {
                        server.connect_card(temp, json, &text);
                    }
                    ConnectOutcome::Done { temp, verdict } => {
                        if let Err(why) = &verdict {
                            out.push(format!("connecting player {temp} was refused by scripts: {}", crate::admin::clean_reason(why)));
                        }
                        server.connect_done(temp, verdict, self.now_us);
                    }
                }
            }
            let calls = rt.take_console_calls();
            busy |= !calls.is_empty();
            for call in calls {
                match call {
                    ConsoleCall::Line { resource, line } => {
                        let shown = console.shown(&line); // a convar's value may be a secret
                        for l in console.run(Source::Script(&resource), &line) {
                            out.push(format!("[{resource}] ExecuteCommand {shown:?}: {l}"));
                        }
                        self.sync_ace(console, server); // before any other script checks
                    }
                    ConsoleCall::Resource { resource, verb, name } => {
                        let what = if verb == "start" { "StartResource" } else { "StopResource" };
                        out.extend(console.script_resource(verb, &name).iter().map(|l| format!("[{resource}] {what} {name:?}: {l}")));
                    }
                    ConsoleCall::SetConvar { resource, kind, name, value } => {
                        let (kind, what) = match kind {
                            ConvarKind::Server => (Kind::Server, "SetConvar"),
                            ConvarKind::Replicated => (Kind::Replicated, "SetConvarReplicated"),
                            ConvarKind::ServerInfo => (Kind::ServerInfo, "SetConvarServerInfo"),
                        };
                        out.extend(console.script_convar(kind, &name, &value).iter().map(|l| format!("[{resource}] {what} {name:?}: {l}")));
                    }
                }
            }
            // SixM v0.6: SixM.WarnPlayer and its kin, by whom the script says.
            let done = console.resources.as_mut().map(|m| m.runtime_mut().take_moderation()).unwrap_or_default();
            busy |= !done.is_empty();
            for d in done {
                out.extend(console.run_for(&d.resource, d.author.as_deref(), &d.line).iter().map(|l| format!("[{}] {l}", d.resource)));
            }
            if !busy {
                break;
            }
        }
        self.saved_entities(console, server, &mut out);
        if let Some(m) = &mut console.resources {
            self.world.sync(m.runtime_mut(), server);
            let audits = m.runtime_mut().take_audits();
            self.record_audits(server, audits, &mut out);
            out.extend(m.runtime_mut().take_log().iter().map(ToString::to_string));
        }
        self.sync_convars(console, server); // before the resources that read them
        self.sync_client_resources(console, server, &mut out);
        // SixM v0.4: running resources' files and stream/ folders for players to download.
        if let (Some(a), Some(m)) = (&mut self.assets, &console.resources) {
            let sent = |r: &&sixm_resources::Resource| !r.manifest.as_ref().is_some_and(|m| m.server_only);
            let running = m.running().into_iter().filter_map(|n| Some((m.deployed(n).filter(sent)?.clone(), m.start_seq(n)?))).collect();
            a.sync(m.runtime().root(), running);
            out.extend(a.take_log());
        }
        server.set_script_commands(console.script_commands());
        out
    }

    fn state_writes(&self, writes: Vec<sixm_lua::QueuedStateWrite>, rt: &mut LuaRuntime, server: &mut Server, out: &mut Vec<String>) {
        for pending in writes {
            let scoped = pending.is_scoped_entity_write();
            if scoped && !rt.admits_scoped_entity_write(&pending) {
                continue;
            }
            let w = pending.write;
            let (bucket, bag) = match w.bag {
                Bag::Global => (0, BagId::Global),
                Bag::Player(id) => (0, BagId::Player(id)),
                Bag::Entity(handle) => {
                    let Some((bucket, id)) = self.world.live_entity(handle, server) else {
                        rt.world_entity(handle, None);
                        continue;
                    };
                    (bucket, BagId::Entity(id))
                }
            };
            let value = w.value.as_ref().and_then(|v| v.to_state().ok());
            if let Err(code) = server.set_state(bucket, bag, &w.key, value, w.replicated) {
                out.push(format!("[{}] state bag write {}.{} refused (code {code})", w.resource, w.bag, w.key));
                if !scoped {
                    let now = server.state(bucket, bag, &w.key).map(|e| ScriptValue::from_state(&e.value));
                    rt.set_state_value(w.bag, &w.key, now);
                }
            }
        }
    }

    /// SixM: the saved entities' turn (docs/sixm/saved-entities.md): what the operator asked, and what changed.
    fn saved_entities(&mut self, console: &mut Console<LuaRuntime>, server: &Server, out: &mut Vec<String>) {
        for ask in std::mem::take(&mut console.saved_entities) {
            match ask {
                None => out.extend(self.world.saved.report()),
                Some(resource) => {
                    self.world.saved.forget(&resource, None);
                    if let Some(m) = &mut console.resources {
                        m.runtime_mut().world_unsaved(&resource, None);
                    }
                    out.push(format!("saved entities: nothing of {resource} is saved any more"));
                }
            }
        }
        out.extend(self.world.autosave(server, self.now_us));
    }

    /// SixM: after the resources stopped, as the server stops: their saved entities as they were, on the disk.
    pub fn finish(&mut self, console: &mut Console<LuaRuntime>, server: &mut Server) -> Vec<String> {
        let mut out = self.pump(console, server, None);
        out.extend(self.world.saved.finish());
        out.extend(console.records.lock().unwrap_or_else(std::sync::PoisonError::into_inner).finish());
        out
    }

    /// SixM: warns about resources that stay over their time or memory budget, and stops those that go on
    /// (docs/sixm/resource-limits.md). What `required_resource(s)` name keeps running, with the warnings.
    fn enforce_limits(&self, m: &mut sixm_resources::Manager<LuaRuntime>, server: &Server, out: &mut Vec<String>) {
        use crate::dashboard::audit::Outcome;
        for n in m.runtime_mut().take_limit_notices() {
            if !m.is_running(&n.resource) {
                continue; // stopped a moment ago, with a resource it depends on
            }
            if !n.stop {
                out.push(format!("resources: WARNING: {n}"));
                continue;
            }
            let required: Vec<&str> = server.config().required_names().collect();
            let outcome = match m.stop_over_limit(&n.resource, &required) {
                Ok(done) => {
                    out.push(format!("resources: {n}; stopping it (`ensure {}` starts it again)", n.resource));
                    out.extend(done.events.iter().map(|e| format!("resources: {e}")));
                    Outcome::Ok
                }
                Err(why) => {
                    out.push(format!("resources: WARNING: {n}; not stopped: {why}"));
                    Outcome::Denied
                }
            };
            if let Some(Ok(mut a)) = self.audit.as_ref().map(|a| a.lock()) {
                out.extend(a.record(unix_now(), "resource limits", "stop resource", outcome, &n.to_string()));
            }
        }
    }

    /// SixM v0.6: gives `IsPlayerAceAllowed` a fresh copy of the access list when it or the players changed.
    fn sync_ace(&mut self, console: &mut Console<LuaRuntime>, server: &Server) {
        let Some(m) = &mut console.resources else { return };
        let key = (console.perms.revision(), server.player_names());
        if self.ace_key.as_ref() == Some(&key) {
            return;
        }
        let perms = &console.perms;
        let view = AceView { acl: perms.acl().clone().into(), held: key.1.iter().map(|(id, name)| (*id, perms.principals(name))).collect() };
        m.runtime_mut().set_ace_check(Some(std::rc::Rc::new(view)));
        self.ace_key = Some(key);
    }

    /// SixM v0.6: `SixM.AuditLog` records into the audit log, under the resource's name and the player's name and
    /// identifier, and into the server log.
    fn record_audits(&self, server: &Server, audits: Vec<sixm_lua::ScriptAudit>, out: &mut Vec<String>) {
        use crate::dashboard::audit::Outcome;
        for a in audits {
            let operator = if a.player == 0 {
                format!("script:{}", a.resource)
            } else {
                let name = server.player_names().into_iter().find(|(id, _)| *id == a.player).map(|(_, n)| n).unwrap_or_default();
                let sixm = server.identifiers(a.player).and_then(|ids| ids.iter().find(|i| i.starts_with("sixm:")).cloned());
                match sixm {
                    Some(i) => format!("player:{name} #{} {i}", a.player),
                    None => format!("player:{name} #{}", a.player),
                }
            };
            let action = format!("{} {}", a.resource, a.action);
            let outcome = match a.outcome {
                sixm_lua::AuditOutcome::Ok => Outcome::Ok,
                sixm_lua::AuditOutcome::Denied => Outcome::Denied,
                sixm_lua::AuditOutcome::Failed => Outcome::Failed,
            };
            let detail = crate::dashboard::audit::redact(&a.detail);
            out.push(format!("audit: {operator} {action} {}: {detail}", outcome.name()));
            if let Some(audit) = &self.audit {
                if let Ok(Some(e)) = audit.lock().map(|mut l| l.record(unix_now(), &operator, &action, outcome, &detail)) {
                    out.push(e);
                }
            }
        }
    }

    /// SixM v0.4 (protocol 28): gives the server the convars players may read and its public details, when any changed.
    fn sync_convars(&mut self, console: &Console<LuaRuntime>, server: &mut Server) {
        let vars = &console.convars;
        let limits = (vars.revision() != self.convars_at || console.blocked_events != self.blocked_at).then(|| crate::limiters::Limits::of(vars, console.blocked_events));
        if let Some(limits) = limits {
            self.blocked_at = console.blocked_events;
            server.set_limits(limits);
        }
        if vars.revision() != self.convars_at {
            self.convars_at = vars.revision();
            server.set_client_convars(vars.replicated().map(|c| (c.name.as_str(), c.value.as_str())), self.now_us);
            server.set_info_vars(vars.server_info().map(|c| (c.name.clone(), c.value.clone())).collect());
        }
    }

    /// SixM v0.4 (protocol 6): gives the server the running resources with client or shared scripts, in start
    /// order, when that set changed (a start, stop or restart). A resource's files are read once per copy: an earlier
    /// copy that came back sends what it sent before, and a start elsewhere reads nothing of it.
    fn sync_client_resources(&mut self, console: &Console<LuaRuntime>, server: &mut Server, out: &mut Vec<String>) {
        let Some(m) = &console.resources else { return };
        let has_client = |r: &sixm_resources::Resource| {
            (!r.client_scripts.is_empty() || !r.shared_scripts.is_empty()) && !r.manifest.as_ref().is_some_and(|m| m.server_only)
        };
        let sig: Vec<(String, u64)> = m
            .running()
            .into_iter()
            .filter(|n| m.deployed(n).is_some_and(has_client))
            .filter_map(|n| Some((n.to_string(), m.start_seq(n)?)))
            .collect();
        if sig == self.client_sig {
            return;
        }
        let root = m.runtime().root().to_path_buf();
        let mut known = std::mem::take(&mut self.client_files);
        let mut list = Vec::new();
        for (name, epoch) in &sig {
            let (Some(r), Some(copy)) = (m.deployed(name), m.copy_id(name)) else { continue };
            let (_, files) = known.remove(name).filter(|(c, _)| *c == copy).unwrap_or_else(|| (copy, read_client_files(&root, r)));
            match &files {
                Err(why) => out.push(format!("[{name}] client scripts not sent to players: {why}")),
                Ok(files) => {
                    let (exports, provides) = r.manifest.as_ref().map(|m| {
                        (m.exports(sixm_resources::ScriptKind::Client).into_iter().map(str::to_string).collect(), m.provides.clone())
                    }).unwrap_or_default();
                    list.push(ClientResource { name: name.clone(), epoch: *epoch, files: files.clone(), exports, provides });
                }
            }
            self.client_files.insert(name.clone(), (copy, files));
        }
        for (name, why) in server.set_client_resources(list) {
            out.push(format!("[{name}] client scripts not sent to players: {why}"));
        }
        self.client_sig = sig;
    }
}

/// The scripts of `r` players run, shared ones first, or why one can't be read.
fn read_client_files(root: &std::path::Path, r: &sixm_resources::Resource) -> Result<Vec<sixm_resources::Source>, String> {
    let dir = root.join(&r.path);
    r.shared_scripts.iter().chain(&r.client_scripts).map(|f| {
        let read = if f.starts_with('@') {
            r.read_script(root, f, revived_net::proto::resource::MAX_BLOB as u64)
        } else {
            std::fs::read(dir.join(f)).map_err(|e| e.to_string())
        };
        read.map(|b| (f.clone(), b.into())).map_err(|e| format!("can't read {f}: {e}"))
    }).collect()
}
