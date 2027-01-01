//! Paragraph panel menu › Hyphenation… (or `ui.hyphenation`): the Hyphenation checkbox and the
//! limits automatic hyphenation keeps to in the paragraphs the Paragraph panel acts on: Words
//! Longer Than, After First, Before Last, Hyphen Limit, Hyphenation Zone and Hyphenate Capitalized
//! Words. The dialog opens on the values the Paragraph panel shows (blank fields and dashed
//! checkboxes where paragraphs in scope disagree). OK runs `text.setFormat` with the values that
//! changed, as one undo step, and paragraphs that differ keep the values left alone. The options
//! below the checkbox take input only while Hyphenation is on, and Hyphenation Zone, which applies
//! only to a single-line composer, is disabled when every paragraph in scope uses another composer.
//!
//! Fields: `hyphenate`, `wordsLongerThan` (letters, 1..25), `afterFirst` and `beforeLast`
//! (letters, 1..15), `hyphenLimit` (hyphens, 0..25, 0: no limit), `hyphenationZone` (pt) and
//! `hyphenateCapitalized`, as `text.setFormat` takes them.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
// PLAN: assumed paths of `UnitKind` and `LengthUnits`
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use serde_json::{Map, Value, json};
use vectorcraft_engine::cmd::type_selection::TYPE_SELECTION;

use super::warichu::set_shared;
use crate::VectorcraftApp;

/// The dialog kind of Hyphenation.
pub const KIND: &str = "hyphenation";

/// The check boxes.
const FLAGS: [&str; 2] = ["hyphenate", "hyphenateCapitalized"];
/// The numbers: (field, range).
const NUMBERS: [(&str, i64, i64); 5] =
    [("wordsLongerThan", 1, 25), ("afterFirst", 1, 15), ("beforeLast", 1, 15), ("hyphenLimit", 0, 25), ("hyphenationZone", 0, 0)];

/// The rows of the dialog; the zone is shown in `lengths`. Every row below the checkbox takes input
/// only while Hyphenation is on, and Hyphenation Zone is disabled when `zone` is false.
fn rows(lengths: LengthUnits, zone: bool) -> Vec<Param> {
    let on = |param: Param| param.enabled_when(FLAGS[0], FieldValue::Bool(true));
    let count =
        |(key, lo, hi): (&str, i64, i64), label, default, unit| on(Param::new(key, label, ParamKind::int(Some(lo), Some(hi), default)).unit(unit));
    let zone_row = on(Param::number(NUMBERS[4].0, tl!("Hyphenation Zone:"), 0.0, 1.0, 2)
        .length(lengths)
        .bounds(Some(0.0), Some(vectorcraft_doc::text::MAX_PARA_DISTANCE)));
    vec![
        Param::new(FLAGS[0], tl!("Hyphenation"), ParamKind::bool(false)),
        count(NUMBERS[0], tl!("Words Longer Than:"), 5, UnitKind::Letters),
        count(NUMBERS[1], tl!("After First:"), 3, UnitKind::Letters),
        count(NUMBERS[2], tl!("Before Last:"), 3, UnitKind::Letters),
        count(NUMBERS[3], tl!("Hyphen Limit:"), 0, UnitKind::Hyphens),
        if zone { zone_row } else { zone_row.disabled() },
        on(Param::new(FLAGS[1], tl!("Hyphenate Capitalized Words"), ParamKind::bool(true))),
    ]
}

/// Open Hyphenation on the paragraph attributes the Paragraph panel shows.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    use crate::panels::character;

    let editing = character::text_editing_kept(app)?;
    character::text_style(app).ok_or("select some type first")?;
    let source = app.session.active().ok_or("no document open")?;
    let (document, reverts) = (source.uid, source.reverts);
    let mut target = Map::new();
    let mut story_focus = None;
    let ids = if let Some((id, start, end)) = editing {
        if let Some(story) = character::text_story(app) {
            story_focus = Some(id);
            story
        } else {
            target.insert("start".into(), json!(start));
            target.insert("end".into(), json!(end));
            vec![id]
        }
    } else {
        character::selected_stories(app)
    };
    if ids.is_empty() || source.selection.symbol_part.is_some() {
        return Err("select some type first".into());
    }
    target.insert("ids".into(), json!(ids.iter().map(|id| id.0).collect::<Vec<_>>()));
    target.insert(TYPE_SELECTION.into(), json!(true));
    let mut fields = DialogFields::new();
    set_shared(&mut fields, FLAGS[0], crate::panels::paragraph::shared_hyphenate(app));
    set_shared(&mut fields, FLAGS[1], crate::panels::paragraph::shared_hyphenation_field(app, |h| h.capitalized));
    set_shared(&mut fields, NUMBERS[0].0, crate::panels::paragraph::shared_hyphenation_field(app, |h| h.words_longer_than).map(i64::from));
    set_shared(&mut fields, NUMBERS[1].0, crate::panels::paragraph::shared_hyphenation_field(app, |h| h.after_first).map(i64::from));
    set_shared(&mut fields, NUMBERS[2].0, crate::panels::paragraph::shared_hyphenation_field(app, |h| h.before_last).map(i64::from));
    set_shared(&mut fields, NUMBERS[3].0, crate::panels::paragraph::shared_hyphenation_field(app, |h| h.hyphen_limit).map(i64::from));
    set_shared(&mut fields, NUMBERS[4].0, crate::panels::paragraph::shared_hyphenation_zone(app));
    let zone = crate::panels::paragraph::shared_para(app, |p| p.composer.is_single_line()) != Some(false);
    let initial = fields.clone();
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let lengths = crate::canvas::rulers::general_lengths(app);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        ParamDialog::new(KIND, tl!("Hyphenation"), rows(lengths, zone)).values(Bind::bound(fields))
    });
    super::host::open_held(app, dialog, move |app, result| {
        let mut p = params(&result.fields, &initial);
        if p.is_empty() {
            return Ok(());
        }
        let active = app
            .session
            .active()
            .filter(|st| st.uid == document)
            .ok_or_else(|| tl_later!("This dialog was opened in a different document.").to_owned())?;
        if active.reverts != reverts {
            return Err(tl_later!("The document was reverted. Reopen this dialog to continue.").to_owned());
        }
        character::text_editing_kept(app)?;
        p.extend(target.clone());
        if let Some(id) = story_focus {
            let story = app.session.active().ok_or("no document open")?.doc.story_of(id);
            p.insert("ids".into(), json!(story.iter().map(|id| id.0).collect::<Vec<_>>()));
        }
        app.run("text.setFormat", Value::Object(p)).map(|_| ())
    })
    .ok_or("no window")?;
    Ok(Value::Null)
}

/// `text.setFormat` parameters: the fields that differ from the values the dialog opened with.
fn params(fields: &DialogFields, initial: &DialogFields) -> Map<String, Value> {
    let mut p = Map::new();
    for key in FLAGS {
        if let Some(v) = fields.bool(key).filter(|v| initial.bool(key) != Some(*v)) {
            p.insert(key.into(), json!(v));
        }
    }
    for (key, ..) in NUMBERS {
        if let Some(v) = fields.number(key).filter(|v| initial.number(key) != Some(*v)) {
            p.insert(key.into(), json!(v));
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hyphenation_zone_accepts_its_bounds_through_the_dialog() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({})).unwrap();
        let text = app.run("text.create", json!({"x": 10, "y": 10, "text": "Hyphenation"})).unwrap();
        app.run("select.set", json!({"ids": [text["id"]]})).unwrap();
        app.run("text.setFormat", json!({"composer": "singleLine", "hyphenate": true})).unwrap();

        app.run("ui.hyphenation", json!({})).unwrap();
        let ctx = app.ui_ctx().clone().unwrap();
        let dialog = craft::ui::dialog::dialog_id(KIND);
        let limit = vectorcraft_doc::text::MAX_PARA_DISTANCE;
        let key = "hyphenationZone";
        app.dialogs().unwrap().with(|host| {
            assert!(host.set_json_field(&ctx, dialog, key, json!(-1)).is_err());
            assert!(host.set_json_field(&ctx, dialog, key, json!(limit + 1.0)).is_err());
            host.set_json_field(&ctx, dialog, key, json!(0)).unwrap();
        });
        crate::tests::picks::answer_dialog(&mut app, dialog, &[(key, json!(limit))], true);
        assert_eq!(crate::panels::paragraph::shared_hyphenation_zone(&app), Some(limit));
    }
}
