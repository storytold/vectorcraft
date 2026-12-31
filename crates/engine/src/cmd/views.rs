//! View → New View… / Edit Views…: saved views stored in the document; per-document view
//! toggles (Show Transparency Grid); the Character panel's Snap to Glyph options; the Pixel
//! Snapping Options.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_apischema::{Bound, Param, ParamSchema, Type, Writes};
use vectorcraft_doc::SavedView;

use super::{CommandSpec, Result, Session, always, bad, bool_or, cmd, f64_req, finite_numbers, has_doc, str_param, switch_or};

// The parameter schemas. Each command's params text is the text its schema writes
// (`ParamSchema::params_text`), which a test in `crate::schemas` checks.

static CAPS_LOCK: ParamSchema = ParamSchema::new(
    &[Param::new("on", Type::Boolean).optional()],
    "set or read the Caps Lock state the desktop app reports; while it is on, the drawing tools show the precise crosshair, and Use Precise Cursors keeps its saved value",
)
.returns("{on}")
.writes(Writes::Session);

static NEW_VIEW: ParamSchema = ParamSchema::new(
    &[
        Param::new("name", Type::String).default_note("the first free \"View N\"").null_omitted(),
        Param::new("center", Type::Point),
        Param::new("zoom", Type::Number { min: Some(Bound::Exclusive(0.0)), max: None, unit: None }).doc("1 = 100%"),
        Param::new("rotation", Type::Number { min: None, max: None, unit: Some("deg") })
            .defaults_to("0")
            .doc("clockwise on screen, as view.rotate turns the view"),
    ],
    "save a view in the document (the app fills in the current one; at most 25, names up to 255 characters, each name once)",
)
.returns("{name, index}");

/// One rename or delete of Edit Views….
const VIEW_EDIT: &[Param] = &[
    Param::new("name", Type::String),
    Param::new("newName", Type::String).optional().null_omitted(),
    Param::new("delete", Type::Boolean).optional().null_omitted(),
];

static EDIT_VIEWS: ParamSchema = ParamSchema::new(
    &[
        Param::new("name", Type::String).optional().null_omitted(),
        Param::new("newName", Type::String).optional().null_omitted().doc("rename"),
        Param::new("delete", Type::Boolean).optional().null_omitted(),
        Param::new("edits", Type::Array(&Type::Object(VIEW_EDIT))).optional().null_omitted().doc("instead of name"),
    ],
    "rename or delete saved views, all in one undo step; names are those before the edit and must stay unique; no params → {views}",
);

static LIST_VIEWS: ParamSchema =
    ParamSchema::new(&[], "").returns("{views: [{name, center, zoom, rotation (degrees clockwise)}]}").writes(Writes::Nothing);

static TRANSPARENCY_GRID: ParamSchema = ParamSchema::new(
    &[Param::new("on", Type::Boolean).default_note("toggle").null_omitted()],
    "show the transparency grid behind the active document's artboards (each document has its own setting)",
)
.returns("{on}")
.writes(Writes::Session);

static GLYPH_SNAP: ParamSchema = ParamSchema::new(
    &[
        Param::new("baseline", Type::Boolean).optional(),
        Param::new("xHeight", Type::Boolean).optional(),
        Param::new("bounds", Type::Boolean).optional(),
        Param::new("proximity", Type::Boolean).optional(),
        Param::new("angular", Type::Boolean).optional(),
        Param::new("anchors", Type::Boolean).optional(),
    ],
    "the Character panel's Snap to Glyph options, kept in the preferences (the glyphSnap group, all on by default): which guides View › Snap to Glyph gives: the baseline and x-height of a single line of type, Glyph Bounds (each glyph's edges), Proximity Guides (both edges of each character's width), Angular Guides (a glyph's slanted strokes, and every guide of rotated type) and the glyphs' anchor points; {} reads them",
)
.returns("the options")
.writes(Writes::Preferences);

static PIXEL_SNAP: ParamSchema = ParamSchema::new(
    &[
        Param::new("drawing", Type::Boolean).optional(),
        Param::new("moving", Type::Boolean).optional(),
        Param::new("scaling", Type::Boolean).optional(),
    ],
    "the Pixel Snapping Options, kept in the preferences (the pixelSnap group, all on by default): which edits View › Snap to Pixel lands on whole pixels: drawing (the points the drawing tools place, the rulers' origin and measured points), moving (the selection, its anchors and segments, artboards and ruler guides moved, and the Rotate, Reflect and Shear tools' drags) and scaling (the edges a bounding-box, Free Transform, artboard or slice handle drags, and the Scale tool's drag); an edit whose option is off snaps as it does with Snap to Pixel off; {} reads them",
)
.returns("the options")
.writes(Writes::Preferences)
.since(4);

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "view.capsLock",
            "Caps Lock Cursor State",
            [],
            None,
            "{on?: bool} set or read the Caps Lock state the desktop app reports; while it is on, the drawing tools show the precise crosshair, and Use Precise Cursors keeps its saved value → {on}",
            always,
            caps_lock,
            schema: &CAPS_LOCK
        ),
        cmd!(
            "view.saved.new",
            "New View…",
            ["View"],
            None,
            "{name?: string (default: the first free \"View N\"), center: [x, y], zoom: number > 0 (1 = 100%), rotation?: number deg (default: 0) (clockwise on screen, as view.rotate turns the view)} save a view in the document (the app fills in the current one; at most 25, names up to 255 characters, each name once) → {name, index}",
            has_doc,
            new_view,
            schema: &NEW_VIEW
        ),
        cmd!(
            "view.saved.edit",
            "Edit Views…",
            ["View"],
            None,
            "{name?: string, newName?: string (rename), delete?: bool, edits?: [{name: string, newName?: string, delete?: bool}…] (instead of name)} rename or delete saved views, all in one undo step; names are those before the edit and must stay unique; no params → {views}",
            has_views,
            edit_views,
            schema: &EDIT_VIEWS
        ),
        cmd!(query "view.saved.list", "Saved Views", [], None, "{} → {views: [{name, center, zoom, rotation (degrees clockwise)}]}", has_doc, list_views, schema: &LIST_VIEWS),
        cmd!(
            query "view.transparencyGrid",
            "Show Transparency Grid",
            ["View"],
            Some("Cmd+Shift+D"),
            "{on?: bool (default: toggle)} show the transparency grid behind the active document's artboards (each document has its own setting) → {on}",
            has_doc,
            transparency_grid,
            schema: &TRANSPARENCY_GRID
        ),
        cmd!(
            query "view.snapToGlyph.options",
            "Snap to Glyph Options",
            [],
            None,
            "{baseline?: bool, xHeight?: bool, bounds?: bool, proximity?: bool, angular?: bool, anchors?: bool} the Character panel's Snap to Glyph options, kept in the preferences (the glyphSnap group, all on by default): which guides View › Snap to Glyph gives: the baseline and x-height of a single line of type, Glyph Bounds (each glyph's edges), Proximity Guides (both edges of each character's width), Angular Guides (a glyph's slanted strokes, and every guide of rotated type) and the glyphs' anchor points; {} reads them → the options",
            always,
            glyph_snap_options,
            schema: &GLYPH_SNAP
        ),
        cmd!(
            query "view.snapToPixel.options",
            "Pixel Snapping Options",
            [],
            None,
            "{drawing?: bool, moving?: bool, scaling?: bool} the Pixel Snapping Options, kept in the preferences (the pixelSnap group, all on by default): which edits View › Snap to Pixel lands on whole pixels: drawing (the points the drawing tools place, the rulers' origin and measured points), moving (the selection, its anchors and segments, artboards and ruler guides moved, and the Rotate, Reflect and Shear tools' drags) and scaling (the edges a bounding-box, Free Transform, artboard or slice handle drags, and the Scale tool's drag); an edit whose option is off snaps as it does with Snap to Pixel off; {} reads them → the options",
            always,
            pixel_snap_options,
            schema: &PIXEL_SNAP
        ),
    ]
}

fn glyph_snap_options(s: &mut Session, p: &Value) -> Result<Value> {
    s.prefs.glyph_snap = s.prefs.glyph_snap.merged(p).map_err(|e| bad("view.snapToGlyph.options", e))?;
    Ok(json!(s.prefs.glyph_snap))
}

fn pixel_snap_options(s: &mut Session, p: &Value) -> Result<Value> {
    s.prefs.pixel_snap = s.prefs.pixel_snap.merged(p).map_err(|e| bad("view.snapToPixel.options", e))?;
    Ok(json!(s.prefs.pixel_snap))
}

fn caps_lock(s: &mut Session, p: &Value) -> Result<Value> {
    if let Some(on) = p.get("on") {
        let on = on.as_bool().ok_or_else(|| bad("view.capsLock", "on must be true or false"))?;
        let (before, previewing) = (std::mem::replace(&mut s.caps_lock, on), s.previewing);
        // A preview leaves the set flag as it was, and a cancel puts back the state from before it.
        s.caps_lock_set |= !previewing;
        if let Some(it) = s.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.caps_lock = previewing.then(|| it.caps_lock.unwrap_or(before));
        }
    }
    Ok(json!({ "on": s.caps_lock }))
}

fn transparency_grid(s: &mut Session, p: &Value) -> Result<Value> {
    let default = s.prefs.transparency_grid_by_default;
    let st = s.doc_mut()?;
    let on = switch_or(p, "on", !st.transparency_grid_enabled(default), "view.transparencyGrid")?;
    st.transparency_grid = Some(on);
    Ok(json!({ "on": on }))
}

fn list_views(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({ "views": s.doc()?.doc.views }))
}

fn new_view(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "view.saved.new";
    let [x, y] = p.get("center").and_then(finite_numbers::<2>).ok_or_else(|| bad(C, "center must be [x, y]"))?;
    let zoom = f64_req(p, "zoom", C)?;
    if !(zoom.is_finite() && zoom > 0.0) {
        return Err(bad(C, "zoom must be positive"));
    }
    // Given, the rotation is a number: nothing malformed falls back to 0°.
    let rotation = match p.get("rotation") {
        Some(r) => r.as_f64().filter(|r| r.is_finite()).ok_or_else(|| bad(C, "rotation must be a number of degrees"))?,
        None => 0.0,
    };
    let st = s.doc()?;
    if st.doc.views.len() >= SavedView::MAX {
        return Err(bad(C, format!("a document keeps at most {} views", SavedView::MAX)));
    }
    let name = match super::text_or_null(p, "name", C)?.and_then(SavedView::clean_name) {
        Some(n) => n,
        None => SavedView::default_name(&st.doc.views),
    };
    if st.doc.views.iter().any(|v| v.name == name) {
        return Err(bad(C, format!("a view named `{name}` exists")));
    }
    let view = SavedView { name: name.clone(), center: Point::new(x, y), zoom, rotation };
    let index = s.edit("New View", |d, _| {
        d.views.push(view);
        Ok(d.views.len() - 1)
    })?;
    Ok(json!({ "name": name, "index": index }))
}

/// Edit Views… needs a document with at least one saved view.
fn has_views(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if st.doc.views.is_empty() { Err("no saved views".into()) } else { Ok(()) }
}

fn edit_views(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "view.saved.edit";
    let named = super::text_or_null(p, "name", C)?.is_some();
    let listed = if p.get("edits").is_none_or(Value::is_null) { None } else { super::list_param(p, "edits", C)? };
    let (edits, one) = match listed {
        Some(list) => (list, false),
        None if named => (std::slice::from_ref(p), true),
        None => return list_views(s, p),
    };
    let before = s.doc()?.doc.views.clone();
    // Edits name the views as they are now, so they don't depend on each other's order.
    let mut after: Vec<Option<SavedView>> = before.iter().cloned().map(Some).collect();
    for e in edits {
        let name = str_param(e, "name").ok_or_else(|| bad(C, "missing name"))?;
        let i = before.iter().position(|v| v.name == name).ok_or_else(|| bad(C, format!("no view named `{name}`")))?;
        let Some(slot) = after.get_mut(i) else { continue };
        if bool_or(e, "delete", false) {
            *slot = None;
        } else if let Some(v) = slot {
            v.name = str_param(e, "newName").and_then(SavedView::clean_name).ok_or_else(|| bad(C, "give newName or delete"))?;
        }
    }
    let after: Vec<SavedView> = after.into_iter().flatten().collect();
    let mut names = std::collections::HashSet::with_capacity(after.len());
    for v in &after {
        if !names.insert(v.name.as_str()) {
            return Err(bad(C, format!("a view named `{}` exists", v.name)));
        }
    }
    // One rename or delete keeps the name of its step; several are one Edit Views step.
    let deleted = after.len() < before.len();
    let label = if !one {
        "Edit Views"
    } else if deleted {
        "Delete View"
    } else {
        "Rename View"
    };
    let result = match (one, deleted) {
        (true, true) => json!({ "deleted": str_param(p, "name") }),
        (true, false) => json!({ "name": str_param(p, "newName").and_then(SavedView::clean_name) }),
        (false, _) => json!({ "views": after }),
    };
    if before != after {
        s.edit(label, |d, _| {
            d.views = after;
            Ok(())
        })?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;

    include!("../tests/support/cmd/views/tests.rs");

    /// A command run by another command's implementation has its params checked against its schema
    /// too, with nothing changed when they are refused.
    #[test]
    fn a_raw_run_is_checked_against_the_schema() {
        let mut s = session_with_views(&[]);
        let e = super::super::menucmds::run_raw(&mut s, "view.saved.new", &json!({"center": [0, 0], "zoom": -1})).unwrap_err().to_string();
        assert!(e.contains("view.saved.new") && e.contains("`zoom` must be a number > 0, not -1"), "{e}");
        assert!(s.doc().unwrap().doc.views.is_empty());
        assert!(s.doc().unwrap().history.undo.is_empty());
        super::super::menucmds::run_raw(&mut s, "view.saved.new", &json!({"center": [0, 0], "zoom": 1})).unwrap();
        assert_eq!(s.doc().unwrap().doc.views.len(), 1);
    }
}
