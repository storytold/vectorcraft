use craft::behavior::{ColumnWidth, IconId};
use craft::i18n::WordSet as _;
use craft::ui::buttons::{Link, LinkLook};
use craft::ui::contract::{Gap, Pad, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::display::Text;
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Stack};
use craft::ui::patterns::whats_new::WhatsNewButton;
use craft::ui::runtime::env::{Env, Overrides, WordRows, WordsOverride, with_env};
use craft::ui::sections::Section;
use craft::ui::shell::{RecentFile, ShellWords, StartAction, StartLink, StartPlace, StartScreen, Template};
use craft::ui::style::{SurfaceKind, TypeRole};

use super::{Ui, VectorcraftApp, json};

#[cfg(not(target_arch = "wasm32"))]
mod recent_previews;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use recent_previews::RecentPreviews;

/// The presets the Home screen offers as templates (`file.newPresets`).
const TEMPLATES: [&str; 6] = ["Letter", "A4", "Web 1920×1080", "Phone 390×844", "Postcard", "Social Square Post 1080×1080"];

/// Resolve a built-in card independently of any saved preset with the same name.
fn builtin_template(session: &vectorcraft_engine::Session, name: &str) -> Option<(&'static str, vectorcraft_engine::cmd::newdoc::DocSettings)> {
    use vectorcraft_engine::cmd::newdoc;

    let (category, ..) = newdoc::CATEGORIES.iter().find(|(_, _, _, presets)| presets.iter().any(|(preset, ..)| *preset == name))?;
    let preset = newdoc::category(session, category)?.into_iter().find(|preset| preset.name == name)?;
    Some((*category, preset))
}

/// The id of the card after the presets, More Settings, which opens the New Document dialog (`file.newDialog`) for a
/// custom size and units. No preset in `TEMPLATES` has this name.
const NEW_DIALOG_CARD: &str = "file.newDialog";

/// Saved cards have distinct IDs even when their names match built-in cards or More Settings.
const SAVED_CARD_PREFIX: &str = "saved:";

/// The Learn cards across a full-width column, and across a narrower one.
const FOUR: &[ColumnWidth] = &[ColumnWidth::fill(1.0); 4];
const TWO: &[ColumnWidth] = &[ColumnWidth::fill(1.0); 2];

/// The Home screen (`app.home`; with no document open, unless its preference is off).
pub(super) fn home(app: &mut VectorcraftApp, ui: &mut Ui, rect: egui::Rect) {
    let recent: Vec<RecentFile> = crate::io::recent_files(app)
        .iter()
        .map(|path| {
            let name = std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
            RecentFile::new(path, name)
        })
        .collect();
    let mut templates: Vec<Template> = TEMPLATES
        .iter()
        .filter_map(|name| builtin_template(&app.session, name))
        .map(|(_, s)| Template::new(s.name.clone(), s.name.clone(), s.size_label()).page(s.width, s.height))
        .collect();
    // New Document's Saved presets are also quick-start cards, with their own identity and label.
    if let Some(saved) = vectorcraft_engine::cmd::newdoc::category(&app.session, "Saved") {
        templates.extend(saved.into_iter().map(|s| {
            Template::new(format!("{SAVED_CARD_PREFIX}{}", s.name), format!("{} ({})", s.name, tl!("Saved")), s.size_label()).page(s.width, s.height)
        }));
    }
    // The card shows an upright page, as Letter's does; the dialog it opens sets the size.
    templates.push(Template::new(NEW_DIALOG_CARD, tl!("More Settings"), tl!("Custom size and units")).page(612.0, 792.0));
    let mut links = vec![];
    let discord = crate::credits::discord_url(app);
    if !discord.is_empty() {
        links.push(StartLink::url(tl!("Join our Discord"), Some(IconId::new("message-circle")), discord).primary());
    }
    let mut pressed = None;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
    let words = recent_words(app.ui_language());
    // Production's community links read in the accent alone, with no underline, and the recent files are headed
    // "Recent Files".
    let set_env = |overrides: &mut Overrides| {
        overrides.values.set(LinkLook::Plain);
        if let Some(words) = words {
            overrides.words = Some(WordsOverride::Overlay(words));
        }
    };
    let news = crate::whats_new::listed(app).clone();
    #[cfg(not(target_arch = "wasm32"))]
    let previews = {
        let ctx = child.ctx();
        if app.home_previews.as_ref().is_some_and(|previews| !previews.ctx.ptr_eq(ctx)) {
            app.home_previews = None;
        }
        let previews = app.home_previews.get_or_insert_with(|| RecentPreviews::new(ctx));
        previews.refresh(&recent);
        previews
    };
    // Learn follows the presets, which stand right under New and Open as in production 0.24.1.
    let start = StartScreen::column_with_recent_views(&mut app.ui.home_view, &recent)
        .title(tl!("Welcome to VectorCraft"))
        .subtitle(tl!("Vector illustration that's fast, open, and scriptable."))
        .new_label(tl!("New file"))
        .open_label(tl!("Open"))
        .max_recent(6)
        .templates(&templates)
        .templates_title(tl!("Quickly start a new file"))
        .links(&links)
        .links_title(tl!("Community"))
        .section(StartPlace::BeforeRecent, |ui, _| WhatsNewButton::new(&news).labelled().show(ui))
        .section(StartPlace::AfterSections, |ui, _| learn(ui, &mut pressed));
    #[cfg(not(target_arch = "wasm32"))]
    let start = start.thumbnails(&previews.thumbnails, previews);
    let out = with_env(&mut child, set_env, |ui| start.show(ui));
    for action in out.actions {
        run_action(app, action);
    }
    if let Some((command, args)) = pressed
        && let Err(e) = app.run(command, args)
    {
        app.status(e);
    }
}

/// VectorCraft's heading for the Home screen's recent files, "Recent Files", over the framework's "Recent". Outside
/// English, a language whose catalog does not translate it keeps the framework's translation.
// Workaround for craft-libs#4890: once the craft-libs pin includes it, the start screen's `recent_title` heads the
// list, and this word row is removed.
fn recent_words(lang: crate::i18n::Lang) -> Option<WordRows> {
    const ENGLISH: &str = "Recent Files";
    let shown = crate::i18n::tr(lang, ENGLISH);
    let word = ShellWords::word("startScreen.recent")?;
    (lang == crate::i18n::Lang::EN || shown != ENGLISH).then(|| WordRows::new().row(word, shown))
}

/// What the start screen's user did. A command that fails says why in the status bar (#6160).
fn run_action(app: &mut VectorcraftApp, action: StartAction) {
    fn run(app: &mut VectorcraftApp, id: &str, params: serde_json::Value) {
        if let Err(e) = app.run(id, params) {
            app.status(e);
        }
    }
    match action {
        StartAction::New => run(app, "file.newDialog", json!({})),
        StartAction::Open => run(app, "file.open", json!({})),
        // A failure is reported to the user there.
        StartAction::OpenRecent(path) => drop(crate::io::open_reporting(app, &path.to_string_lossy())),
        StartAction::UseTemplate(name) if name == NEW_DIALOG_CARD => run(app, "file.newDialog", json!({})),
        StartAction::UseTemplate(name) => {
            if let Some(saved) = name.strip_prefix(SAVED_CARD_PREFIX) {
                run(app, "file.new", json!({ "preset": saved, "presetCategory": "Saved" }));
                return;
            }
            let params = match builtin_template(&app.session, &name) {
                Some((category, _)) => json!({ "preset": name, "presetCategory": category }),
                None => json!({ "preset": name }),
            };
            run(app, "file.new", params);
        }
        StartAction::ClearRecent => run(app, "file.clearRecent", json!({})),
        StartAction::RemoveRecent(path) => {
            app.ui.recent_files.retain(|recent| std::path::Path::new(recent) != path);
            app.ui.recent_keys.retain(|recent, _| std::path::Path::new(recent) != path);
        }
        StartAction::RevealRecent(path) => {
            if let Err(e) = crate::io::reveal_path(app, "Show in Folder", &path.to_string_lossy()) {
                app.status(e);
            }
        }
        // The Home screen offers no pinned folders.
        _ => {}
    }
}

/// The Home screen's Learn section, after the new-file presets: a Column page section whose heading row ends in the
/// Quick skill guide link, which shows the Learn panel's list of skills (`learn.skills`), over a card per skill: its
/// title over its tutorials as links, each showing the panel at its steps (`learn.show`). The four cards stand in one
/// row in a column at its full `size.page.column` width, and two by two in a narrower one. The start screen may run
/// this twice in a pass, so it only draws and records the command chosen in `pressed`.
fn learn(ui: &mut Ui, pressed: &mut Option<(&'static str, serde_json::Value)>) {
    use crate::panels::learn::catalog::SKILLS;
    let (mut guide, mut tutorial) = (false, None);
    let across = if ui.available_width() + 0.5 >= Env::of(ui).tokens.size.page.column { FOUR } else { TWO };
    let section = Section::fixed(tl!("Learn")).quiet_header().header_gap(Gap::PageHeading);
    let _ = section.controls(|ui, _| guide |= clicked(&Link::new(tl!("Quick skill guide")).show(ui))).show(ui, |ui, _| {
        let _ = Grid::new(across).gap(Gap::Section).cells(CellAlign::Top).fill_width().show(ui, |ui, _| {
            for skill in SKILLS {
                let card = Stack::new().surface(SurfaceKind::Raised).pad(Pad::Regular).gap(Gap::Stack).fill_width();
                let _ = card.show(ui, |ui, _| {
                    let _ = Text::new(tl!(skill.title)).role(TypeRole::BodyStrong).show(ui);
                    let _ = Stack::new().gap(Gap::PageLink).show(ui, |ui, _| {
                        for t in skill.tutorials {
                            if clicked(&Link::new(tl!(t.title)).id_salt(t.id).show(ui)) {
                                tutorial = Some(t.id);
                            }
                        }
                    });
                });
            }
        });
    });
    if guide {
        *pressed = Some(("learn.skills", json!({})));
    } else if let Some(id) = tutorial {
        *pressed = Some(("learn.show", json!({ "tutorial": id })));
    }
}
