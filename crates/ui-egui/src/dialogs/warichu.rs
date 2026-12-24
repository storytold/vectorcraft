//! Character panel menu › Warichu Settings… (or `ui.warichuSettings`): the Lines, Line Gap,
//! Scale, Alignment and Line Breaking Options of the characters the Character panel acts on, which
//! set how a block of warichu characters is stacked inside its line. The dialog opens on the
//! values the selected characters share (a blank field where they differ). OK runs `text.setFormat`
//! (`text.setRangeStyle` while the Type tool edits text) with the values that changed, as one undo
//! step; characters that differ keep a value left blank. It does not turn Warichu on or off.
//! With Preview on, the text shows the changed values as they are edited; Cancel, or turning Preview
//! off, puts the text back. Preview starts as Preferences › Type › Preview Warichu Settings as
//! Values Change (`warichuPreview`, off by default) sets it, and the dialog writes its Preview box
//! back to that setting when it closes.
//!
//! Fields: `warichuLines` (1..6), `warichuGap` (pt, 0..100), `warichuScale` (%, 10..100),
//! `warichuAlign`, `warichuCharsBefore` and `warichuCharsAfter` (1..10), as `text.setFormat` takes
//! them, and `preview`. Alignment is a row of icon buttons, one per alignment of the lines within
//! the Warichu block; the alignments the Paragraph panel also has use its icons. Line Breaking
//! Options holds the fewest characters a line of the block keeps before a break to its next line
//! (Characters Before Break) and after one (Characters After Break).
//!
//! Behavior reference (public documentation):
//! <https://helpx.adobe.com/illustrator/using/formatting-asian-characters.html>.

use craft::behavior::{IconId, Mixed};
use craft::ui::choice::Segmented;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use craft::ui::dialog::{DialogId, FieldRefusal};
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
// PLAN: assumed path of `UnitKind`
use craft::ui::runtime::env::UnitKind;
use serde_json::{Map, Value, json};
use vectorcraft_doc::text::{MAX_WARICHU_GAP, WARICHU_BREAK_CHARS, WARICHU_LINES, WARICHU_SCALE};
use vectorcraft_doc::{Document, NodeId, NodeKind, WarichuAlign};

use super::host::{PreviewsOn as _, preview_canvas};
use super::preview::LivePreview;
use crate::VectorcraftApp;
use crate::panels::character::FormatTarget;
// PLAN: assumed `LengthUnits` path
use craft::ui::runtime::env::LengthUnits;

/// The dialog kind of Warichu Settings.
pub const KIND: &str = "warichuSettings";

/// The `prefs.set` key of Preferences › Type › Preview Warichu Settings as Values Change, the state
/// the Preview box opens in.
const PREVIEW_PREF: &str = "warichuPreview";

/// The fields, as `text.setFormat` names them.
const KEYS: [&str; 6] = ["warichuLines", "warichuGap", "warichuScale", "warichuAlign", "warichuCharsBefore", "warichuCharsAfter"];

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
        Param::section(tl!("Line Breaking Options")),
        Param::new(KEYS[4], tl!("Characters Before Break:"), break_chars()),
        Param::new(KEYS[5], tl!("Characters After Break:"), break_chars()),
    ]
}

/// A Line Breaking Options field: a whole number of characters within [`WARICHU_BREAK_CHARS`].
fn break_chars() -> ParamKind {
    ParamKind::int(Some(i64::from(*WARICHU_BREAK_CHARS.start())), Some(i64::from(*WARICHU_BREAK_CHARS.end())), 1)
}

/// The open Warichu Settings dialog: what it acts on and the preview it runs, kept on the app between
/// frames.
pub(crate) struct Open {
    /// The dialog on the host.
    id: DialogId,
    /// The drawing it opened in, which owns the text ids and the preview ([`drawing`]).
    document: (u64, u64, u64),
    /// The preview on the canvas.
    preview: LivePreview,
    /// The text the dialog opened on.
    target: FormatTarget,
    /// The opening stories' frame IDs and, for a Type-tool range, their text ([`story_text`]).
    text: Option<Vec<StoryFrames>>,
    /// The baseline document and result of the last story comparison.
    story_comparison: Option<(Arc<Document>, bool)>,
    /// The values the dialog opened with.
    initial: DialogFields,
    /// Whether the Preview box was on at the last frame.
    previewing: bool,
    /// Whether the Preview box was on when the dialog closed, set as it closes.
    closed: Arc<Mutex<Option<bool>>>,
}

impl Open {
    /// Whether the Preview box was on when the dialog closed, else at the last frame.
    fn last_previewing(&self) -> bool {
        self.closed.lock().ok().and_then(|closed| *closed).unwrap_or(self.previewing)
    }

    /// Checks whether the story still matches, reusing the result on the same baseline.
    fn story_matches(&mut self, app: &VectorcraftApp) -> bool {
        let Some(doc) = story_document(app, &self.preview) else { return false };
        if let Some((last, matches)) = &self.story_comparison
            && Arc::ptr_eq(last, doc)
        {
            return *matches;
        }
        let matches = story_text(doc, &self.target) == self.text;
        self.story_comparison = Some((Arc::clone(doc), matches));
        matches
    }
}

/// Why OK cannot change the text: the dialog opened in another drawing, the drawing was reverted
/// since, or the text the panels act on is no longer the text it opened on.
fn refusal(app: &VectorcraftApp, open: &Open) -> Option<String> {
    let (uid, reverts, _) = open.document;
    match app.session.active() {
        Some(st) if drawing(st) == open.document && story_document(app, &open.preview).and_then(|doc| story_text(doc, &open.target)) != open.text => {
            Some(tl!("The text changed. Reopen this dialog to continue.").to_owned())
        }
        Some(st) if drawing(st) == open.document => crate::panels::character::check_format_target(app, &open.target).err(),
        Some(st) if st.uid == uid && st.reverts != reverts => Some(tl!("The document was reverted. Reopen this dialog to continue.").to_owned()),
        Some(st) if st.uid == uid => Some(tl!("Reopen Warichu Settings after Undo, Redo or a canceled edit.").to_owned()),
        _ => Some(tl!("Warichu Settings can only change the document where it was opened.").to_owned()),
    }
}

/// The document [`story_text`] reads: the one without the dialog's own preview, which can move
/// characters between threaded frames.
fn story_document<'a>(app: &'a VectorcraftApp, preview: &LivePreview) -> Option<&'a Arc<Document>> {
    let st = app.session.active()?;
    Some(match st.interaction.as_ref().filter(|_| preview.owns(app)) {
        Some(interaction) => &interaction.doc,
        None => crate::panels::character::edited_doc(st),
    })
}

/// The frames of a story in thread order, with the characters of each frame where [`story_text`] compares
/// them.
type StoryFrames = Vec<(NodeId, Option<String>)>;

/// The frames of each of the target's stories in `doc`, one list for each story, and for a range the Type
/// tool selects, the characters of each frame: the range's frame-local offsets name other characters once
/// the text or the frame it starts in changes, as typing or a resized earlier frame does. For selected
/// objects and a story selected whole, only the frames are listed: the change sets all of their text, so
/// edited characters do not matter, but a frame or another story threaded on since does. New type has no
/// stories yet.
fn story_text(doc: &Document, target: &FormatTarget) -> Option<Vec<StoryFrames>> {
    let frames_only = |story: Vec<NodeId>| -> StoryFrames { story.into_iter().map(|frame| (frame, None)).collect() };
    match target {
        FormatTarget::NewType => Some(Vec::new()),
        FormatTarget::Objects(ids, _) => {
            let mut taken = HashSet::new();
            let mut stories = Vec::new();
            for id in ids {
                if !taken.contains(id) {
                    let story = doc.story_of(*id);
                    taken.extend(story.iter().copied());
                    stories.push(frames_only(story));
                }
            }
            Some(stories)
        }
        FormatTarget::Story(frames) => Some(vec![frames_only(doc.story_of(*frames.first()?))]),
        FormatTarget::Range(id, ..) => doc
            .story_of(*id)
            .into_iter()
            .map(|frame| match &doc.node(frame)?.kind {
                NodeKind::Text(t) => Some((frame, Some(t.plain_text()))),
                _ => None,
            })
            .collect::<Option<StoryFrames>>()
            .map(|story| vec![story]),
    }
}

/// The drawing contents the text ids belong to: the document's `uid`, and how many times File ›
/// Revert and Undo, Redo or a canceled edit (`history_restores`) replaced its content, after which
/// an id can name another object.
fn drawing(st: &vectorcraft_engine::DocState) -> (u64, u64, u64) {
    (st.uid, st.reverts, st.history_restores)
}

/// Stores the state of the Preview box as Preferences › Type › Preview Warichu Settings as Values
/// Change, as Preferences writes it, when it differs.
fn remember_preview(app: &mut VectorcraftApp, on: bool) {
    if app.session.prefs.warichu_preview == on {
        return;
    }
    match app.run("prefs.set", json!({"key": PREVIEW_PREF, "value": on})) {
        Ok(_) => {
            crate::prefs_dialog::snapshot(app);
            app.prefs_changed = true;
        }
        Err(e) => app.ui.status = e,
    }
}

/// Whether the dialog `id` is open with its Preview box on, and its values.
fn shown(app: &VectorcraftApp, id: DialogId) -> Option<(bool, DialogFields)> {
    app.dialogs()?.with(|h| h.get_by_id::<HostedParamDialog>(id).map(|d| (d.is_previewing(), d.fields().clone())))
}

/// Open Warichu Settings on the characters the Character panel acts on, or for new type with no type
/// selected. Its Preview box starts as Preferences › Type › Preview Warichu Settings as Values Change sets it.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    crate::panels::character::char_style(app).ok_or("select some type first")?;
    // A dialog opened again replaces the one before: its preview goes back, and its Preview box is kept.
    if let Some(mut earlier) = app.warichu.take() {
        if let Some((on, _)) = shown(app, earlier.id) {
            earlier.previewing = on;
        }
        let previewing = earlier.last_previewing();
        earlier.preview.cancel(app);
        remember_preview(app, previewing);
    }
    let target = crate::panels::character::format_target_kept(app)?;
    let active = app.session.active().ok_or("no document")?;
    let document = drawing(active);
    let shared = crate::panels::character::shared_warichu(app);
    let mut fields = DialogFields::new();
    set_shared(&mut fields, KEYS[0], shared.lines.map(i64::from));
    set_shared(&mut fields, KEYS[1], shared.gap);
    set_shared(&mut fields, KEYS[2], shared.scale);
    set_shared(&mut fields, KEYS[3], shared.align.map(|a| a.id()));
    set_shared(&mut fields, KEYS[4], shared.chars_before.map(i64::from));
    set_shared(&mut fields, KEYS[5], shared.chars_after.map(i64::from));
    let initial = fields.clone();
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let lengths = crate::canvas::rulers::type_lengths(app);
    let canvas = preview_canvas(app);
    let previewing = app.session.prefs.warichu_preview;
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        ParamDialog::new(KIND, tl!("Warichu Settings"), rows(lengths)).previews_on(true, canvas).values(Bind::bound(fields))
    });
    let dialog = if previewing { dialog } else { dialog.preview_off() };
    let closed = Arc::new(Mutex::new(None));
    let on_close = Arc::clone(&closed);
    let dialog = dialog.on_close_values(move |_, _, on| {
        if let Ok(mut closed) = on_close.lock() {
            *closed = Some(on);
        }
    });
    let id = super::host::open_held(app, dialog, |app, result| {
        let Some(mut open) = app.warichu.take() else { return Ok(()) };
        if let Some((on, _)) = shown(app, open.id) {
            open.previewing = on;
        }
        let previewing = open.last_previewing();
        let p = params(&result.fields, &open.initial);
        if p.is_empty() {
            // Nothing to set: the preview, if any, goes back.
            open.preview.cancel(app);
            remember_preview(app, previewing);
            return Ok(());
        }
        // The preview goes back first, so the text is checked and set as it was before the preview, which can move
        // characters between threaded frames.
        std::mem::take(&mut open.preview).cancel(app);
        if let Some(why) = refusal(app, &open) {
            app.warichu = Some(open);
            return Err(why);
        }
        // Typing that isn't in the document yet is kept as its own step, and the text is checked
        // again, so the range's offsets are not applied to characters the typing moved.
        let kept = crate::panels::character::text_editing_kept(app).map(|_| ());
        if let Some(why) = kept.err().or_else(|| refusal(app, &open)) {
            app.warichu = Some(open);
            return Err(why);
        }
        let (cmd, p) = crate::panels::character::format_command(&open.target, Value::Object(p));
        match LivePreview::default().commit(app, cmd, p) {
            Ok(_) => {
                remember_preview(app, previewing);
                Ok(())
            }
            Err(e) => {
                // The dialog stays open on the refusal, and previews again.
                app.warichu = Some(open);
                Err(e)
            }
        }
    })
    .ok_or("no window")?;
    let preview = LivePreview::default();
    let text = story_document(app, &preview).and_then(|doc| story_text(doc, &target));
    app.warichu = Some(Open { id, document, preview, target, text, story_comparison: None, initial, previewing, closed });
    Ok(Value::Null)
}

/// Runs once per frame: previews the changed values on the text the dialog opened on while Preview
/// is on, whatever is selected since, and rolls the preview back when Preview goes off, nothing
/// differs from the opening values, a story's frame list or a Type-tool range's story text
/// changes, or the dialog goes away without OK.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(mut open) = app.warichu.take() else { return };
    let Some((previewing, fields)) = shown(app, open.id) else {
        // Cancel: the host lock is released, so the rollback can run.
        let previewing = open.last_previewing();
        open.preview.cancel(app);
        remember_preview(app, previewing);
        return;
    };
    open.previewing = previewing;
    // A document switch, revert or history restore ends the opening preview: an interaction it still owns (one a
    // canceled undo group moved onto the restored drawing) is canceled, and any other edit is left alone.
    if app.session.active().is_none_or(|st| drawing(st) != open.document) {
        std::mem::take(&mut open.preview).cancel(app);
        app.warichu = Some(open);
        return;
    }
    let p = params(&fields, &open.initial);
    let wants_preview = previewing && !p.is_empty();
    // Typing in progress is kept as its own step before the story is checked, as the preview would keep it
    // before it runs; a failure is shown on the status line and nothing previews this frame. Typing that took the
    // preview off is one step, which the preview waits for.
    if wants_preview
        && !app.session.dialog_preview_suspended()
        && app.session.tool_options().get("typing").and_then(Value::as_bool) == Some(true)
        && crate::panels::character::text_editing_kept(app).is_err()
    {
        app.warichu = Some(open);
        return;
    }
    let on = wants_preview && open.story_matches(app);
    let (cmd, p) = crate::panels::character::format_command(&open.target, Value::Object(p));
    // A refused preview is reported on the status line.
    let _ = open.preview.run(app, on, tl!("Warichu Settings"), cmd, &p);
    // Commands from outside the dialog run as undo steps of their own while the preview shows.
    open.preview.keep_outside_edits(app);
    app.warichu = Some(open);
}

/// `text.setFormat` parameters: the fields that differ from the values the dialog opened with.
/// Lines is rounded to a whole number and kept within 1..6, the Line Breaking Options are rounded
/// and kept within 1..10, Line Gap is in points and kept within 0..100, and Scale is kept within
/// 10..100. A mixed field is left alone. A number is compared
/// with the value the dialog opened with before it is rounded or kept within its range, so OK
/// leaves a value outside the range (Line Gap on a scaled object) as it is when it was not edited.
fn params(fields: &DialogFields, initial: &DialogFields) -> Map<String, Value> {
    let opened_with = |key: &str, v: f64| initial.number(key) == Some(v);
    let mut p = Map::new();
    for (key, range) in [(KEYS[0], WARICHU_LINES), (KEYS[4], WARICHU_BREAK_CHARS), (KEYS[5], WARICHU_BREAK_CHARS)] {
        if let Some(n) = fields.number(key).filter(|&n| !opened_with(key, n)) {
            let n = n.round().clamp(f64::from(*range.start()), f64::from(*range.end()));
            if !opened_with(key, n) {
                // Within the range's u8 bounds after the clamp, so the cast keeps the value.
                p.insert(key.into(), json!(n as u8));
            }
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

    /// Whether the open dialog's Preview box is on.
    pub fn previewing(app: &VectorcraftApp) -> bool {
        app.dialogs().expect("window").with(|h| h.get::<HostedParamDialog>().map(|d| d.is_previewing())).expect("a hosted dialog is open")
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
    }

    /// With no type selected the dialog sets new type: its preview goes back with Cancel, OK keeps the
    /// changed value without an undo step, and the type on the artboard stays as it was.
    #[test]
    fn warichu_settings_set_new_type_with_no_type_selected() {
        let (mut app, id) = app();
        app.session.prefs.warichu_preview = true;
        app.run("select.set", json!({"ids": []})).unwrap();
        let before = settings(&app, id);
        let undo = app.session.active().unwrap().history.undo.len();
        let lines = |app: &VectorcraftApp| crate::panels::character::char_style(app).unwrap().warichu_lines;
        let ctx = app.ui_ctx.clone().unwrap();
        for ok in [false, true] {
            app.run("ui.warichuSettings", json!({})).unwrap();
            assert_eq!(driver::fields(&app).number("warichuLines"), Some(2.0));
            driver::set(&mut app, "warichuLines", json!(3));
            pump(&mut app, &ctx);
            assert_eq!(lines(&app), 3, "the preview");
            if ok {
                driver::ok(&mut app);
            } else {
                driver::cancel(&mut app);
                pump(&mut app, &ctx);
                assert_eq!(lines(&app), 2, "Cancel puts the setting back");
            }
            assert!(!driver::is_open(&app));
        }
        assert_eq!(lines(&app), 3);
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert_eq!(settings(&app, id), before);
    }

    /// (Characters Before Break, Characters After Break) of each run.
    fn breaks(app: &VectorcraftApp, id: u64) -> Vec<(u8, u8)> {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => t.runs.iter().map(|r| (r.style.warichu_chars_before, r.style.warichu_chars_after)).collect(),
            _ => panic!("not text"),
        }
    }

    /// Line Breaking Options: the dialog opens on the characters' values, OK sets the changed one in
    /// one undo step and leaves the other, characters that differ open with a blank field that OK
    /// leaves alone, and a value outside 1..10 is refused as it is set.
    #[test]
    fn warichu_settings_dialog_sets_the_line_breaking_options() {
        let (mut app, id) = app();
        app.run("ui.warichuSettings", json!({})).unwrap();
        let f = driver::fields(&app);
        assert_eq!((f.number("warichuCharsBefore"), f.number("warichuCharsAfter")), (Some(1.0), Some(1.0)));
        assert!(driver::try_set(&mut app, "warichuCharsAfter", json!(11)).unwrap_err().contains("warichuCharsAfter"));
        assert!(driver::try_set(&mut app, "warichuCharsBefore", json!(0)).unwrap_err().contains("warichuCharsBefore"));
        driver::set(&mut app, "warichuCharsBefore", json!(3));
        let undo = app.session.active().unwrap().history.undo.len();
        driver::ok(&mut app);
        assert_eq!(breaks(&app, id), [(3, 1)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);

        // Characters that differ: a blank field, which OK leaves alone while the other is set.
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuCharsBefore", json!(5));
        driver::ok(&mut app);
        app.session.select_tool("selection", Default::default()).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(breaks(&app, id), [(5, 1), (3, 1)]);
        app.run("ui.warichuSettings", json!({})).unwrap();
        let f = driver::fields(&app);
        assert_eq!((f.number("warichuCharsBefore"), f.number("warichuCharsAfter")), (None, Some(1.0)));
        driver::set(&mut app, "warichuCharsAfter", json!(2));
        driver::ok(&mut app);
        assert_eq!(breaks(&app, id), [(5, 2), (3, 2)]);
    }

    /// The Line Breaking Options fields step like Lines: a click and the Up Arrow key on the field,
    /// then OK, set the next whole number.
    #[test]
    fn warichu_line_breaking_options_step_on_ok() {
        let (app, id) = app();
        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.app().run("ui.warichuSettings", json!({})).unwrap();
        driver::step_number_and_ok(&mut panel, "Characters After Break");
        assert_eq!(breaks(&panel.app(), id), [(1, 2)]);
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

    /// Preview starts off: an edited value waits for OK, and the text keeps its settings meanwhile.
    #[test]
    fn warichu_preview_is_off_by_default() {
        let (mut app, id) = app();
        assert!(!app.session.prefs.warichu_preview, "off by default");
        let before = settings(&app, id);
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(!driver::previewing(&app));
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert!(!app.session.in_interaction(), "nothing previews");
        assert_eq!(settings(&app, id), before);
        driver::cancel(&mut app);
        assert_eq!(settings(&app, id), before);
        assert!(!app.session.prefs.warichu_preview);
    }

    /// With the preference on, the dialog opens previewing: the text shows each change, turning Preview
    /// off puts it back, and Cancel leaves the text and the undo history as they were.
    #[test]
    fn warichu_preview_shows_changes_and_cancel_restores() {
        let (mut app, id) = app();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        let (before, undo) = (settings(&app, id), app.session.active().unwrap().history.undo.len());
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(driver::previewing(&app));
        driver::pump(&mut app);
        assert!(!app.session.in_interaction(), "nothing changed, so nothing previews");
        driver::set(&mut app, "warichuLines", json!(4));
        driver::set(&mut app, "warichuAlign", json!("right"));
        driver::pump(&mut app);
        assert!(app.session.in_interaction(), "the preview runs");
        assert_eq!(settings(&app, id), [(false, 4, 0.0, 50.0, WarichuAlign::Right)]);
        driver::set(&mut app, "preview", json!(false));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id), before, "Preview off puts the text back");
        driver::set(&mut app, "preview", json!(true));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id), [(false, 4, 0.0, 50.0, WarichuAlign::Right)]);
        // Values edited back to the opening ones put the text back and end the preview.
        driver::set(&mut app, "warichuLines", json!(2));
        driver::set(&mut app, "warichuAlign", json!("auto"));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id), before, "the opening values put the text back");
        assert!(!app.session.in_interaction(), "nothing previews");
        driver::set(&mut app, "warichuLines", json!(4));
        driver::set(&mut app, "warichuAlign", json!("right"));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id), [(false, 4, 0.0, 50.0, WarichuAlign::Right)]);
        driver::cancel(&mut app);
        assert!(!driver::is_open(&app));
        assert!(!app.session.in_interaction());
        assert_eq!(settings(&app, id), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    }

    /// OK keeps what the preview shows as one undo step, on the range the Type tool selects.
    #[test]
    fn warichu_preview_ok_keeps_the_previewed_range_as_one_step() {
        let (mut app, id) = app();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
        let undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuScale", json!(80));
        driver::pump(&mut app);
        let previewed = settings(&app, id);
        assert_eq!(previewed, [(false, 2, 0.0, 80.0, WarichuAlign::Auto), (false, 2, 0.0, 50.0, WarichuAlign::Auto)]);
        driver::ok(&mut app);
        assert!(!driver::is_open(&app));
        assert!(!app.session.in_interaction());
        assert_eq!(settings(&app, id), previewed);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    /// The preview stays on the text the dialog opened on: other type selected meanwhile is left
    /// alone, OK is refused until the selection is restored, and then keeps the change as one undo step.
    #[test]
    fn warichu_preview_stays_on_its_opening_text() {
        let (mut app, first) = app();
        let second = app.run("text.create", json!({"x": 12, "y": 100, "text": "second"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [first]})).unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        let second_before = settings(&app, second);
        let undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(5));
        driver::pump(&mut app);
        assert_eq!(settings(&app, first)[0].1, 5);

        app.run("select.set", json!({"ids": [second]})).unwrap();
        driver::set(&mut app, "warichuLines", json!(6));
        driver::pump(&mut app);
        assert_eq!((settings(&app, first)[0].1, settings(&app, second)), (6, second_before.clone()), "the opening text shows the change");
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog)), Some(craft::ui::dialog::HeldOk::Refused(_))));
        assert_eq!(settings(&app, second), second_before);
        assert_eq!(app.session.active().unwrap().selection.objects, [NodeId(second)], "the later selection is kept");

        app.run("select.set", json!({"ids": [first]})).unwrap();
        driver::pump(&mut app);
        assert!(crate::dialogs::tests::confirm(&mut app));
        assert!(!driver::is_open(&app));
        assert_eq!(settings(&app, first)[0].1, 6);
        assert_eq!(settings(&app, second), second_before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    /// Undo while the preview shows ends it: the drawing does not keep the previewed value, and OK is
    /// then refused, since a restored drawing can give the text's id to another object.
    #[test]
    fn warichu_preview_ends_on_undo() {
        let (mut app, id) = app();
        app.run("text.setFormat", json!({"warichuScale": 70})).unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id)[0].1, 4);
        app.run("edit.undo", json!({})).unwrap();
        driver::pump(&mut app);
        let undone = settings(&app, id);
        assert_eq!(undone[0].1, 2, "the previewed Lines is not kept");
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("after Undo")
        ));
        assert_eq!(settings(&app, id), undone);
        driver::cancel(&mut app);
        assert_eq!(settings(&app, id), undone);
    }

    /// A canceled undo group restores the drawing while the preview shows: the preview's interaction ends,
    /// so Cancel leaves no edit open and the text as the group found it.
    #[test]
    fn warichu_preview_ends_when_an_undo_group_is_canceled() {
        let (mut app, id) = app();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("edit.undoGroup.begin", json!({})).unwrap();
        app.run("text.setFormat", json!({"warichuScale": 70})).unwrap();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id)[0].1, 4, "the preview shows");
        app.run("edit.undoGroup.end", json!({"cancel": true})).unwrap();
        driver::pump(&mut app);
        driver::cancel(&mut app);
        assert!(!driver::is_open(&app));
        assert!(!app.session.in_interaction(), "no edit is left open");
        assert_eq!(settings(&app, id), [(false, 2, 0.0, 50.0, WarichuAlign::Auto)]);
    }

    /// A previewed Line Gap that pushes the selected warichu characters into the next threaded frame
    /// does not count as a change of selection: OK sets them.
    #[test]
    fn warichu_preview_ok_sets_characters_the_preview_moved_to_the_next_frame() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": "one two three four five six", "size": 12, "area": {"width": 200, "height": 40}});
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.thread.add", json!({"from": a, "rect": [300, 10, 200, 200]})).unwrap()["id"].as_u64().unwrap();
        app.run("text.setFormat", json!({"ids": [a], "warichu": true})).unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        let len = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => vectorcraft_text::edit::runs_len(&t.runs),
            _ => panic!("not text"),
        };
        let end = len(&app, a);
        assert!(end > 4, "the first frame holds text");
        app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": end - 4, "caret": end}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuGap", json!(100));
        driver::pump(&mut app);
        assert!(len(&app, a) < end, "the preview moves characters into the next frame");
        driver::pump(&mut app);
        assert!(len(&app, a) < end, "the characters the preview moved do not stop it");
        driver::ok(&mut app);
        assert!(!driver::is_open(&app), "OK is not refused");
        let gapped: String = [a, b]
            .iter()
            .flat_map(|&id| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
                NodeKind::Text(t) => t.runs.iter().filter(|r| r.style.warichu_gap == 100.0).map(|r| r.text.clone()).collect::<Vec<_>>(),
                _ => panic!("not text"),
            })
            .collect();
        assert_eq!(gapped.len(), 4, "only the four selected characters take the Line Gap: {gapped:?}");
    }

    /// Text typed into the story while the dialog is open moves the Type tool's range onto other
    /// characters: the preview goes back, the typed text stays, and OK is refused.
    #[test]
    fn warichu_preview_stops_when_the_ranges_text_changes() {
        let (mut app, id) = app();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id).iter().map(|r| r.1).collect::<Vec<_>>(), [2, 4]);
        app.run("text.editRange", json!({"id": id, "start": 0, "end": 0, "insert": "x"})).unwrap();
        driver::pump(&mut app);
        let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not text") };
        assert_eq!(t.plain_text(), "xabcd", "the typed text stays");
        assert_eq!(settings(&app, id).iter().map(|r| r.1).collect::<Vec<_>>(), [2], "the preview goes back");
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("text changed")
        ));
        assert_eq!(settings(&app, id).iter().map(|r| r.1).collect::<Vec<_>>(), [2]);
    }

    /// Typing while the dialog is open whose edit is not in the document yet is kept as its own step on
    /// OK, and OK is then refused instead of setting the range's offsets on the characters the typing
    /// moved there.
    #[test]
    fn warichu_ok_refuses_a_range_changed_by_typing() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "realTimeDrawing", "value": false})).unwrap();
        let id = app.run("text.create", json!({"x": 100, "y": 100, "text": "Hello", "size": 20})).unwrap()["id"].as_u64().unwrap();
        let view = Default::default();
        app.session.select_tool("type", view).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 3}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));

        app.session.set_tool_option("select", &json!({"start": 0, "end": 0}));
        app.session.tool_text("Say ", view).unwrap();
        app.session.set_tool_option("select", &json!({"start": 1, "end": 3}));
        crate::tests::synthetic::unapply_typing(&mut app);
        assert_eq!(app.session.active().unwrap().doc.story_text(NodeId(id)), "Hello");
        crate::panels::character::check_format_target(&app, &FormatTarget::Range(NodeId(id), 1, 3)).unwrap();

        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("text changed")
        ));
        assert_eq!(app.session.active().unwrap().doc.story_text(NodeId(id)), "Say Hello", "the typing is kept");
        let lines: Vec<u8> = settings(&app, id).iter().map(|r| r.1).collect();
        assert!(!lines.is_empty() && lines.iter().all(|&n| n == 2), "no characters take the Lines: {lines:?}");
    }

    /// Preview keeps the typing before checking whether the opening range still matches.
    #[test]
    fn warichu_preview_refuses_a_range_changed_by_typing() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "realTimeDrawing", "value": false})).unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        let id = app.run("text.create", json!({"x": 100, "y": 100, "text": "Hello", "size": 20})).unwrap()["id"].as_u64().unwrap();
        let view = Default::default();
        app.session.select_tool("type", view).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 3}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));

        app.session.set_tool_option("select", &json!({"start": 0, "end": 0}));
        app.session.tool_text("Say ", view).unwrap();
        app.session.set_tool_option("select", &json!({"start": 1, "end": 3}));
        assert!(app.session.in_interaction(), "the typing is in progress");

        driver::pump(&mut app);
        let lines: Vec<u8> = settings(&app, id).iter().map(|r| r.1).collect();
        assert!(!lines.is_empty() && lines.iter().all(|&n| n != 4), "no characters take the Lines on the first pump: {lines:?}");
        assert_eq!(app.session.active().unwrap().doc.story_text(NodeId(id)), "Say Hello", "the typing is kept");
        assert!(!app.session.in_interaction(), "the typing is committed");
    }

    /// An earlier threaded frame resized while the dialog is open moves the characters of the frame the
    /// Type tool's range is in, though the story's characters stay the same: the preview goes back, the
    /// resize stays, and OK is refused.
    #[test]
    fn warichu_preview_stops_when_an_earlier_frame_reflows_the_range() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": "one two three four five six seven eight", "size": 12, "area": {"width": 60, "height": 40}});
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.thread.add", json!({"from": a, "rect": [400, 10, 400, 200]})).unwrap()["id"].as_u64().unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("select.set", json!({"ids": [b]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        let plain = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => t.plain_text(),
            _ => panic!("not text"),
        };
        let opened_b = plain(&app, b);
        assert!(opened_b.len() > 4, "the second frame holds text");
        app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 4}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert!(settings(&app, b).iter().any(|r| r.1 == 4), "the preview shows");

        app.run("text.areaOptions", json!({"ids": [a], "height": 56})).unwrap();
        driver::pump(&mut app);
        assert_ne!(plain(&app, b), opened_b, "the resize moves characters out of the second frame");
        assert!(plain(&app, b).len() >= 4, "the range's offsets still fit the second frame");
        let lines: Vec<u8> = [a, b].iter().flat_map(|&id| settings(&app, id)).map(|r| r.1).collect();
        assert!(!lines.is_empty() && lines.iter().all(|&n| n == 2), "the preview goes back: {lines:?}");
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("text changed")
        ));
        driver::cancel(&mut app);
        let resized = app.run("text.areaOptions", json!({"ids": [a]})).unwrap();
        assert_eq!(resized["height"].as_f64(), Some(56.0), "the resize stays: {resized}");
    }

    /// A frame added to the selected story stops the preview and stays threaded after Cancel.
    #[test]
    fn warichu_preview_stops_when_the_story_gains_a_frame() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
        let area = json!({
            "x": 10, "y": 10, "text": "one two three four five six seven eight ".repeat(12),
            "size": 12, "area": {"width": 100, "height": 50}
        });
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.thread.add", json!({"from": a, "rect": [160, 10, 100, 50]})).unwrap()["id"].as_u64().unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
        app.session.set_tool_option("selectAll", &json!({"story": [a, b]}));
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert_eq!(app.warichu.as_ref().unwrap().target, FormatTarget::Story(vec![NodeId(a), NodeId(b)]));
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert!(settings(&app, b).iter().any(|r| r.1 == 4), "the preview shows");

        let c = app.run("text.thread.add", json!({"from": b, "rect": [310, 10, 500, 200]})).unwrap()["id"].as_u64().unwrap();
        driver::pump(&mut app);
        let lines: Vec<_> = settings(&app, c).into_iter().map(|r| r.1).collect();
        assert!(!lines.is_empty() && lines.iter().all(|&n| n == 2), "the new frame keeps Lines 2: {lines:?}");
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("text changed")
        ));
        driver::cancel(&mut app);
        let doc = &app.session.active().unwrap().doc;
        assert_eq!(doc.story_of(NodeId(a)), [NodeId(a), NodeId(b), NodeId(c)]);
    }

    /// With the Selection tool, a frame threaded onto the selected story stops the preview on every frame,
    /// though no characters need to move into the new one, and OK is refused.
    #[test]
    fn warichu_preview_stops_when_a_selected_objects_story_gains_a_frame() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": "one two three", "size": 12, "area": {"width": 200, "height": 50}});
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.thread.add", json!({"from": a, "rect": [250, 10, 200, 50]})).unwrap()["id"].as_u64().unwrap();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert_eq!(app.warichu.as_ref().unwrap().target, FormatTarget::Objects(vec![NodeId(a), NodeId(b)], None));
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        assert!(settings(&app, a).iter().any(|r| r.1 == 4), "the preview shows");

        let c = app.run("text.thread.add", json!({"from": b, "rect": [500, 10, 200, 50]})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        driver::pump(&mut app);
        let lines: Vec<u8> = settings(&app, a).iter().map(|r| r.1).collect();
        assert!(!lines.is_empty() && lines.iter().all(|&n| n == 2), "the preview goes back: {lines:?}");
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("text changed")
        ));
        driver::cancel(&mut app);
        assert_eq!(app.session.active().unwrap().doc.story_of(NodeId(a)), [NodeId(a), NodeId(b), NodeId(c)]);
    }

    /// Two selected objects threaded into one story stop the preview, and OK is refused, whichever of them
    /// comes first in the thread.
    #[test]
    fn warichu_preview_stops_when_two_selected_objects_are_threaded_together() {
        for second_first in [false, true] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
            let mut area = |x: i32, text: &str| {
                let p = json!({"x": x, "y": 10, "text": text, "size": 12, "area": {"width": 200, "height": 50}});
                app.run("text.create", p).unwrap()["id"].as_u64().unwrap()
            };
            let (a, b) = (area(10, "one"), area(250, "two"));
            app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
            app.run("select.set", json!({"ids": [a, b]})).unwrap();
            app.run("ui.warichuSettings", json!({})).unwrap();
            assert_eq!(app.warichu.as_ref().unwrap().target, FormatTarget::Objects(vec![NodeId(a), NodeId(b)], None));
            driver::set(&mut app, "warichuLines", json!(4));
            driver::pump(&mut app);
            assert!(settings(&app, a).iter().any(|r| r.1 == 4), "the preview shows");

            let order = if second_first { [b, a] } else { [a, b] };
            app.run("text.thread.setNeighbor", json!({"id": order[0], "side": "next", "neighbor": order[1]})).unwrap();
            assert_eq!(app.session.active().unwrap().doc.story_of(NodeId(a)), order.map(NodeId));
            driver::pump(&mut app);
            let lines: Vec<u8> = [a, b].iter().flat_map(|&id| settings(&app, id)).map(|r| r.1).collect();
            assert!(!lines.is_empty() && lines.iter().all(|&n| n == 2), "the preview goes back with {order:?}: {lines:?}");
            let dialog = craft::ui::dialog::dialog_id(KIND);
            crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
            assert!(matches!(
                app.dialogs().unwrap().with(|h| h.held_state(dialog)),
                Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("text changed")
            ));
        }
    }

    /// A selected type object's characters can change while the dialog is open: the change sets all of its
    /// text, so the preview goes on with the inserted characters and OK keeps it on all of them.
    #[test]
    fn warichu_preview_goes_on_when_a_selected_objects_characters_change() {
        let (mut app, id) = app();
        app.run("prefs.set", json!({"key": "warichuPreview", "value": true})).unwrap();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "warichuLines", json!(4));
        driver::pump(&mut app);
        app.run("text.editRange", json!({"id": id, "start": 0, "end": 0, "insert": "x"})).unwrap();
        driver::pump(&mut app);
        assert_eq!(settings(&app, id).iter().map(|r| r.1).collect::<Vec<_>>(), [4], "the preview goes on");
        driver::ok(&mut app);
        assert!(!driver::is_open(&app), "OK is not refused");
        assert_eq!(app.session.active().unwrap().doc.story_text(NodeId(id)), "xabcd");
        assert_eq!(settings(&app, id).iter().map(|r| r.1).collect::<Vec<_>>(), [4]);
    }

    /// Opening Warichu Settings again while it is open keeps the Preview box of the dialog it replaces.
    #[test]
    fn warichu_preview_box_is_kept_when_the_dialog_is_opened_again() {
        let (mut app, id) = app();
        let before = settings(&app, id);
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "preview", json!(true));
        driver::set(&mut app, "warichuLines", json!(3));
        driver::pump(&mut app);
        assert_eq!(settings(&app, id)[0].1, 3);
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(app.session.prefs.warichu_preview);
        assert!(driver::previewing(&app));
        assert_eq!(settings(&app, id), before, "the replaced dialog's preview goes back");
    }

    /// The Preview box is written back to the preference when the dialog closes, by OK or Cancel, and
    /// the next dialog opens with it.
    #[test]
    fn warichu_preview_box_is_remembered() {
        let (mut app, _) = app();
        app.run("ui.warichuSettings", json!({})).unwrap();
        driver::set(&mut app, "preview", json!(true));
        driver::pump(&mut app);
        assert!(!app.session.prefs.warichu_preview, "written when the dialog closes");
        driver::ok(&mut app);
        assert!(app.session.prefs.warichu_preview);
        assert!(app.take_prefs_changed(), "the host is asked to save the preferences");

        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(driver::previewing(&app));
        driver::set(&mut app, "preview", json!(false));
        driver::cancel(&mut app);
        assert!(!app.session.prefs.warichu_preview);
        app.run("ui.warichuSettings", json!({})).unwrap();
        assert!(!driver::previewing(&app));
    }
}
