//! SixM v0.3 (protocol 9): proximity voice. The server decides who hears every frame (docs/protocol.md "Voice",
//! docs/sixm/voice.md); clients only say how they talk.
//!
//! Behaviour follows FiveM's public documentation of voice (docs.fivem.net "Voice"): proximity talking with a
//! talker range, voice targets 1 to 30 naming players and channels, the legacy client-chosen channels and
//! channel listening (honoured only with `voice_client_channels`, FiveM's `sv_mumble` compatibility switch,
//! because they let any client listen to any channel), and the server-owned channel API (`CreateVoiceChannel`,
//! `AddPlayerToVoiceChannel`, muted and deaf members).
//!
//! Isolation: every routing bucket is its own [`crate::Server`] with its own players, so a frame can only reach
//! players of the speaker's bucket, whatever a target, channel or listen names. Server channels are shared by
//! every world ([`Shared`]), but their members hear each other only inside one bucket.
//!
//! Stale audio: a speaker's frames carry its generation (`gen`), and a receiver's carry its epoch. When who hears
//! a speaker changes (it left, changed channel or bucket, was muted, joined or left a server channel), its
//! generation rises and everyone in its world gets `VoiceEnd { id: speaker, gen }`: they drop what they hold of it
//! and any older frame still on the way. When what a receiver hears changes (its own channel, listens, deaf
//! state or bucket), its epoch rises and it alone gets `VoiceEnd { id: itself, gen: epoch }`: it drops every
//! frame it holds and every frame stamped with an older epoch.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use revived_net::proto::voice::{voice_mode, DEFAULT_VOICE_RANGE, MAX_VOICE_CHANNELS, MAX_VOICE_TARGET};

use crate::combat::Bucket;

/// Frames a speaker may send a second on average (50 is one every 20 ms) and in a burst.
pub const FRAME_RATE: f64 = 60.0;
pub const FRAME_BURST: f64 = 120.0;
/// Proximity is checked with this much slack (positions are up to a tick old on both sides).
pub const RANGE_SLACK_M: f64 = 2.0;
/// Most server voice channels at once; `CreateVoiceChannel` answers [`NO_CHANNEL`] past this.
pub const MAX_CHANNELS: usize = 1024;
/// FiveM's `CreateVoiceChannel` answer when no channel could be made.
pub const NO_CHANNEL: u16 = 65535;
/// Longest `maxDistance` of a spatial server channel, in metres.
pub const MAX_CHANNEL_DISTANCE: f32 = 10_000.0;

/// How one player talks and listens.
#[derive(Clone, Debug)]
pub struct VoiceState {
    /// Proximity range in metres (`MumbleSetTalkerProximity`). 0: nobody hears this player by proximity.
    pub range: f32,
    /// Legacy client-chosen channel (`MumbleSetVoiceChannel`); 0 = none (the world's proximity talk).
    pub channel: u32,
    /// Legacy channels this player listens to (`MumbleAddVoiceChannelListen`).
    pub listen: BTreeSet<u32>,
    /// Voice targets 1 to 30.
    pub targets: BTreeMap<u8, Target>,
    /// Generation of this player's frames as a speaker.
    pub gen: u8,
    /// Epoch of the frames this player receives.
    pub epoch: u8,
    rate: Bucket,
}

impl Default for VoiceState {
    fn default() -> Self {
        Self {
            range: DEFAULT_VOICE_RANGE,
            channel: 0,
            listen: BTreeSet::new(),
            targets: BTreeMap::new(),
            gen: 0,
            epoch: 0,
            rate: Bucket::new(FRAME_BURST),
        }
    }
}

/// A voice target: players and legacy channels. A player is held by id and the occupation (one admission) it had
/// when the target was set, so a later player given the same id never hears a target meant for the one before.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub players: BTreeMap<u8, u64>,
    pub channels: BTreeSet<u32>,
}

impl VoiceState {
    /// Takes one frame from the rate budget.
    pub fn take_frame(&mut self, now_us: u64) -> bool {
        self.rate.take(now_us, FRAME_RATE, FRAME_BURST)
    }

    /// Raises the speaker generation; returns the new one.
    pub fn bump_gen(&mut self) -> u8 {
        self.gen = self.gen.wrapping_add(1);
        self.gen
    }

    /// Raises the receiver epoch; returns the new one.
    pub fn bump_epoch(&mut self) -> u8 {
        self.epoch = self.epoch.wrapping_add(1);
        self.epoch
    }
}

/// FiveM's `CreateVoiceChannel` modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelMode {
    /// 0: every member hears every other, at full volume.
    NonSpatial,
    /// 1: members hear each other within `max_distance`, with falloff.
    Spatial,
    /// 2: custom streaming. FiveM has no API for it yet; SixM treats it as non-spatial.
    Custom,
    /// 3: spatial, deleted when its last member leaves.
    Temporary,
}

impl ChannelMode {
    pub fn from_i64(v: i64) -> Option<Self> {
        Some(match v {
            0 => Self::NonSpatial,
            1 => Self::Spatial,
            2 => Self::Custom,
            3 => Self::Temporary,
            _ => return None,
        })
    }

    fn spatial(self) -> bool {
        matches!(self, Self::Spatial | Self::Temporary)
    }
}

/// A member of a server channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Member {
    /// Can hear but not speak here.
    pub muted: bool,
    /// Can speak but not hear here.
    pub deaf: bool,
}

#[derive(Clone, Debug)]
pub struct Channel {
    pub mode: ChannelMode,
    pub max_distance: f32,
    pub members: BTreeMap<u8, Member>,
}

/// The server-owned voice channels, shared by every routing bucket, and who is on the server.
#[derive(Debug, Default)]
pub struct Channels {
    list: BTreeMap<u16, Channel>,
    /// Every joined player of every world: id → occupation.
    live: BTreeMap<u8, u64>,
    /// Players whose membership changed since the server last looked (their worlds send `VoiceEnd`s).
    changed: BTreeSet<u8>,
    /// Players the server muted (`MumbleSetPlayerMuted`): nobody hears them anywhere.
    muted: BTreeSet<u8>,
    /// Players whose server mute changed since the server last looked (they are told).
    mute_changed: BTreeSet<u8>,
}

pub type Shared = Arc<Mutex<Channels>>;

impl Channels {
    /// `CreateVoiceChannel(mode, maxDistance)`: the lowest free id from 0, or [`NO_CHANNEL`].
    pub fn create(&mut self, mode: ChannelMode, max_distance: f32) -> u16 {
        if self.list.len() >= MAX_CHANNELS || !max_distance.is_finite() {
            return NO_CHANNEL;
        }
        let id = (0..NO_CHANNEL).find(|i| !self.list.contains_key(i)).unwrap_or(NO_CHANNEL);
        if id != NO_CHANNEL {
            let max_distance = max_distance.clamp(0.0, MAX_CHANNEL_DISTANCE);
            self.list.insert(id, Channel { mode, max_distance, members: BTreeMap::new() });
        }
        id
    }

    /// `DeleteVoiceChannel`, empty or not.
    pub fn delete(&mut self, id: u16) -> bool {
        match self.list.remove(&id) {
            Some(c) => {
                self.changed.extend(c.members.keys());
                true
            }
            None => false,
        }
    }

    /// `AddPlayerToVoiceChannel`: adding again resets muted and deaf.
    pub fn add(&mut self, id: u16, player: u8) -> bool {
        let Some(c) = self.list.get_mut(&id) else { return false };
        c.members.insert(player, Member::default());
        self.changed.insert(player);
        true
    }

    /// `RemovePlayerFromVoiceChannel`; nothing if the player isn't in it.
    pub fn remove(&mut self, id: u16, player: u8) -> bool {
        let Some(c) = self.list.get_mut(&id) else { return false };
        if c.members.remove(&player).is_none() {
            return false;
        }
        self.changed.insert(player);
        if c.mode == ChannelMode::Temporary && c.members.is_empty() {
            self.list.remove(&id);
        }
        true
    }

    /// `SetPlayerMutedInVoiceChannel` / `SetPlayerDeafInVoiceChannel`.
    pub fn set_member(&mut self, id: u16, player: u8, muted: Option<bool>, deaf: Option<bool>) -> bool {
        let Some(m) = self.list.get_mut(&id).and_then(|c| c.members.get_mut(&player)) else { return false };
        let before = *m;
        if let Some(v) = muted {
            m.muted = v;
        }
        if let Some(v) = deaf {
            m.deaf = v;
        }
        if *m != before {
            self.changed.insert(player);
        }
        true
    }

    /// A player joined the server (in any world).
    pub fn joined(&mut self, player: u8, occupation: u64) {
        self.live.insert(player, occupation);
    }

    /// The occupation of joined player `player`, in any world.
    pub fn occupation(&self, player: u8) -> Option<u64> {
        self.live.get(&player).copied()
    }

    /// `MumbleSetPlayerMuted`. False if the player isn't on the server.
    pub fn set_player_muted(&mut self, player: u8, muted: bool) -> bool {
        if !self.live.contains_key(&player) {
            return false;
        }
        let changed = if muted { self.muted.insert(player) } else { self.muted.remove(&player) };
        if changed {
            self.mute_changed.insert(player);
        }
        true
    }

    /// `MumbleIsPlayerMuted`; `None` if the player isn't on the server.
    pub fn player_muted(&self, player: u8) -> Option<bool> {
        self.live.contains_key(&player).then(|| self.muted.contains(&player))
    }

    /// Players whose server mute changed since the last call, with their mute now.
    pub fn take_mute_changes(&mut self) -> Vec<(u8, bool)> {
        std::mem::take(&mut self.mute_changed).into_iter().map(|p| (p, self.muted.contains(&p))).collect()
    }

    /// A player left the server: out of every channel (FiveM removes them on disconnect).
    pub fn forget(&mut self, player: u8) {
        self.live.remove(&player);
        self.muted.remove(&player);
        self.mute_changed.remove(&player);
        let ids: Vec<u16> = self.list.iter().filter(|(_, c)| c.members.contains_key(&player)).map(|(id, _)| *id).collect();
        for id in ids {
            self.remove(id, player);
        }
        self.changed.remove(&player);
    }

    pub fn get(&self, id: u16) -> Option<&Channel> {
        self.list.get(&id)
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The channels `player` is in.
    pub fn of(&self, player: u8) -> Vec<u16> {
        self.list.iter().filter(|(_, c)| c.members.contains_key(&player)).map(|(id, _)| *id).collect()
    }

    /// Players whose membership changed since the last call.
    pub fn take_changed(&mut self) -> BTreeSet<u8> {
        std::mem::take(&mut self.changed)
    }
}

/// Server rules for voice (config keys `voice`, `voice_proximity`, `voice_client_channels`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rules {
    /// Voice relayed at all.
    pub on: bool,
    /// Players hear each other by proximity (the world's default talk). Off: only targets and channels.
    pub proximity: bool,
    /// Clients may choose legacy channels and listen to them (FiveM's `sv_mumble`). Off: their choices are kept
    /// but ignored, so a client can't listen to channels the server didn't put it in.
    pub client_channels: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self { on: true, proximity: true, client_channels: false }
    }
}

/// One player of the speaker's world, as routing sees it.
#[derive(Clone, Copy, Debug)]
pub struct Peer<'a> {
    pub id: u8,
    pub occupation: u64,
    pub pos: Option<[f64; 3]>,
    pub voice: &'a VoiceState,
}

fn dist(a: Option<[f64; 3]>, b: Option<[f64; 3]>) -> Option<f64> {
    let (a, b) = (a?, b?);
    Some(((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt())
}

/// Who hears one frame from `speaker` (one of `world`) talking to `target`, how ([`voice_mode`]) and, for
/// proximity, the range it fades out at (metres; 0 for direct). `world` is every player of the speaker's routing
/// bucket and nobody else. Each receiver appears once; hearing a frame both ways plays it direct, and hearing it
/// by proximity both ways uses the wider range.
pub fn recipients(speaker: u8, target: u8, world: &[Peer], channels: &Channels, rules: Rules) -> Vec<(u8, u8, f32)> {
    let Some(me) = world.iter().find(|p| p.id == speaker) else { return Vec::new() };
    if !rules.on || channels.muted.contains(&speaker) || target > MAX_VOICE_TARGET {
        return Vec::new();
    }
    let mut out: BTreeMap<u8, (u8, f32)> = BTreeMap::new();
    let mut hear = |id: u8, mode: u8, range: f32| {
        if id != speaker && world.iter().any(|p| p.id == id) {
            let range = if mode == voice_mode::DIRECT { 0.0 } else { range };
            let m = out.entry(id).or_insert((mode, range));
            if mode > m.0 {
                *m = (mode, 0.0); // DIRECT (1) beats PROXIMITY (0)
            } else if mode == m.0 && mode == voice_mode::PROXIMITY {
                m.1 = m.1.max(range);
            }
        }
    };
    let legacy = rules.client_channels;
    if target == 0 {
        let my_channel = if legacy { me.voice.channel } else { 0 };
        for p in world.iter().filter(|p| p.id != speaker) {
            // The world's proximity talk: both in no legacy channel (FiveM's root).
            let their_channel = if legacy { p.voice.channel } else { 0 };
            if my_channel == 0 && their_channel == 0 && rules.proximity && me.voice.range > 0.0 {
                if dist(me.pos, p.pos).is_some_and(|d| d <= f64::from(me.voice.range) + RANGE_SLACK_M) {
                    hear(p.id, voice_mode::PROXIMITY, me.voice.range);
                }
            }
            if legacy && my_channel != 0 && (their_channel == my_channel || p.voice.listen.contains(&my_channel)) {
                hear(p.id, voice_mode::DIRECT, 0.0);
            }
        }
        // Server channels the speaker may talk in.
        for c in channels.list.values() {
            let Some(m) = c.members.get(&speaker) else { continue };
            if m.muted {
                continue;
            }
            for (&id, member) in c.members.iter().filter(|(id, m)| **id != speaker && !m.deaf) {
                let _ = member;
                if c.mode.spatial() {
                    let pos = world.iter().find(|p| p.id == id).and_then(|p| p.pos);
                    if dist(me.pos, pos).is_some_and(|d| d <= f64::from(c.max_distance) + RANGE_SLACK_M) {
                        hear(id, voice_mode::PROXIMITY, c.max_distance);
                    }
                } else {
                    hear(id, voice_mode::DIRECT, 0.0);
                }
            }
        }
    } else {
        let Some(t) = me.voice.targets.get(&target) else { return Vec::new() };
        for (&id, &occ) in &t.players {
            if world.iter().any(|p| p.id == id && p.occupation == occ) {
                hear(id, voice_mode::DIRECT, 0.0);
            }
        }
        if legacy && !t.channels.is_empty() {
            for p in world {
                if t.channels.contains(&p.voice.channel) && p.voice.channel != 0 || p.voice.listen.iter().any(|c| t.channels.contains(c)) {
                    hear(p.id, voice_mode::DIRECT, 0.0);
                }
            }
        }
    }
    out.into_iter().map(|(id, (mode, range))| (id, mode, range)).collect()
}

/// What changed when a player sent a new `VoiceSetup`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SetupChange {
    /// Who hears this player changed: bump its generation.
    pub speaker: bool,
    /// What this player hears changed: bump its epoch.
    pub listener: bool,
}

/// Applies a client's `VoiceSetup`. Lists past the limits were cut on decode; a range out of limits was refused.
pub fn apply_setup(v: &mut VoiceState, range: f32, channel: u32, listen: &[u32]) -> SetupChange {
    let listen: BTreeSet<u32> = listen.iter().copied().take(MAX_VOICE_CHANNELS).collect();
    let change = SetupChange { speaker: v.channel != channel || (v.range == 0.0) != (range == 0.0), listener: v.channel != channel || v.listen != listen };
    v.range = range;
    v.channel = channel;
    v.listen = listen;
    change
}

/// Applies a client's `VoiceTarget`; `occupation` names the current admission of a player id (players not on
/// the server are left out). Returns false for a target id out of range.
pub fn apply_target(v: &mut VoiceState, target: u8, players: &[u8], channels: &[u32], occupation: impl Fn(u8) -> Option<u64>) -> bool {
    if !(1..=MAX_VOICE_TARGET).contains(&target) {
        return false;
    }
    let t = Target { players: players.iter().filter_map(|&id| Some((id, occupation(id)?))).collect(), channels: channels.iter().copied().collect() };
    if t.players.is_empty() && t.channels.is_empty() {
        v.targets.remove(&target);
    } else {
        v.targets.insert(target, t);
    }
    true
}

/// What the server did with voice frames, for the log, the health endpoint and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoiceStats {
    /// Frames taken in from speakers.
    pub frames_in: u64,
    /// Frames sent on (one per receiver).
    pub frames_out: u64,
    /// Frames over the speaker's rate budget.
    pub rate_dropped: u64,
    /// Frames from a muted speaker, with voice off, or to a target that names nobody here.
    pub unheard: u64,
    /// `VoiceEnd`s sent.
    pub ends: u64,
}

impl std::ops::AddAssign for VoiceStats {
    fn add_assign(&mut self, o: Self) {
        self.frames_in += o.frames_in;
        self.frames_out += o.frames_out;
        self.rate_dropped += o.rate_dropped;
        self.unheard += o.unheard;
        self.ends += o.ends;
    }
}

/// SixM v0.3: the server's voice channels as server scripts reach them (`CreateVoiceChannel`, ...).
pub struct ScriptVoice(pub Shared);

impl ScriptVoice {
    fn with<R>(&self, f: impl FnOnce(&mut Channels) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl sixm_lua::VoiceHost for ScriptVoice {
    fn create(&self, mode: i64, max_distance: f32) -> u16 {
        match ChannelMode::from_i64(mode) {
            Some(m) => self.with(|c| c.create(m, max_distance)),
            None => NO_CHANNEL,
        }
    }
    fn delete(&self, channel: u16) -> bool {
        self.with(|c| c.delete(channel))
    }
    fn add(&self, channel: u16, player: u8) -> bool {
        // Only players on the server (FiveM's clientID); membership ends when they leave.
        self.with(|c| c.occupation(player).is_some() && c.add(channel, player))
    }
    fn remove(&self, channel: u16, player: u8) -> bool {
        self.with(|c| c.remove(channel, player))
    }
    fn set_member(&self, channel: u16, player: u8, muted: Option<bool>, deaf: Option<bool>) -> bool {
        self.with(|c| c.set_member(channel, player, muted, deaf))
    }
    fn set_player_muted(&self, player: u8, muted: bool) -> bool {
        self.with(|c| c.set_player_muted(player, muted))
    }
    fn player_muted(&self, player: u8) -> Option<bool> {
        self.with(|c| c.player_muted(player))
    }
}

// The server's side: frames in, frames out, and the drains. Every world runs these for its own players.
impl crate::Server {
    /// A frame from player `id` (its connection already took the packet in): sent at once to everyone who
    /// hears it, each in its own packet.
    pub(crate) fn voice_frame(&mut self, id: u8, target: u8, seq: u16, frame: Vec<u8>, now_us: u64, out: &mut Vec<(revived_net::proto::Packet, std::net::SocketAddr)>) {
        let rules = self.cfg.voice;
        let Some(p) = self.players.get_mut(&id) else { return };
        if !p.voice.take_frame(now_us) {
            self.voice_stats.rate_dropped += 1;
            return;
        }
        self.voice_stats.frames_in += 1;
        let gen = p.voice.gen;
        let to = {
            let world: Vec<Peer> = self.players.values().map(|p| Peer { id: p.id, occupation: p.occupation, pos: p.state.map(|(_, s)| s.pos), voice: &p.voice }).collect();
            let channels = self.voice_channels.lock().unwrap_or_else(|e| e.into_inner());
            recipients(id, target, &world, &channels, rules)
        };
        if to.is_empty() {
            self.voice_stats.unheard += 1;
            return;
        }
        for (rid, mode, range) in to {
            let Some(r) = self.players.get_mut(&rid) else { continue };
            let range_dm = (range * 10.0).round().clamp(0.0, f32::from(u16::MAX)) as u16;
            let msg = revived_net::proto::Message::Voice { speaker: id, gen, epoch: r.voice.epoch, target: mode, range_dm, seq, frame: frame.clone() };
            out.push((r.conn.build(msg), r.addr));
            self.voice_stats.frames_out += 1;
        }
    }

    /// Player `id`'s `VoiceSetup`.
    pub(crate) fn voice_setup(&mut self, id: u8, range: f32, channel: u32, listen: &[u32]) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let silenced = p.voice.range > 0.0 && range == 0.0;
        let change = apply_setup(&mut p.voice, range, channel, listen);
        // Legacy channels only change routing when clients may choose them; a range of 0 always does.
        let legacy = self.cfg.voice.client_channels;
        if legacy && change.speaker || silenced {
            self.voice_end_speaker(id);
        }
        if legacy && change.listener {
            self.voice_end_listener(id);
        }
    }

    /// Player `id`'s `VoiceTarget`.
    pub(crate) fn voice_target(&mut self, id: u8, target: u8, players: &[u8], channels: &[u32]) {
        let shared = self.voice_channels.clone();
        let live = shared.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = self.players.get_mut(&id) {
            apply_target(&mut p.voice, target, players, channels, |q| live.occupation(q));
        }
    }

    /// Who hears speaker `id` changed: a new generation, and everyone else in this world drops the old one.
    pub(crate) fn voice_end_speaker(&mut self, id: u8) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let gen = p.voice.bump_gen();
        for other in self.players.values_mut().filter(|o| o.id != id) {
            other.conn.send_event(revived_net::proto::Event::VoiceEnd { id, gen });
            self.voice_stats.ends += 1;
        }
    }

    /// What player `id` hears changed: a new epoch, and it drops everything it holds.
    pub(crate) fn voice_end_listener(&mut self, id: u8) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let gen = p.voice.bump_epoch();
        p.conn.send_event(revived_net::proto::Event::VoiceEnd { id, gen });
        self.voice_stats.ends += 1;
    }

    /// SixM v0.3: the server voice channels every world shares (`CreateVoiceChannel` and the rest).
    pub fn voice_channels(&self) -> Shared {
        self.voice_channels.clone()
    }

    /// Players whose server channel membership changed drain in their worlds. The root calls it every tick.
    pub(crate) fn voice_membership_changes(&mut self) {
        let (changed, mutes) = {
            let mut c = self.voice_channels.lock().unwrap_or_else(|e| e.into_inner());
            (c.take_changed(), c.take_mute_changes())
        };
        for (id, muted) in mutes {
            let Some(bucket) = self.world_of(id) else { continue };
            let w = self.world_mut(bucket);
            if let Some(p) = w.players.get_mut(&id) {
                p.conn.send_event(revived_net::proto::Event::VoiceMuted { id, muted: u8::from(muted) });
            }
            w.voice_end_speaker(id);
        }
        for id in changed {
            let Some(bucket) = self.world_of(id) else { continue };
            let w = self.world_mut(bucket);
            w.voice_end_speaker(id);
            w.voice_end_listener(id);
        }
    }

    /// SixM v0.3: mutes (or unmutes) player `id`'s voice for everyone (`MumbleSetPlayerMuted`). False if it
    /// isn't on the server.
    /// It is told, and its frames already on the way are dropped, on the next tick.
    pub fn set_voice_muted(&mut self, id: u8, muted: bool) -> bool {
        self.voice_channels.lock().unwrap_or_else(|e| e.into_inner()).set_player_muted(id, muted)
    }

    /// SixM v0.3: whether player `id` is muted by the server (`MumbleIsPlayerMuted`); `None` if it isn't on it.
    pub fn voice_muted(&self, id: u8) -> Option<bool> {
        self.voice_channels.lock().unwrap_or_else(|e| e.into_inner()).player_muted(id)
    }

    /// SixM v0.3: player `id`'s proximity range and legacy channel as it last set them.
    pub fn voice_of(&self, id: u8) -> Option<(f32, u32)> {
        self.worlds().find_map(|(_, w)| w.players.get(&id)).map(|p| (p.voice.range, p.voice.channel))
    }

    /// SixM v0.3: the voice rules (`voice`, `voice_proximity`, `voice_client_channels`), in every world.
    pub fn set_voice_rules(&mut self, rules: Rules) {
        self.cfg.voice = rules;
        for w in self.buckets.values_mut() {
            w.cfg.voice = rules;
        }
    }

    pub fn voice_rules(&self) -> Rules {
        self.cfg.voice
    }

    /// SixM v0.3: voice counters of every world.
    pub fn voice_stats(&self) -> VoiceStats {
        let mut s = VoiceStats::default();
        for (_, w) in self.worlds() {
            s += w.voice_stats;
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_net::proto::voice::voice_mode::{DIRECT, PROXIMITY};

    fn at(x: f64) -> Option<[f64; 3]> {
        Some([x, 0.0, 0.0])
    }

    fn peers<'a>(v: &'a [(u8, Option<[f64; 3]>, VoiceState)]) -> Vec<Peer<'a>> {
        v.iter().map(|(id, pos, voice)| Peer { id: *id, occupation: occ(*id).unwrap(), pos: *pos, voice }).collect()
    }

    fn heard(r: Vec<(u8, u8, f32)>) -> Vec<(u8, u8)> {
        r.into_iter().map(|(id, mode, _)| (id, mode)).collect()
    }

    fn occ(id: u8) -> Option<u64> {
        Some(1000 + u64::from(id))
    }

    /// The recipient matrix: for each speaker and situation, exactly who hears and how.
    #[test]
    fn recipient_matrix() {
        let legacy = Rules { client_channels: true, ..Rules::default() };
        let strict = Rules::default();
        let mut radio = VoiceState::default();
        apply_target(&mut radio, 1, &[4, 9], &[], occ); // 9 is not in this world
        apply_target(&mut radio, 2, &[], &[77], occ);
        apply_target(&mut radio, 3, &[2], &[], |_| Some(1)); // 2 then was an earlier player with the same id
        apply_target(&mut radio, 4, &[2, 3], &[], |id| (id == 3).then_some(1003)); // 2 had left
        let mut in_77 = VoiceState::default();
        in_77.channel = 77;
        let mut listens_77 = VoiceState::default();
        listens_77.listen.insert(77);
        let quiet = VoiceState { range: 0.0, ..VoiceState::default() };
        let world = vec![
            (1, at(0.0), radio.clone()),     // speaker with targets
            (2, at(10.0), VoiceState::default()), // near
            (3, at(40.0), VoiceState::default()), // far
            (4, at(500.0), VoiceState::default()), // far, but target 1 names it
            (5, None, VoiceState::default()),  // no position yet
            (6, at(5.0), in_77.clone()),       // in legacy channel 77
            (7, at(900.0), listens_77.clone()), // listens to 77
            (8, at(1.0), VoiceState::default()), // muted by the server
            (10, at(2.0), quiet.clone()),      // range 0
        ];
        let w = peers(&world);
        let mut ch = Channels::default();
        for (id, ..) in &world {
            ch.joined(*id, occ(*id).unwrap());
        }
        assert!(ch.set_player_muted(8, true));
        assert!(!ch.set_player_muted(99, true), "not on the server");
        let cases: Vec<(&str, u8, u8, Rules, Vec<(u8, u8)>)> = vec![
            // Proximity: the near player, the in-range ones; not the far, not without position, not the speaker. Player 6 is
            // in a legacy channel: with client channels on it left proximity; with them off its choice is ignored.
            ("1 talks, strict", 1, 0, strict, vec![(2, PROXIMITY), (6, PROXIMITY), (8, PROXIMITY), (10, PROXIMITY)]),
            ("1 talks, legacy", 1, 0, legacy, vec![(2, PROXIMITY), (8, PROXIMITY), (10, PROXIMITY)]),
            ("1 radio target 1", 1, 1, strict, vec![(4, DIRECT)]),
            ("1 target 2 (channel 77), strict", 1, 2, strict, vec![]),
            ("1 target 2 (channel 77), legacy", 1, 2, legacy, vec![(6, DIRECT), (7, DIRECT)]),
            ("1 target 3 (an earlier id-2 player)", 1, 3, legacy, vec![]),
            ("1 target 4 (only 3 was on the server)", 1, 4, legacy, vec![(3, DIRECT)]),
            ("1 target 5 (unset)", 1, 5, legacy, vec![]),
            ("6 talks in 77, legacy", 6, 0, legacy, vec![(7, DIRECT)]),
            ("6 talks, strict: proximity", 6, 0, strict, vec![(1, PROXIMITY), (2, PROXIMITY), (8, PROXIMITY), (10, PROXIMITY)]),
            ("8 is muted", 8, 0, strict, vec![]),
            ("10 has range 0", 10, 0, strict, vec![]),
            ("5 has no position", 5, 0, strict, vec![]),
            ("voice off", 1, 0, Rules { on: false, ..strict }, vec![]),
            ("proximity off", 1, 0, Rules { proximity: false, ..strict }, vec![]),
            ("unknown speaker", 42, 0, strict, vec![]),
        ];
        for (what, speaker, target, rules, want) in cases {
            assert_eq!(heard(recipients(speaker, target, &w, &ch, rules)), want, "{what}");
        }
    }

    /// Server channels: non-spatial members hear each other anywhere in the world, spatial ones within the
    /// distance; muted members are not heard, deaf ones hear nothing; a member in another world hears nothing.
    #[test]
    fn server_channels() {
        let mut ch = Channels::default();
        let flat = ch.create(ChannelMode::NonSpatial, 0.0);
        let near = ch.create(ChannelMode::Spatial, 50.0);
        assert_eq!((flat, near), (0, 1));
        for p in [1, 2, 3, 4, 9] {
            ch.add(flat, p);
        }
        ch.add(near, 1);
        ch.add(near, 5);
        ch.add(near, 6);
        ch.set_member(flat, 3, None, Some(true)); // deaf
        ch.set_member(flat, 4, Some(true), None); // muted
        let world = vec![
            (1, at(0.0), VoiceState::default()),
            (2, at(3000.0), VoiceState::default()),
            (3, at(3000.0), VoiceState::default()),
            (4, at(3000.0), VoiceState::default()),
            (5, at(45.0), VoiceState::default()),
            (6, at(80.0), VoiceState::default()),
        ];
        let w = peers(&world);
        let rules = Rules { proximity: false, ..Rules::default() };
        assert_eq!(recipients(1, 0, &w, &ch, rules), vec![(2, DIRECT, 0.0), (4, DIRECT, 0.0), (5, PROXIMITY, 50.0)]);
        assert!(recipients(4, 0, &w, &ch, rules).is_empty(), "muted in its only channel");
        assert_eq!(heard(recipients(3, 0, &w, &ch, rules)), vec![(1, DIRECT), (2, DIRECT), (4, DIRECT)], "deaf can speak");
        // Proximity on too: 5 hears 1 both ways (proximity range 15 doesn't reach 45 m, the channel does).
        let both = recipients(1, 0, &w, &ch, Rules::default());
        assert_eq!(both, vec![(2, DIRECT, 0.0), (4, DIRECT, 0.0), (5, PROXIMITY, 50.0)]);
        // Re-adding resets muted.
        ch.add(flat, 4);
        assert_eq!(ch.get(flat).unwrap().members[&4], Member::default());
        // Temporary channels go with their last member; ids are reused from the lowest.
        let tmp = ch.create(ChannelMode::Temporary, 10.0);
        assert_eq!(tmp, 2);
        ch.add(tmp, 1);
        ch.remove(tmp, 1);
        assert!(ch.get(tmp).is_none());
        assert!(ch.delete(near));
        assert_eq!(ch.create(ChannelMode::NonSpatial, 0.0), 1);
        ch.forget(1);
        assert!(ch.of(1).is_empty());
        assert!(ch.take_changed().contains(&4));
    }

    #[test]
    fn channel_limit() {
        let mut ch = Channels::default();
        for _ in 0..MAX_CHANNELS {
            assert_ne!(ch.create(ChannelMode::NonSpatial, 0.0), NO_CHANNEL);
        }
        assert_eq!(ch.create(ChannelMode::NonSpatial, 0.0), NO_CHANNEL);
        assert_eq!(ch.create(ChannelMode::Spatial, f32::NAN), NO_CHANNEL);
    }

    #[test]
    fn setup_changes_say_who_must_drain() {
        let mut v = VoiceState::default();
        assert_eq!(apply_setup(&mut v, 15.0, 0, &[]), SetupChange::default());
        assert_eq!(apply_setup(&mut v, 30.0, 0, &[]), SetupChange::default(), "a wider range needs no drain");
        assert_eq!(apply_setup(&mut v, 30.0, 0, &[5]), SetupChange { speaker: false, listener: true });
        assert_eq!(apply_setup(&mut v, 30.0, 9, &[5]), SetupChange { speaker: true, listener: true });
        assert_eq!(apply_setup(&mut v, 0.0, 9, &[5]), SetupChange { speaker: true, listener: false });
        assert!(apply_target(&mut v, 30, &[1], &[], occ));
        assert!(!apply_target(&mut v, 31, &[1], &[], occ));
        assert!(apply_target(&mut v, 30, &[], &[], occ));
        assert!(v.targets.is_empty());
    }

    #[test]
    fn frames_are_rate_limited() {
        let mut v = VoiceState::default();
        let sent = (0..200).filter(|_| v.take_frame(1_000_000)).count();
        assert_eq!(sent, FRAME_BURST as usize);
        // One second later: 60 more.
        let sent = (0..200).filter(|_| v.take_frame(2_000_000)).count();
        assert_eq!(sent, FRAME_RATE as usize);
    }
}
