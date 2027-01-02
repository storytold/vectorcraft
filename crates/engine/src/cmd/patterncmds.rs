//! Pattern swatches (Object → Pattern, Pattern Options panel) and Repeat (Object → Repeat).
//!
//! **Pattern editing mode** works like isolation: `object.pattern.make` / `object.pattern.edit`
//! put a copy of the tile art into a temporary top layer (`Document::pattern_edit` records it),
//! which the renderer draws alone with dimmed copies around it; hit testing only reaches that
//! layer. `object.pattern.done` stores the layer's art as the pattern definition,
//! `object.pattern.cancel` restores the previous definition. Both remove the layer.
//!
//! **Repeat** objects are live nodes (`NodeKind::Repeat`) holding the source art and the
//! arrangement; `vectorcraft_doc::pattern` evaluates the instances.

#[cfg(test)]
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect};
use serde::Deserialize;
use serde_json::{Value, json};
use vectorcraft_color::{Paint, Swatch};
use vectorcraft_doc::live::{nodes_bounds_alike, nodes_bounds_with};
pub(crate) use vectorcraft_doc::pattern::add_pattern;
use vectorcraft_doc::pattern::{self, Overlap, PATTERN_EDIT_LAYER, PatternDef, PatternEdit, RepeatKind, RepeatSpec, TileType, pattern_paint};
use vectorcraft_doc::swatches::{PaintFn, graph_paints, node_paints, override_paints, walk_with_masks_once};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, Selection};
pub(super) use vectorcraft_flatten::repeats::RepeatExpansion;
#[cfg(test)]
use vectorcraft_flatten::repeats::holds_repeat;

use super::brushsym::frame_marker;
use super::clipboard::resources::{SwatchChoices, same_but_ids};
use super::edit::{editable_roots, outermost_once, roots_in_paint_order, selected_roots};
use super::expand::{LEFT_AS_THEY_ARE, before_expanding, report_left_because};
use super::library::layers::{FLOWS_BETWEEN_LAYERS, join};
use super::object::transform_character_tiles;
use super::pathops::Beside;
use super::textwrap_results::{warn_dropped, with_dropped};
use super::{
    CommandSpec, EngineError, Result, Session, bad, check_numbers, check_switches, cmd, f64_or, finite_numbers, has_doc, has_selection, ids_param,
    matrix_param, ok, patternlib, switch_or, targets, text_param, u64_req,
};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        // ---------- Pattern ----------
        cmd!(
            "object.pattern.make",
            "Make",
            ["Object", "Pattern"],
            None,
            "{ids?, name? (trimmed; blank: New Pattern N), tileType?: grid|brickByRow|brickByColumn|hexByColumn|hexByRow, brickOffset?: 0..1 (0.5), width?, height?, edit?: bool (true)} make a pattern swatch from the selection and enter pattern editing mode; refused while an opacity mask is edited → {name}",
            can_make_pattern,
            pattern_make
        ),
        cmd!(
            "object.pattern.replaceArt",
            "Replace Pattern Art",
            [],
            None,
            "{name, ids?} make copies of the selected art the tile art of pattern `name`, as Alt-dragging (Option-dragging on macOS) art onto its swatch in the Swatches panel does; the pattern keeps its name, swatch and options; an unpainted rectangle at the back of the art (or at the back of one selected group, as pattern.placeArt places it) becomes the tile and is left out of the tile art, otherwise the tile keeps its size and moves as far as the art's bounds moved from the old tile art's, and a pattern as pattern.new makes it takes the art's bounds as its tile unless they have no width or no height (with Size Tile to Art on, the tile fits the new art); every fill and stroke painted with it draws the new tile, and the art stays on the canvas, selected; one undo step, none when the art and tile match the pattern's already; refused while a pattern is edited, with nothing selected, for an id that names no object, and for art painted with the pattern itself → {name}",
            can_replace_pattern_art,
            pattern_replace_art
        ),
        cmd!(
            "pattern.placeArt",
            "Place Pattern Art",
            [],
            None,
            "{name, x?, y?} place a copy of pattern `name`'s tile art, as dragging its swatch from the Swatches panel onto an empty part of the canvas does: one group with an unpainted rectangle of the tile at its back, centered on (x, y) (default: the center of the first artboard) in the layer new art goes into, and selected; object.pattern.replaceArt reads the rectangle back as the tile; the pattern does not change; one undo step; refused while a pattern is edited and for a pattern with no art → {id}",
            can_replace_pattern_art,
            pattern_place_art
        ),
        cmd!(
            "pattern.addFromDocument",
            "Add to Swatches",
            [],
            None,
            "{sourceDocument: uid, name?: a pattern of that document, swatch?: a pattern swatch of that document in place of name (it keeps its placement)} add a pattern of another open document, with its swatch and the resources its art uses, as a pattern dragged from that document's Fill or Stroke box or Swatches panel is added: the same pattern the active document already has under its name or a numbered copy of it is used, and one with the same name but other art or options, or whose name the active document uses for a pattern it does not have, gets a number (\"Dots 2\"), as does a global or spot color of its art whose name has another color here; its colors convert as edit.dropSelection converts them by default; a pattern without a swatch gets one (also a pattern of the active document itself, when sourceDocument is that document); one undo step, and no edit when nothing is added. An error, with no edit, when that document is no longer open or has no such pattern or pattern swatch, and unless exactly one of name and swatch is given → {name: the pattern's name in the active document, swatch: the name of its swatch there, added: whether anything was added}",
            has_doc,
            pattern_add_from_document
        ),
        cmd!(
            "object.pattern.edit",
            "Edit Pattern",
            ["Object", "Pattern"],
            Some("Cmd+Shift+F8"),
            "{name?} edit a pattern (default: the selected object's fill pattern) in pattern editing mode; refused while an opacity mask is edited. In the mode, an edit that makes the tile's art paint the pattern itself, directly or through what it uses, is refused, new art that takes the pattern included",
            can_edit_pattern,
            pattern_edit
        ),
        cmd!(
            "object.pattern.done",
            "Done",
            [],
            None,
            "{} leave pattern editing mode, saving the tile art into the pattern",
            in_pattern_edit,
            pattern_done
        ),
        cmd!(
            "object.pattern.cancel",
            "Cancel",
            [],
            None,
            "{} leave pattern editing mode, discarding changes; a pattern made for this edit is removed with its swatches, and every paint of it, new art's fill and stroke included, becomes none",
            in_pattern_edit,
            pattern_cancel
        ),
        cmd!(
            "object.pattern.saveCopy",
            "Save a Copy",
            [],
            None,
            "{name? (trimmed; blank: <pattern> copy)} while editing, save the current tile as a new pattern swatch → {name}",
            in_pattern_edit,
            pattern_save_copy
        ),
        cmd!(
            "pattern.options",
            "Pattern Options",
            ["Window", "Pattern Options"],
            None,
            "{name? (default: the pattern being edited), newName? (trimmed; blank: the name is kept), tileType?, brickOffset?, width?, height?, proportional?: bool (a new width changes the height in proportion, or a height given alone the width, as the Pattern Options panel's Constrain Width and Height Proportions link does), hSpacing?, vSpacing?, sizeTileToArt?: bool (the tile fits the art plus the spacing, and fits it again when an edit gives a symbol in it another size), moveTileWithArt?: bool (in pattern editing mode, a move of all of the tile art moves the tile with it; off for a new pattern), overlap?: {h: left|right, v: top|bottom}, copies?: 3|5|7|9, dimCopies?: %, showTileEdge?: bool, showSwatchBounds?: bool (outline the part of the tiling the swatch repeats, dashed)}",
            has_doc,
            pattern_options
        ),
        cmd!(
            "pattern.delete",
            "Delete Pattern",
            [],
            None,
            "{name|names: [names]} delete a pattern, or several in one undo step, and their swatches; every paint of them, new art's fill and stroke included, becomes none; a name that is no pattern and a pattern that is being edited are refused with nothing deleted → {unpainted: the number of document paints cleared}",
            has_doc,
            pattern_delete
        ),
        cmd!(query "pattern.list", "List Patterns", [], None, "{} → {patterns: [{name, tileType, width, height, ...}], editing?}", has_doc, pattern_list),
        cmd!(
            "pattern.new",
            "New Empty Pattern",
            [],
            None,
            "{name? (trimmed; blank: New Pattern N; a taken name gets a number)} make a pattern with no art, a 10 × 10 pt grid tile and a swatch; it draws nothing until object.pattern.replaceArt or object.pattern.edit gives it art → {name}",
            has_doc,
            pattern_new
        ),
        cmd!(
            "pattern.transform",
            "Transform Patterns",
            [],
            None,
            "{ids?|id?, matrix: [a,b,c,d,e,f]} transform only the pattern placement of the objects' pattern paints, those of type's characters and of the art of the opacity masks that move with the objects included, by the matrix in document coordinates (Transform Patterns); generated art drawn again keeps it; one undo step, none when nothing changes (the identity matrix, or no pattern paint and no generated art in the objects, inside them or in that mask art); an error, and no change, when a placement would hold a number too large to store → {count: objects with a pattern paint, those inside the objects and in that mask art included, also when nothing moves}",
            has_selection_or_ids,
            pattern_transform
        ),
        // ---------- Repeat ----------
        cmd!(
            "object.repeat.radial",
            "Radial",
            ["Object", "Repeat"],
            None,
            "{ids?, instances?: n (8), radius?: pt, nest?: bool (default false)} radial repeat of the selection (or switch the selected repeat to radial; nest: true wraps it in a new live repeat; an object in `ids` that is hidden, locked or on a locked artboard is refused) → {id}",
            has_selection,
            repeat_radial
        ),
        cmd!(
            "object.repeat.grid",
            "Grid",
            ["Object", "Repeat"],
            None,
            "{ids?, hSpacing?: pt, vSpacing?: pt (¼ of the art size), rows?: whole number 1..500 (3), cols?: whole number 1..500 (3), nest?: bool (default false)} grid repeat of the selection (nest: true wraps it in a new live repeat; an object in `ids` that is hidden, locked or on a locked artboard is refused) → {id}",
            has_selection,
            repeat_grid
        ),
        cmd!(
            "object.repeat.mirror",
            "Mirror",
            ["Object", "Repeat"],
            None,
            "{ids?, angle?: deg clockwise from level (the mirror axis; 90 = vertical), offset?: pt (10), nest?: bool (default false)} mirror repeat of the selection (nest: true wraps it in a new live repeat; an object in `ids` that is hidden, locked or on a locked artboard is refused) → {id}",
            has_selection,
            repeat_mirror
        ),
        cmd!(
            "object.repeat.release",
            "Release",
            ["Object", "Repeat"],
            None,
            "{ids?: Repeat ids (default: selection), selectShapesOnly?: bool (default: the repeaterReleaseSelectsShapes preference; false in a saved step that omits it or gives null)} release the repeats back to their source art, which keeps each repeat's own effects (on a group around the art, with the repeat's id), opacity, blend mode, isolation and opacity mask (on a single object, or on a group around several, with Knockout Group off with a visible 3D effect and where the repeat's setting would make the art knock itself out), and select the released art, or that group; with selectShapesOnly true, a Repeater's boundary is released unselected and only its shapes are selected, inside such a group too → {ids (the objects that replace the repeats: the released art, or the group around it, selected or not), warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
            has_repeat,
            repeat_release
        ),
        cmd!(
            "object.repeat.options",
            "Options…",
            ["Object", "Repeat"],
            None,
            "{instances?, radius?, reverseOverlap?, startAngle?, endAngle?: deg clockwise (0: where the source art sits), center?: [x,y] | hSpacing?, vSpacing?, rows?: whole number 1..500, cols?: whole number 1..500, gridType?, brickOffset?, flipRows?, flipCols? | angle?: deg clockwise from level (the mirror axis; 90 = vertical)} set the options of the selected repeats",
            has_repeat,
            repeat_options
        ),
        cmd!(
            "object.repeat.expand",
            "Expand Repeat",
            [],
            None,
            "{ids?: Repeat ids (default: selection)} replace the repeats by groups of their instances, keeping each repeat's effects, transparency and object attributes, with Knockout Group off with a visible 3D effect and where the repeat's setting would make the instances knock each other out; sampled symbol colors become editable artwork, with copies in perspective, with visible fill or stroke effects, in a clipping path (where a symbol instance adds nothing to the region), in an envelope (which maps an instance from a square of a fixed size and not from its art), or in a group whose own fill or stroke would paint their art and can't become paths, kept linked. Where the own fills and strokes of a group around a repeat would paint other shapes, they become paths among its members first; where they can't (such as under an effect that reshapes the members), the repeat stays, and the command fails when all of them do → {ids, linkedSampledSymbols?, leftLive?: [the repeats that stay], warning?: copies stayed linked, repeats stayed, or editable artwork lost text wrap options because wrapping text around it would take too much work, joined by \"; \", warningDetails?: the same warnings as separate strings in order}",
            has_repeat,
            repeat_expand
        ),
    ]
}

// ---------- predicates ----------

fn editing(s: &Session) -> Option<&PatternEdit> {
    s.active()?.doc.pattern_edit.as_ref()
}

fn in_pattern_edit(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    editing(s).map(|_| ()).ok_or_else(|| "not in pattern editing mode".into())
}

/// Make: a selection, and no opacity mask or symbol is being edited
/// ([`super::maskedit::outside_mask_editing`], [`outside_symbol_editing`]), since the tile layer
/// would replace that mode's editing layer as the isolated layer.
fn can_make_pattern(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    super::maskedit::outside_mask_editing(s)?;
    outside_symbol_editing(s)
}

/// No symbol is being edited (symbol editing mode shows the symbol in isolation mode).
fn outside_symbol_editing(s: &Session) -> std::result::Result<(), String> {
    if s.active().is_some_and(|st| st.doc.symbol_edit.is_some()) { Err("exit isolation mode first".into()) } else { Ok(()) }
}

fn can_edit_pattern(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    if editing(s).is_some() {
        return Err("already editing a pattern".into());
    }
    super::maskedit::outside_mask_editing(s)?;
    outside_symbol_editing(s)?;
    if s.active().is_some_and(|st| st.doc.patterns.is_empty()) { Err("the document has no patterns".into()) } else { Ok(()) }
}

fn has_selection_or_ids(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)
}

/// Replace Pattern Art: a document, and no pattern is being edited.
fn can_replace_pattern_art(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    if editing(s).is_some() { Err("finish editing the pattern first".into()) } else { Ok(()) }
}

/// The repeats the selection names: each selected node's nearest repeat, itself included.
/// Shared repeats appear once. The result is empty during dynamic symbol part selection.
pub fn selected_repeats(s: &Session) -> Vec<NodeId> {
    let Some(st) = s.active().filter(|st| st.selection.symbol_part.is_none()) else { return vec![] };
    let mut out = vec![];
    let mut seen = HashSet::new();
    for id in &st.selection.objects {
        for a in st.doc.ancestry(*id).unwrap_or_default().into_iter().rev() {
            if st.doc.node(a).is_some_and(pattern::is_repeat) {
                if seen.insert(a) {
                    out.push(a);
                }
                break;
            }
        }
    }
    out
}

/// Is `r` a Repeater ([`RepeatKind::Repeater`])?
pub(super) fn is_repeater(s: &Session, r: NodeId) -> bool {
    s.active()
        .and_then(|st| st.doc.node(r))
        .is_some_and(|n| matches!(&n.kind, NodeKind::Repeat(spec) if matches!(spec.kind, RepeatKind::Repeater(_))))
}

pub(super) fn has_repeat(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    super::edit::no_symbol_part(s)?;
    if selected_repeats(s).is_empty() { Err("select a repeat".into()) } else { Ok(()) }
}

// ---------- helpers ----------

fn ids_json(ids: &[NodeId]) -> Value {
    json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() })
}

/// The objects `p`'s `ids` name, without layers; `None` when `p` gives no `ids`. An id that names no
/// object is an error, so the command never acts on the other ids alone.
fn named_objects(s: &Session, p: &Value, cmd: &str) -> Result<Option<Vec<NodeId>>> {
    let Some(ids) = ids_param(p, "ids", cmd)? else { return Ok(None) };
    let d = &s.doc()?.doc;
    if let Some(id) = ids.iter().find(|id| d.node(**id).is_none()) {
        return Err(bad(cmd, format!("no such object id {}", id.0)));
    }
    Ok(Some(ids.into_iter().filter(|id| d.node(*id).is_some_and(|n| !n.is_layer())).collect()))
}

/// The outermost objects among `ids` (layers left out, and a compound path in place of a path of it),
/// else the selected ones, for a command that moves them into a new object. A named object that is
/// hidden or locked, or on a locked artboard, is an error ([`editable_roots`]).
fn roots(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    match named_objects(s, p, cmd)? {
        Some(objects) => editable_roots(&s.doc()?.doc, &objects, cmd),
        None => selected_roots(s),
    }
}

/// [`roots`] with hidden and locked objects too, for a command that only copies the objects, or that
/// checks them itself.
pub(super) fn readable_roots(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    match named_objects(s, p, cmd)? {
        Some(objects) => Ok(roots_in_paint_order(&s.doc()?.doc, &objects)),
        None => selected_roots(s),
    }
}

fn unique_pattern_name(d: &Document, base: &str) -> String {
    let taken = taken_pattern_names(d);
    if !taken.contains(base) {
        return base.to_string();
    }
    (2..).map(|i| format!("{base} {i}")).find(|n| !taken.contains(n.as_str())).unwrap_or_else(|| base.to_string())
}

fn next_pattern_name(d: &Document) -> String {
    let taken = taken_pattern_names(d);
    (1..).map(|i| format!("New Pattern {i}")).find(|n| !taken.contains(n.as_str())).unwrap_or_else(|| "New Pattern".to_string())
}

/// The names a new pattern cannot have: those of the patterns, the swatches (`[Registration]` too)
/// and the color groups.
fn taken_pattern_names(d: &Document) -> HashSet<&str> {
    let patterns = d.patterns.iter().map(|p| p.name.as_str());
    let swatches = d.swatches_iter().map(|w| w.name.as_str()).chain([vectorcraft_color::swatch::REGISTRATION]);
    patterns.chain(swatches).chain(d.swatch_groups.iter().map(|g| g.name.as_str())).collect()
}

/// The options of a pattern that a caller gives with its art (`document.patch`), as the document
/// has them: each one not given stays as it is.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PatternOptions {
    tile_type: Option<TileType>,
    overlap: Option<OverlapOptions>,
    h_spacing: Option<f64>,
    v_spacing: Option<f64>,
    size_tile_to_art: Option<bool>,
}

/// The sides of an overlap a caller gives: each one not given stays as it is.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OverlapOptions {
    right_in_front: Option<bool>,
    bottom_in_front: Option<bool>,
}

/// Pattern `name` with `art`, `tile` and `options`, for callers that keep their own copy of the
/// patterns (`document.patch`): a new one with its swatch, the tile the art's bounds unless given;
/// an existing one with what's given replaced, its other options kept. A tile given is the
/// caller's, so Size Tile to Art turns off; without one, a tile sized to the art refits. The ruler
/// guides in `art` are left out, and the artwork of the Mockups in `art` is laid on their surfaces.
/// Art with a Mockup that can't be laid is an error. `sized` is the document whose symbols give the
/// inline graphics and symbol instances in `art` their sizes, when it differs from `d`
/// ([`super::inline::symbols_sized`]).
pub(crate) fn set_pattern(
    d: &mut Document,
    name: &str,
    tile: Option<Rect>,
    art: Option<&[Node]>,
    options: &PatternOptions,
    sized: Option<&Document>,
) -> std::result::Result<(), String> {
    if d.pattern_edit.as_ref().is_some_and(|e| e.pattern == name) {
        return Err(format!("pattern `{name}` is being edited"));
    }
    if [options.h_spacing, options.v_spacing].into_iter().flatten().any(|v| !v.is_finite()) {
        return Err("spacings must be finite".into());
    }
    let mut art: Option<Vec<Arc<Node>>> = art.map(|art| {
        let parts: Vec<Arc<Node>> = art.iter().filter(|n| !n.is_ruler_guide()).cloned().map(Arc::new).collect();
        d.reid_stored_parts(&parts).into_iter().map(Arc::new).collect()
    });
    for n in art.iter_mut().flatten() {
        Document::drop_ruler_guides(n);
        super::mockup::lay_stored(n)?;
        // Art from a client holds type without its layout, which the tile's size below needs.
        super::typecmd::refresh_bounds_in(sized.unwrap_or(d), n);
    }
    let set = |def: &mut PatternDef, doc: &Document| {
        def.tile_type = options.tile_type.unwrap_or(def.tile_type);
        if let Some(overlap) = &options.overlap {
            def.overlap.right_in_front = overlap.right_in_front.unwrap_or(def.overlap.right_in_front);
            def.overlap.bottom_in_front = overlap.bottom_in_front.unwrap_or(def.overlap.bottom_in_front);
        }
        def.h_spacing = options.h_spacing.unwrap_or(def.h_spacing);
        def.v_spacing = options.v_spacing.unwrap_or(def.v_spacing);
        def.size_tile_to_art = options.size_tile_to_art.unwrap_or(def.size_tile_to_art);
        match tile {
            Some(tile) => {
                def.tile = tile;
                def.size_tile_to_art = false;
            }
            None if def.size_tile_to_art => def.fit_tile_to_art(doc),
            None => {}
        }
    };
    match d.pattern(name).cloned() {
        Some(mut def) => {
            if let Some(art) = art {
                def.art = art;
            } else if let Some(sized) = sized {
                // The type in the stored art shows its inline symbols at the sizes they had before.
                sized.resolve_trees_inline_art_with(&mut def.art, &mut super::typecmd::refresh_bounds);
            }
            set(&mut def, sized.unwrap_or(d));
            if let Some(old) = d.pattern_mut(name) {
                *old = def;
            }
        }
        None => {
            if name.trim().is_empty() {
                return Err("a pattern needs a name".into());
            }
            if d.swatch_name_taken(name) {
                return Err(format!("a swatch is named `{name}` already"));
            }
            let art = art.ok_or_else(|| format!("new pattern `{name}` needs its art"))?;
            let def = {
                let measured = sized.unwrap_or(d);
                // `set` puts in a tile that is given, so the art is not measured for it.
                let mut def = if tile.is_some() { PatternDef::new(name, art) } else { PatternDef::sized_to_art(name, art, measured) };
                set(&mut def, measured);
                def
            };
            add_pattern(d, def);
        }
    }
    Ok(())
}

/// Copies of tile art `art` with new ids ([`Document::reid_stored_parts`]).
fn copies(d: &mut Document, art: &[Arc<Node>]) -> Vec<Arc<Node>> {
    d.reid_stored_parts(art).into_iter().map(Arc::new).collect()
}

/// Enter pattern editing mode for `name`: a top layer with copies of the tile art.
fn enter_edit(d: &mut Document, sel: &mut Selection, name: &str, original: Option<PatternDef>) -> Result<NodeId> {
    let art = d.pattern(name).map(|p| p.art.clone()).ok_or_else(|| EngineError::Other(format!("no pattern `{name}`")))?;
    let layer = d.add_layer(Some(PATTERN_EDIT_LAYER));
    let mut ids = vec![];
    for mut n in d.reid_stored_parts(&art) {
        // The connectors stay as the tile draws them until an object they are attached to moves.
        n.keep_connector_routes();
        ids.push(n.id);
        d.insert(Some(layer), usize::MAX, n)?;
    }
    d.pattern_edit = Some(PatternEdit { pattern: name.to_string(), layer, original });
    sel.set(ids);
    Ok(layer)
}

/// Leave editing mode: drop the layer, return the edit record.
fn leave_edit(d: &mut Document, sel: &mut Selection) -> Result<(PatternEdit, Vec<Arc<Node>>)> {
    let pe = d.pattern_edit.take().ok_or_else(|| EngineError::Other("not in pattern editing mode".into()))?;
    // The tile art: ruler guides on the edit layer are not part of it and stay in the document.
    let art = match d.remove_edit_layer(pe.layer) {
        Ok(l) => l.children().into_iter().flatten().cloned().collect(),
        Err(_) => vec![],
    };
    sel.clear();
    Ok((pe, art))
}

fn after_edit_mode(s: &mut Session, layer: Option<NodeId>) -> Result<()> {
    let st = s.doc_mut()?;
    st.choose_isolation(layer);
    st.active_layer = layer.or_else(|| st.doc.default_layer());
    st.revision += 1;
    Ok(())
}

/// The tile type `p` gives `cmd` (`tileType`, `brickOffset`), else `current` with a given brick offset.
/// A `tileType` that is not a string, or a `brickOffset` that is not a number, is an error.
fn tile_type_param(p: &Value, cmd: &str, current: TileType) -> Result<TileType> {
    check_numbers(p, &["brickOffset"], cmd)?;
    let off = p.get("brickOffset").and_then(Value::as_f64).map(|o| if o > 1.0 { o / 100.0 } else { o });
    match text_param(p, "tileType", cmd)? {
        Some(t) => TileType::parse(t, off).ok_or_else(|| bad(cmd, format!("unknown tileType `{t}` ({})", TileType::IDS.join("|")))),
        None => Ok(match (current, off) {
            (TileType::BrickByRow { .. }, Some(o)) => TileType::BrickByRow { offset: o },
            (TileType::BrickByColumn { .. }, Some(o)) => TileType::BrickByColumn { offset: o },
            (c, _) => c,
        }),
    }
}

// ---------- Pattern commands ----------

fn pattern_make(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.pattern.make";
    if editing(s).is_some() {
        return Err(bad(C, "already in pattern editing mode"));
    }
    // The tile is made of the type as typed.
    super::variablecmds::settle_typing(s)?;
    let roots = readable_roots(s, p, C)?;
    if roots.is_empty() {
        return Err(bad(C, "select the art for the pattern tile"));
    }
    let tt = tile_type_param(p, C, TileType::Grid)?;
    check_numbers(p, &["width", "height"], C)?;
    let (w, h) = (p.get("width").and_then(Value::as_f64), p.get("height").and_then(Value::as_f64));
    if w.is_some_and(|v| !(v.is_finite() && v > 0.0)) || h.is_some_and(|v| !(v.is_finite() && v > 0.0)) {
        return Err(bad(C, "width/height must be > 0"));
    }
    let edit = switch_or(p, "edit", true, C)?;
    let wanted = text_param(p, "name", C)?.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    let (src, flows_between_layers) = joined_objects(&s.doc()?.doc, &roots);
    let name = s.edit("Make Pattern", |d, sel| {
        let name = match &wanted {
            Some(n) => unique_pattern_name(d, n),
            None => next_pattern_name(d),
        };
        let art = copies(d, &src);
        let mut def = PatternDef::sized_to_art(&name, art, d);
        def.tile_type = tt;
        let c = def.tile.center();
        def.tile = Rect::from_center_size(c, (w.unwrap_or(def.tile.width()).max(1e-3), h.unwrap_or(def.tile.height()).max(1e-3)));
        add_pattern(d, def);
        if edit {
            enter_edit(d, sel, &name, None)?;
        }
        Ok(name)
    })?;
    if edit {
        let layer = editing(s).map(|e| e.layer);
        after_edit_mode(s, layer)?;
    }
    if flows_between_layers {
        s.note_settled_warning(FLOWS_BETWEEN_LAYERS);
    }
    Ok(json!({ "name": name }))
}

/// The objects `ids` of `d`, in paint order, as the art of a tile, without the text wrap options that would
/// make type flow around an object that was on another layer, and whether some still can ([`join`]).
fn joined_objects(d: &Document, ids: &[NodeId]) -> (Vec<Arc<Node>>, bool) {
    let (art, flows_between_layers) = join(d, ids.iter().filter_map(|id| d.node(*id).cloned()).collect());
    (art.into_iter().map(Arc::new).collect(), flows_between_layers)
}

/// `pattern.new`: a pattern with no art and its swatch, as one undo step.
fn pattern_new(s: &mut Session, p: &Value) -> Result<Value> {
    let wanted = text_param(p, "name", "pattern.new")?.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    let name = s.edit("New Pattern", |d, _| {
        let name = match &wanted {
            Some(n) => unique_pattern_name(d, n),
            None => next_pattern_name(d),
        };
        add_pattern(d, PatternDef::new(&name, vec![]));
        Ok(name)
    })?;
    Ok(json!({ "name": name }))
}

fn pattern_edit(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.pattern.edit";
    let name = match text_param(p, "name", C)? {
        Some(n) => n.to_string(),
        None => {
            // The selected object's fill (or stroke) pattern.
            let st = s.doc()?;
            st.selection
                .objects
                .iter()
                .filter_map(|id| st.doc.node(*id))
                .find_map(|n| {
                    n.appearance.items.iter().find_map(|it| match it {
                        vectorcraft_doc::AppearanceItem::Fill(f) => pattern_name(&f.paint),
                        vectorcraft_doc::AppearanceItem::Stroke(sk) => pattern_name(&sk.paint),
                    })
                })
                .ok_or_else(|| bad(C, "give a pattern name or select an object painted with a pattern"))?
        }
    };
    let orig = s.doc()?.doc.pattern(&name).cloned().ok_or_else(|| bad(C, format!("no pattern `{name}`")))?;
    let layer = s.edit("Edit Pattern", |d, sel| enter_edit(d, sel, &name, Some(orig)))?;
    after_edit_mode(s, Some(layer))?;
    Ok(json!({ "name": name }))
}

fn pattern_name(p: &Paint) -> Option<String> {
    match p {
        Paint::Pattern { pattern, .. } => Some(pattern.clone()),
        _ => None,
    }
}

/// Save the edited tile art into the pattern and leave pattern editing mode (`object.pattern.done`).
/// `object.exitIsolation` runs it too while a pattern is edited.
pub(crate) fn pattern_done(s: &mut Session, _: &Value) -> Result<Value> {
    if editing(s).is_some() {
        s.end_text_edit();
    }
    let name = s.edit("Done Editing Pattern", finish_edit)?;
    after_edit_mode(s, None)?;
    Ok(json!({ "name": name }))
}

/// `edited`, art of the editing layer, with the [`Connector::keep_copied_route`] of `stored`, the tile art it
/// was copied from, on each connector that is still drawn and attached as there: [`enter_edit`] set it to keep
/// the drawn route, and the same art from a library is the same tile. `None` when nothing changes.
///
/// [`Connector::keep_copied_route`]: vectorcraft_doc::connector::Connector::keep_copied_route
fn with_stored_routes(edited: &Arc<Node>, stored: &Node) -> Option<Arc<Node>> {
    let mut copy: Option<Node> = None;
    if let (Some(now), Some(was)) = (edited.extras().connector, stored.extras().connector)
        && now.keep_copied_route != was.keep_copied_route
        && now.route == was.route
        && [now.start, now.end].map(|end| end.map(|b| b.port)) == [was.start, was.end].map(|end| end.map(|b| b.port))
        && edited.path_data() == stored.path_data()
    {
        let mut connector = now;
        connector.keep_copied_route = was.keep_copied_route;
        copy.get_or_insert_with(|| Node::clone(edited)).extras_mut().connector = Some(connector);
    }
    if let (Some(now), Some(was)) = (edited.children(), stored.children()) {
        for (i, (child, was)) in now.iter().zip(was).enumerate() {
            if let Some(kept) = with_stored_routes(child, was)
                && let Some(children) = copy.get_or_insert_with(|| Node::clone(edited)).children_mut()
            {
                children[i] = kept;
            }
        }
    }
    copy.map(Arc::new)
}

/// Leave pattern editing mode in `d`, storing the editing layer's art as the pattern's tile art
/// (resizing the tile to the art when the pattern does so) → the pattern's name.
pub(crate) fn finish_edit(d: &mut Document, sel: &mut Selection) -> Result<String> {
    let (pe, mut art) = leave_edit(d, sel)?;
    if let Some(mut def) = d.pattern(&pe.pattern).cloned() {
        for (edited, stored) in art.iter_mut().zip(&def.art) {
            if let Some(kept) = with_stored_routes(edited, stored) {
                *edited = kept;
            }
        }
        def.art = art;
        if def.size_tile_to_art {
            def.fit_tile_to_art(d);
        }
        if let Some(old) = d.pattern_mut(&pe.pattern) {
            *old = def;
        }
    }
    Ok(pe.pattern)
}

/// Give pattern `name` fresh-id copies of the selected art (or of `ids`) as its tile art, as one
/// undo step (`object.pattern.replaceArt`). The pattern keeps its name, swatch and options. An
/// unpainted rectangle at the back of the art becomes the tile ([`tile_and_art`]); without one the
/// tile keeps its size and moves as far as the art's bounds moved from the old tile art's, so art
/// drawn anywhere stays in its tile. The tile of a pattern with no art that still has the tile
/// `pattern.new` gives becomes the art's bounds. With Size Tile to Art on, the tile fits the new art. Paints
/// refer to a pattern by name, so every fill and stroke of it draws the new tile. The art stays
/// where it is, selected as before. Art and a tile that match the pattern's already record nothing.
fn pattern_replace_art(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.pattern.replaceArt";
    let name = text_param(p, "name", C)?.ok_or_else(|| bad(C, "missing name"))?.to_string();
    // The tile is made of the type as typed.
    super::variablecmds::settle_typing(s)?;
    let roots = readable_roots(s, p, C)?;
    let d = &s.doc()?.doc;
    let def = d.pattern(&name).ok_or_else(|| bad(C, format!("no pattern `{name}`")))?;
    let (src, flows_between_layers) = joined_objects(d, &roots);
    let (src, marked) = tile_and_art(src);
    if src.is_empty() {
        return Err(bad(C, "select the art for the pattern tile"));
    }
    if paints_pattern(d, &src, &name) {
        return Err(bad(C, format!("art painted with `{name}` can't be its tile")));
    }
    let mut next = def.clone();
    next.tile = match (marked, nodes_bounds_alike([&def.art, &src], d)) {
        (Some(tile), _) => tile,
        (None, [Some(was), Some(now)]) => def.tile + (now.origin() - was.origin()),
        // A pattern as `pattern.new` makes it, whose tile was never set.
        (None, [None, Some(now)]) if def.tile == PatternDef::new(&name, vec![]).tile && now.area() > 0.0 => now,
        (None, _) => def.tile,
    };
    next.art = src.clone();
    if next.size_tile_to_art {
        next.fit_tile_to_art(d);
    }
    let tile = next.tile;
    // Copies are compared, because a copy lets go of the objects outside the art that a connector or a
    // dimension names. Which objects share an opacity mask does not matter.
    let fresh = |art: &[Arc<Node>]| copies(&mut Document::clone(d), art);
    if tile == def.tile && same_but_ids(&fresh(&def.art), &fresh(&src)) {
        return Ok(json!({ "name": name }));
    }
    s.edit("Replace Pattern Art", |d, _| {
        let art = copies(d, &src);
        if let Some(def) = d.pattern_mut(&name) {
            def.art = art;
            def.tile = tile;
        }
        Ok(())
    })?;
    if flows_between_layers {
        s.note_settled_warning(FLOWS_BETWEEN_LAYERS);
    }
    Ok(json!({ "name": name }))
}

/// The tile art and the tile that art `src` (in paint order) gives a pattern: an unpainted
/// rectangle at the back of the art ([`frame_marker`]), or at the back of a lone plain group as
/// `pattern.placeArt` places it, is the tile and is left out of the art, and that group's members
/// are the art. Without such a rectangle the art is `src` and there is no tile.
fn tile_and_art(src: Vec<Arc<Node>>) -> (Vec<Arc<Node>>, Option<Rect>) {
    let mut art = src;
    if let [g] = art.as_slice()
        && let NodeKind::Group { children, clip: false } = &g.kind
        && children.first().is_some_and(|c| frame_marker(c).is_some())
        && **g == Node::group(g.id, children.clone())
    {
        art = children.clone();
    }
    match art.first().and_then(|c| frame_marker(c)) {
        Some(tile) => (art.split_off(1), Some(tile)),
        None => (art, None),
    }
}

/// `pattern.placeArt`: a copy of pattern `name`'s tile art in one group, with an unpainted
/// rectangle of its tile at the back, centered on (`x`, `y`) (default: the center of the first
/// artboard) in the layer new art goes into, and selected, as one undo step. The pattern does not
/// change; `object.pattern.replaceArt` reads the rectangle back as the tile ([`tile_and_art`]).
fn pattern_place_art(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "pattern.placeArt";
    let name = text_param(p, "name", C)?.ok_or_else(|| bad(C, "missing name"))?.to_string();
    let d = &s.doc()?.doc;
    let center = d.artboards.first().map(|a| a.rect.center()).unwrap_or(Point::ZERO);
    let at = Point::new(super::number_or(p, "x", center.x, C)?, super::number_or(p, "y", center.y, C)?);
    let def = d.pattern(&name).ok_or_else(|| bad(C, format!("no pattern `{name}`")))?;
    if def.art.is_empty() {
        return Err(bad(C, "no artwork"));
    }
    let unpainted = vectorcraft_doc::Appearance::basic(Paint::None, Paint::None, 1.0);
    let marker = Node::path(NodeId(0), craft_geom::shapes::rectangle(def.tile), unpainted);
    let mut art = Node::group(NodeId(0), std::iter::once(Arc::new(marker)).chain(def.art.iter().cloned()).collect());
    if let Some(r) = art.children().and_then(|members| nodes_bounds_with(members, d)) {
        art.transform(craft_geom::Affine::translate(at - r.center()), false);
    }
    let parent = s.doc()?.target_parent()?;
    let id = s.edit("Place Pattern Art", |d, sel| {
        let mut art = d.reid_with_connectors(&art);
        art.keep_connector_routes();
        let id = art.id;
        d.insert(parent, usize::MAX, art)?;
        super::intertwine::check_placed(d, &[id], C)?;
        sel.set([id]);
        Ok(id)
    })?;
    Ok(json!({ "id": id.0 }))
}

/// `pattern.addFromDocument`: pattern `name`, or the pattern swatch `swatch`, of the open document
/// `sourceDocument` in the active document, with the resources its art uses, as a drop of art from
/// that document brings them (`edit.dropSelection`): its colors stay apart from other colors with
/// their names, and convert as the color settings say. The pattern and the swatch the document
/// already has are used. The source document is not changed.
fn pattern_add_from_document(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "pattern.addFromDocument";
    let uid = u64_req(p, "sourceDocument", C)?;
    let given = (text_param(p, "name", C)?, text_param(p, "swatch", C)?);
    let src = s.documents().iter().find(|d| d.uid == uid).map(|d| Arc::clone(&d.doc));
    let src = src.ok_or_else(|| bad(C, "the document the pattern came from is no longer open"))?;
    // The swatch the document gets: the source's, or one named after its pattern.
    let wanted = match given {
        (Some(name), None) => Swatch { name: name.to_string(), paint: pattern_paint(name), global: false, spot: false },
        (None, Some(n)) => src.swatch(n).cloned().ok_or_else(|| bad(C, format!("no swatch `{n}` in the document it came from")))?,
        _ => return Err(bad(C, "give either name or swatch")),
    };
    let Paint::Pattern { pattern: name, xf } = &wanted.paint else {
        return Err(bad(C, format!("swatch `{}` is not a pattern swatch", wanted.name)));
    };
    if src.pattern(name).is_none() {
        return Err(bad(C, format!("no pattern `{name}` in the document it came from")));
    }
    // Typing in progress is its own undo step and is in the document the pattern goes into.
    super::variablecmds::settle_typing(s)?;
    let st = s.doc()?;
    let mut d = (*st.doc).clone();
    let (target, mut added) = if st.uid == uid {
        (name.clone(), false)
    } else {
        let mut clip = patternlib::gather(&src, name);
        clip.source_doc = Some(uid);
        clip.source_profiles = Some(super::colormgmt::effective_profiles(&src));
        clip.type_measured = src.type_measured.clone();
        clip.source_canvas = src.canvas;
        // Before the colors are converted, which copies the mask of each object.
        clip.check_paste_masks(st, 1)?;
        let (converted, _) = super::colormgmt::paste_profiles(&clip, &d, None, true, false);
        let imported = converted.as_ref().unwrap_or(&clip).import_into(&mut d, &SwatchChoices::add_all(), false)?;
        (patternlib::imported_name(&imported, name), imported.added != 0)
    };
    let paint = Paint::Pattern { pattern: target.clone(), xf: *xf };
    // The import makes an unplaced swatch with its name for a pattern it adds; one with a placement or a name of its
    // own takes its place.
    let own = pattern_paint(&target);
    if (paint != own || wanted.name != *name) && !st.doc.swatches_iter().any(|w| w.paint == own) {
        d.swatches.retain(|w| w.paint != own);
    }
    let swatch = match super::swatchlib::library_pattern_swatch(&d, &wanted, &target) {
        Some(swatch) => swatch,
        None => {
            added = true;
            let swatch = d.free_swatch_name(if wanted.name == *name { &target } else { &wanted.name });
            d.swatches.push(Swatch { name: swatch.clone(), paint, ..wanted });
            swatch
        }
    };
    if added {
        s.edit("Add to Swatches", |doc, _| {
            *doc = d;
            // `edit` cleared these in the document `d` replaces.
            doc.clear_checked_templates();
            Ok(())
        })?;
    }
    Ok(json!({ "name": target, "swatch": swatch, "added": added }))
}

/// What a piece of art uses by name, for [`paints_pattern`].
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Uses<'a> {
    Symbol(&'a str),
    Pattern(&'a str),
    GraphDesign(&'a str),
    Brush(&'a str),
}

/// Does `art` paint pattern `name`, itself or through the symbols (of its instances and of the
/// inline graphics in its type, and those mapped onto its 3D effects), patterns, graph designs and
/// brushes it uses? The appearance of a type path counts with its type. A graph's stored series and
/// label paints count, since its marks and labels take them each time it is drawn again.
fn paints_pattern(d: &Document, art: &[Arc<Node>], name: &str) -> bool {
    // Read only when a stroke has a brush: every edit of a tile's art asks this.
    let brushes = std::cell::LazyCell::new(|| vectorcraft_brush::library(d));
    // What was already looked into, and the art left to look at.
    let mut seen: HashSet<Uses> = HashSet::new();
    let mut left: Vec<&Node> = art.iter().map(|a| &**a).collect();
    // The art of the opacity masks looked at.
    let mut masks = HashSet::new();
    while let Some(n) = left.pop() {
        let mut used = vec![];
        walk_with_masks_once(n, &mut masks, &mut |c| {
            match &c.kind {
                NodeKind::SymbolInstance { symbol, .. } => used.push(Uses::Symbol(symbol.as_str())),
                // The symbol of every inline graphic in type counts, overset or not.
                NodeKind::Text(t) => used.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|a| Uses::Symbol(a.symbol.as_str()))),
                _ => {}
            }
            let type_path = if let NodeKind::Text(t) = &c.kind { t.type_path_appearance() } else { None };
            for look in std::iter::once(&*c.appearance).chain(type_path) {
                for it in &look.items {
                    if let vectorcraft_doc::AppearanceItem::Stroke(sk) = it
                        && let Some(b) = &sk.brush
                    {
                        used.push(Uses::Brush(b.as_str()));
                    }
                }
                for graphic in vectorcraft_render::effects::appearance_graphic_symbols(look) {
                    used.extend(d.symbols.iter().find(|x| x.name == graphic).map(|x| Uses::Symbol(x.name.as_str())));
                }
            }
            for p in node_paints(c).chain(override_paints(c)).chain(graph_paints(c)) {
                if let Paint::Pattern { pattern, .. } = p {
                    used.push(Uses::Pattern(pattern.as_str()));
                }
            }
            if let Some(g) = c.extras().graph.as_deref() {
                used.extend(g.series_markers.iter().flatten().map(|m| Uses::GraphDesign(m.as_str())));
                used.extend(g.series_columns.iter().flatten().map(|c| Uses::GraphDesign(c.design.as_str())));
            }
        });
        for u in used {
            if u == Uses::Pattern(name) {
                return true;
            }
            if !seen.insert(u) {
                continue;
            }
            match u {
                Uses::Symbol(symbol) => left.extend(d.symbols.iter().find(|x| x.name == symbol).map(|x| &*x.art)),
                Uses::Pattern(pattern) => left.extend(d.pattern(pattern).into_iter().flat_map(|x| x.art.iter().map(|a| &**a))),
                Uses::GraphDesign(design) => left.extend(d.graph_designs.iter().find(|x| x.name == design).map(|x| &*x.art)),
                Uses::Brush(brush) => left.extend(brushes.iter().filter(|x| x.name == brush).flat_map(|x| x.art())),
            }
        }
    }
    false
}

/// The tile art on the editing layer `layer`, as Done stores it: the layer's objects without the
/// ruler guides on the layer and on its sublayers. `None` when `d` has no such layer.
fn edited_tile_art(d: &Document, layer: NodeId) -> Option<Vec<Arc<Node>>> {
    let mut layer = d.node(layer)?.clone();
    layer.strip_ruler_guides();
    layer.children().cloned()
}

/// Does the tile art being edited in `d` paint the pattern it is the tile of ([`paints_pattern`])?
/// Only what Done stores counts ([`edited_tile_art`]), not the editing layer's own appearance.
fn tile_paints_itself(d: &Document) -> bool {
    let Some(pe) = &d.pattern_edit else { return false };
    edited_tile_art(d, pe.layer).is_some_and(|art| paints_pattern(d, &art, &pe.pattern))
}

/// Refuse the edit from `before` to `d` when it makes the tile art being edited paint its own
/// pattern, which would draw without end. Opening a pattern whose stored tile already does so, and
/// editing that tile, are not refused, so the paint can be taken out.
pub(crate) fn check_edited_tile(before: &Document, d: &Document) -> Result<()> {
    let same_edit = before.pattern_edit.as_ref().zip(d.pattern_edit.as_ref()).is_some_and(|(was, now)| was.layer == now.layer);
    if same_edit && tile_paints_itself(d) && !tile_paints_itself(before) {
        return Err(EngineError::Other("a pattern can't paint its own tile".into()));
    }
    Ok(())
}

/// Leave pattern editing mode, discarding the changes (`object.pattern.cancel`). An existing
/// pattern gets its definition back, its name included when Pattern Options renamed it while it was
/// edited and no other pattern, swatch or color group has taken that name since. A new pattern is
/// removed with its swatches, and every paint of it left in the document and in the fill, stroke
/// and appearance new art takes becomes no paint ([`forget_patterns`]).
fn pattern_cancel(s: &mut Session, _: &Value) -> Result<Value> {
    let changed = s.edit("Cancel Pattern Editing", |d, sel| {
        let (pe, _) = leave_edit(d, sel)?;
        match pe.original {
            Some(mut orig) => {
                if orig.name != pe.pattern && (d.pattern(&orig.name).is_some() || swatch_name_clash(d, &pe.pattern, &orig.name)) {
                    orig.name = pe.pattern.clone();
                }
                let back = (orig.name != pe.pattern).then(|| orig.name.clone());
                if let Some(def) = d.pattern_mut(&pe.pattern) {
                    *def = orig;
                }
                if let Some(old) = &back {
                    rename_pattern_uses(d, &pe.pattern, old);
                }
                Ok(back.map(|old| (pe.pattern, Some(old))))
            }
            None => {
                forget_patterns(d, std::slice::from_ref(&pe.pattern));
                Ok(Some((pe.pattern, None)))
            }
        }
    })?;
    after_edit_mode(s, None)?;
    if let Some((name, to)) = changed {
        map_new_art_paints(s, &mut pattern_paints(&name, to.as_deref()))?;
    }
    ok()
}

/// A [`PaintFn`] that puts a paint of pattern `to` in place of each paint of pattern `name`, with
/// its placement kept, or no paint for `to` `None`.
fn pattern_paints<'a>(name: &'a str, to: Option<&'a str>) -> impl FnMut(&Paint) -> Option<Paint> + 'a {
    move |p| match p {
        Paint::Pattern { pattern, xf } if pattern == name => Some(match to {
            Some(n) => Paint::Pattern { pattern: n.to_string(), xf: *xf },
            None => Paint::None,
        }),
        _ => None,
    }
}

/// A [`PaintFn`] that puts no paint in place of each paint of the patterns `names`.
fn no_pattern_paints(names: &HashSet<&str>) -> impl FnMut(&Paint) -> Option<Paint> {
    move |p| matches!(p, Paint::Pattern { pattern, .. } if names.contains(pattern.as_str())).then_some(Paint::None)
}

/// Remove the patterns `names` from `d`: their definitions and every swatch, grouped or not, whose
/// paint is one of them. Every paint of them left anywhere in the document (the art, opacity masks,
/// type, symbol definitions, graph designs, graphs' stored series and label paints, other patterns'
/// tiles, graphic and character styles and the art of brushes) becomes no paint. Returns the number of such paints.
fn forget_patterns(d: &mut Document, names: &[String]) -> usize {
    let names: HashSet<&str> = names.iter().map(String::as_str).collect();
    d.patterns.retain(|p| !names.contains(p.name.as_str()));
    let is_one = |sw: &vectorcraft_color::Swatch| matches!(&sw.paint, Paint::Pattern { pattern, .. } if names.contains(pattern.as_str()));
    d.swatches.retain(|sw| !is_one(sw));
    for g in &mut d.swatch_groups {
        g.swatches.retain(|sw| !is_one(sw));
    }
    super::swatch::map_all_paints(d, &mut no_pattern_paints(&names))
}

/// Apply `f` to the fill and stroke new art takes and to the paints of its template appearance. A
/// change is recorded with the step just made, so Undo and Redo put these paints back with the
/// document.
fn map_new_art_paints(s: &mut Session, f: &mut PaintFn) -> Result<()> {
    let start = super::colormgmt::new_art_colors_before(s)?;
    let old = s.paint.clone();
    let pd = &mut s.paint;
    let template = pd.appearance.iter_mut().flat_map(|a| a.items.iter_mut()).map(|it| match it {
        vectorcraft_doc::AppearanceItem::Fill(f) => &mut f.paint,
        vectorcraft_doc::AppearanceItem::Stroke(s) => &mut s.paint,
    });
    for p in [&mut pd.fill, &mut pd.stroke].into_iter().chain(template) {
        if let Some(q) = f(p) {
            *p = q;
        }
    }
    if s.paint != old {
        super::colormgmt::record_new_art_colors(s, start)?;
        // The step takes the paints the command finally leaves, after the selection's appearance
        // is inherited.
        let st = s.doc()?;
        if st.interaction.is_none() {
            let uid = st.uid;
            s.batch_paint_docs.push(uid);
        }
    }
    Ok(())
}

fn pattern_save_copy(s: &mut Session, p: &Value) -> Result<Value> {
    let wanted = text_param(p, "name", "object.pattern.saveCopy")?.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    let name = s.edit("Save a Copy", |d, _| {
        let pe = d.pattern_edit.clone().ok_or_else(|| EngineError::Other("not in pattern editing mode".into()))?;
        let mut def = d.pattern(&pe.pattern).cloned().ok_or_else(|| EngineError::Other("pattern missing".into()))?;
        let art = edited_tile_art(d, pe.layer).unwrap_or_default();
        let name = unique_pattern_name(d, wanted.as_deref().unwrap_or(&format!("{} copy", pe.pattern.trim())));
        def.name = name.clone();
        def.art = copies(d, &art);
        if def.size_tile_to_art {
            def.fit_tile_to_art(d);
        }
        add_pattern(d, def);
        Ok(name)
    })?;
    Ok(json!({ "name": name }))
}

/// The size `pattern.options` gives a tile that is `tile` now, for its `width` and `height`
/// params: a missing one keeps its side. With `proportional`, the other side scales with the given
/// one so the tile keeps its proportions; with both given, the width wins, as in
/// `object.setBounds`. A tile with a side that is not a positive number has no proportions to
/// keep, so its other side is kept or taken as given.
fn tile_size(tile: Rect, width: Option<f64>, height: Option<f64>, proportional: bool) -> (f64, f64) {
    let (w0, h0) = (tile.width(), tile.height());
    let usable = |v: f64| v.is_finite() && v > 0.0;
    match (proportional, width, height) {
        // Divide first: `h0 * w` overflows for a large but finite width the quotient keeps.
        (true, Some(w), _) if usable(h0 * (w / w0)) => (w, h0 * (w / w0)),
        (true, None, Some(h)) if usable(w0 * (h / h0)) => (w0 * (h / h0), h),
        _ => (width.unwrap_or(w0), height.unwrap_or(h0)),
    }
}

fn pattern_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "pattern.options";
    let name = match text_param(p, "name", C)? {
        Some(n) => n.to_string(),
        None => editing(s).map(|e| e.pattern.clone()).ok_or_else(|| bad(C, "give `name` (or edit a pattern)"))?,
    };
    let cur = s.doc()?.doc.pattern(&name).cloned().ok_or_else(|| bad(C, format!("no pattern `{name}`")))?;
    let tt = tile_type_param(p, C, cur.tile_type)?;
    check_numbers(p, &["width", "height", "hSpacing", "vSpacing", "copies", "dimCopies"], C)?;
    check_switches(p, &["sizeTileToArt", "moveTileWithArt", "showTileEdge", "showSwatchBounds"], C)?;
    let proportional = switch_or(p, "proportional", false, C)?;
    let num = |k: &str| p.get(k).and_then(Value::as_f64);
    for k in ["width", "height"] {
        if num(k).is_some_and(|v| !(v.is_finite() && v > 0.0)) {
            return Err(bad(C, format!("{k} must be > 0")));
        }
    }
    let new_name = text_param(p, "newName", C)?.map(str::trim).filter(|n| !n.is_empty() && *n != name).map(str::to_string);
    if let Some(n) = &new_name {
        let d = &s.doc()?.doc;
        if d.pattern(n).is_some() {
            return Err(bad(C, format!("a pattern named `{n}` exists")));
        }
        if swatch_name_clash(d, &name, n) {
            return Err(bad(C, format!("a swatch or color group named `{n}` exists")));
        }
    }
    let overlap = match p.get("overlap") {
        None | Some(Value::Null) => cur.overlap,
        Some(o) if o.is_object() => Overlap {
            right_in_front: overlap_side(o, "h", ["left", "right"], cur.overlap.right_in_front, C)?,
            bottom_in_front: overlap_side(o, "v", ["top", "bottom"], cur.overlap.bottom_in_front, C)?,
        },
        Some(got) => {
            let (path, expected) = ("overlap", "an object");
            return Err(bad(C, format!("`{path}` must be {expected}, not {got}")));
        }
    };
    let edit_layer = editing(s).filter(|e| e.pattern == name).map(|e| e.layer);
    let out_name = new_name.clone().unwrap_or(name.clone());
    // While editing, the tile art is the edit layer's.
    let live_art = |d: &Document| edit_layer.and_then(|l| edited_tile_art(d, l));
    let apply = |def: &mut PatternDef, d: &Document| {
        def.tile_type = tt;
        def.overlap = overlap;
        if let Some(v) = num("hSpacing") {
            def.h_spacing = v;
        }
        if let Some(v) = num("vSpacing") {
            def.v_spacing = v;
        }
        if let Some(v) = p.get("sizeTileToArt").and_then(Value::as_bool) {
            def.size_tile_to_art = v;
        }
        if let Some(v) = p.get("moveTileWithArt").and_then(Value::as_bool) {
            def.move_tile_with_art = v;
        }
        if let Some(v) = num("copies") {
            def.copies = (v as u32).clamp(1, 15) | 1;
        }
        if let Some(v) = num("dimCopies") {
            def.dim_copies = v.clamp(0.0, 100.0) as f32;
        }
        if let Some(v) = p.get("showTileEdge").and_then(Value::as_bool) {
            def.show_tile_edge = v;
        }
        if let Some(v) = p.get("showSwatchBounds").and_then(Value::as_bool) {
            def.show_swatch_bounds = v;
        }
        if def.size_tile_to_art {
            let saved = std::mem::take(&mut def.art);
            def.art = live_art(d).unwrap_or_else(|| saved.clone());
            def.fit_tile_to_art(d);
            def.art = saved;
        } else if num("width").is_some() || num("height").is_some() {
            let c = def.tile.center();
            def.tile = Rect::from_center_size(c, tile_size(def.tile, num("width"), num("height"), proportional));
        }
    };
    // Options that change nothing leave the document and its undo history as they are.
    let mut next = cur.clone();
    apply(&mut next, &s.doc()?.doc);
    if next == cur && new_name.is_none() {
        return Ok(json!({ "name": out_name }));
    }
    s.edit("Pattern Options", |d, _| {
        let missing = || EngineError::Other("pattern missing".into());
        let mut next = d.pattern(&name).cloned().ok_or_else(missing)?;
        apply(&mut next, d);
        let def = d.pattern_mut(&name).ok_or_else(missing)?;
        *def = next;
        if let Some(nn) = &new_name {
            def.name = nn.clone();
            rename_pattern_uses(d, &name, nn);
        }
        Ok(())
    })?;
    if let Some(nn) = &new_name {
        map_new_art_paints(s, &mut pattern_paints(&name, Some(nn)))?;
    }
    Ok(json!({ "name": out_name }))
}

/// The tile art's objects (the editing layer's, ruler guides aside) while `d` edits a pattern that
/// has Move Tile with Art on, with the pattern's name.
fn moving_tile_art(d: &Document) -> Option<(String, Vec<Arc<Node>>)> {
    let pe = d.pattern_edit.as_ref()?;
    if !d.pattern(&pe.pattern).is_some_and(|p| p.move_tile_with_art) {
        return None;
    }
    Some((pe.pattern.clone(), edited_tile_art(d, pe.layer)?))
}

/// Before a move: the bounds of the tile art for [`move_tile_with_art`], `None` unless `d` edits a
/// pattern with Move Tile with Art on.
pub(crate) fn tile_art_bounds(d: &Document) -> Option<Rect> {
    moving_tile_art(d).and_then(|(_, art)| nodes_bounds_with(&art, d))
}

/// Move Tile with Art: after a move of `moved` that takes every object of the tile art (a group
/// counting when all of its objects moved), the tile moves by as much as the art did, measured from
/// its bounds `before` the move (objects aligned to the pixel grid snap back to it). A move of only
/// some of the art leaves the tile where it is.
pub(crate) fn move_tile_with_art(d: &mut Document, moved: &[NodeId], before: Rect) {
    let Some((name, art)) = moving_tile_art(d) else { return };
    let moved: std::collections::HashSet<NodeId> = moved.iter().copied().collect();
    // An object moves whole when it moved, or when every object in it did (a group whose members
    // were selected and moved one by one).
    fn whole(n: &Node, moved: &std::collections::HashSet<NodeId>) -> bool {
        moved.contains(&n.id) || n.children().is_some_and(|ch| !ch.is_empty() && ch.iter().all(|c| whole(c, moved)))
    }
    if art.is_empty() || !art.iter().all(|c| whole(c, &moved)) {
        return;
    }
    let Some(after) = nodes_bounds_with(&art, d) else { return };
    let by = after.origin() - before.origin();
    if (by.x != 0.0 || by.y != 0.0)
        && let Some(def) = d.pattern_mut(&name)
    {
        def.tile = def.tile + by;
    }
}

/// Side `side` of the `overlap` object `o` gives `cmd`: true for the second of `names`, false for the
/// first, `current` when `o` leaves it out or gives null. Any other value is an error.
fn overlap_side(o: &Value, side: &str, names: [&str; 2], current: bool, cmd: &str) -> Result<bool> {
    match o.get(side) {
        None | Some(Value::Null) => Ok(current),
        Some(Value::String(v)) if names.contains(&v.as_str()) => Ok(v == names[1]),
        Some(_) => {
            let key = format!("overlap.{side}");
            Err(bad(cmd, format!("`{key}` must be one of {}", names.join(", "))))
        }
    }
}

/// Is `new` taken for pattern `old` by a swatch or a color group (they share one namespace,
/// [`Document::swatch_name_taken`])? It is free when the swatches named `new` are one or more
/// swatches of the pattern and none of the pattern's swatches is named `old` (those take the new
/// name in [`rename_pattern_uses`]).
fn swatch_name_clash(d: &Document, old: &str, new: &str) -> bool {
    let own = |w: &vectorcraft_color::Swatch| pattern_name(&w.paint).is_some_and(|p| p == old);
    let mut holders = d.swatches_iter().filter(|w| w.name == new).peekable();
    let only_own = holders.peek().is_some() && holders.all(own);
    d.swatch_name_taken(new) && (!only_own || d.swatches_iter().any(|w| w.name == old && own(w)))
}

/// Rename a pattern in swatches, paints and the edit record. Of the swatches named `old`, only the
/// pattern's own take the new name. The paints are renamed wherever [`forget_patterns`] clears them.
pub(crate) fn rename_pattern_uses(d: &mut Document, old: &str, new: &str) {
    for sw in d.swatches_iter_mut() {
        if sw.name == old && pattern_name(&sw.paint).is_some_and(|p| p == old) {
            sw.name = new.to_string();
        }
    }
    if let Some(pe) = &mut d.pattern_edit
        && pe.pattern == old
    {
        pe.pattern = new.to_string();
    }
    super::swatch::map_all_paints(d, &mut pattern_paints(old, Some(new)));
}

fn pattern_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "pattern.delete";
    let names = super::swatch::names_param(p, C)?;
    let d = &s.doc()?.doc;
    let held: HashSet<&str> = d.patterns.iter().map(|x| x.name.as_str()).collect();
    if let Some(name) = names.iter().find(|n| !held.contains(n.as_str())) {
        return Err(bad(C, format!("no pattern `{name}`")));
    }
    if editing(s).is_some_and(|e| names.contains(&e.pattern)) {
        return Err(bad(C, "finish editing the pattern first"));
    }
    let n = s.edit("Delete Pattern", |d, _| Ok(forget_patterns(d, &names)))?;
    map_new_art_paints(s, &mut no_pattern_paints(&names.iter().map(String::as_str).collect()))?;
    Ok(json!({ "unpainted": n }))
}

fn pattern_list(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let pats: Vec<Value> = st
        .doc
        .patterns
        .iter()
        .map(|p| {
            json!({
                "name": p.name,
                "tileType": p.tile_type.id(),
                "brickOffset": match p.tile_type { TileType::BrickByRow { offset } | TileType::BrickByColumn { offset } => offset, _ => 0.5 },
                "tile": [p.tile.x0, p.tile.y0, p.tile.width(), p.tile.height()],
                "width": p.tile.width(),
                "height": p.tile.height(),
                "hSpacing": p.h_spacing,
                "vSpacing": p.v_spacing,
                "sizeTileToArt": p.size_tile_to_art,
                "moveTileWithArt": p.move_tile_with_art,
                "overlap": {"h": if p.overlap.right_in_front { "right" } else { "left" }, "v": if p.overlap.bottom_in_front { "bottom" } else { "top" }},
                "copies": p.copies,
                "dimCopies": p.dim_copies,
                "showTileEdge": p.show_tile_edge,
                "showSwatchBounds": p.show_swatch_bounds,
                "artCount": p.art.len(),
            })
        })
        .collect();
    let editing = st.doc.pattern_edit.as_ref().map(|e| json!({"name": e.pattern, "layer": e.layer.0}));
    Ok(json!({ "patterns": pats, "editing": editing }))
}

fn pattern_transform(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "pattern.transform";
    let m = matrix_param(p, "matrix").ok_or_else(|| bad(C, "missing `matrix` [a,b,c,d,e,f]"))?;
    let ids = targets(s, p)?;
    if ids.is_empty() {
        return Err(bad(C, "nothing selected"));
    }
    // When every object comes out as it was, the document and its undo history stay as they are.
    let n = super::colorcmds::edit_if_changed(s, "Transform Patterns", |before, d| {
        // An object given twice, or with a group that holds it, moves its tiles once.
        let moves: Vec<(NodeId, Affine)> = outermost_once(d, ids).into_iter().map(|id| (id, m)).collect();
        let paths = d.index_paths(moves.iter().map(|(id, _)| *id));
        let count: usize = paths.values().filter_map(|p| before.node_at(p)).map(pattern::count_patterned_with_linked_masks).sum();
        // On type with a transform of its own, the identity would still move tiles by a rounding error.
        if m == Affine::IDENTITY {
            return Ok((count, false));
        }
        for path in paths.values() {
            if let Some(n) = d.node_mut_at(path) {
                pattern::transform_patterns_only(n, m);
            }
        }
        transform_character_tiles(d, &moves);
        // Generated art without a pattern keeps the transform for the art it draws next.
        let changed = paths.values().any(|p| before.node_at(p) != d.node_at(p));
        Ok((count, changed))
    })?;
    Ok(json!({ "count": n }))
}

// ---------- Repeat ----------

/// A compound assembles paths from direct members and cannot draw a Repeat, and an Intertwine group
/// can't hold one. Wrapping uses the last root's parent, which must be checked before removing any
/// members.
pub(super) fn check_repeat_parent(doc: &Document, roots: &[NodeId], command: &str) -> Result<()> {
    let parent = roots.last().and_then(|id| doc.parent_of(*id));
    if parent.and_then(|id| doc.node(id)).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })) {
        return Err(bad(command, "a Repeat cannot be placed inside a compound path"));
    }
    if parent.is_some_and(|id| vectorcraft_tools::intertwine::in_intertwine(doc, id)) {
        return Err(bad(command, "a Repeat can't be intertwined"));
    }
    Ok(())
}

/// Make a repeat from the selection, or switch the selected repeat's kind unless nesting is requested.
fn make_repeat(s: &mut Session, p: &Value, cmd: &str, label: &str, make: impl Fn(Vec<Arc<Node>>) -> RepeatSpec) -> Result<Value> {
    let existing = selected_repeats(s);
    let nest = switch_or(p, "nest", false, cmd)?;
    if !nest
        && ids_param(p, "ids", cmd)?.is_none()
        && let [r] = existing.as_slice()
    {
        let r = *r;
        if is_repeater(s, r) {
            return Err(bad(cmd, "release the Repeater first: its boundary would be repeated with its shapes"));
        }
        s.edit(label, |d, _| {
            let n = d.node_mut(r).ok_or(EngineError::NoNode(r))?;
            if let NodeKind::Repeat(spec) = &mut n.kind {
                spec.kind = make(spec.source.clone()).kind;
            }
            Ok(())
        })?;
        return Ok(json!({ "id": r.0 }));
    }
    let roots = roots(s, p, cmd)?;
    if roots.is_empty() {
        return Err(EngineError::Other("select the art to repeat".into()));
    }
    check_repeat_parent(&s.doc()?.doc, &roots, cmd)?;
    let id = s.edit(label, |d, sel| {
        let id = d.alloc_id();
        super::textwrap::wrap_objects(d, &roots, |nodes| {
            let mut repeat = Node::new(id, NodeKind::Repeat(make(nodes)));
            repeat.gather_text_wrap();
            repeat
        })?;
        sel.set([id]);
        Ok(id)
    })?;
    Ok(json!({ "id": id.0 }))
}

fn repeat_radial(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.repeat.radial";
    check_numbers(p, &["instances", "radius"], C)?;
    let n = f64_or(p, "instances", 8.0);
    if !(1.0..=1000.0).contains(&n) {
        return Err(bad(C, "instances must be 1..1000"));
    }
    let radius = p.get("radius").and_then(Value::as_f64);
    if radius.is_some_and(|r| r < 0.0) {
        let key = "radius";
        return Err(bad(C, format!("`{key}` must be a number not below 0")));
    }
    make_repeat(s, p, C, "Radial Repeat", |src| RepeatSpec::radial(src, n as u32, radius))
}

/// The rows or columns `p` gives a grid repeat for `key`, a whole number from 1 to 500; `None` when it
/// is left out. A saved step's number is cut to a whole one and moved into the range.
fn grid_count(p: &Value, key: &str, cmd: &str) -> Result<Option<u32>> {
    if super::given(p, key).is_none() {
        return Ok(None);
    }
    let n = super::number_or(p, key, 1.0, cmd)?;
    if n.fract() != 0.0 && !super::is_reading_saved_step() {
        return Err(bad(cmd, format!("`{key}` must be a whole number from 1 to 500, not {n}")));
    }
    Ok(Some(super::in_range(n.trunc(), key, (1.0, 500.0), cmd)? as u32))
}

fn repeat_grid(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.repeat.grid";
    check_numbers(p, &["hSpacing", "vSpacing", "rows", "cols"], C)?;
    let (hs, vs) = (p.get("hSpacing").and_then(Value::as_f64), p.get("vSpacing").and_then(Value::as_f64));
    let (rows, cols) = (grid_count(p, "rows", C)?, grid_count(p, "cols", C)?);
    make_repeat(s, p, C, "Grid Repeat", |src| {
        let b = vectorcraft_doc::live::nodes_bounds(&src).unwrap_or(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut r = RepeatSpec::grid(src, hs.unwrap_or(b.width() / 4.0), vs.unwrap_or(b.height() / 4.0));
        if let RepeatKind::Grid { rows: rr, cols: cc, .. } = &mut r.kind {
            *rr = rows.unwrap_or(*rr);
            *cc = cols.unwrap_or(*cc);
        }
        r
    })
}

fn repeat_mirror(s: &mut Session, p: &Value) -> Result<Value> {
    check_numbers(p, &["angle", "offset"], "object.repeat.mirror")?;
    let angle = f64_or(p, "angle", 90.0);
    let offset = f64_or(p, "offset", 10.0);
    make_repeat(s, p, "object.repeat.mirror", "Mirror Repeat", |src| RepeatSpec::mirror(src, angle, offset))
}

/// Does Release leave each Repeater's boundary unselected, selecting only its shapes
/// (`selectShapesOnly` param, else General › Repeat › Select Only the Shapes When Releasing a
/// Repeater)? Noted in the journal, so a replay selects the same objects whatever the preference
/// is at the time. A saved step without `selectShapesOnly` was recorded before the preference
/// existed, so it selects the boundary too, as it did then.
fn selects_shapes_only(s: &mut Session, p: &Value) -> Result<bool> {
    let default = s.prefs.repeater_release_selects_shapes && !s.replaying();
    let on = switch_or(p, "selectShapesOnly", default, "object.repeat.release")?;
    s.note_journal("selectShapesOnly", json!(on));
    Ok(on)
}

fn repeat_release(s: &mut Session, p: &Value) -> Result<Value> {
    let shapes_only = selects_shapes_only(s, p)?;
    let reps = repeat_targets(s, p, "object.repeat.release")?;
    // The last Repeater released, with its settings as they are before the edit takes it apart.
    let remembered = super::repeater::last::of(s, &reps);
    let release = |d: &mut Document, sel: &mut Selection| {
        let before = d.clone();
        let mut out = vec![];
        let mut selected = vec![];
        let mut released = Beside::replacing(d, &reps);
        for r in &reps {
            let Some(n) = d.node(*r).cloned() else { continue };
            let art = n.children().into_iter().flatten().map(|c| (**c).clone()).collect();
            let art = super::live::carry_look(d, &n, art);
            out.extend(art.iter().map(|c| c.id));
            match &n.kind {
                // The shapes keep their ids, in the group that carries the Repeater's look too.
                NodeKind::Repeat(spec) if shapes_only && spec.boundary().is_some() => selected.extend(spec.repeated().iter().map(|c| c.id)),
                _ => selected.extend(art.iter().map(|c| c.id)),
            }
            released.put(d, *r, art)?;
        }
        released.finish(d)?;
        super::intertwine::fit_freed_wraps(&before, d, out.iter().copied())?;
        sel.set(selected);
        Ok(out)
    };
    let (ids, wrap_dropped) = with_dropped(|| s.edit_keeping_template_sources("Release Repeat", &reps, release))?;
    super::repeater::last::remember(s, remembered);
    let mut reply = ids_json(&ids);
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

fn repeat_targets(s: &Session, p: &Value, command: &str) -> Result<Vec<NodeId>> {
    let ids = super::ids_param(p, "ids", command)?.unwrap_or_else(|| selected_repeats(s));
    if ids.is_empty() {
        return Err(bad(command, "select a Repeat"));
    }
    editable_repeats(s, ids, command)
}

/// `ids` without duplicates, or an error when one is not an editable Repeat or lies in another.
pub(super) fn editable_repeats(s: &Session, mut ids: Vec<NodeId>, command: &str) -> Result<Vec<NodeId>> {
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(*id));
    let doc = &s.doc()?.doc;
    let editable = doc.editable();
    for id in &ids {
        if !doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Repeat(_))) {
            return Err(bad(command, "each target must be a Repeat"));
        }
        if !editable(*id) {
            return Err(bad(command, "each target must be editable"));
        }
        if doc.ancestry(*id).is_some_and(|ancestors| ancestors.iter().any(|a| a != id && seen.contains(a))) {
            return Err(bad(command, "Repeat targets must not contain one another"));
        }
    }
    Ok(ids)
}

fn repeat_expand(s: &mut Session, p: &Value) -> Result<Value> {
    /// The Repeats expanded, those left as they are, and the sampled instances that stay linked.
    type Expanded = (Vec<NodeId>, Vec<NodeId>, Vec<NodeId>);
    let reps = repeat_targets(s, p, "object.repeat.expand")?;
    let expand = |d: &mut Document, sel: &mut Selection, placed: &mut HashSet<NodeId>| -> Result<Expanded> {
        let before = d.clone();
        let (reps, left) = before_expanding(d, &reps)?;
        let mut work = RepeatExpansion::new(placed);
        d.keep_envelope_sources_each(&reps, |d, id| work.replace(d, id, false))?;
        super::intertwine::fit_expanded_wraps(&before, d, &reps)?;
        sel.set(reps.iter().copied());
        Ok((reps, left, work.into_linked()))
    };
    let ((reps, left, linked), wrap_dropped) = with_dropped(|| s.edit_with_placed_backdrops("Expand Repeat", expand))?;
    let mut reply = ids_json(&reps);
    report_linked_sampled_symbols(&mut reply, &linked);
    report_left_because(&mut reply, &left, LEFT_AS_THEY_ARE);
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

pub(super) fn report_linked_sampled_symbols(reply: &mut Value, ids: &[NodeId]) {
    if !ids.is_empty() {
        let warning = "Sampled symbol copies in perspective, in a clipping path, in an envelope, in a group whose fill or stroke would \
                       paint them, or with visible fill or stroke effects remain linked.";
        reply["linkedSampledSymbols"] = json!(ids.iter().map(|id| id.0).collect::<Vec<_>>());
        reply["warning"] = json!(warning);
        reply["warningDetails"] = json!([warning]);
    }
}

/// Object › Expand: replace all Repeats below the selected roots with their placed copies, but those in
/// `kept`, which gets the objects in the copies that stay as they are too. Without `kept`, Expand
/// refuses such objects. The Repeats in `enveloped` are left to the envelopes around them, and it gets those
/// in the copies. Return the sampled instances that stay linked.
pub(super) fn expand_repeats(
    d: &mut Document,
    roots: &[NodeId],
    placed: &mut HashSet<NodeId>,
    kept: Option<&mut HashSet<NodeId>>,
    enveloped: &mut HashSet<NodeId>,
) -> Result<Vec<NodeId>> {
    fn gather(n: &Node, out: &mut Vec<NodeId>) {
        if pattern::is_repeat(n) {
            out.push(n.id);
        } else if let Some(children) = n.children() {
            for child in children {
                gather(child, out);
            }
        }
    }
    let mut reps = vec![];
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        gather(n, &mut reps);
    }
    let mut work = RepeatExpansion::new(placed);
    work.painting = kept.is_none();
    reps.retain(|id| !enveloped.contains(id));
    if let Some(kept) = &kept {
        reps.retain(|id| !kept.contains(id));
    }
    work.kept = kept.as_deref().cloned();
    d.keep_envelope_sources_each(&reps, |d, id| work.replace(d, id, true))?;
    enveloped.extend(work.left_to_envelopes.drain());
    if let (Some(kept), Some(all)) = (kept, work.kept.take()) {
        *kept = all;
    }
    Ok(work.into_linked())
}

fn repeat_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.repeat.options";
    let reps = selected_repeats(s);
    if reps.iter().any(|r| is_repeater(s, *r)) {
        return Err(bad(C, "a Repeater's options are set with object.repeater.options"));
    }
    let numbers = ["instances", "radius", "startAngle", "endAngle", "hSpacing", "vSpacing", "rows", "cols", "brickOffset", "angle"];
    check_numbers(p, &numbers, C)?;
    check_switches(p, &["reverseOverlap", "flipRows", "flipCols"], C)?;
    let num = |k: &str| p.get(k).and_then(Value::as_f64).filter(|v| v.is_finite());
    let flag = |k: &str| p.get(k).and_then(Value::as_bool);
    if num("instances").is_some_and(|n| !(1.0..=1000.0).contains(&n)) {
        return Err(bad(C, "instances must be 1..1000"));
    }
    let grid_type = match text_param(p, "gridType", C)? {
        Some(t) => Some(TileType::parse(t, num("brickOffset")).ok_or_else(|| bad(C, format!("unknown gridType `{t}`")))?),
        None => None,
    };
    let center = match p.get("center") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let key = "center";
            let [x, y] = finite_numbers::<2>(v).ok_or_else(|| bad(C, format!("{key} must be [x, y] with finite coordinates")))?;
            Some(Point::new(x, y))
        }
    };
    // Read before the edit, which ends typing in progress. Without a grid they are not read.
    let is_grid = |id: &NodeId| {
        let node = s.active().and_then(|st| st.doc.node(*id));
        node.is_some_and(|n| matches!(&n.kind, NodeKind::Repeat(spec) if matches!(spec.kind, RepeatKind::Grid { .. })))
    };
    let (new_rows, new_cols) = if reps.iter().any(is_grid) { (grid_count(p, "rows", C)?, grid_count(p, "cols", C)?) } else { (None, None) };
    s.edit("Repeat Options", |d, _| {
        for r in &reps {
            let Some(NodeKind::Repeat(spec)) = d.node_mut(*r).map(|n| &mut n.kind) else { continue };
            match &mut spec.kind {
                RepeatKind::Radial { instances, radius, center: c, reverse_overlap, start_angle, end_angle } => {
                    if let Some(v) = num("instances") {
                        *instances = v as u32;
                    }
                    if let Some(v) = num("radius") {
                        *radius = v.max(0.0);
                    }
                    if let Some(v) = flag("reverseOverlap") {
                        *reverse_overlap = v;
                    }
                    if let Some(v) = num("startAngle") {
                        *start_angle = v;
                    }
                    if let Some(v) = num("endAngle") {
                        *end_angle = v;
                    }
                    if let Some(v) = center {
                        *c = v;
                    }
                }
                RepeatKind::Grid { h_spacing, v_spacing, rows, cols, grid_type: gt, flip_rows, flip_cols } => {
                    if let Some(v) = num("hSpacing") {
                        *h_spacing = v;
                    }
                    if let Some(v) = num("vSpacing") {
                        *v_spacing = v;
                    }
                    if let Some(v) = new_rows {
                        *rows = v;
                    }
                    if let Some(v) = new_cols {
                        *cols = v;
                    }
                    if let Some(mut t) = grid_type {
                        // Without a `brickOffset` each brick grid keeps its own.
                        if num("brickOffset").is_none()
                            && let TileType::BrickByRow { offset: kept } | TileType::BrickByColumn { offset: kept } = *gt
                            && let TileType::BrickByRow { offset } | TileType::BrickByColumn { offset } = &mut t
                        {
                            *offset = kept;
                        }
                        *gt = t;
                    } else if let (Some(v), TileType::BrickByRow { offset } | TileType::BrickByColumn { offset }) = (num("brickOffset"), &mut *gt) {
                        *offset = v;
                    }
                    if let Some(v) = flag("flipRows") {
                        *flip_rows = v;
                    }
                    if let Some(v) = flag("flipCols") {
                        *flip_cols = v;
                    }
                }
                RepeatKind::Mirror { angle, center: c } => {
                    if let Some(v) = num("angle") {
                        *angle = v;
                    }
                    if let Some(v) = center {
                        *c = v;
                    }
                }
                // Refused above.
                RepeatKind::Repeater(_) => {}
            }
        }
        Ok(())
    })?;
    ok()
}

#[cfg(test)]
mod expansion_tests {
    use super::*;
    use craft_geom::{Affine, shapes};
    use vectorcraft_color::Color;
    use vectorcraft_doc::node::OpacityMask;
    use vectorcraft_doc::repeater::{BackdropMode, BackdropSample};
    use vectorcraft_doc::{Appearance, Symbol};
    use vectorcraft_flatten::testing::finish_copies;

    include!("../tests/support/cmd/patterncmds/expansion_tests.rs");

    /// The search for a pattern in art looks once at each of the opacity masks that objects share at 40 levels.
    #[test]
    fn a_pattern_is_found_below_deeply_shared_masks() {
        let square = |id: u64, paint: Paint| {
            let fill = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint));
            let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            Node::path(NodeId(id), path, Appearance { items: vec![fill], ..Default::default() })
        };
        let d = Document::new(100.0, 100.0);
        let found = [Paint::solid(Color::BLACK), pattern_paint("Dots")].map(|paint| {
            let art = (0..40).fold(Arc::new(square(1, paint)), |art, level| {
                let mask = OpacityMask { art, clip: true, invert: false, disabled: false, linked: true };
                let id = 2 + level * 3;
                let masked = |id: u64| Arc::new(square(id, Paint::solid(Color::BLACK)).with_mask(Some(Box::new(mask.clone()))));
                Arc::new(Node::group(NodeId(id), vec![masked(id + 1), masked(id + 2)]))
            });
            paints_pattern(&d, &[art], "Dots")
        });
        assert_eq!(found, [false, true]);
    }

    /// An envelope with a Repeat and an Intertwine becomes its art. The copy of the raised member stays
    /// marked in a compound shape, although the art is not in the document yet.
    #[test]
    fn a_nested_envelope_in_a_compound_shape_keeps_the_marks_on_raised_copies() {
        use vectorcraft_doc::live::{EnvelopeKind, WARP_NET};

        let square = |id: u64, x: f64| {
            Node::path(
                NodeId(id),
                shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            )
        };
        for (compound, marks) in [(true, 1), (false, 0)] {
            let mut back = square(1, 0.0);
            back.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, -5.0, 10.0, 15.0))));
            let woven = Node::new(NodeId(3), NodeKind::Intertwine { children: vec![Arc::new(back), Arc::new(square(2, 5.0))] });
            let repeat = Node::new(NodeId(5), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(square(4, 30.0))], 90.0, 5.0)));
            let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET };
            let envelope = NodeKind::Envelope {
                content: vec![Arc::new(woven), Arc::new(repeat)],
                kind: Box::new(warp),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            };
            let mut art = Node::group(NodeId(7), vec![Arc::new(Node::new(NodeId(6), envelope))]);
            art.extras_mut().compound_shape = compound;
            let mut doc = Document::new(100.0, 100.0);
            doc.raise_next_id(100);
            let mut placed = HashSet::new();
            RepeatExpansion::new(&mut placed).expand_nested(&mut doc, &mut art, "Expand").unwrap();
            let (mut live, mut clips, mut marked) = (0, 0, 0);
            art.walk(&mut |n| {
                live += usize::from(vectorcraft_doc::live::is_live(n));
                clips += usize::from(n.clips());
                marked += usize::from(n.extras().raised_copy);
            });
            assert_eq!((live, clips, marked), (0, 1, marks), "compound {compound}");
        }
    }

    #[test]
    fn a_tracked_sampled_instance_follows_its_materialized_root() {
        let mut doc = Document::new(100., 100.);
        let mut inst = sampled_instance(&mut doc);
        let original = inst.id;
        let mut tracked = HashMap::from([(original, original)]);
        finish_copies(&mut RepeatExpansion::new(&mut HashSet::new()), &mut doc, &mut inst, false, &mut tracked).unwrap();
        assert!(matches!(inst.kind, NodeKind::Path { .. }));
        assert_ne!(inst.id, original);
        assert_eq!(tracked[&original], inst.id);
    }

    /// The clipping path of a clip group among the copies keeps its sampled instance, and the art it
    /// clips does not. In an envelope both stay, in a clipping path or not.
    #[test]
    fn a_sampled_instance_that_clips_among_the_copies_stays_linked() {
        let mut doc = Document::new(100.0, 100.0);
        let clipping = sampled_instance(&mut doc);
        let mut clipped = clipping.clone();
        clipped.id = doc.alloc_id();
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clipping), Arc::new(clipped)]);
        group.set_clips(true);
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(group.clone())],
            kind: Box::new(vectorcraft_doc::live::EnvelopeKind::Warp {
                style: "arc".into(),
                bend: 50.0,
                h: 0.0,
                v: 0.0,
                horizontal: true,
                version: 0,
            }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Default::default(),
        };
        let mut envelope = Node::new(doc.alloc_id(), envelope);
        let mut clipping_envelope = envelope.clone();
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(group.clone())], 90.0, 0.0)));
        clipping_envelope.children_mut().unwrap()[0] = Arc::new(repeat);
        for art in [&mut group, &mut envelope] {
            finish_copies(&mut RepeatExpansion::new(&mut HashSet::new()), &mut doc, art, true, &mut HashMap::new()).unwrap();
        }
        let stays = |group: &Node| [0, 1].map(|i| matches!(group.children().unwrap()[i].kind, NodeKind::SymbolInstance { .. }));
        assert_eq!(stays(&group), [true, false]);
        assert_eq!(stays(&envelope.children().unwrap()[0]), [true, true]);

        let envelope_id = clipping_envelope.id;
        let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        let mut holder = Node::group(doc.alloc_id(), vec![Arc::new(clipping_envelope), Arc::new(art)]);
        holder.set_clips(true);
        let holder = doc.insert(doc.default_layer(), 0, holder).unwrap();
        let mut enveloped = HashSet::new();
        expand_repeats(&mut doc, &[holder], &mut HashSet::new(), Some(&mut HashSet::new()), &mut enveloped).unwrap();
        assert_eq!(enveloped, HashSet::new(), "the Repeat in a clipping path expands");
        let mut instances = 0;
        doc.node(envelope_id).unwrap().walk(&mut |node| {
            assert!(!matches!(node.kind, NodeKind::Path { .. }));
            if matches!(node.kind, NodeKind::SymbolInstance { .. }) {
                instances += 1;
            }
        });
        assert_eq!(instances, 4);
    }

    /// Repeat Expand on a Repeat in an envelope leaves its sampled copies as instances, from which the
    /// envelope maps.
    #[test]
    fn a_repeat_expanded_in_an_envelope_keeps_its_sampled_copies_linked() {
        let mut doc = Document::new(100.0, 100.0);
        let sampled = sampled_instance(&mut doc);
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(sampled)], 90.0, 0.0)));
        let id = repeat.id;
        let envelope = |content: &Node| {
            let kind = vectorcraft_doc::live::EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            NodeKind::Envelope {
                content: vec![Arc::new(content.clone())],
                kind: Box::new(kind),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Default::default(),
            }
        };
        let instances = |doc: &Document, id: NodeId| {
            let mut instances = vec![];
            doc.node(id).unwrap().walk(&mut |n| {
                if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                    instances.push(n.id);
                }
            });
            instances
        };
        for (enveloped, linked) in [(false, 0), (true, 2)] {
            let mut doc = doc.clone();
            let art = if enveloped { Node::new(doc.alloc_id(), envelope(&repeat)) } else { repeat.clone() };
            doc.insert(doc.default_layer(), 0, art).unwrap();
            let mut placed = HashSet::new();
            let mut work = RepeatExpansion::new(&mut placed);
            work.replace(&mut doc, id, false).unwrap();
            let instances = instances(&doc, id);
            assert_eq!(instances.len(), linked, "in an envelope: {enveloped}");
            assert_eq!(work.into_linked(), instances, "in an envelope: {enveloped}");
        }

        // Expand on a Repeat in the envelope lays out the Repeat in it too: the envelope does not expand.
        let outer = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(repeat)], 90.0, 0.0)));
        let art = Node::new(doc.alloc_id(), envelope(&outer));
        doc.insert(doc.default_layer(), 0, art).unwrap();
        let (mut kept, mut left) = (HashSet::new(), HashSet::new());
        let linked = expand_repeats(&mut doc, &[outer.id], &mut HashSet::new(), Some(&mut kept), &mut left).unwrap();
        assert_eq!((kept, left), (HashSet::new(), HashSet::new()), "no Repeat stays");
        assert!(!vectorcraft_flatten::repeats::holds_repeat(doc.node(outer.id).unwrap()));
        assert_eq!((linked.len(), linked), (4, instances(&doc, outer.id)));
    }

    /// Flatten Transparency of type in a Repeat in an envelope places the copies, and the sampled instances
    /// among them stay linked for the envelope too.
    #[test]
    fn flattening_type_in_an_enveloped_repeat_keeps_the_sampled_copies_linked() {
        let mut doc = Document::new(100.0, 100.0);
        let sampled = sampled_instance(&mut doc);
        let style = vectorcraft_doc::CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 10.0), "H", style);
        let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        let text_id = text.id;
        let grid = RepeatSpec::grid(vec![Arc::new(text), Arc::new(sampled)], 2.0, 2.0);
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(grid));
        let kind = vectorcraft_doc::live::EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(repeat)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Default::default(),
        };
        let envelope = Node::new(doc.alloc_id(), envelope);
        let envelope_id = envelope.id;
        doc.insert(doc.default_layer(), 0, envelope).unwrap();

        let options = vectorcraft_flatten::FlattenOptions { text_to_outlines: true, ..Default::default() };
        let mut placed = HashSet::new();
        let mut work = RepeatExpansion::new(&mut placed);
        let copies = vectorcraft_flatten::place_selected_repeat_sources(&mut doc, vec![text_id], &mut vec![], &options, &mut work).unwrap();
        let mut instances = vec![];
        let envelope = doc.node(envelope_id).unwrap();
        envelope.walk(&mut |n| {
            if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                instances.push(n.id);
            }
        });
        assert!(!vectorcraft_flatten::repeats::holds_repeat(envelope));
        assert_eq!((copies.len(), instances.len()), (9, 9), "three rows and three columns of type and instances");
        assert_eq!(work.into_linked(), instances);
    }

    /// The envelope around a nested Repeat becomes its art. Type in it that is a clipping path, which
    /// clips by flat characters, loses its Pathfinder effect there, also in the copies of a Repeat,
    /// which the document does not hold. Elsewhere the effect stays and combines the 3D faces.
    #[test]
    fn a_nested_repeat_leaves_the_effect_of_type_off_a_clipping_path() {
        for (clips, repeated) in [(true, false), (true, true), (false, false), (false, true)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            let r = s.execute("text.create", &json!({"text": "Hi", "x": 20, "y": 60})).unwrap();
            let mut doc = (*s.doc().unwrap().doc).clone();
            let mut text = doc.node(NodeId(r["id"].as_u64().unwrap())).unwrap().clone();
            let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
            text.appearance.effects =
                vec![effect("threeD.extrude", json!({"depth": 20, "position": "isometricTop"})), effect("pathfinder.intersect", json!({}))];
            let square = |doc: &mut Document| {
                let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look))
            };
            let grid = |doc: &mut Document, source: Arc<Node>| {
                Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![source], 2.0, 2.0))))
            };
            let source = square(&mut doc);
            let envelope = NodeKind::Envelope {
                content: vec![grid(&mut doc, source), Arc::new(text)],
                kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            };
            let envelope = Arc::new(Node::new(doc.alloc_id(), envelope));
            let clipped = square(&mut doc);
            let mut art = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![envelope, clipped], clip: clips });
            if repeated {
                art = Node::clone(&grid(&mut doc, Arc::new(art)));
            }
            RepeatExpansion::new(&mut HashSet::new()).expand_nested(&mut doc, &mut art, "Test").unwrap();
            assert!(!holds_repeat(&art));
            let (mut solids, mut combining) = (0, 0);
            art.walk(&mut |n| {
                solids += n.appearance.effects.iter().filter(|e| e.id == "threeD.extrude").count();
                combining += n.appearance.effects.iter().filter(|e| e.id == "pathfinder.intersect").count();
            });
            assert!(solids > 0);
            assert_eq!(combining, if clips { 0 } else { solids }, "clips: {clips}, repeated: {repeated}");
        }
    }

    /// Type that an envelope around a nested Repeat bends becomes one object in its own fill where a 3D
    /// effect on a group or a Repeat around the envelope builds faces from it, though the document
    /// does not hold the copies. Without a 3D effect the outline of its characters stays too.
    #[test]
    fn a_nested_repeat_leaves_type_one_object_in_a_3d_effect() {
        let color = |r: f32, g: f32, b: f32| Paint::solid(Color::rgb(r, g, b));
        for (on_group, on_repeat) in [(false, false), (true, false), (false, true)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            let r = s.execute("text.create", &json!({"text": "Hi", "x": 20, "y": 60})).unwrap();
            let mut doc = (*s.doc().unwrap().doc).clone();
            let mut text = doc.node(NodeId(r["id"].as_u64().unwrap())).unwrap().clone();
            let NodeKind::Text(t) = &mut text.kind else { panic!("type") };
            for run in &mut t.runs {
                run.style.fill = color(0.0, 0.0, 1.0);
            }
            text.appearance = Appearance::basic(color(1.0, 0.0, 0.0), Paint::None, 0.0).into();
            let look = Appearance::basic(color(0.0, 1.0, 0.0), Paint::None, 0.0);
            let square = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
            let grid =
                |doc: &mut Document, source: Node| Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(source)], 2.0, 2.0)));
            let envelope = NodeKind::Envelope {
                content: vec![Arc::new(grid(&mut doc, square)), Arc::new(text)],
                kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            };
            let envelope = Node::new(doc.alloc_id(), envelope);
            let extrude = vectorcraft_doc::Effect { id: "threeD.extrude".into(), params: json!({"depth": 20}), visible: true };
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(envelope)]);
            if on_group {
                group.appearance.effects.push(extrude.clone());
            }
            let mut art = grid(&mut doc, group);
            if on_repeat {
                art.appearance.effects.push(extrude);
            }
            RepeatExpansion::new(&mut HashSet::new()).expand_nested(&mut doc, &mut art, "Test").unwrap();
            assert!(!holds_repeat(&art));
            let (mut own, mut characters) = (0, 0);
            art.walk(&mut |n| {
                let paints = |paint: Paint| n.path_data().is_some() && n.appearance.items.iter().any(|item| *item.paint() == paint);
                own += usize::from(paints(color(1.0, 0.0, 0.0)));
                characters += usize::from(paints(color(0.0, 0.0, 1.0)));
            });
            assert!(own > 1, "group: {on_group}, repeat: {on_repeat}, {own} copies");
            assert_eq!(characters, if on_group || on_repeat { 0 } else { own }, "group: {on_group}, repeat: {on_repeat}");
        }
    }

    /// The copies of a Repeat or blend inside another Repeat keep its own stroke where Outline Stroke
    /// reads it in the faces of a 3D effect around it, though the document does not hold the copies.
    /// Without a 3D effect the stroke does not draw, and no group has it.
    #[test]
    fn a_nested_repeat_keeps_an_own_stroke_that_shapes_the_faces_of_a_3d_effect() {
        let color = |r: f32, g: f32, b: f32| Paint::solid(Color::rgb(r, g, b));
        for blended in [false, true] {
            for (on_group, on_repeat) in [(false, false), (true, false), (false, true)] {
                let mut doc = Document::new(400.0, 400.0);
                let look = Appearance::basic(color(0.0, 0.0, 1.0), Paint::None, 0.0);
                let square = Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look));
                let grid =
                    |doc: &mut Document, source: Arc<Node>| Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![source], 2.0, 2.0)));
                let mut inner = grid(&mut doc, square.clone());
                if blended {
                    let mut key = Node::clone(&square);
                    key.id = doc.alloc_id();
                    key.transform(Affine::translate((60.0, 0.0)), vectorcraft_doc::Scaling::default());
                    let spec =
                        Box::new(vectorcraft_doc::live::BlendSpec { spacing: vectorcraft_doc::live::BlendSpacing::Steps(1), ..Default::default() });
                    inner = Node::new(doc.alloc_id(), NodeKind::Blend { children: vec![Arc::new(inner), Arc::new(key)], spec });
                }
                inner.appearance = Appearance::basic(Paint::None, color(1.0, 0.0, 0.0), 6.0).into();
                inner.appearance.effects.push(vectorcraft_doc::Effect { id: "path.outlineStroke".into(), params: json!({}), visible: true });
                let extrude = vectorcraft_doc::Effect { id: "threeD.extrude".into(), params: json!({"depth": 20}), visible: true };
                let mut group = Node::group(doc.alloc_id(), vec![Arc::new(inner)]);
                if on_group {
                    group.appearance.effects.push(extrude.clone());
                }
                let mut art = grid(&mut doc, Arc::new(group));
                if on_repeat {
                    art.appearance.effects.push(extrude);
                }
                RepeatExpansion::new(&mut HashSet::new()).expand_nested(&mut doc, &mut art, "Test").unwrap();
                assert!(!holds_repeat(&art));
                let (mut outlining, mut stroked) = (0, 0);
                art.walk(&mut |n| {
                    if matches!(n.kind, NodeKind::Group { .. }) && n.appearance.effects.iter().any(|e| e.id == "path.outlineStroke") {
                        outlining += 1;
                        stroked += usize::from(n.appearance.stroke().is_some_and(|s| s.paint == color(1.0, 0.0, 0.0)));
                    }
                });
                let what = format!("blend: {blended}, 3D on the group: {on_group}, on the Repeat: {on_repeat}");
                assert!(outlining > 1, "{what}: {outlining} copies");
                assert_eq!(stroked, if on_group || on_repeat { outlining } else { 0 }, "{what}");
            }
        }
    }

    /// An envelope around a nested Repeat becomes a group with Knockout Group Off, as its parts never
    /// knock each other out. One with a Repeat in its opacity mask only stays live and keeps On.
    #[test]
    fn a_nested_repeat_leaves_the_knockout_of_an_envelope_that_stays_live() {
        use vectorcraft_doc::Knockout;
        for in_mask in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let square = |doc: &mut Document| Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look.clone()));
            let source = square(&mut doc);
            let grid = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![source], 2.0, 2.0)));
            let (content, mask) = if in_mask { (square(&mut doc), Some(grid)) } else { (Arc::new(grid), None) };
            let envelope = NodeKind::Envelope {
                content: vec![content],
                kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            };
            let mut art = Node::new(doc.alloc_id(), envelope);
            art.knockout = Knockout::On;
            if let Some(mask) = mask {
                art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            }
            RepeatExpansion::new(&mut HashSet::new()).expand_nested(&mut doc, &mut art, "Test").unwrap();
            assert!(!holds_repeat(&art), "in the mask: {in_mask}");
            assert_eq!(matches!(art.kind, NodeKind::Envelope { .. }), in_mask);
            assert_eq!(art.knockout, if in_mask { Knockout::On } else { Knockout::Off }, "in the mask: {in_mask}");
        }
    }

    /// Each copy of an Objects on Path group in a nested Repeat names its own path and objects.
    #[test]
    fn copies_of_a_nested_repeat_name_their_own_objects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let mut rect = |width: f64| s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": width, "height": 10})).unwrap()["id"].clone();
        let (path, object) = (rect(40.0), rect(5.0));
        let group = s.execute("object.objectsOnPath.attach", &json!({"path": path, "ids": [object]})).unwrap();
        let mut doc = (*s.doc().unwrap().doc).clone();
        let on_path = doc.node(NodeId(group["id"].as_u64().unwrap())).unwrap().clone();
        assert!(on_path.extras().objects_on_path.is_some());
        let mut art = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(on_path)], 2.0, 2.0)));
        RepeatExpansion::new(&mut HashSet::new()).expand_nested(&mut doc, &mut art, "Test").unwrap();
        let mut paths = HashSet::new();
        art.walk(&mut |n| {
            let Some(record) = &n.extras().objects_on_path else { return };
            let ids: Vec<NodeId> = n.children().unwrap().iter().map(|child| child.id).collect();
            assert_eq!(record.members.len(), 1);
            assert!(ids.contains(&record.path) && ids.contains(&record.members[0].id));
            assert!(paths.insert(record.path), "no two copies share a path");
        });
        assert!(paths.len() > 1, "{} copies", paths.len());
    }

    #[test]
    fn sampled_symbol_isolation_survives_repeat_expansion() {
        let mut doc = Document::new(100.0, 100.0);
        let base = sampled_instance(&mut doc);
        for isolate in [true, false] {
            let mut inst = base.clone();
            inst.isolate = isolate;
            finish_copies(&mut RepeatExpansion::new(&mut HashSet::new()), &mut doc, &mut inst, false, &mut HashMap::new()).unwrap();
            assert_eq!(inst.isolate, isolate);
            assert_eq!(matches!(inst.kind, NodeKind::Group { .. }), isolate);
        }
    }

    #[test]
    fn expand_repeater_keeps_sampled_fill_effects_linked() {
        check_sampled_row_effect("object.repeat.expand", true, false);
    }

    #[test]
    fn expand_repeater_keeps_sampled_stroke_effects_linked() {
        check_sampled_row_effect("object.repeat.expand", false, false);
    }

    #[test]
    fn object_expand_keeps_sampled_fill_effects_linked() {
        check_sampled_row_effect("object.expand", true, false);
    }

    #[test]
    fn object_expand_keeps_sampled_stroke_effects_linked() {
        check_sampled_row_effect("object.expand", false, false);
    }

    /// A sampled copy with a geometry effect on its fill and a Drop Shadow is drawn as its symbol's art
    /// in a group with a Transform effect, so Object › Expand makes all of the copies editable art.
    #[test]
    fn object_expand_makes_sampled_symbols_in_transform_copies_editable() {
        check_sampled_row_effect("object.expand", true, true);
    }

    fn check_sampled_row_effect(command: &str, fill: bool, transform_copies: bool) {
        use vectorcraft_doc::{AppearanceItem, Effect, FillLayer, StrokeLayer};

        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let effect = Effect { id: "path.offsetPath".into(), params: json!({"offset":2}), visible: true };
        let backdrop = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let id = s
            .edit("Add sampled Repeater", |doc, sel| {
                let mut instance = sampled_instance(doc);
                instance.extras_mut().repeater_color = None;
                let source = [Some(true), Some(false), None]
                    .into_iter()
                    .enumerate()
                    .map(|(index, visibility)| {
                        let mut inst = instance.clone();
                        inst.id = doc.alloc_id();
                        inst.transform(Affine::translate((index as f64 * 20.0, 0.0)), false);
                        if let Some(visible) = visibility {
                            let mut effect = effect.clone();
                            effect.visible = visible;
                            let mut item = if fill {
                                AppearanceItem::Fill(FillLayer::new(Paint::None))
                            } else {
                                AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 0.0))
                            };
                            item.effects_mut().push(effect);
                            inst.appearance.items.push(item);
                            if transform_copies && visible {
                                let params = json!({"x":3, "y":3, "blur":0, "opacity":100, "mode":"normal", "color":"#0000ff"});
                                inst.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible });
                            }
                        }
                        Arc::new(inst)
                    })
                    .collect();
                let boundary = Arc::new(Node::path(
                    doc.alloc_id(),
                    shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 60.0)),
                    Appearance::basic(backdrop.clone(), Paint::None, 0.0),
                ));
                let mut spec = RepeatSpec::repeater(source, boundary);
                let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("Repeater fixture") };
                grid.extent_w = 120.0;
                grid.extent_h = 60.0;
                grid.space_x = 0.0;
                grid.space_y = 0.0;
                grid.fixed_tile_count = true;
                grid.clipped = false;
                grid.backdrop.colorizer = BackdropMode::BackdropContent;
                let id = doc.alloc_id();
                let layer = doc.default_layer();
                doc.insert(layer, 0, Node::new(id, NodeKind::Repeat(spec)))?;
                sel.set([id]);
                if command == "object.expand" {
                    // Also trigger the ordinary appearance pass with a separate selected path.
                    let mut path = doc.symbols[0].art.as_ref().clone();
                    path.id = doc.alloc_id();
                    path.appearance.effects.push(effect.clone());
                    sel.set([id, path.id]);
                    doc.insert(layer, 1, path)?;
                }
                Ok(id)
            })
            .unwrap();

        let doc = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("Repeater fixture") };
        let copies = spec.expand(Some(doc));
        let [copy] = copies.as_slice() else { panic!("one Repeater cell expected") };
        let color = copy.children().unwrap()[0].extras().repeater_color.as_deref().unwrap().clone();
        let [red, green, blue, _] = color.color().unwrap().to_rgba8(1.0);
        assert!(red > green && red > blue, "the placed copy must sample the red backdrop");

        let root = if transform_copies {
            s.execute("select.set", &json!({"ids":[id.0]})).unwrap();
            let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
            s.execute("effect.apply", &json!({"ids":[group], "effect":"distort.transform", "params":{"moveH":150,"copies":1}})).unwrap();
            NodeId(group)
        } else {
            id
        };
        let params = if command == "object.expand" { json!({"stroke":false,"fill":false}) } else { json!({}) };
        let reply = s.execute(command, &params).unwrap();
        let group = s.doc().unwrap().doc.node(root).unwrap();
        if transform_copies {
            // The Repeater measures each instance by the 20 pt square that stands for a symbol, so its
            // source is 60 pt wide and its copy fills the 120 pt cell at twice the size. The 10 pt squares,
            // 20 pt apart, are 20 pt wide and 40 pt apart there. The first is offset by 2 pt to 24 pt, and
            // the Transform copy of each is 150 pt to its right.
            // The Drop Shadow of the first expands too.
            let mut squares = vec![];
            group.walk(&mut |node| {
                assert!(!matches!(node.kind, NodeKind::SymbolInstance { .. }), "a sampled copy stayed linked");
                assert!(node.appearance.effects.is_empty(), "live effects: {:?}", node.appearance.effects);
                if let NodeKind::Path { path, .. } = &node.kind
                    && node.appearance.fill().is_some_and(|item| item.paint == color)
                {
                    let bounds = path.bounds().unwrap();
                    squares.push((bounds.x0.round() as i64, bounds.width().round() as i64));
                }
            });
            let first = squares.iter().map(|(x, _)| *x).min().expect("the sampled squares");
            let mut squares: Vec<_> = squares.into_iter().map(|(x, width)| (x - first, width)).collect();
            squares.sort_unstable();
            assert_eq!(squares, [(0, 24), (42, 20), (82, 20), (150, 24), (192, 20), (232, 20)]);
            assert!(reply.get("linkedSampledSymbols").is_none(), "{reply}");
            return;
        }
        let mut linked = vec![];
        let mut editable = 0;
        group.walk(&mut |node| match &node.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                assert_eq!(symbol, "Stamp");
                assert_eq!(node.extras().repeater_color.as_deref(), Some(&color));
                assert_eq!(node.appearance.items.len(), 1);
                let item = &node.appearance.items[0];
                assert_eq!(item.is_fill(), fill);
                assert_eq!(item.effects().as_slice(), std::slice::from_ref(&effect));
                linked.push(node.id.0);
            }
            NodeKind::Path { .. } if node.appearance.fill().is_some_and(|item| item.paint == color) => editable += 1,
            _ => {}
        });
        assert!(!linked.is_empty(), "{command} must keep sampled copies with visible row effects linked");
        assert_eq!(editable, linked.len() * 2, "{command} must expand copies with hidden or absent row effects");
        assert_eq!(reply["linkedSampledSymbols"], json!(linked), "{command}");
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("fill or stroke effects")), "{command}: {reply}");
    }

    #[test]
    fn a_projected_sampled_symbol_keeps_its_projection_when_expanded() {
        let mut doc = Document::new(100.0, 100.0);
        let mut inst = sampled_instance(&mut doc);
        let mut projected = inst.clone();
        projected.extras_mut().perspective = Some(Box::new(vectorcraft_doc::perspective::PerspectiveAttachment {
            projection: Some([1.0, 0.1, 5.0, 0.0, 1.0, 0.0, 0.01, 0.0, 1.0]),
            ..Default::default()
        }));
        let projection = projected.projection().unwrap();
        for nested in [false, true] {
            let mut art = projected.clone();
            finish_copies(&mut RepeatExpansion::new(&mut HashSet::new()), &mut doc, &mut art, nested, &mut HashMap::new()).unwrap();
            assert_eq!(art.projection(), Some(projection));
            assert_eq!(art.extras().repeater_color, projected.extras().repeater_color);
        }
        finish_copies(&mut RepeatExpansion::new(&mut HashSet::new()), &mut doc, &mut inst, false, &mut HashMap::new()).unwrap();
        assert!(matches!(inst.kind, NodeKind::Path { .. }));
    }

    #[test]
    fn materialized_symbols_preserve_samples_in_their_art_and_masks() {
        let mut doc = Document::new(200.0, 200.0);
        let mut sampled = || {
            let path = |id| Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
            let mut spec = RepeatSpec::repeater(vec![path(doc.alloc_id())], path(doc.alloc_id()));
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("repeater fixture") };
            grid.backdrop.colorizer = BackdropMode::BackdropContent;
            grid.backdrop.sample = BackdropSample::new(1, 1, Affine::scale(10.0), vec![[255, 0, 0]]).map(Arc::new);
            Node::new(doc.alloc_id(), NodeKind::Repeat(spec))
        };
        let child = sampled();
        let mask = sampled();
        let original = [child.id, mask.id];
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(child)]);
        group.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        doc.symbols.push(Symbol { name: "With mask".into(), art: Arc::new(group), dynamic: false });
        let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "With mask".into(), xf: Affine::translate((20.0, 0.0)) });
        instance.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));

        let mut placed = HashSet::new();
        finish_copies(&mut RepeatExpansion::new(&mut placed), &mut doc, &mut instance, false, &mut HashMap::new()).unwrap();
        let child = instance.children().unwrap()[0].id;
        let mask = instance.extras().mask.as_ref().unwrap().art.id;
        assert!(!original.contains(&child) && !original.contains(&mask));
        assert_eq!(placed, HashSet::from([child, mask]), "both samples must survive the edit's refresh");

        let before = doc.clone();
        doc.insert(doc.default_layer(), 0, instance).unwrap();
        let mut doc = Arc::new(doc);
        let mut wrap = super::super::textwrap::WrapRefreshBudget::new();
        let refreshed = super::super::repeater::refresh_backdrops(&before, &mut doc, &placed, &mut wrap, None).unwrap();
        assert!(refreshed.is_none(), "the live copies keep their placed samples during the edit refresh");
    }
}
