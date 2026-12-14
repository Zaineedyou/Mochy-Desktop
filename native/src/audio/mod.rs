// playback, the song downloads into memory, a decoder thread turns it into samples and the speaker plays them from a ring

pub mod convolver;
mod decode;
pub mod eq;
mod output;
pub mod stream;

pub use output::{devices as output_devices, OutputChoice};

use decode::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use stream::StreamBuffer;

// half a second of sound queued ahead of the speaker
const RING_SECONDS: f32 = 3.0;

// how often the default output is checked, so plugging in headphones moves the sound over before anyone notices
const DEVICE_CHECK: Duration = Duration::from_millis(400);
// how often a picked speaker that's unplugged is looked for again, listing every speaker is slow on some systems
const PICKED_CHECK: Duration = Duration::from_secs(10);

// a speaker the system hasn't asked for sound in this long is treated as gone and opened again
// (the system asks every ~10 ms, paused or not, so this is a long gap)
const SPEAKER_SILENT: Duration = Duration::from_millis(1500);
// shorter than that, just enough to tell a speaker that stopped asking from one that's asking with nothing to give
const SPEAKER_IDLE: Duration = Duration::from_millis(500);

// a new output that isn't ready yet (bluetooth headphones the system made default a moment early) is tried again this often
const OUTPUT_RETRY: Duration = Duration::from_millis(250);
// and given up on after this long, with an error the player can show
const OUTPUT_GIVE_UP: Duration = Duration::from_secs(20);

// a song whose speaker went away and couldn't be opened again yet, kept at the second it was on
struct Stalled {
    at: f64,
    since: Instant,
    tried: Instant,
}

// what the symphonia decoder opened, written once per track for the stream info sheet
#[derive(Clone, Debug, Default)]
pub struct DecodedMeta {
    pub codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<usize>,
    pub bit_depth: Option<u32>,
    pub resampled_from: Option<u32>,
    pub resampled_to: Option<u32>,
}

// snapshot of the active decoder, resampler, dsp and speaker output for stream info
#[derive(Clone, Debug)]
pub struct AudioStats {
    pub decoded: DecodedMeta,
    pub output_device: Option<String>,
    pub output_rate: u32,
    pub output_channels: usize,
    pub volume: f32,
    pub eq_bands: Option<usize>,
    pub crossfade_secs: f32,
}

// what the decoder, the speaker and the ui share, all without locks except the rare error
pub(crate) struct Shared {
    pub paused: AtomicBool,
    // the volume as f32 bits, while each song's own loudness evening is applied by the decoder
    pub gain: AtomicU32,
    // frames the speaker has played since the position was last set
    pub played: AtomicU64,
    // where in the song that counting started, in milliseconds
    pub base_ms: AtomicU64,
    // set by the decoder after a seek or a new song, and the speaker drops everything queued and clears it
    pub flush: AtomicBool,
    pub decoded_all: AtomicBool,
    pub ended: AtomicBool,
    // the output frame where the next song begins (none is the u64 max) and the speaker's word that it got there
    pub switch_at: AtomicU64,
    pub switched: AtomicBool,
    pub crossfade_ms: AtomicU32,
    // the sound output went away (unplugged, switched off), so the player opens it again
    pub lost: AtomicBool,
    // counts the speaker's calls for sound, a count that stops moving means the system quietly stopped playing us
    pub beats: AtomicU64,
    pub error: Mutex<Option<String>>,
    pub decoded: Mutex<DecodedMeta>,
    pub eq: eq::EqControl,
    pub conv: Mutex<convolver::ConvSettings>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            paused: AtomicBool::new(false),
            gain: AtomicU32::new(1.0f32.to_bits()),
            played: AtomicU64::new(0),
            base_ms: AtomicU64::new(0),
            flush: AtomicBool::new(false),
            decoded_all: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            switch_at: AtomicU64::new(u64::MAX),
            switched: AtomicBool::new(false),
            crossfade_ms: AtomicU32::new(0),
            lost: AtomicBool::new(false),
            beats: AtomicU64::new(0),
            error: Mutex::new(None),
            decoded: Mutex::new(DecodedMeta::default()),
            eq: eq::EqControl::default(),
            conv: Mutex::new(convolver::ConvSettings::default()),
        }
    }
}

impl Shared {
    pub fn fail(&self, message: String) {
        if let Ok(mut e) = self.error.lock() {
            *e = Some(message);
        }
    }
}

// a song handed to the player with its bytes, its length and its loudness evening
#[derive(Clone)]
struct Song {
    source: Arc<StreamBuffer>,
    duration: f64,
    gain: f32,
}

pub struct Player {
    shared: Arc<Shared>,
    commands: Option<Sender<Command>>,
    output: Option<output::Output>,
    current: Option<Song>,
    queued: Option<Song>,
    volume: f32,
    eq: eq::EqSettings,
    device_checked: Instant,
    // the speaker's beat count last seen and when it last moved
    heard: (u64, Instant),
    // the speaker picked on the device output page, none follows the system's default
    preferred: Option<String>,
    picked_checked: Instant,
    // set while the output is being opened again after a switch failed, so the song carries on from the same second
    stalled: Option<Stalled>,
}

impl Default for Player {
    fn default() -> Self {
        Self::new()
    }
}

impl Player {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared::default()),
            commands: None,
            output: None,
            current: None,
            queued: None,
            volume: 1.0,
            eq: eq::EqSettings::default(),
            device_checked: Instant::now(),
            heard: (0, Instant::now()),
            preferred: None,
            picked_checked: Instant::now(),
            stalled: None,
        }
    }

    // plays on this speaker from now on, the song carrying on from where it was, and none goes back to the system's default
    pub fn set_output(&mut self, preferred: Option<String>) {
        if self.preferred == preferred {
            return;
        }
        self.preferred = preferred;
        if self.output.is_some() {
            self.reopen();
        }
    }

    // the speaker in use right now, the stream info and the device output page say it
    pub fn output_id(&self) -> Option<String> {
        self.output.as_ref().and_then(|o| o.device.as_ref()).map(|d| d.to_string())
    }

    // starts a downloaded (or downloading) song from the top, and loudness_db is youtube's measure used to even songs out
    pub fn load(&mut self, source: Arc<StreamBuffer>, duration: f64, loudness_db: Option<f64>) {
        self.start(Song { source, duration, gain: evening(loudness_db) });
    }

    // starts the song that was queued to follow right now from its top, false when there wasn't one
    pub fn play_queued(&mut self) -> bool {
        match self.queued.take() {
            Some(song) => {
                self.start(song);
                true
            }
            None => false,
        }
    }

    fn start(&mut self, song: Song) {
        let waiting = self.stalled.take();
        if let Err(e) = self.ensure_output() {
            // an output that's mid-switch (bluetooth the system made default a moment early) gets the same retries as a playing song
            let now = Instant::now();
            let since = waiting.map_or(now, |s| s.since);
            if since.elapsed() >= OUTPUT_GIVE_UP {
                self.shared.fail(e);
                return;
            }
            self.let_go(Some(&song.source));
            self.shared.paused.store(false, Ordering::Release);
            self.current = Some(song);
            self.stalled = Some(Stalled { at: 0.0, since, tried: now });
            return;
        }
        if let Ok(mut e) = self.shared.error.lock() {
            *e = None;
        }
        self.let_go(Some(&song.source));
        let duration = song.duration;
        self.shared.paused.store(false, Ordering::Release);
        self.shared.switched.store(false, Ordering::Release);
        self.send(Command::Load { buffer: song.source.clone(), gain: song.gain, duration });
        self.current = Some(song);
    }

    // the song that follows, faded into (or joined with no gap) when this one ends
    pub fn queue_next(&mut self, source: Arc<StreamBuffer>, duration: f64, loudness_db: Option<f64>) {
        let song = Song { source, duration, gain: evening(loudness_db) };
        self.send(Command::Queue { buffer: song.source.clone(), gain: song.gain, duration });
        self.queued = Some(song);
    }

    pub fn unqueue(&mut self) {
        if self.queued.take().is_some() {
            self.send(Command::Unqueue);
        }
    }

    // true once, when the speaker has moved on to the queued song by itself
    pub fn take_switched(&mut self) -> bool {
        if !self.shared.switched.swap(false, Ordering::AcqRel) {
            return false;
        }
        if let Some(next) = self.queued.take() {
            self.current = Some(next);
        }
        true
    }

    pub fn stop(&mut self) {
        self.stalled = None;
        self.let_go(None);
        self.send(Command::Stop);
    }

    // drops the playing and queued songs and stops their downloads, so the decoder is never left waiting on a song nobody wants
    fn let_go(&mut self, keep: Option<&Arc<StreamBuffer>>) {
        for song in [self.current.take(), self.queued.take()].into_iter().flatten() {
            if keep.is_none_or(|k| !Arc::ptr_eq(k, &song.source)) {
                song.source.abandon();
            }
        }
    }

    // throws away the speaker and the decoder, and the next song opens new ones the way reopening the app would
    pub fn reset(&mut self) {
        self.stop();
        self.shared = self.fresh_shared();
        self.commands = None;
        self.output = None;
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Release);
    }

    pub fn paused(&self) -> bool {
        self.shared.paused.load(Ordering::Acquire)
    }

    pub fn seek(&mut self, seconds: f64) {
        let seconds = seconds.clamp(0.0, self.duration().max(0.0));
        if let Some(stalled) = &mut self.stalled {
            stalled.at = seconds;
        }
        self.shared.ended.store(false, Ordering::Release);
        self.send(Command::Seek(seconds));
    }

    // the equalizer takes effect within one audio callback, with no gap in the sound
    pub fn set_eq(&mut self, settings: eq::EqSettings) {
        self.eq = settings.clone();
        self.shared.eq.set(settings);
    }

    // the convolver is read by the decoder thread on its next chunk, so a new impulse or mix joins mid-song without a restart
    pub fn set_convolver(&self, settings: convolver::ConvSettings) {
        if let Ok(mut s) = self.shared.conv.lock() {
            *s = settings;
        }
    }

    pub fn set_crossfade(&self, seconds: f32) {
        self.shared.crossfade_ms.store((seconds.clamp(0.0, 12.0) * 1000.0) as u32, Ordering::Release);
    }

    pub fn crossfade(&self) -> f32 {
        self.shared.crossfade_ms.load(Ordering::Acquire) as f32 / 1000.0
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        self.shared.gain.store(self.volume.to_bits(), Ordering::Release);
    }

    // seconds into the song, from what the speaker has actually played
    pub fn position(&self) -> f64 {
        if let Some(stalled) = &self.stalled {
            return stalled.at;
        }
        let rate = self.output.as_ref().map_or(48_000, |o| o.rate) as f64;
        let base = self.shared.base_ms.load(Ordering::Acquire) as f64 / 1000.0;
        (base + self.shared.played.load(Ordering::Acquire) as f64 / rate).min(self.duration().max(0.0))
    }

    pub fn duration(&self) -> f64 {
        self.current.as_ref().map_or(0.0, |s| s.duration)
    }

    pub fn has_song(&self) -> bool {
        self.current.is_some()
    }

    // waiting for a sound output to come back, so the song isn't stuck, only silent until it does
    pub fn output_stalled(&self) -> bool {
        self.stalled.is_some()
    }

    // the speaker hasn't asked for sound lately (it asks every ~10 ms even with nothing to play), so a song that isn't moving is the output's fault, not the download's
    pub fn speaker_idle(&self) -> bool {
        self.output.is_none() || self.heard.1.elapsed() >= SPEAKER_IDLE
    }

    // active audio path numbers for the stream info sheet
    pub fn stats(&self) -> Option<AudioStats> {
        let out = self.output.as_ref()?;
        let decoded = self.shared.decoded.lock().ok().map(|d| d.clone()).unwrap_or_default();
        Some(AudioStats {
            decoded,
            output_device: out.device_name.clone(),
            output_rate: out.rate,
            output_channels: out.channels,
            volume: self.volume,
            eq_bands: self.eq.enabled.then_some(self.eq.bands.len()),
            crossfade_secs: self.crossfade(),
        })
    }

    // a song is loaded and asked to play, but nothing has reached the speaker yet
    pub fn buffering(&self) -> bool {
        self.current.is_some() && !self.paused() && self.shared.played.load(Ordering::Acquire) == 0 && self.error().is_none()
    }

    // true once, when the song has played to its end
    pub fn take_ended(&self) -> bool {
        self.shared.ended.swap(false, Ordering::AcqRel)
    }

    pub fn error(&self) -> Option<String> {
        let failed_download = self.current.as_ref().is_some_and(|s| s.source.failed() && s.source.len() == 0);
        let message = self.shared.error.lock().ok().and_then(|e| e.clone());
        message.or_else(|| failed_download.then(|| "Couldn't play this song. Check your connection and try again.".to_string()))
    }

    // opens the sound output again when it went away, went quiet or the system's default output changed, true when it did
    pub fn keep_output_alive(&mut self) -> bool {
        if self.output.is_none() {
            return self.retry_stalled();
        }
        let lost = self.shared.lost.load(Ordering::Acquire) || self.speaker_went_quiet();
        let moved = !lost && self.device_checked.elapsed() >= DEVICE_CHECK && {
            self.device_checked = Instant::now();
            self.should_move()
        };
        if !lost && !moved {
            return false;
        }
        self.reopen()
    }

    // the speaker in use isn't the right one, the picked one is plugged back in, or nothing is picked and the system's default changed
    fn should_move(&mut self) -> bool {
        let current = self.output_id();
        if let Some(picked) = self.preferred.clone() {
            if current.as_deref() == Some(picked.as_str()) {
                return false;
            }
            if self.picked_checked.elapsed() >= PICKED_CHECK {
                self.picked_checked = Instant::now();
                if output::has_device(&picked) {
                    return true;
                }
            }
        }
        let now = output::default_device().map(|d| d.to_string());
        now.is_some() && current != now
    }

    // a switch that left no output open is tried again every second, so the song isn't stuck silent until it's started over
    fn retry_stalled(&mut self) -> bool {
        let Some(stalled) = &self.stalled else { return false };
        if stalled.tried.elapsed() < OUTPUT_RETRY {
            return false;
        }
        if stalled.since.elapsed() >= OUTPUT_GIVE_UP {
            self.stalled = None;
            self.shared.fail("Couldn't open the sound output. Check your speakers or headphones.".to_string());
            return false;
        }
        self.reopen()
    }

    // the speaker opened again from scratch, with the song and the one queued after it carrying on where they were
    fn reopen(&mut self) -> bool {
        let at = self.position();
        self.shared = self.fresh_shared();
        self.commands = None;
        self.output = None;
        if self.ensure_output().is_err() {
            if self.current.is_some() {
                let now = Instant::now();
                let since = self.stalled.as_ref().map_or(now, |s| s.since);
                self.stalled = Some(Stalled { at, since, tried: now });
            }
            return false;
        }
        self.stalled = None;
        if let Some(song) = self.current.clone() {
            self.send(Command::Load { buffer: song.source, gain: song.gain, duration: song.duration });
            self.send(Command::Seek(at));
        }
        if let Some(next) = self.queued.clone() {
            self.send(Command::Queue { buffer: next.source, gain: next.gain, duration: next.duration });
        }
        true
    }

    // the system stopped asking for sound without any error, which some wakes and output switches do, and every song would then sit at zero
    fn speaker_went_quiet(&mut self) -> bool {
        let beats = self.shared.beats.load(Ordering::Relaxed);
        if beats != self.heard.0 {
            self.heard = (beats, Instant::now());
            return false;
        }
        self.heard.1.elapsed() >= SPEAKER_SILENT
    }

    // a new shared block keeping the volume, pause, crossfade and eq, so an old decoder thread winding down can't touch the new one's numbers
    fn fresh_shared(&self) -> Arc<Shared> {
        let fresh = Arc::new(Shared::default());
        fresh.paused.store(self.paused(), Ordering::Release);
        fresh.gain.store(self.volume.to_bits(), Ordering::Release);
        fresh.crossfade_ms.store(self.shared.crossfade_ms.load(Ordering::Acquire), Ordering::Release);
        fresh.eq.set(self.eq.clone());
        fresh
    }

    fn send(&self, command: Command) {
        if let Some(c) = &self.commands {
            let _ = c.send(command);
        }
    }

    // the speaker and the decoder thread start with the first song, not with the app
    fn ensure_output(&mut self) -> Result<(), String> {
        if self.output.is_some() {
            return Ok(());
        }
        let (send, receive) = mpsc::channel();
        let shared = self.shared.clone();
        let mut producer = None;
        let output = output::open(shared.clone(), self.preferred.as_deref(), |rate, channels| {
            let capacity = ((rate as f32 * RING_SECONDS) as usize * channels).max(4096);
            let (p, c) = rtrb::RingBuffer::new(capacity);
            producer = Some(p);
            c
        })?;
        let producer = producer.ok_or("Couldn't set up playback.")?;
        let (rate, channels) = (output.rate, output.channels);
        std::thread::Builder::new()
            .name("mochy-decoder".into())
            .spawn(move || decode::run(receive, producer, shared, rate, channels))
            .map_err(|_| "Couldn't start playback. Try restarting the app.".to_string())?;
        self.commands = Some(send);
        self.output = Some(output);
        self.device_checked = Instant::now();
        self.heard = (self.shared.beats.load(Ordering::Relaxed), Instant::now());
        Ok(())
    }
}

// loudness evening, louder songs come down and quiet ones up a little, within limits
fn evening(loudness_db: Option<f64>) -> f32 {
    loudness_db.map_or(1.0, |db| 10f32.powf(-db as f32 / 20.0).clamp(0.18, 1.4))
}
