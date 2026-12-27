//! SixM v0.4 (protocol 35): what this game's peds are to wear (docs/sixm/clothing.md), through [`GameHost`].
//!
//! The local player and the peds scripts made here can be dressed. A client script's outfit lies over the ped's own
//! clothes, and a server script's (`Event::Dress`) over that, on the player only. Whatever is on top goes on the ped,
//! again on every new body, and its own clothes come back when nothing lies over them any more. Another ped model
//! starts over: only the server's outfit is tried on it.
//!
//! Only decisions here, no game calls, so the mock game tests them.

use std::collections::{BTreeMap, BTreeSet};

use revived_net::proto::outfit::{dressed, Item, MAX_WHY};
use revived_net::proto::Event;

use crate::host::{Entity, EntityKind, Feature, GameHost, HostError, LOCAL_PED};

/// The shortest time between two outfits for one ped, and the most peds dressed at once.
const EVERY_MS: u64 = 250;
const AT_ONCE: usize = 8;
/// How long the ped's own clothes may take to be read before an outfit goes over them unread.
const OWN_MS: u64 = 3_000;
/// An outfit the game never says anything about.
const UNSEEN_MS: u64 = 20_000;
/// One that fails is tried again after the first time, for the second. The server's is tried again after that once the
/// player wore it before.
const AGAIN_MS: u64 = 1_000;
const TRY_MS: u64 = 10_000;
/// Peds with an outfit from scripts.
const MAX_PEDS: usize = 256;

struct Job {
    ticket: u64,
    since_ms: u64,
    items: Vec<Item>,
    /// The ped's own clothes, put back on.
    back: bool,
}

#[derive(Default)]
struct Ped {
    model: u32,
    body: u64,
    /// The server's outfit, and what of it this body takes: `None` with nothing left. Another body may take more.
    held: Option<Vec<Item>>,
    server: Option<Vec<Item>>,
    /// With the resource that asked last, for the log.
    script: Option<(String, Vec<Item>)>,
    own: Option<Vec<Item>>,
    /// Put on this body from here; `None`: it wears its own.
    on: Option<Vec<Item>>,
    job: Option<Job>,
    next_ms: u64,
    failing_ms: Option<u64>,
    /// Since when its own clothes are waited for.
    unread_ms: Option<u64>,
}

impl Ped {
    fn wanted(&self) -> Option<&Vec<Item>> {
        match self.held {
            Some(_) => self.server.as_ref(),
            None => self.script.as_ref().map(|(_, i)| i),
        }
    }

    /// Another body: nothing was put on it.
    fn undressed(&mut self) {
        (self.on, self.job, self.failing_ms, self.unread_ms) = (None, None, None, None);
        self.server.clone_from(&self.held);
    }
}

#[derive(Default)]
pub(crate) struct Clothes {
    session: bool,
    peds: BTreeMap<Entity, Ped>,
    /// The server's outfit whose answer is due.
    owed: Option<u16>,
    said: BTreeSet<(String, String)>,
    pub(crate) log: Vec<String>,
}

impl Clothes {
    /// A session began or ended: nothing scripts put on outlives it.
    pub(crate) fn reset(&mut self, session: bool) {
        (self.session, self.owed) = (session, None);
        self.peds.retain(|e, _| *e == LOCAL_PED);
        self.said.clear();
        if let Some(p) = self.peds.get_mut(&LOCAL_PED) {
            (p.held, p.server, p.script) = (None, None, None);
            // The game side gives the player its own clothes back too, so nobody knows what is on.
            if p.job.take().is_some() || p.on.is_some() {
                p.on = Some(vec![]);
            }
        }
    }

    /// `resource` stopped: what it put on comes off.
    pub(crate) fn forget(&mut self, resource: &str) {
        for p in self.peds.values_mut() {
            p.script.take_if(|(r, _)| r == resource);
        }
    }

    /// Whether a server script's outfit is on `e`, or about to be.
    pub(crate) fn held(&self, e: Entity) -> bool {
        self.peds.get(&e).is_some_and(|p| p.held.is_some())
    }

    pub(crate) fn on_event(&mut self, ev: &Event) {
        let Event::Dress { rev, items } = ev else { return };
        if !self.session {
            return;
        }
        self.owed = items.is_some().then_some(*rev);
        let p = self.peds.entry(LOCAL_PED).or_default();
        p.held.clone_from(items);
        p.server.clone_from(items);
        p.failing_ms = None;
    }

    /// What `e` wears, or is about to. `None`: not read yet.
    pub(crate) fn worn(&self, host: &dyn GameHost, e: Entity) -> Result<Option<Vec<Item>>, HostError> {
        if let Some(p) = self.peds.get(&e) {
            // What scripts asked for, so the next change builds on that; while it comes off, what lies under it.
            let now = p.wanted().or(p.own.as_ref().filter(|_| p.on.is_some()));
            if now.is_some() {
                return Ok(now.cloned());
            }
        }
        host.outfit(e)
    }

    /// `resource` puts `items` on `e`, or takes off what scripts put on (`None`).
    pub(crate) fn set(&mut self, host: &dyn GameHost, e: Entity, items: Option<Vec<Item>>, resource: &str) -> Result<(), HostError> {
        host.feature(Feature::Clothes).map_err(HostError::Unsupported)?;
        if crate::host::remote_player(e).is_some() {
            return Err(HostError::failed("another player's clothes are its own game's and the server's; use SixM.SetPlayerOutfit in a server script"));
        }
        if host.entity(e).is_none_or(|i| i.kind != EntityKind::Ped) {
            return Err(HostError::failed("there is no such ped"));
        }
        if self.peds.get(&e).is_some_and(|p| p.held.is_some()) {
            return Err(HostError::failed("a server script holds this player's outfit"));
        }
        if !self.peds.contains_key(&e) && (items.is_none() || self.peds.len() >= MAX_PEDS) {
            return if items.is_none() { Ok(()) } else { Err(HostError::failed(format!("{MAX_PEDS} peds are dressed already"))) };
        }
        let p = self.peds.entry(e).or_default();
        p.script = items.map(|i| (resource.to_owned(), i));
        p.failing_ms = None;
        Ok(())
    }

    /// Once a frame, before scripts run.
    pub(crate) fn tick(&mut self, host: &mut dyn GameHost, now_ms: u64, out: &mut Vec<Event>) {
        if self.peds.is_empty() {
            return;
        }
        let off = host.feature(Feature::Clothes).err();
        if let (Some(why), Some(rev)) = (&off, self.owed.take_if(|_| off.is_some())) {
            out.push(answer(rev, dressed::OFF, vec![], why.clone()));
            let p = self.peds.entry(LOCAL_PED).or_default();
            (p.held, p.server) = (None, None);
        }
        let mut busy = self.peds.values().filter(|p| p.job.is_some()).count();
        for e in self.peds.keys().copied().collect::<Vec<_>>() {
            let Some(info) = host.entity(e) else {
                if e != LOCAL_PED {
                    self.peds.remove(&e);
                }
                continue;
            };
            let Some(p) = self.peds.get_mut(&e) else { continue };
            let body = if e == LOCAL_PED { host.body_id() } else { 0 };
            if p.model != info.model as u32 {
                if p.model != 0 {
                    p.undressed();
                    (p.own, p.script) = (None, None);
                }
                p.model = info.model as u32;
            }
            if std::mem::replace(&mut p.body, body) != body {
                p.undressed();
            }
            self.finish(host, e, now_ms, out);
            self.start(host, e, now_ms, &mut busy, out);
            // Its own clothes, and nothing to put over them.
            if self.peds.get(&e).is_some_and(|p| p.held.is_none() && p.wanted().is_none() && p.on.is_none() && p.job.is_none()) {
                self.peds.remove(&e);
            }
        }
    }

    /// What came of the outfit under way.
    fn finish(&mut self, host: &mut dyn GameHost, e: Entity, now_ms: u64, out: &mut Vec<Event>) {
        let Some(p) = self.peds.get_mut(&e) else { return };
        let Some(job) = &p.job else { return };
        let end = match host.dress_end(job.ticket) {
            Some(end) => end,
            None if now_ms.saturating_sub(job.since_ms) >= UNSEEN_MS => Err("the game never put it on".into()),
            None => return,
        };
        let Some(job) = p.job.take() else { return };
        match end {
            Err(why) => self.failed(e, why, now_ms, out),
            // Whatever the game refused of them: asking again would give the same.
            Ok(refused) if job.back => {
                (p.failing_ms, p.on) = (None, None);
                if p.wanted().is_none() {
                    p.own = None;
                }
                if !refused.is_empty() {
                    self.log.push(format!("outfit: the game refused {} of the {} items of the ped's own clothes", refused.len(), job.items.len()));
                }
            }
            Ok(refused) => {
                p.failing_ms = None;
                let has = |i: &Item| !refused.contains(&i[0]);
                let rest: Vec<Item> = job.items.iter().filter(|i| has(i)).copied().collect();
                if let Some(s) = p.server.as_mut().filter(|s| **s == job.items) {
                    s.retain(has);
                    if let Some(rev) = self.owed.take() {
                        out.push(answer(rev, dressed::WORN, refused.clone(), String::new()));
                        // The server holds the rest from here, or nothing.
                        p.held = Some(s.clone()).filter(|s| !s.is_empty());
                    }
                }
                if let Some((res, s)) = p.script.as_mut().filter(|(_, s)| *s == job.items) {
                    s.retain(has);
                    for h in &refused {
                        let text = format!("this game doesn't take item {h:#010x}; it was left out");
                        if self.said.len() < MAX_PEDS && self.said.insert((res.clone(), text.clone())) {
                            self.log.push(format!("[{res}] outfit: {text} (logged once)"));
                        }
                    }
                }
                p.server.take_if(|s| s.is_empty());
                p.script.take_if(|(_, s)| s.is_empty());
                // With nothing left the game changed nothing.
                if !rest.is_empty() {
                    p.on = Some(rest);
                }
            }
        }
    }

    fn start(&mut self, host: &mut dyn GameHost, e: Entity, now_ms: u64, busy: &mut usize, out: &mut Vec<Event>) {
        let Some(p) = self.peds.get_mut(&e) else { return };
        if p.job.is_some() {
            return;
        }
        let back = p.wanted().is_none();
        let items = match (p.wanted(), &p.on) {
            (Some(w), Some(on)) if w == on => {
                // Worn already, before the server asked.
                if let Some(rev) = self.owed.take_if(|_| p.server.is_some()) {
                    out.push(answer(rev, dressed::WORN, vec![], String::new()));
                }
                return;
            }
            (Some(w), _) => w.clone(),
            (None, None) => return,
            (None, Some(on)) => match p.own.clone() {
                Some(own) if own != *on => own,
                own => {
                    if own.is_none() {
                        self.log.push("outfit: the ped keeps what scripts put on: its own clothes couldn't be read before".into());
                    }
                    (p.on, p.own) = (None, None);
                    return;
                }
            },
        };
        let waits = e == LOCAL_PED && (host.changing_model() || host.local_body().is_none_or(|b| b.dead));
        if waits || now_ms < p.next_ms || *busy >= AT_ONCE {
            return;
        }
        let Ok(read) = host.outfit(e) else { return }; // the game isn't ready
        if p.on.is_none() && p.own.is_none() {
            p.own = read.filter(|o| !o.is_empty());
            if p.own.is_none() && now_ms.saturating_sub(*p.unread_ms.get_or_insert(now_ms)) < OWN_MS {
                return;
            }
        }
        p.next_ms = now_ms + EVERY_MS;
        match host.dress(e, &items) {
            Ok(ticket) => {
                p.job = Some(Job { ticket, since_ms: now_ms, items, back });
                *busy += 1;
            }
            Err(HostError::Failed(why)) => self.failed(e, why, now_ms, out),
            Err(HostError::Unsupported(why)) => self.give_up(e, why, now_ms, out),
        }
    }

    fn failed(&mut self, e: Entity, why: String, now_ms: u64, out: &mut Vec<Event>) {
        let Some(p) = self.peds.get_mut(&e) else { return };
        p.next_ms = now_ms + AGAIN_MS;
        if now_ms.saturating_sub(*p.failing_ms.get_or_insert(now_ms)) >= TRY_MS {
            self.give_up(e, why, now_ms, out);
        }
    }

    /// Whatever is on top doesn't go on.
    fn give_up(&mut self, e: Entity, why: String, now_ms: u64, out: &mut Vec<Event>) {
        let Some(p) = self.peds.get_mut(&e) else { return };
        p.failing_ms = None;
        if p.server.is_some() {
            match self.owed.take() {
                Some(rev) => {
                    (p.held, p.server) = (None, None);
                    out.push(answer(rev, dressed::FAILED, vec![], why));
                }
                // The others see it on the player: it is put on as soon as the game does.
                None => p.next_ms = now_ms + TRY_MS,
            }
        } else if let Some((res, _)) = p.script.take_if(|_| p.held.is_none()) {
            self.log.push(format!("[{res}] outfit: it was not put on: {why}"));
        } else {
            (p.on, p.own) = (None, None);
        }
    }
}

fn answer(rev: u16, why: u8, mut refused: Vec<u32>, mut text: String) -> Event {
    while text.len() > MAX_WHY {
        text.pop();
    }
    refused.truncate(revived_net::proto::MAX_OUTFIT);
    Event::Dressed { rev, why, refused, text }
}
