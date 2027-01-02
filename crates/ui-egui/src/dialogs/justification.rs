//! Paragraph panel menu › Justification… (or `ui.justification`): Word Spacing, Letter Spacing and
//! Glyph Scaling (each Minimum, Desired and Maximum, in percent), Auto Leading and Single Word
//! Justification of the paragraphs the Paragraph panel acts on. The dialog opens on the values the
//! Paragraph panel shows (blank fields where paragraphs in scope differ) and previews them on the
//! canvas once Preview is on. OK runs `text.setFormat` with the values that changed, as one undo
//! step; paragraphs that differ keep the values left alone. OK is disabled while a row's Minimum
//! exceeds its Desired value or Desired its Maximum.
//!
//! Fields: `wordMin`, `wordDesired`, `wordMax` (0..1000), `letterMin`, `letterDesired`,
//! `letterMax` (-100..500), `glyphMin`, `glyphDesired`, `glyphMax` (50..200), `autoLeading`
//! (0..500), `singleWord` (`fullJustify`, `alignLeft`, `alignCenter`, `alignRight`) and `preview`.
//! The dialog acts on the type and range it opened on; with the Selection tool, every frame of each
//! story selected when it opened, locked and hidden frames included; after Select All in threaded
//! text, the story of the edited frame as the document holds it at OK.
//!
//! Behaviour reference (public documentation):
//! <https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/adjust-word-and-letterspacing-in-justified-text.html>.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind};
// PLAN: assumed paths of `UnitKind` and `DialogId`
use craft::ui::dialog::DialogId;
use craft::ui::runtime::env::UnitKind;
use serde_json::{Map, Value, json};
use vectorcraft_doc::{JustificationOptions, SingleWordJustify};
use vectorcraft_engine::cmd::type_selection::TYPE_SELECTION;

use super::host::{PreviewsOn as _, preview_canvas};
use super::preview::LivePreview;
use super::warichu::set_shared;
use crate::VectorcraftApp;

/// The dialog kind of Justification.
pub const KIND: &str = "justification";
const CMD: &str = "text.setFormat";

/// The open Justification dialog: what it acts on and the preview it runs, kept on the app between
/// frames.
pub(crate) struct Open {
    /// The dialog on the host.
    pub id: DialogId,
    /// The drawing that owns the text IDs and the preview.
    document: (u64, u64),
    /// The preview on the canvas.
    pub preview: LivePreview,
    /// The `ids`, `start` and `end` the dialog's `text.setFormat` acts on.
    targets: Value,
    /// The frame the Type tool edits when the dialog opened after Select All in threaded text: the
    /// dialog then acts on that frame's story as the document holds it.
    story: Option<u64>,
    /// The values the dialog opened with.
    initial: DialogFields,
}

impl Open {
    fn in_opening_document(&self, app: &VectorcraftApp) -> bool {
        app.session.active().is_some_and(|st| (st.uid, st.reverts) == self.document)
    }
}

/// The three spacing rows: (`text.setFormat` key, field prefix, range).
const ROWS: [(&str, &str, (f64, f64)); 3] = [
    ("wordSpacing", "word", JustificationOptions::WORD_SPACING),
    ("letterSpacing", "letter", JustificationOptions::LETTER_SPACING),
    ("glyphScaling", "glyph", JustificationOptions::GLYPH_SCALING),
];
/// The columns of a row: (field suffix, `text.setFormat` key).
const COLUMNS: [(&str, &str); 3] = [("Min", "min"), ("Desired", "desired"), ("Max", "max")];

/// Single Word Justification's choices: (`text.setFormat` value, label).
fn single_word_choices() -> [(&'static str, &'static str); 4] {
    [("fullJustify", tl!("Full Justify")), ("alignLeft", tl!("Align left")), ("alignCenter", tl!("Align center")), ("alignRight", tl!("Align right"))]
}

fn single_word_name(s: SingleWordJustify) -> &'static str {
    match s {
        SingleWordJustify::FullJustify => "fullJustify",
        SingleWordJustify::AlignLeft => "alignLeft",
        SingleWordJustify::AlignCenter => "alignCenter",
        SingleWordJustify::AlignRight => "alignRight",
    }
}

/// Why OK can't apply the dialog: a row whose values are out of order.
fn problem(fields: &DialogFields) -> Option<&'static str> {
    let out_of_order = ROWS.iter().any(|(_, prefix, _)| {
        let [min, desired, max] = COLUMNS.map(|(suffix, _)| fields.number(&format!("{prefix}{suffix}")));
        match (min, desired, max) {
            (Some(min), Some(desired), Some(max)) => !(min <= desired && desired <= max),
            _ => false,
        }
    });
    out_of_order.then(|| tl!("Minimum must not exceed Desired, nor Desired Maximum."))
}

/// The dialog over its values: three titled groups of Minimum, Desired and Maximum, Auto Leading and
/// Single Word Justification. Preview starts off ([`HostedParamDialog::preview_off`]) and shows on `canvas`.
fn form(fields: &mut DialogFields, canvas: Option<egui::Id>) -> ParamDialog<'_> {
    let titles = [tl!("Word Spacing"), tl!("Letter Spacing"), tl!("Glyph Scaling")];
    let columns = [tl!("Minimum"), tl!("Desired"), tl!("Maximum")];
    let mut rows = Vec::new();
    for ((_, prefix, (lo, hi)), title) in ROWS.iter().zip(titles) {
        rows.push(Param::section(title));
        for ((suffix, _), label) in COLUMNS.iter().zip(columns) {
            rows.push(Param::number(format!("{prefix}{suffix}"), label, 100.0, 1.0, 0).bounds(Some(*lo), Some(*hi)).unit(UnitKind::Percent));
        }
    }
    let (lo, hi) = JustificationOptions::AUTO_LEADING;
    rows.push(Param::number("autoLeading", tl!("Auto Leading:"), 120.0, 1.0, 0).bounds(Some(lo), Some(hi)).unit(UnitKind::Percent));
    let options = single_word_choices().into_iter().map(|(id, label)| (id.to_owned(), label.into())).collect();
    rows.push(Param::new("singleWord", tl!("Single Word Justification:"), ParamKind::choice(options, Some("fullJustify".to_owned()))));
    let reason = problem(fields);
    let dialog = ParamDialog::new(KIND, tl!("Justification"), rows).previews_on(true, canvas).values(Bind::bound(fields));
    match reason {
        Some(why) => dialog.ok_enabled(false).ok_reason(why.into()),
        None => dialog,
    }
}

/// Open Justification on the paragraph attributes the Paragraph panel shows.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    crate::panels::character::text_style(app).ok_or("select some type first")?;
    let active = app.session.active().ok_or("no document open")?;
    let document = (active.uid, active.reverts);
    // While typing, the dialog acts on the paragraphs of the text being edited.
    let mut targets = json!({});
    let mut story = None;
    if let Some((id, a, b)) = crate::panels::character::text_editing_kept(app)? {
        targets = json!({"ids": [id.0], "start": a, "end": b, TYPE_SELECTION: true});
        // After Select All in threaded text: every paragraph of every frame ([`params`]).
        story = crate::panels::character::text_story(app).map(|_| id.0);
    } else {
        // With the Selection tool: every frame of each selected story.
        crate::panels::character::target_selected_stories(app, &mut targets);
    }
    let mut fields = DialogFields::new();
    for (_, prefix, _) in ROWS {
        for (i, (suffix, _)) in COLUMNS.iter().enumerate() {
            let shared = crate::panels::paragraph::shared_justification_f64(app, |j| match prefix {
                "word" => j.word_spacing[i],
                "letter" => j.letter_spacing[i],
                _ => j.glyph_scaling[i],
            });
            set_shared(&mut fields, &format!("{prefix}{suffix}"), shared);
        }
    }
    set_shared(&mut fields, "autoLeading", crate::panels::paragraph::shared_justification_f64(app, |j| j.auto_leading));
    set_shared(&mut fields, "singleWord", crate::panels::paragraph::shared_single_word_justify(app).map(single_word_name));
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let canvas = preview_canvas(app);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields.clone(), move |fields| form(fields, canvas)).preview_off();
    let id = super::host::open_held(app, dialog, |app, result| {
        let Some(open) = app.justification.take() else { return Ok(()) };
        if !open.in_opening_document(app) {
            let message = if app.session.active().is_some_and(|st| st.uid == open.document.0) {
                tl_later!("The document was reverted. Reopen this dialog to continue.")
            } else {
                tl_later!("This dialog was opened in a different document.")
            };
            app.justification = Some(open);
            return Err(message.to_owned());
        }
        let p = params(app, &result.fields, &open);
        if !changes(&p) {
            // Nothing to apply: end the preview as production's OK did.
            open.preview.cancel(app);
            return Ok(());
        }
        let Open { id, document, preview, targets, story, initial } = open;
        preview.commit(app, CMD, Value::Object(p)).map(|_| ()).inspect_err(|_| {
            // The dialog stays open on the refusal, with a preview of its own again.
            app.justification = Some(Open { id, document, preview: LivePreview::default(), targets, story, initial });
        })
    })
    .ok_or("no window")?;
    app.justification = Some(Open { id, document, preview: LivePreview::default(), targets, story, initial: fields });
    Ok(Value::Null)
}

/// `text.setFormat` parameters: the fields that differ from the values the dialog opened with,
/// on the dialog's type and range. After Select All in threaded text the type is every frame of
/// the edited frame's thread as the document holds it now; when that frame is no longer threaded,
/// every paragraph in that frame.
fn params(app: &VectorcraftApp, fields: &DialogFields, open: &Open) -> Map<String, Value> {
    let was = |key: &str| open.initial.number(key);
    let mut p = open.targets.as_object().cloned().unwrap_or_default();
    if let (Some(id), Some(st)) = (open.story, app.session.active()) {
        let story = st.doc.story_of(vectorcraft_doc::NodeId(id));
        p.remove("start");
        p.remove("end");
        if story.len() >= 2 {
            p.insert("ids".into(), json!(story.iter().map(|f| f.0).collect::<Vec<_>>()));
        }
    }
    for (param, prefix, _) in ROWS {
        let mut changed = Map::new();
        for (suffix, name) in COLUMNS {
            let key = format!("{prefix}{suffix}");
            if let Some(v) = fields.number(&key).filter(|v| was(&key) != Some(*v)) {
                changed.insert(name.into(), json!(v));
            }
        }
        if !changed.is_empty() {
            p.insert(param.into(), Value::Object(changed));
        }
    }
    if let Some(leading) = fields.number("autoLeading").filter(|v| was("autoLeading") != Some(*v)) {
        p.insert("autoLeading".into(), json!(leading));
    }
    if let Some(single) = fields.text("singleWord").filter(|s| open.initial.text("singleWord") != Some(*s)) {
        p.insert("singleWordJustification".into(), json!(single));
    }
    p
}

/// Does `p` change anything (more than the targets)?
fn changes(p: &Map<String, Value>) -> bool {
    p.keys().any(|k| !matches!(k.as_str(), "ids" | "start" | "end" | TYPE_SELECTION))
}

/// Runs once per frame: previews the dialog's values while Preview is on and they are in order, and
/// rolls the preview back when the dialog went away without OK.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(mut open) = app.justification.take() else { return };
    let shown =
        app.dialogs().and_then(|d| d.with(|h| h.get_mut_by_id::<HostedParamDialog>(open.id).map(|d| (d.is_previewing(), d.fields().clone()))));
    // A document switch or revert ends the opening preview. The active drawing may have started a different one.
    if !open.in_opening_document(app) {
        if shown.is_some() {
            open.preview = LivePreview::default();
            app.justification = Some(open);
        }
        return;
    }
    // The host lock is released: a command never runs inside `DialogHost::with`.
    let Some((on, fields)) = shown else {
        open.preview.cancel(app);
        return;
    };
    let p = params(app, &fields, &open);
    let _ = open.preview.run(app, on && problem(&fields).is_none(), tl!("Justification"), CMD, &Value::Object(p));
    app.justification = Some(open);
}

#[cfg(test)]
mod tests {
    use super::super::warichu::driver;
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_engine::doc::{NodeId, NodeKind, ParaStyle};

    include!("../tests/support/dialogs/justification/tests.rs");

    /// OK sends only the values that changed: paragraphs whose other values differ keep them. Values
    /// out of order keep OK disabled and change nothing.
    #[test]
    fn justification_dialog_leaves_unchanged_values_alone_and_refuses_values_out_of_order() {
        let (mut app, id) = app();
        app.run("text.setFormat", json!({"ids": [id], "wordSpacing": [70, 100, 200], "start": 5, "end": 5})).unwrap();
        app.run("ui.justification", json!({})).unwrap();
        assert!(driver::fields(&app).is_mixed("wordMin"));
        driver::set(&mut app, "letterMax", json!(20));
        // Desired above Maximum: refused.
        driver::set(&mut app, "glyphDesired", json!(150));
        assert!(problem(&driver::fields(&app)).is_some());
        driver::ok(&mut app);
        assert!(driver::is_open(&app), "the dialog stays open");
        assert_eq!(paras(&app, id).0.justification, JustificationOptions::default());
        driver::set(&mut app, "glyphDesired", json!(100.0));
        driver::ok(&mut app);
        let (first, second) = paras(&app, id);
        assert_eq!((first.justification.word_spacing, first.justification.letter_spacing), ([80.0, 100.0, 133.0], [0.0, 0.0, 20.0]));
        assert_eq!((second.justification.word_spacing, second.justification.letter_spacing), ([70.0, 100.0, 200.0], [0.0, 0.0, 20.0]));
        // Nothing changed: no undo step.
        let undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.justification", json!({})).unwrap();
        driver::ok(&mut app);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        // With no type selected the dialog does not open.
        app.run("select.set", json!({"ids": []})).unwrap();
        assert!(app.run("ui.justification", json!({})).is_err());
        assert!(!driver::is_open(&app));
    }
}
