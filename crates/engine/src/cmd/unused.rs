//! Delete Unused Panel Items: the unused swatches, brushes, symbols and graphic styles in one step.

use serde_json::{Value, json};

use super::brushsym::{delete_unused_brushes, delete_unused_symbols};
use super::style::delete_unused_styles;
use super::swatch::{delete_unused_swatches, unlink_default_paints};
use super::{CommandSpec, Result, Session, cmd, has_doc};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "document.deleteUnused",
        "Delete Unused Panel Items",
        [],
        None,
        "{} delete, as one undo step, the graphic styles, symbols, brushes and swatches that Select All Unused lists in their panels (graphicStyle.unused, symbol.unused, brush.unused, swatch.unused), and then the ones only they used. The Default Graphic Style, None and Registration stay, and so do a color group left empty and what the art of a pattern uses, even when nothing is painted with the pattern. With nothing unused, no undo step is recorded. Refused while a symbol or pattern is being edited → {graphicStyles, symbols, brushes, swatches: how many of each were deleted}",
        not_editing_a_definition,
        delete_unused
    )]
}

/// A document is open, and its art is not a symbol's or pattern's art being edited: Cancel puts the
/// definition from before the edit back, with the items it uses.
fn not_editing_a_definition(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    match s.active() {
        Some(st) if st.doc.symbol_edit.is_some() || st.doc.pattern_edit.is_some() => Err("finish editing the symbol or pattern first".into()),
        _ => Ok(()),
    }
}

fn delete_unused(s: &mut Session, _: &Value) -> Result<Value> {
    // Typing in progress is its own undo step and is in the document the uses are read from.
    super::variablecmds::settle_typing(s)?;
    let mut d = (*s.doc()?.doc).clone();
    let (mut styles, mut symbols, mut brushes) = (0, 0, 0);
    // A deleted item's own art no longer uses anything, so another round can find more. Each round
    // but the last deletes something, so the rounds end.
    loop {
        let gone = [delete_unused_styles(&mut d), delete_unused_symbols(&mut d), delete_unused_brushes(&mut d)];
        styles += gone[0];
        symbols += gone[1];
        brushes += gone[2];
        if gone == [0; 3] {
            break;
        }
    }
    // Swatches last: the other three can use swatches. Deleting a pattern's swatch frees nothing, as
    // Delete Swatch keeps the pattern itself, whose art counts as a use.
    let (swatches, global) = delete_unused_swatches(&mut d)?;
    if styles + symbols + brushes + swatches > 0 {
        s.edit("Delete Unused Panel Items", |doc, _| {
            *doc = d;
            // `edit` cleared these in the document `d` replaces.
            doc.clear_checked_templates();
            Ok(())
        })?;
        if !global.is_empty() {
            unlink_default_paints(s, &global)?;
        }
    }
    Ok(json!({ "graphicStyles": styles, "symbols": symbols, "brushes": brushes, "swatches": swatches }))
}
