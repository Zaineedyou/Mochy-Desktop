// the speaker, the system calls this for every few milliseconds of sound and it hands over whatever's queued in the ring

use super::Shared;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rtrb::Consumer;
use std::sync::atomic::Ordering;
use std::sync::Arc;

// how many samples a pause or resume fades over, so the sound never stops or starts with a click
const FADE_FRAMES: f32 = 480.0;

pub(crate) struct Output {
    // never read, only held, since the sound stops the moment the stream is dropped
    pub _stream: cpal::Stream,
    pub rate: u32,
    pub channels: usize,
    // which device this plays on, so a change of default output can be followed
    pub device: Option<cpal::DeviceId>,
    pub device_name: Option<String>,
}

// a speaker someone can pick, its id as text so it keeps in the settings, and its name
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputChoice {
    pub id: String,
    pub name: String,
}

// the system's current default output, to compare against the one in use
pub(crate) fn default_device() -> Option<cpal::DeviceId> {
    cpal::default_host().default_output_device().and_then(|d| d.id().ok())
}

// every speaker the system has right now, slow on some linux setups so it's never asked from a frame
pub fn devices() -> Vec<OutputChoice> {
    let Ok(found) = cpal::default_host().output_devices() else { return Vec::new() };
    found
        .filter_map(|d| {
            let id = d.id().ok()?.to_string();
            let name = d.description().ok().map(|n| n.name().to_string()).unwrap_or_else(|| id.clone());
            Some(OutputChoice { id, name })
        })
        .collect()
}

// the picked speaker when it's plugged in, otherwise the system's default one
fn pick(host: &cpal::Host, preferred: Option<&str>) -> Option<cpal::Device> {
    let chosen = preferred.and_then(|p| p.parse::<cpal::DeviceId>().ok()).and_then(|id| host.device_by_id(&id));
    chosen.or_else(|| host.default_output_device())
}

// true when the picked speaker is plugged in, so a player on the default one can move back to it
pub(crate) fn has_device(id: &str) -> bool {
    id.parse::<cpal::DeviceId>().ok().is_some_and(|id| cpal::default_host().device_by_id(&id).is_some())
}

// the picked or default output device at its own rate, so the system never switches the hardware's rate under other apps
pub(crate) fn open(shared: Arc<Shared>, preferred: Option<&str>, mut make_ring: impl FnMut(u32, usize) -> Consumer<f32>) -> Result<Output, String> {
    let host = cpal::default_host();
    let device = pick(&host, preferred).ok_or("There's no sound output on this computer.")?;
    let first = match open_on(&device, shared.clone(), &mut make_ring) {
        Ok(output) => return Ok(output),
        Err(e) => e,
    };
    // windows' follow-the-default device can refuse while a bluetooth output is still settling, and the same endpoint opened directly often works
    match default_device().and_then(|id| host.device_by_id(&id)) {
        Some(direct) => open_on(&direct, shared, &mut make_ring).map_err(|_| first),
        None => Err(first),
    }
}

// what went wrong goes in the log with the device's name, the message people see stays plain
fn refused(device: &cpal::Device, step: &str, error: impl std::fmt::Display, message: &str) -> String {
    let name = device.description().ok().map(|d| d.name().to_string()).unwrap_or_else(|| "?".into());
    crate::diag::log(&format!("sound output {name}: {step} failed: {error}"));
    message.to_string()
}

fn open_on(device: &cpal::Device, shared: Arc<Shared>, make_ring: &mut impl FnMut(u32, usize) -> Consumer<f32>) -> Result<Output, String> {
    let supported = device
        .default_output_config()
        .map_err(|e| refused(device, "config", e, "Couldn't use the sound output. Check your speakers or headphones."))?;
    let rate = supported.sample_rate();
    let channels = supported.channels() as usize;
    // the callback is rebuilt per buffer attempt below, since a refused size costs the stream it was built for
    let make_callback = |mut ring: Consumer<f32>, callback_shared: Arc<Shared>| -> Box<dyn FnMut(&mut [f32], &cpal::OutputCallbackInfo) + Send> {
        let mut level = 0.0f32;
        let mut gain = 1.0f32;
        let mut equalizer = super::eq::Equalizer::new(rate, channels);
        // frames taken out of the ring since it was made, played or dropped, matching the decoder's count of frames put in
        let mut consumed: u64 = 0;
        Box::new(move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
        let shared = &callback_shared;
        shared.beats.fetch_add(1, Ordering::Relaxed);
        let ch = channels.max(1);
        if shared.flush.load(Ordering::Acquire) {
            let queued = ring.slots();
            if let Ok(chunk) = ring.read_chunk(queued) {
                chunk.commit_all();
            }
            consumed += (queued / ch) as u64;
            shared.played.store(0, Ordering::Release);
            shared.flush.store(false, Ordering::Release);
        }
        let frames = out.len() / ch;
        let paused = shared.paused.load(Ordering::Acquire);
        // a paused speaker that has already faded out takes nothing from the ring, so the song waits where it was
        if paused && level <= 0.0 {
            out.fill(0.0);
            return;
        }
        let target_gain = f32::from_bits(shared.gain.load(Ordering::Acquire));
        let available = (ring.slots() / ch) * ch;
        let n = available.min(out.len());
        let step_level = if paused { -1.0 / FADE_FRAMES } else { 1.0 / FADE_FRAMES };
        let step_gain = (target_gain - gain) / frames.max(1) as f32;
        if let Ok(chunk) = ring.read_chunk(n) {
            let (a, b) = chunk.as_slices();
            for (i, sample) in a.iter().chain(b.iter()).enumerate() {
                if i % ch == 0 {
                    level = (level + step_level).clamp(0.0, 1.0);
                    gain += step_gain;
                }
                out[i] = sample * level * gain;
            }
            chunk.commit_all();
        }
        equalizer.process(&shared.eq, &mut out[..n]);
        out[n..].fill(0.0);
        gain = target_gain;
        let taken = (n / ch) as u64;
        // the next song starts somewhere in these frames, and from there on the position counts it
        let switch_at = shared.switch_at.load(Ordering::Acquire);
        if switch_at != u64::MAX && consumed + taken >= switch_at {
            shared.switch_at.store(u64::MAX, Ordering::Release);
            shared.base_ms.store(0, Ordering::Release);
            shared.played.store(consumed + taken - switch_at, Ordering::Release);
            shared.switched.store(true, Ordering::Release);
        } else {
            shared.played.fetch_add(taken, Ordering::AcqRel);
        }
        consumed += taken;
        if n < out.len() && shared.decoded_all.load(Ordering::Acquire) && ring.is_empty() {
            shared.ended.store(true, Ordering::Release);
        }
        })
    };
    // the largest buffer the device accepts, tried downward: a single big request is all-or-nothing, and one the device refuses (or quietly ignores) lands on the small default period, which underruns under load
    let base = supported.config();
    let mut last = None;
    for frames in [Some(8192), Some(4096), Some(2048), None] {
        let mut config = base.clone();
        if let Some(n) = frames {
            config.buffer_size = cpal::BufferSize::Fixed(n);
        }
        let ring = make_ring(rate, channels);
        let callback = make_callback(ring, shared.clone());
        // a device unplugged or switched off ends the stream, and the player rebuilds it on the next frame; a pulse/alsa underrun instead recovers inside cpal, and tearing the stream down for it made the sound stutter in a rebuild loop, so only real losses are marked — the player's silence watchdog rebuilds a stream that truly stopped
        let lost = shared.clone();
        let errors = move |e: cpal::Error| {
            let message = e.to_string();
            crate::diag::log(&format!("sound output stream error: {message}"));
            if !message.contains("underrun") && !message.contains("avail_delay") {
                lost.lost.store(true, Ordering::Release);
            }
        };
        match device.build_output_stream::<f32, _, _>(config.clone(), callback, errors, None) {
            Ok(stream) => {
                if frames.is_some() && stream.config().buffer_size != config.buffer_size {
                    continue;
                }
                stream.play().map_err(|e| refused(device, "start", e, "Couldn't start the sound output. Check your speakers or headphones."))?;
                let device_name = device.description().ok().map(|d| d.name().to_string());
                return Ok(Output { _stream: stream, rate, channels, device: device.id().ok(), device_name });
            }
            Err(e) => last = Some(refused(device, "open", e, "Couldn't open the sound output. Check your speakers or headphones.")),
        }
    }
    Err(last.unwrap_or_else(|| "Couldn't open the sound output. Check your speakers or headphones.".to_string()))
}
