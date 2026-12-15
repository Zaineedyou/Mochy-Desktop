// a convolver in the spirit of Rootless JamesDSP's: your own impulse response (a wav file, or a sofa HRTF set) convolved into everything that plays, wet/dry mixed, partitioned FFT so long impulses stay cheap on a phone cpu

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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

// frames per convolution block, and the fft size (zero padded to twice the block so the overlap-add tail fits)
const BLOCK: usize = 1024;
const FFT_SIZE: usize = BLOCK * 2;
// impulses longer than this are cut, the way players cap convolver files they cannot stream in realtime anyway
const MAX_IR_SECS: f32 = 10.0;
const MAX_WAV_BYTES: u64 = 128 * 1024 * 1024;

/// The left and right impulse at the output rate, ready to convolve. A wav's first two channels (mono duplicated), or a sofa's first measurement, resampled linearly (an impulse tolerates it well) and cut to length.
pub fn load_ir(path: &Path, rate: u32, mode: u32) -> Option<(Vec<f32>, Vec<f32>)> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let (left, right, native) = if ext == "sofa" { load_sofa(path)? } else { load_wav(path)? };
    let mut left = finish(left, native, rate);
    let mut right = finish(right, native, rate);
    // jamesdsp's impulse optimization modes: shrink the inaudible tail away, with or without first turning the impulse minimum phase (cepstral liftering, which keeps the magnitude spectrum and compacts the energy to the start)
    if mode == 2 {
        left = min_phase(&left);
        right = min_phase(&right);
    }
    if mode == 1 || mode == 2 {
        shrink(&mut left);
        shrink(&mut right);
    }
    // keep the stereo balance: one shared trim if either side peaks past full scale
    let peak = left.iter().chain(&right).fold(0.0f32, |a, s| a.max(s.abs()));
    if peak > 1.0 {
        let g = 1.0 / peak;
        for s in left.iter_mut().chain(&mut right) {
            *s *= g;
        }
    }
    if left.is_empty() {
        return None;
    }
    Some((left, right))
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

// cut everything past the last sample still above -60 dB of the peak: inaudible tail costs partitions for nothing
fn shrink(ir: &mut Vec<f32>) {
    let peak = ir.iter().fold(0.0f32, |a, s| a.max(s.abs()));
    if peak <= 0.0 {
        return;
    }
    let floor = peak * 0.001;
    if let Some(last) = ir.iter().rposition(|s| s.abs() > floor) {
        ir.truncate(last + 1);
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

fn load_wav(path: &Path) -> Option<(Vec<f32>, Vec<f32>, u32)> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::formats::probe::Hint;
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
    let mut left: Vec<f32> = Vec::new();
    let mut right: Vec<f32> = Vec::new();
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
        scratch.clear();
        decoded.copy_to_vec_interleaved::<f32>(&mut scratch);
        match channels {
            1 => {
                left.extend_from_slice(&scratch);
                right.extend_from_slice(&scratch);
            }
            n => {
                for frame in scratch.chunks(n) {
                    if n >= 4 {
                        // a quad impulse folds front and rear per side, like jamesdsp's 2x4x2 downmix, instead of losing the rear pair
                        left.push(frame[0] + frame[2]);
                        right.push(frame[1] + frame[3]);
                    } else {
                        left.push(frame[0]);
                        right.push(frame[1]);
                    }
                }
            }
        }
        if left.len() >= cap {
            break;
        }
    }
    if left.is_empty() {
        return None;
    }
    Some((left, right, rate))
}

fn load_sofa(path: &Path) -> Option<(Vec<f32>, Vec<f32>, u32)> {
    let reader = sofa_reader::SofaReader::open(path).ok()?;
    let n = reader.dimension("N").ok()?;
    let receivers = reader.dimension("R").unwrap_or(2);
    let data = reader.read_f32("Data.RIR").or_else(|_| reader.read_f32("Data.IR")).ok()?;
    if n == 0 || data.len() < n {
        return None;
    }
    let rate = reader.read_scalar_f32("Data.SamplingRate").ok().filter(|v| *v > 0.0).unwrap_or(48_000.0) as u32;
    let left = data[..n].to_vec();
    let right = if receivers >= 2 && data.len() >= 2 * n { data[n..2 * n].to_vec() } else { left.clone() };
    Some((left, right, rate))
}

// one channel of partitioned convolution: the impulse in freq-domain blocks, a short history of input block spectra, and the overlap tail between blocks
struct Chan {
    parts: Vec<Vec<Complex<f32>>>,
    hist: VecDeque<Vec<Complex<f32>>>,
    tail: Vec<f32>,
    inbuf: Vec<f32>,
    wetq: VecDeque<f32>,
    dryq: VecDeque<f32>,
}

impl Chan {
    fn new(ir: &[f32], fwd: &Arc<dyn Fft<f32>>) -> Self {
        let mut parts = Vec::new();
        for chunk in ir.chunks(BLOCK) {
            let mut buf = vec![Complex::new(0.0, 0.0); FFT_SIZE];
            for (i, &s) in chunk.iter().enumerate() {
                buf[i] = Complex::new(s, 0.0);
            }
            fwd.process(&mut buf);
            parts.push(buf);
        }
        if parts.is_empty() {
            parts.push(vec![Complex::new(0.0, 0.0); FFT_SIZE]);
        }
        Self { parts, hist: VecDeque::new(), tail: vec![0.0; BLOCK], inbuf: Vec::new(), wetq: VecDeque::new(), dryq: VecDeque::new() }
    }

    fn block(&mut self, x: &[f32], fwd: &Arc<dyn Fft<f32>>, inv: &Arc<dyn Fft<f32>>) {
        let mut buf = vec![Complex::new(0.0, 0.0); FFT_SIZE];
        for (i, &s) in x.iter().enumerate() {
            buf[i] = Complex::new(s, 0.0);
        }
        fwd.process(&mut buf);
        self.hist.push_back(buf);
        while self.hist.len() > self.parts.len() {
            self.hist.pop_front();
        }
        let mut acc = vec![Complex::new(0.0, 0.0); FFT_SIZE];
        for (j, part) in self.parts.iter().enumerate() {
            // partition j (0 is the impulse's first block) pairs with the input block j back from the newest
            let Some(spec) = self.hist.iter().nth(self.hist.len() - 1 - j) else { continue };
            for i in 0..FFT_SIZE {
                acc[i] += spec[i] * part[i];
            }
        }
        inv.process(&mut acc);
        let scale = 1.0 / FFT_SIZE as f32;
        for i in 0..BLOCK {
            self.wetq.push_back(acc[i].re * scale + self.tail[i]);
        }
        for i in 0..BLOCK {
            self.tail[i] = acc[BLOCK + i].re * scale;
        }
    }

    fn run(&mut self, x: &[f32], out: &mut [f32], wet: f32, fwd: &Arc<dyn Fft<f32>>, inv: &Arc<dyn Fft<f32>>) {
        self.inbuf.extend_from_slice(x);
        self.dryq.extend(x.iter().copied());
        while self.inbuf.len() >= BLOCK {
            let block: Vec<f32> = self.inbuf.drain(..BLOCK).collect();
            self.block(&block, fwd, inv);
        }
        for o in out.iter_mut() {
            let w = self.wetq.pop_front().unwrap_or(0.0);
            let d = self.dryq.pop_front().unwrap_or(0.0);
            *o = d * (1.0 - wet) + w * wet;
        }
    }
}

/// Stereo partitioned convolution living on the decoder thread, after the crossfade mix and before the ring, so the realtime speaker callback never pays for it.
pub struct Convolver {
    key: String,
    wet: f32,
    fwd: Arc<dyn Fft<f32>>,
    inv: Arc<dyn Fft<f32>>,
    left: Chan,
    right: Chan,
}

impl Convolver {
    pub fn new(ir: (Vec<f32>, Vec<f32>), wet: f32, key: String) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fwd = planner.plan_fft_forward(FFT_SIZE);
        let inv = planner.plan_fft_inverse(FFT_SIZE);
        Self { key, wet: wet.clamp(0.0, 1.0), left: Chan::new(&ir.0, &fwd), right: Chan::new(&ir.1, &fwd), fwd, inv }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn set_wet(&mut self, wet: f32) {
        self.wet = wet.clamp(0.0, 1.0);
    }

    pub fn process(&mut self, stereo: &mut [f32]) {
        let mut l = Vec::with_capacity(stereo.len() / 2);
        let mut r = Vec::with_capacity(stereo.len() / 2);
        for frame in stereo.chunks_exact(2) {
            l.push(frame[0]);
            r.push(frame[1]);
        }
        let mut lo = vec![0.0; l.len()];
        let mut ro = vec![0.0; r.len()];
        let (fwd, inv) = (self.fwd.clone(), self.inv.clone());
        self.left.run(&l, &mut lo, self.wet, &fwd, &inv);
        self.right.run(&r, &mut ro, self.wet, &fwd, &inv);
        for (i, frame) in stereo.chunks_exact_mut(2).enumerate() {
            frame[0] = lo[i];
            frame[1] = ro[i];
        }
    }
}
