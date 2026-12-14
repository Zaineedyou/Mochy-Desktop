// the equalizer, rbj biquads (peak and shelves) plus a preamp, the same maths the audio lab's curve is drawn from

use std::f64::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BandKind {
    Peak,
    LowShelf,
    HighShelf,
}

impl BandKind {
    // the audio lab's names for them, PK, LSC and HSC
    pub fn parse(name: &str) -> Self {
        match name {
            "LSC" | "LS" => Self::LowShelf,
            "HSC" | "HS" => Self::HighShelf,
            _ => Self::Peak,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Band {
    pub kind: BandKind,
    pub freq: f32,
    pub gain_db: f32,
    pub q: f32,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default)]
pub struct EqSettings {
    pub enabled: bool,
    pub preamp_db: f32,
    pub bands: Vec<Band>,
}

// one filter's normalised coefficients (a0 = 1)
#[derive(Clone, Copy, Debug)]
pub struct Coeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Coeffs {
    pub fn design(band: &Band, rate: f32) -> Option<Self> {
        let gain = band.gain_db.clamp(-24.0, 24.0) as f64;
        if !band.enabled || gain.abs() < 0.01 {
            return None;
        }
        let freq = (band.freq as f64).clamp(10.0, rate as f64 * 0.49);
        let q = (band.q as f64).clamp(0.1, 20.0);
        let a = 10f64.powf(gain / 40.0);
        let w0 = 2.0 * PI * freq / rate as f64;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match band.kind {
            BandKind::Peak => (1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a),
            BandKind::LowShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + s),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - s),
                    (a + 1.0) + (a - 1.0) * cos + s,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - s,
                )
            }
            BandKind::HighShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + s),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - s),
                    (a + 1.0) - (a - 1.0) * cos + s,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - s,
                )
            }
        };
        Some(Self { b0: (b0 / a0) as f32, b1: (b1 / a0) as f32, b2: (b2 / a0) as f32, a1: (a1 / a0) as f32, a2: (a2 / a0) as f32 })
    }

    // magnitude in dB at a frequency, for drawing the curve
    pub fn response_db(&self, freq: f32, rate: f32) -> f32 {
        let w = 2.0 * PI * freq as f64 / rate as f64;
        let (c1, s1) = (w.cos(), w.sin());
        let (c2, s2) = ((2.0 * w).cos(), (2.0 * w).sin());
        let num_re = self.b0 as f64 + self.b1 as f64 * c1 + self.b2 as f64 * c2;
        let num_im = -(self.b1 as f64 * s1 + self.b2 as f64 * s2);
        let den_re = 1.0 + self.a1 as f64 * c1 + self.a2 as f64 * c2;
        let den_im = -(self.a1 as f64 * s1 + self.a2 as f64 * s2);
        let mag = ((num_re * num_re + num_im * num_im) / (den_re * den_re + den_im * den_im)).sqrt();
        (20.0 * mag.max(1e-9).log10()) as f32
    }
}

// an arbitrary measured response, the way bitchord takes it: GraphicEQ points on a log axis fitted into a cascade of narrow peaking bands so the summed response meets the curve everywhere, not just at the points

pub const CURVE_BANDS: usize = 61;
const CURVE_LOW: f64 = 20.0;
const CURVE_HIGH: f64 = 20_000.0;

/// The centre of curve band `i`, in Hz, evenly spaced on a log axis.
pub fn curve_freq(i: usize) -> f64 {
    CURVE_LOW * (CURVE_HIGH / CURVE_LOW).powf(i as f64 / (CURVE_BANDS - 1) as f64)
}

fn curve_bands_at(rate: f64) -> usize {
    (0..CURVE_BANDS).filter(|i| curve_freq(*i) < rate * 0.45).count()
}

/// dB at each curve band's centre: the target, not the per-band gains.
pub type CurveGains = [f32; CURVE_BANDS];

/// A GraphicEQ string (Equalizer APO's `20 -5.5; 25 -4.0; …`, with or without the `GraphicEQ:` prefix and units) as frequency/gain points, sorted by frequency. Needs at least two usable points.
pub fn parse_graphiceq(s: &str) -> Option<Vec<(f32, f32)>> {
    let body = s.trim();
    let body = ["GraphicEQ:", "graphiceq:"].iter().find_map(|p| body.strip_prefix(p)).unwrap_or(body);
    let mut points: Vec<(f32, f32)> = Vec::new();
    for part in body.split(';') {
        let part = part.trim().replace(':', " ");
        if part.is_empty() {
            continue;
        }
        let mut it = part.split_whitespace();
        let freq: f32 = it.next()?.trim_end_matches(['H', 'h', 'z', 'Z']).parse().ok()?;
        let gain: f32 = it.next()?.trim_end_matches(['d', 'D', 'b', 'B']).parse().ok()?;
        if !freq.is_finite() || !(10.0..=22_050.0).contains(&freq) || !gain.is_finite() || gain.abs() > 48.0 {
            return None;
        }
        points.push((freq, gain));
    }
    if points.len() < 2 {
        return None;
    }
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    Some(points)
}

/// The curve sampled at the band centres, interpolated on a log frequency axis and held at the end points past either end.
pub fn curve_gains(points: &[(f32, f32)]) -> CurveGains {
    let mut out = [0.0; CURVE_BANDS];
    for (i, sample) in out.iter_mut().enumerate() {
        let f = curve_freq(i) as f32;
        let db = match points.binary_search_by(|p| p.0.total_cmp(&f)) {
            Ok(j) => points[j].1,
            Err(0) => points.first().map_or(0.0, |p| p.1),
            Err(j) if j >= points.len() => points.last().map_or(0.0, |p| p.1),
            Err(j) => {
                let (f1, g1) = points[j - 1];
                let (f2, g2) = points[j];
                let t = (f.ln() - f1.ln()) / (f2.ln() - f1.ln());
                g1 + (g2 - g1) * t
            }
        };
        *sample = db.clamp(-18.0, 18.0);
    }
    out
}

#[derive(Clone, Copy)]
struct FCoeffs {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

const FIDENTITY: FCoeffs = FCoeffs { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

fn phi(f: f64, rate: f64) -> f64 {
    let s = (PI * f / rate).sin();
    4.0 * s * s
}

impl FCoeffs {
    /// |H|² at the frequency `phi` is of, in the form that stays accurate down low.
    fn power(&self, phi: f64) -> f64 {
        let half = |b0: f64, b1: f64, b2: f64| (b0 + b1 + b2).powi(2) - phi * (b0 * b1 + b1 * b2 + 4.0 * b0 * b2) + phi * phi * b0 * b2;
        half(self.b0, self.b1, self.b2) / half(1.0, self.a1, self.a2)
    }
}

/// One band of the curve cascade: a peaking filter about a third of an octave wide (Q 4), so neighbours only hand each other part of their gain, which `fit_curve` makes up for.
fn design_curve_fc(i: usize, db: f32, rate: f64) -> FCoeffs {
    let f = curve_freq(i);
    if f >= rate * 0.45 || db == 0.0 {
        return FIDENTITY;
    }
    let a = 10f64.powf(db as f64 / 40.0);
    let w0 = 2.0 * PI * f / rate;
    let (sin, cos) = w0.sin_cos();
    let q: f64 = 4.0;
    let alpha = sin * ((2.0 * q).recip().asinh() * w0 / sin).sinh();
    let a0 = 1.0 + alpha / a;
    FCoeffs { b0: (1.0 + alpha * a) / a0, b1: -2.0 * cos / a0, b2: (1.0 - alpha * a) / a0, a1: -2.0 * cos / a0, a2: (1.0 - alpha / a) / a0 }
}

const CURVE_FIT_GRID: usize = 384;
const CURVE_FIT_ITERS: usize = 4;

/// The curve's dB at `f`, read off the sampled band centres.
fn target_db(targets: &CurveGains, f: f64) -> f64 {
    let span = (CURVE_HIGH / CURVE_LOW).ln();
    let pos = ((f.ln() - CURVE_LOW.ln()) / span * (CURVE_BANDS - 1) as f64).clamp(0.0, (CURVE_BANDS - 1) as f64);
    let i = pos.floor() as usize;
    let j = (i + 1).min(CURVE_BANDS - 1);
    targets[i] as f64 + (targets[j] - targets[i]) as f64 * (pos - i as f64)
}

fn solve61(a: &mut [[f64; CURVE_BANDS]; CURVE_BANDS], b: &mut [f64; CURVE_BANDS], n: usize) -> [f64; CURVE_BANDS] {
    for c in 0..n {
        let p = (c..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs())).unwrap_or(c);
        a.swap(c, p);
        b.swap(c, p);
        for r in c + 1..n {
            let k = a[r][c] / a[c][c];
            let pivot = a[c];
            for (x, p) in a[r][c..n].iter_mut().zip(&pivot[c..n]) {
                *x -= k * p;
            }
            b[r] -= k * b[c];
        }
    }
    let mut x = [0.0; CURVE_BANDS];
    for c in (0..n).rev() {
        x[c] = (b[c] - (c + 1..n).map(|j| a[c][j] * x[j]).sum::<f64>()) / a[c][c];
    }
    x
}

/// The gain each curve band gets. Neighbours spill into each other, so a band set to the curve's value at its centre leaves the sum about twice the curve on its slopes. Instead the gains are fitted so the summed response meets the curve along the whole axis: Gauss-Newton, over four rounds, with each band's slope measured at its current gain.
pub fn fit_curve(targets: &CurveGains, rate: f64) -> CurveGains {
    const H: f32 = 0.3;
    const DAMP: f64 = 1e-4;
    const CAP: f32 = 24.0;
    let n = curve_bands_at(rate);
    if n == 0 || targets.iter().all(|t| *t == 0.0) {
        return [0.0; CURVE_BANDS];
    }
    let mut phis = [0.0; CURVE_FIT_GRID];
    let mut want = [0.0; CURVE_FIT_GRID];
    for k in 0..CURVE_FIT_GRID {
        let f = CURVE_LOW * (CURVE_HIGH / CURVE_LOW).powf(k as f64 / (CURVE_FIT_GRID - 1) as f64);
        phis[k] = phi(f, rate);
        want[k] = target_db(targets, f);
    }
    let mut gains = [0.0f32; CURVE_BANDS];
    for _ in 0..CURVE_FIT_ITERS {
        let mut resid = want;
        for m in 0..n {
            let c = design_curve_fc(m, gains[m], rate);
            for (k, r) in resid.iter_mut().enumerate() {
                *r -= 10.0 * c.power(phis[k]).log10();
            }
        }
        let plus: [FCoeffs; CURVE_BANDS] = std::array::from_fn(|m| design_curve_fc(m, gains[m] + H, rate));
        let minus: [FCoeffs; CURVE_BANDS] = std::array::from_fn(|m| design_curve_fc(m, gains[m] - H, rate));
        let mut a = [[0.0; CURVE_BANDS]; CURVE_BANDS];
        let mut b = [0.0; CURVE_BANDS];
        for (k, r) in resid.iter().enumerate() {
            let mut slope = [0.0; CURVE_BANDS];
            for m in 0..n {
                slope[m] = 10.0 * (plus[m].power(phis[k]).log10() - minus[m].power(phis[k]).log10()) / (2.0 * H as f64);
            }
            for m in 0..n {
                b[m] += slope[m] * *r;
                for j in 0..=m {
                    a[m][j] += slope[m] * slope[j];
                }
            }
        }
        for m in 0..n {
            a[m][m] += DAMP;
            for j in 0..m {
                a[j][m] = a[m][j];
            }
        }
        let step = solve61(&mut a, &mut b, n);
        for m in 0..n {
            gains[m] = (gains[m] as f64 + step[m]).clamp(-CAP as f64, CAP as f64) as f32;
        }
    }
    gains
}

/// The bands a measured curve plays as: the fitted gains at the curve band centres.
pub fn curve_bands(points: &[(f32, f32)]) -> Vec<Band> {
    let targets = curve_gains(points);
    let fitted = fit_curve(&targets, 48_000.0);
    (0..CURVE_BANDS)
        .map(|i| Band { kind: BandKind::Peak, freq: curve_freq(i) as f32, gain_db: fitted[i], q: 4.0, enabled: true })
        .collect()
}

// the total response of a whole setting, preamp included
pub fn curve_db(settings: &EqSettings, freq: f32, rate: f32) -> f32 {
    let bands: f32 = settings.bands.iter().filter_map(|b| Coeffs::design(b, rate)).map(|c| c.response_db(freq, rate)).sum();
    bands + settings.preamp_db
}

// transposed direct form ii state for one channel of one filter
#[derive(Clone, Copy, Default)]
struct State {
    z1: f32,
    z2: f32,
}

// the ui writes settings, and the speaker's callback notices the new version and rebuilds its filters
#[derive(Default)]
pub struct EqControl {
    version: AtomicU32,
    settings: Mutex<EqSettings>,
}

impl EqControl {
    pub fn set(&self, settings: EqSettings) {
        if let Ok(mut s) = self.settings.lock() {
            *s = settings;
            self.version.fetch_add(1, Ordering::Release);
        }
    }
}

// lives inside the audio callback, so nothing is allocated after the first settings arrive for a given band count
pub struct Equalizer {
    rate: f32,
    channels: usize,
    seen: u32,
    active: bool,
    preamp: f32,
    // smoothed toward the target so toggling or moving the preamp never clicks
    preamp_now: f32,
    filters: Vec<Coeffs>,
    states: Vec<State>,
}

impl Equalizer {
    pub fn new(rate: u32, channels: usize) -> Self {
        Self {
            rate: rate as f32,
            channels: channels.max(1),
            seen: u32::MAX,
            active: false,
            preamp: 1.0,
            preamp_now: 1.0,
            filters: Vec::with_capacity(32),
            states: Vec::with_capacity(32 * 8),
        }
    }

    fn refresh(&mut self, control: &EqControl) {
        let version = control.version.load(Ordering::Acquire);
        if version == self.seen {
            return;
        }
        // never wait on the ui from the audio thread, just try again next callback
        let Ok(settings) = control.settings.try_lock() else { return };
        self.seen = version;
        self.active = settings.enabled;
        self.preamp = if settings.enabled { 10f32.powf(settings.preamp_db / 20.0) } else { 1.0 };
        self.filters.clear();
        if settings.enabled {
            self.filters.extend(settings.bands.iter().filter_map(|b| Coeffs::design(b, self.rate)));
        }
        // fresh filters start silent, and the ones that stay keep their state so edits don't thump
        self.states.resize(self.filters.len() * self.channels, State::default());
    }

    pub fn process(&mut self, control: &EqControl, buffer: &mut [f32]) {
        self.refresh(control);
        if !self.active && (self.preamp_now - 1.0).abs() < 1e-4 {
            return;
        }
        let channels = self.channels;
        let step = (self.preamp - self.preamp_now) / (buffer.len() / channels).max(1) as f32;
        for frame in buffer.chunks_exact_mut(channels) {
            self.preamp_now += step;
            for (ch, sample) in frame.iter_mut().enumerate() {
                let mut x = *sample;
                for (i, c) in self.filters.iter().enumerate() {
                    let s = &mut self.states[i * channels + ch];
                    let y = c.b0 * x + s.z1;
                    s.z1 = c.b1 * x - c.a1 * y + s.z2;
                    s.z2 = c.b2 * x - c.a2 * y;
                    x = y;
                }
                *sample = (x * self.preamp_now).clamp(-1.0, 1.0);
            }
        }
        self.preamp_now = self.preamp;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(kind: BandKind, freq: f32, gain_db: f32, q: f32) -> Band {
        Band { kind, freq, gain_db, q, enabled: true }
    }

    #[test]
    fn peak_hits_its_gain_at_center() {
        let c = Coeffs::design(&band(BandKind::Peak, 1000.0, 6.0, 1.41), 48_000.0).unwrap();
        assert!((c.response_db(1000.0, 48_000.0) - 6.0).abs() < 0.05);
        assert!(c.response_db(30.0, 48_000.0).abs() < 0.3);
    }

    #[test]
    fn shelves_reach_their_plateau() {
        let low = Coeffs::design(&band(BandKind::LowShelf, 100.0, 5.0, 0.7), 48_000.0).unwrap();
        assert!((low.response_db(20.0, 48_000.0) - 5.0).abs() < 0.2);
        assert!(low.response_db(10_000.0, 48_000.0).abs() < 0.2);
        let high = Coeffs::design(&band(BandKind::HighShelf, 8000.0, -4.0, 0.7), 48_000.0).unwrap();
        assert!((high.response_db(20_000.0, 48_000.0) + 4.0).abs() < 0.3);
        assert!(high.response_db(200.0, 48_000.0).abs() < 0.2);
    }

    #[test]
    fn zero_gain_or_disabled_is_skipped() {
        assert!(Coeffs::design(&band(BandKind::Peak, 1000.0, 0.0, 1.0), 48_000.0).is_none());
        let mut b = band(BandKind::Peak, 1000.0, 6.0, 1.0);
        b.enabled = false;
        assert!(Coeffs::design(&b, 48_000.0).is_none());
    }

    #[test]
    fn processing_matches_the_designed_gain() {
        let control = EqControl::default();
        control.set(EqSettings { enabled: true, preamp_db: 0.0, bands: vec![band(BandKind::Peak, 1000.0, 6.0, 1.41)] });
        let mut eq = Equalizer::new(48_000, 2);
        let mut peak = 0.0f32;
        for block in 0..40 {
            let mut buf: Vec<f32> = (0..512)
                .flat_map(|i| {
                    let t = (block * 512 + i) as f32 / 48_000.0;
                    let v = 0.1 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin();
                    [v, v]
                })
                .collect();
            eq.process(&control, &mut buf);
            if block > 30 {
                peak = buf.iter().fold(peak, |m, v| m.max(v.abs()));
            }
        }
        let db = 20.0 * (peak / 0.1).log10();
        assert!((db - 6.0).abs() < 0.3, "got {db}");
    }

    #[test]
    fn disabled_equalizer_leaves_sound_alone() {
        let control = EqControl::default();
        let mut eq = Equalizer::new(48_000, 2);
        let mut buf = vec![0.25f32; 256];
        eq.process(&control, &mut buf);
        assert!(buf.iter().all(|v| *v == 0.25));
    }
}
