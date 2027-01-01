//! Character panel menu › Tate-chu-yoko Settings… (or `ui.tateChuYokoSettings`): the Up/Down and
//! Left/Right of the characters the Character panel acts on, in points, which move a block of
//! tate-chu-yoko characters in vertical type up or down and right or left. The dialog opens on
//! the values the selected characters share (a blank field where they differ). OK runs
//! `text.setFormat` (`text.setRangeStyle` while the Type tool edits text) with the values that
//! changed, as one undo step; characters that differ keep a value left blank.
//!
//! Fields: `tcyUpDown` and `tcyLeftRight` (pt, -1296..1296), as `text.setFormat` takes them.
//!
//! Behavior reference (public documentation):
//! <https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/format-east-asian-characters-in-vertical-text.html>.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog};
// PLAN: assumed path of `LengthUnits`
use craft::ui::runtime::env::LengthUnits;
use serde_json::{Map, Value, json};

use super::warichu::set_shared;
use crate::VectorcraftApp;

/// The dialog kind of Tate-chu-yoko Settings.
pub const KIND: &str = "tateChuYokoSettings";

/// The fields, as `text.setFormat` names them.
const KEYS: [&str; 2] = ["tcyUpDown", "tcyLeftRight"];

/// The range of both fields, in points.
const RANGE: std::ops::RangeInclusive<f64> = -1296.0..=1296.0;

/// The rows of the dialog, shown in `lengths`.
fn rows(lengths: LengthUnits) -> Vec<Param> {
    KEYS.into_iter()
        .zip([tl!("Up/Down:"), tl!("Left/Right:")])
        .map(|(key, label)| Param::number(key, label, 0.0, 1.0, 2).length(lengths).bounds(Some(*RANGE.start()), Some(*RANGE.end())))
        .collect()
}

/// Open Tate-chu-yoko Settings on the characters the Character panel acts on, or for new type with
/// no type selected.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    crate::panels::character::char_style(app).ok_or("select some type first")?;
    let target = crate::panels::character::format_target_kept(app)?;
    let active = app.session.active().ok_or("no document")?;
    let (document, reverts) = (active.uid, active.reverts);
    let (up, right) = crate::panels::character::shared_tcy_offsets(app);
    let mut fields = DialogFields::new();
    for (key, v) in KEYS.into_iter().zip([up, right]) {
        set_shared(&mut fields, key, v);
    }
    let initial = fields.clone();
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let lengths = crate::canvas::rulers::type_lengths(app);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        ParamDialog::new(KIND, tl!("Tate-chu-yoko Settings"), rows(lengths)).values(Bind::bound(fields))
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
            .ok_or_else(|| tl_later!("Tate-chu-yoko Settings can only change the document where it was opened.").to_owned())?;
        if active.reverts != reverts {
            return Err(tl_later!("The document was reverted. Reopen this dialog to continue.").to_owned());
        }
        crate::panels::character::run_format_at_target(app, Value::Object(p), &target).map(|_| ())
    })
    .ok_or("no window")?;
    Ok(Value::Null)
}

/// `text.setFormat` parameters: the fields that differ from the values the dialog opened with,
/// in points and kept within -1296..1296. A mixed field is left alone.
fn params(fields: &DialogFields, initial: &DialogFields) -> Map<String, Value> {
    let mut p = Map::new();
    for key in KEYS {
        let Some(v) = fields.number(key).map(|v| v.clamp(*RANGE.start(), *RANGE.end())) else { continue };
        if initial.number(key) != Some(v) {
            p.insert(key.into(), json!(v));
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::super::warichu::driver;
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_engine::doc::{NodeId, NodeKind};

    include!("../tests/support/dialogs/tate_chu_yoko/tests.rs");

    /// `ui.tateChuYokoSettings` opens on the characters' values; OK sets both in one undo step.
    /// Automation sets the offsets in points, as a number row takes them.
    #[test]
    fn tate_chu_yoko_settings_dialog_sets_up_down_and_left_right() {
        let (mut app, id) = app();
        app.run("ui.tateChuYokoSettings", json!({})).unwrap();
        let f = driver::fields(&app);
        assert_eq!((f.number("tcyUpDown"), f.number("tcyLeftRight")), (Some(0.0), Some(0.0)));
        driver::set(&mut app, "tcyUpDown", json!(3));
        driver::set(&mut app, "tcyLeftRight", json!(-72));
        let undo = app.session.active().unwrap().history.undo.len();
        driver::ok(&mut app);
        assert!(!driver::is_open(&app));
        assert_eq!(offsets(&app, id), [(3.0, -72.0)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        // Cancel changes nothing.
        app.run("ui.tateChuYokoSettings", json!({})).unwrap();
        driver::set(&mut app, "tcyUpDown", json!(9));
        driver::cancel(&mut app);
        assert_eq!(offsets(&app, id), [(3.0, -72.0)]);
        // With no type selected it sets new type, without an undo step.
        app.run("select.set", json!({"ids": []})).unwrap();
        app.run("ui.tateChuYokoSettings", json!({})).unwrap();
        assert_eq!(driver::fields(&app).number("tcyUpDown"), Some(0.0));
        driver::set(&mut app, "tcyUpDown", json!(6));
        driver::ok(&mut app);
        assert!(!driver::is_open(&app));
        let style = crate::panels::character::char_style(&app).unwrap();
        assert_eq!((style.tcy_up_down, style.tcy_left_right), (6.0, 0.0));
        assert_eq!(offsets(&app, id), [(3.0, -72.0)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }
}
