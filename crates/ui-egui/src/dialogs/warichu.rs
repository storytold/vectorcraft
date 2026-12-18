//! Character panel menu › Warichu Settings… (or `ui.warichuSettings`): the Lines, Line Gap,
//! Scale and Alignment of the characters the Character panel acts on, which set how a block of
//! warichu characters is stacked inside its line. The dialog opens on the values the selected
//! characters share (a blank field where they differ). OK runs `text.setFormat`
//! (`text.setRangeStyle` while the Type tool edits text) with the values that changed, as one undo
//! step; characters that differ keep a value left blank. It does not turn Warichu on or off.
//!
//! Fields: `warichuLines` (1..6), `warichuGap` (pt, 0..100), `warichuScale` (%, 10..100) and
//! `warichuAlign`, as `text.setFormat` takes them. Alignment is a row of icon buttons, one per
//! alignment of the lines within the Warichu block; the alignments the Paragraph panel also has
//! use its icons.
//!
//! Behavior reference (public documentation):
//! <https://helpx.adobe.com/illustrator/using/formatting-asian-characters.html>.

use craft::behavior::{IconId, Mixed};
use craft::ui::choice::Segmented;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _};
use craft::ui::dialog::FieldRefusal;
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
// PLAN: assumed path of `UnitKind`
use craft::ui::runtime::env::UnitKind;
use serde_json::{Map, Value, json};
use vectorcraft_doc::WarichuAlign;
use vectorcraft_doc::text::{MAX_WARICHU_GAP, WARICHU_LINES, WARICHU_SCALE};

use crate::VectorcraftApp;
// PLAN: assumed `LengthUnits` path
use craft::ui::runtime::env::LengthUnits;

/// The dialog kind of Warichu Settings.
pub const KIND: &str = "warichuSettings";

/// The fields, as `text.setFormat` names them.
const KEYS: [&str; 4] = ["warichuLines", "warichuGap", "warichuScale", "warichuAlign"];

/// The Alignment choices, by the value `text.setFormat` takes and their label, in the order the
/// buttons show them.
fn aligns() -> [(&'static str, &'static str); 8] {
    WarichuAlign::ALL.map(|a| {
        let label = match a {
            WarichuAlign::Auto => tl!("Auto"),
            WarichuAlign::Left => tl!("Align left"),
            WarichuAlign::Center => tl!("Align center"),
            WarichuAlign::Right => tl!("Align right"),
            WarichuAlign::JustifyLeft => tl!("Justify with last line aligned left"),
            WarichuAlign::JustifyCenter => tl!("Justify with last line aligned center"),
            WarichuAlign::JustifyRight => tl!("Justify with last line aligned right"),
            WarichuAlign::JustifyAll => tl!("Justify all lines"),
        };
        (a.id(), label)
    })
}

/// Sets `key` to the value the characters share, or marks it mixed where they differ. The one rule the
/// East Asian and paragraph dialogs open their values by.
pub(super) fn set_shared(fields: &mut DialogFields, key: &str, shared: Option<impl Into<FieldValue>>) {
    match shared {
        Some(v) => fields.set(key, v),
        None => fields.set_mixed(key),
    }
}

/// The icon of the Alignment button for `align`: the Paragraph panel's icon for the same
/// alignment, and its own icon for Auto.
fn align_icon(align: WarichuAlign) -> &'static str {
    match align {
        WarichuAlign::Auto => "dc-warichu-auto",
        WarichuAlign::Left => "dc-para-left",
        WarichuAlign::Center => "dc-para-center",
        WarichuAlign::Right => "dc-para-right",
        WarichuAlign::JustifyLeft => "dc-para-justify-left",
        WarichuAlign::JustifyCenter => "dc-para-justify-center",
        WarichuAlign::JustifyRight => "dc-para-justify-right",
        WarichuAlign::JustifyAll => "dc-para-justify-all",
    }
}

/// The Alignment buttons: one icon button per alignment, named by its label. The dialog opens with
/// none pressed when the characters differ. A click sets `warichuAlign` to the alignment's id. The
/// row keeps the automation key `warichuSettings.warichuAlign`, and each button adds its id to it.
fn align_row(ui: &mut egui::Ui, fields: &mut DialogFields, cx: &mut CustomContext) -> egui::Response {
    let entries: Vec<Entry<&'static str>> =
        WarichuAlign::ALL.into_iter().zip(aligns()).map(|(a, (id, label))| Entry::new(id, label).icon(IconId::new(align_icon(a))).key(id)).collect();
    let shown = fields.text(KEYS[3]).and_then(|id| aligns().into_iter().find(|(held, _)| *held == id)).map(|(id, _)| id);
    let bound = shown.map_or(Mixed::Mixed, Mixed::Same);
    let mut row = Segmented::new(tl!("Alignment:"), Bind::given(bound), &entries);
    if let Some(key) = cx.part_key(KEYS[3]) {
        row = row.automation_key(key);
    }
    let shown_row = row.show(ui);
    if let Some(&picked) = shown_row.value()
        && Some(picked) != shown
    {
        fields.set(KEYS[3], picked);
    }
    shown_row.response
}

/// Sets `warichuAlign` from automation: the id of a [`WarichuAlign`], refused otherwise with the
/// refusal every dialog field gives a value it does not take.
fn set_align(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    match value.as_str().filter(|id| WarichuAlign::from_id(id).is_some()) {
        Some(id) => {
            fields.set(key, id);
            Ok(())
        }
        None => Err(FieldRefusal::Rejects(&value).message(key)),
    }
}

/// The rows of the dialog; Line Gap is shown in `lengths`.
fn rows(lengths: LengthUnits) -> Vec<Param> {
    vec![
        Param::new(KEYS[0], tl!("Lines:"), ParamKind::int(Some(i64::from(*WARICHU_LINES.start())), Some(i64::from(*WARICHU_LINES.end())), 2)),
        Param::number(KEYS[1], tl!("Line Gap:"), 0.0, 1.0, 2).length(lengths).bounds(Some(0.0), Some(MAX_WARICHU_GAP)),
        Param::number(KEYS[2], tl!("Scale:"), 50.0, 1.0, 1).bounds(Some(*WARICHU_SCALE.start()), Some(*WARICHU_SCALE.end())).unit(UnitKind::Percent),
        Param::custom(KEYS[3], tl!("Alignment:"), align_row).on_set(set_align),
    ]
}

/// Open Warichu Settings on the characters the Character panel acts on.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    crate::panels::character::text_style(app).ok_or("select some type first")?;
    let target = crate::panels::character::format_target_kept(app)?;
    let active = app.session.active().ok_or("no document")?;
    let (document, reverts) = (active.uid, active.reverts);
    let shared = crate::panels::character::shared_warichu(app);
    let mut fields = DialogFields::new();
    set_shared(&mut fields, KEYS[0], shared.lines.map(i64::from));
    set_shared(&mut fields, KEYS[1], shared.gap);
    set_shared(&mut fields, KEYS[2], shared.scale);
    set_shared(&mut fields, KEYS[3], shared.align.map(|a| a.id()));
    let initial = fields.clone();
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let lengths = crate::canvas::rulers::type_lengths(app);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        ParamDialog::new(KIND, tl!("Warichu Settings"), rows(lengths)).values(Bind::bound(fields))
    });
    super::host::open_held(app, dialog, move |app, result| {
        let p = params(&result.fields, &initial);
        if p.is_empty() {
            return Ok(());
        }
        let active = app
            .session
            .active()
            .filter(|active| active.uid == document)
            .ok_or_else(|| tl!("Warichu Settings can only change the document where it was opened.").to_owned())?;
        if active.reverts != reverts {
            return Err(tl!("The document was reverted. Reopen this dialog to continue.").to_owned());
        }
        crate::panels::character::run_format_at_target(app, Value::Object(p), &target).map(|_| ())
    })
    .ok_or("no window")?;
    Ok(Value::Null)
}

/// `text.setFormat` parameters: the fields that differ from the values the dialog opened with.
/// Lines is rounded to a whole number and kept within 1..6, Line Gap is in points and kept within
/// 0..100, and Scale is kept within 10..100. A mixed field is left alone. A number is compared
/// with the value the dialog opened with before it is rounded or kept within its range, so OK
/// leaves a value outside the range (Line Gap on a scaled object) as it is when it was not edited.
fn params(fields: &DialogFields, initial: &DialogFields) -> Map<String, Value> {
    let opened_with = |key: &str, v: f64| initial.number(key) == Some(v);
    let mut p = Map::new();
    if let Some(n) = fields.number(KEYS[0]).filter(|&n| !opened_with(KEYS[0], n)) {
        let n = n.round().clamp(f64::from(*WARICHU_LINES.start()), f64::from(*WARICHU_LINES.end()));
        if !opened_with(KEYS[0], n) {
            // Within 1..6 after the clamp, so the cast keeps the value.
            p.insert(KEYS[0].into(), json!(n as u8));
        }
    }
    if let Some(v) = fields.number(KEYS[1]).filter(|&v| !opened_with(KEYS[1], v)).map(|v| v.clamp(0.0, MAX_WARICHU_GAP))
        && !opened_with(KEYS[1], v)
    {
        p.insert(KEYS[1].into(), json!(v));
    }
    if let Some(n) = fields.number(KEYS[2]).filter(|&n| !opened_with(KEYS[2], n)) {
        let v = n.clamp(*WARICHU_SCALE.start(), *WARICHU_SCALE.end());
        if !opened_with(KEYS[2], v) {
            p.insert(KEYS[2].into(), json!(v));
        }
    }
    if let Some(id) = fields.text(KEYS[3]).filter(|id| WarichuAlign::from_id(id).is_some() && initial.text(KEYS[3]) != Some(*id)) {
        p.insert(KEYS[3].into(), json!(id));
    }
    p
}

/// What the tests of the held East Asian and paragraph dialogs drive: the host's open dialog, as the
/// control channel and the user's clicks reach it.
#[cfg(test)]
pub(super) mod driver {
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog};
    // PLAN: assumed paths of `DialogId` and `StackDialog`
    use craft::ui::dialog::{DialogId, StackDialog};
    use serde_json::Value;

    use crate::VectorcraftApp;

    fn ctx(app: &VectorcraftApp) -> egui::Context {
        app.ui_ctx.clone().expect("installed")
    }

    fn id(app: &VectorcraftApp) -> DialogId {
        app.dialogs().expect("window").with(|h| h.get::<HostedParamDialog>().map(|d| d.id())).expect("a hosted dialog is open")
    }

    /// Is a hosted dialog open?
    pub fn is_open(app: &VectorcraftApp) -> bool {
        app.dialogs().is_some_and(|d| d.with(|h| h.get::<HostedParamDialog>().is_some()))
    }

    /// The open dialog's values.
    pub fn fields(app: &VectorcraftApp) -> DialogFields {
        app.dialogs().expect("window").with(|h| h.get::<HostedParamDialog>().map(|d| d.fields().clone())).expect("a hosted dialog is open")
    }

    /// Sets a field as automation does.
    pub fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
        try_set(app, key, value).expect("the field takes the value");
    }

    /// Sets a field as automation does, with the dialog's refusal.
    pub fn try_set(app: &mut VectorcraftApp, key: &str, value: Value) -> Result<(), String> {
        let (ctx, id) = (ctx(app), id(app));
        app.dialogs().expect("window").with(|h| h.set_json_field(&ctx, id, key, value))
    }

    /// Steps a focused number field up once and clicks the dialog's OK button.
    pub fn step_number_and_ok(panel: &mut crate::tests::panel_harness::Panel, label: &str) {
        panel.frame();
        let field = panel.rect_role(label, craft::ui::contract::Role::SPIN_BUTTON).center();
        panel.click_at(field);
        panel.key(egui::Key::ArrowUp, egui::Modifiers::NONE);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.click("OK");
    }

    /// Runs the frame's pump.
    pub fn pump(app: &mut VectorcraftApp) {
        let ctx = ctx(app);
        crate::dialogs::host::pump(app, &ctx);
    }

    /// Presses OK: the dialog files its answer, the pump answers it and the dialog finishes.
    pub fn ok(app: &mut VectorcraftApp) {
        let (ctx, id) = (ctx(app), id(app));
        let host = app.dialogs().expect("window");
        host.with(|h| h.confirm_by_id(&ctx, id));
        pump(app);
        host.with(|h| h.confirm_by_id(&ctx, id));
    }

    /// Presses Cancel.
    pub fn cancel(app: &mut VectorcraftApp) {
        let (ctx, id) = (ctx(app), id(app));
        app.dialogs().expect("window").with(|h| h.cancel_by_id(&ctx, id));
        pump(app);
    }
}

#[cfg(test)]
mod tests {
    use super::driver;
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_engine::doc::{NodeId, NodeKind};

    /// A selected point type object with four characters.
    fn app() -> (VectorcraftApp, u64) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let id = app.run("text.create", json!({"x": 10, "y": 50, "text": "abcd"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        (app, id)
    }

    /// (warichu, Lines, Line Gap, Scale, Alignment) of each run.
    fn settings(app: &VectorcraftApp, id: u64) -> Vec<(bool, u8, f64, f64, WarichuAlign)> {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => t
                .runs
                .iter()
                .map(|r| (r.style.warichu, r.style.warichu_lines, r.style.warichu_gap, r.style.warichu_scale, r.style.warichu_align))
                .collect(),
            _ => panic!("not text"),
        }
    }

    #[test]
    fn warichu_settings_step_the_opening_number_on_ok() {
        let (mut app, id) = app();
        app.run("text.setFormat", json!({"warichuLines": 3, "warichuScale": 70})).unwrap();
        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.app().run("ui.warichuSettings", json!({})).unwrap();
        driver::step_number_and_ok(&mut panel, "Lines");
        assert_eq!(settings(&panel.app(), id), [(false, 4, 0.0, 70.0, WarichuAlign::Auto)]);
        assert!(!driver::is_open(&panel.app()));
    }

    /// Whether the Alignment button `name` shows pressed.
    fn pressed(panel: &crate::tests::panel_harness::Panel, name: &str) -> bool {
        panel.toggled(name) == Some(Mixed::Same(true))
    }

    /// Alignment is a row of buttons: the characters' alignment is the pressed one, and a click on
    /// another sets it on OK in one undo step.
    #[test]
    fn warichu_alignment_buttons_show_and_set_the_alignment() {
        let (mut app, id) = app();
        app.run("text.setFormat", json!({"warichuAlign": "justifyRight"})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.app().run("ui.warichuSettings", json!({})).unwrap();
        panel.frame();
        assert!(pressed(&panel, "Justify with last line aligned right"));
        assert!(!pressed(&panel, "Auto"));
        panel.click("Align center");
        panel.frame();
        assert!(pressed(&panel, "Align center"));
        assert_eq!(panel.count_keyed("warichuSettings.warichuAlign"), 1, "the row keeps the field's automation key");
        assert_eq!(panel.automation_key("Align center").as_deref(), Some("warichuSettings.warichuAlign.center"));
        assert!(!pressed(&panel, "Justify with last line aligned right"));
        panel.click("OK");
        assert_eq!(settings(&panel.app(), id), [(false, 2, 0.0, 50.0, WarichuAlign::Center)]);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
        assert!(!driver::is_open(&panel.app()));
    }

    /// Characters with different alignments open with no button pressed; a click sets every run,
    /// and OK without a click leaves each run's own alignment.
    #[test]
    fn warichu_alignment_buttons_press_none_for_mixed_characters() {
        let (mut app, id) = app();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuAlign", json!("left"));
        driver::ok(&mut app);
        app.session.select_tool("selection", Default::default()).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let mixed = settings(&app, id);
        assert_eq!(mixed.iter().map(|r| r.4).collect::<Vec<_>>(), [WarichuAlign::Left, WarichuAlign::Auto]);

        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.app().run("ui.warichuSettings", json!({})).unwrap();
        panel.frame();
        assert_eq!(aligns().map(|(_, label)| panel.toggled(label)), [Some(Mixed::Same(false)); 8], "no alignment is pressed");
        panel.click("OK");
        assert_eq!(settings(&panel.app(), id), mixed, "OK without a click keeps each run's alignment");

        panel.app().run("ui.warichuSettings", json!({})).unwrap();
        panel.click("Align right");
        panel.click("OK");
        assert_eq!(settings(&panel.app(), id).iter().map(|r| r.4).collect::<Vec<_>>(), [WarichuAlign::Right, WarichuAlign::Right]);
    }

    /// Automation sets Alignment by its id and is refused any other value, which leaves the field.
    #[test]
    fn warichu_alignment_refuses_an_unknown_id() {
        let (mut app, _) = app();
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(driver::try_set(&mut app, "warichuAlign", json!("diagonal")).unwrap_err().contains("warichuAlign"));
        assert!(driver::try_set(&mut app, "warichuAlign", json!(3)).is_err());
        assert_eq!(driver::fields(&app).text("warichuAlign"), Some("auto"));
        driver::set(&mut app, "warichuAlign", json!("justifyCenter"));
        assert_eq!(driver::fields(&app).text("warichuAlign"), Some("justifyCenter"));
    }

    /// `ui.warichuSettings` opens on the characters' values; OK sets the changed ones in one undo
    /// step without turning Warichu on. A value past the ends is refused as it is set (the framework's
    /// `FieldRefusal::Rejects`); OK keeps an unedited one to them (the test below). Automation sets the
    /// gap in points, as a number row takes it.
    #[test]
    fn warichu_settings_dialog_sets_lines_gap_scale_and_alignment() {
        let (mut app, id) = app();
        app.run("ui.warichuSettings", json!({})).unwrap();
        let f = driver::fields(&app);
        assert_eq!((f.number("warichuLines"), f.number("warichuGap"), f.number("warichuScale")), (Some(2.0), Some(0.0), Some(50.0)));
        assert_eq!(f.text("warichuAlign"), Some("auto"));
        driver::set(&mut app, "warichuLines", json!(3));
        driver::set(&mut app, "warichuGap", json!(36));
        assert!(driver::try_set(&mut app, "warichuScale", json!(400)).unwrap_err().contains("warichuScale"));
        assert_eq!(driver::fields(&app).number("warichuScale"), Some(50.0), "a refused value leaves the field");
        driver::set(&mut app, "warichuScale", json!(100));
        driver::set(&mut app, "warichuAlign", json!("center"));
        let undo = app.session.active().unwrap().history.undo.len();
        driver::ok(&mut app);
        assert!(!driver::is_open(&app));
        assert_eq!(settings(&app, id), [(false, 3, 36.0, 100.0, WarichuAlign::Center)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        // It opens on the values set, and OK with nothing changed adds no undo step.
        app.run("ui.warichuSettings", json!({})).unwrap();
        let f = driver::fields(&app);
        assert_eq!((f.number("warichuLines"), f.number("warichuGap"), f.number("warichuScale")), (Some(3.0), Some(36.0), Some(100.0)));
        driver::ok(&mut app);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        // With no type selected the dialog does not open.
        app.run("select.set", json!({"ids": []})).unwrap();
        assert!(app.run("ui.warichuSettings", json!({})).is_err());
        assert!(!driver::is_open(&app));
    }

    /// A value it opened with outside its range (Line Gap of 200 pt on an object scaled by 2) is
    /// left alone when OK is pressed without editing it; an edited one is kept within the range.
    #[test]
    fn warichu_settings_dialog_leaves_an_unedited_value_outside_its_range() {
        let mut initial = DialogFields::new();
        initial.set("warichuLines", 9_i64);
        initial.set("warichuGap", 200.0);
        initial.set("warichuScale", 5.0);
        let mut fields = initial.clone();
        assert_eq!(params(&fields, &initial), Map::new());
        fields.set("warichuGap", 150.0);
        assert_eq!(params(&fields, &initial).get("warichuGap"), Some(&json!(MAX_WARICHU_GAP)));
    }

    #[test]
    fn warichu_settings_refuses_confirmation_in_another_drawing() {
        use craft::ui::dialog::{HeldOk, dialog_id};

        let (mut app, source_id) = app();
        let source_before = settings(&app, source_id);
        let source_undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        let ctx = app.ui_ctx.clone().unwrap();
        let host = app.dialogs().unwrap();
        let id = dialog_id(KIND);
        assert!(!host.with(|h| h.confirm_by_id(&ctx, id)), "the edit waits for the app");

        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let target_id = app.run("text.create", json!({"x": 10, "y": 50, "text": "other"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [target_id]})).unwrap();
        let target_before = settings(&app, target_id);
        let target_undo = app.session.active().unwrap().history.undo.len();
        driver::pump(&mut app);
        assert_eq!(
            (settings(&app, target_id), app.session.active().unwrap().history.undo.len()),
            (target_before, target_undo),
            "the other drawing's text and undo history stay untouched"
        );
        assert!(matches!(host.with(|h| h.held_state(id)), Some(HeldOk::Refused(_))));
        assert_eq!(driver::fields(&app).number("warichuLines"), Some(4.0));

        app.run("document.activate", json!({"index": 0})).unwrap();
        app.run("select.set", json!({"ids": [source_id]})).unwrap();
        assert_eq!(settings(&app, source_id), source_before);
        assert!(crate::dialogs::tests::confirm(&mut app), "confirm the retained edit on its original drawing");
        assert_eq!(settings(&app, source_id), [(false, 4, 0.0, 50.0, WarichuAlign::Auto)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), source_undo + 1);
    }

    /// While the Type tool edits text, OK sets the selected characters.
    #[test]
    fn warichu_settings_dialog_sets_the_range_the_type_tool_selects() {
        let (mut app, id) = app();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuAlign", json!("justifyAll"));
        driver::ok(&mut app);
        assert_eq!(settings(&app, id), [(false, 2, 0.0, 50.0, WarichuAlign::JustifyAll), (false, 2, 0.0, 50.0, WarichuAlign::Auto)]);
    }

    #[test]
    fn warichu_approval_keeps_its_opening_text_target() {
        let (mut app, first) = app();
        let second = app.run("text.create", json!({"x": 12, "y": 100, "text": "second"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [first]})).unwrap();
        let before = settings(&app, second);
        let undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));

        app.run("select.set", json!({"ids": [second]})).unwrap();
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert_eq!(settings(&app, second), before, "the second text object keeps its formatting");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog)), Some(craft::ui::dialog::HeldOk::Refused(_))));

        app.run("select.set", json!({"ids": [first]})).unwrap();
        assert!(crate::dialogs::tests::confirm(&mut app));
        assert_eq!(settings(&app, first), [(false, 4, 0.0, 50.0, WarichuAlign::Auto)]);
        assert_eq!(settings(&app, second), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    #[test]
    fn warichu_approval_refuses_to_change_restored_text() {
        let (mut app, id) = app();
        let dir = vectorcraft_testkit::TempDir::new("warichu-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        let before = settings(&app, id);
        app.run("text.setFormat", json!({"ids": [id], "warichuLines": 3})).unwrap();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert_eq!(settings(&app, id), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("document was reverted")
        ));

        driver::cancel(&mut app);
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::ok(&mut app);
        assert_eq!(settings(&app, id)[0].1, 4);
    }
}
