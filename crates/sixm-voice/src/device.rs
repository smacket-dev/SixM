//! Microphone and speakers through cpal (WASAPI on Windows). Feature `device`.
//!
//! The capture callback downmixes to mono, resamples to 48 kHz and pushes into the engine's [`Capture`]; the
//! playback callback pulls 48 kHz sound for two ears from the [`SharedMixer`], resamples to the device's rate and copies it to
//! the device's channels, left and right in turn. Neither callback blocks for long: each takes one short lock.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};

use crate::control::Control;
use crate::engine::{Capture, SharedMixer};
use crate::mixer::channel;
use crate::resample::Resampler;
use crate::SAMPLE_RATE;

fn name_of(d: &cpal::Device) -> String {
    d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "(unnamed device)".into())
}

/// Names of the microphones the system has.
pub fn inputs() -> Vec<String> {
    cpal::default_host().input_devices().map(|ds| ds.map(|d| name_of(&d)).collect()).unwrap_or_default()
}

/// Names of the speakers and headsets the system has.
pub fn outputs() -> Vec<String> {
    cpal::default_host().output_devices().map(|ds| ds.map(|d| name_of(&d)).collect()).unwrap_or_default()
}

fn pick(input: bool, name: Option<&str>) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if let Some(want) = name.filter(|n| !n.is_empty()) {
        let found = if input { host.input_devices() } else { host.output_devices() }
            .map_err(|e| e.to_string())?
            .find(|d| name_of(d).eq_ignore_ascii_case(want));
        if let Some(d) = found {
            return Ok(d);
        }
    }
    if input { host.default_input_device() } else { host.default_output_device() }
        .ok_or_else(|| if input { "no microphone found".to_string() } else { "no speakers found".to_string() })
}

/// Open audio streams; dropping it closes them. Make and drop it on one thread.
pub struct Devices {
    _input: Option<cpal::Stream>,
    _output: cpal::Stream,
    pub input_name: Option<String>,
    pub output_name: String,
}

/// Opens the chosen (or default) devices. Playback is required; without a microphone voice still plays and the
/// error is returned beside it.
pub fn open(control: &Control, capture: &Capture, mixer: &SharedMixer) -> Result<(Devices, Option<String>), String> {
    let (in_name, out_name) = {
        let c = control.lock();
        (c.input_device.clone(), c.output_device.clone())
    };
    let out_dev = pick(false, out_name.as_deref())?;
    let out_cfg = out_dev.default_output_config().map_err(|e| e.to_string())?;
    let format = out_cfg.sample_format();
    let cfg: StreamConfig = out_cfg.config();
    let output = match format {
        SampleFormat::F32 => output_stream::<f32>(&out_dev, cfg, control.clone(), mixer.clone()),
        SampleFormat::I16 => output_stream::<i16>(&out_dev, cfg, control.clone(), mixer.clone()),
        SampleFormat::U16 => output_stream::<u16>(&out_dev, cfg, control.clone(), mixer.clone()),
        SampleFormat::I32 => output_stream::<i32>(&out_dev, cfg, control.clone(), mixer.clone()),
        other => Err(format!("speaker sample format {other:?} is not supported")),
    }?;
    output.play().map_err(|e| e.to_string())?;
    let mut warning = None;
    let mut input_name = None;
    let input = match pick(true, in_name.as_deref()).and_then(|d| {
        let c = d.default_input_config().map_err(|e| e.to_string())?;
        let cfg: StreamConfig = c.config();
        let s = match c.sample_format() {
            SampleFormat::F32 => input_stream::<f32>(&d, cfg, capture.clone()),
            SampleFormat::I16 => input_stream::<i16>(&d, cfg, capture.clone()),
            SampleFormat::U16 => input_stream::<u16>(&d, cfg, capture.clone()),
            SampleFormat::I32 => input_stream::<i32>(&d, cfg, capture.clone()),
            other => Err(format!("microphone sample format {other:?} is not supported")),
        }?;
        s.play().map_err(|e| e.to_string())?;
        Ok((s, name_of(&d)))
    }) {
        Ok((s, n)) => {
            input_name = Some(n);
            Some(s)
        }
        Err(e) => {
            warning = Some(format!("voice: no microphone ({e}); you can hear but not talk"));
            None
        }
    };
    Ok((Devices { _input: input, _output: output, input_name, output_name: name_of(&out_dev) }, warning))
}

fn input_stream<T>(d: &cpal::Device, cfg: StreamConfig, capture: Capture) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(cfg.channels.max(1));
    let mut rs = Resampler::new(cfg.sample_rate, SAMPLE_RATE);
    let mut mono = Vec::new();
    let mut out = Vec::new();
    d.build_input_stream::<T, _, _>(
        cfg,
        move |data: &[T], _| {
            mono.clear();
            mono.extend(data.chunks(channels).map(|c| c.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / channels as f32));
            out.clear();
            rs.process(&mono, &mut out);
            capture.push(&out);
        },
        |_e| {},
        None,
    )
    .map_err(|e| e.to_string())
}

fn output_stream<T>(d: &cpal::Device, cfg: StreamConfig, control: Control, mixer: SharedMixer) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(cfg.channels.max(1));
    let rate = cfg.sample_rate;
    // One for each ear.
    let mut rs = [Resampler::new(SAMPLE_RATE, rate), Resampler::new(SAMPLE_RATE, rate)];
    let mut src = Vec::new();
    let mut one = Vec::new();
    let mut ready: std::collections::VecDeque<[f32; 2]> = Default::default();
    d.build_output_stream::<T, _, _>(
        cfg,
        move |data: &mut [T], _| {
            let frames = data.len() / channels;
            // Enough 48 kHz input for this many device frames, a little over.
            let need = (frames as u64 * u64::from(SAMPLE_RATE) / u64::from(rate.max(1))) as usize + 2;
            while ready.len() < frames {
                src.resize(need, [0.0; 2]);
                {
                    let mut ctl = control.lock();
                    mixer.lock().render(&mut ctl, &mut src);
                }
                let mut ears = [Vec::with_capacity(frames + 4), Vec::with_capacity(frames + 4)];
                for (ear, (rs, tmp)) in rs.iter_mut().zip(&mut ears).enumerate() {
                    one.clear();
                    one.extend(src.iter().map(|s: &[f32; 2]| s[ear]));
                    rs.process(&one, tmp);
                }
                ready.extend(ears[0].iter().zip(&ears[1]).map(|(l, r)| [*l, *r]));
            }
            for frame in data.chunks_mut(channels) {
                let v = ready.pop_front().unwrap_or_default();
                for (i, s) in frame.iter_mut().enumerate() {
                    *s = T::from_sample(channel(i, channels, v));
                }
            }
        },
        |_e| {},
        None,
    )
    .map_err(|e| e.to_string())
}
