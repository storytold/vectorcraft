use craft::ui::dialog::{HeldOk, dialog_id};
use craft::ui::patterns::presets::PresetCommands;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;
// PLAN: assumed fl.A20 lives in `crate::tests::picks` (files-w7): `scripted(&mut app) -> Picker`, `poll(&mut app, &ctx)`.
use crate::tests::picks::{poll, scripted};

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app
}

fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx.clone().expect("the app has a context")
}

/// Runs `f` on the open dialog.
fn dialog<R>(app: &mut VectorcraftApp, f: impl FnOnce(&mut CompositeFontsDialog) -> R) -> R {
    with_dialog(app, f).expect("Composite Fonts open")
}

fn is_open(app: &VectorcraftApp) -> bool {
    with_dialog(app, |_| ()).is_some()
}

/// OK as the user gives it: the held OK is filed, the host runs the command and answers it, and an accepted
/// answer closes the dialog. The command's refusal comes back as the error and keeps the dialog open.
fn ok(app: &mut VectorcraftApp) -> Result<(), String> {
    let (ctx, id) = (ctx(app), dialog_id(KIND));
    let dialogs = app.dialogs().expect("a dialog host");
    dialogs.with(|host| host.confirm_by_id(&ctx, id));
    crate::dialogs::host::pump(app, &ctx);
    match dialogs.with(|host| host.held_state(id)) {
        Some(HeldOk::Refused(reason)) => Err(reason.as_str().to_owned()),
        _ => {
            assert!(dialogs.with(|host| host.confirm_by_id(&ctx, id)), "the accepted OK closes the dialog");
            Ok(())
        }
    }
}

fn cancel(app: &mut VectorcraftApp) {
    let (ctx, id) = (ctx(app), dialog_id(KIND));
    app.dialogs().expect("a dialog host").with(|host| host.cancel_by_id(&ctx, id));
    crate::dialogs::host::pump(app, &ctx);
}

/// Font preferences are independent of accepting the document's composite-font draft.
#[test]
fn cell_picker_preferences_survive_cancel_without_changing_the_document() {
    let mut app = app();
    app.ui.favorite_fonts.clear();
    app.ui.font_filters = FontFilters::default();
    let before = (names(&app), steps(&app));
    open(&mut app).unwrap();
    let store = dialog(&mut app, |d| d.hold.clone());
    // These are the normalized writes from the shared picker's star and filter controls.
    let mut settings = store.settings();
    settings.set_favorite("Inter", true);
    store.set_settings(settings);
    let mut filters = store.filters();
    filters.favorites = true;
    store.set_filters(filters);
    cancel(&mut app);
    assert!(!is_open(&app));
    assert!(app.ui.favorite_fonts.iter().any(|name| name == "Inter"));
    assert!(app.ui.font_filters.favorites);
    assert_eq!((names(&app), steps(&app)), before, "preferences do not apply or undo the composite-font draft");
    open(&mut app).unwrap();
    dialog(&mut app, |d| {
        assert!(d.hold.settings().favorites.iter().any(|name| name == "Inter"));
        assert!(d.hold.filters().favorites, "the reopened dialog reads the shared filter");
    });
    cancel(&mut app);
}

/// Reopening in the same command batch must not discard the unpumped Cancel hook's preferences.
#[test]
fn cell_preferences_survive_cancel_and_reopen_before_the_pump() {
    let mut app = app();
    app.ui.favorite_fonts.clear();
    app.ui.font_filters = FontFilters::default();
    let before = (names(&app), steps(&app));
    open(&mut app).unwrap();
    let store = dialog(&mut app, |d| d.hold.clone());
    let mut settings = store.settings();
    settings.set_favorite("Inter", true);
    store.set_settings(settings);
    let context = ctx(&app);
    app.dialogs().unwrap().with(|host| host.cancel_by_id(&context, dialog_id(KIND)));
    open(&mut app).unwrap();
    dialog(&mut app, |d| {
        assert!(d.hold.settings().favorites.iter().any(|name| name == "Inter"), "the reopened dialog reads the favorite before the host pump");
    });
    crate::dialogs::host::pump(&mut app, &context);
    dialog(&mut app, |d| assert!(d.hold.settings().favorites.iter().any(|name| name == "Inter")));
    assert_eq!((names(&app), steps(&app)), before, "reopening still does not apply the document draft");
    cancel(&mut app);
}

/// Picks `family` for the part of `class` as the cell's picker does: the store's recents first, then the part.
fn pick(app: &mut VectorcraftApp, class: CharClass, family: &str) {
    dialog(app, |d| {
        let mut settings = d.hold.settings();
        settings.note_recent(family);
        d.hold.set_settings(settings);
        d.edit_part(row(class), PartEdit::Font(family.into(), None));
    });
}

/// A picked family stays in the cells' Recent list after the pump, and becomes a recent font of the app only with OK.
#[test]
fn cell_picks_stay_recent_and_ok_records_the_used_ones() {
    let mut app = app();
    app.ui.recent_fonts = vec!["Inter".into()];
    let context = ctx(&app);
    open(&mut app).unwrap();
    new_font(&mut app);
    pick(&mut app, CharClass::Roman, "JetBrains Mono");
    crate::dialogs::host::pump(&mut app, &context);
    assert_eq!(dialog(&mut app, |d| d.hold.settings().recent), ["JetBrains Mono", "Inter"], "the pick stays recent in the dialog");
    assert_eq!(app.ui.recent_fonts, ["Inter"], "no font is applied before OK");
    cancel(&mut app);
    assert_eq!(app.ui.recent_fonts, ["Inter"], "Cancel applies no font");

    open(&mut app).unwrap();
    assert_eq!(dialog(&mut app, |d| d.hold.settings().recent), ["Inter"], "a reopened dialog does not list the canceled pick");
    new_font(&mut app);
    new_set(&mut app);
    // The Kana pick is replaced before OK, so no part uses it. The custom set's row follows the classes.
    pick(&mut app, CharClass::Kana, "Discarded Family");
    pick(&mut app, CharClass::Kana, "Source Serif 4");
    crate::dialogs::host::pump(&mut app, &context);
    dialog(&mut app, |d| d.edit_part(CharClass::ALL.len(), PartEdit::Font("JetBrains Mono".into(), None)));
    ok(&mut app).unwrap();
    assert_eq!(app.ui.recent_fonts, ["JetBrains Mono", "Source Serif 4", "Inter"], "OK records the picks its fonts use, newest first");
}

/// An idle draft cannot overwrite preferences changed elsewhere, and enabling Document loads its family set.
#[test]
fn picker_store_refreshes_external_preferences_and_document_families() {
    let mut app = app();
    app.ui.favorite_fonts.clear();
    app.ui.font_filters = FontFilters::default();
    app.run("text.create", json!({"x": 20, "y": 40, "text": "Fonts", "font": "Inter"})).unwrap();
    open(&mut app).unwrap();
    let store = dialog(&mut app, |d| d.hold.clone());
    app.ui.favorite_fonts = vec!["Inter".into()];
    app.ui.font_filters.variable = true;
    let context = ctx(&app);
    crate::dialogs::host::pump(&mut app, &context);
    assert!(store.settings().favorites.iter().any(|name| name == "Inter"), "an idle draft keeps the new shared stars");
    assert!(store.filters().variable, "an idle draft keeps the new shared filter");
    // An edit from another picker and this dialog arrive before the same pump.
    app.ui.font_filters.variable = false;
    let mut filters = store.filters();
    filters.favorites = true;
    filters.sets.push("document".into());
    store.set_filters(filters);
    crate::dialogs::host::pump(&mut app, &context);
    assert!(app.ui.font_filters.favorites, "this dialog's changed filter is stored");
    assert!(!app.ui.font_filters.variable, "the unrelated newer filter is preserved");
    assert!(store.sets().0.is_some_and(|families| families.iter().any(|name| name == "inter")), "the Document filter loads its live set");
    cancel(&mut app);
}

/// The file dialog the Composite Font row's `command` asks for, for the font named `key`, taken by [`pump`].
fn request(app: &mut VectorcraftApp, command: PresetCommands, key: Option<&str>) {
    let asked = dialog(app, |d| {
        d.list_fonts();
        let key = key.and_then(|name| d.font_keys.key(name));
        files(&d.fonts, &d.font_keys).request(command, key.as_ref())
    });
    assert!(asked.is_some(), "the entry asks for a file dialog");
    dialog(app, |d| d.file = asked);
    let ctx = ctx(app);
    pump(app, &ctx);
}

fn names(app: &VectorcraftApp) -> Vec<String> {
    app.session.active().unwrap().doc.composite_fonts.iter().map(|f| f.name.clone()).collect()
}

#[test]
fn delayed_load_and_replace_leave_the_reopened_composite_fonts_draft_alone() {
    let choices: [(PresetCommands, &[&str]); 2] = [(PresetCommands::Load, &["New draft", "From file"]), (PresetCommands::Replace, &["From file"])];
    for (command, expected_live) in choices {
        let mut app = app();
        let picker = scripted(&mut app);
        let ctx = ctx(&app);
        open(&mut app).unwrap();
        let bytes = dialog(&mut app, |d| {
            d.new_font("From file".into());
            file_bytes(&d.fonts).unwrap()
        });
        let dir = vectorcraft_testkit::TempDir::new("composite-fonts-late-picker");
        let file = dir.join("picked.vccomposite");
        std::fs::write(&file, bytes).unwrap();
        let path = file.to_str().unwrap();
        request(&mut app, command, None);
        assert_eq!(picker.requests().len(), 1);
        cancel(&mut app);
        open(&mut app).unwrap();
        dialog(&mut app, |d| d.new_font("New draft".into()));

        picker.answer(&[path]);
        poll(&mut app, &ctx);
        let draft_names = |app: &mut VectorcraftApp| dialog(app, |d| d.fonts.iter().map(|font| font.name.clone()).collect::<Vec<_>>());
        assert_eq!(draft_names(&mut app), ["New draft"], "the stale picker leaves the new draft alone");

        request(&mut app, command, None);
        assert_eq!(picker.requests().len(), 2);
        picker.answer(&[path]);
        poll(&mut app, &ctx);
        assert_eq!(draft_names(&mut app), expected_live, "a picker opened by the new draft still works");
        assert!(names(&app).is_empty(), "a picker only edits the draft");
    }
}

#[test]
fn load_and_replace_accept_a_browser_picked_file() {
    let choices: [(PresetCommands, &[&str]); 2] = [(PresetCommands::Load, &["Draft", "From Web"]), (PresetCommands::Replace, &["From Web"])];
    for (command, expected) in choices {
        let mut app = app();
        let picker = scripted(&mut app);
        let ctx = ctx(&app);
        open(&mut app).unwrap();
        let bytes = dialog(&mut app, |d| {
            d.new_font("From Web".into());
            file_bytes(&d.fonts).unwrap()
        });
        cancel(&mut app);
        open(&mut app).unwrap();
        dialog(&mut app, |d| d.new_font("Draft".into()));
        let dialogs = app.dialogs().unwrap();
        ctx.run_ui(egui::RawInput::default(), |ui| dialogs.with(|host| host.run(ui))).textures_delta.clear();
        let step = steps(&app);

        request(&mut app, command, None);
        picker.answer_contents(&[("picked.vccomposite", &bytes)]);
        poll(&mut app, &ctx);
        let draft_names = dialog(&mut app, |d| d.fonts.iter().map(|font| font.name.clone()).collect::<Vec<_>>());
        assert_eq!(draft_names, expected, "{}", app.ui.status);
        assert!(app.ui.status.contains("picked.vccomposite"), "{}", app.ui.status);
        assert!(names(&app).is_empty(), "picking a file edits only the draft");
        assert_eq!(steps(&app), step);
    }
}

/// Load and Replace refuse an oversized browser file while preserving both the draft and artwork;
/// a later valid file still reaches that same draft.
#[test]
fn oversized_browser_composite_font_files_leave_the_draft_unchanged() {
    for command in [PresetCommands::Load, PresetCommands::Replace] {
        let mut app = app();
        let picker = scripted(&mut app);
        let ctx = ctx(&app);
        open(&mut app).unwrap();
        dialog(&mut app, |d| d.new_font("Draft".into()));
        let dialogs = app.dialogs().unwrap();
        ctx.run_ui(egui::RawInput::default(), |ui| dialogs.with(|host| host.run(ui))).textures_delta.clear();
        let before = dialog(&mut app, |d| d.fonts.clone());
        let bytes = file_bytes(&before).unwrap();
        let step = steps(&app);
        let large = vec![b' '; MAX_FILE_BYTES + 1];
        request(&mut app, command, None);
        picker.answer_contents(&[("large.vccomposite", &large)]);
        poll(&mut app, &ctx);
        assert_eq!(
            app.ui.status,
            vectorcraft_engine::EngineError::BadParams { cmd: IMPORT.into(), msg: "the file is larger than 4 MB".into() }.to_string()
        );
        assert_eq!(dialog(&mut app, |d| d.fonts.clone()), before);
        assert!(names(&app).is_empty());
        assert_eq!(steps(&app), step);
        request(&mut app, command, None);
        picker.answer_contents(&[("valid.vccomposite", &bytes)]);
        poll(&mut app, &ctx);
        assert!(app.ui.status.contains("valid.vccomposite"), "{}", app.ui.status);
        assert_eq!(dialog(&mut app, |d| d.fonts.clone()), before);
        assert!(names(&app).is_empty());
        assert_eq!(steps(&app), step);
    }
}

fn steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The row of `class` in the parts table.
fn row(class: CharClass) -> usize {
    CharClass::ALL.iter().position(|c| *c == class).unwrap()
}

/// A new font named as the Composite Font row suggests, based on the one picked.
fn new_font(app: &mut VectorcraftApp) {
    dialog(app, |d| d.new_font(new_name(&d.fonts)));
}

/// A new custom set named as the Character Set row suggests, based on the one picked.
fn new_set(app: &mut VectorcraftApp) {
    dialog(app, |d| {
        let name = new_set_name(&d.font().map(|f| f.custom.clone()).unwrap_or_default());
        d.edit_sets(SetAction::New(name))
    })
    .unwrap();
}

fn sets(app: &mut VectorcraftApp) -> Vec<CustomCharSet> {
    dialog(app, |d| d.font().map(|f| f.custom.clone()).unwrap_or_default())
}

fn edit(app: &mut VectorcraftApp, act: SetAction) -> Result<(), String> {
    dialog(app, |d| d.edit_sets(act))
}

/// Type › Composite Fonts… opens on the document's fonts; New adds one, its parts edited in the
/// table; nothing changes until OK, which sets them as one undo step; Cancel leaves them.
#[test]
fn composite_fonts_change_on_ok_as_one_undo_step() {
    let mut app = app();
    crate::menus::invoke(&mut app, COMMAND, json!({}));
    assert!(is_open(&app));
    new_font(&mut app);
    dialog(&mut app, |d| {
        assert_eq!(d.font().unwrap().name, "Composite Font 1");
        d.edit_part(row(CharClass::Roman), PartEdit::Font("JetBrains Mono".into(), None));
        d.edit_part(row(CharClass::Roman), PartEdit::Size(80.0));
        d.edit_part(row(CharClass::Kana), PartEdit::ScaleAtCenter(true));
        d.name_font(0, "UI Composite A".into()).unwrap();
    });
    assert!(names(&app).is_empty());
    let before = steps(&app);
    ok(&mut app).unwrap();
    assert!(!is_open(&app));
    assert_eq!(names(&app), ["UI Composite A"]);
    assert_eq!(steps(&app), before + 1);
    let f = &app.session.active().unwrap().doc.composite_fonts[0];
    assert_eq!((f.parts.roman.font.as_str(), f.parts.roman.size, f.parts.kana.scale_at_center), ("JetBrains Mono", 80.0, true));
    // OK with nothing changed adds no step; Cancel leaves the fonts.
    open(&mut app).unwrap();
    ok(&mut app).unwrap();
    assert_eq!(steps(&app), before + 1);
    open(&mut app).unwrap();
    dialog(&mut app, CompositeFontsDialog::delete_font);
    cancel(&mut app);
    assert_eq!(names(&app), ["UI Composite A"]);
    // Delete takes the font out and OK sets none.
    open(&mut app).unwrap();
    dialog(&mut app, |d| {
        d.delete_font();
        assert!(d.font().is_none());
    });
    ok(&mut app).unwrap();
    assert!(names(&app).is_empty());
}

#[test]
fn a_held_composite_fonts_ok_keeps_the_draft_with_its_opening_document() {
    let mut app = app();
    app.run("file.new", json!({"width": 440, "height": 440})).unwrap();
    open(&mut app).unwrap();
    dialog(&mut app, |d| d.new_font("Destination only".into()));
    ok(&mut app).unwrap();
    let destination = (names(&app), steps(&app));

    app.run("document.activate", json!({"index": 0})).unwrap();
    let source = (names(&app), steps(&app));
    open(&mut app).unwrap();
    dialog(&mut app, |d| d.new_font("From the source".into()));
    let ctx = ctx(&app);
    let id = dialog_id(KIND);
    let dialogs = app.dialogs().unwrap();
    dialogs.with(|host| {
        assert!(!host.confirm_by_id(&ctx, id));
        assert_eq!(host.held_state(id), Some(HeldOk::Waiting));
    });

    app.run("document.activate", json!({"index": 1})).unwrap();
    crate::dialogs::host::pump(&mut app, &ctx);
    assert_eq!((names(&app), steps(&app)), destination, "the other document keeps its fonts and undo history");
    assert!(matches!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Refused(_))));
    assert!(is_open(&app));

    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!((names(&app), steps(&app)), source);
    ok(&mut app).unwrap();
    assert_eq!(names(&app), ["From the source"]);
    assert_eq!(steps(&app), source.1 + 1);
    assert!(!is_open(&app));
}

/// New is based on the font picked and takes the next free name; a name two fonts share, or one
/// left empty, keeps the dialog open and changes nothing.
#[test]
fn shared_or_empty_names_keep_the_dialog_open() {
    let mut app = app();
    open(&mut app).unwrap();
    new_font(&mut app);
    dialog(&mut app, |d| d.fonts[0].parts.numerals.font = "Inter".into());
    new_font(&mut app);
    let list = dialog(&mut app, |d| d.fonts.clone());
    assert_eq!(list.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Composite Font 1", "Composite Font 2"]);
    assert_eq!(list[1].parts.numerals.font, "Inter");
    // The name row refuses what the command would.
    let refused = |name: &str| name_error(list.iter().map(|f| f.name.as_str()), name);
    assert!(matches!(refused("composite font 1"), Some(PresetError::NameTaken)));
    assert!(matches!(refused("  "), Some(PresetError::InvalidName)));
    assert!(refused("UI Composite B").is_none());
    for bad in ["composite font 1", "  "] {
        dialog(&mut app, |d| d.fonts[1].name = bad.into());
        assert!(ok(&mut app).is_err(), "{bad:?}");
        assert!(is_open(&app));
        assert!(names(&app).is_empty());
    }
    dialog(&mut app, |d| d.fonts[1].name = "UI Composite B".into());
    ok(&mut app).unwrap();
    assert_eq!(names(&app), ["Composite Font 1", "UI Composite B"]);
}

/// Save… writes the font picked to a file; Load… adds the fonts of a file to the dialog's, replacing one
/// of the same name; a cancelled pick changes nothing; and opening the file adds them to the document.
#[test]
fn composite_fonts_go_through_files() {
    let dir = std::env::temp_dir().join(format!("vc-composite-fonts-ui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("fonts.vccomposite").to_string_lossy().to_string();
    let mut app = app();
    let picker = scripted(&mut app);
    let ctx = ctx(&app);
    open(&mut app).unwrap();
    dialog(&mut app, |d| {
        d.new_font("UI Composite IO".into());
        d.fonts[0].parts.roman.baseline = -12.0;
    });
    request(&mut app, PresetCommands::Save, Some("UI Composite IO"));
    picker.answer_saved(&file, None);
    poll(&mut app, &ctx);
    let saved = picker.file(&file).unwrap();
    assert!(String::from_utf8_lossy(&saved).contains("UI Composite IO"));
    // The file service holds what it saved; Load… reads the file from disk.
    std::fs::write(&file, &saved).unwrap();
    // Load: the same name is replaced, not added.
    dialog(&mut app, |d| d.fonts[0].parts.roman.baseline = 0.0);
    request(&mut app, PresetCommands::Load, None);
    picker.answer(&[file.as_str()]);
    poll(&mut app, &ctx);
    let list = dialog(&mut app, |d| d.fonts.clone());
    assert_eq!((list.len(), list[0].parts.roman.baseline), (1, -12.0));
    // A cancelled pick leaves the fonts.
    dialog(&mut app, |d| d.fonts[0].parts.roman.baseline = 5.0);
    request(&mut app, PresetCommands::Load, None);
    picker.cancel();
    poll(&mut app, &ctx);
    assert_eq!(dialog(&mut app, |d| d.fonts[0].parts.roman.baseline), 5.0);
    // Replace takes the fonts of the file in place of the dialog's.
    dialog(&mut app, |d| d.new_font("UI Composite Extra".into()));
    request(&mut app, PresetCommands::Replace, None);
    picker.answer(&[file.as_str()]);
    poll(&mut app, &ctx);
    let list = dialog(&mut app, |d| d.fonts.clone());
    assert_eq!((list.len(), list[0].name.as_str(), list[0].parts.roman.baseline), (1, "UI Composite IO", -12.0));
    cancel(&mut app);
    assert!(names(&app).is_empty());
    // Opening the file adds its fonts to the document.
    let bytes = std::fs::read(&file).unwrap();
    crate::io::open_bytes(&mut app, &file, &bytes, Some(file.clone())).unwrap();
    assert_eq!(names(&app), ["UI Composite IO"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// Custom shows the font's custom character sets: New adds a set (based on the one picked), Add
/// puts typed characters or the characters of Unicode codes into it once each, Delete takes the
/// picked character out, Delete Set takes the set out; OK sets them with the font as one step.
#[test]
fn custom_character_sets_are_edited_in_the_dialog() {
    let mut app = app();
    open(&mut app).unwrap();
    new_font(&mut app);
    dialog(&mut app, |d| d.custom = true);
    new_set(&mut app);
    assert_eq!(sets(&mut app)[0].name, "Character Set 1");
    let kanji = dialog(&mut app, |d| d.fonts[0].parts.kanji.clone());
    assert_eq!(sets(&mut app)[0].part, kanji);
    // Direct Entry adds each character once.
    dialog(&mut app, |d| d.entry = "※A※".into());
    edit(&mut app, SetAction::AddChars).unwrap();
    assert_eq!(sets(&mut app)[0].characters, "※A");
    assert_eq!(dialog(&mut app, |d| d.entry.clone()), "");
    // Unicode takes codes, with or without U+, and skips characters already in the set.
    dialog(&mut app, |d| {
        d.entry_mode = EntryMode::Unicode;
        d.entry = "U+3042, 41".into();
    });
    edit(&mut app, SetAction::AddChars).unwrap();
    assert_eq!(sets(&mut app)[0].characters, "※Aあ");
    for bad in ["zz", "1F600", "0009"] {
        dialog(&mut app, |d| d.entry = bad.into());
        assert!(edit(&mut app, SetAction::AddChars).is_err(), "{bad}");
        assert_eq!(sets(&mut app)[0].characters, "※Aあ");
    }
    dialog(&mut app, |d| {
        d.entry_mode = EntryMode::Direct;
        d.entry = "B😀".into();
    });
    assert!(edit(&mut app, SetAction::AddChars).is_err());
    assert_eq!(sets(&mut app)[0].characters, "※Aあ");
    // Delete takes the picked character out.
    dialog(&mut app, |d| d.picked_char = Some(0));
    edit(&mut app, SetAction::DeleteChar).unwrap();
    assert_eq!(sets(&mut app)[0].characters, "Aあ");
    assert_eq!(dialog(&mut app, |d| d.picked_char), None);
    // The set's name is edited through its field; New is based on the set picked.
    let (ctx, id) = (ctx(&app), dialog_id(KIND));
    app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, "setName", json!("Letters"))).unwrap();
    new_set(&mut app);
    let list = sets(&mut app);
    assert_eq!(list.iter().map(|s| (s.name.as_str(), s.characters.as_str())).collect::<Vec<_>>(), [("Letters", "Aあ"), ("Character Set 1", "Aあ")]);
    assert_eq!(dialog(&mut app, |d| d.set), 1);
    dialog(&mut app, CompositeFontsDialog::delete_set);
    assert_eq!(sets(&mut app).len(), 1);
    assert_eq!(dialog(&mut app, |d| d.json_fields()).unwrap()["setName"], "Letters");
    dialog(&mut app, |d| d.name_font(0, "UI Composite Sets".into())).unwrap();
    let before = steps(&app);
    ok(&mut app).unwrap();
    assert_eq!(steps(&app), before + 1);
    let f = &app.session.active().unwrap().doc.composite_fonts[0];
    assert_eq!((f.custom.len(), f.custom[0].name.as_str(), f.custom[0].characters.as_str()), (1, "Letters", "Aあ"));
}

/// A set is refused past the most a font keeps, with nothing changed.
#[test]
fn a_set_past_the_most_is_refused() {
    let mut app = app();
    open(&mut app).unwrap();
    new_font(&mut app);
    for _ in 0..CUSTOM_SETS_MAX {
        new_set(&mut app);
    }
    assert!(edit(&mut app, SetAction::New("One too many".into())).is_err());
    assert_eq!(sets(&mut app).len(), CUSTOM_SETS_MAX);
}

/// Two sets of the same name keep the dialog open and change nothing.
#[test]
fn custom_sets_sharing_a_name_keep_the_dialog_open() {
    let mut app = app();
    open(&mut app).unwrap();
    new_font(&mut app);
    new_set(&mut app);
    new_set(&mut app);
    let (ctx, id) = (ctx(&app), dialog_id(KIND));
    app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, "setName", json!("character set 1"))).unwrap();
    assert!(ok(&mut app).is_err());
    assert!(is_open(&app));
    assert!(names(&app).is_empty());
}

/// A composite font set in Inter, with its Roman part as `roman` changes it.
fn inter_font(roman: impl FnOnce(&mut vectorcraft_doc::CompositePart)) -> CompositeFont {
    let mut parts = vectorcraft_doc::CompositeParts::all(vectorcraft_doc::CompositePart::new("Inter", "Regular"));
    roman(&mut parts.roman);
    CompositeFont { name: "UI Composite Sample".into(), parts, custom: Vec::new() }
}

/// `ui.dialog.set` takes `sample`, `zoom` and the line fields; a zoom outside the Zoom menu or a
/// line that is not true or false is refused and leaves the dialog as it was.
#[test]
fn sample_fields_are_set_and_checked() {
    let mut app = app();
    open(&mut app).unwrap();
    let (ctx, id) = (ctx(&app), dialog_id(KIND));
    let dialogs = app.dialogs().unwrap();
    let set = |field: &str, value: Value| dialogs.with(|host| host.set_json_field(&ctx, id, field, value));
    let before = dialog(&mut app, |d| d.json_fields()).unwrap();
    assert_eq!((before["sample"].as_bool(), before["zoom"].as_u64()), (Some(false), Some(100)));
    let shown: Vec<bool> = sample::Mark::ALL.iter().map(|m| before[m.field()].as_bool().unwrap()).collect();
    assert_eq!(shown, [true, true, true, false, false, false, false]);
    for (field, value) in [("sample", json!(true)), ("zoom", json!(400)), ("lineCapHeight", json!(true)), ("lineBaseline", json!(false))] {
        set(field, value.clone()).unwrap_or_else(|e| panic!("{field}: {e}"));
        assert_eq!(dialog(&mut app, |d| d.json_fields()).unwrap()[field], value, "{field}");
    }
    for (field, value) in [("zoom", json!(30)), ("zoom", json!("200")), ("sample", json!(1)), ("lineXHeight", json!("yes"))] {
        assert!(set(field, value.clone()).is_err(), "{field} {value}");
    }
    let after = dialog(&mut app, |d| d.json_fields()).unwrap();
    assert_eq!((after["zoom"].as_u64(), after["sample"].as_bool(), after["lineXHeight"].as_bool()), (Some(400), Some(true), Some(false)));
}

/// A refused batch keeps the custom character that is picked.
#[test]
fn a_refused_batch_keeps_the_picked_character() {
    let mut app = app();
    open(&mut app).unwrap();
    dialog(&mut app, |d| d.picked_char = Some(0));
    crate::dialogs::batch::refused_in::<CompositeFontsDialog>(&app, &[("sample", json!(true)), ("zoom", json!(30))]);
    assert_eq!(dialog(&mut app, |d| (d.picked_char, d.json_fields().unwrap()["sample"].clone())), (Some(0), json!(false)));
}

/// The sample's lines: the em box and ICF box of the face the Kanji are set in (a face without
/// ideographs centers its em box 0.38 em above the baseline), the cap height and x-height of the
/// Roman part's face raised by its baseline and scaled by its vertical scale, the lowest descent
/// and highest ascent, and the top of the tallest glyph; all of them grow with the size.
#[test]
fn sample_lines_follow_the_parts() {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let (path, h) = sample::measure(&inter_font(|_| {}), 36.0);
    assert!(!path.elements().is_empty());
    let (bottom, top) = h.em_box.unwrap();
    assert!(close(bottom, -0.12 * 36.0) && close(top, 0.88 * 36.0), "{h:?}");
    let (ib, it) = h.icf_box.unwrap();
    assert!(ib >= bottom && it <= top && ib < it, "{h:?}");
    let (cap, x) = (h.cap_height.unwrap(), h.x_height.unwrap());
    assert!(0.0 < x && x < cap && cap < top, "{h:?}");
    let (low, high) = h.ascent_descent.unwrap();
    assert!(low < 0.0 && high > cap, "{h:?}");
    assert!(h.ascender.unwrap() > x, "{h:?}");
    // The Roman part raised by 10% and squeezed to half height moves its lines; the Kanji's stay.
    let (_, raised) = sample::measure(
        &inter_font(|p| {
            p.baseline = 10.0;
            p.v_scale = 50.0;
        }),
        36.0,
    );
    assert!(close(raised.cap_height.unwrap(), 3.6 + cap * 0.5), "{raised:?}");
    assert!(close(raised.x_height.unwrap(), 3.6 + x * 0.5), "{raised:?}");
    assert_eq!(raised.em_box, h.em_box);
    // At 200% every line is twice as far from the baseline.
    let (_, double) = sample::measure(&inter_font(|_| {}), 72.0);
    assert!(close(double.cap_height.unwrap(), cap * 2.0) && close(double.em_box.unwrap().1, top * 2.0), "{double:?}");
}

/// The ICF box is the Kanji face's ideographic character face inside its em box, and a Roman face
/// without an OS/2 cap height still gets a Cap Height line, estimated from its ascent.
#[test]
fn sample_lines_read_the_icf_box_and_estimate_a_missing_cap_height() {
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, HEIGHTLESS_FAMILY, height_font};
    let db = vectorcraft_text::FontDb::global();
    db.add_font(height_font(true).expect("the test font builds"));
    db.add_font(height_font(false).expect("the test font builds"));
    let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let mut f = inter_font(|p| p.font = HEIGHTLESS_FAMILY.into());
    f.parts.kanji.font = HEIGHT_FAMILY.into();
    let (_, h) = sample::measure(&f, 36.0);
    let (bottom, top) = h.icf_box.unwrap();
    assert!(close(bottom, -0.07 * 36.0) && close(top, 0.83 * 36.0), "{h:?}");
    let cap = h.cap_height.expect("an estimated cap height");
    assert!(cap > h.x_height.unwrap() && cap < h.ascent_descent.unwrap().1, "{h:?}");
}

/// A character its part's font lacks is drawn in a fallback face, and the lines measure that face:
/// in a font whose box runs to 0.9 em and which maps no `A`, `g`, `h`, `1` or `2`, the highest
/// ascent is the fallback face's.
#[test]
fn sample_lines_measure_the_faces_that_draw_the_glyphs() {
    use vectorcraft_text::test_fonts::{PATH_ALIGN_HHEA_FAMILY, path_align_font};
    vectorcraft_text::FontDb::global().add_font(path_align_font(PATH_ALIGN_HHEA_FAMILY).expect("the test font builds"));
    let mut f = inter_font(|_| {});
    f.parts = vectorcraft_doc::CompositeParts::all(vectorcraft_doc::CompositePart::new(PATH_ALIGN_HHEA_FAMILY, "Regular"));
    let (_, h) = sample::measure(&f, 36.0);
    let (_, high) = h.ascent_descent.unwrap();
    assert!(high > 0.9 * 36.0 + 0.5, "{h:?}");
}

/// The lines follow a vertical scale as the glyphs do: a custom set that holds the first Kanji at
/// half height halves the em box about its baseline, and Kana scaled at center keep the middle of
/// their em box, so their ascent moves up by the half they lose below it.
#[test]
fn sample_lines_follow_vertical_scale() {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let mut f = inter_font(|_| {});
    let mut half = vectorcraft_doc::CompositePart::new("Inter", "Regular");
    half.v_scale = 50.0;
    f.custom = vec![CustomCharSet { name: "Half".into(), characters: "永".into(), part: half }];
    let (_, h) = sample::measure(&f, 36.0);
    let (bottom, top) = h.em_box.unwrap();
    assert!(close(bottom, (0.38 - 0.5) * 18.0) && close(top, (0.38 + 0.5) * 18.0), "{h:?}");
    let kana = |at_center: bool| {
        let mut f = inter_font(|_| {});
        f.parts.kana.size = 300.0;
        f.parts.kana.v_scale = 50.0;
        f.parts.kana.scale_at_center = at_center;
        sample::measure(&f, 36.0).1.ascent_descent.unwrap()
    };
    // The Kana, at three times the size, give the highest ascent either way.
    let ((_, high), (_, raised)) = (kana(false), kana(true));
    assert!(close(raised, high + 0.38 * 108.0 * 0.5), "{high} {raised}");
}

/// The sample adds the first character of each custom set it does not hold yet, and a font whose
/// sets can't be used yet (two sharing a name while it is typed) still draws, without them.
#[test]
fn the_sample_takes_the_custom_sets() {
    let mut f = inter_font(|_| {});
    let set = |name: &str, characters: &str| CustomCharSet {
        name: name.into(),
        characters: characters.into(),
        part: vectorcraft_doc::CompositePart::new("Inter", "Regular"),
    };
    f.custom = vec![set("Marks", "〒※"), set("Letters", "A")];
    assert_eq!(sample::text(&f), format!("{}〒", sample::TEXT));
    f.custom = vec![set("Marks", "〒"), set("marks", "〒")];
    let (path, h) = sample::measure(&f, 36.0);
    assert!(!path.elements().is_empty() && h.cap_height.is_some());
}

/// The sample draws a color font's glyphs in their own colors, not in the dialog's text color.
#[test]
fn the_sample_draws_color_glyphs_in_their_colors() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    vectorcraft_text::FontDb::global().add_font(colr_font(false).expect("the test font builds"));
    let mut f = inter_font(|_| {});
    let mut colr = vectorcraft_doc::CompositePart::new(colr_family(false), "Regular");
    colr.size = 300.0;
    f.custom = vec![CustomCharSet { name: "Color".into(), characters: COLOUR_CHAR.to_string(), part: colr }];
    let img = sample::draw(&f, 36.0, 120.0, (900, 160), 1.0, egui::Color32::BLACK);
    let img = vectorcraft_render::Rendered { width: img.width, height: img.height, pixels: bytemuck::cast_slice::<u32, u8>(&img.pixels).to_vec() };
    let red = (0..img.height).flat_map(|y| (0..img.width).map(move |x| (x, y))).any(|(x, y)| {
        let p = img.pixel(x, y);
        p[0] > 200 && p[1] < 60 && p[2] < 60 && p[3] > 200
    });
    assert!(red, "the glyph's red layer is drawn");
    // Max Ascender reaches the top of the color glyph, three times the size of the rest.
    let (_, plain) = sample::measure(&inter_font(|_| {}), 36.0);
    let (_, tall) = sample::measure(&f, 36.0);
    assert!(tall.ascender.unwrap() > plain.ascender.unwrap() * 1.5, "{plain:?} {tall:?}");
}

/// The marks and the Zoom menu stand beside the sample, and under it where the window is too narrow for both. There a
/// click on the caption Zoom moves the focus to its menu, and a click on a mark shows it.
#[test]
fn the_zoom_menu_stays_in_a_narrow_window_and_its_caption_focuses_it() {
    use craft::ui::contract::Role;

    let mut p = crate::tests::panel_harness::Panel::new(app(), crate::tests::picks::dialogs);
    p.exact_window(egui::vec2(1300.0, 1100.0));
    open(&mut p.app()).unwrap();
    new_font(&mut p.app());
    dialog(&mut p.app(), |d| d.sample.insert("sample".into(), json!(true)));
    p.frame();
    let places = |p: &crate::tests::panel_harness::Panel| (p.rect_role("Sample", Role::IMAGE), p.rect_role("Zoom", Role::COMBO_BOX));
    let (sample, zoom) = places(&p);
    assert!(sample.right() <= zoom.left(), "{sample} {zoom}");
    p.exact_window(egui::vec2(360.0, 1100.0)).frame();
    p.frame();
    let (sample, zoom) = places(&p);
    assert!(sample.bottom() <= zoom.top() && zoom.right() <= 360.0, "{sample} {zoom}");

    assert!(!p.focused_role("Zoom", Role::COMBO_BOX));
    let at = p.painted("Zoom")[0].center();
    p.click_at(at);
    assert!(p.focused_role("Zoom", Role::COMBO_BOX));
    let shown = |p: &crate::tests::panel_harness::Panel| dialog(&mut p.app(), |d| d.sample["lineCapHeight"].clone());
    assert_eq!(shown(&p), json!(false));
    p.click_role("Cap Height", Role::BUTTON);
    assert_eq!(shown(&p), json!(true));
}

/// The whole sample shows in a window narrower than itself, smaller at the same proportions. A window with the room
/// shows it at its own size again.
#[test]
fn the_sample_shrinks_to_a_narrow_window() {
    use craft::ui::contract::Role;

    let mut p = crate::tests::panel_harness::Panel::new(app(), crate::tests::picks::dialogs);
    p.exact_window(egui::vec2(1300.0, 1100.0));
    open(&mut p.app()).unwrap();
    new_font(&mut p.app());
    dialog(&mut p.app(), |d| d.sample.insert("sample".into(), json!(true)));
    let mut sample_in = |width: f32| {
        p.exact_window(egui::vec2(width, 1100.0)).frame();
        p.frame();
        let sample = p.rect_role("Sample", Role::IMAGE);
        let seen = p.seen_rect_role("Sample", Role::IMAGE).expect("the sample shows");
        assert!((seen.width() - sample.width()).abs() < 1.0, "{seen} of {sample} shows in a window {width} wide");
        sample
    };
    let own = sample_in(1300.0);
    let narrow = sample_in(420.0);
    assert!(narrow.width() < own.width() && narrow.width() > own.width() / 2.0, "{narrow} {own}");
    assert!((narrow.aspect_ratio() - own.aspect_ratio()).abs() < 0.05, "{narrow} {own}");
    assert!((sample_in(1300.0).width() - own.width()).abs() < 1.0);
    // Here the sample has its room and the Zoom menu has none beside it.
    let above = sample_in(700.0);
    assert!((above.width() - own.width()).abs() < 1.0, "{above} {own}");
    assert!(above.bottom() <= p.rect_role("Zoom", Role::COMBO_BOX).top());
}

/// The menu of a font in the open Composite Font list renames and deletes that font. The font picked stays picked, a
/// name another font has is refused with its reason, and OK sets the fonts left as one undo step.
#[test]
fn the_open_font_list_renames_and_deletes_fonts() {
    const LIST: &str = "Composite Font";
    let mut p = crate::tests::panel_harness::Panel::new(app(), crate::tests::picks::dialogs);
    p.room(egui::vec2(1280.0, 1100.0));
    open(&mut p.app()).unwrap();
    for name in ["Alpha", "Beta", "Gamma"] {
        dialog(&mut p.app(), |d| d.new_font(name.into()));
    }
    let undo = steps(&p.app());
    let fonts = |p: &crate::tests::panel_harness::Panel| {
        dialog(&mut p.app(), |d| (d.fonts.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join(", "), d.font().unwrap().name.clone()))
    };
    p.rename_preset_row(LIST, "Alpha", "Proofs");
    assert_eq!(fonts(&p), ("Proofs, Beta, Gamma".into(), "Gamma".into()));
    p.rename_preset_row(LIST, "Proofs", "beta");
    assert_eq!(fonts(&p), ("Proofs, Beta, Gamma".into(), "Gamma".into()), "Beta has the name");
    assert_eq!(dialog(&mut p.app(), |d| d.refusal.clone()).as_deref(), Some(PresetWords::default().name_taken.as_str()));
    assert!(p.shows_assertive_alert(PresetWords::default().name_taken.as_str()), "screen readers hear why the name stays");
    // Another case of a font's own name is no clash, and a name the document would refuse is refused here.
    p.rename_preset_row(LIST, "Proofs", &"n".repeat(300));
    assert_eq!(fonts(&p), ("Proofs, Beta, Gamma".into(), "Gamma".into()), "the name is too long");
    assert_eq!(dialog(&mut p.app(), |d| d.refusal.clone()).as_deref(), Some(PresetWords::default().name_invalid.as_str()));
    p.rename_preset_row(LIST, "Beta", "BETA");
    assert_eq!(fonts(&p), ("Proofs, BETA, Gamma".into(), "Gamma".into()));
    assert_eq!(dialog(&mut p.app(), |d| d.refusal.clone()), None);
    p.delete_preset_row(LIST, "Proofs");
    assert_eq!(fonts(&p), ("BETA, Gamma".into(), "Gamma".into()));
    p.delete_preset_row(LIST, "Gamma");
    assert_eq!(fonts(&p), ("BETA".into(), "BETA".into()), "the font picked gives way to the one left");
    assert!(names(&p.app()).is_empty(), "the document waits for OK");
    ok(&mut p.app()).unwrap();
    assert_eq!(names(&p.app()), ["BETA"]);
    assert_eq!(steps(&p.app()), undo + 1);
}

/// An installed font's name, in any case, is refused where it is typed: New… keeps its prompt open and Rename… in the
/// open list keeps the font's name, both with a notice that names the installed font.
#[test]
fn an_installed_fonts_name_is_refused_for_a_new_and_a_renamed_font() {
    const CLASH: &str = "`iNTER` is the name of an installed font";
    let mut p = crate::tests::panel_harness::Panel::new(app(), crate::tests::picks::dialogs);
    p.room(egui::vec2(1280.0, 1100.0));
    open(&mut p.app()).unwrap();
    let fonts =
        |p: &crate::tests::panel_harness::Panel| dialog(&mut p.app(), |d| d.fonts.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join(", "));
    p.click("New…");
    p.type_into("Name", "iNTER");
    assert_eq!(fonts(&p), "", "New makes no font of the name");
    assert!(p.shows_assertive_alert(CLASH), "the notice names the installed font");
    p.type_into("Name", "Alpha");
    p.frame();
    assert_eq!(fonts(&p), "Alpha", "the prompt stayed open for another name");
    assert!(!p.shows(CLASH), "the notice goes with the name");
    p.rename_preset_row("Composite Font", "Alpha", "iNTER");
    assert_eq!(fonts(&p), "Alpha", "Rename keeps the name");
    assert!(p.shows_assertive_alert(CLASH), "the notice names the installed font");
    ok(&mut p.app()).unwrap();
    assert_eq!(names(&p.app()), ["Alpha"], "OK takes the fonts left");
}

/// A name the document's own composite font has stays allowed when an installed font has it too: the font can be renamed
/// and take the name back, in another case, and OK sets it.
#[test]
fn a_documents_own_font_can_take_back_an_installed_fonts_name() {
    const LIST: &str = "Composite Font";
    const OWN: &str = "CF Dialog Own Name";
    let mut app = app();
    app.run(COMMAND, json!({"fonts": [{"name": OWN, "parts": {"kanji": {"font": "JetBrains Mono"}}}]})).unwrap();
    // Installed after the document has the composite font, as in a file from a computer without the installed font.
    FontDb::global().add_font(vectorcraft_text::test_fonts::named_copy(true, (OWN, "Regular", "1.0", "CFDialogOwnName")).unwrap());
    assert!(FontDb::global().has_installed_family(OWN));
    let mut p = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    p.room(egui::vec2(1280.0, 1100.0));
    open(&mut p.app()).unwrap();
    let shown = |p: &crate::tests::panel_harness::Panel| dialog(&mut p.app(), |d| (d.font().unwrap().name.clone(), d.refusal.clone()));
    p.rename_preset_row(LIST, OWN, "Proofs");
    assert_eq!(shown(&p), ("Proofs".into(), None));
    p.rename_preset_row(LIST, "Proofs", "cf dialog own name");
    assert_eq!(shown(&p), ("cf dialog own name".into(), None), "the document has the name");
    ok(&mut p.app()).unwrap();
    assert_eq!(names(&p.app()), ["cf dialog own name"]);
}

/// A rename of a font or set that is gone is refused with a reason, and OK takes that reason away, so the notice shows
/// why OK itself was refused.
#[test]
fn a_rename_of_a_missing_font_or_set_is_refused_and_ok_clears_the_reason() {
    let mut app = app();
    open(&mut app).unwrap();
    dialog(&mut app, |d| {
        d.new_font("Alpha".into());
        d.new_font("Beta".into());
        // 0 is the key of no font or set.
        assert_eq!(d.rename_set(0, "Marks".into()), Err("no such character set".into()));
        d.rename_font(0, "Proofs".into());
        assert_eq!(d.refusal.as_deref(), Some("no such composite font"));
        d.fonts[0].parts.kanji.font = "Beta".into();
    });
    let refused = ok(&mut app).unwrap_err();
    assert!(refused.contains("is set in `Beta`, a composite font"), "{refused}");
    assert_eq!(dialog(&mut app, |d| d.refusal.clone()), None, "the notice shows why OK was refused");
}

/// While New… holds an installed font's name, a notice of its own shows why OK was refused.
#[test]
fn a_refused_ok_shows_its_reason_beside_the_name_in_the_prompt() {
    const CLASH: &str = "`iNTER` is the name of an installed font";
    let mut p = crate::tests::panel_harness::Panel::new(app(), crate::tests::picks::dialogs);
    p.room(egui::vec2(1280.0, 1100.0));
    open(&mut p.app()).unwrap();
    dialog(&mut p.app(), |d| {
        d.new_font("Alpha".into());
        d.new_font("Beta".into());
        d.fonts[0].parts.kanji.font = "Beta".into();
    });
    p.click("New…");
    p.type_into("Name", "iNTER");
    assert!(p.shows_assertive_alert(CLASH));
    let refused = ok(&mut p.app()).unwrap_err();
    p.frame();
    assert!(p.shows_assertive_alert(&refused), "the notice shows `{refused}`");
    assert!(p.shows_assertive_alert(CLASH), "the prompt still holds the name");
}

/// The menu of a set in the open Character Set list renames and deletes that custom set. The set picked stays picked,
/// and a name another set of the font has is refused with its reason.
#[test]
fn the_open_character_set_list_renames_and_deletes_sets() {
    const LIST: &str = "Character Set";
    let mut p = crate::tests::panel_harness::Panel::new(app(), crate::tests::picks::dialogs);
    p.room(egui::vec2(1280.0, 1100.0));
    open(&mut p.app()).unwrap();
    new_font(&mut p.app());
    dialog(&mut p.app(), |d| d.custom = true);
    for name in ["Alpha", "Beta", "Gamma"] {
        edit(&mut p.app(), SetAction::New(name.into())).unwrap();
    }
    let shown = |p: &crate::tests::panel_harness::Panel| {
        dialog(&mut p.app(), |d| {
            let sets = &d.font().unwrap().custom;
            (sets.iter().map(|s| s.name.clone()).collect::<Vec<_>>().join(", "), sets[d.set_index()].name.clone())
        })
    };
    p.rename_preset_row(LIST, "Alpha", "Kana Marks");
    assert_eq!(shown(&p), ("Kana Marks, Beta, Gamma".into(), "Gamma".into()));
    p.rename_preset_row(LIST, "Kana Marks", "beta");
    assert_eq!(shown(&p), ("Kana Marks, Beta, Gamma".into(), "Gamma".into()), "Beta has the name");
    assert_eq!(dialog(&mut p.app(), |d| d.refusal.clone()).as_deref(), Some(PresetWords::default().name_taken.as_str()));
    p.delete_preset_row(LIST, "Kana Marks");
    assert_eq!(shown(&p), ("Beta, Gamma".into(), "Gamma".into()));
    p.delete_preset_row(LIST, "Gamma");
    assert_eq!(shown(&p), ("Beta".into(), "Beta".into()), "the set picked gives way to the one left");
}

/// The name prompt renames the font it was opened for after the open list renames that font and gives its old name to
/// another one, and no font once the list deletes it.
#[test]
fn the_font_name_prompt_keeps_its_font_while_the_open_list_renames() {
    const LIST: &str = "Composite Font";
    let mut p = crate::tests::panel_harness::Panel::new(app(), crate::tests::picks::dialogs);
    p.room(egui::vec2(1280.0, 1100.0));
    open(&mut p.app()).unwrap();
    dialog(&mut p.app(), |d| {
        d.new_font("Alpha".into());
        d.new_font("Beta".into());
        d.select(0);
    });
    let fonts = |p: &crate::tests::panel_harness::Panel| {
        dialog(&mut p.app(), |d| (d.fonts.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join(", "), d.refusal.clone()))
    };
    p.prompt_preset_name(LIST);
    p.rename_preset_row(LIST, "Alpha", "Proofs");
    p.rename_preset_row(LIST, "Beta", "Alpha");
    p.close_preset_list("Alpha");
    p.type_into("Name", "Kept");
    assert_eq!(fonts(&p), ("Kept, Alpha".into(), None), "the font first named Alpha");

    p.prompt_preset_name(LIST);
    p.delete_preset_row(LIST, "Kept");
    p.rename_preset_row(LIST, "Alpha", "Kept");
    p.close_preset_list("Kept");
    p.type_into("Name", "Lost");
    assert_eq!(fonts(&p), ("Kept".into(), Some("no such composite font".into())), "the font of the prompt is gone");
}

/// The name prompt renames the character set it was opened for after the open list gives that set's old name to another
/// one, and none once the list deletes it or while another font, with a set of the same name, is picked.
#[test]
fn the_set_name_prompt_keeps_its_set_while_the_open_list_renames() {
    const LIST: &str = "Character Set";
    let mut p = crate::tests::panel_harness::Panel::new(app(), crate::tests::picks::dialogs);
    p.room(egui::vec2(1280.0, 1100.0));
    open(&mut p.app()).unwrap();
    new_font(&mut p.app());
    for name in ["Alpha", "Beta"] {
        edit(&mut p.app(), SetAction::New(name.into())).unwrap();
    }
    dialog(&mut p.app(), |d| {
        d.custom = true;
        d.select_set(0);
    });
    let sets = |p: &crate::tests::panel_harness::Panel| {
        dialog(&mut p.app(), |d| (d.font().unwrap().custom.iter().map(|s| s.name.clone()).collect::<Vec<_>>().join(", "), d.refusal.clone()))
    };
    let gone = Some("no such character set".to_owned());
    p.prompt_preset_name(LIST);
    p.rename_preset_row(LIST, "Alpha", "Marks");
    p.rename_preset_row(LIST, "Beta", "Alpha");
    p.close_preset_list("Alpha");
    p.type_into("Name", "Kept");
    assert_eq!(sets(&p), ("Kept, Alpha".into(), None), "the set first named Alpha");

    // A new font starts with copies of the sets of the font picked.
    p.prompt_preset_name(LIST);
    dialog(&mut p.app(), |d| d.new_font("Copy".into()));
    p.type_into("Name", "Lost");
    assert_eq!(sets(&p), ("Kept, Alpha".into(), gone.clone()), "the prompt names a set of the other font");

    p.prompt_preset_name(LIST);
    p.delete_preset_row(LIST, "Kept");
    p.rename_preset_row(LIST, "Alpha", "Kept");
    p.close_preset_list("Kept");
    p.type_into("Name", "Lost");
    assert_eq!(sets(&p), ("Kept".into(), gone), "the set of the prompt is gone");
}

/// Of two fonts or sets with one name, which the `name` and `setName` fields take and OK refuses, the one left after the
/// first is deleted keeps its own key, whichever is picked: a prompt opened for it renames it, and a prompt opened for
/// the deleted one is refused.
#[test]
fn a_font_and_a_set_keep_their_keys_when_another_of_the_same_name_is_deleted() {
    for picked in [0, 1] {
        let mut app = app();
        open(&mut app).unwrap();
        dialog(&mut app, |d| {
            d.new_font("Alpha".into());
            for name in ["Marks", "Kana"] {
                d.edit_sets(SetAction::New(name.into())).unwrap();
            }
            d.name_set(1, "Marks".into()).unwrap();
            let [first, second] = d.list_sets().unwrap().keys().collect::<Vec<_>>()[..] else { panic!("a key each") };
            d.select_set(picked);
            d.set_event(NamedPresetEvent::Delete(first));
            assert_eq!(d.rename_set(first, "Lost".into()), Err("no such character set".into()), "set {picked} picked");
            assert_eq!(d.rename_set(second, "Kept".into()), Ok(()), "set {picked} picked");
            assert_eq!(d.font().unwrap().custom.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Kept"]);

            d.new_font("Beta".into());
            d.name_font(1, "Alpha".into()).unwrap();
            let [first, second] = d.font_keys.keys().collect::<Vec<_>>()[..] else { panic!("a key each") };
            d.select(picked);
            d.font_event(NamedPresetEvent::Delete(first));
            d.rename_font(second, "Kept".into());
            assert_eq!(d.refusal, None, "font {picked} picked");
            assert_eq!(d.fonts.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Kept"]);
            d.rename_font(first, "Lost".into());
            assert_eq!(d.refusal.as_deref(), Some("no such composite font"), "font {picked} picked");
        });
    }
}

/// With Custom on, the dialog draws the set's characters and its buttons.
#[test]
fn custom_character_sets_draw_their_characters_and_the_buttons() {
    let mut p = crate::tests::panel_harness::Panel::new(app(), crate::tests::picks::dialogs);
    open(&mut p.app()).unwrap();
    new_font(&mut p.app());
    dialog(&mut p.app(), |d| d.custom = true);
    new_set(&mut p.app());
    dialog(&mut p.app(), |d| d.entry = "AB".into());
    edit(&mut p.app(), SetAction::AddChars).unwrap();
    p.frame();
    for name in ["A", "B", "OK", "Cancel"] {
        assert!(p.shows(name), "{name} is drawn");
    }
}

/// The parts table's Style: a style highlighted with the arrow keys leaves the font's parts as they were, Escape closes
/// the list with nothing changed, and Enter sets the style.
#[test]
fn a_highlighted_part_style_applies_only_once_it_is_chosen() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    use crate::tests::panel_harness::Panel;

    let mut p = Panel::new(app(), crate::tests::picks::dialogs);
    p.room(egui::vec2(1280.0, 1100.0));
    open(&mut p.app()).unwrap();
    new_font(&mut p.app());
    dialog(&mut p.app(), |d| {
        for class in CharClass::ALL {
            d.edit_part(row(class), PartEdit::Font("Source Sans 3".into(), Some("Regular".into())));
        }
    });
    p.frame();
    p.frame();
    let parts = |p: &Panel| dialog(&mut p.app(), |d| d.font().map(|f| f.parts.clone()));
    let before = parts(&p);
    p.click_role("Style", Role::COMBO_BOX);
    p.key(Key::ArrowDown, Modifiers::NONE);
    p.frame();
    assert_eq!(parts(&p), before, "a highlighted style changes no part");
    p.key(Key::Escape, Modifiers::NONE);
    p.frame();
    assert!(is_open(&p.app()), "Escape closes the list, not the dialog");
    assert_eq!(parts(&p), before, "Escape leaves the parts as they were");
    p.click_role("Style", Role::COMBO_BOX);
    p.key(Key::ArrowDown, Modifiers::NONE);
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    assert!(is_open(&p.app()), "Enter in the list keeps the dialog open");
    assert_ne!(parts(&p), before, "Enter sets the style");
}

/// Leaving a part's Size or Baseline on text that is not a number cancels the typing, and the part goes back to the
/// value it had before it.
#[test]
fn a_canceled_part_percentage_restores_the_part() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    use crate::tests::panel_harness::Panel;

    let mut p = Panel::new(app(), crate::tests::picks::dialogs);
    p.room(egui::vec2(1280.0, 1100.0));
    open(&mut p.app()).unwrap();
    new_font(&mut p.app());
    p.frame();
    p.frame();
    let parts = |p: &Panel| dialog(&mut p.app(), |d| d.font().map(|f| f.parts.clone()));
    for name in ["Size", "Baseline"] {
        let before = parts(&p);
        p.click_role(name, Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("37");
        assert_ne!(parts(&p), before, "typing into {name} proposes a value");
        p.type_text("x");
        p.key(Key::Tab, Modifiers::NONE);
        p.frame();
        assert!(is_open(&p.app()), "leaving {name} keeps the dialog open");
        assert_eq!(parts(&p), before, "leaving {name} on text that is not a number restores the part");
    }
}

/// Changing units is display-only; editing in Q converts back into the canonical percentage.
#[test]
fn composite_part_units_convert_edits_and_keep_full_percent_values() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    open(&mut panel.app()).unwrap();
    new_font(&mut panel.app());
    let undo = steps(&panel.app());
    dialog(&mut panel.app(), |d| d.edit_part(row(CharClass::Kanji), PartEdit::Size(87.65)));
    panel.frame();
    panel.frame();
    let shown = |p: &Panel| p.numeric_role("Size", Role::SPIN_BUTTON).and_then(|n| n.value).expect("a numeric size");
    let draft = |p: &Panel| dialog(&mut p.app(), |d| d.font().unwrap().parts.clone());
    let before = draft(&panel);
    assert_eq!(dialog(&mut panel.app(), |d| d.units), CompositeUnits::Percent);
    assert!((shown(&panel) - 87.65).abs() < 1e-6);

    panel.click_role("Units", Role::COMBO_BOX);
    panel.click("Q");
    panel.frame();
    assert_eq!(dialog(&mut panel.app(), |d| d.units), CompositeUnits::Q);
    assert_eq!(draft(&panel), before, "switching units changes no canonical part values");
    assert!((shown(&panel) - 11.3945).abs() < 1e-6);

    panel.click_role("Size", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("10");
    panel.key(Key::Tab, Modifiers::NONE);
    panel.frame();
    let edited = draft(&panel);
    assert!((edited.kanji.size - 10.0 / 13.0 * 100.0).abs() < 1e-9);
    assert!((shown(&panel) - 10.0).abs() < 1e-6);

    panel.click_role("Units", Role::COMBO_BOX);
    panel.click("%");
    panel.frame();
    assert_eq!(draft(&panel), edited, "returning to percent retains the full converted value");
    assert!((shown(&panel) - edited.kanji.size).abs() < 1e-6);
    assert_eq!(steps(&panel.app()), undo, "the draft has not edited the document");
}

#[test]
fn composite_fonts_approval_does_not_replace_definitions_restored_by_revert() {
    let mut app = app();
    open(&mut app).unwrap();
    dialog(&mut app, |d| d.new_font("Saved Font".into()));
    ok(&mut app).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("composite-fonts-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
    open(&mut app).unwrap();
    dialog(&mut app, |d| d.new_font("Unsaved Font".into()));
    ok(&mut app).unwrap();
    open(&mut app).unwrap();
    dialog(&mut app, |d| d.new_font("Stale Draft Font".into()));

    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let restored_step = steps(&app);
    assert_eq!(names(&app), ["Saved Font"]);
    assert_eq!(ok(&mut app), Err("The document was reverted. Reopen this dialog to continue.".into()));
    assert_eq!(names(&app), ["Saved Font"]);
    assert_eq!(steps(&app), restored_step);

    cancel(&mut app);
    open(&mut app).unwrap();
    dialog(&mut app, |d| d.new_font("Fresh Font".into()));
    ok(&mut app).unwrap();
    assert_eq!(names(&app), ["Saved Font", "Fresh Font"]);
}

/// OK does not replace composite fonts that were added, changed or deleted in the document while the dialog was open.
/// Once the document has its fonts back, the same draft is accepted.
#[test]
fn ok_refuses_composite_fonts_the_document_changed_while_the_dialog_was_open() {
    const OWN: &str = "CF Outside Own";
    const DRAFT: &str = "CF Outside Draft";
    let own = json!({"name": OWN, "parts": {"kanji": {"font": "JetBrains Mono"}}});
    for (change, fonts) in [
        ("added", json!([own, {"name": "CF Outside Later", "parts": {"kanji": {"font": "JetBrains Mono"}}}])),
        ("changed", json!([{"name": OWN, "parts": {"kanji": {"font": "Inter"}}}])),
        ("deleted", json!([])),
    ] {
        let mut app = app();
        app.run(COMMAND, json!({ "fonts": [own] })).unwrap();
        open(&mut app).unwrap();
        dialog(&mut app, |d| d.new_font(DRAFT.into()));
        app.run(COMMAND, json!({ "fonts": fonts })).unwrap();
        let outside = app.session.active().unwrap().doc.composite_fonts.clone();
        let undo = steps(&app);
        assert_eq!(ok(&mut app), Err(FONTS_CHANGED.into()), "{change}");
        assert!(is_open(&app), "{change}");
        assert_eq!(app.session.active().unwrap().doc.composite_fonts, outside, "{change}");
        assert_eq!(steps(&app), undo, "{change}");

        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(names(&app), [OWN], "{change}");
        ok(&mut app).unwrap();
        assert_eq!(names(&app), [OWN, DRAFT], "{change}");
    }
}
