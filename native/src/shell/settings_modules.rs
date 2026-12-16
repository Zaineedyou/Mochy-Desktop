// the modules page in settings, add one by its link, switch it on or off, set its options or remove it, and looks stay on the phone

use super::settings::{action_pill, card_group, page_title, row_divider, section_title};
use super::Shell;
use crate::gfx::Color;
use crate::theme::{bold, font, TEXT, TEXT_SECONDARY, TEXT_TERTIARY};
use crate::ui::{col, div, icon, id, id_at, id_pair, row, text, El, Ui};
use crate::widgets::{hover, text_field, toggle_switch, TextFieldOpts};
use mochy_core::modules::Module;

#[derive(Default)]
pub(crate) struct ModulesUi {
    pub list: Vec<Module>,
    pub asked: bool,
    link: String,
    pub adding: bool,
    // the module whose page is open in the list, and the text fields' values while they're typed
    open: Option<String>,
    drafts: std::collections::HashMap<(String, String), String>,
    // the link being added as a monochrome server
    mono_link: String,
}

pub(super) fn render<'a>(shell: &mut Shell, ui: &mut Ui) -> El<'a> {
    if !shell.modules.asked {
        shell.modules.asked = true;
        shell.backend.modules();
    }
    let add = id("mod-add");
    let zip_btn = id("mod-zip");
    let (field, _, submitted) = text_field(ui, id("mod-link"), &mut shell.modules.link, TextFieldOpts { placeholder: "Paste a module URL or .zip link", max_len: 300, icon: Some("link"), ..TextFieldOpts::default() });
    let ready = !shell.modules.link.trim().is_empty() && !shell.modules.adding;
    if (ui.clicked(add) || submitted) && ready {
        shell.modules.adding = true;
        shell.backend.module_add(shell.modules.link.trim().to_string());
        shell.modules.link.clear();
    }
    if ui.clicked(zip_btn) && !shell.modules.adding {
        shell.modules.adding = true;
        shell.backend.module_pick_file();
    }
    let label = if shell.modules.adding { "Adding..." } else { "Add" };
    let adder = card_group().pad(14.0, 14.0, 14.0, 14.0).gap(10.0).child(
        row()
            .gap(10.0)
            .child(div().grow(1.0).min_w(0.0).child(field))
            .child(action_pill(ui, add, label, false, ready))
            .child(action_pill(ui, zip_btn, "Import .zip", false, false)),
    );

    let mut page = col().w_full().child(page_title("Modules")).child(adder);
    let modules = shell.modules.list.clone();
    if modules.is_empty() {
        return page.child(text("beta unstable", font(12.5, TEXT_TERTIARY).line_height(1.4)).margin(12.0, 0.0, 0.0, 8.0));
    }
    page = page.child(section_title("Added"));
    let mut group = card_group();
    for (i, m) in modules.iter().enumerate() {
        if i > 0 {
            group = group.child(row_divider());
        }
        group = group.child(module_row(shell, ui, m, i));
    }
    page.child(group)
}

fn module_row<'a>(shell: &mut Shell, ui: &mut Ui, m: &Module, i: usize) -> El<'a> {
    let me = id_at("mod-row", i);
    let toggle = id_at("mod-on", i);
    if ui.clicked(toggle) {
        let mut next = m.clone();
        next.enabled = !next.enabled;
        shell.backend.module_save(next);
    } else if ui.clicked(me) {
        shell.modules.open = if shell.modules.open.as_deref() == Some(m.id.as_str()) { None } else { Some(m.id.clone()) };
    }
    let lit = hover(ui, me);
    let letter: String = m.name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    let badge = row().size(40.0, 40.0).radius(12.0).center().no_shrink().bg(Color::WHITE).child(text(letter, bold(17.0, Color::BLACK)));
    let mut chips = row().gap(6.0);
    for (on, label) in [(m.plays_songs(), "Songs"), (m.has_lyrics(), "Lyrics"), (m.resources.iter().any(|r| r == "metadata"), "Song info"), (m.has_shader(), "Shader")] {
        if on {
            chips = chips.child(row().px(8.0).py(2.0).radius(999.0).bg(Color::WHITE.with_alpha(0.1)).child(text(label, bold(11.0, TEXT_SECONDARY))));
        }
    }
    let head = row()
        .id(me)
        .w_full()
        .px(14.0)
        .py(12.0)
        .gap(14.0)
        .radius(20.0)
        .align_center()
        .bg(Color::WHITE.with_alpha(0.04 * lit))
        .child(badge)
        .child(col().grow(1.0).min_w(0.0).gap(5.0).child(row().gap(8.0).align_center().child(text(m.name.clone(), bold(14.5, TEXT).lines(1))).child(text(format!("v{}", m.version), font(12.0, TEXT_TERTIARY)))).child(chips))
        .child(div().id(toggle).child(toggle_switch(ui, toggle, m.enabled)));
    let open = shell.modules.open.as_deref() == Some(m.id.as_str());
    if !open {
        return head;
    }
    let remove = id_at("mod-remove", i);
    if ui.clicked(remove) {
        shell.backend.module_remove(m.id.clone());
        shell.modules.open = None;
    }
    let mut details = col().w_full().gap(10.0).pad(0.0, 16.0, 14.0, 68.0);
    if !m.description.is_empty() {
        details = details.child(text(m.description.clone(), font(13.0, TEXT_SECONDARY).line_height(1.4)));
    }
    let who = m.author.clone().map(|a| format!("By {a} · {}", m.base)).unwrap_or_else(|| m.base.clone());
    details = details.child(text(who, font(12.0, TEXT_TERTIARY).lines(1)));
    for (k, setting) in m.settings.iter().enumerate() {
        details = details.child(setting_row(shell, ui, m, setting, i, k));
    }
    if mochy_core::modules::is_monochrome(m) {
        // monochrome is built in and can't be removed, but the servers it plays from are the user's to add and take away
        details = details.child(text("Servers", bold(13.0, TEXT)));
        if let Some(state) = &m.monochrome {
            for (j, server) in mochy_core::modules::mono_all_servers(state).iter().enumerate() {
                let mut line = row().w_full().align_center().justify_between().child(text(server.name.clone(), font(12.5, TEXT_SECONDARY).lines(1)));
                if !mochy_core::modules::mono_is_default_server(server) {
                    let drop = id_pair("mod-monosrv", i, j);
                    if ui.clicked(drop) {
                        shell.backend.module_mono_remove_server(server.url.clone());
                    }
                    line = line.child(action_pill(ui, drop, "Remove", true, false));
                }
                details = details.child(line);
            }
        }
        let mono_add = id_at("mod-mono-add", i);
        let (mono_field, _, mono_submitted) = text_field(ui, id_at("mod-mono-link", i), &mut shell.modules.mono_link, TextFieldOpts { placeholder: "Paste a Monochrome server or site link", max_len: 300, icon: Some("link"), ..TextFieldOpts::default() });
        let mono_ready = !shell.modules.mono_link.trim().is_empty();
        if (ui.clicked(mono_add) || mono_submitted) && mono_ready {
            shell.backend.module_mono_add_server(shell.modules.mono_link.trim().to_string());
            shell.modules.mono_link.clear();
        }
        details = details.child(row().gap(10.0).align_center().child(div().grow(1.0).min_w(0.0).child(mono_field)).child(action_pill(ui, mono_add, "Add server", false, mono_ready)));
        let support = id_at("mod-mono-support", i);
        if ui.clicked(support) {
            mochy_core::integrations::open_in_browser(mochy_core::modules::MONO_DONATE_URL);
        }
        details = details.child(row().child(action_pill(ui, support, "Support Monochrome", false, false)));
    } else {
        details = details.child(row().child(action_pill(ui, remove, "Remove", true, false)));
    }
    col().w_full().child(head).child(details)
}

// one of a module's options, a row of choices, a switch or a line to type in
fn setting_row<'a>(shell: &mut Shell, ui: &mut Ui, m: &Module, s: &mochy_core::modules::Setting, i: usize, k: usize) -> El<'a> {
    let value = m.values.get(&s.key).cloned().unwrap_or_else(|| s.default.clone());
    let save = |shell: &mut Shell, v: String| {
        let mut next = m.clone();
        next.values.insert(s.key.clone(), v);
        shell.backend.module_save(next);
    };
    let title = text(s.label.clone(), bold(13.0, TEXT));
    match s.kind.as_str() {
        "select" => {
            let mut chips = row().gap(6.0).wrap();
            for (o, option) in s.options.iter().enumerate() {
                let me = id_pair("mod-opt", i * 64 + k, o);
                if ui.clicked(me) && *option != value {
                    save(shell, option.clone());
                }
                let on = *option == value;
                let lit = hover(ui, me);
                chips = chips.child(row().id(me).px(12.0).py(6.0).radius(999.0).bg(if on { Color::WHITE } else { Color::WHITE.with_alpha(0.08 + 0.06 * lit) }).child(text(option.clone(), bold(12.0, if on { Color::BLACK } else { TEXT }))));
            }
            col().gap(6.0).child(title).child(chips)
        }
        "toggle" => {
            let me = id_pair("mod-flag", i, k);
            let on = value == "true";
            if ui.clicked(me) {
                save(shell, (!on).to_string());
            }
            row().id(me).w_full().align_center().justify_between().child(title).child(toggle_switch(ui, me, on))
        }
        _ => {
            let key = (m.id.clone(), s.key.clone());
            let draft = shell.modules.drafts.entry(key.clone()).or_insert_with(|| value.clone());
            let (field, _, submitted) = text_field(ui, id_pair("mod-text", i, k), draft, TextFieldOpts { placeholder: "", max_len: 200, ..TextFieldOpts::default() });
            if submitted {
                let v = draft.clone();
                save(shell, v);
            }
            col().gap(6.0).child(title).child(field).child(row().gap(4.0).child(icon("check", 11.0, TEXT_TERTIARY)).child(text("Press return to save", font(11.5, TEXT_TERTIARY))))
        }
    }
}
