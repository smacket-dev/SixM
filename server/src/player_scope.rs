//! SixM: who is in whose scope, for FiveM's `playerEnteredScope` and `playerLeftScope` (docs/sixm/scoped-sync.md
//! "Scope events").
//!
//! A player is in another's scope while both are in the same world, both said where they are there, and, with
//! `scoped_sync`, the other's game has them streamed in ([`crate::scope`]). Each player keeps the set scripts were told
//! of; once a tick, after the stream decisions, the difference becomes [`LogLine::Scope`] lines. They travel in the
//! server's log so that scripts hear them in order with joins, leaves and bucket moves: whoever goes leaves every scope
//! first, and an ID that is used again starts with none.

use crate::{LogLine, Player, Server};

/// Player IDs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct IdSet([u128; 2]);

impl IdSet {
    pub fn set(&mut self, id: u8, on: bool) {
        let bit = 1 << (id % 128);
        let half = &mut self.0[usize::from(id / 128)];
        if on { *half |= bit } else { *half &= !bit }
    }

    pub fn without(self, other: IdSet) -> IdSet {
        IdSet([self.0[0] & !other.0[0], self.0[1] & !other.0[1]])
    }

    pub fn has(self, id: u8) -> bool {
        self.0[usize::from(id / 128)] >> (id % 128) & 1 == 1
    }

    pub fn iter(self) -> impl Iterator<Item = u8> {
        self.0.into_iter().zip([0u8, 128]).flat_map(|(mut half, first)| {
            std::iter::from_fn(move || {
                let i = half.trailing_zeros() as u8;
                (half != 0).then(|| {
                    half &= half - 1;
                    first + i
                })
            })
        })
    }
}

impl Player {
    /// Its game said where it is in this world, in this session.
    fn placed(&self) -> bool {
        self.position_receipts > 0 && self.state.is_some()
    }
}

impl Server {
    /// Whether scripts listen. Who is in whose scope is followed either way, so a resource that starts listening late
    /// hears of what changes from then on.
    pub(crate) fn set_scope_events(&mut self, on: bool) {
        self.each_world(|_, w| w.scope_events = on);
    }

    /// The players in player `of`'s scope, as scripts were told.
    pub fn players_in_scope(&self, of: u8) -> Vec<u8> {
        self.all_players().find(|p| p.id == of).map(|p| p.around.iter().collect()).unwrap_or_default()
    }

    fn scope_line(&mut self, entered: bool, id: u8, of: u8) {
        if self.scope_events {
            self.log.push(LogLine::Scope { entered, id, of });
        }
    }

    /// Once a tick in each world, after its stream decisions.
    pub(crate) fn player_scopes(&mut self) {
        let mut placed = IdSet::default();
        self.players.values().filter(|p| p.placed()).for_each(|p| placed.set(p.id, true));
        let mut changes = Vec::new();
        for p in self.players.values_mut() {
            let mut now = if p.placed() { placed.without(p.scope.streamed_out()) } else { IdSet::default() };
            now.set(p.id, false);
            let was = std::mem::replace(&mut p.around, now);
            if was != now {
                changes.extend(was.without(now).iter().map(|id| (false, id, p.id)));
                changes.extend(now.without(was).iter().map(|id| (true, id, p.id)));
            }
        }
        changes.into_iter().for_each(|(entered, id, of)| self.scope_line(entered, id, of));
    }

    /// Player `id` is about to go from this world: it leaves every scope, and everyone leaves its own.
    pub(crate) fn leaves_scopes(&mut self, id: u8) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let own = std::mem::take(&mut p.around);
        let mut of = Vec::new();
        for other in self.players.values_mut().filter(|o| o.around.has(id)) {
            other.around.set(id, false);
            of.push(other.id);
        }
        of.into_iter().for_each(|of| self.scope_line(false, id, of));
        own.iter().for_each(|other| self.scope_line(false, other, id));
    }
}

#[cfg(test)]
mod tests {
    use super::IdSet;

    #[test]
    fn id_sets_hold_every_id() {
        let ids = [0, 1, 127, 128, 254, 255];
        let mut s = IdSet::default();
        ids.iter().for_each(|id| s.set(*id, true));
        assert_eq!(s.iter().collect::<Vec<_>>(), ids);
        s.set(128, false);
        assert!(!s.has(128) && s.has(255));
        let mut one = IdSet::default();
        one.set(255, true);
        assert_eq!(s.without(one).iter().collect::<Vec<_>>(), [0, 1, 127, 254]);
    }
}
