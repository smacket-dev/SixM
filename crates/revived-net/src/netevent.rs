//! SixM v0.4 (protocol 5): script network events on the client side.
//!
//! [`ClientEvents`] is what a client's script runtime talks to: it registers the event names scripts may
//! receive from the server (FiveM's `RegisterNetEvent`), puts chunked events back together, and drops (and
//! counts) events nobody registered. [`ClientLink::trigger_server_event`] sends one (FiveM's
//! `TriggerServerEvent`). Behaviour follows FiveM's public documentation of network events, not its source.

use std::collections::BTreeSet;

use revived_proto::netevent::{pack, split, unpack_event, Arg, Reassembly, SendError};
use revived_proto::Event;

use crate::latent::LatentReceiver;
use crate::{ClientLink, LinkEvent};

/// Most reliable events a client lets wait before it refuses to queue another script event.
pub const MAX_CLIENT_BACKLOG: usize = 256;

/// One server event for the client's scripts.
#[derive(Clone, Debug, PartialEq)]
pub struct Delivery {
    pub name: String,
    pub args: Vec<Arg>,
}

/// What the client dropped, for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventStats {
    pub delivered: u64,
    /// Whole events no script registered.
    pub unregistered: u64,
    /// Whole events whose payload didn't unpack.
    pub malformed: u64,
}

/// The client's network event dispatcher.
#[derive(Debug, Default)]
pub struct ClientEvents {
    registered: BTreeSet<String>,
    reassembly: Reassembly,
    latent: LatentReceiver,
    pub stats: EventStats,
}

impl ClientEvents {
    /// Lets the server's `name` events reach scripts.
    pub fn register(&mut self, name: &str) {
        self.registered.insert(name.to_string());
    }

    pub fn unregister(&mut self, name: &str) {
        self.registered.remove(name);
    }

    pub fn is_registered(&self, name: &str) -> bool {
        self.registered.contains(name)
    }

    /// Chunks that made no sense (see [`Reassembly::broken`]).
    pub fn broken_chunks(&self) -> u64 {
        self.reassembly.broken + self.latent.broken
    }

    /// Feed it every [`LinkEvent`] in order. Returns a registered server event once it is whole. A new
    /// session (a Welcome) forgets any half-received event.
    pub fn on_link_event(&mut self, ev: &LinkEvent) -> Option<Delivery> {
        match ev {
            LinkEvent::Joined { .. } => {
                self.reassembly.reset();
                self.latent.reset();
                None
            }
            LinkEvent::Event(Event::ScriptEvent { head, data }) => {
                let (name, payload) = self.reassembly.push(head.clone(), data.clone())?;
                self.whole(name, &payload)
            }
            LinkEvent::Event(Event::Latent { id, part, data }) => {
                let (name, payload) = self.latent.push(*id, part.clone(), data)?;
                self.whole(name, &payload)
            }
            _ => None,
        }
    }

    fn whole(&mut self, name: String, payload: &[u8]) -> Option<Delivery> {
        if !self.registered.contains(&name) {
            self.stats.unregistered += 1;
            return None;
        }
        match unpack_event(payload) {
            Ok(args) => {
                self.stats.delivered += 1;
                Some(Delivery { name, args })
            }
            Err(_) => {
                self.stats.malformed += 1;
                None
            }
        }
    }
}

impl ClientLink {
    /// FiveM's `TriggerServerEvent`: sends event `name` with `args` to the server, reliably and in order
    /// with every other script event. Refused when not joined, for a bad name, a payload over
    /// [`revived_proto::netevent::MAX_EVENT_PAYLOAD`], or while [`MAX_CLIENT_BACKLOG`] events wait.
    pub fn trigger_server_event(&mut self, name: &str, args: &[Arg]) -> Result<(), SendError> {
        if self.player_id().is_none() {
            return Err(SendError::NoTarget);
        }
        let chunks = split(name, &pack(args))?;
        if self.unacked_events() + chunks.len() > MAX_CLIENT_BACKLOG {
            return Err(SendError::Backlog);
        }
        for c in chunks {
            self.send_event(c);
        }
        Ok(())
    }
}
