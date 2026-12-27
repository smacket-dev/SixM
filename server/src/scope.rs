//! SixM per-connection interest management. Since protocol 4 a peer that leaves
//! the receiver's interest radius is streamed out explicitly (`StreamOut`) and
//! sampled every `distant_interval_ms`; `StreamIn` restores the full rate.

use std::collections::{HashMap, VecDeque};

use revived_net::proto::{AmbientEntity, AmbientKind, Event};

use crate::ambient::Ambient;
use crate::config::Streaming;
use crate::player_scope::IdSet;

/// Real ticks start a little late by varying amounts. Without slack, a peer sent on a late tick
/// misses the tick 200 ms later by a fraction of a millisecond and waits 250 ms: the client's
/// whole extrapolation limit. Half a tick of slack keeps the interval at four ticks.
const DISTANT_SLACK_US: u64 = crate::TICK_US / 2;

/// A peer starts streamed in, as it is for a client from its Join until a `StreamOut`.
#[derive(Default)]
struct Peer {
    out: bool,
    sent_us: Option<u64>,
}

type Key = (AmbientKind, u16);

#[derive(Default)]
pub(super) struct Scope {
    /// By player id, up to the highest one seen.
    peers: Vec<Peer>,
    // Version queued reliably for each currently visible entity.
    revisions: HashMap<Key, u64>,
    /// The peers streamed out now.
    out: IdSet,
}

impl Scope {
    pub fn forget(&mut self, id: u8) {
        if let Some(p) = self.peers.get_mut(usize::from(id)) {
            *p = Peer::default();
        }
        self.out.set(id, false);
    }

    pub fn streamed_out(&self) -> IdSet {
        self.out
    }

    fn peer(&mut self, id: u8) -> &mut Peer {
        let i = usize::from(id);
        if i >= self.peers.len() {
            self.peers.resize_with(i + 1, Peer::default);
        }
        &mut self.peers[i]
    }

    /// How long ago a sample of peer `id` was last sent; `None`: never.
    pub fn waited_us(&mut self, id: u8, now_us: u64) -> Option<u64> {
        self.peer(id).sent_us.map(|t| now_us.saturating_sub(t))
    }

    /// A sample of peer `id` went out. One that was due but had no room stays due.
    pub fn sent(&mut self, id: u8, now_us: u64) {
        self.peer(id).sent_us = Some(now_us);
    }

    /// Whether a sample of peer `id` at `pos` is due for this receiver (at `focus`, `None` while it has no
    /// position), and the stream event it needs first, if `id` just crossed the receiver's radius.
    pub fn due(
        &mut self,
        id: u8,
        focus: Option<[f64; 3]>,
        pos: [f64; 3],
        now_us: u64,
        streaming: &Streaming,
    ) -> (bool, Option<Event>) {
        self.peer(id); // makes room for it
        let peer = &mut self.peers[usize::from(id)];
        let mut change = None;
        // A receiver still loading has no focus: its peers keep their state and get the full rate.
        if let Some(a) = focus {
            let close = streaming.interest().in_focus(!peer.out, a, pos);
            if close == peer.out {
                peer.out = !close;
                self.out.set(id, !close);
                change = Some(if close { Event::StreamIn { id } } else { Event::StreamOut { id } });
            }
        }
        if focus.is_some() && peer.out {
            let interval_us = u64::from(streaming.distant_interval_ms) * 1000;
            // Always bootstrap new peers, unless streamed-out peers get no samples at all.
            if interval_us == 0
                || peer
                    .sent_us
                    .is_some_and(|t| now_us.saturating_sub(t) < interval_us.saturating_sub(DISTANT_SLACK_US))
            {
                return (false, change);
            }
        }
        (true, change)
    }

    pub fn clear_appearances(&mut self) {
        self.revisions.clear();
    }

    pub fn appearances(
        &mut self,
        ambient: &Ambient,
        host: u8,
        visible: &[AmbientEntity],
        backlog: &mut VecDeque<Event>,
    ) {
        let mut next = HashMap::with_capacity(visible.len());
        for entity in visible {
            let key = (entity.kind, entity.key);
            let known = self.revisions.get(&key).copied();
            if let Some((revision, event)) = ambient.changed_appearance(host, entity, known) {
                // Replace pending changes in place so busy entities keep their queue position.
                // New entries cannot already be pending. Avoid scanning a whole
                // join backlog once per entity on the first relay.
                let pending = known.and_then(|_| {
                    backlog
                        .iter_mut()
                        .find(|old| super::same_subject(old, &event))
                });
                if let Some(old) = pending {
                    *old = event;
                } else {
                    backlog.push_back(event);
                }
                next.insert(key, revision);
            } else if let Some(revision) = known {
                next.insert(key, revision);
            }
        }
        // Only unsent work can be cancelled. Already sequenced reliable events
        // must drain in order. World object history survives all scope changes.
        backlog.retain(|ev| match ev {
            Event::AmbientOutfit { key, .. } => next.contains_key(&(AmbientKind::Ped, *key)),
            Event::VehicleLook { id: 0, key, .. } => {
                next.contains_key(&(AmbientKind::Vehicle, *key))
            }
            _ => true,
        });
        self.revisions = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TICK_US;
    use revived_net::focus::{ENTER_M, EXIT_M};

    const DISTANT_INTERVAL_US: u64 = 200_000;

    impl Scope {
        /// [`Scope::due`] with room for everyone who is.
        fn sample(&mut self, id: u8, focus: Option<[f64; 3]>, pos: [f64; 3], now_us: u64, st: &Streaming) -> (bool, Option<Event>) {
            let r = self.due(id, focus, pos, now_us, st);
            if r.0 {
                self.sent(id, now_us);
            }
            r
        }
    }

    #[test]
    fn a_distant_peer_without_room_stays_due() {
        let mut scope = Scope::default();
        let st = Streaming::default();
        let due = |scope: &mut Scope, tick: u64| scope.due(2, Some([0.0; 3]), [0.0, 0.0, 1500.0], tick * TICK_US, &st).0;
        assert!(due(&mut scope, 1) && due(&mut scope, 2), "never sent");
        scope.sent(2, 2 * TICK_US);
        assert!(!due(&mut scope, 3) && due(&mut scope, 6) && due(&mut scope, 7));
        assert_eq!(scope.waited_us(2, 7 * TICK_US), Some(5 * TICK_US));
        scope.forget(2);
        assert_eq!(scope.waited_us(2, 7 * TICK_US), None);
    }

    #[test]
    fn boundary_hysteresis_immediate_reentry_and_id_reuse() {
        let mut scope = Scope::default();
        let st = Streaming::default();
        let mut tick = 0;
        let mut at = |scope: &mut Scope, z| {
            tick += 1;
            scope.sample(2, Some([0.0; 3]), [0.0, 0.0, z], tick * TICK_US, &st)
        };
        let out = Some(Event::StreamOut { id: 2 });
        let into = Some(Event::StreamIn { id: 2 });
        assert_eq!(at(&mut scope, 1500.0), (true, out.clone()));
        assert_eq!(at(&mut scope, 1050.0), (false, None));
        assert_eq!(at(&mut scope, ENTER_M), (true, into.clone()));
        assert_eq!(at(&mut scope, EXIT_M), (true, None));
        assert_eq!(at(&mut scope, EXIT_M + 1.0), (false, out.clone()));
        assert_eq!(at(&mut scope, 1050.0), (false, None));
        scope.forget(2);
        assert_eq!(at(&mut scope, 1500.0), (true, out));
        // No receiver position: full rate, and the peer's state is left alone.
        assert_eq!(scope.sample(2, None, [0.0; 3], 8 * TICK_US, &st), (true, None));
        assert_eq!(at(&mut scope, 10.0), (true, into));
    }

    #[test]
    fn radii_and_interval_come_from_the_world_settings() {
        let st = Streaming { radius_m: 300, hysteresis_m: 30, distant_interval_ms: 0 };
        let mut scope = Scope::default();
        let at = |scope: &mut Scope, x, k: u64| scope.sample(5, Some([0.0; 3]), [x, 0.0, 0.0], k * TICK_US, &st);
        assert_eq!(at(&mut scope, 320.0, 1), (true, None), "starts streamed in, inside the exit radius");
        assert_eq!(at(&mut scope, 331.0, 2), (false, Some(Event::StreamOut { id: 5 })), "interval 0: no samples");
        for k in 3..40 {
            assert_eq!(at(&mut scope, 2000.0, k), (false, None));
        }
        assert_eq!(at(&mut scope, 300.0, 40), (true, Some(Event::StreamIn { id: 5 })));
    }

    #[test]
    fn distant_peers_get_every_fourth_tick_despite_late_ticks() {
        let mut scope = Scope::default();
        // Every tick starts 0-3 ms late, the latest first, as a real loop can.
        let late = [3_000, 0, 1_000, 2_000, 0, 3_000, 0];
        let sent: Vec<u64> = (0..40u64)
            .map(|k| k * TICK_US + late[k as usize % late.len()])
            .filter(|&t| scope.sample(2, Some([0.0; 3]), [0.0, 0.0, 1500.0], t, &Streaming::default()).0)
            .collect();
        assert_eq!(sent.len(), 10, "{sent:?}");
        assert!(sent.windows(2).all(|w| w[1] - w[0] < DISTANT_INTERVAL_US + TICK_US / 2), "{sent:?}");
    }

    #[test]
    fn unsent_changes_coalesce_and_exit_preserves_object_history() {
        let mut ambient = Ambient::default();
        ambient.offer(1, true);
        let car = AmbientEntity {
            key: 9,
            ..Default::default()
        };
        let mut scope = Scope::default();
        let object = Event::WorldObject {
            id: 0,
            model: 3,
            pos: [0.0; 3],
            state: 1,
        };
        let mut queue = VecDeque::from([object.clone()]);
        for part in [1, 2, 3] {
            assert!(ambient.look(1, car.key, &[part]));
            scope.appearances(&ambient, 1, &[car], &mut queue);
        }
        assert_eq!(queue.len(), 2);
        assert_eq!(
            queue[1],
            Event::VehicleLook {
                id: 0,
                key: 9,
                items: vec![3]
            }
        );
        scope.appearances(&ambient, 1, &[], &mut queue);
        assert_eq!(queue, [object]);
    }
}
