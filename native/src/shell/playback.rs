// what's playing and what's next, picking a song, youtube's radio behind it, endless autoplay, the next song fetched early for gapless and crossfade, and what to do when a song won't play

use super::alert::{Alert, AlertAction};
use super::settings_prefs::{animated_covers_enabled, autoplay_enabled, canvas_high_quality, crossfade_secs, high_quality_stream, pref_bool, pref_f32, yt_video_enabled};
use super::{LyricsState, Shell};
use crate::backend::Playable;
use mochy_core::library::PlayerSession;
use mochy_core::link::RemoteView;
use mochy_core::youtube::models::{NextResult, SongItem, YTItem};
use std::collections::HashSet;

// pressing previous this far into a song starts it over instead of going back a song
const RESTART_AFTER: f64 = 3.0;

// the next song's stream is asked for this long before the current one ends (plus the crossfade)
const PREFETCH_LEAD: f64 = 30.0;

// autoplay keeps at least this many songs waiting after the one playing
const AUTOPLAY_AHEAD: usize = 3;

// autoplay gives up after this many answers in a row brought nothing new
const AUTOPLAY_MISSES: u8 = 3;

// songs that may fail one after another before playback stops instead of skipping on, the same limit as the phone
const FAILURES_BEFORE_STOP: u8 = 3;

// from this many failures in a row it's likely the speaker or the connection and not the songs, so both start fresh
const FAILURES_BEFORE_FRESH_START: u8 = 2;

// a song still waiting on its link gets at least this long, since the backend gives up by itself a little sooner and says why
const LINK_WAIT_SECS: f32 = 40.0;

// a song that played this far proves the speaker and the connection work again
const PLAYING_AGAIN_SECS: f64 = 2.0;

// how often the queue and the playhead are written down while a song plays, for "Save last state"
const SESSION_SAVE_SECS: f32 = 10.0;

// youtube's radio for a song, and where its next page starts
#[derive(Clone, Default)]
pub(crate) struct Radio {
    pub seed: String,
    pub continuation: Option<String>,
}

// what autoplay and the stream requests are waiting on
#[derive(Default)]
pub(crate) struct PlayQueue {
    // song ids whose stream was asked for, the one to play now and the one fetched early to follow it
    pub want_now: Option<String>,
    pub want_next: Option<String>,
    // the song the player has been handed to follow on by itself
    pub queued_id: Option<String>,
    pub radio: Option<Radio>,
    pub more_pending: bool,
    // the queue ran out while more were on their way, so the first new one plays as soon as it lands
    pub resume_on_more: bool,
    pub misses: u8,
    // where the playhead last moved and when, to notice a song that silently stopped
    pub stall: Option<(f64, f32)>,
    // songs that failed one after another, back to zero once one really plays
    pub failures: u8,
    // the song restored from last time and the second to start it from once its stream lands
    pub seek_on_load: Option<(String, f64)>,
    // what was last written down for "Save last state": song, index, queue length and paused, and when
    pub saved: Option<(String, usize, usize, bool)>,
    pub saved_at: f32,
}

impl Shell {
    // plays a song on its own (or sends it to the remote device when steering one), and youtube's radio fills the queue behind it once it arrives
    pub fn pick(&mut self, song: SongItem) {
        if let Some(name) = self.steering_remote_name() {
            self.backend.link_remote_play(vec![song], 0, 0.0, "replace", None);
            self.toast(format!("Playing on {name}."));
            return;
        }
        self.backend.next(&song.id);
        self.play.radio = Some(Radio { seed: song.id.clone(), continuation: None });
        self.play.more_pending = true;
        self.play.misses = 0;
        self.unshuffled = None;
        self.queue = vec![song];
        self.play_index(0);
    }

    // the first song on the home page for snapshots and checks that want something playing, false when the feed has none
    pub fn pick_first(&mut self) -> bool {
        let crate::pages::home::Feed::Ready(page) = &self.home.feed else { return false };
        let first = page.sections.iter().flat_map(|s| s.items.iter()).find_map(|i| match i {
            YTItem::Song(s) => Some(s.clone()),
            _ => None,
        });
        match first {
            Some(song) => {
                self.pick(song);
                true
            }
            None => false,
        }
    }

    // plays a whole list from one of its songs (or hands it to the remote device when steering one)
    pub(crate) fn play_list(&mut self, songs: Vec<SongItem>, index: usize) {
        if songs.is_empty() {
            return;
        }
        if let Some(name) = self.steering_remote_name() {
            let idx = index.min(songs.len() - 1);
            self.backend.link_remote_play(songs, idx, 0.0, "replace", None);
            self.toast(format!("Playing on {name}."));
            return;
        }
        self.play_list_local(songs, index);
    }

    // plays a list directly on this computer (used locally and when a paired phone steers this computer)
    pub(crate) fn play_list_local(&mut self, songs: Vec<SongItem>, index: usize) {
        if songs.is_empty() {
            return;
        }
        let keep_shuffle = pref_bool(&self.settings, &["playback", "persistentShuffle"], false);
        self.unshuffled = None;
        if !keep_shuffle {
            self.shuffle = false;
        }
        // a list carries its own order, and autoplay seeds a radio from its last song once it runs low
        self.play.radio = None;
        self.play.more_pending = false;
        self.play.misses = 0;
        self.queue = songs;
        self.play_index(index.min(self.queue.len() - 1));
        if keep_shuffle && self.shuffle {
            self.unshuffled = Some(self.queue.clone());
            self.shuffle_rest();
        }
    }

    // the song menu's play next puts the song right after the one playing, in the shuffled order and the original one alike
    pub(crate) fn play_next(&mut self, song: SongItem) {
        // the steered phone's queue is the one on screen, so the song goes there
        if self.steer.is_some() {
            return self.backend.link_remote_play(vec![song], 0, 0.0, "next", None);
        }
        let at = (self.index + 1).min(self.queue.len());
        self.queue.insert(at, song.clone());
        if let Some(original) = self.unshuffled.as_mut() {
            original.push(song);
        }
    }

    pub(crate) fn add_to_queue(&mut self, song: SongItem) {
        if self.steer.is_some() {
            return self.backend.link_remote_play(vec![song], 0, 0.0, "queue", None);
        }
        self.queue.push(song.clone());
        if let Some(original) = self.unshuffled.as_mut() {
            original.push(song);
        }
    }

    // moves a song that's still to come to another spot after the playing one, and turning shuffle off still brings back the order it had
    pub(crate) fn move_in_queue(&mut self, from: usize, to: usize) {
        // the phone has no way to be told a new order, so its queue stays as it is
        if self.steer.is_some() {
            return;
        }
        let after = self.index + 1;
        if from == to || from < after || to < after || from >= self.queue.len() || to >= self.queue.len() {
            return;
        }
        let song = self.queue.remove(from);
        self.queue.insert(to, song);
    }

    // forgets what already played, so the playing song sits at the top
    pub(crate) fn clear_history(&mut self) {
        if self.index == 0 || self.steer.is_some() {
            return;
        }
        let played: Vec<SongItem> = self.queue.drain(..self.index).collect();
        self.index = 0;
        if let Some(original) = self.unshuffled.as_mut() {
            for song in &played {
                if let Some(spot) = original.iter().position(|s| s.id == song.id) {
                    original.remove(spot);
                }
            }
        }
    }

    // takes a song out of what plays, the playing one stays put, and a song already fetched to fade in is dropped by prefetch_next on its own
    pub(crate) fn remove_from_queue(&mut self, at: usize) {
        if let Some(steer) = self.steer.as_ref() {
            if let Some(spot) = steer.spot(at) {
                self.backend.link_remote_queue("remove", spot);
            }
            return;
        }
        if at >= self.queue.len() || at == self.index {
            return;
        }
        let gone = self.queue.remove(at);
        if at < self.index {
            self.index -= 1;
        }
        if let Some(original) = self.unshuffled.as_mut() {
            if let Some(spot) = original.iter().position(|s| s.id == gone.id) {
                original.remove(spot);
            }
        }
    }

    // youtube's radio for the playing song takes over everything after it, and the song itself plays on undisturbed
    pub(crate) fn start_radio(&mut self) {
        let Some(song) = self.current.clone() else { return };
        if self.steer.is_some() {
            return self.pick(song);
        }
        self.backend.next(&song.id);
        self.play.radio = Some(Radio { seed: song.id.clone(), continuation: None });
        self.play.more_pending = true;
        self.play.misses = 0;
        self.unshuffled = None;
        self.queue = vec![song];
        self.index = 0;
    }

    // shuffles what's after the current song so it keeps playing, and turning it off puts the queue back in order
    pub(crate) fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        // the steered phone shuffles its own queue, and the button shows its answer
        if self.steer.is_some() {
            self.shuffle = on;
            return self.backend.link_remote_set("shuffle", serde_json::json!(on));
        }
        self.shuffle = on;
        if on {
            self.unshuffled = Some(self.queue.clone());
            self.shuffle_rest();
        } else if let Some(original) = self.unshuffled.take() {
            let playing = self.current.as_ref().map(|s| s.id.clone());
            self.index = original.iter().position(|s| Some(&s.id) == playing.as_ref()).unwrap_or(0);
            self.queue = original;
        }
    }

    // the one song over and over or not, here or on the steered phone
    pub(crate) fn toggle_repeat(&mut self) {
        self.repeat = !self.repeat;
        if self.steer.is_some() {
            return self.backend.link_remote_set("repeat", serde_json::json!(if self.repeat { 1 } else { 0 }));
        }
        self.push_player_mirror(true);
    }

    pub(super) fn shuffle_rest(&mut self) {
        if self.queue.len() <= self.index + 2 {
            return;
        }
        // a small xorshift seeded from the clock, nothing here needs better randomness than a shuffle button
        let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0x9e37_79b9, |d| d.as_nanos() as u64) | 1;
        let rest = &mut self.queue[self.index + 1..];
        for i in (1..rest.len()).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            rest.swap(i, (seed % (i as u64 + 1)) as usize);
        }
    }

    pub(crate) fn play_index(&mut self, index: usize) {
        self.start_index(index, false);
    }

    // fresh asks youtube for a new link instead of the one it gave last time, for a retry
    fn start_index(&mut self, index: usize, fresh: bool) {
        let Some(song) = self.queue.get(index).cloned() else { return };
        if self.play.seek_on_load.as_ref().is_some_and(|(id, _)| *id != song.id) {
            self.play.seek_on_load = None;
        }
        if self.alert_song.take().is_some() {
            self.alert = None;
        }
        self.index = index;
        self.reported = None;
        self.play.stall = None;
        // a song already handed to the player for the crossfade starts straight from what it has
        let promoted = !fresh && self.play.queued_id.as_deref() == Some(song.id.as_str()) && self.player.play_queued();
        if !promoted {
            self.player.stop();
            if !fresh && self.play.want_next.as_deref() == Some(song.id.as_str()) {
                // its stream is already on the way, so it plays as soon as it lands
                self.play.want_next = None;
            } else {
                self.backend.stream(&song, high_quality_stream(&self.settings), fresh);
            }
            self.play.want_now = Some(song.id.clone());
        }
        self.play.queued_id = None;
        self.begin_song(song);
    }

    // everything that follows a new song, whether it was picked or the speaker moved on to it by itself
    fn begin_song(&mut self, song: SongItem) {
        // stop the old song's video decoders right away so background track skips never leave worker threads running
        if let Some(mut old) = self.canvas.take() {
            self.retired_images.extend(old.stop_and_take_textures());
        }
        if let Some(mut old) = self.yt_video.take() {
            self.retired_images.extend(old.stop_and_take_textures());
        }
        self.canvas_image = None;
        self.canvas_bg = None;
        self.yt_video_image = None;
        self.yt_ambient.reset();
        if self.hidden {
            self.lyrics = LyricsState::Nothing;
        } else {
            // an unfocused window can still be visible on another monitor, so fetch lyrics right away
            self.lyrics = LyricsState::Finding;
            self.backend.lyrics(song.clone(), crate::backend::LyricsPick::Usual);
        }
        if self.hidden || self.restricted {
            // defer video fetches until the window comes back so background playback stays tiny
            self.bg_media_pending = true;
        } else {
            self.bg_media_pending = false;
            let hq = canvas_high_quality(&self.settings);
            if animated_covers_enabled(&self.settings) {
                self.backend.canvas(song.clone(), hq);
            }
            if yt_video_enabled(&self.settings) {
                self.backend.video_stream(song.clone(), hq);
            }
        }
        self.lyrics_source = None;
        if let Some((done, started, heard)) = self.integrations.take_listen() {
            self.backend.record_listen(done, started, heard);
        }
        self.integrations.song_started(&song, self.clock_at);
        self.backend.record_play(song.clone(), self.integrations.started_ms());
        self.current = Some(song);
        self.push_player_mirror(true);
    }

    pub fn toggle_play(&mut self) {
        if self.steered().is_some() {
            return self.backend.link_remote_command("toggle", None);
        }
        if self.playing() {
            self.pause_playback();
        } else {
            self.resume_or_retry();
        }
    }

    // starts playback without ever pausing it, for media keys and mpris, here or on the steered phone
    pub fn resume_or_retry(&mut self) {
        if let Some(playing) = self.steered().map(|r| r.playing) {
            if !playing {
                self.backend.link_remote_command("toggle", None);
            }
            return;
        }
        if self.current.is_none() {
            return;
        }
        // after a song failed or stopped nothing is loaded, so play tries it again
        if !self.player.has_song() && self.play.want_now.is_none() {
            self.start_index(self.index, true);
            return;
        }
        if self.player.paused() {
            self.player.set_paused(false);
            self.push_player_mirror(true);
        }
    }

    // pauses without ever starting playback, for media keys and mpris, here or on the steered phone
    pub fn pause_playback(&mut self) {
        if let Some(playing) = self.steered().map(|r| r.playing) {
            if playing {
                self.backend.link_remote_command("toggle", None);
            }
            return;
        }
        if self.current.is_none() || self.player.paused() {
            return;
        }
        self.player.set_paused(true);
        self.push_player_mirror(true);
    }

    // unloads the song but keeps the queue, so play starts it again from the top, and a steered phone only pauses
    pub fn stop_playback(&mut self) {
        if self.steered().is_some() {
            return self.pause_playback();
        }
        if self.current.is_none() && !self.player.has_song() && self.play.want_now.is_none() {
            return;
        }
        self.player.stop();
        self.play.want_now = None;
        self.play.want_next = None;
        self.play.queued_id = None;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.clear_mpris_seek_hold();
        self.push_player_mirror(true);
    }

    // whether next has somewhere to go, a later song in the queue or radio filling in after the last one
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    pub fn can_go_next(&self) -> bool {
        self.index + 1 < self.queue.len()
            || (autoplay_enabled(&self.settings) && self.current.is_some())
    }

    pub fn next(&mut self) {
        if self.steered().is_some() {
            return self.backend.link_remote_command("next", None);
        }
        if self.index + 1 < self.queue.len() {
            self.play_index(self.index + 1);
        } else if autoplay_enabled(&self.settings) && self.current.is_some() {
            self.play.resume_on_more = true;
            self.ask_more();
        }
    }

    pub fn previous(&mut self) {
        if self.steered().is_some() {
            return self.backend.link_remote_command("previous", None);
        }
        if self.player.position() > RESTART_AFTER || self.index == 0 {
            self.seek_here(0.0);
        } else {
            self.play_index(self.index - 1);
        }
    }

    pub fn playing(&self) -> bool {
        if let Some(remote) = self.steered() {
            return remote.playing;
        }
        self.current.is_some() && !self.player.paused() && (self.player.has_song() || self.play.want_now.is_some())
    }

    // a song picked here is still on its way, and never after a stop or while a phone is steered, or the pill would redraw every frame forever
    pub(crate) fn buffering(&self) -> bool {
        if self.current.is_none() || self.steered().is_some() || self.player.error().is_some() {
            return false;
        }
        self.player.buffering() || (!self.player.has_song() && self.play.want_now.is_some())
    }

    // the phone this computer steers, while the player shows it
    pub(crate) fn steered(&self) -> Option<&RemoteView> {
        self.steer.as_ref()?;
        self.link_state.as_ref()?.remote.as_ref()
    }

    // where the song the player shows has got to, this computer's or the steered phone's
    pub(crate) fn position(&self) -> f64 {
        if let Some(at) = self.restored_at() {
            return at;
        }
        self.steered().map_or_else(|| self.player.position(), super::steer::position)
    }

    pub(crate) fn duration(&self) -> f64 {
        if self.restored_at().is_some() {
            return self.current.as_ref().and_then(|s| s.duration).map_or(0.0, |d| d as f64);
        }
        self.steered().map_or_else(|| self.player.duration(), |r| r.duration)
    }

    pub(crate) fn seek(&mut self, to: f64) {
        if self.steered().is_some() {
            return self.backend.link_remote_command("seek", Some(to));
        }
        self.seek_here(to);
    }

    // moves this computer's own player, kept inside the song, and tells mpris so its clock jumps too
    pub(crate) fn seek_here(&mut self, to: f64) {
        let dur = self.player.duration();
        let target = if dur > 0.0 { to.clamp(0.0, dur) } else { to.max(0.0) };
        self.player.seek(target);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.note_mpris_seek(target);
    }

    // a click on a queue row plays that song, here or on the steered phone
    pub(crate) fn play_queued(&mut self, row: usize) {
        match self.steer.as_ref() {
            Some(steer) => {
                if let Some(spot) = steer.spot(row) {
                    self.backend.link_remote_queue("jump", spot);
                }
            }
            None => self.play_index(row),
        }
    }

    pub(crate) fn accept_stream(&mut self, song_id: String, result: Result<Playable, String>) {
        let listed = |shell: &Shell| shell.queue.iter().find(|s| s.id == song_id).and_then(|s| s.duration).map(|d| d as f64);
        if self.play.want_now.as_deref() == Some(song_id.as_str()) {
            self.play.want_now = None;
            match result {
                Ok(song) => {
                    let loudness = if self.settings.normalize_volume { song.loudness_db } else { None };
                    let duration = song.duration.or(listed(self)).unwrap_or(0.0);
                    self.stream_meta = Some(song.meta);
                    self.player.load(song.buffer, duration, loudness);
                    // a song restored from last time carries on from the second it was left at
                    if let Some((_, at)) = self.play.seek_on_load.take_if(|(id, _)| *id == song_id) {
                        self.player.seek(at);
                    }
                    // the stall clock starts over now the song is here, so the wait for its link isn't counted twice
                    self.play.stall = None;
                }
                Err(message) => self.playback_failed(message),
            }
            return;
        }
        if self.play.want_next.as_deref() == Some(song_id.as_str()) {
            self.play.want_next = None;
            let still_next = self.queue.get(self.index + 1).is_some_and(|s| s.id == song_id);
            if let (Ok(song), true, false) = (result, still_next, self.repeat) {
                let loudness = if self.settings.normalize_volume { song.loudness_db } else { None };
                let duration = song.duration.or(listed(self)).unwrap_or(0.0);
                self.queued_stream_meta = Some(song.meta);
                self.player.queue_next(song.buffer, duration, loudness);
                self.play.queued_id = Some(song_id);
            }
        }
    }

    // the radio only replaces a queue that's still just the one song it was asked for
    pub(crate) fn accept_next(&mut self, song_id: String, result: Result<NextResult, String>) {
        self.play.more_pending = false;
        let Ok(next) = result else { return };
        if self.queue.len() != 1 || self.queue[0].id != song_id || next.items.len() < 2 {
            return;
        }
        self.play.radio = Some(Radio { seed: song_id.clone(), continuation: next.continuation.clone() });
        let at = next.items.iter().position(|s| s.id == song_id).or(next.current_index).unwrap_or(0);
        self.index = at.min(next.items.len() - 1);
        self.queue = next.items;
        if self.shuffle {
            self.unshuffled = Some(self.queue.clone());
            self.shuffle_rest();
        }
    }

    // more songs for autoplay, only ones not already in the queue go on the end
    pub(crate) fn accept_more(&mut self, seed: String, result: Result<NextResult, String>) {
        self.play.more_pending = false;
        let resume = std::mem::take(&mut self.play.resume_on_more);
        let next = match result {
            Ok(next) => next,
            Err(_) => {
                self.play.misses += 1;
                if resume {
                    self.player.set_paused(true);
                }
                return;
            }
        };
        let known: HashSet<&str> = self.queue.iter().map(|s| s.id.as_str()).collect();
        let fresh: Vec<SongItem> = next.items.into_iter().filter(|s| !known.contains(s.id.as_str())).collect();
        // a radio page that ran dry makes the next ask start a new radio from the queue's last song
        self.play.radio = next.continuation.map(|c| Radio { seed, continuation: Some(c) });
        if fresh.is_empty() {
            self.play.misses += 1;
            if resume && self.play.misses < AUTOPLAY_MISSES {
                self.play.resume_on_more = true;
                self.ask_more();
            }
            return;
        }
        self.play.misses = 0;
        if let Some(original) = self.unshuffled.as_mut() {
            original.extend(fresh.iter().cloned());
        }
        self.queue.extend(fresh);
        if resume && self.index + 1 < self.queue.len() {
            self.play_index(self.index + 1);
        }
    }

    fn ask_more(&mut self) {
        if self.play.more_pending || self.play.misses >= AUTOPLAY_MISSES {
            return;
        }
        let (seed, continuation) = match &self.play.radio {
            Some(Radio { seed, continuation: Some(c) }) => (seed.clone(), Some(c.clone())),
            // a phone's file or one on this computer has no youtube radio, so the last youtube song in the queue seeds it
            _ => match self.queue.iter().rev().find(|s| s.source.is_none()) {
                Some(last) => (last.id.clone(), None),
                None => return,
            },
        };
        self.play.more_pending = true;
        self.backend.more(&seed, continuation);
    }

    // the audio clock moves in callback sized steps, so this one runs on the frame clock and leans gently toward it and the lyrics' sweep never stutters
    pub(crate) fn tick_clock(&mut self, now: f32) {
        let heard = self.position();
        let guess = if self.playing() { self.clock + (now - self.clock_at).clamp(0.0, 0.1) as f64 } else { heard };
        self.clock = if (guess - heard).abs() > 0.15 { heard } else { guess + (heard - guess) * 0.08 };
        self.clock_at = now;
    }

    // per-song lyrics timing offset in milliseconds, saved beside the song in the library
    pub(crate) fn song_lyrics_offset_ms(&self) -> i32 {
        self.current.as_ref().and_then(|s| self.lyrics_offsets.get(&s.id).copied()).unwrap_or(0)
    }

    // combined global + per-song lyrics timing offset in milliseconds (positive advances lyrics earlier)
    pub(crate) fn lyrics_offset_ms(&self) -> i32 {
        self.settings.lyrics_offset_ms.saturating_add(self.song_lyrics_offset_ms())
    }

    // the playhead the lyrics view highlights at, shifted by the active timing offset
    pub(crate) fn lyrics_clock(&self) -> f64 {
        (self.clock + self.lyrics_offset_ms() as f64 / 1000.0).max(0.0)
    }

    // seeking by tapping a lyric line undoes the offset so the song lands right on that line
    pub(crate) fn seek_to_lyric(&mut self, lyric_time: f64) {
        self.seek((lyric_time - self.lyrics_offset_ms() as f64 / 1000.0).max(0.0));
    }

    // nudges the current song's lyrics offset by delta_ms, or resets it to 0 when none
    pub(crate) fn adjust_lyrics_offset(&mut self, delta_ms: Option<i32>) {
        let Some(song_id) = self.current.as_ref().map(|s| s.id.clone()) else { return };
        let next = match delta_ms {
            Some(delta) => self.song_lyrics_offset_ms().saturating_add(delta).clamp(-15_000, 15_000),
            None => 0,
        };
        if next == 0 {
            self.lyrics_offsets.remove(&song_id);
        } else {
            self.lyrics_offsets.insert(song_id.clone(), next);
        }
        self.backend.set_lyrics_offset(song_id, next);
    }

    // the player's news since the last frame, a song that finished, moved on by itself or couldn't play, and it runs while the window is hidden too
    pub(crate) fn tick_playback(&mut self, now: f32) {
        self.player.keep_output_alive();
        self.keep_session(now);
        if self.sleep_timer.tick() {
            if self.steered().is_some() {
                self.backend.link_remote_command("pause", None);
            } else {
                self.player.set_paused(true);
                self.push_player_mirror(true);
            }
            self.toast("Sleep timer finished. Playback paused.".into());
        }
        // the steered phone plays and scrobbles for itself, and nothing here is playing meanwhile
        if self.steer.is_some() {
            return;
        }
        self.player.set_crossfade(if self.repeat || self.sleep_timer.is_end_of_song() { 0.0 } else { crossfade_secs(&self.settings) });
        if let Some(message) = self.player.error() {
            if self.reported.as_deref() != Some(message.as_str()) {
                self.reported = Some(message.clone());
                self.playback_failed(message);
            }
        }
        if self.player.take_switched() {
            // the crossfade (or a gapless join) carried the sound into the queued song
            let at = self.play.queued_id.take().and_then(|q| self.queue.iter().skip(self.index + 1).position(|s| s.id == q).map(|p| self.index + 1 + p));
            if let Some(at) = at {
                self.index = at;
                self.reported = None;
                self.play.stall = None;
                if let Some(meta) = self.queued_stream_meta.take() {
                    self.stream_meta = Some(meta);
                }
                if let Some(song) = self.queue.get(at).cloned() {
                    self.begin_song(song);
                }
            }
        }
        if self.player.take_ended() {
            if self.sleep_timer.take_end_of_song() {
                self.player.set_paused(true);
                self.push_player_mirror(true);
                self.toast("Sleep timer paused playback.".into());
            } else if self.repeat {
                self.seek_here(0.0);
            } else if self.index + 1 < self.queue.len() {
                self.next();
            } else if autoplay_enabled(&self.settings) {
                self.play.resume_on_more = true;
                self.ask_more();
            } else {
                self.player.set_paused(true);
            }
        }
        self.prefetch_next();
        self.keep_queue_full();
        self.watch_stall(now);
        if self.play.failures > 0 && self.player.position() > PLAYING_AGAIN_SECS {
            self.play.failures = 0;
        }
        let (position, duration, playing) = (self.player.position(), self.player.duration(), self.playing());
        let quality = self.player.stats().map(|s| crate::shell::integrations::stream_quality(&s.decoded)).unwrap_or_default();
        self.integrations.tick(&self.backend, &self.settings, self.current.as_ref(), position, duration, playing, now, &quality);
    }

    // the next song's stream is fetched while this one still has a while to go, so it can fade in (or follow with no gap)
    fn prefetch_next(&mut self) {
        let next_song = self.queue.get(self.index + 1).cloned();
        let next = next_song.as_ref().map(|s| s.id.clone());
        if self.play.queued_id.is_some() && (self.repeat || self.sleep_timer.is_end_of_song() || self.play.queued_id != next) {
            self.player.unqueue();
            self.play.queued_id = None;
            self.queued_stream_meta = None;
        }
        let Some(next) = next else { return };
        if self.repeat || self.sleep_timer.is_end_of_song() || self.current.is_none() || self.steering_remote_name().is_some() {
            return;
        }
        if self.play.queued_id.is_some() || self.play.want_next.is_some() || self.play.want_now.is_some() || !self.player.has_song() {
            return;
        }
        let (position, duration) = (self.player.position(), self.player.duration());
        if duration <= 0.0 || duration - position > PREFETCH_LEAD + self.player.crossfade() as f64 {
            return;
        }
        self.play.want_next = Some(next.clone());
        if let Some(song) = next_song {
            self.backend.stream(&song, high_quality_stream(&self.settings), false);
        }
    }

    fn keep_queue_full(&mut self) {
        if !autoplay_enabled(&self.settings) || self.current.is_none() || self.steering_remote_name().is_some() {
            return;
        }
        if self.queue.len() > self.index + AUTOPLAY_AHEAD {
            return;
        }
        self.ask_more();
    }

    // a song that's meant to be playing but hasn't moved for the skip timeout counts as failed
    fn watch_stall(&mut self, now: f32) {
        // a song waiting on the sound output after a switch has its own retries, so it isn't skipped as a stuck download
        if !self.playing() || self.player.error().is_some() || self.player.output_stalled() || self.player.speaker_idle() {
            self.play.stall = None;
            return;
        }
        let timeout = pref_f32(&self.settings, &["playback", "skipTimeoutSecs"], 12.0).clamp(5.0, 60.0);
        // without this a slow answer from youtube got the song skipped before the backend could even say why
        let timeout = if self.player.has_song() { timeout } else { timeout.max(LINK_WAIT_SECS) };
        let at = self.player.position();
        match self.play.stall {
            Some((was, since)) if (at - was).abs() < 0.01 => {
                if now - since > timeout {
                    self.play.stall = None;
                    let message = if at < 0.5 { "This song took too long to start." } else { "This song stopped loading partway through." };
                    self.playback_failed(message.into());
                }
            }
            _ => self.play.stall = Some((at, now)),
        }
    }

    // a song that couldn't play, the popup says so and the next song starts, unless people asked otherwise or the last few failed too
    pub(crate) fn playback_failed(&mut self, message: String) {
        let (title, song_id) = self.current.as_ref().map_or_else(|| ("This song".to_string(), String::new()), |s| (s.title.clone(), s.id.clone()));
        crate::diag::log(&format!("couldn't play {song_id}: {message}"));
        self.player.stop();
        self.play.want_now = None;
        self.play.failures = self.play.failures.saturating_add(1);
        if self.play.failures >= FAILURES_BEFORE_FRESH_START {
            self.start_fresh();
        }
        // a run of failures is bigger than any one song, so playback stops here instead of skipping through the whole queue
        let in_a_row = self.play.failures >= FAILURES_BEFORE_STOP;
        // a broken sound output fails every song the same way, so skipping ahead would only fail through the whole queue
        let auto_skip = !in_a_row && !pref_bool(&self.settings, &["playback", "disableAutoSkip"], false) && !is_output_error(&message);
        self.alert_song = Some(self.index);
        if auto_skip && self.index + 1 < self.queue.len() {
            let failed = self.index;
            self.play_index(failed + 1);
            self.alert = Some(Alert::problem(format!("Skipped \u{201c}{title}\u{201d}"), format!("{message} The next song is playing instead."), vec![AlertAction::Retry, AlertAction::Dismiss]));
            self.alert_song = Some(failed);
        } else {
            let message = if in_a_row { format!("{message} The last few songs didn't play either, so playback stopped here instead of skipping on.") } else { message };
            self.alert = Some(Alert::problem(format!("Couldn't play \u{201c}{title}\u{201d}"), message, vec![AlertAction::Skip, AlertAction::Retry]));
        }
    }

    // what reopening the app used to fix, a new speaker and decoder, new connections to youtube and no song fetched early over the old ones
    fn start_fresh(&mut self) {
        self.player.reset();
        self.backend.recover();
        self.play.want_next = None;
        self.play.queued_id = None;
        self.queued_stream_meta = None;
    }

    // what the popup's buttons do for a song that failed
    pub(crate) fn alert_action(&mut self, action: AlertAction) {
        let song = self.alert_song.take();
        self.alert = None;
        match action {
            AlertAction::Retry => {
                if let Some(i) = song.filter(|i| *i < self.queue.len()) {
                    // people reach for this when things feel stuck, so it starts everything fresh like reopening the app did
                    self.start_fresh();
                    self.start_index(i, true);
                }
            }
            AlertAction::Skip => self.next(),
            AlertAction::InstallUpdate => self.install_update(),
            AlertAction::Dismiss | AlertAction::UpdateLater => {}
        }
    }
}

// the player's sound output errors, the ones that mean every song will fail until the speakers or headphones are sorted
impl Shell {
    // the queue from last time comes back paused on the same song and second, and play carries on from there
    pub(crate) fn restore_session(&mut self, session: Option<PlayerSession>) {
        let Some(session) = session else { return };
        if !pref_bool(&self.settings, &["playback", "rememberState"], true) || self.current.is_some() || !self.queue.is_empty() {
            return;
        }
        let Some(song) = session.queue.get(session.index).cloned() else { return };
        let at = session.position.max(0.0);
        self.play.saved = Some((song.id.clone(), session.index, session.queue.len(), true));
        self.play.saved_at = self.clock_at;
        self.play.seek_on_load = (at >= 1.0).then(|| (song.id.clone(), at));
        self.queue = session.queue;
        self.index = session.index;
        self.current = Some(song);
        self.push_player_mirror(true);
    }

    // the second a restored song will start from while nothing is loaded yet, so the player shows where it was left
    fn restored_at(&self) -> Option<f64> {
        if self.player.has_song() || self.steered().is_some() {
            return None;
        }
        let (id, at) = self.play.seek_on_load.as_ref()?;
        self.current.as_ref().is_some_and(|s| s.id == *id).then_some(*at)
    }

    // writes the queue and the playhead down when the song or the queue changes, on pause, and every few seconds while playing
    fn keep_session(&mut self, now: f32) {
        if self.steer.is_some() || !pref_bool(&self.settings, &["playback", "rememberState"], true) {
            return;
        }
        let Some(song) = self.current.as_ref() else { return };
        let key = (song.id.clone(), self.index, self.queue.len(), !self.playing());
        let changed = self.play.saved.as_ref() != Some(&key);
        if !changed && (key.3 || now - self.play.saved_at < SESSION_SAVE_SECS) {
            return;
        }
        let session = PlayerSession { queue: self.queue.clone(), index: self.index, position: self.position(), title: Some(song.title.clone()) };
        self.play.saved = Some(key);
        self.play.saved_at = now;
        self.backend.save_session(session);
    }
}

fn is_output_error(message: &str) -> bool {
    message.contains("sound output") || message.contains("Couldn't set up playback")
}
