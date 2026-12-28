//! B127 part 2 (ROADMAP P3.1): roles and named permission nodes, checked by the server before it acts on or
//! relays any trainer or admin request. Rate-limited and logged.
//!
//! - **Roles**, highest first: `host`, `admin`, `moderator`, `player`, `guest`. A higher role has every node of
//!   the roles below it by default ([`default_nodes`]).
//! - **Nodes** are dotted names from [`NODES`] (`trainer.vehicle.spawn`, `players.kick`, `world.weather`, ...).
//!   A grant may end in `.*` (`trainer.self.*`) or be `*` (everything).
//! - **Who has which role** (revived-server.toml; names are matched without case):
//!   ```toml
//!   host = "Peyton"                      # the server's owner: every node
//!   admins = "Choccy, Sam"
//!   moderators = "Kim"
//!   guests = ""                          # named guests (e.g. someone muted from the trainer)
//!   default_role = "player"              # everyone else; "guest" for a locked-down public server
//!   nodes.player = "-trainer.vehicle.*, +trainer.self.god"   # change a role's defaults: + adds, - removes
//!   ```
//!   `nodes.<role>` entries apply in order on top of the defaults; start with `-*` to build a role from nothing.
//!   A node name that isn't in [`NODES`] (or a wildcard that matches none) is a config error, so typos show.
//! - **Rate limit** ([`Perms::check`]): every request spends one token from the player's bucket
//!   ([`BURST`] tokens, refilled at [`REFILL_PER_S`]/s); heavy nodes also have a per-node cooldown
//!   ([`cooldown_us`]). The host is never rate-limited.
//! - **Log**: every decision goes into a ring of the last [`LOG_LEN`] ([`Perms::log`]) and the counters
//!   ([`PermStats`]), for the server's console and its status line.
//! - **Roles at runtime**: `/role NAME ROLE` (node `players.role`) sets a role below your own on a player below
//!   your own, until they leave. `/role` and `/perms` show your own. [`Perms::command`] answers them like
//!   pvp.rs does for `/pvp`.
//!
//! - **ACE** (v0.3, [`ace`]): every check above is answered by a FiveM-style access control list. The roles and
//!   `nodes.<role>` lines become `group.<role>` principals with `allow` entries, named players become
//!   `name.<name>` principals inheriting their role's group, and everyone else holds `group.<default_role>`.
//!   `ace = "add_ace group.vip trainer.self.god allow"` lines (any number, in order) add entries and
//!   inheritance on top, with deny winning. The server console runs the same commands at runtime
//!   ([`Perms::console`]). A player's role is the highest `group.<role>` its name inherits.
//!
//! Identity (SixM v0.3): every player also holds its proven `identifier.sixm:...` and `identifier.ip:...`
//! principals ([`Perms::bind`]), so `add_principal identifier.sixm:<hex> group.admin` gives a role to a key, not a
//! name. Name-based roles still work, with a start-up warning ([`Perms::name_grants`]). ACE commands are
//! still refused from chat (no remote admin yet).
//!
//! `/role` and `/perms` reach the live server through [`crate::console::Console::run`]. This module is declared from
//! config.rs.

use std::collections::{HashMap, VecDeque};

use crate::pvp::Reply;

#[path = "ace.rs"]
pub mod ace;

use ace::{name_principal, player_principal, resource_principal, Acl};

/// Every node the server knows. Config grants must name one of these (or a wildcard that matches one).
pub const NODES: &[&str] = &[
    // P3.4 self
    "trainer.self.heal",
    "trainer.self.armor",
    "trainer.self.god",
    "trainer.self.wanted",
    "trainer.self.model",
    "trainer.self.outfit",
    "trainer.self.noclip",
    // P3.5 vehicles
    "trainer.vehicle.spawn",
    "trainer.vehicle.repair",
    "trainer.vehicle.delete",
    "trainer.vehicle.colour",
    // P3.6 weapons
    "trainer.weapon.give",
    "trainer.weapon.ammo",
    "trainer.weapon.remove",
    // P3.7 teleport
    "trainer.teleport.waypoint",
    "trainer.teleport.player",
    "trainer.teleport.place",
    "trainer.teleport.coords",
    "trainer.teleport.back",
    // P3.8 world (changes everyone's game)
    "world.time",
    "world.weather",
    "world.density",
    // admin
    "players.kick",
    "players.ban",
    "players.mute",
    "players.role",
    "server.config",
    // SixM v0.6: addresses in the ban list (docs/sixm/player-records.md)
    "players.ip",
    // SixM v0.6: the stock in-game admin menu (resources/[sixm]/adminmenu, docs/sixm/admin-menu.md)
    "adminmenu.open",
    "adminmenu.spectate",
    "adminmenu.goto",
    "adminmenu.bring",
    "adminmenu.heal",
    "adminmenu.revive",
    "adminmenu.freeze",
    "adminmenu.noclip",
    "adminmenu.records", // SixM v0.6: docs/sixm/player-records.md, as the next three
    "adminmenu.note",
    "adminmenu.undo",
    "adminmenu.allowlist",
    "adminmenu.warn",
    "adminmenu.kick",
    "adminmenu.ban",
    "adminmenu.screenshot", // SixM v0.6: docs/sixm/screenshots.md
    "adminmenu.announce",
    "adminmenu.weather",
    "adminmenu.time",
];


/// What SixM's own resources run with `ExecuteCommand`. Added before `server.cfg`, which may take it away again
/// (`remove_ace`).
pub const STOCK_ACES: &[&str] = &[
    "add_ace resource.adminmenu command.ban allow",
    "add_ace resource.adminmenu command.unban allow",
    "add_ace resource.adminmenu command.clientkick allow",
    "add_ace resource.adminmenu command.player.find allow",
    "add_ace resource.adminmenu command.player.show allow",
    "add_ace resource.adminmenu command.player.note allow",
    "add_ace resource.adminmenu command.player.warn allow",
    "add_ace resource.adminmenu command.player.undo allow",
    "add_ace resource.adminmenu command.allowlist.requests allow",
    "add_ace resource.adminmenu command.screenshot allow",
    "add_ace resource.mapmanager command.restart allow",
];

/// Tokens a player starts with (and the most it saves up).
pub const BURST: f64 = 10.0;
/// Tokens back per second.
pub const REFILL_PER_S: f64 = 2.0;
/// Decisions kept in [`Perms::log`].
pub const LOG_LEN: usize = 256;

/// Extra per-node wait between two granted uses, for requests that make things or change everyone's game.
pub fn cooldown_us(node: &str) -> u64 {
    match node {
        "trainer.vehicle.spawn" => 2_000_000,
        "world.time" | "world.weather" | "world.density" => 3_000_000,
        "players.kick" | "players.ban" | "players.role" => 1_000_000,
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    Guest,
    #[default]
    Player,
    Moderator,
    Admin,
    Host,
}

impl Role {
    pub const ALL: [Role; 5] = [Role::Guest, Role::Player, Role::Moderator, Role::Admin, Role::Host];

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "guest" => Some(Role::Guest),
            "player" => Some(Role::Player),
            "moderator" | "mod" => Some(Role::Moderator),
            "admin" => Some(Role::Admin),
            "host" => Some(Role::Host),
            _ => None,
        }
    }

    /// The role's ACE principal, `group.<role>`.
    pub fn group(self) -> String {
        format!("group.{}", self.name())
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::Guest => "guest",
            Role::Player => "player",
            Role::Moderator => "moderator",
            Role::Admin => "admin",
            Role::Host => "host",
        }
    }
}

/// A role's nodes before `nodes.<role>` changes them. Each role adds to the one below it.
pub fn default_nodes(role: Role) -> Vec<String> {
    let own: &[&str] = match role {
        Role::Guest => &[],
        // Free roam: fix yourself and your car, get around. No god, noclip, wanted, spawning or world changes.
        Role::Player => &[
            "trainer.self.heal",
            "trainer.self.armor",
            "trainer.self.model",
            "trainer.self.outfit",
            "trainer.vehicle.repair",
            "trainer.vehicle.colour",
            "trainer.weapon.ammo",
            "trainer.teleport.waypoint",
            "trainer.teleport.place",
            "trainer.teleport.back",
        ],
        Role::Moderator => &[
            "trainer.vehicle.*",
            "trainer.weapon.*",
            "trainer.teleport.*",
            "players.kick",
            "players.mute",
            "adminmenu.open",
            "adminmenu.spectate",
            "adminmenu.goto",
            "adminmenu.freeze",
            "adminmenu.records",
            "adminmenu.note",
            "adminmenu.undo",
            "adminmenu.allowlist",
            "adminmenu.warn",
            "adminmenu.kick",
            "adminmenu.ban",
            "adminmenu.screenshot",
        ],
        Role::Admin => &["trainer.*", "world.*", "players.*", "adminmenu.*"],
        Role::Host => &["*"],
    };
    let mut v = match role {
        Role::Guest => Vec::new(),
        r => default_nodes(Role::ALL[r as usize - 1]),
    };
    v.extend(own.iter().map(|s| s.to_string()));
    v
}

/// `grant` covers `node`: equal, `*`, or a `prefix.*` that `node` starts with.
pub fn covers(grant: &str, node: &str) -> bool {
    grant == "*" || grant == node || grant.strip_suffix(".*").is_some_and(|p| node.len() > p.len() && node.starts_with(p) && node.as_bytes()[p.len()] == b'.')
}

/// A grant names a known node, or a wildcard that matches at least one.
pub fn known(grant: &str) -> bool {
    NODES.iter().any(|n| covers(grant, n))
}

/// The roles part of revived-server.toml.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RolesConfig {
    pub default_role: Role,
    /// Lower-case name -> role, for named players.
    pub named: HashMap<String, Role>,
    /// Each role's grants after `nodes.<role>` (index = `Role as usize`).
    pub nodes: [Vec<String>; 5],
    /// v0.3: `ace = "..."` lines (add_ace, remove_ace, add_principal, remove_principal), applied in order after
    /// the roles.
    pub aces: Vec<String>,
}

impl Default for RolesConfig {
    fn default() -> Self {
        Self { default_role: Role::Player, named: HashMap::new(), nodes: Role::ALL.map(default_nodes), aces: Vec::new() }
    }
}

impl RolesConfig {
    /// `key` belongs to the roles part of revived-server.toml.
    pub fn is_key(key: &str) -> bool {
        matches!(key, "host" | "admins" | "moderators" | "guests" | "default_role" | "ace") || key.starts_with("nodes.")
    }

    /// One revived-server.toml key, already unquoted. `Ok(false)`: not a roles key.
    pub fn set(&mut self, key: &str, value: &str) -> Result<bool, String> {
        let names = |v: &str| v.split(',').map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty()).collect::<Vec<_>>();
        let role = match key {
            "host" => Role::Host,
            "admins" => Role::Admin,
            "moderators" => Role::Moderator,
            "guests" => Role::Guest,
            "ace" => {
                let line = value.trim();
                let cmd = line.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
                if !matches!(cmd.as_str(), "add_ace" | "remove_ace" | "add_principal" | "remove_principal") {
                    return Err(format!("ace: expected add_ace, remove_ace, add_principal or remove_principal, got {line:?}"));
                }
                self.aces.push(line.to_string());
                if let Err(e) = self.acl() {
                    self.aces.pop();
                    return Err(format!("ace: {e}"));
                }
                return Ok(true);
            }
            "default_role" => {
                let r = Role::parse(value.trim()).ok_or_else(|| format!("default_role: {value:?} is not a role"))?;
                if r >= Role::Admin {
                    return Err("default_role: must be guest, player or moderator".into());
                }
                self.default_role = r;
                return Ok(true);
            }
            k => {
                let Some(r) = k.strip_prefix("nodes.") else { return Ok(false) };
                let r = Role::parse(r).ok_or_else(|| format!("{k}: {r:?} is not a role"))?;
                let list = &mut self.nodes[r as usize];
                for e in value.split(',').map(str::trim).filter(|e| !e.is_empty()) {
                    let (add, g) = match e.as_bytes()[0] {
                        b'-' => (false, e[1..].trim()),
                        b'+' => (true, e[1..].trim()),
                        _ => (true, e),
                    };
                    if !known(g) {
                        return Err(format!("{k}: unknown node {g:?}"));
                    }
                    if add {
                        if !list.iter().any(|x| x == g) {
                            list.push(g.to_string());
                        }
                    } else {
                        // Removing takes every grant the removed one covers, and a wider grant that covers it is
                        // narrowed: "-trainer.vehicle.spawn" on "trainer.*" keeps the rest of trainer.*.
                        let wider: Vec<String> = list.iter().filter(|x| covers(x, g) && !covers(g, x)).cloned().collect();
                        list.retain(|x| !covers(g, x) && !wider.contains(x));
                        for w in wider {
                            for n in NODES.iter().filter(|n| covers(&w, n) && !covers(g, n)) {
                                if !list.iter().any(|x| covers(x, n)) {
                                    list.push(n.to_string());
                                }
                            }
                        }
                    }
                }
                return Ok(true);
            }
        };
        for n in names(value) {
            if revived_net::proto::MAX_NAME < n.len() {
                return Err(format!("{key}: name {n:?} is too long"));
            }
            self.named.insert(n, role);
        }
        Ok(true)
    }

    pub fn role_of(&self, name: &str) -> Role {
        self.named.get(&name.to_ascii_lowercase()).copied().unwrap_or(self.default_role)
    }

    pub fn allows(&self, role: Role, node: &str) -> bool {
        self.nodes[role as usize].iter().any(|g| covers(g, node))
    }

    /// The access control list these settings make: each role's grants as `group.<role>` allow entries, each
    /// named player inheriting its role's group, then the `ace` lines in order. `Err`: the first `ace` line that
    /// doesn't apply.
    pub fn acl(&self) -> Result<Acl, String> {
        let mut acl = Acl::default();
        for r in Role::ALL {
            for g in &self.nodes[r as usize] {
                for o in grant_objects(g) {
                    acl.add_ace(&r.group(), o, ace::Access::Allow)?;
                }
            }
        }
        let mut named: Vec<_> = self.named.iter().collect();
        named.sort(); // the same list for the same config, whatever the map's order
        for (n, r) in named {
            acl.add_principal(&name_principal(n), &r.group())?;
        }
        for line in &self.aces {
            acl.command(line).map_err(|e| format!("{line:?}: {e}"))?;
        }
        Ok(acl)
    }
}

/// The ACE objects a legacy grant stands for: `trainer.*` is `trainer`, and `*` is every top-level object in
/// [`NODES`] (ACE has no wildcard).
fn grant_objects(g: &str) -> Vec<&str> {
    if g == "*" {
        let mut roots: Vec<&str> = NODES.iter().map(|n| n.split('.').next().unwrap_or(n)).collect();
        roots.dedup();
        roots
    } else {
        vec![g.strip_suffix(".*").unwrap_or(g)]
    }
}

/// Why a request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    /// The player's role doesn't have the node.
    NoNode,
    /// The node isn't in [`NODES`] (a client sending something the server doesn't know).
    UnknownNode,
    /// Out of tokens.
    RateLimited,
    /// The node's cooldown hasn't run out (microseconds left).
    Cooldown(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub at_us: u64,
    pub name: String,
    pub role: Role,
    pub node: String,
    pub result: Result<(), Denied>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PermStats {
    pub granted: u64,
    pub no_node: u64,
    pub unknown_node: u64,
    pub rate_limited: u64,
    pub cooldown: u64,
}

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    at_us: u64,
}

#[derive(Debug, Default)]
pub struct Perms {
    pub cfg: RolesConfig,
    /// The live list: built from `cfg`, then changed by `/role` and the console until restart.
    acl: Acl,
    buckets: HashMap<String, Bucket>,
    /// (lower-case name, node) -> last granted use.
    last_use: HashMap<(String, String), u64>,
    log: VecDeque<LogEntry>,
    pub stats: PermStats,
    /// SixM v0.3: lower-case name -> the `identifier.<type>:<value>` principals of the player playing under it now
    /// ([`Perms::bind`]). Names are unique on a server, so the name finds the identity.
    identities: HashMap<String, Vec<String>>,
    /// Lower-case name -> the server ID of the player playing under it now ([`Perms::seat`]).
    seats: HashMap<String, u8>,
    /// Lower-case name -> the role groups its name had before `/role` changed them, until the player leaves.
    role_moves: HashMap<String, Vec<String>>,
    /// SixM v0.6: raised by every change to the list, roles or bound identities ([`Perms::revision`]).
    rev: u64,
}

impl Perms {
    /// Config::parse has already applied every `ace` line, so this only fails for a config built by hand; then
    /// the lines from the first failing one on are left out and the error is returned with the rest.
    pub fn new(cfg: RolesConfig) -> Self {
        Self::new_checked(cfg).0
    }

    /// [`Perms::new`], with the error for the first `ace` line left out, if any.
    pub fn new_checked(mut cfg: RolesConfig) -> (Self, Option<String>) {
        match cfg.acl() {
            Ok(acl) => (Self { cfg, acl, ..Default::default() }, None),
            Err(e) => {
                // Keep the lines before the first that fails.
                let lines = std::mem::take(&mut cfg.aces);
                for l in lines {
                    cfg.aces.push(l);
                    if cfg.acl().is_err() {
                        cfg.aces.pop();
                        break;
                    }
                }
                // The roles alone always apply: their names and nodes were checked when they were set.
                let acl = cfg.acl().unwrap_or_default();
                (Self { cfg, acl, ..Default::default() }, Some(e))
            }
        }
    }

    /// SixM v0.6: changes whenever an answer of [`Perms::ace_allowed`] may have (the list, a role or a bound
    /// identity changed), so a copy of the answers knows when it is stale.
    pub fn revision(&self) -> u64 {
        self.rev
    }

    /// The live access control list.
    pub fn acl(&self) -> &Acl {
        &self.acl
    }

    /// The highest role whose group `name` inherits, or the default role.
    pub fn role(&self, name: &str) -> Role {
        self.named_role(name).unwrap_or(self.cfg.default_role)
    }

    /// SixM v0.3: what the live list grants to bare player names (`name.` principals: `host`/`admins`/... names,
    /// `ace` and server.cfg lines), for a start-up warning: a name is whatever the player typed, an identifier is
    /// proven.
    pub fn name_grants(&self) -> Vec<String> {
        let links = self.acl.links().iter().filter(|(c, _)| c.starts_with("name.")).map(|(c, p)| format!("add_principal {c} {p}"));
        let aces = self.acl.aces().iter().filter(|a| a.principal.starts_with("name.")).map(|a| format!("add_ace {} {} {}", a.principal, a.object, a.access.name()));
        links.chain(aces).collect()
    }

    /// SixM v0.3: player `name` has proven these identifiers (`sixm:...`, `ip:...`): from now on it also holds
    /// `identifier.<each>`, so roles and ACEs bound to an identifier apply to it. Replaces an earlier binding.
    pub fn bind(&mut self, name: &str, identifiers: &[String]) {
        let held = identifiers.iter().map(|i| format!("identifier.{}", i.to_ascii_lowercase())).filter(|p| ace::valid_principal(p)).collect();
        self.identities.insert(name.to_ascii_lowercase(), held);
        self.rev += 1;
    }

    /// Player `name` has server ID `id`: from now on until they leave they also hold `player.<id>`, which nobody had
    /// anything granted to before.
    pub fn seat(&mut self, name: &str, id: u8) {
        self.acl.forget(&player_principal(id));
        self.seats.insert(name.to_ascii_lowercase(), id);
        self.rev += 1;
    }

    /// SixM v0.3: the queue priority of a join by `name` with these identifiers (before it is bound): the highest
    /// priority of `table`'s principals that its name or identifier principals are or inherit from (0: none).
    pub fn queue_priority(&self, name: &str, identifiers: &[String], table: &[(String, i32)]) -> i32 {
        if table.is_empty() {
            return 0;
        }
        let mut held = vec![name_principal(name)];
        held.extend(identifiers.iter().map(|i| format!("identifier.{}", i.to_ascii_lowercase())).filter(|p| ace::valid_principal(p)));
        let up: Vec<String> = held.iter().flat_map(|p| self.acl.ancestors(p)).collect();
        table.iter().filter(|(p, _)| up.iter().any(|u| u == p)).map(|(_, n)| *n).max().unwrap_or(0)
    }

    /// Its name principal, then `player.<id>` and its identifier principals.
    fn held(&self, name: &str) -> Vec<String> {
        let mut v = vec![name_principal(name)];
        v.extend(self.seats.get(&name.to_ascii_lowercase()).map(|id| player_principal(*id)));
        if let Some(ids) = self.identities.get(&name.to_ascii_lowercase()) {
            v.extend(ids.iter().cloned());
        }
        v
    }

    fn named_role(&self, name: &str) -> Option<Role> {
        let up: Vec<String> = self.held(name).iter().flat_map(|p| self.acl.ancestors(p)).collect();
        Role::ALL.into_iter().rev().find(|r| up.contains(&r.group()))
    }

    /// The principals `name` holds directly: its name, its identifiers once bound ([`Perms::bind`]), plus the
    /// default role's group when none of them has a role group.
    pub fn principals(&self, name: &str) -> Vec<String> {
        let mut v = self.held(name);
        if self.named_role(name).is_none() {
            v.push(self.cfg.default_role.group());
        }
        v
    }

    /// `name` is allowed the ACE `object` (any dotted object, such as a script's own; FiveM's
    /// `IsPlayerAceAllowed`). Spends nothing.
    pub fn ace_allowed(&self, name: &str, object: &str) -> bool {
        let held = self.principals(name);
        let held: Vec<&str> = held.iter().map(String::as_str).collect();
        self.acl.allowed(&held, object)
    }

    /// Resource `name` is allowed the ACE `object`, through `resource.<name>`.
    pub fn resource_allowed(&self, name: &str, object: &str) -> bool {
        self.acl.allowed(&[&resource_principal(name)], object)
    }

    /// Has the node, without spending anything (for menus: grey out what you can't use).
    pub fn has(&self, name: &str, node: &str) -> bool {
        self.ace_allowed(name, node)
    }

    /// Every node `name` has, in [`NODES`] order (for `/perms` and a future menu list).
    pub fn nodes_of(&self, name: &str) -> Vec<&'static str> {
        NODES.iter().copied().filter(|n| self.has(name, n)).collect()
    }

    /// A server console line (principal `system.console`, trusted). `None`: not an ACE command. `Some`: what to
    /// print, an error included.
    pub fn console(&mut self, line: &str) -> Option<String> {
        self.rev += 1;
        match self.acl.command(line) {
            Ok(out) => out,
            Err(e) => Some(format!("Error: {e}")),
        }
    }

    /// A player left: drop its bucket and cooldowns, and what `/role` changed: the next player of this name is anyone.
    pub fn leave(&mut self, name: &str) {
        self.rev += 1;
        let k = name.to_ascii_lowercase();
        self.identities.remove(&k); // SixM v0.3: the next player under this name proves its own
        if let Some(id) = self.seats.remove(&k) {
            self.acl.forget(&player_principal(id)); // the next player with this ID starts without
        }
        if let Some(before) = self.role_moves.remove(&k) {
            let p = name_principal(name);
            for role in Role::ALL {
                let _ = self.acl.remove_principal(&p, &role.group());
            }
            for g in &before {
                let _ = self.acl.add_principal(&p, g);
            }
        }
        self.buckets.remove(&k);
        self.last_use.retain(|(n, _), _| *n != k);
    }

    /// `name` asks to use `node` now. Checks the node, then the cooldown, then spends a token. Logged either way.
    pub fn check(&mut self, name: &str, node: &str, now_us: u64) -> Result<(), Denied> {
        let role = self.role(name);
        let result = self.decide(name, role, node, now_us);
        match result {
            Ok(()) => self.stats.granted += 1,
            Err(Denied::NoNode) => self.stats.no_node += 1,
            Err(Denied::UnknownNode) => self.stats.unknown_node += 1,
            Err(Denied::RateLimited) => self.stats.rate_limited += 1,
            Err(Denied::Cooldown(_)) => self.stats.cooldown += 1,
        }
        if self.log.len() == LOG_LEN {
            self.log.pop_front();
        }
        // Clip what a client could make long (the node comes off the wire).
        let node_logged: String = node.chars().take(48).collect();
        self.log.push_back(LogEntry { at_us: now_us, name: name.to_string(), role, node: node_logged, result });
        result
    }

    fn decide(&mut self, name: &str, role: Role, node: &str, now_us: u64) -> Result<(), Denied> {
        if !NODES.contains(&node) {
            return Err(Denied::UnknownNode);
        }
        if !self.has(name, node) {
            return Err(Denied::NoNode);
        }
        if role == Role::Host {
            return Ok(());
        }
        let k = name.to_ascii_lowercase();
        let cd = cooldown_us(node);
        let lk = (k.clone(), node.to_string());
        if let Some(&t) = self.last_use.get(&lk) {
            if now_us < t + cd {
                return Err(Denied::Cooldown(t + cd - now_us));
            }
        }
        let b = self.buckets.entry(k).or_insert(Bucket { tokens: BURST, at_us: now_us });
        let dt = now_us.saturating_sub(b.at_us) as f64 / 1e6;
        b.tokens = (b.tokens + dt * REFILL_PER_S).min(BURST);
        b.at_us = now_us;
        if b.tokens < 1.0 {
            return Err(Denied::RateLimited);
        }
        b.tokens -= 1.0;
        if cd > 0 {
            self.last_use.insert(lk, now_us);
        }
        Ok(())
    }

    /// The last [`LOG_LEN`] decisions, oldest first.
    pub fn log(&self) -> impl Iterator<Item = &LogEntry> {
        self.log.iter()
    }

    /// `by` sets `target`'s role until `target` leaves. Needs `players.role`; both the old and the new role must be
    /// below `by`'s own (the host may set anyone's but its own).
    pub fn set_role(&mut self, by: &str, target: &str, role: Role, now_us: u64) -> Result<(), String> {
        self.rev += 1;
        let mine = self.role(by);
        if !self.has(by, "players.role") {
            let _ = self.check(by, "players.role", now_us); // logged and counted as refused
            return Err("You can't change roles.".into());
        }
        if by.eq_ignore_ascii_case(target) {
            return Err("You can't change your own role.".into());
        }
        let theirs = self.role(target);
        if theirs >= mine || role >= mine {
            return Err(format!("A {} can only set roles below {} on players below it.", mine.name(), mine.name()));
        }
        // Spent only on a valid change, so a refused try doesn't start the cooldown.
        if self.check(by, "players.role", now_us).is_err() {
            return Err("Too fast: try again in a moment.".into());
        }
        // Move the target's own link to the new role's group. A role it gets through another group (an `ace`
        // line such as `add_principal group.vip group.admin`) stays, so say so rather than half-change it.
        let p = name_principal(target);
        let groups: Vec<String> = self.acl.parents(&p).filter(|g| Role::ALL.iter().any(|r| r.group() == *g)).map(str::to_string).collect();
        for g in &groups {
            let _ = self.acl.remove_principal(&p, g);
        }
        if self.acl.add_principal(&p, &role.group()).is_err() || self.role(target) != role {
            let _ = self.acl.remove_principal(&p, &role.group());
            for g in &groups {
                let _ = self.acl.add_principal(&p, g);
            }
            return Err(format!("{target} gets its role through another group: change that group from the server console."));
        }
        self.role_moves.entry(target.to_ascii_lowercase()).or_insert(groups);
        Ok(())
    }

    /// A chat line from `name`. `None`: not a roles command. `Some`: the server's answer (pvp.rs's shape).
    pub fn command(&mut self, name: &str, text: &str, now_us: u64) -> Option<Reply> {
        let mut words = text.split_whitespace();
        let cmd = words.next()?.to_ascii_lowercase();
        let args: Vec<&str> = words.collect();
        let me = |t: String| Some(Reply { to_sender: t, to_others: None });
        match (cmd.as_str(), args.as_slice()) {
            ("/role", []) => me(format!("Your role: {}.", self.role(name).name())),
            ("/perms", []) => {
                let n = self.nodes_of(name);
                me(if n.is_empty() { format!("Your role ({}) has no trainer or admin nodes.", self.role(name).name()) } else { format!("{}: {}", self.role(name).name(), n.join(", ")) })
            }
            ("/role", [target, role]) => {
                let Some(r) = Role::parse(role) else { return me(format!("{role:?} is not a role: guest, player, moderator, admin.")) };
                match self.set_role(name, target, r, now_us) {
                    Ok(()) => Some(Reply { to_sender: format!("{target} is now a {}.", r.name()), to_others: Some(format!("{name} made {target} a {}.", r.name())) }),
                    Err(e) => me(e),
                }
            }
            ("/role" | "/perms", _) => me("Use /role, /perms, or /role NAME ROLE.".into()),
            // No remote admin until players have authenticated identifiers: a name alone can be taken.
            (c, _) if c.starts_with('/') && Acl::is_command(&c[1..]) => me("ACE commands don't run from chat, only from the server console.".into()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn perms(lines: &[(&str, &str)]) -> Perms {
        let mut c = RolesConfig::default();
        for (k, v) in lines {
            assert!(c.set(k, v).unwrap(), "{k}");
        }
        Perms::new(c)
    }

    #[test]
    fn every_default_grant_is_known_and_roles_stack() {
        for r in Role::ALL {
            for g in default_nodes(r) {
                assert!(known(&g), "{g}");
            }
        }
        let p = perms(&[]);
        for w in Role::ALL.windows(2) {
            for n in NODES {
                assert!(!p.cfg.allows(w[0], n) || p.cfg.allows(w[1], n), "{n}: {:?} has it, {:?} doesn't", w[0], w[1]);
            }
        }
        assert!(p.cfg.allows(Role::Host, "server.config"));
        assert!(!p.cfg.allows(Role::Admin, "server.config"));
        assert!(!p.cfg.allows(Role::Guest, "trainer.self.heal"));
    }

    #[test]
    fn wildcards_match_whole_segments() {
        assert!(covers("trainer.*", "trainer.self.god"));
        assert!(covers("trainer.self.*", "trainer.self.god"));
        assert!(!covers("trainer.self.*", "trainer.selfish"));
        assert!(!covers("trainer.*", "trainer"));
        assert!(covers("*", "players.ban"));
        assert!(!known("trainer.self.fly"));
        assert!(!known("nope.*"));
    }

    #[test]
    fn config_names_roles_and_changes_nodes() {
        let p = perms(&[
            ("host", "Peyton"),
            ("admins", "Choccy, Sam ,"),
            ("moderators", "kim"),
            ("guests", "Troll"),
            ("nodes.player", "-trainer.teleport.*, +trainer.self.god"),
            ("nodes.admin", "-trainer.vehicle.spawn"),
        ]);
        assert_eq!(p.role("peyton"), Role::Host);
        assert_eq!(p.role("SAM"), Role::Admin);
        assert_eq!(p.role("Kim"), Role::Moderator);
        assert_eq!(p.role("troll"), Role::Guest);
        assert_eq!(p.role("someone"), Role::Player);
        assert!(p.has("someone", "trainer.self.god"));
        assert!(!p.has("someone", "trainer.teleport.waypoint"));
        // The admin's trainer.* was narrowed, the rest of it kept.
        assert!(!p.has("sam", "trainer.vehicle.spawn"));
        assert!(p.has("sam", "trainer.vehicle.repair"));
        assert!(p.has("sam", "trainer.self.noclip"));
        // nodes.<role> doesn't reach the roles above it.
        assert!(p.has("kim", "trainer.teleport.waypoint"));
    }

    #[test]
    fn config_errors() {
        let mut c = RolesConfig::default();
        assert!(c.set("nodes.player", "trainer.self.fly").is_err());
        assert!(c.set("nodes.wizard", "*").is_err());
        assert!(c.set("default_role", "admin").is_err());
        assert!(c.set("default_role", "boss").is_err());
        assert_eq!(c.set("port", "1"), Ok(false));
        assert_eq!(c.set("default_role", "guest"), Ok(true));
        assert_eq!(c.default_role, Role::Guest);
        assert!(c.set("ace", "add_ace group.x world").is_err());
        assert!(c.set("ace", "test_ace group.x world").is_err());
        assert!(c.set("ace", "add_principal group.a group.b").is_ok());
        assert!(c.set("ace", "add_principal group.b group.a").is_err()); // a loop
        assert_eq!(c.aces.len(), 1);
        let mut c = RolesConfig::default();
        c.set("nodes.player", "-*, trainer.self.heal").unwrap();
        assert_eq!(c.nodes[Role::Player as usize], vec!["trainer.self.heal".to_string()]);
    }

    #[test]
    fn a_player_without_the_node_is_refused_and_logged() {
        let mut p = perms(&[("admins", "boss")]);
        assert_eq!(p.check("bob", "trainer.self.god", 0), Err(Denied::NoNode));
        assert_eq!(p.check("bob", "trainer.self.heal", 0), Ok(()));
        assert_eq!(p.check("boss", "trainer.self.god", 0), Ok(()));
        assert_eq!(p.check("bob", "trainer.self.fly", 0), Err(Denied::UnknownNode));
        assert_eq!(p.stats, PermStats { granted: 2, no_node: 1, unknown_node: 1, ..Default::default() });
        let log: Vec<_> = p.log().map(|e| (e.name.as_str(), e.node.as_str(), e.result)).collect();
        assert_eq!(log[0], ("bob", "trainer.self.god", Err(Denied::NoNode)));
        assert_eq!(log.len(), 4);
    }

    #[test]
    fn rate_limit_and_cooldowns() {
        let mut p = perms(&[("admins", "boss"), ("host", "owner")]);
        for i in 0..10 {
            assert_eq!(p.check("bob", "trainer.self.heal", i), Ok(()), "{i}");
        }
        assert_eq!(p.check("bob", "trainer.self.heal", 10), Err(Denied::RateLimited));
        // 0.5 s later one token is back.
        assert_eq!(p.check("bob", "trainer.self.heal", 500_010), Ok(()));
        assert_eq!(p.check("bob", "trainer.self.heal", 500_020), Err(Denied::RateLimited));
        // Spawning has its own 2 s cooldown on top.
        assert_eq!(p.check("boss", "trainer.vehicle.spawn", 0), Ok(()));
        assert_eq!(p.check("boss", "trainer.vehicle.spawn", 1_000_000), Err(Denied::Cooldown(1_000_000)));
        assert_eq!(p.check("boss", "trainer.vehicle.repair", 1_000_000), Ok(()));
        assert_eq!(p.check("boss", "trainer.vehicle.spawn", 2_000_000), Ok(()));
        // The host isn't limited.
        for i in 0..50 {
            assert_eq!(p.check("owner", "trainer.vehicle.spawn", i), Ok(()));
        }
        // Leaving forgets the bucket.
        p.leave("Bob");
        assert_eq!(p.check("bob", "trainer.self.heal", 500_030), Ok(()));
    }

    #[test]
    fn log_is_bounded_and_clips_nodes() {
        let mut p = perms(&[]);
        let long = "x".repeat(500);
        for i in 0..(LOG_LEN as u64 + 10) {
            let _ = p.check("bob", &long, i);
        }
        assert_eq!(p.log().count(), LOG_LEN);
        assert_eq!(p.log().next().unwrap().node.len(), 48);
        assert_eq!(p.log().next().unwrap().at_us, 10);
    }

    #[test]
    fn roles_set_only_below_your_own() {
        let mut p = perms(&[("host", "owner"), ("admins", "boss, boss2"), ("moderators", "kim")]);
        assert!(p.set_role("bob", "kim", Role::Guest, 0).is_err()); // no node
        assert!(p.set_role("boss", "boss2", Role::Guest, 0).is_err()); // not below
        assert!(p.set_role("boss", "bob", Role::Admin, 0).is_err()); // can't make an equal
        assert_eq!(p.set_role("boss", "bob", Role::Moderator, 0), Ok(()));
        assert_eq!(p.role("bob"), Role::Moderator);
        assert!(p.set_role("boss", "kim", Role::Guest, 500_000).is_err()); // players.role cooldown
        assert_eq!(p.set_role("boss", "kim", Role::Guest, 1_500_000), Ok(()));
        assert!(!p.has("kim", "trainer.self.heal"));
        assert_eq!(p.set_role("owner", "boss2", Role::Player, 0), Ok(()));
        assert!(p.set_role("owner", "owner", Role::Player, 0).is_err());
    }

    #[test]
    fn ace_list_matches_the_legacy_roles_exactly() {
        let configs: &[&[(&str, &str)]] = &[
            &[],
            &[("host", "owner"), ("admins", "boss"), ("moderators", "kim"), ("guests", "troll")],
            &[("admins", "sam"), ("nodes.player", "-trainer.teleport.*, +trainer.self.god"), ("nodes.admin", "-trainer.vehicle.spawn")],
            &[("default_role", "guest"), ("moderators", "kim"), ("nodes.moderator", "-*, trainer.self.heal"), ("nodes.guest", "world.*")],
        ];
        for lines in configs {
            let p = perms(lines);
            for who in ["owner", "boss", "kim", "troll", "sam", "someone"] {
                let role = p.cfg.role_of(who);
                assert_eq!(p.role(who), role, "{who}");
                for n in NODES {
                    assert_eq!(p.has(who, n), p.cfg.allows(role, n), "{who} {n} in {lines:?}");
                }
            }
        }
    }

    #[test]
    fn ace_lines_add_groups_and_deny_wins_over_roles() {
        let p = perms(&[
            ("admins", "sam"),
            ("ace", "add_ace group.vip trainer.self.god allow"),
            ("ace", "add_principal name.vera group.vip"),
            ("ace", "add_ace group.admin world.weather deny"),
            ("ace", "add_ace builtin.everyone trainer.self.heal deny"),
            ("ace", "add_ace group.vip scripts.race.start allow"),
        ]);
        // vera is a vip on top of the default role.
        assert_eq!(p.role("vera"), Role::Player);
        assert!(p.has("vera", "trainer.self.god"));
        assert!(p.has("vera", "trainer.self.armor"));
        assert!(!p.has("bob", "trainer.self.god"));
        // A deny beats the role's allow, for everyone including the admins.
        assert!(!p.has("sam", "world.weather"));
        assert!(p.has("sam", "world.time"));
        assert!(!p.has("sam", "trainer.self.heal"));
        // Any dotted object works for script checks.
        assert!(p.ace_allowed("Vera", "scripts.race.start.now"));
        assert!(!p.ace_allowed("bob", "scripts.race.start"));
    }

    #[test]
    fn a_role_can_come_from_inheritance() {
        let mut p = perms(&[("ace", "add_principal group.staff group.moderator"), ("ace", "add_principal name.kim group.staff")]);
        assert_eq!(p.role("kim"), Role::Moderator);
        assert!(p.has("kim", "players.kick"));
        assert_eq!(p.principals("kim"), vec!["name.kim".to_string()]);
        assert_eq!(p.principals("bob"), vec!["name.bob".to_string(), "group.player".to_string()]);
        p.console("remove_principal name.kim group.staff");
        assert_eq!(p.role("kim"), Role::Player);
        assert!(!p.has("kim", "players.kick"));
    }

    #[test]
    fn console_grants_apply_at_once() {
        let mut p = perms(&[("admins", "boss")]);
        assert!(!p.has("bob", "trainer.self.god"));
        assert_eq!(p.console("add_ace name.bob trainer.self.god allow").unwrap(), "Added name.bob trainer.self.god allow.");
        assert!(p.has("bob", "trainer.self.god"));
        assert_eq!(p.check("bob", "trainer.self.god", 0), Ok(()));
        p.console("add_principal name.bob group.admin").unwrap();
        assert_eq!(p.role("bob"), Role::Admin);
        assert!(p.console("test_ace name.bob world.time").unwrap().contains("is allowed"));
        p.console("add_ace builtin.everyone trainer.self deny").unwrap();
        assert_eq!(p.check("boss", "trainer.self.god", 10), Err(Denied::NoNode));
        assert!(p.console("add_ace name.bob").unwrap().starts_with("Error: usage"));
        assert_eq!(p.console("quit"), None);
    }

    #[test]
    fn identifiers_match_nobody_yet() {
        let p = perms(&[("ace", "add_principal identifier.license:abc group.admin"), ("ace", "add_ace identifier.license:abc players.ban allow")]);
        for who in ["abc", "license:abc", "identifier.license:abc"] {
            assert_eq!(p.role(who), Role::Player);
            assert!(!p.has(who, "players.ban"));
        }
    }

    #[test]
    fn players_cant_run_ace_commands() {
        let mut p = perms(&[("host", "owner")]);
        for line in ["/add_ace name.owner2 * allow", "/add_principal name.bob group.host", "/test_ace name.bob world", "/list_aces"] {
            assert_eq!(p.command("owner", line, 0).unwrap().to_sender, "ACE commands don't run from chat, only from the server console.");
        }
        assert_eq!(p.role("bob"), Role::Player);
        assert_eq!(p.command("bob", "add_ace is a word", 0), None);
    }

    #[test]
    fn role_changes_move_the_group_link() {
        let mut p = perms(&[("host", "owner"), ("admins", "boss"), ("ace", "add_principal group.staff group.admin"), ("ace", "add_principal name.al group.staff")]);
        assert_eq!(p.set_role("owner", "boss", Role::Guest, 0), Ok(()));
        assert_eq!(p.acl().parents("name.boss").collect::<Vec<_>>(), vec!["group.guest"]);
        assert!(!p.has("boss", "trainer.self.heal"));
        // al's admin comes through group.staff, which /role can't change: refused, nothing changed.
        assert!(p.set_role("owner", "al", Role::Player, 2_000_000).unwrap_err().contains("another group"));
        assert_eq!(p.role("al"), Role::Admin);
        assert_eq!(p.acl().parents("name.al").collect::<Vec<_>>(), vec!["group.staff"]);
    }

    #[test]
    fn a_bad_ace_line_in_a_hand_built_config_keeps_the_rest() {
        let mut c = RolesConfig::default();
        c.set("admins", "sam").unwrap();
        c.aces = vec!["add_ace group.vip world allow".into(), "add_principal group.a group.a".into(), "add_ace group.vip players allow".into()];
        let (p, e) = Perms::new_checked(c);
        let e = e.unwrap();
        assert!(e.contains("group.a"), "{e}");
        assert_eq!(p.cfg.aces.len(), 1);
        assert_eq!(p.role("sam"), Role::Admin);
        assert!(p.acl().aces().iter().any(|a| a.principal == "group.vip" && a.object == "world"));
    }

    #[test]
    fn chat_commands() {
        let mut p = perms(&[("admins", "boss"), ("guests", "g")]);
        assert_eq!(p.command("bob", "hello /role", 0), None);
        assert_eq!(p.command("bob", "/role", 0).unwrap().to_sender, "Your role: player.");
        assert!(p.command("bob", "/perms", 0).unwrap().to_sender.starts_with("player: trainer.self.heal"));
        assert!(p.command("g", "/perms", 0).unwrap().to_sender.contains("no trainer or admin nodes"));
        assert_eq!(p.command("bob", "/role g player", 0).unwrap().to_sender, "You can't change roles.");
        let r = p.command("boss", "/ROLE bob moderator", 0).unwrap();
        assert_eq!(r.to_others.as_deref(), Some("boss made bob a moderator."));
        assert!(p.command("boss", "/role bob wizard", 0).unwrap().to_sender.contains("not a role"));
        assert!(p.command("boss", "/role a b c", 0).unwrap().to_sender.starts_with("Use"));
    }
}
