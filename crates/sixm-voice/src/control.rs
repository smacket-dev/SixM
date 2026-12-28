//! What scripts, the settings page and the push-to-talk key change, shared by the game thread, the net thread
//! and the audio threads. Scripts' calls (FiveM's `MumbleSetVoiceTarget`, `MumbleSetTalkerProximity`, ...) land
//! here; the engine on the net thread sends what the server must know.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use revived_net::proto::voice::{DEFAULT_VOICE_RANGE, MAX_TARGET_PLAYERS, MAX_VOICE_CHANNELS, MAX_VOICE_RANGE, MAX_VOICE_TARGET};

use crate::codec::DEFAULT_BITRATE;
use crate::submix::Submixes;

/// A speaker counts as talking this long after its last real frame.
pub const TALKING_MS: u64 = 250;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMode {
    /// Talk while the push-to-talk key is held (FiveM's default, on N).
    PushToTalk,
    /// Talk whenever the microphone hears speech.
    VoiceActivity,
}

/// A voice target as scripts build it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetSpec {
    pub players: BTreeSet<u8>,
    pub channels: BTreeSet<u32>,
}

#[derive(Clone, Debug)]
pub struct ControlState {
    /// Voice on at all (`MumbleSetActive`, and the settings page).
    pub active: bool,
    /// The player's own choice of `active` (the settings page): scripts change it for one session only.
    pub enabled: bool,
    pub input_mode: InputMode,
    /// The push-to-talk key is held.
    pub ptt_down: bool,
    /// The target frames go to (`MumbleSetVoiceTarget`): 0 normal talking.
    pub target: u8,
    /// Proximity range sent to the server (`MumbleSetTalkerProximity`).
    pub range: f32,
    /// Legacy channel (`MumbleSetVoiceChannel`), 0 none.
    pub channel: u32,
    /// Legacy listened channels.
    pub listen: BTreeSet<u32>,
    /// Voice targets 1 to 30.
    pub targets: BTreeMap<u8, TargetSpec>,
    /// Receiver side: proximity voices fade out at this distance (`MumbleSetAudioOutputDistance`); 0 = at the
    /// speaker's own range, as the server says in each frame.
    pub output_distance: f32,
    /// Per-player volume overrides by server id (`MumbleSetVolumeOverrideByServerId`), 0.0 to 1.0+.
    pub volume: BTreeMap<u8, f32>,
    /// Voice effects scripts set up, and whose voices go through them.
    pub submixes: Submixes,
    /// Players this player muted locally (the settings page).
    pub muted: BTreeSet<u8>,
    /// Master output and microphone gain.
    pub output_gain: f32,
    pub input_gain: f32,
    /// Voice activity threshold (RMS, 0..1).
    pub vad_threshold: f32,
    /// Opus bitrate (`voice_inBitrate`).
    pub bitrate: i32,
    /// Chosen devices by name; `None` = the system default.
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    /// Devices changed: the audio side reopens them.
    pub devices_changed: bool,
    /// The server muted this player.
    pub server_muted: bool,
    /// Joined to a server with voice (`MumbleIsConnected`).
    pub connected: bool,
    /// Our id on the server.
    pub me: Option<u8>,
    /// When each speaker last had a real frame (engine clock, ms), and when we last sent one.
    pub last_heard: BTreeMap<u8, u64>,
    pub last_sent: Option<u64>,
    pub now_ms: u64,
    /// The microphone's level (RMS of the last frame), for the settings page.
    pub input_level: f32,
}

impl Default for ControlState {
    fn default() -> Self {
        Self {
            active: true,
            enabled: true,
            input_mode: InputMode::PushToTalk,
            ptt_down: false,
            target: 0,
            range: DEFAULT_VOICE_RANGE,
            channel: 0,
            listen: BTreeSet::new(),
            targets: BTreeMap::new(),
            output_distance: 0.0,
            volume: BTreeMap::new(),
            submixes: Submixes::default(),
            muted: BTreeSet::new(),
            output_gain: 1.0,
            input_gain: 1.0,
            vad_threshold: 0.02,
            bitrate: DEFAULT_BITRATE,
            input_device: None,
            output_device: None,
            devices_changed: false,
            server_muted: false,
            connected: false,
            me: None,
            last_heard: BTreeMap::new(),
            last_sent: None,
            now_ms: 0,
            input_level: 0.0,
        }
    }
}

impl ControlState {
    /// A new session: what the last server's scripts chose, and settings for its players by id, are gone. The player's own
    /// settings stay.
    pub fn new_session(&mut self) {
        let new = Self::default();
        self.active = self.enabled;
        (self.target, self.range, self.channel, self.output_distance) = (new.target, new.range, new.channel, new.output_distance);
        self.listen.clear();
        self.targets.clear();
        self.volume.clear();
        self.submixes.clear();
        self.muted.clear();
        self.last_heard.clear();
        self.server_muted = false;
    }

    /// Whether player `id` (our own id included) is talking now.
    pub fn talking(&self, id: u8) -> bool {
        let last = if Some(id) == self.me { self.last_sent } else { self.last_heard.get(&id).copied() };
        last.is_some_and(|t| self.now_ms.saturating_sub(t) <= TALKING_MS)
    }

    /// The gain player `id` is played at, before distance: 0 if muted locally.
    pub fn gain_for(&self, id: u8) -> f32 {
        if self.muted.contains(&id) {
            return 0.0;
        }
        self.output_gain * self.volume.get(&id).copied().unwrap_or(1.0)
    }

    /// `MumbleSetTalkerProximity`: out-of-range values are clamped.
    pub fn set_range(&mut self, range: f32) {
        self.range = if range.is_finite() { range.clamp(0.0, MAX_VOICE_RANGE) } else { DEFAULT_VOICE_RANGE };
    }

    /// `MumbleSetVolumeOverrideByServerId`: a negative volume clears the override.
    pub fn set_volume(&mut self, id: u8, volume: f32) {
        if volume < 0.0 || !volume.is_finite() {
            self.volume.remove(&id);
        } else {
            self.volume.insert(id, volume.min(4.0));
        }
    }

    pub fn add_target_player(&mut self, target: u8, id: u8) -> bool {
        if !(1..=MAX_VOICE_TARGET).contains(&target) {
            return false;
        }
        let t = self.targets.entry(target).or_default();
        if t.players.len() >= MAX_TARGET_PLAYERS && !t.players.contains(&id) {
            return false;
        }
        t.players.insert(id);
        true
    }

    pub fn add_target_channel(&mut self, target: u8, channel: u32) -> bool {
        if !(1..=MAX_VOICE_TARGET).contains(&target) {
            return false;
        }
        let t = self.targets.entry(target).or_default();
        if t.channels.len() >= MAX_VOICE_CHANNELS && !t.channels.contains(&channel) {
            return false;
        }
        t.channels.insert(channel);
        true
    }

    pub fn listen(&mut self, channel: u32, on: bool) -> bool {
        if on {
            if self.listen.len() >= MAX_VOICE_CHANNELS && !self.listen.contains(&channel) {
                return false;
            }
            self.listen.insert(channel);
        } else {
            self.listen.remove(&channel);
        }
        true
    }

    /// Whether this player sends its microphone now (voice on, not muted by the server).
    pub fn may_send(&self) -> bool {
        self.active && self.connected && !self.server_muted
    }
}

/// The shared handle.
#[derive(Clone, Default)]
pub struct Control(Arc<Mutex<ControlState>>);

impl Control {
    pub fn lock(&self) -> MutexGuard<'_, ControlState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_and_overrides() {
        let mut c = ControlState::default();
        c.set_range(5000.0);
        assert_eq!(c.range, MAX_VOICE_RANGE);
        c.set_range(f32::NAN);
        assert_eq!(c.range, DEFAULT_VOICE_RANGE);
        assert!(!c.add_target_player(0, 1) && !c.add_target_player(31, 1));
        for id in 0..MAX_TARGET_PLAYERS as u8 {
            assert!(c.add_target_player(1, id));
        }
        assert!(!c.add_target_player(1, 200));
        c.set_volume(3, 0.5);
        assert_eq!(c.gain_for(3), 0.5);
        c.set_volume(3, -1.0);
        assert_eq!(c.gain_for(3), 1.0);
        c.muted.insert(3);
        assert_eq!(c.gain_for(3), 0.0);
    }

    #[test]
    fn talking_lasts_a_moment() {
        let mut c = ControlState { me: Some(1), ..Default::default() };
        c.last_heard.insert(2, 1000);
        c.now_ms = 1100;
        assert!(c.talking(2) && !c.talking(1) && !c.talking(3));
        c.now_ms = 1000 + TALKING_MS + 1;
        assert!(!c.talking(2));
        c.last_sent = Some(c.now_ms);
        assert!(c.talking(1));
    }
}
