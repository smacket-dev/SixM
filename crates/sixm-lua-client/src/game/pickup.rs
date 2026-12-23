//! SixM v0.2 (protocol 26): shows the pickups of the player's routing bucket: a prop of this game's own for each
//! one near the player, through [`GameHost`](crate::GameHost). The server decides who collects one and gives the
//! reward (docs/sixm/pickups.md), so a game that can't show props (a group its build check turned off) still
//! collects.

use std::collections::{BTreeMap, BTreeSet};

use revived_net::proto::pickup::{PickupView, Pickups};
use revived_net::proto::Event;

use crate::host::{Entity, EntityKind, Feature, HostError};
use crate::ClientSide;

/// Props are made within this distance of the player, nearest first, and stay until the second one.
const SHOW_M: f64 = 100.0;
const KEEP_M: f64 = 120.0;
/// Most props at once: scripts share the game's room for made entities.
const MAX_SHOWN: usize = 64;
/// How often the props are looked at.
const STEP_MS: u64 = 200;
/// A prop the game doesn't have this long after it was asked for is made again.
const REMAKE_MS: u64 = 5_000;

struct Prop {
    entity: Entity,
    look: PickupView,
    made_ms: u64,
    /// Held in place, or this game can't. A new prop may take the game a moment, so it is tried until then.
    held: bool,
}

#[derive(Default)]
pub(crate) struct Props {
    view: Pickups,
    shown: BTreeMap<u32, Prop>,
    /// Models asked of the game for props still to be made, by the game's full hash.
    requested: BTreeSet<u64>,
    /// Problems logged already.
    said: BTreeSet<String>,
    next_ms: u64,
    pub(crate) log: Vec<String>,
}

impl Props {
    fn note(&mut self, why: String) {
        if self.said.len() < 64 && self.said.insert(why.clone()) {
            self.log.push(format!("pickup props: {why}"));
        }
    }
}

fn remove(side: &ClientSide, which: impl Fn(&u32, &Prop) -> bool) {
    let gone: Vec<(u32, Entity)> = side.pickups.borrow().shown.iter().filter(|(id, p)| which(id, p)).map(|(id, p)| (*id, p.entity)).collect();
    for (id, e) in gone {
        let _ = side.host.borrow_mut().delete_entity(e);
        side.pickups.borrow_mut().shown.remove(&id);
    }
}

/// Whether a prop waits for this model (full hash).
pub(crate) fn wants(side: &ClientSide, model: u64) -> bool {
    side.pickups.borrow().requested.contains(&model)
}

fn release(side: &ClientSide, keep: &BTreeSet<u64>) {
    let done: Vec<u64> = side.pickups.borrow().requested.difference(keep).copied().collect();
    for m in done {
        // The game holds a model once however often it was asked for: a script's request keeps it.
        if !side.models.borrow().values().any(|held| held.contains(&m)) && !crate::entities::wants(side, m) {
            side.host.borrow_mut().release_model(m);
        }
        side.pickups.borrow_mut().requested.remove(&m);
    }
}

/// The session started or ended.
pub(crate) fn reset(side: &ClientSide) {
    remove(side, |_, _| true);
    release(side, &BTreeSet::new());
    *side.pickups.borrow_mut() = Props::default();
}

/// `Pickup`, `PickupOut` or `MapReset`.
pub(crate) fn on_event(side: &ClientSide, ev: &Event) {
    let mut b = side.pickups.borrow_mut();
    b.view.apply(ev);
    b.next_ms = 0;
}

/// Pickups of the bucket that can be collected now, and props shown.
pub(crate) fn counts(side: &ClientSide) -> (usize, usize) {
    let b = side.pickups.borrow();
    (b.view.0.len(), b.shown.len())
}

/// Once a frame, before scripts run.
pub(crate) fn tick(side: &ClientSide, now_ms: u64) {
    {
        let mut b = side.pickups.borrow_mut();
        if now_ms < b.next_ms || (b.view.0.is_empty() && b.shown.is_empty() && b.requested.is_empty()) {
            return;
        }
        b.next_ms = now_ms + STEP_MS;
    }
    // What was collected goes at once, also while the player isn't in the world.
    let view = side.pickups.borrow().view.clone();
    remove(side, |id, p| view.0.get(id) != Some(&p.look));
    let Some(me) = side.host.borrow().local_player().map(|p| p.pos) else { return };
    let off = [Feature::Models, Feature::Spawning, Feature::Objects].into_iter().find_map(|f| side.host.borrow().feature(f).err());
    if let Some(why) = off {
        side.pickups.borrow_mut().note(format!("off in this game ({why}); pickups are still collected"));
        return;
    }
    let far = |look: &PickupView| (0..3).map(|i| (f64::from(look.pos[i]) - me[i]).powi(2)).sum::<f64>().sqrt();
    let mut near: Vec<(f64, u32, PickupView)> = {
        let b = side.pickups.borrow();
        let reach = |id: &u32| if b.shown.contains_key(id) { KEEP_M } else { SHOW_M };
        view.0.iter().filter(|(_, v)| v.model != 0).map(|(id, v)| (far(v), *id, *v)).filter(|(d, id, _)| *d <= reach(id)).collect()
    };
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.truncate(MAX_SHOWN);
    let wanted: BTreeSet<u32> = near.iter().map(|(_, id, _)| *id).collect();
    remove(side, |id, p| {
        let lost = now_ms.saturating_sub(p.made_ms) >= REMAKE_MS && side.host.borrow().entity(p.entity).is_none();
        !wanted.contains(id) || lost
    });
    let mut loading = BTreeSet::new();
    for (_, id, look) in near {
        if side.pickups.borrow().shown.contains_key(&id) {
            continue;
        }
        match show(side, &look) {
            Ok(Shown::Made(entity)) => {
                side.pickups.borrow_mut().shown.insert(id, Prop { entity, look, made_ms: now_ms, held: false });
            }
            Ok(Shown::Loading(model)) => {
                loading.insert(model);
            }
            Ok(Shown::NotReady) => {}
            Err(HostError::Unsupported(why) | HostError::Failed(why)) => side.pickups.borrow_mut().note(why),
        }
    }
    release(side, &loading);
    // Nobody kicks one away from where the server has it.
    let loose: Vec<(u32, Entity)> = side.pickups.borrow().shown.iter().filter(|(_, p)| !p.held).map(|(id, p)| (*id, p.entity)).collect();
    for (id, e) in loose {
        let done = !matches!(side.host.borrow_mut().freeze(e, true), Err(HostError::Failed(_)));
        if let Some(p) = side.pickups.borrow_mut().shown.get_mut(&id) {
            p.held = done;
        }
    }
}

enum Shown {
    Made(Entity),
    /// The model (full hash) is still streaming in.
    Loading(u64),
    /// The game hasn't started far enough to say what models it has.
    NotReady,
}

/// Makes the prop.
fn show(side: &ClientSide, look: &PickupView) -> Result<Shown, HostError> {
    let model = u64::from(look.model);
    let mut host = side.host.borrow_mut();
    let info = match host.model(model) {
        Err(HostError::Failed(_)) => return Ok(Shown::NotReady),
        m => m?,
    };
    let info = info.filter(|m| m.kind == EntityKind::Object).ok_or_else(|| HostError::failed(format!("{model:#x} is no prop of this game")))?;
    if !info.loaded {
        if side.pickups.borrow_mut().requested.insert(info.hash) {
            host.request_model(info.hash)?;
        }
        return Ok(Shown::Loading(info.hash));
    }
    host.create_object(model, look.pos.map(f64::from), f64::from(look.heading)).map(Shown::Made)
}
