// covers by url and size, asked for once, turned into gpu textures as they land, let go when nothing has drawn them for a while

use crate::backend::{Backend, Pixels};
use crate::gfx::{Color, Gpu, ImageId, Renderer};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

// covers come in sizes rounded up to this, so a window that changes scale a pixel doesn't fetch everything again
const PIXEL_STEP: f32 = 32.0;

// a cover nobody drew for this long goes back to the gpu, measured in real time so idle views still free textures
const IDLE_AGE: Duration = Duration::from_secs(30);
const LOADING_TTL: Duration = Duration::from_secs(45);
const FAILED_TTL: Duration = Duration::from_secs(60);
const SWEEP_EVERY: Duration = Duration::from_secs(2);
const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_IMAGE_DIM: u32 = 2048;
const MAX_META_ENTRIES: usize = 512;

// the phone's player backdrop, the cover squeezed to 48 pixels and softened a little before it's warped over the screen
const SOFT_PX: u32 = 48;
const SOFT_BLUR: f32 = 2.5;

// the hero's blurred copy, small and blurred once on the cpu, then stretched and faded over the sharp cover instead of blurring it live every frame
#[allow(dead_code)]
const HAZE_W: u32 = 192;
#[allow(dead_code)]
const HAZE_H: u32 = 108;
const HAZE_BLUR: f32 = 3.0;

// the theme colour comes from the cover's bottom, the part that meets the page (CoverThemeColor.kt samples from 62% down)
const THEME_FROM: f32 = 0.62;

// a video's hqdefault still is this wide, and covers drawn wider fetch its maxresdefault instead
const YTIMG_SMALL: u32 = 480;

// how white the cover is under the title (AmbientColors.kt), the share of its bottom 40% at or past this brightness, from 35% (none) to 75% (full)
const GLARE_LUMA: u32 = 194;
const GLARE_FROM: f32 = 0.35;
const GLARE_TO: f32 = 0.75;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CacheKey {
    pw: u32,
    ph: u32,
    kind: Copy,
    url_hash: u64,
}

// a cover as drawn, a fit transparent graphic like an artist wordmark, the 48 pixel soft one, or the small blurred hero haze
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Copy {
    Sharp,
    Fit,
    Soft,
    Haze,
}

impl Copy {
    fn tag(self) -> &'static str {
        match self {
            Copy::Sharp => "",
            Copy::Fit => "f",
            Copy::Soft => "s",
            Copy::Haze => "h",
        }
    }

    fn blur(self) -> f32 {
        match self {
            Copy::Sharp | Copy::Fit => 0.0,
            Copy::Soft => SOFT_BLUR,
            Copy::Haze => HAZE_BLUR,
        }
    }

    fn fit(self) -> bool {
        matches!(self, Copy::Fit)
    }
}

fn url_hash(url: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let bytes = url.as_bytes();
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        h = (h ^ u64::from_ne_bytes(chunk.try_into().unwrap())).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    for &b in chunks.remainder() {
        h = (h ^ b as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    h ^ (h >> 32)
}

fn cache_key(pw: u32, ph: u32, kind: Copy, url: &str) -> CacheKey {
    CacheKey { pw, ph, kind, url_hash: url_hash(url) }
}

enum Slot {
    Loading { at: Instant },
    Ready { id: ImageId, width: u32, height: u32, bytes: usize, used: Instant },
    Failed { at: Instant },
}

#[derive(Default)]
pub struct Images {
    slots: HashMap<CacheKey, Slot>,
    // each cover's 4 by 4 grid of colours, for the ambient backdrop, by url whatever size it was fetched at
    grids: HashMap<u64, Vec<f32>>,
    // each cover's theme colour for pages built around it, worked out from the first square copy that lands
    themes: HashMap<u64, Color>,
    // how white each cover's bottom is, 0 to 1, so text over it can be given more shade
    glares: HashMap<u64, f32>,
    ready_bytes: usize,
    last_sweep: Option<Instant>,
}

impl Images {
    // the texture for url drawn at w by h scene units, or none while it's on its way (or couldn't be had)
    pub fn get(&mut self, backend: &Backend, url: &str, w: f32, h: f32, scale: f32) -> Option<ImageId> {
        if url.is_empty() {
            return None;
        }
        let px = |v: f32| ((v * scale / PIXEL_STEP).ceil() * PIXEL_STEP) as u32;
        let (mut pw, mut ph) = (px(w).max(1), px(h).max(1));
        let max_dim = pw.max(ph);
        if max_dim > MAX_IMAGE_DIM {
            pw = ((pw as u64 * MAX_IMAGE_DIM as u64) / max_dim as u64).max(1) as u32;
            ph = ((ph as u64 * MAX_IMAGE_DIM as u64) / max_dim as u64).max(1) as u32;
        }
        self.lookup(backend, url, pw, ph, Copy::Sharp).map(|(id, _, _)| id)
    }

    // aspect preserving transparent graphic such as an apple music artist wordmark, never cropped, returning its texture and true aspect ratio
    pub fn get_fit(&mut self, backend: &Backend, url: &str, max_w: f32, max_h: f32, scale: f32) -> Option<(ImageId, f32)> {
        if url.is_empty() {
            return None;
        }
        let pw = (max_w * scale).round().max(1.0) as u32;
        let ph = (max_h * scale).round().max(1.0) as u32;
        self.lookup(backend, url, pw, ph, Copy::Fit).map(|(id, w, h)| (id, w as f32 / h.max(1) as f32))
    }

    // the cover at 48 pixels and softened, for backdrops that stretch it over the whole screen
    pub fn soft(&mut self, backend: &Backend, url: &str) -> Option<ImageId> {
        if url.is_empty() {
            return None;
        }
        self.lookup(backend, url, SOFT_PX, SOFT_PX, Copy::Soft).map(|(id, _, _)| id)
    }

    // the cover small and blurred at 16 by 9, for the hero to fade over itself where it softens
    #[allow(dead_code)]
    pub fn haze(&mut self, backend: &Backend, url: &str) -> Option<ImageId> {
        if url.is_empty() {
            return None;
        }
        self.lookup(backend, url, HAZE_W, HAZE_H, Copy::Haze).map(|(id, _, _)| id)
    }

    fn lookup(&mut self, backend: &Backend, url: &str, pw: u32, ph: u32, kind: Copy) -> Option<(ImageId, u32, u32)> {
        let key = cache_key(pw, ph, kind, url);
        match self.slots.get_mut(&key) {
            Some(Slot::Ready { id, width, height, used, .. }) => {
                *used = Instant::now();
                Some((*id, *width, *height))
            }
            Some(_) => None,
            None => {
                self.slots.insert(key, Slot::Loading { at: Instant::now() });
                let fetch_url = if kind.fit() { url.to_string() } else { sized_cover(url, pw.max(ph).max(96)) };
                backend.image(format!("{}{pw}x{ph} {url}", kind.tag()), fetch_url, pw, ph, kind.blur(), kind.fit());
                None
            }
        }
    }

    pub fn grid(&self, url: &str) -> Option<&[f32]> {
        let key = cache_key(0, 0, Copy::Sharp, url).url_hash;
        self.grids.get(&key).map(Vec::as_slice)
    }

    // the cover's theme colour once a square copy of it has been seen
    pub fn theme(&self, url: &str) -> Option<Color> {
        self.themes.get(&cache_key(0, 0, Copy::Sharp, url).url_hash).copied()
    }

    // 0 until a sharp copy of the cover has landed, then how white its bottom is
    pub fn glare(&self, url: &str) -> f32 {
        self.glares.get(&cache_key(0, 0, Copy::Sharp, url).url_hash).copied().unwrap_or(0.0)
    }

    pub fn loading(&self) -> usize {
        self.slots.values().filter(|s| matches!(s, Slot::Loading { .. })).count()
    }

    pub fn has_ready(&self) -> bool {
        self.ready_bytes > 0
    }

    pub fn accept(&mut self, gpu: &Gpu, renderer: &mut Renderer, key: String, pixels: Option<Pixels>) {
        let Some((dims, url)) = key.split_once(' ') else { return };
        let (kind, dims) = match (dims.strip_prefix('s'), dims.strip_prefix('h'), dims.strip_prefix('f')) {
            (Some(rest), _, _) => (Copy::Soft, rest),
            (_, Some(rest), _) => (Copy::Haze, rest),
            (_, _, Some(rest)) => (Copy::Fit, rest),
            _ => (Copy::Sharp, dims),
        };
        let Some((w, h)) = dims.split_once('x') else { return };
        let (Ok(pw), Ok(ph)) = (w.parse::<u32>(), h.parse::<u32>()) else { return };
        let cache = cache_key(pw, ph, kind, url);
        let now = Instant::now();
        let slot = match pixels {
            Some(p) => {
                if self.grids.len() >= MAX_META_ENTRIES || self.themes.len() >= MAX_META_ENTRIES || self.glares.len() >= MAX_META_ENTRIES {
                    self.prune_meta();
                }
                if !p.grid.is_empty() {
                    self.grids.entry(cache.url_hash).or_insert(p.grid);
                }
                if let Some(g) = p.glare {
                    self.glares.entry(cache.url_hash).or_insert(g);
                }
                if let Some([r, g, b]) = p.theme {
                    self.themes.entry(cache.url_hash).or_insert_with(|| Color::rgba(r, g, b, 1.0));
                }
                let bytes = (p.width as usize).saturating_mul(p.height as usize).saturating_mul(4);
                self.ready_bytes = self.ready_bytes.saturating_add(bytes);
                Slot::Ready { id: renderer.upload_image_premul(gpu, p.width, p.height, &p.rgba), width: p.width, height: p.height, bytes, used: now }
            }
            None => Slot::Failed { at: now },
        };
        if let Some(Slot::Ready { id, bytes, .. }) = self.slots.insert(cache, slot) {
            self.ready_bytes = self.ready_bytes.saturating_sub(bytes);
            renderer.remove_image(id);
        }
    }

    pub fn end_frame(&mut self, renderer: &mut Renderer) {
        let _ = self.sweep(renderer);
    }

    // sweeps old cover textures on timers as well as after frames so idle views release vram
    pub fn sweep(&mut self, renderer: &mut Renderer) -> bool {
        let now = Instant::now();
        if self.last_sweep.is_some_and(|at| now.saturating_duration_since(at) < SWEEP_EVERY) {
            return false;
        }
        self.last_sweep = Some(now);
        let before = self.ready_bytes;
        let ready_bytes = &mut self.ready_bytes;
        self.slots.retain(|_, slot| match slot {
            Slot::Ready { id, bytes, used, .. } if now.saturating_duration_since(*used) >= IDLE_AGE => {
                *ready_bytes = ready_bytes.saturating_sub(*bytes);
                renderer.remove_image(*id);
                false
            }
            Slot::Loading { at } if now.saturating_duration_since(*at) >= LOADING_TTL => false,
            Slot::Failed { at } if now.saturating_duration_since(*at) >= FAILED_TTL => false,
            _ => true,
        });
        // when decoded covers exceed the vram budget, drop the oldest offscreen ones first without touching visible ones
        if self.ready_bytes > MAX_IMAGE_BYTES {
            let mut stale: Vec<(Instant, CacheKey)> = self
                .slots
                .iter()
                .filter_map(|(k, s)| match s {
                    Slot::Ready { used, .. } if now.saturating_duration_since(*used) >= SWEEP_EVERY => Some((*used, *k)),
                    _ => None,
                })
                .collect();
            stale.sort_by_key(|(used, _)| *used);
            for (_, key) in stale {
                if self.ready_bytes <= MAX_IMAGE_BYTES {
                    break;
                }
                if let Some(Slot::Ready { id, bytes, .. }) = self.slots.remove(&key) {
                    self.ready_bytes = self.ready_bytes.saturating_sub(bytes);
                    renderer.remove_image(id);
                }
            }
        }
        self.ready_bytes != before
    }

    // drops offscreen cover textures while unfocused while keeping what is still visible on screen
    pub fn trim_offscreen(&mut self, renderer: &mut Renderer, keep_recent: Duration) -> bool {
        let now = Instant::now();
        let before = self.ready_bytes;
        let ready_bytes = &mut self.ready_bytes;
        self.slots.retain(|_, slot| match slot {
            Slot::Ready { id, bytes, used, .. } if now.saturating_duration_since(*used) >= keep_recent => {
                *ready_bytes = ready_bytes.saturating_sub(*bytes);
                renderer.remove_image(*id);
                false
            }
            Slot::Loading { at } if now.saturating_duration_since(*at) >= LOADING_TTL => false,
            Slot::Failed { .. } => false,
            _ => true,
        });
        self.ready_bytes != before
    }

    // drops every cached cover texture while hidden so gpu memory goes down to near zero
    pub fn trim_background(&mut self, renderer: &mut Renderer) {
        for (_, slot) in self.slots.drain() {
            if let Slot::Ready { id, .. } = slot {
                renderer.remove_image(id);
            }
        }
        self.slots.shrink_to_fit();
        self.ready_bytes = 0;
        self.last_sweep = None;
    }

    // keeps colour metadata bounded while retaining every cover still present in the texture cache
    fn prune_meta(&mut self) {
        let live: HashSet<u64> = self.slots.keys().map(|k| k.url_hash).collect();
        if self.grids.len() >= MAX_META_ENTRIES {
            self.grids.retain(|h, _| live.contains(h));
            if self.grids.len() >= MAX_META_ENTRIES {
                self.grids.clear();
            }
        }
        if self.themes.len() >= MAX_META_ENTRIES {
            self.themes.retain(|h, _| live.contains(h));
            if self.themes.len() >= MAX_META_ENTRIES {
                self.themes.clear();
            }
        }
        if self.glares.len() >= MAX_META_ENTRIES {
            self.glares.retain(|h, _| live.contains(h));
            if self.glares.len() >= MAX_META_ENTRIES {
                self.glares.clear();
            }
        }
    }
}

// youtube's covers come at any size you ask for, the same picture scaled on their side and sent as jpeg
fn sized_cover(url: &str, px: u32) -> String {
    if url.contains("googleusercontent.com") || url.contains("ggpht.com") {
        if let Some(cut) = url.rfind('=') {
            return format!("{}=w{px}-h{px}-l90-rj", &url[..cut]);
        }
    }
    // a video's still only comes in fixed sizes, so anything drawn wider than the 480 pixel one asks for the 1280 one, like the phone does
    if url.contains("i.ytimg.com/vi/") && px > YTIMG_SMALL {
        if let Some(cut) = url.rfind('/') {
            return format!("{}/maxresdefault.jpg", &url[..cut]);
        }
    }
    url.to_string()
}

// the ambient shader's 4 by 4 grid, each cell of the cover averaged and a little darker so white text stays readable
pub(crate) fn compute_grid(width: u32, height: u32, rgba: &[u8]) -> Vec<f32> {
    let mut grid = Vec::with_capacity(64);
    // stride large covers so hero-sized 1280x720 images don't scan a million pixels for 16 coarse averages
    let step = (width.max(height) / 128).max(1);
    for row in 0..4 {
        for col in 0..4 {
            let (x0, x1) = (col * width / 4, ((col + 1) * width / 4).max(col * width / 4 + 1));
            let (y0, y1) = (row * height / 4, ((row + 1) * height / 4).max(row * height / 4 + 1));
            let mut sum = [0u64; 3];
            let mut count = 0u64;
            let mut y = y0;
            while y < y1.min(height) {
                let mut x = x0;
                while x < x1.min(width) {
                    let i = ((y * width + x) * 4) as usize;
                    sum[0] += rgba[i] as u64;
                    sum[1] += rgba[i + 1] as u64;
                    sum[2] += rgba[i + 2] as u64;
                    count += 1;
                    x += step;
                }
                y += step;
            }
            let n = count.max(1) as f32 * 255.0;
            grid.extend_from_slice(&[sum[0] as f32 / n * 0.8, sum[1] as f32 / n * 0.8, sum[2] as f32 / n * 0.8, 1.0]);
        }
    }
    grid
}

// the colour most of the cover's bottom is made of, pushed dark (CoverThemeColor.kt), a coarse 512 slot array keeps hashmaps out of it
pub(crate) fn compute_theme_rgb(width: u32, height: u32, rgba: &[u8]) -> [f32; 3] {
    let mut buckets = [(0u32, [0u32; 3]); 512];
    let top = (height as f32 * THEME_FROM) as u32;
    let step = (width.max(height) / 160).max(1);
    let mut y = top;
    while y < height {
        let mut x = 0;
        while x < width {
            let i = ((y * width + x) * 4) as usize;
            let (r, g, b) = (rgba[i], rgba[i + 1], rgba[i + 2]);
            let bucket = (((r as usize >> 5) << 6) | ((g as usize >> 5) << 3) | (b as usize >> 5)) & 511;
            let entry = &mut buckets[bucket];
            entry.0 += 1;
            entry.1[0] += r as u32;
            entry.1[1] += g as u32;
            entry.1[2] += b as u32;
            x += step;
        }
        y += step;
    }
    let Some((count, sum)) = buckets.iter().filter(|(n, _)| *n > 0).max_by_key(|(n, _)| *n) else {
        let fallback = Color::hex(0x1d1d20);
        return [fallback.r, fallback.g, fallback.b];
    };
    let n = (*count).max(1) as f32 * 255.0;
    let c = darken(sum[0] as f32 / n, sum[1] as f32 / n, sum[2] as f32 / n);
    [c.r, c.g, c.b]
}

// the share of near-white pixels rather than the average, so white snow beside a black coat still counts as glaring
pub(crate) fn compute_glare(width: u32, height: u32, rgba: &[u8]) -> f32 {
    let top = height * 6 / 10;
    let step = (width.max(height) / 160).max(1);
    let (mut bright, mut n) = (0u32, 0u32);
    let mut y = top;
    while y < height {
        let mut x = 0;
        while x < width {
            let i = ((y * width + x) * 4) as usize;
            let luma = (54 * rgba[i] as u32 + 183 * rgba[i + 1] as u32 + 19 * rgba[i + 2] as u32) >> 8;
            bright += (luma >= GLARE_LUMA) as u32;
            n += 1;
            x += step;
        }
        y += step;
    }
    if n == 0 {
        return 0.0;
    }
    ((bright as f32 / n as f32 - GLARE_FROM) / (GLARE_TO - GLARE_FROM)).clamp(0.0, 1.0)
}

// keeps the hue, caps the lightness so white text always reads, and never lets it fall to flat black
fn darken(r: f32, g: f32, b: f32) -> Color {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) * 0.5;
    let d = max - min;
    let s = if d < 1e-5 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    let h = if d < 1e-5 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } * 60.0;
    let (s, l) = ((s * 0.9).min(0.62), (l * 0.5).clamp(0.09, 0.3));
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = match h as u32 / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c * 0.5;
    Color::rgba(r1 + m, g1 + m, b1 + m, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_are_asked_for_at_the_size_they_draw() {
        let url = "https://lh3.googleusercontent.com/abc=w60-h60-l90-rj";
        assert_eq!(sized_cover(url, 320), "https://lh3.googleusercontent.com/abc=w320-h320-l90-rj");
        assert_eq!(sized_cover("https://i.ytimg.com/vi/x/hq720.jpg", 320), "https://i.ytimg.com/vi/x/hq720.jpg");
        assert_eq!(sized_cover("https://i.ytimg.com/vi/x/hqdefault.jpg?sqp=abc", 1200), "https://i.ytimg.com/vi/x/maxresdefault.jpg");
    }

    #[test]
    fn only_a_white_bottom_glares() {
        let half = |bottom: [u8; 4]| {
            let mut rgba = Vec::new();
            for y in 0..10 {
                for _ in 0..10 {
                    rgba.extend_from_slice(if y < 6 { &[0, 0, 0, 255] } else { &bottom });
                }
            }
            compute_glare(10, 10, &rgba)
        };
        assert_eq!(half([250, 250, 250, 255]), 1.0);
        assert_eq!(half([90, 90, 90, 255]), 0.0);
    }

    #[test]
    fn theme_comes_from_the_bottom_and_stays_dark() {
        // white on top and a bright red bottom give a dark red theme that white text reads on
        let mut rgba = Vec::new();
        for y in 0..10 {
            for _ in 0..10 {
                rgba.extend_from_slice(if y < 6 { &[255, 255, 255, 255] } else { &[230, 30, 30, 255] });
            }
        }
        let rgb = compute_theme_rgb(10, 10, &rgba);
        let c = Color::rgba(rgb[0], rgb[1], rgb[2], 1.0);
        assert!(c.r > c.g * 2.0 && c.r > c.b * 2.0, "{c:?}");
        assert!((c.r.max(c.g).max(c.b) + c.r.min(c.g).min(c.b)) * 0.5 <= 0.31, "{c:?}");
    }

    #[test]
    fn a_flat_cover_makes_a_flat_grid() {
        let rgba = [255u8, 0, 0, 255].repeat(64);
        let g = compute_grid(8, 8, &rgba);
        assert_eq!(g.len(), 64);
        assert!((g[0] - 0.8).abs() < 1e-4 && g[1] == 0.0);
    }
}
