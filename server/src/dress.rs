//! SixM v0.4 (protocol 35): what players wear (docs/sixm/clothing.md).
//!
//! A player's game reports its outfit, and the server relays the newest report, at most [`RELAY_RATE`] a second. A script's
//! outfit is held here instead: the other players are shown it from the moment the script sets it, whatever the
//! player's game says, and the player's own game is told to wear it. What that game doesn't have comes off again, and
//! a game that can't dress its player ends the hold, so everybody sees the same.

use revived_net::proto::order::next_rev;
use revived_net::proto::outfit::{self, dressed, Item};
use revived_net::proto::Event;

use crate::{combat, LogLine, Player, Server, Settling};

/// The shortest time between two outfits sent to a player's own game.
pub const SEND_US: u64 = 250_000;
/// Outfits of one player told to the others a second, and at once after a while without.
pub const RELAY_RATE: f64 = 2.0;
pub const RELAY_BURST: f64 = 3.0;
/// Lines in the log about one player's outfits: a few at once, then one every five seconds.
const LOG_RATE: f64 = 0.2;
const LOG_BURST: f64 = 5.0;

struct Held {
    items: Vec<Item>,
    resource: String,
}

/// One player's outfit from scripts. Lives in its `Player` and moves with it between worlds.
pub struct Dress {
    held: Option<Held>,
    /// The game hasn't been told what is held now.
    due: bool,
    rev: u16,
    answered: bool,
    sent_us: u64,
    /// This session's game can't dress its player, and why.
    off: Option<String>,
    lines: combat::Bucket,
    /// The others haven't been told what it wears now.
    relay: bool,
    relays: combat::Bucket,
}

impl Default for Dress {
    fn default() -> Self {
        Self { held: None, due: false, rev: 0, answered: true, sent_us: 0, off: None, lines: combat::Bucket::new(LOG_BURST), relay: false, relays: combat::Bucket::new(RELAY_BURST) }
    }
}

impl Dress {
    /// The others are to be told again: a new report, or a new world.
    pub(crate) fn show(&mut self) {
        self.relay = true;
    }

    /// A new session of the same player: its game starts over in its own clothes.
    pub(crate) fn restart(&mut self) {
        (self.rev, self.answered, self.sent_us, self.off) = (0, true, 0, None);
        self.due = self.held.is_some();
    }
}

/// `then` 0: never yet.
fn over(then: u64, wait: u64, now_us: u64) -> bool {
    then == 0 || now_us.saturating_sub(then) >= wait
}

impl Player {
    /// The outfit the others see: a script's, or what its game reports (with the part behind the items).
    pub(crate) fn wears(&self) -> Option<&Vec<Item>> {
        self.dress.held.as_ref().map(|h| &h.items).or(self.outfit.as_ref())
    }
}

impl Server {
    /// Player `id` wears `items` from now on, or its own clothes again (`None`), wherever it is. False if there is no such
    /// player or the outfit is no valid one.
    pub fn dress_player(&mut self, id: u8, items: Option<Vec<Item>>, resource: &str, now_us: u64) -> bool {
        if items.as_ref().is_some_and(|i| !outfit::valid(i)) {
            return false;
        }
        let Some(bucket) = self.world_of(id) else { return false };
        let w = self.world_mut(bucket);
        let Some(p) = w.players.get_mut(&id) else { return false };
        let d = &mut p.dress;
        if d.held.as_ref().map(|h| &h.items) == items.as_ref() {
            return true;
        }
        if let (Some(why), Some(_)) = (&d.off, &items) {
            if d.lines.take(now_us, LOG_RATE, LOG_BURST) {
                w.log.push(LogLine::Order { text: format!("[{resource}] the outfit for player #{id} ({}) was not put on: {why}", p.name) });
            }
            return true;
        }
        d.held = items.map(|items| Held { items, resource: resource.to_owned() });
        d.due = d.off.is_none();
        d.show();
        true
    }

    /// Called every tick of this world.
    pub(crate) fn dress_tick(&mut self, now_us: u64) {
        let mut relays = Vec::new();
        for p in self.players.values_mut() {
            let settling = matches!(p.settling, Settling::Sending(_));
            let d = &mut p.dress;
            if d.due && !settling && over(d.sent_us, SEND_US, now_us) {
                d.due = false;
                // Nothing to take off where nothing was put on.
                if d.held.is_some() || d.rev != 0 {
                    (d.rev, d.sent_us, d.answered) = (next_rev(d.rev), now_us, d.held.is_none());
                    p.conn.send_event(Event::Dress { rev: d.rev, items: d.held.as_ref().map(|h| h.items.clone()) });
                }
            }
            if p.dress.relay && p.dress.relays.take(now_us, RELAY_RATE, RELAY_BURST) {
                p.dress.relay = false;
                if let Some(items) = p.wears().cloned() {
                    relays.push((p.id, items));
                }
            }
        }
        for (id, items) in relays {
            self.broadcast(Event::Outfit { id, items }, Some(id));
        }
    }

    /// Player `id`'s game says what it wears (`Event::Outfit`).
    pub(crate) fn outfit_report(&mut self, id: u8, items: Vec<Item>) {
        let Some(p) = self.players.get_mut(&id) else { return };
        // While a script's outfit is on, that is what it reports: its own clothes are the ones from before.
        match &p.dress.held {
            Some(h) if p.outfit.is_some() || outfit::items(&items) == h.items => {}
            Some(_) => p.outfit = Some(items),
            None => {
                p.outfit = Some(items);
                p.dress.show();
            }
        }
    }

    /// Player `id`'s game says what came of outfit `rev`. Only the first answer to the newest one counts.
    pub(crate) fn outfit_answer(&mut self, id: u8, rev: u16, why: u8, refused: &[u32], text: &str, now_us: u64) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let d = &mut p.dress;
        if rev != d.rev || std::mem::replace(&mut d.answered, true) {
            return;
        }
        let text = match crate::orders::plain(text) {
            t if t.is_empty() => "its game gave no reason".to_owned(),
            t => t,
        };
        if why == dressed::OFF {
            d.off = Some(text.clone());
        } else if d.due {
            return; // about an outfit scripts have changed since
        }
        let Some(held) = &mut d.held else { return };
        let said = if why == dressed::WORN {
            let gone: Vec<String> = held.items.iter().filter(|[h, _]| refused.contains(h)).map(|[h, _]| format!("{h:#010x}")).collect();
            if gone.is_empty() {
                return;
            }
            held.items.retain(|[h, _]| !refused.contains(h));
            let rest = if held.items.is_empty() { "nothing of the outfit is left" } else { "the rest was put on" };
            format!("its game doesn't take item {}; {rest}", gone.join(", "))
        } else {
            held.items.clear();
            text
        };
        let line = format!("[{}] outfit for player #{id} ({}): {said}", held.resource, p.name);
        if held.items.is_empty() {
            (d.held, d.due) = (None, false);
        }
        d.show();
        if d.lines.take(now_us, LOG_RATE, LOG_BURST) {
            self.log.push(LogLine::Order { text: line });
        }
    }

    /// The items player `id`'s game says it wears, wherever the player is, and those a script's outfit holds on it.
    pub fn player_outfit(&self, id: u8) -> (Option<&[Item]>, Option<&[Item]>) {
        let p = self.world_of(id).and_then(|b| self.world(b)).and_then(|w| w.players.get(&id));
        (p.and_then(|p| p.outfit.as_deref()).map(outfit::items), p.and_then(|p| p.dress.held.as_ref()).map(|h| h.items.as_slice()))
    }
}
