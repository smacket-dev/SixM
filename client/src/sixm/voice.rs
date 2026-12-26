//! SixM v0.3 (protocol 9): proximity voice in the game client. The net thread runs the voice engine
//! (`sixm-voice`): frames from the server go to the mixer, the microphone goes out through push-to-talk. The
//! microphone and speakers open on the net thread (WASAPI through cpal); no game memory is touched.
//!
//! Settings are the player's, in `%APPDATA%\SixM\voice.txt` (`key=value` lines), changed from the menu
//! (Settings › Voice chat) or by hand. `SIXM_VOICE=0` turns voice off.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

use sixm_voice::{Control, InputMode, VoiceEngine};

/// Keys push-to-talk can use: N is FiveM's default.
pub const PTT_KEYS: [(i32, &str); 8] = [(0x4E, "N"), (0x42, "B"), (0x58, "X"), (0x5A, "Z"), (0x14, "Caps Lock"), (0x12, "Alt"), (0x05, "Mouse 4"), (0x06, "Mouse 5")];

/// The push-to-talk key, as an index into [`PTT_KEYS`].
static PTT_KEY: AtomicUsize = AtomicUsize::new(0);

/// The voice controls every part of the client shares (scripts, menu, net thread, audio).
pub fn control() -> &'static Control {
    static C: OnceLock<Control> = OnceLock::new();
    C.get_or_init(|| {
        let c = Control::default();
        if let Some(s) = load() {
            s.apply(&c);
        }
        c
    })
}

/// Voice turned off for this run (`SIXM_VOICE=0`; the env alias makes it `REVIVED_VOICE` too).
pub fn disabled() -> bool {
    ["SIXM_VOICE", "REVIVED_VOICE"].iter().any(|k| std::env::var(k).is_ok_and(|v| v == "0"))
}

/// What the player chose, saved between sessions.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub push_to_talk: bool,
    /// Index into [`PTT_KEYS`].
    pub key: usize,
    pub input: Option<String>,
    pub output: Option<String>,
    /// Voice volume and microphone gain, 0.0 to 2.0.
    pub volume: f32,
    pub mic: f32,
    pub vad: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { enabled: true, push_to_talk: true, key: 0, input: None, output: None, volume: 1.0, mic: 1.0, vad: 0.02 }
    }
}

impl Settings {
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let f = |d: f32| v.parse::<f32>().ok().filter(|x| x.is_finite()).map_or(d, |x| x.clamp(0.0, 2.0));
            match k {
                "enabled" => s.enabled = v != "false",
                "mode" => s.push_to_talk = v != "voice",
                "key" => s.key = PTT_KEYS.iter().position(|(_, n)| n.eq_ignore_ascii_case(v)).unwrap_or(0),
                "input" => s.input = (!v.is_empty()).then(|| v.to_string()),
                "output" => s.output = (!v.is_empty()).then(|| v.to_string()),
                "volume" => s.volume = f(1.0),
                "mic" => s.mic = f(1.0),
                "vad" => s.vad = f(0.02).min(0.5),
                _ => {}
            }
        }
        s
    }

    pub fn text(&self) -> String {
        format!(
            "enabled={}\nmode={}\nkey={}\ninput={}\noutput={}\nvolume={:.2}\nmic={:.2}\nvad={:.3}\n",
            self.enabled,
            if self.push_to_talk { "push" } else { "voice" },
            PTT_KEYS[self.key.min(PTT_KEYS.len() - 1)].1,
            self.input.as_deref().unwrap_or(""),
            self.output.as_deref().unwrap_or(""),
            self.volume,
            self.mic,
            self.vad
        )
    }

    pub fn apply(&self, c: &Control) {
        PTT_KEY.store(self.key.min(PTT_KEYS.len() - 1), Ordering::Relaxed);
        let mut st = c.lock();
        if st.input_device != self.input || st.output_device != self.output {
            st.devices_changed = true;
        }
        (st.active, st.enabled) = (self.enabled, self.enabled);
        st.input_mode = if self.push_to_talk { InputMode::PushToTalk } else { InputMode::VoiceActivity };
        st.input_device = self.input.clone();
        st.output_device = self.output.clone();
        st.output_gain = self.volume;
        st.input_gain = self.mic;
        st.vad_threshold = self.vad;
    }
}

fn file() -> Option<PathBuf> {
    super::names::appdata_dir().map(|d| d.join("voice.txt"))
}

pub fn load() -> Option<Settings> {
    std::fs::read_to_string(file()?).ok().map(|t| Settings::parse(&t))
}

/// Saves and applies `s`.
pub fn save(s: &Settings) {
    if let Some(f) = file() {
        let _ = std::fs::write(f, s.text());
    }
    s.apply(control());
}

/// The voice side of the net thread.
pub struct NetVoice {
    pub engine: VoiceEngine,
    #[cfg(windows)]
    devices: Option<sixm_voice::device::Devices>,
    next_device_try_ms: u64,
}

impl NetVoice {
    pub fn new() -> Self {
        Self {
            engine: VoiceEngine::new(control().clone()),
            #[cfg(windows)]
            devices: None,
            next_device_try_ms: 0,
        }
    }

    /// Once a loop pass: the push-to-talk key, the devices, and what to send.
    pub fn poll(&mut self, now_ms: u64, log: &dyn Fn(String)) -> sixm_voice::engine::Outgoing {
        let key = PTT_KEY.load(Ordering::Relaxed).min(PTT_KEYS.len() - 1);
        let down = super::input::foreground() && !super::input::BLOCKED.load(Ordering::Relaxed) && !crate::overlay::text_box::open() && super::input::vk_down(PTT_KEYS[key].0);
        let (active, changed) = {
            let mut c = control().lock();
            c.ptt_down = down;
            let changed = std::mem::take(&mut c.devices_changed);
            (c.active && c.connected, changed)
        };
        self.devices(active, changed, now_ms, log);
        self.engine.poll(now_ms)
    }

    #[cfg(windows)]
    fn devices(&mut self, active: bool, changed: bool, now_ms: u64, log: &dyn Fn(String)) {
        if !active {
            if self.devices.take().is_some() {
                log("voice: audio devices closed".into());
            }
            return;
        }
        if changed {
            self.devices = None;
            self.next_device_try_ms = 0;
        }
        if self.devices.is_some() || now_ms < self.next_device_try_ms {
            return;
        }
        match sixm_voice::device::open(&self.engine.control, &self.engine.capture, &self.engine.mixer) {
            Ok((d, warning)) => {
                log(format!("voice: speakers {:?}, microphone {:?}", d.output_name, d.input_name.as_deref().unwrap_or("none")));
                if let Some(w) = warning {
                    log(w);
                }
                self.devices = Some(d);
            }
            Err(e) => {
                log(format!("voice: can't open audio ({e}); trying again in 10 s"));
                self.next_device_try_ms = now_ms + 10_000;
            }
        }
    }

    #[cfg(not(windows))]
    fn devices(&mut self, _active: bool, _changed: bool, _now_ms: u64, _log: &dyn Fn(String)) {}
}

impl Default for NetVoice {
    fn default() -> Self {
        Self::new()
    }
}

/// Microphones and speakers for the menu (none off Windows).
pub fn device_names() -> (Vec<String>, Vec<String>) {
    #[cfg(windows)]
    {
        (sixm_voice::device::inputs(), sixm_voice::device::outputs())
    }
    #[cfg(not(windows))]
    {
        (Vec::new(), Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_survive_junk() {
        let s = Settings { enabled: false, push_to_talk: false, key: 4, input: Some("USB Mic".into()), output: None, volume: 1.5, mic: 0.5, vad: 0.05 };
        assert_eq!(Settings::parse(&s.text()), s);
        let junk = Settings::parse("volume=NaN\nkey=Q\nmic=9\nnonsense\nvad=1");
        assert_eq!((junk.volume, junk.key, junk.mic, junk.vad), (1.0, 0, 2.0, 0.5));
    }
}
