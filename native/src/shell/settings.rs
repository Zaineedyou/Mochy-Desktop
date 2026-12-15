// the settings modal, a rounded card over a dim scrim with a category sidebar and live search on the left and card groups on the right, and on a phone a full screen page under the tabs

use super::devices;
use super::settings_integrations::{self, IntegrationsUi};
use super::settings_prefs::{
    animated_covers_enabled, animations_enabled, autoplay_enabled, background_restriction_enabled, blur_enabled, blur_quality, build_eq_settings,
    canvas_background_enabled, canvas_high_quality, element_blur_enabled, eq_gains, high_bloom_enabled, pref_bool, pref_f32, pref_str,
    romanize_enabled, search_matches, set_eq_gains, set_pref, square_player, yt_video_enabled, Category, EQ_FREQS, EQ_LABELS, EQ_PRESETS,
};
use super::transition_picture;
use super::Shell;
use crate::audio::eq::curve_db;
use crate::backend::format_bytes;
use crate::gfx::{BlurQuality, Color, Fill, ImageId, Rect, Scene, TextSystem};
use crate::theme::{
    bold, font, BORDER_GLASS, BORDER_SUBTLE, GLASS_BLUR, GLASS_SATURATION, PANEL, PILL_ACTIVE, SURFACE, SURFACE_HOVER, TEXT, TEXT_SECONDARY,
    TEXT_TERTIARY,
};
use crate::ui::{col, div, icon, id, id_at, paint, row, text, text_raw, El, Id, Painter, Ui};
use crate::widgets::{bounce, hover, slider, text_field, toggle_switch, TextFieldOpts};
use mochy_core::library::AppSettings;
use serde_json::json;

// matte oled & frosted glass modal colours
const MODAL_BG: Color = PANEL;
const MODAL_GLASS_BG: Color = Color::rgba(16.0 / 255.0, 16.0 / 255.0, 19.0 / 255.0, 0.82);
const CARD_BG: Color = SURFACE;
const BADGE_BG: Color = Color::hex(0xe8e8ea);
const BADGE_INK: Color = Color::hex(0x111111);
const CLOSE_BG: Color = SURFACE_HOVER;
const DANGER: Color = Color::hex(0xff8a80);
const GREEN: Color = Color::hex(0x4ade80);

// desaturated accents for subtle top-right bento geometric motifs
const MOTIF_SLATE: Color = Color::hex(0x6e84a3);
const MOTIF_SAGE: Color = Color::hex(0x6b8c82);
const MOTIF_AMBER: Color = Color::hex(0x9a8268);
const MOTIF_PLUM: Color = Color::hex(0x837494);
const MOTIF_ROSE: Color = Color::hex(0x8e727c);

const SIDEBAR_GROUPS: &[(&str, &[Category])] = &[
    ("AUDIO", &[Category::AudioLab, Category::Playback, Category::Local]),
    ("APPEARANCE", &[Category::NowPlaying, Category::Appearance, Category::Behavior]),
    (
        "SYSTEM",
        &[
            Category::Profiles,
            Category::Devices,
            Category::Integrations,
            Category::Modules,
            Category::Storage,
            Category::Advanced,
            Category::Experimental,
        ],
    ),
];

pub(crate) struct SettingsUi {
    pub open: bool,
    pub category: Category,
    pub search: String,
    pub audio_lab_sub: Option<&'static str>,
    // the GraphicEQ text being typed in the equalizer, copied from settings when the page first shows
    pub eq_curve_draft: String,
    pub eq_curve_ready: bool,
    pub devices: devices::DevicesUi,
    pub integrations: IntegrationsUi,
    // typing saves a moment after the last key, so each letter isn't a write to disk
    save_at: Option<f32>,
    // on a phone the list of categories shows first and a tap opens one, and once settings cover the screen the page under them rests
    pub phone_page: bool,
    pub phone_covers: bool,
}

impl Default for SettingsUi {
    fn default() -> Self {
        Self {
            open: false,
            category: Category::AudioLab,
            search: String::new(),
            audio_lab_sub: None,
            eq_curve_draft: String::new(),
            eq_curve_ready: false,
            devices: devices::DevicesUi::default(),
            integrations: IntegrationsUi::default(),
            save_at: None,
            phone_page: false,
            phone_covers: false,
        }
    }
}

impl SettingsUi {
    pub(crate) fn open_at(&mut self, cat: Category, backend: &crate::backend::Backend) {
        self.open = true;
        self.category = cat;
        self.phone_page = true;
        self.audio_lab_sub = None;
        self.devices.reset_sub();
        self.integrations.reset();
        backend.storage_stats();
        backend.link_state();
    }

    pub(crate) fn close(&mut self, backend: &crate::backend::Backend) {
        if self.devices.is_pairing() {
            backend.link_close_pairing();
        }
        self.open = false;
        self.devices.reset_sub();
        self.integrations.reset();
    }
}

pub(super) fn draw(shell: &mut Shell, ui: &mut Ui, scene: &mut Scene, text_system: &mut TextSystem, w: f32, h: f32) {
    // handle scrim / close clicks from previous frame before computing open animation
    if shell.settings_ui.open && (ui.clicked(id("sp-close")) || ui.clicked(id("sp-scrim"))) {
        shell.settings_ui.close(&shell.backend);
        ui.blur();
    }

    if ui.clicked(id("sp-phone-back")) {
        shell.settings_ui.phone_page = false;
    }
    save_if_due(shell, ui);

    let anim = animations_enabled(&shell.settings);
    let dur = if !anim {
        0.0
    } else if shell.settings_ui.open {
        0.48
    } else {
        0.32
    };
    let open = ui.flag(id("settings-modal"), shell.settings_ui.open, dur);
    if open <= 0.001 {
        shell.settings_ui.phone_covers = false;
        return;
    }
    nav_clicks(shell, ui);
    if shell.phone {
        draw_phone(shell, ui, scene, text_system, w, h, open);
        return;
    }

    let full = Rect::new(0.0, 0.0, w, h);
    scene.fill(full, 0.0, Color::BLACK.with_alpha(0.46 * open));
    // scrim captures pointer clicks outside the card
    ui.render(scene, text_system, div().id(id("sp-scrim")).w_full().h_full(), full);

    let card_w = (w - 48.0).min(980.0).max(580.0);
    let card_h = (h - 56.0).min(720.0).max(460.0);
    let card_rect = Rect::new((w - card_w) * 0.5, (h - card_h) * 0.5, card_w, card_h);

    let mut dirty_settings = false;
    let mut reset_defaults = false;
    let sidebar_w = (card_w * 0.30).clamp(240.0, 306.0);
    let sidebar = build_sidebar(shell, ui, sidebar_w, (44.0, 16.0, 0.0, 22.0));
    let right = build_right_pane(shell, ui, &mut dirty_settings, &mut reset_defaults, (64.0, 44.0, 48.0, 40.0), None);
    apply_changes(shell, ui, dirty_settings, reset_defaults);

    let close_id = id("sp-close");
    let ch = hover(ui, close_id);
    let cs = bounce(ui, close_id, 1.0, 0.92);
    let close_btn = row()
        .id(close_id)
        .size(32.0, 32.0)
        .radius(10.0)
        .center()
        .bg(CLOSE_BG.lerp(PILL_ACTIVE, ch))
        .stroke(1.0, BORDER_SUBTLE)
        .scale(cs)
        .child(icon("close", 14.0, TEXT))
        .absolute(Some(18.0), Some(18.0), None, None);

    // the card takes its own clicks, so a press on its background never reaches the dim behind it and closes everything
    let glass_on = blur_enabled(&shell.settings);
    let mut card = row()
        .id(id("sp-card"))
        .w_full()
        .h_full()
        .radius(20.0)
        .bg(if glass_on { MODAL_GLASS_BG } else { MODAL_BG })
        .stroke(1.0, BORDER_GLASS)
        .shadow(28.0, 90.0, Color::BLACK.with_alpha(0.55 * open))
        .clip()
        .opacity(open)
        .scale(0.96 + 0.04 * open)
        .offset(0.0, 18.0 * (1.0 - open))
        .child(sidebar)
        .child(div().w(1.0).h_full().no_shrink().bg(BORDER_GLASS))
        .child(right)
        .child(close_btn);
    if glass_on {
        card = card.glass(GLASS_BLUR, GLASS_SATURATION);
    }

    ui.render(scene, text_system, card, card_rect);
}

// a change still waiting to be saved goes to disk once its moment has passed or the settings close, before anything can return early
fn save_if_due(shell: &mut Shell, ui: &mut Ui) {
    let now = ui.time();
    if shell.settings_ui.save_at.is_some_and(|at| now >= at || !shell.settings_ui.open) {
        shell.settings_ui.save_at = None;
        shell.backend.update_settings(shell.settings.clone());
    } else if shell.settings_ui.save_at.is_some() {
        ui.keep_moving();
    }
}

// a category or a search result picked in the sidebar, which on a phone also opens its page
fn nav_clicks(shell: &mut Shell, ui: &mut Ui) {
    if !shell.settings_ui.open {
        return;
    }
    let prev_cat = shell.settings_ui.category;
    for cat in Category::ALL {
        if ui.clicked(id_at("sp-cat", cat as usize)) {
            if prev_cat == Category::Devices && cat != Category::Devices && shell.settings_ui.devices.is_pairing() {
                shell.backend.link_close_pairing();
            }
            shell.settings_ui.category = cat;
            shell.settings_ui.phone_page = true;
            shell.settings_ui.audio_lab_sub = None;
            shell.settings_ui.devices.reset_sub();
            shell.settings_ui.integrations.reset();
            if cat == Category::Storage {
                shell.backend.storage_stats();
            } else if cat == Category::Devices {
                shell.backend.link_state();
            }
        }
    }
    // search result clicks jump straight into the matching category/subpage
    let hits = search_matches(&shell.settings_ui.search);
    for (idx, hit) in hits.iter().enumerate() {
        if ui.clicked(id_at("sp-hit", idx)) {
            shell.settings_ui.category = hit.cat;
            shell.settings_ui.phone_page = true;
            shell.settings_ui.audio_lab_sub = hit.sub.filter(|_| hit.cat == Category::AudioLab);
            shell.settings_ui.integrations.reset();
            shell.settings_ui.integrations.sub = hit.sub.filter(|_| hit.cat == Category::Integrations);
            shell.settings_ui.search.clear();
            ui.blur();
        }
    }
}

// changes apply at once and reach the disk a moment after the last one, and a reset puts every setting back first
fn apply_changes(shell: &mut Shell, ui: &Ui, mut dirty: bool, reset: bool) {
    if reset {
        #[cfg(target_os = "linux")]
        let was_top_bar = crate::shell::settings_prefs::top_bar_controls_enabled(&shell.settings);
        shell.settings = AppSettings::default();
        #[cfg(target_os = "linux")]
        if was_top_bar {
            shell.set_top_bar_controls(false);
        }
        dirty = true;
        shell.toast("All settings reset to default.".into());
    }
    if dirty {
        shell.apply_settings();
        shell.settings_ui.save_at = Some(ui.time() + 0.6);
    }
}

// on a phone settings fill the screen under the tabs, the categories first and a category's page after a tap
fn draw_phone(shell: &mut Shell, ui: &mut Ui, scene: &mut Scene, text_system: &mut TextSystem, w: f32, h: f32, open: f32) {
    let (mut dirty, mut reset) = (false, false);
    let top = shell.insets.top + 10.0;
    let body = if shell.settings_ui.phone_page {
        let back = back_button(ui, id("sp-phone-back"), "Settings");
        build_right_pane(shell, ui, &mut dirty, &mut reset, (top, 18.0, 40.0, 18.0), Some(back))
    } else {
        build_sidebar(shell, ui, w, (top + 6.0, 18.0, 0.0, 18.0))
    };
    apply_changes(shell, ui, dirty, reset);
    let page = col().id(id("sp-card")).w_full().h_full().bg(Color::BLACK).opacity(open).offset(0.0, 24.0 * (1.0 - open)).child(body);
    ui.render(scene, text_system, page, Rect::new(0.0, 0.0, w, h));
    shell.settings_ui.phone_covers = open >= 0.999;
}

fn build_sidebar<'a>(shell: &mut Shell, ui: &mut Ui, width: f32, pad: (f32, f32, f32, f32)) -> El<'a> {
    let (search_el, _, _) = text_field(
        ui,
        id("sp-search"),
        &mut shell.settings_ui.search,
        TextFieldOpts {
            placeholder: "Search settings",
            max_len: 48,
            icon: Some("search"),
            clearable: true,
            height: 38.0,
            radius: 19.0,
            font_size: 13.0,
            ..TextFieldOpts::default()
        },
    );

    let mut list = col().scroll_y(id("sp-list-scroll")).grow(1.0).min_h(0.0).gap(4.0).pad(12.0, 0.0, 22.0, 0.0);
    let query = shell.settings_ui.search.trim();
    if !query.is_empty() {
        let hits = search_matches(query);
        if hits.is_empty() {
            list = list.child(text("No settings match that.", font(13.0, TEXT_SECONDARY)).margin(10.0, 0.0, 0.0, 10.0));
        } else {
            for (idx, hit) in hits.into_iter().enumerate() {
                let me = id_at("sp-hit", idx);
                let h = hover(ui, me);
                list = list.child(
                    col()
                        .id(me)
                        .w_full()
                        .pad(10.0, 14.0, 10.0, 14.0)
                        .radius(16.0)
                        .gap(2.0)
                        .bg(Color::WHITE.with_alpha(0.06 + 0.08 * h))
                        .child(text(hit.title, bold(13.5, TEXT).lines(1)))
                        .child(text(hit.cat.label(), font(11.5, TEXT_SECONDARY).lines(1))),
                );
            }
        }
    } else {
        for (g_idx, (group_label, cats)) in SIDEBAR_GROUPS.iter().enumerate() {
            list = list.child(
                text_raw(*group_label, bold(10.5, TEXT_TERTIARY).tracking(0.08))
                    .margin(if g_idx == 0 { 6.0 } else { 14.0 }, 0.0, 4.0, 10.0),
            );
            for &cat in *cats {
                let me = id_at("sp-cat", cat as usize);
                // a phone's list only leads somewhere, so nothing in it stays lit
                let active = !shell.phone && shell.settings_ui.category == cat;
                let h = hover(ui, me);
                let bg = if active { PILL_ACTIVE } else { SURFACE_HOVER.with_alpha(h) };
                let badge = row()
                    .size(28.0, 28.0)
                    .radius(8.0)
                    .center()
                    .no_shrink()
                    .bg(Color::WHITE.with_alpha(if active { 0.14 } else { 0.06 }))
                    .child(icon(cat.icon(), 14.0, Color::WHITE.with_alpha(if active { 1.0 } else { 0.80 })));
                let item = row()
                    .id(me)
                    .w_full()
                    .min_h(38.0)
                    .px(10.0)
                    .py(6.0)
                    .gap(10.0)
                    .radius(10.0)
                    .bg(bg)
                    .stroke(1.0, if active { BORDER_SUBTLE } else { Color::TRANSPARENT })
                    .child(badge)
                    .child(text(cat.label(), bold(13.5, Color::WHITE.with_alpha(if active { 1.0 } else { 0.86 })).lines(1)).grow(1.0).min_w(0.0))
                    .child_if(shell.phone, || icon("chevron", 12.0, Color::WHITE.with_alpha(0.4)));
                list = list.child(item);
            }
        }
    }

    col()
        .w(width)
        .h_full()
        .no_shrink()
        .pad(pad.0, pad.1, pad.2, pad.3)
        .child(text("Settings", bold(34.0, TEXT).tracking(-0.03)).margin(0.0, 0.0, 16.0, 6.0))
        .child(search_el)
        .child(list)
}

fn build_right_pane<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool, reset_defaults: &mut bool, pad: (f32, f32, f32, f32), head: Option<El<'a>>) -> El<'a> {
    let scroll_id = id_at("sp-pane", shell.settings_ui.category as usize);
    let body = match shell.settings_ui.category {
        Category::AudioLab => render_audio_lab(shell, ui, dirty),
        Category::Playback => render_playback(shell, ui, dirty),
        Category::NowPlaying => render_now_playing(shell, ui, dirty),
        Category::Behavior => render_behavior(shell, ui, dirty),
        Category::Appearance => render_appearance(shell, ui, dirty),
        Category::Storage => render_storage(shell, ui),
        Category::Devices => devices::render(shell, ui, dirty),
        Category::Integrations => settings_integrations::render(shell, ui, dirty),
        Category::Modules => super::settings_modules::render(shell, ui),
        Category::Profiles => super::profiles::settings_page(shell, ui),
        Category::Local => render_local(shell, ui, dirty),
        Category::Advanced => render_advanced(shell, ui, dirty, reset_defaults),
        Category::Experimental => render_experimental(shell, ui),
    };
    // while a phone is steered, these same settings win on it too, so a line up top says so
    let body = match shell.steering_remote_name().filter(|_| shell.steer.is_some()) {
        Some(phone) => col()
            .w_full()
            .child(text(crate::i18n::tr(format!("While you control {phone}, the settings you change here change there too.").into()), font(13.0, TEXT_SECONDARY).line_height(1.4)).margin(0.0, 0.0, 14.0, 6.0))
            .child(body),
        None => body,
    };
    col().scroll_y(scroll_id).grow(1.0).min_w(0.0).h_full().pad(pad.0, pad.1, pad.2, pad.3).child_opt(head).child(body)
}

// shared helpers for section titles, card groups and rows
pub(super) fn section_title<'a>(label: &'static str) -> El<'a> {
    text(label, bold(12.5, TEXT_SECONDARY).tracking(0.01)).margin(18.0, 0.0, 8.0, 8.0)
}

pub(super) fn page_title<'a>(label: &'static str) -> El<'a> {
    text(label, bold(26.0, TEXT).tracking(-0.025)).margin(0.0, 0.0, 14.0, 4.0)
}

pub(super) fn card_group<'a>() -> El<'a> {
    col().w_full().radius(16.0).bg(CARD_BG).stroke(1.0, BORDER_SUBTLE).pad(6.0, 6.0, 6.0, 6.0).gap(2.0)
}

pub(super) fn row_divider<'a>() -> El<'a> {
    div().w_full().h(1.0).px(16.0).child(div().w_full().h(1.0).bg(Color::WHITE.with_alpha(0.05)))
}

pub(super) fn light_badge<'a>(icon_name: &'static str) -> El<'a> {
    row()
        .size(34.0, 34.0)
        .radius(17.0)
        .center()
        .no_shrink()
        .bg(BADGE_BG)
        .child(icon(icon_name, 16.0, BADGE_INK))
}

pub(super) fn back_button<'a>(ui: &mut Ui, me: Id, label: &'static str) -> El<'a> {
    let h = hover(ui, me);
    row()
        .id(me)
        .self_start()
        .gap(6.0)
        .px(12.0)
        .py(7.0)
        .radius(999.0)
        .bg(Color::WHITE.with_alpha(0.07 + 0.08 * h))
        .margin(0.0, 0.0, 14.0, 0.0)
        .child(icon("arrowLeft", 14.0, TEXT))
        .child(text(label, bold(13.0, TEXT)))
}

pub(super) fn toggle_row<'a>(
    ui: &mut Ui,
    me: Id,
    icon_name: Option<&'static str>,
    title: &'static str,
    on: bool,
) -> (El<'a>, bool) {
    toggle_row_inner(ui, me, icon_name, title, None, on)
}

#[cfg(target_os = "linux")]
pub(super) fn toggle_row_note<'a>(
    ui: &mut Ui,
    me: Id,
    icon_name: Option<&'static str>,
    title: &'static str,
    note: (&'static str, Color),
    on: bool,
) -> (El<'a>, bool) {
    toggle_row_inner(ui, me, icon_name, title, Some(note), on)
}

fn toggle_row_inner<'a>(
    ui: &mut Ui,
    me: Id,
    icon_name: Option<&'static str>,
    title: &'static str,
    note: Option<(&'static str, Color)>,
    on: bool,
) -> (El<'a>, bool) {
    let flipped = ui.clicked(me);
    let h = hover(ui, me);
    let copy = match note {
        Some((msg, color)) => col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(text(title, bold(14.0, TEXT)))
            .child(text(msg, font(11.5, color).lines(2))),
        None => col().grow(1.0).min_w(0.0).child(text(title, bold(14.0, TEXT))),
    };
    let mut r = row()
        .id(me)
        .w_full()
        .min_h(52.0)
        .px(14.0)
        .py(10.0)
        .gap(13.0)
        .radius(20.0)
        .bg(Color::WHITE.with_alpha(0.05 * h));
    if let Some(ic) = icon_name {
        r = r.child(light_badge(ic));
    }
    r = r.child(copy).child(toggle_switch(ui, me, on));
    (r, flipped)
}

pub(super) fn action_pill<'a>(ui: &mut Ui, me: Id, label: impl crate::ui::IntoText<'a>, danger: bool, solid: bool) -> El<'a> {
    let h = hover(ui, me);
    let s = bounce(ui, me, 1.02, 0.96);
    let (bg, fg) = if solid {
        (Color::WHITE.with_alpha(0.92 + 0.08 * h), Color::BLACK)
    } else if danger {
        (Color::rgba(1.0, 0.35, 0.35, 0.14 + 0.08 * h), DANGER)
    } else {
        (Color::WHITE.with_alpha(0.09 + 0.08 * h), TEXT)
    };
    row()
        .id(me)
        .px(16.0)
        .py(10.0)
        .radius(14.0)
        .center()
        .bg(bg)
        .scale(s)
        .child(text(label, bold(13.0, fg)))
}

pub(super) fn slider_row<'a>(
    ui: &mut Ui,
    me: Id,
    title: impl crate::ui::IntoText<'a>,
    val_label: String,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
) -> (El<'a>, Option<f32>) {
    let (sl, changed) = slider(ui, me, value, min, max, step);
    let head = row()
        .w_full()
        .justify_between()
        .align_center()
        .child(text(title, bold(14.0, TEXT)))
        .child(
            row()
                .px(10.0)
                .py(3.0)
                .radius(999.0)
                .bg(Color::WHITE.with_alpha(0.09))
                .child(text(val_label, bold(12.0, TEXT))),
        );
    let block = col().w_full().px(14.0).py(10.0).gap(6.0).child(head).child(sl);
    (block, changed)
}

#[derive(Clone, Copy)]
enum BentoMotif {
    Arcs,
    Blocks,
    Bars,
    Pills,
    Grid,
}

fn paint_bento_motif(p: &mut Painter<'_>, r: Rect, motif: BentoMotif, tint: Color) {
    p.scene.push_clip(r, 16.0);
    p.scene.fill(
        r,
        16.0,
        Fill::Radial {
            center: (r.right() - 18.0, r.y + 18.0),
            radius: (r.w * 0.58, r.h * 0.85),
            inner: tint.with_alpha(0.09),
            outer: tint.with_alpha(0.0),
            eased: true,
        },
    );
    let fill = tint.with_alpha(0.08);
    let stroke = tint.with_alpha(0.14);
    match motif {
        BentoMotif::Arcs => {
            let (cx, cy) = (r.right() - 8.0, r.y + 6.0);
            for (rad, a_fill, a_stroke) in [(60.0f32, 0.05f32, 0.12f32), (38.0, 0.07, 0.14), (20.0, 0.10, 0.0)] {
                let circle = Rect::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0);
                p.scene.fill(circle, rad, tint.with_alpha(a_fill));
                if a_stroke > 0.0 {
                    p.scene.stroke(circle, rad, 1.0, tint.with_alpha(a_stroke));
                }
            }
        }
        BentoMotif::Blocks => {
            let b1 = Rect::new(r.right() - 46.0, r.y - 14.0, 64.0, 48.0);
            let b2 = Rect::new(r.right() - 24.0, r.y + 14.0, 42.0, 42.0);
            p.scene.fill(b1, 14.0, fill);
            p.scene.stroke(b1, 14.0, 1.0, stroke);
            p.scene.fill(b2, 11.0, tint.with_alpha(0.11));
        }
        BentoMotif::Bars => {
            let heights = [34.0f32, 54.0, 40.0, 62.0, 28.0];
            let (bw, gap) = (8.0f32, 5.0f32);
            let start_x = r.right() - (heights.len() as f32 * (bw + gap)) + 2.0;
            for (i, bh) in heights.into_iter().enumerate() {
                let bar = Rect::new(start_x + i as f32 * (bw + gap), r.y - 10.0, bw, bh);
                p.scene.fill(bar, 4.0, tint.with_alpha(if i % 2 == 1 { 0.13 } else { 0.07 }));
            }
        }
        BentoMotif::Pills => {
            let p1 = Rect::new(r.right() - 62.0, r.y - 6.0, 82.0, 24.0);
            let p2 = Rect::new(r.right() - 42.0, r.y + 24.0, 58.0, 20.0);
            p.scene.fill(p1, 12.0, fill);
            p.scene.stroke(p1, 12.0, 1.0, stroke);
            p.scene.fill(p2, 10.0, tint.with_alpha(0.11));
        }
        BentoMotif::Grid => {
            let (sz, gap) = (26.0f32, 6.0f32);
            let x0 = r.right() - (sz * 2.0 + gap) + 10.0;
            let y0 = r.y - 8.0;
            for row_i in 0..2 {
                for col_i in 0..2 {
                    let cell = Rect::new(x0 + col_i as f32 * (sz + gap), y0 + row_i as f32 * (sz + gap), sz, sz);
                    let a = if (row_i + col_i) % 2 == 0 { 0.11 } else { 0.06 };
                    p.scene.fill(cell, 7.0, tint.with_alpha(a));
                    p.scene.stroke(cell, 7.0, 1.0, stroke);
                }
            }
        }
    }
    p.scene.pop_clip();
}

fn bento_row<'a>(phone: bool, left: El<'a>, right: El<'a>) -> El<'a> {
    if phone {
        col().w_full().gap(10.0).child(left.w_full()).child(right.w_full())
    } else {
        row()
            .w_full()
            .gap(12.0)
            .child(left.grow(1.0).w(0.0).min_w(0.0))
            .child(right.grow(1.0).w(0.0).min_w(0.0))
    }
}

fn bento_badge<'a>(icon_name: &'static str) -> El<'a> {
    row()
        .size(34.0, 34.0)
        .radius(10.0)
        .center()
        .no_shrink()
        .bg(SURFACE_HOVER)
        .stroke(1.0, BORDER_SUBTLE)
        .child(icon(icon_name, 16.0, TEXT))
}

fn bento_card_frame<'a>(me: Id, h: f32, active_border: bool, motif: BentoMotif, tint: Color, content: El<'a>) -> El<'a> {
    div()
        .id(me)
        .radius(16.0)
        .bg(CARD_BG.lerp(SURFACE_HOVER, h))
        .stroke(1.0, if active_border { Color::WHITE.with_alpha(0.28) } else { BORDER_SUBTLE })
        .clip()
        .child(paint(move |p: &mut Painter<'_>, r: Rect| paint_bento_motif(p, r, motif, tint)).absolute(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .child(content)
}

#[allow(clippy::too_many_arguments)]
fn bento_toggle_card<'a>(
    ui: &mut Ui,
    me: Id,
    icon_name: &'static str,
    title: &'static str,
    subtitle: &'static str,
    on: bool,
    motif: BentoMotif,
    tint: Color,
) -> (El<'a>, bool) {
    let flipped = ui.clicked(me);
    let h = hover(ui, me);
    let inner = col()
        .w_full()
        .min_h(112.0)
        .p(16.0)
        .gap(14.0)
        .justify_between()
        .child(
            row()
                .w_full()
                .justify_between()
                .align_center()
                .child(bento_badge(icon_name))
                .child(toggle_switch(ui, me, on)),
        )
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(2.0)
                .child(text(title, bold(14.5, TEXT).lines(1)))
                .child(text(subtitle, font(12.0, TEXT_SECONDARY).lines(1))),
        );
    (bento_card_frame(me, h, false, motif, tint, inner), flipped)
}

// audio lab, with the 2-column bento hub, the equalizer, transition and audio quality

fn render_audio_lab<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    if ui.clicked(id("alab-back")) {
        shell.settings_ui.audio_lab_sub = None;
    }
    if ui.clicked(id("alab-open-eq")) {
        shell.settings_ui.audio_lab_sub = Some("eq");
    }
    if ui.clicked(id("alab-open-quality")) {
        shell.settings_ui.audio_lab_sub = Some("quality");
    }
    if ui.clicked(id("alab-open-transition")) {
        shell.settings_ui.audio_lab_sub = Some("transition");
    }

    match shell.settings_ui.audio_lab_sub {
        Some("eq") => render_equalizer(shell, ui, dirty),
        Some("quality") => render_audio_quality(shell, ui, dirty),
        Some("transition") => render_transition_page(shell, ui, dirty),
        _ => {
            let eq = build_eq_settings(&shell.settings);
            let eq_on = eq.enabled;
            let quality_label = match shell.settings.audio_quality.as_str() {
                "high" => "High",
                "low" => "Low",
                _ => "Auto",
            };
            let quality_sub = match shell.settings.audio_quality.as_str() {
                "high" => "Highest stream quality",
                "low" => "Reduced data usage",
                _ => "Adaptive bitrate",
            };
            let t_mode = pref_str(&shell.settings, &["playback", "transition"], "gapless");
            let t_secs = pref_f32(&shell.settings, &["playback", "crossfadeSecs"], 6.0).clamp(1.0, 12.0);
            let t_cross = t_mode == "crossfade";
            let t_label = if t_cross {
                format!("Crossfade · {}s", t_secs.round() as i32)
            } else {
                "Gapless".to_string()
            };
            let t_overlap = if t_cross { 0.18 + 0.62 * (t_secs - 1.0) / 11.0 } else { 0.04 };

            let eq_id = id("alab-open-eq");
            let eq_h = hover(ui, eq_id);
            let eq_card = bento_card_frame(
                eq_id,
                eq_h,
                eq_on,
                BentoMotif::Bars,
                MOTIF_SLATE,
                col()
                    .w_full()
                    .min_h(168.0)
                    .p(16.0)
                    .gap(12.0)
                    .justify_between()
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .align_center()
                            .child(bento_badge("volume"))
                            .child(
                                row()
                                    .gap(7.0)
                                    .align_center()
                                    .child(div().size(6.0, 6.0).radius(3.0).bg(if eq_on { GREEN } else { TEXT_TERTIARY }))
                                    .child(text(if eq_on { "Active" } else { "Off" }, bold(11.5, if eq_on { TEXT } else { TEXT_SECONDARY })))
                                    .child(icon("chevron", 14.0, TEXT_SECONDARY)),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(52.0)
                            .radius(10.0)
                            .bg(Color::hex(0x121215))
                            .stroke(1.0, BORDER_SUBTLE)
                            .px(8.0)
                            .py(6.0)
                            .child(paint(move |p: &mut Painter<'_>, r: Rect| draw_eq_curve(p, r, &eq, false)).w_full().h_full()),
                    )
                    .child(
                        col()
                            .gap(2.0)
                            .child(text("Equalizer", bold(15.0, TEXT).lines(1)))
                            .child(text(if eq_on { "6-band parametric · Active" } else { "6-band parametric · Off" }, font(12.0, TEXT_SECONDARY).lines(1))),
                    ),
            );

            let tr_id = id("alab-open-transition");
            let tr_h = hover(ui, tr_id);
            let trans_preview = transition_picture::picture(ui, id("alab-trans-pic"), t_overlap, t_cross).w_full().h_full();
            let tr_card = bento_card_frame(
                tr_id,
                tr_h,
                t_cross,
                BentoMotif::Arcs,
                MOTIF_SAGE,
                col()
                    .w_full()
                    .min_h(168.0)
                    .p(16.0)
                    .gap(12.0)
                    .justify_between()
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .align_center()
                            .child(bento_badge("shuffle"))
                            .child(
                                row()
                                    .gap(7.0)
                                    .align_center()
                                    .child_if(t_cross, || div().size(6.0, 6.0).radius(3.0).bg(GREEN))
                                    .child(icon("chevron", 14.0, TEXT_SECONDARY)),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(52.0)
                            .radius(10.0)
                            .bg(Color::hex(0x121215))
                            .stroke(1.0, BORDER_SUBTLE)
                            .px(8.0)
                            .py(6.0)
                            .child(trans_preview),
                    )
                    .child(
                        col()
                            .gap(2.0)
                            .child(text("Transition", bold(15.0, TEXT).lines(1)))
                            .child(text(t_label, font(12.0, TEXT_SECONDARY).lines(1))),
                    ),
            );

            let q_id = id("alab-open-quality");
            let q_h = hover(ui, q_id);
            let q_card = bento_card_frame(
                q_id,
                q_h,
                false,
                BentoMotif::Blocks,
                MOTIF_AMBER,
                col()
                    .w_full()
                    .min_h(118.0)
                    .p(16.0)
                    .gap(14.0)
                    .justify_between()
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .align_center()
                            .child(bento_badge("sparkles"))
                            .child(
                                row()
                                    .gap(8.0)
                                    .align_center()
                                    .child(
                                        row()
                                            .px(10.0)
                                            .py(3.0)
                                            .radius(999.0)
                                            .bg(PILL_ACTIVE)
                                            .stroke(1.0, BORDER_SUBTLE)
                                            .child(text(quality_label, bold(11.5, TEXT))),
                                    )
                                    .child(icon("chevron", 14.0, TEXT_SECONDARY)),
                            ),
                    )
                    .child(
                        col()
                            .gap(2.0)
                            .child(text("Audio Quality", bold(15.0, TEXT).lines(1)))
                            .child(text(quality_sub, font(12.0, TEXT_SECONDARY).lines(1))),
                    ),
            );

            let (norm_card, flip_norm) = bento_toggle_card(
                ui,
                id("alab-norm-toggle"),
                "volume",
                "Even out songs",
                if shell.settings.normalize_volume { "Loudness normalised" } else { "Original dynamics" },
                shell.settings.normalize_volume,
                BentoMotif::Pills,
                MOTIF_PLUM,
            );
            if flip_norm {
                shell.settings.normalize_volume = !shell.settings.normalize_volume;
                *dirty = true;
            }

            col()
                .w_full()
                .gap(12.0)
                .child(page_title("Audio Lab"))
                .child(bento_row(shell.phone, eq_card, tr_card))
                .child(bento_row(shell.phone, q_card, norm_card))
        }
    }
}

fn render_transition_page<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let body = transition_section(shell, ui, dirty);
    col().w_full().child(back_button(ui, id("alab-back"), "Audio Lab")).child(page_title("Transition")).child(body)
}

fn render_equalizer<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let enabled = pref_bool(&shell.settings, &["audioLab", "eq", "enabled"], false);
    let auto_preamp = pref_bool(&shell.settings, &["audioLab", "eq", "autoPreamp"], true);
    let preamp = pref_f32(&shell.settings, &["audioLab", "eq", "preamp"], 0.0);
    let preset_id = pref_str(&shell.settings, &["audioLab", "eq", "presetId"], "flat").to_string();
    let mut gains = eq_gains(&shell.settings);
    if !shell.settings_ui.eq_curve_ready {
        shell.settings_ui.eq_curve_draft = pref_str(&shell.settings, &["audioLab", "eq", "curve"], "").to_string();
        shell.settings_ui.eq_curve_ready = true;
    }

    let (master_row, flip_master) = toggle_row(ui, id("eq-master"), Some("volume"), "Enable equalizer (alpha)", enabled);
    if flip_master {
        set_pref(&mut shell.settings, &["audioLab", "eq", "enabled"], json!(!enabled));
        *dirty = true;
    }

    // preset chips
    let mut presets_row = row().w_full().wrap().gap(7.0).margin(10.0, 0.0, 12.0, 0.0);
    for (idx, preset) in EQ_PRESETS.iter().enumerate() {
        let me = id_at("eq-preset", idx);
        if ui.clicked(me) {
            gains = preset.gains;
            set_eq_gains(&mut shell.settings, gains, preset.id);
            // a preset plays the bands again, so any measured curve steps aside
            set_pref(&mut shell.settings, &["audioLab", "eq", "curve"], json!(""));
            shell.settings_ui.eq_curve_draft.clear();
            set_pref(&mut shell.settings, &["audioLab", "eq", "enabled"], json!(true));
            *dirty = true;
        }
        let active = preset_id == preset.id;
        let h = hover(ui, me);
        presets_row = presets_row.child(
            row()
                .id(me)
                .px(13.0)
                .py(7.0)
                .radius(999.0)
                .bg(if active { Color::WHITE } else { Color::WHITE.with_alpha(0.09 + 0.07 * h) })
                .child(text(preset.name, bold(12.5, if active { Color::BLACK } else { TEXT }))),
        );
    }

    let eq_preview = build_eq_settings(&shell.settings);
    let graph = div()
        .w_full()
        .h(132.0)
        .radius(22.0)
        .bg(Color::hex(0x111113))
        .stroke(1.0, Color::WHITE.with_alpha(0.06))
        .p(12.0)
        .child(paint(move |p: &mut Painter<'_>, r: Rect| draw_eq_curve(p, r, &eq_preview, true)).w_full().h_full());

    // 6 band sliders
    let mut bands_card = card_group();
    for i in 0..6 {
        let me = id_at("eq-band", i);
        let (sl, changed) = slider(ui, me, gains[i], -12.0, 12.0, 0.5);
        if let Some(v) = changed {
            gains[i] = v;
            set_eq_gains(&mut shell.settings, gains, "custom");
            *dirty = true;
        }
        let db_str = format!("{:+.1} dB", gains[i]);
        bands_card = bands_card.child(
            row()
                .w_full()
                .px(14.0)
                .py(5.0)
                .gap(12.0)
                .align_center()
                .child(text(format!("{} Hz", EQ_LABELS[i]), bold(12.5, TEXT_SECONDARY)).w(54.0).no_shrink())
                .child(div().grow(1.0).min_w(0.0).child(sl))
                .child(text(db_str, bold(12.0, TEXT)).w(56.0).no_shrink()),
        );
    }

    // a measured response curve pasted as GraphicEQ, fitted into narrow bands and played instead of the sliders, like bitchord's curve mode
    let curve_pref = pref_str(&shell.settings, &["audioLab", "eq", "curve"], "").to_string();
    let curve_on = crate::audio::eq::parse_graphiceq(&curve_pref).is_some();
    let (curve_field, _, _) = text_field(ui, id("eq-curve"), &mut shell.settings_ui.eq_curve_draft, TextFieldOpts { placeholder: "GraphicEQ: 20 -4.0; 25 -3.0; 31 -2.0; …", max_len: 4096, ..TextFieldOpts::default() });
    let draft_ok = crate::audio::eq::parse_graphiceq(&shell.settings_ui.eq_curve_draft).is_some();
    if ui.clicked(id("eq-curve-apply")) && draft_ok {
        let v = shell.settings_ui.eq_curve_draft.trim().to_string();
        set_pref(&mut shell.settings, &["audioLab", "eq", "curve"], json!(v));
        *dirty = true;
    }
    if ui.clicked(id("eq-curve-clear")) {
        set_pref(&mut shell.settings, &["audioLab", "eq", "curve"], json!(""));
        shell.settings_ui.eq_curve_draft.clear();
        *dirty = true;
    }
    let mut curve_card = card_group()
        .pad(14.0, 14.0, 14.0, 14.0)
        .gap(10.0)
        .child(text("Response curve (GraphicEQ)", bold(13.5, TEXT)))
        .child(curve_field);
    if !shell.settings_ui.eq_curve_draft.trim().is_empty() && !draft_ok {
        curve_card = curve_card.child(text("Curve not understood — check the numbers.", font(12.5, Color::hex(0xe5534b))));
    }
    curve_card = curve_card.child(
        row()
            .gap(8.0)
            .child(action_pill(ui, id("eq-curve-apply"), "Apply curve", false, true))
            .child(action_pill(ui, id("eq-curve-clear"), "Clear curve", false, false)),
    );
    if curve_on {
        curve_card = curve_card.child(text("curve playing instead of the bands", font(12.0, TEXT_SECONDARY)));
    }
    let bands_note = card_group().child(row().px(14.0).py(12.0).child(text("curve playing instead of the bands", font(12.5, TEXT_SECONDARY))));

    let (auto_row, flip_auto) = toggle_row(ui, id("eq-auto-pre"), None, "Auto-preamp", auto_preamp);
    if flip_auto {
        set_pref(&mut shell.settings, &["audioLab", "eq", "autoPreamp"], json!(!auto_preamp));
        *dirty = true;
    }
    let (pre_row, pre_changed) = slider_row(
        ui,
        id("eq-preamp"),
        "Preamp",
        format!("{:+.1} dB", preamp),
        preamp,
        -12.0,
        12.0,
        0.5,
    );
    if let Some(v) = pre_changed {
        set_pref(&mut shell.settings, &["audioLab", "eq", "preamp"], json!(v));
        *dirty = true;
    }
    // the convolver: an impulse file (wav or sofa) convolved into everything, jamesdsp style
    let conv_on = pref_bool(&shell.settings, &["audioLab", "conv", "enabled"], false);
    let (conv_row, conv_flip) = toggle_row(ui, id("conv-on"), Some("volume"), "Convolver", conv_on);
    if conv_flip {
        set_pref(&mut shell.settings, &["audioLab", "conv", "enabled"], json!(!conv_on));
        *dirty = true;
    }
    let wet = pref_f32(&shell.settings, &["audioLab", "conv", "wet"], 0.7).clamp(0.0, 1.0);
    let (wet_row, wet_changed) = slider_row(ui, id("conv-wet"), "Wet mix", format!("{}%", (wet * 100.0).round() as i32), wet, 0.0, 1.0, 0.05);
    if let Some(v) = wet_changed {
        set_pref(&mut shell.settings, &["audioLab", "conv", "wet"], json!(v));
        *dirty = true;
    }
    let conv_path = pref_str(&shell.settings, &["audioLab", "conv", "path"], "").to_string();
    if ui.clicked(id("conv-pick")) {
        shell.backend.conv_pick_file();
    }
    if ui.clicked(id("conv-pick-rate")) {
        shell.backend.conv_pick_rate();
    }
    let conv_mode = pref_f32(&shell.settings, &["audioLab", "conv", "mode"], 0.0) as u32;
    if ui.clicked(id("conv-mode")) {
        set_pref(&mut shell.settings, &["audioLab", "conv", "mode"], json!((conv_mode + 1) % 3));
        *dirty = true;
    }
    let conv_rate = shell.player.stats().map(|s| s.output_rate).unwrap_or(48_000);
    if ui.clicked(id("conv-clear")) {
        set_pref(&mut shell.settings, &["audioLab", "conv", "path"], json!(""));
        *dirty = true;
    }
    let conv_name = if conv_path.is_empty() {
        "No impulse loaded".to_string()
    } else {
        std::path::Path::new(&conv_path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| conv_path.clone())
    };
    let conv_card = card_group()
        .child(conv_row)
        .child(row_divider())
        .child(wet_row)
        .child(row_divider())
        .child(row().w_full().px(14.0).py(10.0).gap(8.0).align_center().child(text("Impulse optimization", font(12.5, TEXT_SECONDARY)).grow(1.0).min_w(0.0)).child(action_pill(ui, id("conv-mode"), ["Original", "Shrink", "Minimum phase transform and shrink"][conv_mode as usize % 3], false, false)))
        .child(row_divider())
        .child(
            row()
                .w_full()
                .px(14.0)
                .py(10.0)
                .gap(8.0)
                .align_center()
                .child(text(conv_name, font(12.5, TEXT_SECONDARY).lines(1)).grow(1.0).min_w(0.0))
                .child(action_pill(ui, id("conv-pick"), "Choose impulse", false, true))
                .child(action_pill(ui, id("conv-clear"), "Clear", false, false)),
        )
        .child(row_divider())
        .child(row().w_full().px(14.0).py(10.0).gap(8.0).align_center().child(text(format!("This rate: {conv_rate} Hz"), font(12.5, TEXT_SECONDARY)).grow(1.0).min_w(0.0)).child(action_pill(ui, id("conv-pick-rate"), "Choose for this rate", false, false)));

    if ui.clicked(id("eq-reset")) {
        set_eq_gains(&mut shell.settings, [0.0; 6], "flat");
        set_pref(&mut shell.settings, &["audioLab", "eq", "preamp"], json!(0.0));
        set_pref(&mut shell.settings, &["audioLab", "eq", "curve"], json!(""));
        shell.settings_ui.eq_curve_draft.clear();
        *dirty = true;
    }

    col()
        .w_full()
        .child(back_button(ui, id("alab-back"), "Audio Lab"))
        .child(page_title("Equalizer"))
        .child(card_group().child(master_row))
        .child(presets_row)
        .child(graph.margin(0.0, 0.0, 12.0, 0.0))
        .child(curve_card.margin(0.0, 0.0, 12.0, 0.0))
        .child(if curve_on { bands_note } else { bands_card })
        .child(section_title("Headroom"))
        .child(card_group().child(auto_row).child(row_divider()).child(pre_row))
        .child(section_title("Convolver"))
        .child(conv_card)
        .child(row().margin(12.0, 0.0, 0.0, 0.0).child(action_pill(ui, id("eq-reset"), "Reset to Flat", false, false)))
}

fn eq_freq_u(freq: f32) -> f32 {
    ((freq / 20.0).ln() / (1000.0f32).ln()).clamp(0.0, 1.0)
}

fn draw_eq_curve(p: &mut Painter<'_>, r: Rect, eq: &crate::audio::eq::EqSettings, detailed: bool) {
    let mid_y = r.y + r.h * 0.5;
    if detailed {
        for frac in [0.25, 0.75] {
            p.scene.fill(Rect::new(r.x, r.y + r.h * frac, r.w, 1.0), 0.0, Color::WHITE.with_alpha(0.045));
        }
        // log-spaced vertical gridlines aligning near the 6 EQ center frequencies
        for freq in EQ_FREQS {
            let gx = r.x + eq_freq_u(freq) * r.w;
            p.scene.fill(Rect::new(gx, r.y, 1.0, r.h), 0.0, Color::WHITE.with_alpha(0.045));
        }
    }
    p.scene.fill(Rect::new(r.x, mid_y, r.w, 1.0), 0.0, Color::WHITE.with_alpha(if detailed { 0.14 } else { 0.11 }));

    let samples = if detailed { 220 } else { 64 };
    let color = if eq.enabled { Color::WHITE } else { Color::WHITE.with_alpha(0.38) };
    let flat_eq = crate::audio::eq::EqSettings { preamp_db: 0.0, ..eq.clone() };
    let y_at_u = |u: f32| -> (f32, f32) {
        let freq = 20.0 * (1000.0f32).powf(u);
        let db = if eq.enabled { curve_db(&flat_eq, freq, 48_000.0).clamp(-13.0, 13.0) } else { 0.0 };
        let x = r.x + u * r.w;
        let y = mid_y - (db / 14.0) * (r.h * 0.44);
        (x, y)
    };

    let pts: Vec<(f32, f32)> = (0..samples).map(|i| y_at_u(i as f32 / (samples - 1) as f32)).collect();

    // soft layered fill under boosted/cut curve regions
    if detailed {
        let col_w = (r.w / (samples - 1) as f32) + 0.6;
        for &(x, y) in &pts {
            let dist = (y - mid_y).abs();
            if dist > 0.6 {
                p.scene.fill(Rect::new(x - col_w * 0.5, y.min(mid_y), col_w, dist), 0.0, color.with_alpha(0.08));
            }
        }
    }

    // continuous anti-aliased curve pass using feathered overlapping discs interpolated along steep slopes
    let stroke_r = if detailed { 1.45 } else { 1.05 };
    let feather = if detailed { 0.55 } else { 0.45 };
    let draw_ribbon = |scene: &mut crate::gfx::Scene, radius: f32, blur: f32, col: Color| {
        for pair in pts.windows(2) {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            let dist = ((x1 - x0).hypot(y1 - y0)).max(0.01);
            let sub_steps = ((dist / 1.1).ceil() as usize).clamp(1, 8);
            for s in 0..sub_steps {
                let t = s as f32 / sub_steps as f32;
                let cx = x0 + (x1 - x0) * t;
                let cy = y0 + (y1 - y0) * t;
                scene.soft(Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0), radius, blur, col);
            }
        }
        if let Some(&(lx, ly)) = pts.last() {
            scene.soft(Rect::new(lx - radius, ly - radius, radius * 2.0, radius * 2.0), radius, blur, col);
        }
    };

    if detailed && eq.enabled {
        draw_ribbon(p.scene, stroke_r * 2.4, 3.2, Color::WHITE.with_alpha(0.11));
    }
    draw_ribbon(p.scene, stroke_r, feather, color);

    // crisp frequency band handle dots along the curve in the editor view
    if detailed {
        for freq in EQ_FREQS {
            let (nx, ny) = y_at_u(eq_freq_u(freq));
            if eq.enabled {
                p.scene.fill(Rect::new(nx - 5.5, ny - 5.5, 11.0, 11.0), 5.5, Color::WHITE.with_alpha(0.16));
                p.scene.fill(Rect::new(nx - 3.2, ny - 3.2, 6.4, 6.4), 3.2, Color::WHITE);
            } else {
                p.scene.fill(Rect::new(nx - 2.4, ny - 2.4, 4.8, 4.8), 2.4, Color::WHITE.with_alpha(0.32));
            }
        }
    }
}

fn render_audio_quality<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let opts = [("auto", "Auto"), ("high", "High"), ("low", "Low")];
    let mut group = card_group();
    for (idx, (val, title)) in opts.iter().enumerate() {
        let me = id_at("aq-opt", idx);
        if ui.clicked(me) {
            shell.settings.audio_quality = (*val).to_string();
            shell.settings.high_quality_audio = *val != "low";
            *dirty = true;
        }
        let active = shell.settings.audio_quality == *val;
        let h = hover(ui, me);
        if idx > 0 {
            group = group.child(row_divider());
        }
        group = group.child(
            row()
                .id(me)
                .w_full()
                .min_h(52.0)
                .px(16.0)
                .py(12.0)
                .gap(12.0)
                .radius(20.0)
                .bg(Color::WHITE.with_alpha(if active { 0.08 } else { 0.04 * h }))
                .child(text(*title, bold(14.0, TEXT)).grow(1.0).min_w(0.0))
                .child(
                    div()
                        .size(18.0, 18.0)
                        .radius(9.0)
                        .stroke(2.0, if active { Color::WHITE } else { Color::WHITE.with_alpha(0.3) })
                        .center()
                        .child_if(active, || div().size(8.0, 8.0).radius(4.0).bg(Color::WHITE)),
                ),
        );
    }
    col().w_full().child(back_button(ui, id("alab-back"), "Audio Lab")).child(page_title("Audio Quality")).child(group)
}

// playback

fn render_playback<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let pause_mute = pref_bool(&shell.settings, &["playback", "pauseOnMute"], false);
    let remember = pref_bool(&shell.settings, &["playback", "rememberState"], true);
    let keep_shuffle = pref_bool(&shell.settings, &["playback", "persistentShuffle"], false);
    let skip_silence = pref_bool(&shell.settings, &["playback", "skipSilence"], false);
    let no_auto_skip = pref_bool(&shell.settings, &["playback", "disableAutoSkip"], false);
    let timeout = pref_f32(&shell.settings, &["playback", "skipTimeoutSecs"], 12.0);

    let (r_norm, f_norm) = toggle_row(ui, id("pb-norm"), Some("volume"), "Even out songs", shell.settings.normalize_volume);
    let (r_mute, f_mute) = toggle_row(ui, id("pb-mute"), Some("mute"), "Pause when muted", pause_mute);
    let (r_rem, f_rem) = toggle_row(ui, id("pb-rem"), Some("clock"), "Save last state", remember);
    let (r_shuf, f_shuf) = toggle_row(ui, id("pb-shuf"), Some("shuffle"), "Keep shuffle on", keep_shuffle);
    let (r_sil, f_sil) = toggle_row(ui, id("pb-sil"), Some("next"), "Skip silence", skip_silence);
    let (r_fail, f_fail) = toggle_row(ui, id("pb-fail"), Some("pause"), "Don't skip on failure", no_auto_skip);
    let (r_to, to_changed) = slider_row(ui, id("pb-timeout"), "Skip timeout", format!("{}s", timeout as i32), timeout, 5.0, 30.0, 1.0);
    let autoplay = autoplay_enabled(&shell.settings);
    let (r_auto, f_auto) = toggle_row(ui, id("pb-autoplay"), Some("radio"), "Autoplay", autoplay);
    if f_auto {
        set_pref(&mut shell.settings, &["playback", "autoplay"], json!(!autoplay));
        *dirty = true;
    }
    let transition = transition_section(shell, ui, dirty);

    if f_norm {
        shell.settings.normalize_volume = !shell.settings.normalize_volume;
        *dirty = true;
    }
    if f_mute {
        set_pref(&mut shell.settings, &["playback", "pauseOnMute"], json!(!pause_mute));
        *dirty = true;
    }
    if f_rem {
        set_pref(&mut shell.settings, &["playback", "rememberState"], json!(!remember));
        *dirty = true;
    }
    if f_shuf {
        set_pref(&mut shell.settings, &["playback", "persistentShuffle"], json!(!keep_shuffle));
        *dirty = true;
    }
    if f_sil {
        set_pref(&mut shell.settings, &["playback", "skipSilence"], json!(!skip_silence));
        *dirty = true;
    }
    if f_fail {
        set_pref(&mut shell.settings, &["playback", "disableAutoSkip"], json!(!no_auto_skip));
        *dirty = true;
    }
    if let Some(v) = to_changed {
        set_pref(&mut shell.settings, &["playback", "skipTimeoutSecs"], json!(v));
        *dirty = true;
    }

    col()
        .w_full()
        .child(page_title("Playback"))
        .child(card_group().child(r_auto).child(row_divider()).child(r_norm).child(row_divider()).child(r_mute).child(row_divider()).child(r_rem).child(row_divider()).child(r_shuf))
        .child(section_title("Transition"))
        .child(transition)
        .child(section_title("Skipping & Recovery"))
        .child(card_group().child(r_sil).child(row_divider()).child(r_fail).child(row_divider()).child(r_to))
}

// gapless or crossfade, each a card with the phone's picture of how the songs meet, and the fade's length under it
fn transition_section<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let mode = pref_str(&shell.settings, &["playback", "transition"], "gapless").to_string();
    let secs = pref_f32(&shell.settings, &["playback", "crossfadeSecs"], 6.0).clamp(1.0, 12.0);
    let modes = [("gapless", "Gapless", 0.04), ("crossfade", "Crossfade", 0.18 + 0.62 * (secs - 1.0) / 11.0)];
    let mut cards = row().w_full().gap(10.0);
    for (i, (key, label, overlap)) in modes.iter().enumerate() {
        let me = id_at("pb-transition", i);
        if ui.clicked(me) && mode != *key {
            set_pref(&mut shell.settings, &["playback", "transition"], json!(key));
            *dirty = true;
        }
        let picked = mode == *key;
        let h = hover(ui, me);
        let lit = ui.flag(crate::ui::sub(me, 3), picked, 0.3);
        let picture = transition_picture::picture(ui, me, *overlap, picked && *key == "crossfade").w_full().h(64.0);
        cards = cards.child(
            col()
                .id(me)
                .grow(1.0)
                .min_w(0.0)
                .p(14.0)
                .gap(10.0)
                .radius(24.0)
                .bg(CARD_BG.lerp(Color::hex(0x2a2a2a), h.max(lit * 0.6)))
                .stroke(1.5, Color::WHITE.with_alpha(0.5 * lit))
                .child(picture)
                .child(row().justify_between().align_center().child(text(*label, bold(14.0, TEXT))).child_if(picked, || icon("check", 15.0, TEXT))),
        );
    }
    let mut block = col().w_full().gap(10.0).child(cards);
    if mode == "crossfade" {
        let (r_len, len_changed) = slider_row(ui, id("pb-xfade"), "Length", format!("{}s", secs.round() as i32), secs, 1.0, 12.0, 1.0);
        if let Some(v) = len_changed {
            set_pref(&mut shell.settings, &["playback", "crossfadeSecs"], json!(v));
            *dirty = true;
        }
        block = block.child(card_group().child(r_len));
    }
    block
}

// now playing

fn render_now_playing<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let size = (shell.settings.lyrics_size as f32).clamp(0.8, 1.35);
    let high_bloom = high_bloom_enabled(&shell.settings);
    let romanize = romanize_enabled(&shell.settings);
    // the switch shows what was picked, and data saver can still keep covers still without flipping it
    let anim_covers = pref_bool(&shell.settings, &["nowPlaying", "animatedCovers"], true);

    let (r_size, size_changed) = slider_row(
        ui,
        id("np-ly-size"),
        "Lyrics text size",
        format!("{}%", (size * 100.0).round() as i32),
        size,
        0.8,
        1.35,
        0.05,
    );
    let offset_s = (shell.settings.lyrics_offset_ms as f32 / 1000.0).clamp(-5.0, 5.0);
    let offset_label = if shell.settings.lyrics_offset_ms == 0 {
        "0.00s".to_string()
    } else {
        format!("{:+.2}s", offset_s)
    };
    let (r_offset, offset_changed) = slider_row(ui, id("np-ly-offset"), "Lyrics timing offset", offset_label, offset_s, -5.0, 5.0, 0.05);
    let (r_rom, f_rom) = bento_toggle_card(
        ui,
        id("np-ly-rom"),
        "lyrics",
        "Romanise lyrics",
        if romanize { "Phonetic readings" } else { "Original script" },
        romanize,
        BentoMotif::Pills,
        MOTIF_SAGE,
    );
    let hangul = super::settings_prefs::hangul_readings(&shell.settings);
    let (r_hangul, f_hangul) = toggle_row(ui, id("np-ly-hangul"), Some("lyrics"), "Readings in Hangul (Japanese, Chinese)", hangul);
    let (r_blur, f_blur) = bento_toggle_card(
        ui,
        id("np-ly-blur"),
        "expand",
        "Distance blur",
        if shell.settings.lyrics_blur { "Soft focus (<= 2.4px)" } else { "Sharp lyrics" },
        shell.settings.lyrics_blur,
        BentoMotif::Arcs,
        MOTIF_SLATE,
    );
    let (r_bloom, f_bloom) = bento_toggle_card(
        ui,
        id("np-ly-bloom"),
        "sparkles",
        "High quality bloom",
        if high_bloom { "Active lyric glow" } else { "Minimal text" },
        high_bloom,
        BentoMotif::Blocks,
        MOTIF_ROSE,
    );
    let (r_cov, f_cov) = bento_toggle_card(
        ui,
        id("np-anim-cov"),
        "album",
        "Animated covers",
        if anim_covers { "Apple Music motion" } else { "Static covers" },
        anim_covers,
        BentoMotif::Grid,
        MOTIF_AMBER,
    );
    let hq_cov = pref_bool(&shell.settings, &["nowPlaying", "canvasBestQuality"], true);
    let (r_hq, f_hq) = toggle_row(ui, id("np-anim-hq"), Some("expand"), "High quality animated covers", hq_cov);
    let yt_vid = pref_bool(&shell.settings, &["nowPlaying", "ytVideoBackground"], false);
    let (r_yt, f_yt) = toggle_row(ui, id("np-yt-vid"), Some("play"), "YouTube video background", yt_vid);
    let canvas_bg = canvas_background_enabled(&shell.settings);
    let (r_cbg, f_cbg) = toggle_row(ui, id("np-canvas-bg"), Some("sparkles"), "Show it behind the player too", canvas_bg);
    let style = player_style_section(shell, ui, dirty);
    if f_cbg {
        set_pref(&mut shell.settings, &["nowPlaying", "canvasBackground"], json!(!canvas_bg));
        *dirty = true;
    }
    if let Some(v) = size_changed {
        shell.settings.lyrics_size = v as f64;
        *dirty = true;
    }
    if let Some(v) = offset_changed {
        shell.settings.lyrics_offset_ms = (v * 1000.0).round() as i32;
        *dirty = true;
    }
    if f_rom {
        set_pref(&mut shell.settings, &["nowPlaying", "romanizeLyrics"], json!(!romanize));
        *dirty = true;
    }
    // the readings are worked out as lyrics load, so the song playing now loads its lyrics again to show the change at once
    if f_hangul {
        set_pref(&mut shell.settings, &["nowPlaying", "hangulReadings"], json!(!hangul));
        super::romanize::HANGUL.store(!hangul, std::sync::atomic::Ordering::Relaxed);
        if let (Some(song), super::LyricsState::Found(_)) = (shell.current.clone(), &shell.lyrics) {
            let pick = shell.lyrics_source.map_or(crate::backend::LyricsPick::Usual, crate::backend::LyricsPick::Provider);
            shell.backend.lyrics(song, pick);
        }
        *dirty = true;
    }
    if f_blur {
        shell.settings.lyrics_blur = !shell.settings.lyrics_blur;
        *dirty = true;
    }
    if f_bloom {
        set_pref(&mut shell.settings, &["nowPlaying", "lyricsHighBloom"], json!(!high_bloom));
        shell.settings.lyrics_glow = !high_bloom;
        *dirty = true;
    }
    if f_cov {
        set_pref(&mut shell.settings, &["nowPlaying", "animatedCovers"], json!(!anim_covers));
        *dirty = true;
    }
    if f_hq {
        set_pref(&mut shell.settings, &["nowPlaying", "canvasBestQuality"], json!(!hq_cov));
        *dirty = true;
    }
    if f_yt {
        set_pref(&mut shell.settings, &["nowPlaying", "ytVideoBackground"], json!(!yt_vid));
        *dirty = true;
    }
    if (f_cov || f_hq) && animated_covers_enabled(&shell.settings) {
        let hq = canvas_high_quality(&shell.settings);
        if let Some(song) = shell.current.clone() {
            shell.backend.canvas(song, hq);
        }
        if let Some((aid, url)) = shell.artist.as_ref().and_then(|a| Some((a.id.clone(), a.video()?.to_string()))) {
            shell.backend.artist_clip(&aid, &url, hq);
        }
        if let Some(page) = shell.route.as_ref() {
            if let Some(Ok(col_data)) = &page.loaded {
                let key = format!("{:?}", page.opened.id);
                let is_album = matches!(page.opened.id, crate::backend::CollectionId::Album(_));
                shell.backend.collection_canvas(key, col_data.title.clone(), col_data.subtitle.clone(), is_album, col_data.songs.first().cloned(), hq);
            }
        }
    }
    if (f_yt || f_hq) && yt_video_enabled(&shell.settings) {
        if let Some(song) = shell.current.clone() {
            shell.backend.video_stream(song, canvas_high_quality(&shell.settings));
        }
    }

    col()
        .w_full()
        .child(page_title("Now playing"))
        .child(section_title("Player style"))
        .child(style)
        .child(section_title("Lyrics & Artwork"))
        .child(
            col()
                .w_full()
                .gap(12.0)
                .child(bento_row(shell.phone, r_blur, r_bloom))
                .child(bento_row(shell.phone, r_rom, r_cov)),
        )
        .child(section_title("Fine-tuning"))
        .child(
            card_group()
                .child(r_size)
                .child(row_divider())
                .child(r_offset)
                .child_if(romanize, row_divider)
                .child_if(romanize, || r_hangul)
                .child_if(anim_covers, row_divider)
                .child_if(anim_covers, || r_hq)
                .child(row_divider())
                .child(r_yt)
                .child_if(anim_covers || yt_vid, row_divider)
                .child_if(anim_covers || yt_vid, || r_cbg),
        )
}

// square card or edge to edge, each card a tiny full player drawn with the playing song's cover
fn player_style_section<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let square = square_player(&shell.settings);
    let url = shell.current.as_ref().map(|s| s.thumbnail.clone()).unwrap_or_default();
    let cover = shell.images.get(&shell.backend, &url, 96.0, 96.0, 2.0);
    let styles = [
        ("square", "Square", true, BentoMotif::Blocks, MOTIF_SLATE),
        ("edge", "Edge to edge", false, BentoMotif::Arcs, MOTIF_PLUM),
    ];
    let mut cards: Vec<El<'a>> = Vec::with_capacity(2);
    for (i, (key, label, is_square, motif, tint)) in styles.into_iter().enumerate() {
        let me = id_at("np-style", i);
        if ui.clicked(me) && square != is_square {
            set_pref(&mut shell.settings, &["nowPlaying", "squarePlayer"], json!(is_square));
            set_pref(&mut shell.settings, &["nowPlaying", "playerStyle"], json!(key));
            *dirty = true;
        }
        let picked = square == is_square;
        let h = hover(ui, me);
        let picture = paint(move |p: &mut Painter<'_>, r: Rect| style_picture(p, r, is_square, cover)).w_full().h(84.0);
        let body = col()
            .w_full()
            .p(14.0)
            .gap(10.0)
            .child(picture)
            .child(row().justify_between().align_center().child(text(label, bold(14.0, TEXT))).child_if(picked, || icon("check", 15.0, TEXT)));
        cards.push(bento_card_frame(me, h, picked, motif, tint, body));
    }
    let mut it = cards.into_iter();
    bento_row(shell.phone, it.next().unwrap(), it.next().unwrap())
}

// the cover on the left either filling its half and fading into the wash or as a small rounded square, and lyric lines on the right
fn style_picture(p: &mut Painter<'_>, r: Rect, square: bool, cover: Option<ImageId>) {
    let wash = Color::hex(0x161616);
    let empty = Color::hex(0x3a3a3a);
    p.scene.fill(r, 12.0, wash);
    let half = r.w * 0.5;
    if square {
        let side = (half * 0.6).min(r.h * 0.6);
        let card = Rect::new(r.x + (half - side) * 0.5, r.y + (r.h - side) * 0.5 - 6.0, side, side);
        match cover {
            Some(c) => p.scene.image(c, card, 4.0, 1.0),
            None => p.scene.fill(card, 4.0, empty),
        }
        p.scene.fill(Rect::new(card.x, card.bottom() + 6.0, side, 2.0), 1.0, Color::WHITE.with_alpha(0.35));
        p.scene.fill(Rect::new(card.x + side * 0.2, card.bottom() + 11.0, side * 0.6, 3.0), 1.5, Color::WHITE.with_alpha(0.6));
    } else {
        let left = Rect::new(r.x, r.y, half, r.h);
        // the middle of the square cover, cropped to the half it fills
        let a = left.w / left.h.max(1.0);
        let uv = if a >= 1.0 { [0.0, 0.5 - 0.5 / a, 1.0, 0.5 + 0.5 / a] } else { [0.5 - 0.5 * a, 0.0, 0.5 + 0.5 * a, 1.0] };
        match cover {
            Some(c) => p.scene.image_uv(c, left, uv, 12.0, 1.0),
            None => p.scene.fill(left, 12.0, empty),
        }
        let from = left.x + half * 0.5;
        p.scene.fill(Rect::new(from, r.y, left.right() - from + 1.0, r.h), 0.0, Fill::Linear { from: (from, 0.0), to: (left.right(), 0.0), start: Color::TRANSPARENT, end: wash });
        p.scene.fill(Rect::new(left.x + 10.0, r.bottom() - 14.0, half * 0.4, 3.0), 1.5, Color::WHITE.with_alpha(0.6));
    }
    // the square look's lyrics fade away down the side, the edge to edge ones rest at one strength
    let alphas = if square { [0.95, 0.45, 0.24, 0.1] } else { [0.95, 0.5, 0.36, 0.36] };
    let widths = [0.8, 0.95, 0.7, 0.85];
    let x = r.x + half + 12.0;
    for (k, alpha) in alphas.into_iter().enumerate() {
        let w = (r.right() - x - 12.0).max(0.0) * widths[k];
        p.scene.fill(Rect::new(x, r.y + r.h * 0.24 + k as f32 * 13.0, w, 5.0), 2.5, Color::WHITE.with_alpha(alpha));
    }
}

// app behaviour

fn render_behavior<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let data_saver = pref_bool(&shell.settings, &["behavior", "dataSaver"], false);
    let bg_restrict = background_restriction_enabled(&shell.settings);

    let (r_data, f_data) = toggle_row(ui, id("bh-saver"), Some("download"), "Data saver", data_saver);
    let (r_bg, f_bg) = toggle_row(ui, id("bh-bg-restrict"), Some("clock"), "Background restriction", bg_restrict);
    let (r_exp, f_exp) = toggle_row(ui, id("bh-exp"), Some("close"), "Hide explicit songs on Home", shell.settings.hide_explicit);

    if f_data {
        set_pref(&mut shell.settings, &["behavior", "dataSaver"], json!(!data_saver));
        *dirty = true;
    }
    if f_bg {
        set_pref(&mut shell.settings, &["behavior", "backgroundRestriction"], json!(!bg_restrict));
        *dirty = true;
    }
    if f_exp {
        shell.settings.hide_explicit = !shell.settings.hide_explicit;
        *dirty = true;
    }

    let group = card_group().child(language_row(shell, ui, dirty)).child(row_divider()).child(r_data).child(row_divider()).child(r_bg).child(row_divider()).child(r_exp);
    #[cfg(any(target_os = "linux", windows))]
    let group = tray_rows(shell, ui, dirty, group);

    col()
        .w_full()
        .child(page_title("App behaviour"))
        .child(group)
}

// keep playing in the tray, and the gnome top bar buttons when gnome is the desktop
#[cfg(any(target_os = "linux", windows))]
fn tray_rows<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool, group: El<'a>) -> El<'a> {
    let close_to_tray = crate::shell::settings_prefs::close_to_tray_enabled(&shell.settings);
    let (r_tray, f_tray) = toggle_row(ui, id("bh-tray"), Some("winMin"), "Keep playing in tray when closed", close_to_tray);
    if f_tray {
        set_pref(&mut shell.settings, &["behavior", "closeToTray"], json!(!close_to_tray));
        *dirty = true;
    }
    let group = group.child(row_divider()).child(r_tray);
    #[cfg(windows)]
    {
        return group;
    }
    #[cfg(target_os = "linux")]
    {
    if !crate::gnome_panel::is_gnome_session() {
        return group;
    }
    let top_bar = crate::shell::settings_prefs::top_bar_controls_enabled(&shell.settings);
    let note = if top_bar && shell.top_bar_extension_active() {
        ("Active in your GNOME top bar", GREEN)
    } else if top_bar {
        ("Installed. Log out and back in once so GNOME can load it.", Color::hex(0xfbbf24))
    } else {
        ("Shows Mochy, Previous, Play/Pause and Next in the top bar", TEXT_SECONDARY)
    };
    let (r_bar, f_bar) = toggle_row_note(ui, id("bh-topbar"), Some("play"), "Show playback buttons in top bar (GNOME)", note, top_bar);
    if f_bar {
        let next = !top_bar;
        set_pref(&mut shell.settings, &["behavior", "topBarControls"], json!(next));
        shell.set_top_bar_controls(next);
        *dirty = true;
    }
    group.child(row_divider()).child(r_bar)
    }
}

// customisation

fn render_appearance<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let cover_r = pref_f32(&shell.settings, &["appearance", "coverRadius"], 14.0).clamp(0.0, 24.0);
    let blur = blur_enabled(&shell.settings);
    let el_blur = element_blur_enabled(&shell.settings);
    let anim = animations_enabled(&shell.settings);
    let sq = square_player(&shell.settings);
    let amb = shell.settings.animated_backgrounds;

    let (c_sq, f_sq) = bento_toggle_card(
        ui,
        id("ap-square"),
        "album",
        "Square player",
        if sq { "16px cover card" } else { "Edge dissolve" },
        sq,
        BentoMotif::Blocks,
        MOTIF_SLATE,
    );
    let (c_blur, f_blur) = bento_toggle_card(
        ui,
        id("ap-blur"),
        "expand",
        "Blur",
        if blur { "Frosted glass (18px)" } else { "Solid matte" },
        blur,
        BentoMotif::Arcs,
        MOTIF_SAGE,
    );
    let (c_anim, f_anim) = bento_toggle_card(
        ui,
        id("ap-anim"),
        "play",
        "Animations",
        if anim { "Springs & motion" } else { "Reduced motion" },
        anim,
        BentoMotif::Pills,
        MOTIF_PLUM,
    );
    let (c_amb, f_amb) = bento_toggle_card(
        ui,
        id("ap-amb"),
        "sparkles",
        "Ambient backdrop",
        if amb { "Animated wash" } else { "Static backdrop" },
        amb,
        BentoMotif::Grid,
        MOTIF_AMBER,
    );

    let (r_rad, rad_changed) = slider_row(ui, id("ap-rad"), "Cover rounding", format!("{} px", cover_r.round() as i32), cover_r, 0.0, 24.0, 2.0);
    let r_bq = blur_quality_row(shell, ui, dirty);
    let (r_eb, f_eb) = toggle_row(ui, id("ap-eb"), Some("lyrics"), "Soft blur on lyrics & sections", el_blur);
    let (r_hero, f_hero) = toggle_row(ui, id("ap-hero"), Some("home"), "Auto-advance Home hero", shell.settings.hero_auto_turn);

    if f_sq {
        let next = !sq;
        set_pref(&mut shell.settings, &["nowPlaying", "squarePlayer"], json!(next));
        set_pref(&mut shell.settings, &["nowPlaying", "playerStyle"], json!(if next { "square" } else { "edge" }));
        *dirty = true;
    }
    if let Some(v) = rad_changed {
        set_pref(&mut shell.settings, &["appearance", "coverRadius"], json!(v));
        *dirty = true;
    }
    if f_hero {
        shell.settings.hero_auto_turn = !shell.settings.hero_auto_turn;
        *dirty = true;
    }
    if f_amb {
        shell.settings.animated_backgrounds = !shell.settings.animated_backgrounds;
        *dirty = true;
    }
    if f_blur {
        set_pref(&mut shell.settings, &["appearance", "blur"], json!(!blur));
        *dirty = true;
    }
    if f_eb {
        set_pref(&mut shell.settings, &["appearance", "elementBlur"], json!(!el_blur));
        *dirty = true;
    }
    if f_anim {
        set_pref(&mut shell.settings, &["appearance", "animations"], json!(!anim));
        *dirty = true;
    }

    col()
        .w_full()
        .child(page_title("Customisation"))
        .child(
            col()
                .w_full()
                .gap(12.0)
                .child(bento_row(shell.phone, c_sq, c_blur))
                .child(bento_row(shell.phone, c_anim, c_amb)),
        )
        .child(section_title("Fine-tuning"))
        .child(card_group().child(r_rad).child(row_divider()).child(r_bq).child(row_divider()).child(r_eb).child(row_divider()).child(r_hero))
}

// the app's language: the computer's own, or english or korean whatever the computer uses
fn language_row<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let opts = [("system", "System"), ("en", "English"), ("ko", "한국어")];
    let current = super::settings_prefs::language(&shell.settings).to_string();
    let mut pills = row().gap(6.0);
    for (idx, (value, label)) in opts.into_iter().enumerate() {
        let me = id_at("bh-lang", idx);
        if ui.clicked(me) && value != current {
            set_pref(&mut shell.settings, &["behavior", "language"], json!(value));
            crate::i18n::set_choice(value);
            // korean lyrics drop their romanised line in korean, so the song playing now loads its lyrics again
            if let (Some(song), super::LyricsState::Found(_)) = (shell.current.clone(), &shell.lyrics) {
                let pick = shell.lyrics_source.map_or(crate::backend::LyricsPick::Usual, crate::backend::LyricsPick::Provider);
                shell.backend.lyrics(song, pick);
            }
            *dirty = true;
        }
        pills = pills.child(action_pill(ui, me, label, false, value == current));
    }
    let copy = col().grow(1.0).min_w(0.0).child(text("Language", bold(14.0, TEXT)));
    row().w_full().min_h(52.0).px(14.0).py(10.0).gap(13.0).child(light_badge("info")).child(copy).child(pills)
}

// three pills for how sharp blurs are, with a line under saying what the picked one costs
fn blur_quality_row<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let opts = [(BlurQuality::UltraLow, "ultraLow", "Ultra low"), (BlurQuality::Low, "low", "Low"), (BlurQuality::High, "high", "High")];
    let current = blur_quality(&shell.settings);
    let mut pills = row().gap(6.0);
    for (idx, (quality, value, label)) in opts.into_iter().enumerate() {
        let me = id_at("ap-bq", idx);
        if ui.clicked(me) && quality != current {
            set_pref(&mut shell.settings, &["appearance", "blurQuality"], json!(value));
            *dirty = true;
        }
        pills = pills.child(action_pill(ui, me, label, false, quality == current));
    }
    let note = match current {
        BlurQuality::UltraLow => "Lightest, for older computers",
        BlurQuality::Low => "Balanced look and speed",
        BlurQuality::High => "Smoothest, uses more of the GPU",
    };
    let copy = col().grow(1.0).min_w(0.0).gap(3.0).child(text("Blur quality", bold(14.0, TEXT))).child(text(note, font(12.5, TEXT_SECONDARY)));
    row().w_full().min_h(52.0).px(14.0).py(10.0).gap(13.0).child(light_badge("sparkles")).child(copy).child(pills)
}

// storage

fn render_storage<'a>(shell: &mut Shell, ui: &mut Ui) -> El<'a> {
    if ui.clicked(id("st-clear")) {
        shell.backend.clear_cache();
    }
    if ui.clicked(id("st-export")) {
        shell.backend.export_user_data();
    }
    if ui.clicked(id("st-import")) {
        shell.backend.import_user_data();
    }
    let st = shell.storage;
    let stat_box = |label: &'static str, value: String| {
        col()
            .grow(1.0)
            .min_w(0.0)
            .p(16.0)
            .radius(22.0)
            .bg(CARD_BG)
            .gap(4.0)
            .child(text(label, font(12.0, TEXT_SECONDARY)))
            .child(text(value, bold(20.0, TEXT)))
    };

    let stats_row = row()
        .w_full()
        .gap(10.0)
        .child(stat_box("Library DB", format_bytes(st.library_bytes)))
        .child(stat_box("Local Audio", format_bytes(st.local_bytes)))
        .child(stat_box("Playlist Covers", format_bytes(st.covers_bytes)));

    col()
        .w_full()
        .child(page_title("Storage"))
        .child(stats_row)
        .child(section_title("Maintenance & Backups"))
        .child(
            card_group().pad(14.0, 14.0, 14.0, 14.0).gap(10.0).child(
                row()
                    .w_full()
                    .wrap()
                    .gap(10.0)
                    .child(action_pill(ui, id("st-clear"), "Clear Cache", false, false))
                    .child(action_pill(ui, id("st-export"), "Export Backup (.json)", false, false))
                    .child(action_pill(ui, id("st-import"), "Import Backup (.json)", false, false)),
            ),
        )
}

// local music

fn render_local<'a>(shell: &mut Shell, ui: &mut Ui, _dirty: &mut bool) -> El<'a> {
    if ui.clicked(id("loc-add")) {
        shell.backend.pick_music_folder();
    }
    if ui.clicked(id("loc-files")) {
        shell.backend.pick_local_files();
    }
    if ui.clicked(id("loc-scan-os")) {
        shell.backend.scan_os_local();
    }
    if ui.clicked(id("loc-rescan")) {
        shell.backend.rescan_local();
    }
    let mut remove_folder = None;
    for (idx, folder) in shell.settings.shared_folders.iter().enumerate() {
        if ui.clicked(id_at("loc-rm", idx)) {
            remove_folder = Some(folder.clone());
        }
    }
    if let Some(folder) = remove_folder {
        shell.backend.remove_local_folder(folder);
    }
    let mut remove_file = None;
    for (idx, file) in shell.settings.local_files.iter().enumerate() {
        if ui.clicked(id_at("loc-file-rm", idx)) {
            remove_file = Some(file.clone());
        }
    }
    if let Some(file) = remove_file {
        shell.backend.remove_local_file(file);
    }

    let mut list = card_group();
    if shell.settings.shared_folders.is_empty() {
        list = list.child(text("No folders added — songs are played straight from disk without copying", font(13.0, TEXT_SECONDARY)).p(14.0));
    } else {
        for (idx, folder) in shell.settings.shared_folders.iter().enumerate() {
            if idx > 0 {
                list = list.child(row_divider());
            }
            list = list.child(
                row()
                    .w_full()
                    .px(14.0)
                    .py(10.0)
                    .gap(10.0)
                    .child(light_badge("folder"))
                    .child(text(folder.clone(), font(13.0, TEXT).lines(1)).grow(1.0).min_w(0.0))
                    .child(action_pill(ui, id_at("loc-rm", idx), "Remove", true, false)),
            );
        }
    }

    let mut out = col()
        .w_full()
        .child(page_title("Local music"))
        .child(
            row()
                .w_full()
                .wrap()
                .gap(10.0)
                .margin(0.0, 0.0, 14.0, 0.0)
                .child(action_pill(ui, id("loc-add"), "Add folder", false, true))
                .child(action_pill(ui, id("loc-files"), "Import songs", false, false))
                .child(action_pill(ui, id("loc-scan-os"), "Scan whole OS", false, false))
                .child(action_pill(ui, id("loc-rescan"), "Rescan now", false, false)),
        )
        .child(section_title("Watched folders"))
        .child(list);

    if !shell.settings.local_files.is_empty() {
        let mut files = card_group();
        for (idx, file) in shell.settings.local_files.iter().enumerate() {
            if idx > 0 {
                files = files.child(row_divider());
            }
            let name = std::path::Path::new(file)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(file.as_str())
                .to_string();
            files = files.child(
                row()
                    .w_full()
                    .px(14.0)
                    .py(10.0)
                    .gap(10.0)
                    .child(light_badge("music"))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(2.0)
                            .child(text(name, font(13.0, TEXT).lines(1)))
                            .child(text(file.clone(), font(11.0, TEXT_SECONDARY).lines(1))),
                    )
                    .child(action_pill(ui, id_at("loc-file-rm", idx), "Remove", true, false)),
            );
        }
        out = out.child(section_title("Imported files")).child(files);
    }
    out
}

// advanced

fn render_advanced<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool, reset_defaults: &mut bool) -> El<'a> {
    let providers = shell.settings.provider_metas();

    // handle provider reorder / enable clicks
    for (idx, p) in providers.iter().enumerate() {
        if ui.clicked(id_at("prov-up", idx)) && idx > 0 {
            let mut order: Vec<String> = providers.iter().map(|m| m.id.clone()).collect();
            order.swap(idx, idx - 1);
            shell.settings.lyrics_provider_order = order;
            *dirty = true;
        }
        if ui.clicked(id_at("prov-dn", idx)) && idx + 1 < providers.len() {
            let mut order: Vec<String> = providers.iter().map(|m| m.id.clone()).collect();
            order.swap(idx, idx + 1);
            shell.settings.lyrics_provider_order = order;
            *dirty = true;
        }
        if ui.clicked(id_at("prov-tog", idx)) {
            if p.enabled {
                if !shell.settings.lyrics_providers_disabled.contains(&p.id) {
                    shell.settings.lyrics_providers_disabled.push(p.id.clone());
                }
            } else {
                shell.settings.lyrics_providers_disabled.retain(|x| x != &p.id);
            }
            *dirty = true;
        }
    }

    let providers = shell.settings.provider_metas();
    let mut prov_group = card_group();
    for (idx, p) in providers.iter().enumerate() {
        if idx > 0 {
            prov_group = prov_group.child(row_divider());
        }
        let btn = |ui: &mut Ui, me: Id, sym: &'static str, disabled: bool| {
            let h = if disabled { 0.0 } else { hover(ui, me) };
            row()
                .id(me)
                .size(28.0, 28.0)
                .radius(8.0)
                .center()
                .bg(Color::WHITE.with_alpha(if disabled { 0.03 } else { 0.08 + 0.08 * h }))
                .child(text(sym, bold(13.0, Color::WHITE.with_alpha(if disabled { 0.25 } else { 0.9 }))))
        };
        let info = col().grow(1.0).min_w(0.0).child(text(format!("{}. {}", idx + 1, p.display_name), bold(13.5, TEXT)));
        let tog_id = id_at("prov-tog", idx);
        prov_group = prov_group.child(
            row()
                .w_full()
                .px(14.0)
                .py(9.0)
                .gap(8.0)
                .child(info)
                .child(btn(ui, id_at("prov-up", idx), "↑", idx == 0))
                .child(btn(ui, id_at("prov-dn", idx), "↓", idx + 1 >= providers.len()))
                .child(div().id(tog_id).child(toggle_switch(ui, tog_id, p.enabled))),
        );
    }

    // the phone's override lyrics sorting, off lets the source with the most features win and on lets this order decide
    let order_first = pref_bool(&shell.settings, &["nowPlaying", "lyricsOrderOverride"], false);
    let (r_order, f_order) = toggle_row(ui, id("adv-lyrics-order"), Some("list"), "Use my source order", order_first);
    if f_order {
        set_pref(&mut shell.settings, &["nowPlaying", "lyricsOrderOverride"], json!(!order_first));
        *dirty = true;
    }
    let show_toast = pref_bool(&shell.settings, &["advanced", "showStreamSourceToast"], false);
    let (r_toast, f_toast) = toggle_row(ui, id("adv-toast"), None, "Show where songs play from", show_toast);
    if f_toast {
        set_pref(&mut shell.settings, &["advanced", "showStreamSourceToast"], json!(!show_toast));
        *dirty = true;
    }
    if ui.clicked(id("adv-reset")) {
        *reset_defaults = true;
    }
    let updates = super::update::section(shell, ui, dirty);

    col()
        .w_full()
        .child(page_title("Advanced"))
        .child(section_title("Lyrics sources"))
        .child(card_group().child(r_order))
        .child_if(order_first, || prov_group.margin(10.0, 0.0, 0.0, 0.0))
        .child(section_title("Diagnostics"))
        .child(
            card_group()
                .child(r_toast)
                .child(row_divider())
                .child(row().p(12.0).child(action_pill(ui, id("adv-reset"), "Reset all Settings to Default", true, false))),
        )
        .child(updates)
}

// experimental

fn render_experimental<'a>(shell: &mut Shell, ui: &mut Ui) -> El<'a> {
    if ui.clicked(id("exp-onboarding")) {
        shell.settings_ui.close(&shell.backend);
        shell.launch_onboarding();
    }

    let row_el = row()
        .w_full()
        .min_h(56.0)
        .px(14.0)
        .py(10.0)
        .gap(13.0)
        .radius(20.0)
        .align_center()
        .child(light_badge("mochy"))
        .child(text("First-user onboarding", bold(14.0, TEXT)).grow(1.0).min_w(0.0))
        .child(action_pill(ui, id("exp-onboarding"), "Launch", false, true));

    col()
        .w_full()
        .child(page_title("Experimental"))
        .child(section_title("Onboarding"))
        .child(card_group().child(row_el))
}
