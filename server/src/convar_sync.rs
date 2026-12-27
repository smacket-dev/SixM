//! SixM v0.4 (protocol 28): sending replicated convars to players (docs/protocol.md "Replicated convars").
//!
//! The script host gives the server the convars clients may read ([`Server::set_client_convars`]). A new session gets
//! all of them ahead of its client resources, so scripts read them from their first line. Changes go to every player in
//! every routing bucket, at most [`CHANGE_RATE`] bytes a second: a convar that changes faster is sent less often, and
//! its last value always goes out.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use revived_net::proto::convar::convar_events;
use revived_net::Connection;

use crate::Server;

/// Bytes of changes (names and values) each player is sent a second, and at once.
pub const CHANGE_RATE: usize = 8 * 1024;
pub const CHANGE_BURST: usize = 16 * 1024;

/// Name and value, by lower-case name.
pub(crate) type ClientConvars = Arc<BTreeMap<String, (String, String)>>;

/// Changes on their way to players already in. The root world's.
#[derive(Debug, Default)]
pub(crate) struct ConvarChanges {
    /// Lower-case names to send the newest value of, in the order they changed; each once.
    waiting: VecDeque<String>,
    /// Bytes sent and not yet paid off at [`CHANGE_RATE`], as of `at_us`.
    spent: usize,
    at_us: u64,
}

/// Every convar, queued on a new session.
pub(crate) fn announce(vars: &ClientConvars, conn: &mut Connection) {
    for ev in convar_events(vars.values().map(|(n, v)| (n.as_str(), Some(v.as_str())))) {
        conn.send_event(ev);
    }
}

impl Server {
    /// The convars clients may read, by name. Players are told what changed.
    pub fn set_client_convars<'a>(&mut self, vars: impl IntoIterator<Item = (&'a str, &'a str)>, now_us: u64) {
        let new: BTreeMap<String, (String, String)> =
            vars.into_iter().map(|(n, v)| (n.to_ascii_lowercase(), (n.to_string(), v.to_string()))).collect();
        let old = self.client_convars.clone();
        let gone = old.keys().filter(|k| !new.contains_key(*k));
        let changed = new.iter().filter(|(k, v)| old.get(*k) != Some(v)).map(|(k, _)| k);
        for k in gone.chain(changed) {
            if !self.convar_changes.waiting.contains(k) {
                self.convar_changes.waiting.push_back(k.clone());
            }
        }
        let new = Arc::new(new);
        self.each_world(|_, w| w.client_convars = new.clone());
        self.send_convar_changes(now_us);
    }

    /// Sends the changes due now. Every tick.
    pub(crate) fn send_convar_changes(&mut self, now_us: u64) {
        let c = &mut self.convar_changes;
        let paid = now_us.saturating_sub(c.at_us).saturating_mul(CHANGE_RATE as u64) / 1_000_000;
        if paid > 0 {
            c.spent = c.spent.saturating_sub(usize::try_from(paid).unwrap_or(usize::MAX));
            c.at_us = now_us;
        }
        let vars = self.client_convars.clone();
        let mut due = Vec::new();
        while c.spent < CHANGE_BURST {
            let Some(k) = c.waiting.pop_front() else { break };
            let value = vars.get(&k).map(|(_, v)| v.clone());
            c.spent += k.len() + value.as_ref().map_or(0, String::len);
            due.push((k, value));
        }
        if due.is_empty() {
            return;
        }
        // The name as the server wrote it; one no longer replicated goes by its lower-case name (names ignore case).
        let events = convar_events(due.iter().map(|(k, v)| (vars.get(k).map_or(k.as_str(), |(n, _)| n.as_str()), v.as_deref())));
        self.each_world(|_, w| {
            for p in w.players.values_mut() {
                for ev in &events {
                    p.conn.send_event(ev.clone());
                }
            }
        });
    }

    /// SixM: the limits the owner's convars set (limiters.rs).
    pub fn set_limits(&mut self, limits: crate::limiters::Limits) {
        self.each_world(|_, w| w.limits = limits.clone());
    }

    /// The server's public details (`sets`), for the status answer.
    pub fn set_info_vars(&mut self, vars: Vec<(String, String)>) {
        self.info_vars = vars;
    }
}
