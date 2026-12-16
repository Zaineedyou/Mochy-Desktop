// follows the song for discord and the scrobble sites, now playing once it starts, a scrobble once enough was heard, and discord's status kept in step

use super::settings_prefs::{pref_bool, pref_f32, pref_str};
use crate::backend::Backend;
use mochy_core::integrations::discord::{fill, line, Activity};
use mochy_core::integrations::scrobble::{Accounts, Listen, LASTFM_KEY, LASTFM_SECRET};
use mochy_core::library::AppSettings;
use mochy_core::youtube::models::SongItem;
use std::time::{SystemTime, UNIX_EPOCH};

// last.fm's own rule, a song must be longer than 30 seconds and counts once half of it (or four minutes) was heard
const SHORTEST: f64 = 30.0;
const LONGEST_WAIT: f64 = 240.0;

// discord is told at most this often, plus on every song, pause or seek
const PRESENCE_EVERY: f32 = 15.0;

// seconds heard between saves of the song playing now
const CHECKPOINT_EVERY: f64 = 30.0;

pub(crate) const GITHUB_URL: &str = "https://github.com/ryukeicii/Mochy-Desktop";

#[derive(Default)]
pub(crate) struct Integrations {
    song_id: Option<String>,
    // the song being listened to, kept so its real listening time can be saved when it ends
    song: Option<SongItem>,
    listened: f64,
    last_tick: f32,
    started_unix: i64,
    // the same start in milliseconds, which the play counted here and the listen sent to paired devices both carry
    started_ms: i64,
    // how much had been heard when the listen was last written down
    checkpointed: f64,
    now_sent: bool,
    scrobbled: bool,
    // what discord was last told, and when, so it's only told again when something changed
    presence: Option<(String, bool, i64)>,
    presence_at: f32,
    pub last_error: Option<String>,
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn unix_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl Integrations {
    // the song that just ended, when it was started and how long it was really heard
    pub fn take_listen(&mut self) -> Option<(SongItem, i64, i64)> {
        let song = self.song.take()?;
        Some((song, self.started_ms, (self.listened * 1000.0) as i64))
    }

    pub fn started_ms(&self) -> i64 {
        self.started_ms
    }

    pub fn song_started(&mut self, song: &SongItem, now: f32) {
        self.song_id = Some(song.id.clone());
        self.song = Some(song.clone());
        self.listened = 0.0;
        self.last_tick = now;
        self.started_ms = unix_ms();
        self.started_unix = self.started_ms / 1000;
        self.checkpointed = 0.0;
        self.now_sent = false;
        self.scrobbled = false;
        self.presence = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tick(&mut self, backend: &Backend, settings: &AppSettings, song: Option<&SongItem>, position: f64, duration: f64, playing: bool, now: f32, quality: &str) {
        let dt = (now - self.last_tick).clamp(0.0, 1.0) as f64;
        self.last_tick = now;
        if playing {
            self.listened += dt;
        }
        // written down every half a minute heard, so closing the app mid song still counts it next time
        if self.listened - self.checkpointed >= CHECKPOINT_EVERY {
            if let Some(song) = &self.song {
                self.checkpointed = self.listened;
                backend.checkpoint_listen(song.clone(), self.started_ms, (self.listened * 1000.0) as i64);
            }
        }
        if let Some(song) = song.filter(|s| self.song_id.as_deref() == Some(s.id.as_str())) {
            self.scrobble(backend, settings, song, position, duration, playing);
        }
        self.presence(backend, settings, song, position, duration, playing, now, quality);
    }

    fn scrobble(&mut self, backend: &Backend, settings: &AppSettings, song: &SongItem, position: f64, duration: f64, playing: bool) {
        let accounts = accounts(settings);
        if !scrobbling_on(settings) || (!accounts.lastfm_ready() && !accounts.listenbrainz_ready()) {
            return;
        }
        let length = if duration > 0.0 { duration } else { song.duration.unwrap_or(0) as f64 };
        if playing && !self.now_sent && position > 1.0 {
            self.now_sent = true;
            backend.now_playing(accounts.clone(), listen(song, length, self.started_unix));
        }
        let share = pref_f32(settings, &["integrations", "scrobbleAt"], 0.5).clamp(0.3, 1.0) as f64;
        let needed = (length * share).min(LONGEST_WAIT);
        if !self.scrobbled && length > SHORTEST && self.listened >= needed {
            self.scrobbled = true;
            backend.scrobble(accounts, listen(song, length, self.started_unix));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn presence(&mut self, backend: &Backend, settings: &AppSettings, song: Option<&SongItem>, position: f64, duration: f64, playing: bool, now: f32, quality: &str) {
        let on = pref_bool(settings, &["integrations", "discord", "enabled"], true);
        let clear_on_pause = pref_bool(settings, &["integrations", "discord", "clearOnPause"], false);
        let every = pref_f32(settings, &["integrations", "discord", "refreshSeconds"], 3.0).clamp(1.0, 10.0);
        let wanted = song.filter(|_| on && (playing || !clear_on_pause));
        let Some(song) = wanted else {
            if self.presence.take().is_some() || now - self.presence_at > every * 4.0 {
                self.presence_at = now;
                backend.presence(None);
            }
            return;
        };
        let start = unix_now() - position as i64;
        // a seek moves the start by more than a couple of seconds, the playhead's own drift doesn't count
        let same = self.presence.as_ref().is_some_and(|(id, was_playing, at)| *id == song.id && *was_playing == playing && (at - start).abs() <= 2);
        if same && now - self.presence_at < every {
            return;
        }
        self.presence = Some((song.id.clone(), playing, start));
        self.presence_at = now;
        let client = pref_str(settings, &["integrations", "discord", "clientId"], "").trim().to_string();
        if !client.is_empty() {
            backend.discord_client(client);
        }
        backend.presence(Some(activity(settings, song, position, duration, playing, quality)));
    }
}

const LOGO_URL: &str = "https://raw.githubusercontent.com/realidkroo/Mochy-Music/main/assets/discord/v1/mochy.png";
const STATUS_BASE: &str = "https://raw.githubusercontent.com/realidkroo/Mochy-Music/main/assets/discord/v1";

// the playback badge the android app shows in the small slot: 21 frames round the ring by song progress, fetched from the same repo assets
fn status_image(playing: bool, step: i32) -> String {
    format!("{STATUS_BASE}/status_{}_{step:02}.png", if playing { "playing" } else { "paused" })
}

// the quality line from what the decoder actually opened: codec and rate, each part dropped when unknown
pub(crate) fn stream_quality(meta: &crate::audio::DecodedMeta) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(codec) = meta.codec.as_deref().filter(|c| !c.is_empty()) {
        parts.push(codec.to_string());
    }
    if let Some(rate) = meta.sample_rate.filter(|r| *r > 0) {
        let khz = rate as f64 / 1000.0;
        parts.push(if khz.fract() == 0.0 { format!("{} kHz", khz as u32) } else { format!("{khz:.1} kHz") });
    }
    parts.join(" · ")
}

// what {quality} stands for when the decoder has not said yet: a local file's format, a paired device, or nothing known for a stream
fn quality_of(song: &SongItem) -> String {
    match song.source.as_deref() {
        None => String::new(),
        Some(s) if s.starts_with("link:") => "Link".into(),
        Some(s) => std::path::Path::new(s).extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_uppercase()).unwrap_or_default(),
    }
}

fn escape_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// the page a button opens for a song: the song itself where mochy knows it, a search otherwise (the android app's targets, by their enum names)
fn button_link(target: &str, song: &SongItem) -> Option<String> {
    let is_yt = song.source.is_none();
    let query = escape_query(format!("{} {}", song.title, song.artist_names()).trim());
    Some(match target {
        "YOUTUBE_MUSIC" => {
            if is_yt {
                format!("https://music.youtube.com/watch?v={}", song.id)
            } else {
                format!("https://music.youtube.com/search?q={query}")
            }
        }
        "SPOTIFY" => format!("https://open.spotify.com/search/{query}"),
        "APPLE_MUSIC" => format!("https://music.apple.com/search?term={query}"),
        "TIDAL" => format!("https://listen.tidal.com/search?q={query}"),
        "MOCHY" => GITHUB_URL.to_string(),
        _ => return None,
    })
}

// one profile button: its label line (empty hides it) and where it opens, with the android defaults
fn discord_button(settings: &AppSettings, slot: u32, song: &SongItem, artist: &str, album: &str, quality: &str, status: &str) -> Option<(String, String)> {
    let (def_text, def_target) = if slot == 1 { ("Listen on YouTube Music", "YOUTUBE_MUSIC") } else { ("Get Mochy", "MOCHY") };
    let target = pref_str(settings, &["integrations", "discord", &format!("button{slot}Target")], def_target).to_string();
    let url = button_link(&target, song)?;
    let own = pref_str(settings, &["integrations", "discord", &format!("button{slot}Text")], def_text);
    let label = line(&fill(own, &song.title, artist, album, quality, status), 32)?;
    Some((label, url))
}

// a web picture as discord fetches it; anything else (a local file) cannot be fetched from here
fn still(url: Option<&str>) -> Option<String> {
    url.filter(|u| u.starts_with("https://") || u.starts_with("http://")).map(|u| u.to_string())
}

// what the big picture shows, the android pick() with its fallbacks: artwork, logo, or the custom URL; artist pictures, the spinning gif and the canvas gif have no upload path on the desktop ipc, so they show their still fallback exactly as the android app does until its gif is ready
fn pick_large(settings: &AppSettings, song: &SongItem) -> Option<String> {
    let artwork = still(Some(song.thumbnail.trim()));
    match pref_str(settings, &["integrations", "discord", "largeImage"], "ARTWORK") {
        "OFF" => None,
        "APP_LOGO" => Some(LOGO_URL.to_string()),
        "CUSTOM" => still(Some(pref_str(settings, &["integrations", "discord", "largeCustomImage"], ""))).or_else(|| Some(LOGO_URL.to_string())),
        _ => artwork.or_else(|| Some(LOGO_URL.to_string())),
    }
}

// what the small picture shows: by default the playback badge whose ring step follows the song's progress, round(20 * progress)
fn pick_small(settings: &AppSettings, song: &SongItem, playing: bool, position: f64, duration: f64) -> Option<String> {
    let artwork = still(Some(song.thumbnail.trim()));
    match pref_str(settings, &["integrations", "discord", "smallImage"], "PLAYBACK_STATUS") {
        "OFF" => None,
        "APP_LOGO" => Some(LOGO_URL.to_string()),
        "CUSTOM" => still(Some(pref_str(settings, &["integrations", "discord", "smallCustomImage"], ""))),
        "ARTWORK" | "ARTIST" | "SPINNING_ARTWORK" | "SPINNING_ARTIST" | "SPOTIFY_CANVAS" | "APPLE_COVER" | "CANVAS_OR_APPLE" => artwork,
        _ => {
            let step = if duration > 0.0 { ((position / duration) * 20.0).round().clamp(0.0, 20.0) as i32 } else { 0 };
            Some(status_image(playing, step))
        }
    }
}

// discord's status for a song, the same one the settings page previews
pub(crate) fn activity(settings: &AppSettings, song: &SongItem, position: f64, duration: f64, playing: bool, quality_override: &str) -> Activity {
    let artist = song.artist_names();
    let album = song.album.as_ref().map(|a| a.name.clone()).unwrap_or_default();
    let quality = if quality_override.is_empty() { quality_of(song) } else { quality_override.to_string() };
    // bitchord's {status} word: Paused while paused, Playing otherwise
    let status_word = if playing { "Playing" } else { "Paused" };
    let text = |key: &str, default: &str, max: usize| line(&fill(pref_str(settings, &["integrations", "discord", key], default), &song.title, &artist, &album, &quality, status_word), max);
    let listening = pref_str(settings, &["integrations", "discord", "kind"], "listening") != "playing";
    let length = if duration > 0.0 { duration } else { song.duration.unwrap_or(0) as f64 };
    let (start_ms, end_ms) = if playing && length > 0.0 {
        let start = unix_ms() - (position * 1000.0) as i64;
        (Some(start), listening.then_some(start + (length * 1000.0) as i64))
    } else {
        (None, None)
    };
    let mut buttons = Vec::new();
    if pref_bool(settings, &["integrations", "discord", "buttons"], true) {
        for slot in 1..=2 {
            if let Some(b) = discord_button(settings, slot, song, &artist, &album, &quality, status_word) {
                buttons.push(b);
            }
        }
    }
    // bitchord's defaults, still templates the user can edit: paused replaces the artist line, the quality annotation owns the cover hover with the album behind it, and an empty name falls back to the app name
    let state_line = if !playing && pref_str(settings, &["integrations", "discord", "state"], "{artist}") == "{artist}" {
        Some("Paused".to_string())
    } else {
        text("state", "{artist}", 128)
    };
    let large_text = text("largeText", "{quality}", 128).or_else(|| line(&album, 128));
    Activity {
        kind: if listening { 2 } else { 0 },
        status_display: pref_f32(settings, &["integrations", "discord", "statusDisplay"], 2.0).round().clamp(0.0, 2.0) as u8,
        name: text("name", "", 128).or_else(|| Some("Mochy".to_string())),
        details: text("details", "{name}", 128),
        state: state_line,
        details_url: song.source.is_none().then(|| format!("https://music.youtube.com/watch?v={}", song.id)),
        large_image: pick_large(settings, song),
        large_text,
        small_image: pick_small(settings, song, playing, position, length),
        small_text: text("smallText", "{status} · {quality}", 128),
        start_ms,
        end_ms,
        buttons,
    }
}

pub(crate) fn scrobbling_on(settings: &AppSettings) -> bool {
    pref_bool(settings, &["integrations", "scrobble"], true)
}

// the accounts as settings keep them, with the build's own last.fm key when nobody added one
pub(crate) fn accounts(settings: &AppSettings) -> Accounts {
    let own = |k: &str| pref_str(settings, &["integrations", "lastfm", k], "").trim().to_string();
    let key = Some(own("key")).filter(|k| !k.is_empty()).or_else(|| LASTFM_KEY.map(str::to_string)).unwrap_or_default();
    let secret = Some(own("secret")).filter(|k| !k.is_empty()).or_else(|| LASTFM_SECRET.map(str::to_string)).unwrap_or_default();
    Accounts {
        lastfm_key: key,
        lastfm_secret: secret,
        lastfm_session: own("session"),
        listenbrainz_token: pref_str(settings, &["integrations", "listenbrainz", "token"], "").trim().to_string(),
    }
}

fn listen(song: &SongItem, length: f64, started: i64) -> Listen {
    Listen {
        title: song.title.clone(),
        artist: song.artists.first().map(|a| a.name.clone()).unwrap_or_else(|| song.artist_names()),
        album: song.album.as_ref().map(|a| a.name.clone()),
        duration_secs: (length > 0.0).then_some(length as i64),
        started_at: started,
        video_id: (song.source.is_none()).then(|| song.id.clone()),
    }
}
