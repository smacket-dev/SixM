//! Function references over the network (protocol 33): a function in the arguments of `TriggerServerEvent` or
//! `TriggerClientEvent` arrives callable on the other side.
//!
//! The function stays with its owner. What travels is a number ([`Arg::Func`]) that names it for that one peer: a
//! player on the server, the server on a client. The receiver gets a [`FuncRef`] like any other, and calling it sends
//! [`FUNC_CALL_EVENT`]; the owner runs the function and answers with [`FUNC_REPLY_EVENT`].
//!
//! - **Who may call.** The owner notes which peer it sent each function to ([`Net::given`]). A call from a peer that
//!   never got the function is refused and reported, so numbers can't be guessed or passed around.
//! - **Letting go.** The owner counts how often it sent a function to a peer, the receiver how often it got it. When
//!   the receiver's last copy is gone it says how many it had ([`FUNC_DROP_EVENT`]), so a drop that crosses with the
//!   same function sent again takes nothing away. Everything goes at once when the owner's resource stops or the
//!   peer's session ends.
//! - **Limits.** [`MAX_GIVEN`] functions per peer are kept for it, [`MAX_HELD`] of a peer's are held here, and
//!   [`MAX_PEER_CALLS`] calls of one resource may wait for one peer.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::rc::{Rc, Weak as RcWeak};
use std::sync::{Arc, Mutex, PoisonError};

use mlua::{Function, MultiValue, Value};
use revived_proto::netevent::{pack, unpack_event, Arg, SendError, FUNC_CALL_EVENT, FUNC_DROP_EVENT, FUNC_REPLY_EVENT, MAX_EVENT_FUNCS, MAX_EVENT_PAYLOAD};

use crate::refs::{FuncRef, RemoteNote, WeakRef};
use crate::{describe, lua_err, Callee, CopyBudget, From, Res, ScriptValue, Shared, Side, Wait, SERVER_SOURCE};

/// Most functions kept for one player (the server). Past it the oldest is taken back from that player.
pub const MAX_GIVEN: usize = 1024;
/// Most functions a client keeps for the server.
pub const MAX_GIVEN_SERVER: usize = 4096;
/// Most functions of one peer scripts here may hold. An event that brings more is dropped.
pub const MAX_HELD: usize = 1024;
/// Most calls of one resource waiting for one peer's answer. Past it calls are still sent, but not answered.
pub const MAX_PEER_CALLS: usize = 256;
/// Most functions of one resource kept only because players have them. Past it the player with the most loses its oldest.
pub const MAX_GIVEN_RESOURCE: usize = 16_384;
/// Most functions of one peer remembered as let go until it can be told. Past it the lowest numbers are forgotten: it
/// keeps no more than this itself, and takes the oldest back first.
const MAX_DROPS: usize = MAX_GIVEN_SERVER;
/// Most answers to one peer that wait for room to say that they were lost.
const MAX_UNSENT: usize = 256;
/// What functions let go of are saved up for, in milliseconds.
const DROP_EVERY_MS: u64 = 1000;
/// Functions one [`FUNC_DROP_EVENT`] names.
const DROP_BATCH: usize = 512;
/// Held functions of a peer that make a garbage collection worthwhile.
const COLLECT_AT: usize = 256;
/// Longest failure text sent to the other side.
const MAX_REASON: usize = 300;

/// The Lua registry's name for the prelude's helpers.
pub(crate) const REMOTE_HELPERS: &str = "sixm.remote_helpers";

/// What goes with an event on its way out. The host hands it back with [`Engine::net_sent`](crate::Engine::net_sent)
/// once it knows who the event went to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetOut {
    /// The functions in the arguments, once per time they appear.
    funcs: Vec<FuncRef>,
    kind: Kind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Event,
    /// By its number, 0 for one whose answer nobody awaits.
    Call(u64),
    /// (session, call).
    Reply(u64, u64),
    Drops(u64, Vec<(u64, u32)>),
}

impl NetOut {
    pub(crate) fn event(funcs: Vec<FuncRef>) -> Self {
        Self { funcs, kind: Kind::Event }
    }

    /// The runtime sends it, not a script: only then may its name start with
    /// [`INTERNAL_EVENT_PREFIX`](crate::INTERNAL_EVENT_PREFIX).
    pub fn is_internal(&self) -> bool {
        self.kind != Kind::Event
    }
}

struct Given {
    func: FuncRef,
    /// How often each peer was sent it.
    holders: BTreeMap<u8, u32>,
}

struct Peer {
    /// Unique to this session with the peer.
    session: u64,
    /// Its functions scripts here hold, by its number for them: (this side's id, the reference).
    held: HashMap<u64, (u64, WeakRef)>,
    /// Its functions let go here since it was last told, with how often they had come.
    drops: BTreeMap<u64, u32>,
    /// Functions of this side it has.
    given: BTreeSet<u64>,
    /// The newest function taken back from it to make room. It may still call that one or an older one in good faith.
    taken_back: u64,
    /// Calls whose answer didn't fit into its queue. It is told that they failed as soon as there is room.
    unsent: VecDeque<u64>,
    /// Its queue was full the last time: one event a second is tried until one goes through.
    stuck: bool,
}

impl Peer {
    fn let_go(&mut self, token: u64, times: u32) {
        let d = self.drops.entry(token).or_default();
        *d = d.saturating_add(times);
        if self.drops.len() > MAX_DROPS {
            self.drops.pop_first();
        }
    }
}

struct Pending {
    peer: u8,
    resource: String,
    incarnation: u64,
    settle: FuncRef,
}

/// Calls whose function ended without answering: (peer, session, call).
type Unanswered = Arc<Mutex<Vec<(u8, u64, u64)>>>;

#[derive(Default)]
pub(crate) struct Net {
    peers: BTreeMap<u8, Peer>,
    /// The functions of peers held here, by this side's id: (peer, its number).
    held: HashMap<u64, (u8, u64)>,
    given: BTreeMap<u64, Given>,
    calls: BTreeMap<u64, Pending>,
    /// Calls to settle as failed at the next tick, not inside the call itself.
    failed: Vec<(FuncRef, String)>,
    /// Calls between resources to settle at the next tick.
    settled: Settled,
    unanswered: Unanswered,
    drops_at: u64,
    collect_at: usize,
    collected: Option<u64>,
}

impl Net {
    fn revoke(&mut self, peer: u8, token: u64) {
        if let Some(g) = self.given.get_mut(&token) {
            g.holders.remove(&peer);
            if g.holders.is_empty() {
                self.given.remove(&token);
            }
        }
        if let Some(p) = self.peers.get_mut(&peer) {
            p.given.remove(&token);
        }
    }
}

/// The answer to one call of a function: from the other side of the network, or from another resource. Dropped without
/// [`Reply::answer`], it says the call failed.
pub struct Reply {
    sh: RcWeak<Shared>,
    /// The resource whose function was called.
    owner: String,
    to: ReplyTo,
}

enum ReplyTo {
    Peer { peer: u8, session: u64, call: u64, unanswered: Unanswered },
    Here(Rc<LocalCall>),
    Answered,
}

/// A call from one resource into another that may wait.
struct LocalCall {
    /// The function, for messages.
    label: String,
    stands: RefCell<Stands>,
    settled: Settled,
}

enum Stands {
    /// Nobody has asked yet.
    Running,
    Answered(Result<Vec<ScriptValue>, String>),
    /// The caller waits: its function that takes the answer.
    Waited(FuncRef),
    /// Nobody waits any more.
    Alone,
}

/// Answers to give at the next tick.
type Settled = Rc<RefCell<Vec<(FuncRef, Result<Vec<ScriptValue>, String>)>>>;

/// How a call into another resource went.
pub enum Called {
    Done(Vec<ScriptValue>),
    /// The function waits, and answers later.
    Waits(Waiting),
}

impl Called {
    pub(crate) fn now(self) -> Vec<ScriptValue> {
        match self {
            Called::Done(v) => v,
            Called::Waits(_) => Vec::new(),
        }
    }
}

/// A call whose function waits. Dropped, the function carries on by itself.
pub struct Waiting(Rc<LocalCall>);

impl Waiting {
    /// `f`, one of the caller's own functions, is called once with `true` and the results, or `false` and why it failed.
    pub fn settle(self, f: FuncRef) {
        let before = self.0.stands.replace(Stands::Alone);
        match before {
            Stands::Answered(result) => self.0.settled.borrow_mut().push((f, result)),
            _ => *self.0.stands.borrow_mut() = Stands::Waited(f),
        }
    }

    pub(crate) fn stands(self) -> Result<Called, String> {
        let before = self.0.stands.replace(Stands::Running);
        match before {
            Stands::Answered(result) => {
                *self.0.stands.borrow_mut() = Stands::Alone;
                result.map(Called::Done)
            }
            _ => Ok(Called::Waits(self)),
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let mut stands = self.0.stands.borrow_mut();
        if matches!(*stands, Stands::Running) {
            *stands = Stands::Alone;
        }
    }
}

impl Reply {
    /// Gives the results, or says that the function failed. The other side of the network hears why only from a client,
    /// the log always.
    pub fn answer(mut self, result: Result<Vec<ScriptValue>, String>) {
        let Some(sh) = self.sh.upgrade() else { return };
        match std::mem::replace(&mut self.to, ReplyTo::Answered) {
            ReplyTo::Peer { peer, session, call, .. } => sh.answer_peer(&self.owner, (peer, session, call), result),
            ReplyTo::Here(call) => {
                let result = result.map_err(|e| format!("{} failed: {e}", call.label));
                let before = call.stands.replace(Stands::Alone);
                match before {
                    Stands::Running => *call.stands.borrow_mut() = Stands::Answered(result),
                    Stands::Waited(f) => sh.settle(&f, result),
                    Stands::Answered(_) | Stands::Alone => {
                        if let Err(e) = result {
                            sh.say(&self.owner, true, e);
                        }
                    }
                }
            }
            ReplyTo::Answered => {}
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        // This can run inside a garbage collector, so it only leaves a note.
        match std::mem::replace(&mut self.to, ReplyTo::Answered) {
            ReplyTo::Peer { peer, session, call, unanswered } if call != 0 => {
                unanswered.lock().unwrap_or_else(PoisonError::into_inner).push((peer, session, call));
            }
            ReplyTo::Here(call) => {
                let why = Err(format!("{} failed: it ended without an answer (its resource stopped?)", call.label));
                let before = call.stands.replace(Stands::Alone);
                match before {
                    Stands::Running => *call.stands.borrow_mut() = Stands::Answered(why),
                    Stands::Waited(f) => call.settled.borrow_mut().push((f, why)),
                    Stands::Answered(_) | Stands::Alone => {}
                }
            }
            _ => {}
        }
    }
}

fn failure(call: u64, reason: &str) -> Vec<u8> {
    pack(&[Arg::Int(call as i64), Arg::Bool(false), Arg::Str(reason.as_bytes().to_vec())])
}

/// `values` as event arguments. The functions in them go to `funcs`.
fn args_out(values: &[ScriptValue], funcs: &mut Vec<FuncRef>) -> Result<Vec<Arg>, String> {
    let mut foreign = false;
    let args = values
        .iter()
        .map(|v| {
            v.to_arg_with(&mut |f| {
                foreign |= f.is_remote();
                funcs.push(f.clone());
                Arg::Func(f.id())
            })
        })
        .collect();
    if foreign {
        return Err("a function that came over the network can't be sent on; send one of your own that calls it".into());
    }
    if funcs.len() > MAX_EVENT_FUNCS {
        return Err(format!("{} functions; one event carries at most {MAX_EVENT_FUNCS}", funcs.len()));
    }
    Ok(args)
}

fn tokens(args: &[Arg], out: &mut Vec<u64>) {
    for a in args {
        match a {
            Arg::Func(t) => out.push(*t),
            Arg::Array(v) => tokens(v, out),
            Arg::Map(v) => v.iter().for_each(|(k, x)| {
                tokens(std::slice::from_ref(k), out);
                tokens(std::slice::from_ref(x), out);
            }),
            _ => {}
        }
    }
}

impl Shared {
    fn peer_name(&self, peer: u8) -> String {
        match self.side {
            Side::Server => format!("player {peer}"),
            Side::Client => "the server".into(),
        }
    }

    /// What the other side is told about a failure: players don't get to read the server's errors.
    fn reason<'a>(&self, why: &'a str) -> &'a str {
        if self.side == Side::Server {
            return "the function failed on the server";
        }
        let line = why.lines().next().unwrap_or_default();
        let mut end = line.len().min(MAX_REASON);
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        &line[..end]
    }

    fn session(&self, peer: u8) -> Option<u64> {
        self.net.borrow().peers.get(&peer).map(|p| p.session)
    }

    /// The session with `peer`, begun if there is none.
    fn open_session(&self, peer: u8) -> u64 {
        if let Some(s) = self.session(peer) {
            return s;
        }
        let session = self.next_id();
        let p = Peer { session, held: HashMap::new(), drops: BTreeMap::new(), given: BTreeSet::new(), taken_back: 0, unsent: VecDeque::new(), stuck: false };
        self.net.borrow_mut().peers.insert(peer, p);
        session
    }

    /// Copies and packs a script's arguments for the other side.
    pub(crate) fn pack_args(&self, res: &Rc<Res>, args: &MultiValue, limit: usize) -> Result<(Vec<u8>, NetOut), String> {
        let mut budget = CopyBudget::new(limit);
        let copied = args
            .iter()
            .enumerate()
            .map(|(i, v)| self.copy_within(res, v, &mut budget).map_err(|e| format!("argument {}: {e}", i + 1)))
            .collect::<Result<Vec<_>, _>>()?;
        let mut funcs = Vec::new();
        let payload = pack(&args_out(&copied, &mut funcs)?);
        Ok((payload, NetOut::event(funcs)))
    }

    /// `peer`'s arguments as values for scripts here, its functions as references. Fails if scripts would hold too
    /// many of them.
    pub(crate) fn args_in(&self, peer: u8, args: &[Arg]) -> Result<Vec<ScriptValue>, String> {
        let mut came = Vec::new();
        tokens(args, &mut came);
        if came.is_empty() {
            return Ok(args.iter().map(ScriptValue::from_arg).collect());
        }
        let session = self.open_session(peer);
        self.free_released();
        let held = |net: &Net| net.peers.get(&peer).map_or(0, |p| p.held.len());
        let count = |net: &Net| {
            let p = net.peers.get(&peer);
            let new: BTreeSet<&u64> = came.iter().filter(|t| p.is_none_or(|p| !p.held.contains_key(t))).collect();
            held(net) + new.len()
        };
        let would_hold = count(&self.net.borrow());
        if would_hold > self.net.borrow().collect_at.max(COLLECT_AT) || would_hold > MAX_HELD {
            self.collect_functions();
            let kept = held(&self.net.borrow());
            self.net.borrow_mut().collect_at = kept * 2;
        }
        if count(&self.net.borrow()) > MAX_HELD {
            let mut net = self.net.borrow_mut();
            let p = net.peers.get_mut(&peer).expect("opened above");
            for t in came {
                p.let_go(t, 1);
            }
            return Err(format!("scripts already hold {MAX_HELD} functions of {}", self.peer_name(peer)));
        }
        let mut take = |token: u64| {
            let mut net = self.net.borrow_mut();
            let p = net.peers.get_mut(&peer).expect("opened above");
            if let Some(f) = p.held.get(&token).and_then(|(_, w)| w.upgrade()) {
                f.came_again();
                return ScriptValue::Func(f);
            }
            let f = FuncRef::remote(&self.peer_name(peer), self.next_id(), &self.released, peer, session, token);
            p.held.insert(token, (f.id(), f.downgrade()));
            net.held.insert(f.id(), (peer, token));
            ScriptValue::Func(f)
        };
        Ok(args.iter().map(|a| ScriptValue::from_arg_with(a, &mut take)).collect())
    }

    /// Collects every resource's garbage, at most once a second, so functions nobody uses any more are let go.
    fn collect_functions(&self) {
        let now = self.now();
        if self.net.borrow().collected.is_some_and(|at| now < at + 1000) {
            return;
        }
        let started = std::time::Instant::now();
        let all: Vec<Rc<Res>> = self.resources.borrow().values().cloned().collect();
        for res in all {
            let _ = res.lua.gc_collect();
            for slot in res.foreign_slots.borrow().iter() {
                if let Some(rt) = self.foreign(*slot) {
                    self.named("memory collection", || rt.collect(&res.name, true));
                }
            }
        }
        // A peer can bring this on, so it may take 2% of the time at most.
        let pause = started.elapsed().as_millis() as u64 * 50;
        self.net.borrow_mut().collected = Some(now + pause);
        self.free_released();
    }

    /// Scripts here let go of a function of a peer.
    pub(crate) fn remote_released(&self, notes: Vec<RemoteNote>) {
        let mut net = self.net.borrow_mut();
        for n in notes {
            net.held.remove(&n.id);
            let Some(p) = net.peers.get_mut(&n.peer).filter(|p| p.session == n.session) else { continue };
            if p.held.get(&n.token).is_some_and(|(id, _)| *id == n.id) {
                p.held.remove(&n.token);
            }
            p.let_go(n.token, n.count);
        }
    }

    /// The event `out` belongs to went to these peers.
    pub(crate) fn net_sent(&self, out: NetOut, to: &[u8]) {
        let NetOut { funcs, kind } = out;
        for peer in to {
            for f in &funcs {
                self.give_to(*peer, f);
            }
        }
        if !to.is_empty() {
            if let Kind::Drops(session, _) | Kind::Reply(session, _) = kind {
                if let Some(p) = self.net.borrow_mut().peers.values_mut().find(|p| p.session == session) {
                    p.stuck = false;
                }
            }
            return;
        }
        match kind {
            Kind::Call(call) => {
                let mut net = self.net.borrow_mut();
                if let Some(p) = net.calls.remove(&call) {
                    net.failed.push((p.settle, "the call couldn't be sent".into()));
                }
            }
            Kind::Drops(session, list) => {
                let mut net = self.net.borrow_mut();
                if let Some(p) = net.peers.values_mut().find(|p| p.session == session) {
                    p.stuck = true;
                    for (token, n) in list {
                        p.let_go(token, n);
                    }
                }
            }
            Kind::Reply(session, call) => {
                let mut net = self.net.borrow_mut();
                if let Some(p) = net.peers.values_mut().find(|p| p.session == session) {
                    p.stuck = true;
                    if call != 0 && p.unsent.len() < MAX_UNSENT {
                        p.unsent.push_back(call);
                    }
                }
            }
            Kind::Event => {}
        }
    }

    fn give_to(&self, peer: u8, f: &FuncRef) {
        // Its resource may have stopped since.
        if self.get(f.owner()).is_none_or(|r| r.incarnation != f.incarnation()) {
            return;
        }
        self.open_session(peer);
        let most = if self.side == Side::Server { MAX_GIVEN } else { MAX_GIVEN_SERVER };
        let mut net = self.net.borrow_mut();
        let g = net.given.entry(f.id()).or_insert_with(|| Given { func: f.clone(), holders: BTreeMap::new() });
        let n = g.holders.entry(peer).or_default();
        *n = n.saturating_add(1);
        let p = net.peers.get_mut(&peer).expect("opened above");
        p.given.insert(f.id());
        if p.given.len() > most {
            let old = *p.given.first().expect("not empty");
            p.taken_back = p.taken_back.max(old);
            net.revoke(peer, old);
        }
    }

    /// The functions of `resource` that are kept only because peers have them, oldest first.
    pub(crate) fn only_given(&self, resource: &str) -> BTreeSet<u64> {
        let net = self.net.borrow();
        net.given.iter().filter(|(_, g)| g.func.owner() == resource && g.func.is_sole()).map(|(t, _)| *t).collect()
    }

    /// Takes functions back until `resource` has at most `most` of `only`, those kept only for peers. The peer with the
    /// most of them loses its oldest first, so one player can't use up what the others have.
    pub(crate) fn take_back(&self, only: &BTreeSet<u64>, most: usize) {
        let mut net = self.net.borrow_mut();
        let mut by_peer: BTreeMap<u8, VecDeque<u64>> = BTreeMap::new();
        for token in only {
            for peer in net.given.get(token).into_iter().flat_map(|g| g.holders.keys()) {
                by_peer.entry(*peer).or_default().push_back(*token);
            }
        }
        let mut left = only.len();
        while left > most {
            let Some((peer, list)) = by_peer.iter_mut().max_by_key(|(_, l)| l.len()) else { return };
            let Some(token) = list.pop_front() else { return };
            if let Some(p) = net.peers.get_mut(peer) {
                p.taken_back = p.taken_back.max(token);
            }
            net.revoke(*peer, token);
            if !net.given.contains_key(&token) {
                left -= 1;
            }
        }
    }

    /// `peer` left or its session started over: it has none of this side's functions, scripts here none of its, and
    /// calls waiting for it fail.
    pub(crate) fn peer_reset(&self, peer: u8) {
        let mut net = self.net.borrow_mut();
        let Some(p) = net.peers.remove(&peer) else { return };
        net.held.retain(|_, (of, _)| *of != peer);
        for token in p.given {
            net.revoke(peer, token);
        }
        let waiting: Vec<u64> = net.calls.iter().filter(|(_, c)| c.peer == peer).map(|(id, _)| *id).collect();
        let why = format!("{} has left", self.peer_name(peer));
        for call in waiting {
            if let Some(c) = net.calls.remove(&call) {
                net.failed.push((c.settle, why.clone()));
            }
        }
    }

    /// `resource` stopped: nobody can call its functions any more, and nothing waits for its calls.
    pub(crate) fn forget_net(&self, resource: &str) {
        let mut net = self.net.borrow_mut();
        let net = &mut *net;
        net.calls.retain(|_, c| c.resource != resource);
        let gone: Vec<u64> = net.given.iter().filter(|(_, g)| g.func.owner() == resource).map(|(t, _)| *t).collect();
        for token in gone {
            net.given.remove(&token);
            for p in net.peers.values_mut() {
                p.given.remove(&token);
            }
        }
    }

    /// Calls `f`, a function of the other side, for `caller`. `settle(true, results...)` or `settle(false, reason)`
    /// runs when it has answered. Fails if the arguments can't be sent.
    pub(crate) fn call_remote(&self, caller: &Rc<Res>, f: &FuncRef, args: &[ScriptValue], settle: FuncRef) -> Result<(), String> {
        let Some((peer, session, token)) = f.origin() else { return Err("not a function of the other side".into()) };
        let who = self.peer_name(peer);
        let what = |e: String| format!("function of {who}: {e}");
        let mut funcs = Vec::new();
        let args = args_out(args, &mut funcs).map_err(what)?;
        if self.session(peer) != Some(session) {
            self.net.borrow_mut().failed.push((settle, format!("{who} has left")));
            return Ok(());
        }
        let mine = |c: &&Pending| c.peer == peer && c.resource == caller.name;
        let answered = self.net.borrow().calls.values().filter(mine).count() < MAX_PEER_CALLS;
        let call = if answered { self.next_id() } else { 0 };
        let payload = pack(&[Arg::Int(token as i64), Arg::Int(call as i64), Arg::Array(args)]);
        if payload.len() > MAX_EVENT_PAYLOAD {
            return Err(what(SendError::TooLarge(payload.len()).to_string()));
        }
        let kind = {
            let mut net = self.net.borrow_mut();
            if answered {
                net.calls.insert(call, Pending { peer, resource: caller.name.clone(), incarnation: caller.incarnation, settle });
                Kind::Call(call)
            } else {
                net.failed.push((settle, format!("{MAX_PEER_CALLS} calls are waiting for {who} already, so this one's answer isn't awaited")));
                Kind::Call(0)
            }
        };
        self.ext.send_net(peer, &caller.name, FUNC_CALL_EVENT, payload, NetOut { funcs, kind });
        Ok(())
    }

    /// One of `peer`'s function events. The error says why it makes no sense: an honest peer never sends such a one.
    pub(crate) fn net_function(&self, peer: u8, name: &str, payload: &[u8]) -> Result<(), String> {
        let args = unpack_event(payload).map_err(|e| format!("malformed arguments: {e}"))?;
        let id = |a: &Arg| match a {
            Arg::Int(i) => u64::try_from(*i).ok(),
            _ => None,
        };
        let malformed = || Err("malformed arguments".to_string());
        match (name, args.as_slice()) {
            (FUNC_CALL_EVENT, [token, call, Arg::Array(args)]) => {
                let (Some(token), Some(call)) = (id(token), id(call)) else { return malformed() };
                self.function_called(peer, token, call, args)
            }
            (FUNC_REPLY_EVENT, [call, Arg::Bool(ok), out]) => {
                let Some(call) = id(call) else { return malformed() };
                match (ok, out) {
                    (true, Arg::Array(results)) => self.function_answered(peer, call, Ok(results)),
                    (false, Arg::Str(why)) => self.function_answered(peer, call, Err(why)),
                    _ => malformed(),
                }
            }
            (FUNC_DROP_EVENT, list) if list.len() % 2 == 0 => {
                let list: Option<Vec<u64>> = list.iter().map(id).collect();
                let Some(list) = list else { return malformed() };
                let mut net = self.net.borrow_mut();
                for pair in list.chunks_exact(2) {
                    let had = net.given.get_mut(&pair[0]).and_then(|g| g.holders.get_mut(&peer));
                    if let Some(n) = had {
                        *n = u32::try_from(pair[1]).map_or(0, |gone| n.saturating_sub(gone));
                        if *n == 0 {
                            net.revoke(peer, pair[0]);
                        }
                    }
                }
                Ok(())
            }
            _ => malformed(),
        }
    }

    fn function_called(&self, peer: u8, token: u64, call: u64, args: &[Arg]) -> Result<(), String> {
        let func = {
            let net = self.net.borrow();
            match net.given.get(&token) {
                Some(g) if g.holders.contains_key(&peer) => Some(g.func.clone()),
                // Numbers go up, so one not reached yet was never sent to anybody.
                g => {
                    let taken_back = net.peers.get(&peer).is_some_and(|p| token <= p.taken_back);
                    if token > self.seq.get() || (g.is_some() && !taken_back) {
                        return Err("called a function it was never sent".into());
                    }
                    None
                }
            }
        };
        let session = self.open_session(peer);
        let args = self.args_in(peer, args);
        let refuse = |why: &str| {
            if call != 0 {
                self.ext.send_net(peer, "sixm", FUNC_REPLY_EVENT, failure(call, why), NetOut { funcs: Vec::new(), kind: Kind::Reply(session, call) });
            }
        };
        let gone = "the function is gone: its resource stopped or restarted";
        let args = match args {
            Ok(args) => args,
            Err(e) => {
                refuse(&e);
                return Ok(());
            }
        };
        let owner = func.as_ref().and_then(|f| {
            let res = self.get(f.owner()).filter(|r| r.incarnation == f.incarnation() && r.refs.borrow().holds(f.id()))?;
            let callee = self.callee(&res, f.id())?;
            Some((res, callee, f.id()))
        });
        let Some((res, callee, id)) = owner else {
            refuse(gone);
            return Ok(());
        };
        let unanswered = self.net.borrow().unanswered.clone();
        let reply = Reply { sh: self.this.clone(), owner: res.name.clone(), to: ReplyTo::Peer { peer, session, call, unanswered } };
        let from = match self.side {
            Side::Server => From::Player(u32::from(peer)),
            Side::Client => From::Player(SERVER_SOURCE),
        };
        match callee {
            Callee::Foreign(rt) => self.named("function called over the network", || rt.call_net(&res.name, id, args, from.source(), reply)),
            Callee::Lua(f) => {
                if let Err(e) = self.run_answered(&res, f, args, from, peer, reply) {
                    self.say(&res.name, true, format!("function called by {}: {}", self.peer_name(peer), describe(&e)));
                }
            }
        }
        Ok(())
    }

    /// Runs `f` as a thread that answers when it ends, even if it waits first.
    fn run_answered(&self, res: &Rc<Res>, f: Function, args: Vec<ScriptValue>, from: From, peer: u8, reply: Reply) -> mlua::Result<()> {
        let what = format!("function called by {}", self.peer_name(peer));
        let helpers: mlua::Table = res.lua.named_registry_value(REMOTE_HELPERS)?;
        let run: Function = helpers.raw_get("answer")?;
        let owner = Rc::downgrade(res);
        let this = self.this.clone();
        let reply = std::cell::Cell::new(Some(reply));
        let answer = res.lua.create_function(move |_, out: MultiValue| {
            let (Some(sh), Some(res), Some(reply)) = (this.upgrade(), owner.upgrade(), reply.take()) else { return Ok(()) };
            let mut out = out.into_iter();
            let result = match out.next() {
                Some(Value::Boolean(true)) => out.map(|v| sh.copy_with_refs(&res, &v).map_err(|e| format!("result: {e}"))).collect(),
                _ => Err(match out.next() {
                    Some(Value::Error(e)) => {
                        if crate::out_of_memory(&e) {
                            res.meter.memory_refused();
                        }
                        describe(&e)
                    }
                    Some(v) => v.to_string().unwrap_or_else(|_| "error".into()),
                    None => "error".into(),
                }),
            };
            reply.answer(result);
            Ok(())
        })?;
        let mut vals = vec![Value::Function(f), Value::Function(answer)];
        for a in &args {
            vals.push(self.to_lua_with_refs(res, a)?);
        }
        self.spawn(res, run, MultiValue::from_iter(vals), Some(from), self.limits.call, &what);
        Ok(())
    }

    fn function_answered(&self, peer: u8, call: u64, out: Result<&Vec<Arg>, &Vec<u8>>) -> Result<(), String> {
        let pending = {
            let mut net = self.net.borrow_mut();
            match net.calls.get(&call) {
                Some(c) if c.peer == peer => net.calls.remove(&call),
                Some(_) => return Err("answered a call made to somebody else".into()),
                None if call > self.seq.get() => return Err("answered a call that was never made".into()),
                None => None, // the caller's resource stopped
            }
        };
        let result = match out {
            Ok(results) => self.args_in(peer, results),
            Err(why) => Err(String::from_utf8_lossy(&why[..why.len().min(MAX_REASON)]).into_owned()),
        };
        if let Some(c) = pending.filter(|c| self.get(&c.resource).is_some_and(|r| r.incarnation == c.incarnation)) {
            self.settle(&c.settle, result);
        }
        Ok(())
    }

    /// Answers a call of the other side.
    fn answer_peer(&self, owner: &str, (peer, session, call): (u8, u64, u64), result: Result<Vec<ScriptValue>, String>) {
        let result = result.and_then(|values| {
            let mut funcs = Vec::new();
            let args = args_out(&values, &mut funcs)?;
            let payload = pack(&[Arg::Int(call as i64), Arg::Bool(true), Arg::Array(args)]);
            if payload.len() > MAX_EVENT_PAYLOAD {
                return Err(format!("its results: {}", SendError::TooLarge(payload.len())));
            }
            Ok((payload, funcs))
        });
        let (payload, funcs) = match result {
            Ok(ok) => ok,
            Err(e) => {
                self.say(owner, true, format!("function called by {}: {e}", self.peer_name(peer)));
                (failure(call, self.reason(&e)), Vec::new())
            }
        };
        if call != 0 && self.session(peer) == Some(session) {
            self.ext.send_net(peer, owner, FUNC_REPLY_EVENT, payload, NetOut { funcs, kind: Kind::Reply(session, call) });
        }
    }

    /// Both ends of a call into `res` that may wait.
    pub(crate) fn local_reply(&self, res: &Rc<Res>, label: &str) -> (Reply, Waiting) {
        let call = Rc::new(LocalCall { label: label.to_string(), stands: RefCell::new(Stands::Running), settled: self.net.borrow().settled.clone() });
        (Reply { sh: self.this.clone(), owner: res.name.clone(), to: ReplyTo::Here(call.clone()) }, Waiting(call))
    }

    fn settle(&self, settle: &FuncRef, result: Result<Vec<ScriptValue>, String>) {
        let args = match result {
            Ok(mut results) => {
                results.insert(0, ScriptValue::Bool(true));
                results
            }
            Err(why) => vec![ScriptValue::Bool(false), ScriptValue::str(&why)],
        };
        if let Err(e) = self.call_ref_copied(settle, args, Wait::Abandon) {
            if self.get(settle.owner()).is_some_and(|r| r.incarnation == settle.incarnation()) {
                self.say(settle.owner(), true, format!("answer to a call: {e}"));
            }
        }
    }

    /// Settles calls that failed, answers those whose function ended without, and tells peers which of their functions
    /// were let go.
    pub(crate) fn net_tick(&self) {
        let failed = std::mem::take(&mut self.net.borrow_mut().failed);
        for (settle, why) in failed {
            self.settle(&settle, Err(why));
        }
        let settled = self.net.borrow().settled.take();
        for (settle, result) in settled {
            self.settle(&settle, result);
        }
        let ended = std::mem::take(&mut *self.net.borrow().unanswered.lock().unwrap_or_else(PoisonError::into_inner));
        for (peer, session, call) in ended {
            if self.session(peer) == Some(session) {
                let payload = failure(call, "the function ended without an answer");
                self.ext.send_net(peer, "sixm", FUNC_REPLY_EVENT, payload, NetOut { funcs: Vec::new(), kind: Kind::Reply(session, call) });
            }
        }
        if self.now() < self.net.borrow().drops_at {
            return;
        }
        self.net.borrow_mut().drops_at = self.now() + DROP_EVERY_MS;
        let (mut out, mut lost) = (Vec::new(), Vec::new());
        for (peer, p) in &mut self.net.borrow_mut().peers {
            let mut room = if p.stuck { 1 } else { usize::MAX };
            let calls = p.unsent.len().min(room);
            lost.extend(p.unsent.drain(..calls).map(|call| (*peer, p.session, call)));
            room -= calls;
            while room > 0 && !p.drops.is_empty() {
                let batch: Vec<(u64, u32)> = std::iter::from_fn(|| p.drops.pop_first()).take(DROP_BATCH).collect();
                out.push((*peer, p.session, batch));
                room -= 1;
            }
        }
        for (peer, session, call) in lost {
            let payload = failure(call, "the answer couldn't be sent");
            self.ext.send_net(peer, "sixm", FUNC_REPLY_EVENT, payload, NetOut { funcs: Vec::new(), kind: Kind::Reply(session, call) });
        }
        for (peer, session, list) in out {
            let args: Vec<Arg> = list.iter().flat_map(|(t, n)| [Arg::Int(*t as i64), Arg::Int(i64::from(*n))]).collect();
            self.ext.send_net(peer, "sixm", FUNC_DROP_EVENT, pack(&args), NetOut { funcs: Vec::new(), kind: Kind::Drops(session, list) });
        }
    }

    /// The function of a peer with this side's id, while somebody here holds it.
    pub(crate) fn remote_ref(&self, id: u64) -> Option<FuncRef> {
        let net = self.net.borrow();
        let (peer, token) = net.held.get(&id)?;
        net.peers.get(peer)?.held.get(token).filter(|(of, _)| *of == id)?.1.upgrade()
    }

    /// (functions of this side peers have, functions of peers held here, calls waiting for an answer).
    pub(crate) fn net_counts(&self) -> (usize, usize, usize) {
        let net = self.net.borrow();
        (net.given.values().map(|g| g.holders.len()).sum(), net.peers.values().map(|p| p.held.len()).sum(), net.calls.len())
    }

    /// The Lua function that calls `r`, a function of the other side, and returns a promise.
    pub(crate) fn remote_caller(&self, res: &Rc<Res>, r: &FuncRef) -> mlua::Result<Function> {
        let (this, called, holder) = (self.this.clone(), r.clone(), Rc::downgrade(res));
        res.lua.create_function(move |lua, args: MultiValue| {
            let sh = this.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
            let holder = holder.upgrade().ok_or_else(|| lua_err("this resource has stopped"))?;
            let mut budget = CopyBudget::new(MAX_EVENT_PAYLOAD);
            let copied = args.iter().enumerate()
                .map(|(i, v)| sh.copy_within(&holder, v, &mut budget).map_err(|e| lua_err(format!("function of {}: argument {}: {e}", called.owner(), i + 1))))
                .collect::<mlua::Result<Vec<_>>>()?;
            let helpers: mlua::Table = lua.named_registry_value(REMOTE_HELPERS)?;
            let (promise, settle): (Value, Function) = helpers.raw_get::<Function>("pending")?.call(())?;
            let ScriptValue::Func(settle) = sh.copy_with_refs(&holder, &Value::Function(settle)).map_err(lua_err)? else {
                return Err(lua_err("no function to answer to"));
            };
            sh.call_remote(&holder, &called, &copied, settle).map_err(lua_err)?;
            Ok(promise)
        })
    }
}
