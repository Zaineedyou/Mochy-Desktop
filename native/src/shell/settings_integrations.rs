// the integrations page in settings, discord's status with a live preview of what friends see, plus last.fm and listenbrainz scrobbling

use super::integrations::{accounts, activity, scrobbling_on};
use super::settings::{action_pill, back_button, card_group, light_badge, page_title, row_divider, section_title, slider_row, toggle_row};
use super::settings_prefs::{pref_bool, pref_f32, pref_str, set_pref};
use super::Shell;
use crate::backend::Backend;
use crate::gfx::{Color, Rect};
use crate::theme::{bold, font, TEXT, TEXT_SECONDARY, TEXT_TERTIARY};
use crate::ui::{col, div, icon, id, id_at, image, paint, row, text, El, Painter, Ui};
use crate::widgets::{hover, text_field, TextFieldOpts};
use mochy_core::integrations::discord::DiscordStatus;
use mochy_core::youtube::models::{AlbumRef, ArtistRef, SongItem};
use serde_json::json;

const GREEN: Color = Color::hex(0x4ade80);
const HUB_BG: Color = Color::hex(0x1f1f1f);
// discord's own dark popout colours, so the preview reads like the real thing
const DC_CARD: Color = Color::hex(0x111214);
const DC_TEXT: Color = Color::hex(0xdbdee1);
const DC_MUTED: Color = Color::hex(0xb5bac1);
const DC_BUTTON: Color = Color::hex(0x4e5058);
// where the two profile buttons can open, the android app's targets by enum name and label
const BUTTON_TARGETS: [(&str, &str); 5] = [
    ("YOUTUBE_MUSIC", "YouTube Music"),
    ("SPOTIFY", "Spotify"),
    ("APPLE_MUSIC", "Apple Music"),
    ("TIDAL", "Tidal"),
    ("MOCHY", "Mochy on GitHub"),
];

// the text being typed on these pages, copied from settings when a page opens and written back as it changes
#[derive(Default)]
pub(crate) struct IntegrationsUi {
    pub sub: Option<&'static str>,
    loaded: bool,
    name: String,
    details: String,
    state: String,
    large_text: String,
    small_text: String,
    large_custom: String,
    small_custom: String,
    btn1_text: String,
    btn2_text: String,
    client_id: String,
    lb_token: String,
    lfm_key: String,
    lfm_secret: String,
    pub lastfm_waiting: bool,
    pub lb_checking: bool,
    // the youtube music sign-in state, asked for once when the hub opens
    yt_signed_in: bool,
    yt_premium: Option<bool>,
    yt_signing_in: bool,
    yt_asked: bool,
    // the pasted-cookies field's text, for keyboards the sign-in window can't raise
    yt_cookie: String,
}

impl IntegrationsUi {
    pub fn reset(&mut self) {
        self.sub = None;
        self.loaded = false;
    }
}

pub(super) fn render<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    if !shell.settings_ui.integrations.loaded {
        load_fields(shell);
    }
    if ui.clicked(id("int-back")) {
        shell.settings_ui.integrations.sub = None;
    }
    for (me, sub) in [("int-open-discord", "discord"), ("int-open-lastfm", "lastfm"), ("int-open-lb", "listenbrainz"), ("int-open-ytmusic", "ytmusic"), ("int-open-mcp", "mcp")] {
        if ui.clicked(id(me)) {
            shell.settings_ui.integrations.sub = Some(sub);
        }
    }
    match shell.settings_ui.integrations.sub {
        Some("discord") => discord_page(shell, ui, dirty),
        Some("lastfm") => lastfm_page(shell, ui, dirty),
        Some("listenbrainz") => listenbrainz_page(shell, ui, dirty),
        Some("ytmusic") => ytmusic_page(shell, ui, dirty),
        Some("mcp") => mcp_page(shell, ui, dirty),
        _ => hub(shell, ui, dirty),
    }
}

fn load_fields(shell: &mut Shell) {
    let s = &shell.settings;
    let f = &mut shell.settings_ui.integrations;
    f.name = pref_str(&shell.settings, &["integrations", "discord", "name"], "").to_string();
    f.details = pref_str(&shell.settings, &["integrations", "discord", "details"], "{name}").to_string();
    f.state = pref_str(&shell.settings, &["integrations", "discord", "state"], "{artist}").to_string();
    f.large_text = pref_str(&shell.settings, &["integrations", "discord", "largeText"], "{quality}").to_string();
    f.small_text = pref_str(&shell.settings, &["integrations", "discord", "smallText"], "{quality}").to_string();
    f.large_custom = pref_str(&shell.settings, &["integrations", "discord", "largeCustomImage"], "").to_string();
    f.small_custom = pref_str(&shell.settings, &["integrations", "discord", "smallCustomImage"], "").to_string();
    f.btn1_text = pref_str(&shell.settings, &["integrations", "discord", "button1Text"], "Listen on YouTube Music").to_string();
    f.btn2_text = pref_str(&shell.settings, &["integrations", "discord", "button2Text"], "Get Mochy").to_string();
    f.client_id = pref_str(&shell.settings, &["integrations", "discord", "clientId"], "").to_string();
    f.lb_token = pref_str(&shell.settings, &["integrations", "listenbrainz", "token"], "").to_string();
    f.lfm_key = pref_str(&shell.settings, &["integrations", "lastfm", "key"], "").to_string();
    f.lfm_secret = pref_str(&shell.settings, &["integrations", "lastfm", "secret"], "").to_string();
    f.loaded = true;
}

fn hub<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    if !shell.settings_ui.integrations.yt_asked {
        shell.settings_ui.integrations.yt_asked = true;
        shell.backend.yt_account();
    }
    let s = &shell.settings;
    let discord_on = pref_bool(s, &["integrations", "discord", "enabled"], true);
    let (discord_line, discord_live) = match (discord_on, shell.backend.discord_status()) {
        (false, _) => ("Off".to_string(), false),
        (true, DiscordStatus::Connected) => ("Showing on your profile".to_string(), true),
        (true, _) if discord_client_missing(shell) => ("Needs an application ID".to_string(), false),
        (true, _) => ("Waiting for the Discord app".to_string(), false),
    };
    let yt_line = {
        let f = &shell.settings_ui.integrations;
        if f.yt_signing_in {
            "Signing in...".to_string()
        } else if f.yt_signed_in {
            match f.yt_premium {
                Some(true) => "Signed in · Premium".to_string(),
                _ => "Signed in".to_string(),
            }
        } else {
            "Not signed in".to_string()
        }
    };
    let yt_live = shell.settings_ui.integrations.yt_signed_in;
    let lfm_user = pref_str(&shell.settings, &["integrations", "lastfm", "user"], "").to_string();
    let lb_user = pref_str(&shell.settings, &["integrations", "listenbrainz", "user"], "").to_string();
    let signed = |user: &str| if user.is_empty() { "Not connected".to_string() } else { format!("Signed in as {user}") };
    let mcp_on = pref_bool(s, &["integrations", "mcp", "enabled"], false);
    let (mcp_line, mcp_live) = if !mcp_on {
        ("Off".to_string(), false)
    } else if !shell.mcp_status.failure.is_empty() {
        ("Listener error".to_string(), false)
    } else if shell.mcp_status.listening {
        let n = shell.mcp_status.clients;
        let noun = if n == 1 { "client" } else { "clients" };
        (format!("Listening \u{b7} {n} connected {noun}"), true)
    } else {
        ("Starting...".to_string(), false)
    };

    let scrobble = scrobbling_on(s);
    let at = pref_f32(&shell.settings, &["integrations", "scrobbleAt"], 0.5).clamp(0.3, 1.0);
    let (r_scrob, f_scrob) = toggle_row(ui, id("int-scrobble"), Some("chart"), "Scrobble", scrobble);
    let (r_at, at_changed) = slider_row(ui, id("int-scrobble-at"), "Scrobble after", format!("{}%", (at * 100.0).round() as i32), at, 0.3, 1.0, 0.05);
    if f_scrob {
        set_pref(&mut shell.settings, &["integrations", "scrobble"], json!(!scrobble));
        *dirty = true;
    }
    if let Some(v) = at_changed {
        set_pref(&mut shell.settings, &["integrations", "scrobbleAt"], json!(v));
        *dirty = true;
    }
    let mut note = None;
    if let Some(err) = shell.integrations.last_error.clone() {
        note = Some(text(crate::i18n::tr(format!("{err} didn't take the last scrobble. It'll keep trying with the next song.").into()), font(12.5, TEXT_SECONDARY)).margin(10.0, 0.0, 0.0, 8.0));
    }

    col()
        .w_full()
        .gap(12.0)
        .child(page_title("Integrations"))
        .child(hub_card(ui, "int-open-discord", "share", "Discord", discord_line, discord_live))
        .child(hub_card(ui, "int-open-lastfm", "chart", "Last.fm", signed(&lfm_user), !lfm_user.is_empty()))
        .child(hub_card(ui, "int-open-lb", "music", "ListenBrainz", signed(&lb_user), !lb_user.is_empty()))
        .child(hub_card(ui, "int-open-ytmusic", "play", "YouTube Music", yt_line, yt_live))
        .child_if(!cfg!(target_os = "android"), || hub_card(ui, "int-open-mcp", "link", "Local MCP server", mcp_line, mcp_live))
        .child(section_title("Scrobbling"))
        .child(card_group().child(r_scrob).child(row_divider()).child(r_at))
        .child_opt(note)
}

fn hub_card<'a>(ui: &mut Ui, me: &'static str, glyph: &'static str, title: &'static str, line: String, live: bool) -> El<'a> {
    let me = id(me);
    let h = hover(ui, me);
    row()
        .id(me)
        .w_full()
        .pad(16.0, 18.0, 16.0, 18.0)
        .gap(14.0)
        .radius(26.0)
        .bg(HUB_BG.lerp(Color::hex(0x2a2a2a), h))
        .child(light_badge(glyph))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(row().gap(7.0).align_center().child(text(title, bold(15.5, TEXT))).child_if(live, || div().size(7.0, 7.0).radius(3.5).bg(GREEN)))
                .child(text(line, font(12.5, TEXT_SECONDARY).lines(1))),
        )
        .child(icon("chevron", 15.0, TEXT_SECONDARY))
}

fn discord_client_missing(shell: &Shell) -> bool {
    option_env!("DISCORD_CLIENT_ID").is_none() && pref_str(&shell.settings, &["integrations", "discord", "clientId"], "").trim().is_empty()
}

fn discord_page<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let s = &shell.settings;
    let on = pref_bool(s, &["integrations", "discord", "enabled"], true);
    let hide = pref_bool(s, &["integrations", "discord", "clearOnPause"], false);
    let buttons = pref_bool(s, &["integrations", "discord", "buttons"], true);
    let listening = pref_str(&shell.settings, &["integrations", "discord", "kind"], "listening") != "playing";
    let (r_on, f_on) = toggle_row(ui, id("dc-on"), Some("share"), "Show on my profile", on);
    let (r_hide, f_hide) = toggle_row(ui, id("dc-hide"), Some("pause"), "Hide while paused", hide);
    let (r_btn, f_btn) = toggle_row(ui, id("dc-buttons"), Some("link"), "Buttons", buttons);
    for (flip, key, was) in [(f_on, "enabled", on), (f_hide, "clearOnPause", hide), (f_btn, "buttons", buttons)] {
        if flip {
            set_pref(&mut shell.settings, &["integrations", "discord", key], json!(!was));
            *dirty = true;
        }
    }
    for (i, kind) in ["listening", "playing"].iter().enumerate() {
        if ui.clicked(id_at("dc-kind", i)) {
            set_pref(&mut shell.settings, &["integrations", "discord", "kind"], json!(kind));
            *dirty = true;
        }
    }
    let kinds = ["Listening", "Playing"].iter().enumerate().fold(row().gap(7.0), |r, (i, label)| r.child(chip(ui, id_at("dc-kind", i), label, (i == 0) == listening)));

    let status_display = pref_f32(&shell.settings, &["integrations", "discord", "statusDisplay"], 2.0).round().clamp(0.0, 2.0) as usize;
    if ui.clicked(id("dc-status-display")) {
        set_pref(&mut shell.settings, &["integrations", "discord", "statusDisplay"], json!((status_display + 1) % 3));
        *dirty = true;
    }
    let status_row = row()
        .w_full()
        .px(14.0)
        .py(10.0)
        .gap(8.0)
        .align_center()
        .child(col().grow(1.0).min_w(0.0).gap(2.0).child(text("Status text", bold(13.5, TEXT))).child(text("Choose which field Discord leads with in the member list.", font(12.0, TEXT_SECONDARY))))
        .child(action_pill(ui, id("dc-status-display"), ["App name", "Top line", "Second line"][status_display], false, false));

    let refresh = pref_f32(&shell.settings, &["integrations", "discord", "refreshSeconds"], 3.0).clamp(1.0, 10.0);
    let (r_refresh, refresh_changed) = slider_row(ui, id("dc-refresh"), "Refresh", format!("{}s", refresh.round() as i32), refresh, 1.0, 10.0, 1.0);
    if let Some(v) = refresh_changed {
        set_pref(&mut shell.settings, &["integrations", "discord", "refreshSeconds"], json!(v.round()));
        *dirty = true;
    }

    // what each picture slot shows, tapped to cycle through the android app's choices
    let large_options: [(&str, &str); 7] = [("ARTWORK", "Music artwork"), ("ARTIST", "Artist artwork"), ("APP_LOGO", "Mochy logo"), ("CUSTOM", "Your own picture"), ("SPOTIFY_CANVAS", "Spotify Canvas"), ("APPLE_COVER", "Apple Music Animated Cover"), ("CANVAS_OR_APPLE", "Spotify Canvas or Apple Music Animated Cover")];
    let small_options: [(&str, &str); 11] = [("OFF", "Turn it off"), ("PLAYBACK_STATUS", "Playback status"), ("ARTWORK", "Music artwork"), ("ARTIST", "Artist artwork"), ("APP_LOGO", "Mochy logo"), ("SPINNING_ARTIST", "Rotating artist artwork"), ("SPINNING_ARTWORK", "Rotating music artwork"), ("CUSTOM", "Your own picture"), ("SPOTIFY_CANVAS", "Spotify Canvas"), ("APPLE_COVER", "Apple Music Animated Cover"), ("CANVAS_OR_APPLE", "Spotify Canvas or Apple Music Animated Cover")];
    let large_mode = pref_str(&shell.settings, &["integrations", "discord", "largeImage"], "ARTWORK").to_string();
    if ui.clicked(id("dc-large-mode")) {
        let pos = large_options.iter().position(|(v, _)| *v == large_mode.as_str()).unwrap_or(0);
        set_pref(&mut shell.settings, &["integrations", "discord", "largeImage"], json!(large_options[(pos + 1) % large_options.len()].0));
        *dirty = true;
    }
    let large_label = large_options.iter().find(|(v, _)| *v == large_mode.as_str()).map(|(_, l)| *l).unwrap_or("Music artwork");
    let mut large_card = card_group().pad(14.0, 14.0, 14.0, 14.0).child(row().w_full().gap(8.0).align_center().child(text("Picture", font(12.5, TEXT_SECONDARY)).grow(1.0).min_w(0.0)).child(action_pill(ui, id("dc-large-mode"), large_label, false, false)));
    if large_mode == "CUSTOM" {
        let (field, changed, _) = text_field(ui, id("dc-large-custom"), &mut shell.settings_ui.integrations.large_custom, TextFieldOpts { placeholder: "Image URL", max_len: 512, ..TextFieldOpts::default() });
        if changed {
            let v = shell.settings_ui.integrations.large_custom.clone();
            set_pref(&mut shell.settings, &["integrations", "discord", "largeCustomImage"], json!(v));
            *dirty = true;
        }
        large_card = large_card.child(field);
    }
    let small_mode = pref_str(&shell.settings, &["integrations", "discord", "smallImage"], "PLAYBACK_STATUS").to_string();
    if ui.clicked(id("dc-small-mode")) {
        let pos = small_options.iter().position(|(v, _)| *v == small_mode.as_str()).unwrap_or(1);
        set_pref(&mut shell.settings, &["integrations", "discord", "smallImage"], json!(small_options[(pos + 1) % small_options.len()].0));
        *dirty = true;
    }
    let small_label = small_options.iter().find(|(v, _)| *v == small_mode.as_str()).map(|(_, l)| *l).unwrap_or("Playback status");
    let mut small_card = card_group().pad(14.0, 14.0, 14.0, 14.0).child(row().w_full().gap(8.0).align_center().child(text("Picture", font(12.5, TEXT_SECONDARY)).grow(1.0).min_w(0.0)).child(action_pill(ui, id("dc-small-mode"), small_label, false, false)));
    if small_mode == "CUSTOM" {
        let (field, changed, _) = text_field(ui, id("dc-small-custom"), &mut shell.settings_ui.integrations.small_custom, TextFieldOpts { placeholder: "Image URL", max_len: 512, ..TextFieldOpts::default() });
        if changed {
            let v = shell.settings_ui.integrations.small_custom.clone();
            set_pref(&mut shell.settings, &["integrations", "discord", "smallCustomImage"], json!(v));
            *dirty = true;
        }
        small_card = small_card.child(field);
    }
    // turn time and frame rate for the rotating pictures, shown when one is picked
    let spin_card = if large_mode.starts_with("SPINNING") || small_mode.starts_with("SPINNING") {
        let secs = pref_f32(&shell.settings, &["integrations", "discord", "spinSeconds"], 8.0).clamp(2.0, 20.0);
        let (r_secs, secs_changed) = slider_row(ui, id("dc-spin-secs"), "Turn time", format!("{}s", secs.round() as i32), secs, 2.0, 20.0, 1.0);
        if let Some(v) = secs_changed {
            set_pref(&mut shell.settings, &["integrations", "discord", "spinSeconds"], json!(v.round()));
            *dirty = true;
        }
        let fps_steps = [10, 12, 14, 17, 20, 25, 33, 50];
        let spin_fps = pref_f32(&shell.settings, &["integrations", "discord", "spinFps"], 25.0) as i32;
        if ui.clicked(id("dc-spin-fps")) {
            let pos = fps_steps.iter().position(|&f| f == spin_fps).unwrap_or(5);
            set_pref(&mut shell.settings, &["integrations", "discord", "spinFps"], json!(fps_steps[(pos + 1) % fps_steps.len()]));
            *dirty = true;
        }
        Some(card_group().pad(14.0, 14.0, 14.0, 14.0).gap(10.0).child(r_secs).child(row().w_full().gap(8.0).align_center().child(text("Frames per second", font(12.5, TEXT_SECONDARY)).grow(1.0).min_w(0.0)).child(action_pill(ui, id("dc-spin-fps"), format!("{spin_fps} fps"), false, false))))
    } else {
        None
    };
    // gif frame rate and size for the canvas pictures, shown when one is picked
    let canvas_card = if ["SPOTIFY_CANVAS", "APPLE_COVER", "CANVAS_OR_APPLE"].iter().any(|m| *m == large_mode.as_str() || *m == small_mode.as_str()) {
        let fps_steps = [10, 15, 20, 24, 30, 40, 50];
        let canvas_fps = pref_f32(&shell.settings, &["integrations", "discord", "canvasFps"], 30.0) as i32;
        if ui.clicked(id("dc-canvas-fps")) {
            let pos = fps_steps.iter().position(|&f| f == canvas_fps).unwrap_or(4);
            set_pref(&mut shell.settings, &["integrations", "discord", "canvasFps"], json!(fps_steps[(pos + 1) % fps_steps.len()]));
            *dirty = true;
        }
        let size_steps = [96, 128, 160, 192, 240];
        let canvas_size = pref_f32(&shell.settings, &["integrations", "discord", "canvasSize"], 128.0) as i32;
        if ui.clicked(id("dc-canvas-size")) {
            let pos = size_steps.iter().position(|&f| f == canvas_size).unwrap_or(1);
            set_pref(&mut shell.settings, &["integrations", "discord", "canvasSize"], json!(size_steps[(pos + 1) % size_steps.len()]));
            *dirty = true;
        }
        Some(
            card_group()
                .pad(14.0, 14.0, 14.0, 14.0)
                .gap(10.0)
                .child(row().w_full().gap(8.0).align_center().child(text("Canvas frames per second", font(12.5, TEXT_SECONDARY)).grow(1.0).min_w(0.0)).child(action_pill(ui, id("dc-canvas-fps"), format!("{canvas_fps} fps"), false, false)))
                .child(row().w_full().gap(8.0).align_center().child(text("Canvas size", font(12.5, TEXT_SECONDARY)).grow(1.0).min_w(0.0)).child(action_pill(ui, id("dc-canvas-size"), format!("{canvas_size} px"), false, false))),
        )
    } else {
        None
    };

    // the two buttons friends can press, each a label and where it opens
    let mut button_rows = col().gap(10.0);
    for slot in 1..=2u32 {
        let text_value = if slot == 1 { &mut shell.settings_ui.integrations.btn1_text } else { &mut shell.settings_ui.integrations.btn2_text };
        let (field, changed, _) = text_field(ui, id_at("dc-btn-text", slot as usize), text_value, TextFieldOpts { placeholder: if slot == 1 { "See on YouTube Music" } else { "Open Mochy" }, max_len: 32, ..TextFieldOpts::default() });
        if changed {
            let v = text_value.clone();
            set_pref(&mut shell.settings, &["integrations", "discord", &format!("button{slot}Text")], json!(v));
            *dirty = true;
        }
        let cur = pref_str(&shell.settings, &["integrations", "discord", &format!("button{slot}Target")], if slot == 1 { "YOUTUBE_MUSIC" } else { "MOCHY" }).to_string();
        let pill = id_at("dc-btn-target", slot as usize);
        if ui.clicked(pill) {
            let pos = BUTTON_TARGETS.iter().position(|(v, _)| *v == cur.as_str()).unwrap_or(0);
            let next = BUTTON_TARGETS[(pos + 1) % BUTTON_TARGETS.len()].0;
            set_pref(&mut shell.settings, &["integrations", "discord", &format!("button{slot}Target")], json!(next));
            *dirty = true;
        }
        let cur_label = BUTTON_TARGETS.iter().find(|(v, _)| *v == cur.as_str()).map(|(_, l)| *l).unwrap_or("Mochy");
        button_rows = button_rows.child(row().gap(8.0).align_center().child(div().grow(1.0).min_w(0.0).child(field)).child(action_pill(ui, pill, cur_label, false, false)));
    }

    let fields = [
        ("dc-name", "App name", "name", 0usize),
        ("dc-details", "Top line", "details", 1),
        ("dc-state", "Second line", "state", 2),
        ("dc-large", "Cover hover text", "largeText", 3),
        ("dc-small", "Small hover text", "smallText", 4),
    ];
    let mut lines = card_group().pad(14.0, 14.0, 14.0, 14.0).gap(12.0);
    for (me, label, key, slot) in fields {
        let value = match slot {
            0 => &mut shell.settings_ui.integrations.name,
            1 => &mut shell.settings_ui.integrations.details,
            2 => &mut shell.settings_ui.integrations.state,
            4 => &mut shell.settings_ui.integrations.small_text,
            _ => &mut shell.settings_ui.integrations.large_text,
        };
        let (field, changed, _) = text_field(ui, id(me), value, TextFieldOpts { placeholder: "Leave empty to hide this line", max_len: 120, ..TextFieldOpts::default() });
        if changed {
            let v = value.clone();
            set_pref(&mut shell.settings, &["integrations", "discord", key], json!(v));
            *dirty = true;
        }
        lines = lines.child(col().gap(6.0).child(text(label, bold(12.5, TEXT_SECONDARY)).margin(0.0, 0.0, 0.0, 4.0)).child(field));
    }
    let tokens = ["{name}", "{artist}", "{album}", "{quality}", "{status}", "{app}"].iter().fold(row().gap(6.0).wrap(), |r, t| {
        r.child(row().px(9.0).py(4.0).radius(999.0).bg(Color::WHITE.with_alpha(0.08)).child(text(*t, font(11.5, TEXT_SECONDARY))))
    });
    lines = lines.child(tokens);

    let (id_field, id_changed, _) = text_field(
        ui,
        id("dc-client"),
        &mut shell.settings_ui.integrations.client_id,
        TextFieldOpts { placeholder: if option_env!("DISCORD_CLIENT_ID").is_some() { "Built in" } else { "Application ID" }, max_len: 24, digits_only: true, ..TextFieldOpts::default() },
    );
    if id_changed {
        let v = shell.settings_ui.integrations.client_id.clone();
        set_pref(&mut shell.settings, &["integrations", "discord", "clientId"], json!(v));
        *dirty = true;
    }

    let preview = discord_preview(shell, ui);
    col()
        .w_full()
        .child(back_button(ui, id("int-back"), "Integrations"))
        .child(page_title("Discord"))
        .child(preview)
        .child(card_group().margin(14.0, 0.0, 0.0, 0.0).child(r_on).child(row_divider()).child(r_hide).child(row_divider()).child(r_btn))
        .child(section_title("Activity"))
        .child(kinds.margin(0.0, 0.0, 0.0, 4.0))
        .child(card_group().margin(10.0, 0.0, 0.0, 0.0).child(r_refresh))
        .child(card_group().margin(10.0, 0.0, 0.0, 0.0).child(status_row))
        .child(section_title("Lines"))
        .child(lines)
        .child(section_title("Large image"))
        .child(large_card)
        .child(section_title("Small image"))
        .child(small_card)
        .child_opt(spin_card)
        .child_opt(canvas_card)
        .child(section_title("Buttons"))
        .child(card_group().pad(14.0, 14.0, 14.0, 14.0).child(button_rows))
        .child(section_title("Discord app"))
        .child(card_group().pad(14.0, 14.0, 14.0, 14.0).child(id_field))
}

fn chip<'a>(ui: &mut Ui, me: crate::ui::Id, label: &'static str, active: bool) -> El<'a> {
    let h = hover(ui, me);
    row()
        .id(me)
        .px(14.0)
        .py(8.0)
        .radius(999.0)
        .bg(if active { Color::WHITE } else { Color::WHITE.with_alpha(0.09 + 0.07 * h) })
        .child(text(label, bold(13.0, if active { Color::BLACK } else { TEXT })))
}

// what friends see in discord, the playing song or a stand-in, built from the same activity discord is sent
fn discord_preview<'a>(shell: &mut Shell, ui: &mut Ui) -> El<'a> {
    let sample = SongItem {
        id: "dQw4w9WgXcQ".into(),
        title: "Song name".into(),
        artists: vec![ArtistRef { name: "Artist".into(), id: None }],
        album: Some(AlbumRef { id: String::new(), name: "Album".into() }),
        duration: Some(214),
        thumbnail: String::new(),
        explicit: false,
        music_video_type: None,
        source: None,
    };
    let playing = shell.playing();
    let song = shell.current.clone().unwrap_or(sample);
    let (position, duration) = if shell.current.is_some() { (shell.player.position(), shell.player.duration()) } else { (72.0, 214.0) };
    let quality = shell.player.stats().map(|s| crate::shell::integrations::stream_quality(&s.decoded)).unwrap_or_default();
    let a = activity(&shell.settings, &song, position, duration, playing || shell.current.is_none(), &quality);
    let scale = 2.0;
    let cover = a.large_image.as_deref().and_then(|url| shell.images.get(&shell.backend, url, 80.0, 80.0, scale));
    let heading = format!("{} {}", if a.kind == 2 { "Listening to" } else { "Playing" }, a.name.clone().unwrap_or_else(|| "Mochy".to_string()));
    let small = a.small_image.as_deref().and_then(|url| shell.images.get(&shell.backend, url, 56.0, 56.0, scale));
    let badge = div().size(28.0, 28.0).radius(14.0).center().bg(Color::hex(0x1e1f22)).child(match small {
        Some(img) => image(img).size(28.0, 28.0).radius(14.0).clip(),
        None => icon(if playing { "play" } else { "pause" }, 12.0, Color::WHITE),
    });
    let art = row().child(match cover {
        Some(img) => image(img).size(80.0, 80.0).radius(10.0).clip(),
        None => row().size(80.0, 80.0).radius(10.0).center().bg(Color::hex(0x2b2d31)).child(icon("music", 26.0, DC_MUTED)),
    }).child(badge.margin(-30.0, 54.0, 0.0, 0.0));
    let mut words = col().grow(1.0).min_w(0.0).gap(3.0).justify_center();
    if let Some(d) = a.details.clone() {
        words = words.child(text(d, bold(14.0, DC_TEXT).lines(1)));
    }
    // bitchcord's preview rides the annotation on the artist line: "LAUV, LANY • High"
    let second = [a.state.clone(), a.large_text.clone()].into_iter().flatten().collect::<Vec<_>>().join(" • ");
    if !second.is_empty() {
        words = words.child(text(second, font(13.0, DC_MUTED).lines(1)));
    }
    let progress = if a.end_ms.is_some() && duration > 0.0 { (position / duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let bar = if a.end_ms.is_some() {
        Some(
            col()
                .w_full()
                .gap(4.0)
                .margin(10.0, 0.0, 0.0, 0.0)
                .child(paint(move |p: &mut Painter<'_>, r: Rect| {
                    p.scene.fill(Rect::new(r.x, r.y, r.w, 4.0), 2.0, DC_BUTTON);
                    p.scene.fill(Rect::new(r.x, r.y, r.w * progress, 4.0), 2.0, Color::WHITE);
                }).w_full().h(4.0))
                .child(row().justify_between().child(text(clock(position), font(11.0, DC_MUTED))).child(text(clock(duration), font(11.0, DC_MUTED)))),
        )
    } else if a.start_ms.is_some() {
        Some(text(crate::i18n::tr(format!("{} elapsed", clock(position)).into()), font(12.0, DC_MUTED)).margin(8.0, 0.0, 0.0, 0.0))
    } else {
        None
    };
    let mut card = col()
        .w_full()
        .max_w(420.0)
        .p(16.0)
        .radius(18.0)
        .bg(DC_CARD)
        .stroke(1.0, Color::WHITE.with_alpha(0.06))
        .child(text(heading, bold(11.5, DC_TEXT).tracking(0.04)).margin(0.0, 0.0, 10.0, 0.0))
        .child(row().w_full().gap(12.0).child(art).child(words))
        .child_opt(bar);
    for (i, (label, _)) in a.buttons.iter().enumerate() {
        let me = id_at("dc-preview-btn", i);
        let h = hover(ui, me);
        card = card.child(
            row().id(me).w_full().h(32.0).radius(6.0).center().margin(8.0, 0.0, 0.0, 0.0).bg(DC_BUTTON.lerp(Color::hex(0x6d6f78), h)).child(text(label.clone(), bold(13.0, Color::WHITE))),
        );
    }
    // how the member list leads, from the chosen field plus the other card line
    let (primary, other) = match a.status_display {
        0 => (a.name.clone(), a.details.clone()),
        1 => (a.details.clone(), a.state.clone()),
        _ => (a.state.clone(), a.details.clone()),
    };
    let member_line = match (primary, other) {
        (Some(p), Some(o)) if a.status_display != 0 => format!("{p} · {o}"),
        (Some(p), _) => p,
        _ => a.name.clone().unwrap_or_else(|| "Mochy".to_string()),
    };
    let member = col()
        .w(190.0)
        .gap(6.0)
        .child(
            row()
                .gap(8.0)
                .align_center()
                .child(div().size(36.0, 36.0).radius(18.0).center().bg(DC_BUTTON).child(icon("music", 18.0, Color::WHITE)))
                .child(col().gap(1.0).child(text("You", bold(13.0, DC_TEXT).lines(1))).child(text(member_line, font(12.0, DC_MUTED).lines(1)))),
        )
        .child_opt((!a.buttons.is_empty()).then(|| text("Only others see the buttons.", font(11.0, DC_MUTED))));
    let paused_live = shell.current.is_some() && !playing;
    let caption = if shell.current.is_some() { "Live preview" } else { "Preview, with a stand-in song" };
    col()
        .w_full()
        .gap(8.0)
        .child(row().w_full().justify_between().child(text("Preview", bold(13.0, TEXT))).child_opt(paused_live.then(|| text("Paused", font(12.0, TEXT_SECONDARY)))))
        .child(row().w_full().wrap().gap(12.0).child(card).child(member))
        .child(text(caption, font(12.0, TEXT_TERTIARY)).margin(0.0, 0.0, 0.0, 6.0))
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn lastfm_page<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let user = pref_str(&shell.settings, &["integrations", "lastfm", "user"], "").to_string();
    if ui.clicked(id("lfm-connect")) && !shell.settings_ui.integrations.lastfm_waiting {
        let acc = accounts(&shell.settings);
        shell.settings_ui.integrations.lastfm_waiting = true;
        shell.backend.lastfm_connect(acc.lastfm_key, acc.lastfm_secret);
    }
    if ui.clicked(id("lfm-disconnect")) {
        set_pref(&mut shell.settings, &["integrations", "lastfm", "session"], json!(""));
        set_pref(&mut shell.settings, &["integrations", "lastfm", "user"], json!(""));
        *dirty = true;
    }
    let account = if user.is_empty() {
        let label = if shell.settings_ui.integrations.lastfm_waiting { "Waiting for you in the browser..." } else { "Connect Last.fm" };
        row().p(12.0).child(action_pill(ui, id("lfm-connect"), label, false, true))
    } else {
        row()
            .w_full()
            .px(14.0)
            .py(12.0)
            .gap(12.0)
            .align_center()
            .child(light_badge("check"))
            .child(text(crate::i18n::tr(format!("Signed in as {user}").into()), bold(14.0, TEXT)).grow(1.0).min_w(0.0))
            .child(action_pill(ui, id("lfm-disconnect"), "Disconnect", true, false))
    };
    let mut keys = card_group().pad(14.0, 14.0, 14.0, 14.0).gap(10.0);
    let built_in = mochy_core::integrations::scrobble::LASTFM_KEY.is_some();
    for (me, slot, key, hint) in [("lfm-key", 0, "key", "API key"), ("lfm-secret", 1, "secret", "Shared secret")] {
        let value = if slot == 0 { &mut shell.settings_ui.integrations.lfm_key } else { &mut shell.settings_ui.integrations.lfm_secret };
        let placeholder = if built_in { "Built in" } else { hint };
        let (field, changed, _) = text_field(ui, id(me), value, TextFieldOpts { placeholder, max_len: 64, ..TextFieldOpts::default() });
        if changed {
            let v = value.clone();
            set_pref(&mut shell.settings, &["integrations", "lastfm", key], json!(v));
            *dirty = true;
        }
        keys = keys.child(field);
    }
    col()
        .w_full()
        .child(back_button(ui, id("int-back"), "Integrations"))
        .child(page_title("Last.fm"))
        .child(card_group().child(account))
        .child(section_title("Your own API key"))
        .child(keys)
}

fn listenbrainz_page<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let user = pref_str(&shell.settings, &["integrations", "listenbrainz", "user"], "").to_string();
    if ui.clicked(id("lb-connect")) && !shell.settings_ui.integrations.lb_checking {
        let token = shell.settings_ui.integrations.lb_token.trim().to_string();
        if token.is_empty() {
            shell.toast("Paste your ListenBrainz token first.".into());
        } else {
            shell.settings_ui.integrations.lb_checking = true;
            shell.backend.listenbrainz_check(token);
        }
    }
    if ui.clicked(id("lb-disconnect")) {
        set_pref(&mut shell.settings, &["integrations", "listenbrainz", "token"], json!(""));
        set_pref(&mut shell.settings, &["integrations", "listenbrainz", "user"], json!(""));
        shell.settings_ui.integrations.lb_token.clear();
        *dirty = true;
    }
    let body = if user.is_empty() {
        let (field, _, submitted) = text_field(ui, id("lb-token"), &mut shell.settings_ui.integrations.lb_token, TextFieldOpts { placeholder: "User token", max_len: 64, ..TextFieldOpts::default() });
        if submitted && !shell.settings_ui.integrations.lb_checking && !shell.settings_ui.integrations.lb_token.trim().is_empty() {
            shell.settings_ui.integrations.lb_checking = true;
            shell.backend.listenbrainz_check(shell.settings_ui.integrations.lb_token.trim().to_string());
        }
        let label = if shell.settings_ui.integrations.lb_checking { "Checking..." } else { "Connect" };
        card_group().pad(14.0, 14.0, 14.0, 14.0).gap(10.0).child(field).child(row().child(action_pill(ui, id("lb-connect"), label, false, true)))
    } else {
        card_group().child(
            row()
                .w_full()
                .px(14.0)
                .py(12.0)
                .gap(12.0)
                .align_center()
                .child(light_badge("check"))
                .child(text(crate::i18n::tr(format!("Signed in as {user}").into()), bold(14.0, TEXT)).grow(1.0).min_w(0.0))
                .child(action_pill(ui, id("lb-disconnect"), "Disconnect", true, false)),
        )
    };
    col().w_full().child(back_button(ui, id("int-back"), "Integrations")).child(page_title("ListenBrainz")).child(body)
}

fn mcp_page<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let on = pref_bool(&shell.settings, &["integrations", "mcp", "enabled"], false);
    let (r_on, flipped) = toggle_row(ui, id("mcp-on"), Some("link"), "Allow AI control", on);
    if flipped {
        set_pref(&mut shell.settings, &["integrations", "mcp", "enabled"], json!(!on));
        *dirty = true;
    }
    if ui.clicked(id("mcp-retry")) {
        shell.backend.mcp_restart();
    }
    if ui.clicked(id("mcp-advanced")) {
        shell.mcp_advanced = !shell.mcp_advanced;
    }

    let exe = std::env::current_exe().ok();
    if ui.clicked(id("mcp-prompt")) {
        if let Some(ref p) = exe {
            if crate::system::copy_text(mochy_core::mcp::mcp_setup_prompt(p)) {
                shell.toast("Setup prompt copied.".into());
            }
        }
    }
    if ui.clicked(id("mcp-json")) {
        if let Some(ref p) = exe {
            if crate::system::copy_text(mochy_core::mcp::mcp_config_json(p)) {
                shell.toast("JSON config copied.".into());
            }
        }
    }

    let mut page = col()
        .w_full()
        .gap(10.0)
        .child(back_button(ui, id("int-back"), "Integrations"))
        .child(page_title("Local MCP server"))
        .child(
            text(
                "Expose a local Model Context Protocol (MCP) endpoint so AI assistants like Claude, Cursor, or Antigravity can search, manage your queue, and control playback.",
                font(13.0, TEXT_SECONDARY).line_height(1.45),
            )
            .margin(0.0, 0.0, 6.0, 4.0),
        )
        .child(card_group().child(r_on));

    if on {
        let st = &shell.mcp_status;
        let status_line = if !st.failure.is_empty() {
            format!("Could not listen for MCP clients: {}", st.failure)
        } else if st.listening {
            let noun = if st.clients == 1 { "client" } else { "clients" };
            format!("Listening \u{b7} {} connected {}", st.clients, noun)
        } else {
            "Starting local MCP listener...".to_string()
        };
        let mut status_card = card_group()
            .pad(14.0, 14.0, 14.0, 14.0)
            .gap(8.0)
            .child(text(status_line, bold(13.5, TEXT)));

        if !st.failure.is_empty() {
            status_card = status_card.child(row().child(action_pill(ui, id("mcp-retry"), "Retry", false, false)));
        }
        if !st.last_tool.is_empty() {
            let suffix = if st.last_failed { " (failed)" } else { "" };
            status_card = status_card.child(text(
                format!("Last agent action \u{b7} {}{} \u{b7} {}", st.last_tool, suffix, st.last_at_hms),
                font(12.5, TEXT_SECONDARY),
            ));
        }

        let adv_label = if shell.mcp_advanced { "Hide advanced" } else { "Advanced" };
        let buttons = row()
            .gap(8.0)
            .child(action_pill(ui, id("mcp-prompt"), "Copy setup prompt", false, true))
            .child(action_pill(ui, id("mcp-advanced"), adv_label, false, false));

        let mut setup_card = card_group()
            .pad(14.0, 14.0, 14.0, 14.0)
            .gap(10.0)
            .child(text(
                "All requests stay local on your machine. Paste the setup prompt into your AI assistant and keep Mochy Desktop open while connected.",
                font(12.5, TEXT_SECONDARY).line_height(1.4),
            ))
            .child(buttons);

        if shell.mcp_advanced {
            let cfg = exe
                .as_deref()
                .map(mochy_core::mcp::mcp_config_json)
                .unwrap_or_else(|| "Could not find Mochy Desktop's executable path.".into());
            setup_card = setup_card
                .child(text(cfg, font(12.0, TEXT).line_height(1.35)))
                .child(row().child(action_pill(ui, id("mcp-json"), "Copy JSON config", false, false)));
        }

        page = page.child(status_card).child(setup_card);
    }

    page
}

// the youtube music sign-in state from the backend
pub(super) fn accept_yt_account(shell: &mut Shell, signed_in: bool, premium: Option<bool>) {
    let f = &mut shell.settings_ui.integrations;
    f.yt_signed_in = signed_in;
    f.yt_premium = premium;
    f.yt_signing_in = false;
}

fn ytmusic_page<'a>(shell: &mut Shell, ui: &mut Ui, _dirty: &mut bool) -> El<'a> {
    let f = &shell.settings_ui.integrations;
    let (signed_in, premium, signing_in) = (f.yt_signed_in, f.yt_premium, f.yt_signing_in);
    if ui.clicked(id("ytm-connect")) && !signing_in && !signed_in {
        shell.settings_ui.integrations.yt_signing_in = true;
        shell.backend.yt_sign_in();
    }
    if ui.clicked(id("ytm-disconnect")) {
        shell.backend.yt_sign_out();
    }
    let account = if signed_in {
        let label = match premium {
            Some(true) => "Signed in · YouTube Premium",
            _ => "Signed in to YouTube Music",
        };
        row()
            .w_full()
            .px(14.0)
            .py(12.0)
            .gap(12.0)
            .align_center()
            .child(light_badge("check"))
            .child(text(label, bold(14.0, TEXT)).grow(1.0).min_w(0.0))
            .child(action_pill(ui, id("ytm-disconnect"), "Sign out", true, false))
    } else {
        let label = if signing_in { "Waiting for you in the sign-in window..." } else { "Sign in to YouTube Music" };
        row().p(12.0).child(action_pill(ui, id("ytm-connect"), label, false, true))
    };
    let note = "Signed-in playback uses your account, so songs play in full quality and your library follows you. The session stays on this computer.";
    let mut page = col().w_full().gap(12.0).child(back_button(ui, id("int-back"), "Integrations")).child(page_title("YouTube Music"));
    page = page.child(card_group().child(account));
    page = page.child(text(note, font(13.0, TEXT_SECONDARY).line_height(1.45)).margin(12.0, 0.0, 0.0, 8.0));
    if !signed_in {
        let paste_btn = id("ytm-cookie-connect");
        let (field, _, submitted) = text_field(ui, id("ytm-cookie"), &mut shell.settings_ui.integrations.yt_cookie, TextFieldOpts { placeholder: "SAPISID=…; SID=…", max_len: 4096, icon: Some("link"), ..TextFieldOpts::default() });
        let ready = !shell.settings_ui.integrations.yt_cookie.trim().is_empty() && !signing_in;
        if (ui.clicked(paste_btn) || submitted) && ready {
            shell.backend.yt_set_cookie(shell.settings_ui.integrations.yt_cookie.trim().to_string());
            shell.settings_ui.integrations.yt_cookie.clear();
            shell.settings_ui.integrations.yt_signing_in = true;
        }
        let paste = card_group()
            .pad(14.0, 14.0, 14.0, 14.0)
            .gap(10.0)
            .child(text("Paste cookies instead", bold(13.0, TEXT)))
            .child(row().gap(10.0).align_center().child(div().grow(1.0).min_w(0.0).child(field)).child(action_pill(ui, paste_btn, "Connect", false, ready)))
            .child(text("If the sign-in window can't raise your keyboard, paste the youtube.com cookies here (SAPISID=…; SID=…) — from a browser's developer tools, or your BitChord sign-in on this computer (~/.local/share/bitchord/google_session.secret, its \"cookie\" value).", font(12.5, TEXT_SECONDARY).line_height(1.45)));
        page = page.child(paste);
    }
    page
}

// what the sign-ins answered, saved into settings
pub(super) fn accept(shell: &mut Shell, news: crate::backend::IntegrationNews) {
    use crate::backend::IntegrationNews;
    match news {
        IntegrationNews::LastfmSignedIn { user, session } => {
            shell.settings_ui.integrations.lastfm_waiting = false;
            set_pref(&mut shell.settings, &["integrations", "lastfm", "session"], json!(session));
            set_pref(&mut shell.settings, &["integrations", "lastfm", "user"], json!(user.clone()));
            shell.backend.update_settings(shell.settings.clone());
            shell.toast(format!("Last.fm connected as {user}."));
        }
        IntegrationNews::LastfmFailed(message) => {
            shell.settings_ui.integrations.lastfm_waiting = false;
            shell.toast(message);
        }
        IntegrationNews::ListenbrainzChecked(result) => {
            shell.settings_ui.integrations.lb_checking = false;
            match result {
                Ok(user) => {
                    let token = shell.settings_ui.integrations.lb_token.trim().to_string();
                    set_pref(&mut shell.settings, &["integrations", "listenbrainz", "token"], json!(token));
                    set_pref(&mut shell.settings, &["integrations", "listenbrainz", "user"], json!(user.clone()));
                    shell.backend.update_settings(shell.settings.clone());
                    shell.toast(format!("ListenBrainz connected as {user}."));
                }
                Err(message) => shell.toast(message),
            }
        }
        IntegrationNews::ScrobbleFailed(site) => shell.integrations.last_error = Some(site),
    }
}

#[allow(dead_code)]
fn _uses(_: &Backend) {}
