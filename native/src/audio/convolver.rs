// a convolver in the spirit of Rootless JamesDSP's: your own impulse response (a wav file, or a sofa HRTF set) convolved into everything that plays, wet/dry mixed. The convolution itself is libjamesdsp's C engine, copied verbatim under third_party/jamesdsp (FFTConvolver, TwoStageFFTConvolver, convolver1D and the eel2 DFT codelets, with a thin host shim for its partition selection); the wav/sofa loading and the impulse optimization modes (original, shrink, minimum phase shrink) are ours, applied to the impulse before the engine sees it. The engine runs on the decoder thread, after the crossfade mix and before the ring, so the realtime speaker callback never pays for it.

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::ffi::c_void;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct ConvSettings {
    pub enabled: bool,
    pub path: Option<PathBuf>,
    // impulse per output sample rate, the way rootless jamesdsp picks its file for the rate the device is running at
    pub rates: std::collections::HashMap<u32, PathBuf>,
    pub wet: f32,
    // impulse response optimization: 0 original, 1 shrink, 2 minimum phase transform and shrink
    pub mode: u32,
}

impl Default for ConvSettings {
    fn default() -> Self {
        Self { enabled: false, path: None, rates: std::collections::HashMap::new(), wet: 0.7, mode: 0 }
    }
}

impl ConvSettings {
    pub fn resolve(&self, rate: u32) -> Option<PathBuf> {
        self.rates.get(&rate).cloned().or_else(|| self.path.clone())
    }
}

// the engine's block size in frames: our decode chunks arrive at this size, and jamesdsp's own selection logic (copied with the engine) sizes its segments from it
const BLOCK: usize = 1024;
// impulses longer than this are cut, the way players cap convolver files they cannot stream in realtime anyway
const MAX_IR_SECS: f32 = 10.0;
const MAX_WAV_BYTES: u64 = 128 * 1024 * 1024;

extern "C" {
    fn mochy_jdsp_new(block_size: u32, fs: f64) -> *mut c_void;
    fn mochy_jdsp_free(jdsp: *mut c_void);
    fn mochy_jdsp_process(jdsp: *mut c_void, io_l: *mut f32, io_r: *mut f32, n: u32);
    fn Convolver1DLoadImpulseResponse(jdsp: *mut c_void, planar: *const f32, channels: u32, len: usize, update_old: u8) -> i32;
    fn Convolver1DEnable(jdsp: *mut c_void);
}

/// The jamesdsp convolver over the mixed stereo, built per impulse file and output rate.
pub struct Convolver {
    key: String,
    wet: f32,
    jdsp: *mut c_void,
    scratch_l: Vec<f32>,
    scratch_r: Vec<f32>,
}

impl Convolver {
    pub fn new(ir: Vec<Vec<f32>>, rate: u32, wet: f32, key: String) -> Self {
        let jdsp = unsafe { mochy_jdsp_new(BLOCK as u32, rate as f64) };
        let channels = ir.len() as u32;
        let len = ir.first().map(|c| c.len()).unwrap_or(0);
        if !jdsp.is_null() && channels > 0 && len > 0 {
            let planar: Vec<f32> = ir.iter().flat_map(|c| c.iter().copied()).collect();
            let ret = unsafe { Convolver1DLoadImpulseResponse(jdsp, planar.as_ptr(), channels, len, 1) };
            if ret == 1 {
                unsafe { Convolver1DEnable(jdsp) };
            }
        }
        Self { key, wet: wet.clamp(0.0, 1.0), jdsp, scratch_l: Vec::new(), scratch_r: Vec::new() }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn set_wet(&mut self, wet: f32) {
        self.wet = wet.clamp(0.0, 1.0);
    }

    pub fn process(&mut self, stereo: &mut [f32]) {
        if self.jdsp.is_null() {
            return;
        }
        self.scratch_l.clear();
        self.scratch_r.clear();
        for frame in stereo.chunks_exact(2) {
            self.scratch_l.push(frame[0]);
            self.scratch_r.push(frame[1]);
        }
        let n = self.scratch_l.len() as u32;
        if n > 0 {
            unsafe { mochy_jdsp_process(self.jdsp, self.scratch_l.as_mut_ptr(), self.scratch_r.as_mut_ptr(), n) };
        }
        // full wet, like jamesdsp: their convolver replaces the signal outright, and mixing the dry back in combs against the wet hall into a slap echo
        for (i, frame) in stereo.chunks_exact_mut(2).enumerate() {
            frame[0] = self.scratch_l[i];
            frame[1] = self.scratch_r[i];
        }
    }
}

impl Drop for Convolver {
    fn drop(&mut self) {
        if !self.jdsp.is_null() {
            unsafe { mochy_jdsp_free(self.jdsp) };
        }
    }
}

/// The impulse at the output rate, per channel (1, 2 or 4 of them — the counts the engine's loader dispatches on), ready to hand to jamesdsp's loader. A wav's channels as stored, or a sofa's first receivers, resampled linearly (an impulse tolerates it well), optimized per the mode, and cut to length.
pub fn load_ir(path: &Path, rate: u32, mode: u32) -> Option<Vec<Vec<f32>>> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let (mut chans, native) = if ext == "sofa" { load_sofa(path)? } else { load_wav(path)? };
    for c in &mut chans {
        *c = finish(std::mem::take(c), native, rate);
    }
    // jamesdsp's impulse optimization modes: shrink the inaudible tail away, with or without first turning the impulse minimum phase (cepstral liftering, which keeps the magnitude spectrum and compacts the energy to the start)
    if mode == 2 {
        for c in &mut chans {
            *c = min_phase(c);
        }
    }
    if mode == 1 || mode == 2 {
        for c in &mut chans {
            shrink(c);
        }
    }
    // keep the balance: one shared trim if any channel peaks past full scale
    let peak = chans.iter().flat_map(|c| c.iter()).fold(0.0f32, |a, s| a.max(s.abs()));
    if peak > 1.0 {
        let g = 1.0 / peak;
        for c in &mut chans {
            for s in c.iter_mut() {
                *s *= g;
            }
        }
    }
    // the engine dispatches on 1, 2 or 4 channels; anything else folds down to its first pair
    match chans.len() {
        1 | 2 | 4 => {}
        _ => chans.truncate(2),
    }
    if chans.first().is_none_or(|c| c.is_empty()) {
        return None;
    }
    Some(chans)
}

fn finish(mut v: Vec<f32>, from: u32, to: u32) -> Vec<f32> {
    if from != to && from > 0 && to > 0 && !v.is_empty() {
        let out_len = (v.len() as u64 * to as u64 / from as u64).max(1) as usize;
        let mut out = Vec::with_capacity(out_len);
        for i in 0..out_len {
            let pos = i as f64 * from as f64 / to as f64;
            let lo = pos.floor() as usize;
            let frac = (pos - lo as f64) as f32;
            let a = v[lo.min(v.len() - 1)];
            let b = v[(lo + 1).min(v.len() - 1)];
            out.push(a + (b - a) * frac);
        }
        v = out;
    }
    v.truncate(((to as f32) * MAX_IR_SECS) as usize);
    v
}

// cut everything past -80 dB of the peak, fading the last stretch out instead of chopping it: a hard cut rings like a slap echo, and -80 dB is where jamesdsp's own shrink setting starts
fn shrink(ir: &mut Vec<f32>) {
    let peak = ir.iter().fold(0.0f32, |a, s| a.max(s.abs()));
    if peak <= 0.0 {
        return;
    }
    let floor = peak * 0.0001;
    if let Some(last) = ir.iter().rposition(|s| s.abs() > floor) {
        ir.truncate(last + 1);
        let fade = 2048.min(ir.len());
        let start = ir.len() - fade;
        for (i, s) in ir.iter_mut().enumerate().skip(start) {
            let t = (i - start) as f32 / fade.max(1) as f32;
            *s *= 0.5 * (1.0 + (std::f32::consts::PI * t).cos());
        }
    }
}

// the same magnitude spectrum with the energy compacted to the front: log spectrum to cepstrum, lifter the causal half, back through exp of the fft
fn min_phase(ir: &[f32]) -> Vec<f32> {
    if ir.is_empty() {
        return Vec::new();
    }
    let n = (ir.len() * 2).next_power_of_two();
    let mut planner = FftPlanner::<f64>::new();
    let fwd = planner.plan_fft_forward(n);
    let inv = planner.plan_fft_inverse(n);
    let mut spec: Vec<Complex<f64>> = ir.iter().map(|&s| Complex::new(s as f64, 0.0)).collect();
    spec.resize(n, Complex::new(0.0, 0.0));
    fwd.process(&mut spec);
    let mut cep: Vec<Complex<f64>> = spec.iter().map(|c| Complex::new(c.norm().max(1e-12).ln(), 0.0)).collect();
    inv.process(&mut cep);
    let scale = 1.0 / n as f64;
    let mut liftered = vec![Complex::new(0.0, 0.0); n];
    liftered[0] = cep[0] * scale;
    for i in 1..n / 2 {
        liftered[i] = cep[i] * (2.0 * scale);
    }
    liftered[n / 2] = cep[n / 2] * scale;
    fwd.process(&mut liftered);
    let mut min_spec: Vec<Complex<f64>> = liftered.iter().map(|c| c.exp()).collect();
    inv.process(&mut min_spec);
    min_spec[..ir.len()].iter().map(|c| (c.re * scale) as f32).collect()
}

fn load_wav(path: &Path) -> Option<(Vec<Vec<f32>>, u32)> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
    use symphonia::core::meta::MetadataOptions;

    let file = std::fs::File::open(path).ok()?;
    if file.metadata().map(|m| m.len()).unwrap_or(0) > MAX_WAV_BYTES {
        return None;
    }
    let source = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    hint.with_extension("wav");
    let mut format = symphonia::default::get_probe().probe(&hint, source, FormatOptions::default(), MetadataOptions::default()).ok()?;
    let (track_id, params) = {
        let track = format.default_track(TrackType::Audio)?;
        (track.id, track.codec_params.as_ref().and_then(|p| p.audio())?.clone())
    };
    let mut decoder = symphonia::default::get_codecs().make_audio_decoder(&params, &AudioDecoderOptions::default()).ok()?;
    let rate = params.sample_rate.unwrap_or(48_000);
    let cap = rate as usize * 10;
    let mut chans: Vec<Vec<f32>> = Vec::new();
    let mut scratch: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            _ => break,
        };
        if packet.track_id != track_id {
            continue;
        }
        let Ok(decoded) = decoder.decode(&packet) else { continue };
        let channels = decoded.spec().channels().count().max(1);
        if chans.is_empty() {
            chans = vec![Vec::new(); channels.min(4)];
        }
        scratch.clear();
        decoded.copy_to_vec_interleaved::<f32>(&mut scratch);
        for frame in scratch.chunks(channels) {
            for (i, ch) in chans.iter_mut().enumerate() {
                ch.push(frame[i]);
            }
        }
        if chans.first().is_some_and(|c| c.len() >= cap) {
            break;
        }
    }
    if chans.first().is_none_or(|c| c.is_empty()) {
        return None;
    }
    Some((chans, rate))
}

fn load_sofa(path: &Path) -> Option<(Vec<Vec<f32>>, u32)> {
    let reader = sofa_reader::SofaReader::open(path).ok()?;
    let n = reader.dimension("N").ok()?;
    let receivers = reader.dimension("R").unwrap_or(2);
    let data = reader.read_f32("Data.RIR").or_else(|_| reader.read_f32("Data.IR")).ok()?;
    if n == 0 || data.len() < n {
        return None;
    }
    let rate = reader.read_scalar_f32("Data.SamplingRate").ok().filter(|v| *v > 0.0).unwrap_or(48_000.0) as u32;
    let take = receivers.min(4).min(data.len() / n);
    if take == 0 {
        return None;
    }
    let chans: Vec<Vec<f32>> = (0..take).map(|r| data[r * n..(r + 1) * n].to_vec()).collect();
    Some((chans, rate))
}
