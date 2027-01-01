//! Object menu long tail: Lock/Hide All Artwork Above & Other Layers, Transform Each, Reset
//! Bounding Box, Rotate Bounding Box, Rasterize, Crop Image, Mask (an image), Create Trim Marks,
//! Convert to Shape and Artboards → Convert / Rearrange. (Live blends are in `live.rs`.)

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Anchor, Homography, PathData, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::hit::{drawn_document, drawn_transform, drawn_transforms};
use vectorcraft_doc::marks::{MarkStyle, TrimMarks};
use vectorcraft_doc::pattern::MaskScope;
use vectorcraft_doc::text::wrap_outline_units;
use vectorcraft_doc::{Appearance, ImageObject, LiveShape, Node, NodeId, NodeKind, RasterColorModel, RepeaterExtent, Scaling, TransformedMasks};
pub(crate) use vectorcraft_flatten::art::{MAX_PIXELS, isolated_doc, isolated_objects, unique_key};
use vectorcraft_render::AntiAlias;
use vectorcraft_render::encode::{RasterExportOptions, RasterFormat};

use super::edit::{duplicate_in, selected_roots, selected_roots_to_transform};
use super::newdoc::{side_error, side_in_range};
use super::textwrap_results::{WRAPS_DROPPED, drop_costly_wraps, pieces_keep};
use super::{
    CommandSpec, EngineError, MaskPixels, Result, Session, at_least, bad, bool_or, check_numbers, check_switches, cmd, f64_or, f64_req, fileio,
    has_doc, has_selected_member, has_selection, in_range, number_at_least, number_or, param_in, switch_or,
};

/// Session-level (not saved) state owned by the menu commands.
#[derive(Clone, Debug, Default)]
pub struct MenuState {
    /// View → Guides → Lock Guides.
    pub guides_locked: bool,
    /// How many times `view.guides.lock` set Lock Guides, and what it set last: Lock Guides by Default
    /// can have changed the lock since.
    pub(crate) guides_locked_by_view: (u64, bool),
    /// Transparency panel menu: "New Opacity Masks Are Clipping" turned off.
    pub new_masks_unclipped: bool,
    /// Transparency panel menu: "New Opacity Masks Are Inverted".
    pub new_masks_inverted: bool,
    /// Magic Wand panel settings.
    pub wand: super::wand::WandSettings,
    /// View → Hide Slices.
    pub slices_hidden: bool,
    /// View → Lock Slices.
    pub slices_locked: bool,
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.lock.above",
            "All Artwork Above",
            ["Object", "Lock"],
            None,
            "{} lock objects in the same layer that are above and overlap the selection, deselecting every selected object left locked or hidden (the key object too); in isolation mode, lock the selected objects and the objects above them inside the isolated object → {count}",
            has_selected_member,
            |s, _| above(s, true)
        ),
        cmd!(
            "object.lock.otherLayers",
            "Other Layers",
            ["Object", "Lock"],
            None,
            "{} lock every layer that holds no selected object; in isolation mode, change nothing and return a count of 0 → {count}",
            has_selected_member,
            |s, _| other_layers(s, true)
        ),
        cmd!(
            "object.lock.unselected",
            "Unselected Artwork",
            ["Object", "Lock"],
            Some("Cmd+Alt+Shift+2"),
            "{} lock unselected artwork in one undo step, including unselected members of partly selected groups, clipping groups and compound paths, and guides while Lock Guides is on; hidden art and art on locked layers stay unlocked; a selected layer's art counts as selected; in isolation, only art inside the isolated object is affected; object.unlockAll unlocks locked art document-wide, or inside the isolated object in isolation mode → {count}",
            has_selected_member,
            |s, _| unselected_art(s, true)
        ),
        cmd!(
            "object.hide.above",
            "All Artwork Above",
            ["Object", "Hide"],
            None,
            "{} hide objects in the same layer that are above and overlap the selection, deselecting every selected object left hidden or locked (the key object too); in isolation mode, hide the selected objects and the objects above them inside the isolated object → {count}",
            has_selected_member,
            |s, _| above(s, false)
        ),
        cmd!(
            "object.hide.otherLayers",
            "Other Layers",
            ["Object", "Hide"],
            None,
            "{} hide every layer that holds no selected object; in isolation mode, change nothing and return a count of 0 → {count}",
            has_selected_member,
            |s, _| other_layers(s, false)
        ),
        cmd!(
            "object.hide.unselected",
            "Unselected Artwork",
            ["Object", "Hide"],
            Some("Cmd+Alt+Shift+3"),
            "{} hide, in one undo step, every object select.all takes that is not selected and holds no selected object; in a group that holds one it hides the other members one by one, and a clip group, compound path or other object that holds one stays as it is; the objects of a selected layer count as selected; while Lock Guides is on, guide paths count as selected and stay as they are; in isolation mode, only art inside the isolated object is affected; object.showAll shows them again → {count}",
            has_selected_member,
            |s, _| unselected_art(s, false)
        ),
        cmd!(
            "object.transformEach",
            "Transform Each…",
            ["Object", "Transform"],
            Some("Cmd+Alt+Shift+D"),
            "{scaleH?: % (100), scaleV?: % (100), relative?: bool (true: scaleH and scaleV are percentages of each object's size, -100000..100000, as the dialog's Relative; false: Absolute, scaleH and scaleV are the width and height in pt each object becomes, up to 10000000, measured on its own bounds, and a side left out keeps its size), moveH?: pt, moveV?: pt (down = +; moves up to twice the farthest coordinate of the canvas, at least 10000000: 10000000 on a standard canvas, 2000000000 on an infinite one; a scale or move past its limit is an error), rotate?: deg (counter-clockwise), reflectX?: bool (flip left-right, as Reflect X in the Transform Each dialog), reflectY?: bool (flip top-bottom, as Reflect Y), random?: bool, seed?: whole number (1 to 18446744073709551615), reference?: 0..8 (9-point grid, 4 = centre), copy?: bool, strokes?: bool (Scale Strokes & Effects), symbolArtStrokes?: bool (as object.scale), repeaterExtent?, repeaterExtentDefault?: bool (as object.transform's), corners?: bool (Scale Corners; both default to the preferences), objects?: bool (Transform Objects, default true; false: the art stays and, with patterns, only its pattern tiles transform), patterns?: bool (Transform Patterns; default: prefs transformPatternTiles)} transform every selected object about the reference point of its own box, along its own axes; moving an on-canvas object completely outside the drawing area is an error → {ids}",
            has_selection,
            transform_each
        ),
        cmd!(
            "object.transformEachByKey",
            "Transform Each with Key Object",
            [],
            None,
            "{on?: bool (omitted: toggle)} the Control bar's Transform Each switch, shown in Object Options with two or more outermost whole objects selected, no selected ruler guides, and a key object with bounds among those objects (select.key); saved with the preferences, off by default. When on for an eligible selection, the Selection tool's bounding box is the key object's, and a drag of its handles or with the Rotate, Scale, Shear or Reflect tool transforms the key object, and each other selected object as much about its own center (keyObjectEach of object.transform); a move, a copy (Alt), a drag of pattern tiles alone and the transform commands act on the selection as one → {on}",
            super::always,
            transform_each_by_key
        ),
        cmd!(
            "object.resetBoundingBox",
            "Reset Bounding Box",
            ["Object", "Transform"],
            None,
            "{} square the bounding box of the selected objects, and of every object inside them (the children of groups, compound paths, clip groups, blends, envelopes, repeats and intertwines, and the art of linked opacity masks and of every mask in a graph's marker and column designs), to the page again after a rotation, a key that a blend turns where the canvas draws it (their geometry stays; one undo step, none when no box is rotated) → {changed: objects reset, the objects inside included}",
            has_selection,
            reset_bounding_box
        ),
        cmd!(
            "object.rotateBoundingBox",
            "Rotate Bounding Box…",
            ["Object", "Transform"],
            None,
            "{angle: degrees (counter-clockwise), absolute?: bool (true: turn the box to angle; default false: turn it by angle from the angle the selected objects share, 0 when theirs differ; angles on the canvas, where a blend can draw a key turned)} turn the bounding box of the selected objects to one angle without moving their art; the objects inside them (the children of groups, compound paths, clip groups, blends, envelopes, repeats and intertwines, and the art of linked opacity masks and of every mask in a graph's marker and column designs) turn with them and keep their angle relative to them; a path of a compound path selected on its own turns only its own box; one undo step, none when every box is already at the angle; object.resetBoundingBox squares the boxes again; a missing or non-numeric angle is an error → {angle: the new angle of the boxes, in (-180, 180], changed: objects whose box turned, the objects inside the selected ones included}",
            has_selection,
            rotate_bounding_box
        ),
        cmd!(
            "object.rasterize",
            "Rasterize…",
            ["Object"],
            None,
            "{ppi?, background?: transparent|white|black|\"#rrggbb\" (#rrggbbaa and #rgba are refused), antiAlias?: none|art|type (text snapped to pixels)|bool, padding?|addAround?: pt (0–1000), colorModel?: \"rgb\"|\"cmyk\"|\"grayscale\"|\"bitmap\", clippingMask?: bool (a clip group with the art's outline, and with the edges of a Rasterize image on white that a Transform effect moves, a fill's or stroke's included, cut to the image with clipBounds), ids?: [object id…] (these objects instead of the selection, each directly in a layer or group and not a clipping path of a clip group or clipped layer, unlocked in unlocked layers and groups, containing no locked descendants, off locked artboards, and visible in visible layers and groups; an object inside another listed one is left out, as from a selection; the nearest clip group or clipped layer around each object must be the same one, or none for all; the selection stays as it is, less the objects rasterized), clipBounds?: [x0, y0, x1, y1] (points, y down: only the part of the art's area inside this rectangle; a rectangle that misses it is refused; dimensions within floating-point error of whole pixels use that pixel count, and other fractional dimensions round up), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} replace the selection with an embedded image (PNG; grayscale makes a gray PNG, and bitmap a 1-bit TIFF or, where it has transparency, a black-and-white gray PNG with alpha; in a CMYK document with its own colour model, a CMYK image of the art's inks, its transparency as its opacity mask) that declares the resolution it is drawn at; each defaults to document.rasterEffectsSettings; an image larger than 64 Mpx or 32,768 px a side is refused; art with a visible geometry effect that can't be applied in full (its result is too complex, a Transform effect can't make all its copies, or its plug-in fails, is missing or is turned off, as in Safe Mode) is an error and nothing changes; a frame of threaded text that is rasterized leaves its thread with the text it shows; without a background, an object that draws nothing because Don't Fill Open Paths hides its fills stays as it is, and a selection of only such objects is an error; the image of other art leaves hidden fills out → {id (the image, or its clip group), imageId (the image), width, height, warning?: \"an image couldn't be decoded and is missing from the picture\", \"a Rasterize image could not be drawn on its own grid and was made at the resolution of the drawing around it\" (as raster exports say), a contour gradient was drawn with its first color stop or at a lower resolution, \"the clipping path could not be cut to clipBounds and is the whole outline of the art\", a stroke outline was too complex to trim, or the clip group lost the objects' text wrap options because wrapping text around it would take too much work, joined by \"; \", warningDetails?: the same warnings as separate strings}",
            has_selection,
            rasterize
        ),
        cmd!(
            "object.createObjectMosaic",
            "Create Object Mosaic…",
            ["Object"],
            None,
            "{columns=10, rows=10 (whole numbers 1..1000, outside it an error), width?, height? (new size in pt, 0.1..1000000; default the image's), percentages?: bool (width and height are percentages of the image's size, default 100), constrain?: \"width\"|\"height\"|null (Constrain Ratio: the mosaic keeps the image's proportions, the named side's size leads and the other side's is worked out from it, both growing or shrinking in proportion to keep the sizes within 0.1..1000000), useRatio?: bool|\"width\"|\"height\" (square tiles as drawn, spacing taken off: the count on the side named, or with true on the constrained side, columns by default, stays and the other is the count, 1..1000, whose tiles come closest to square), spacingX=0, spacingY=0 (pt between tiles, 0 or more), gray?: bool, deleteRaster?: bool} a group of rectangles colored by the selected image's average tile colors; on an image changed by Perspective Distort or Free Distort each tile is its cell placed between the image's corners, a four-sided shape, and spacing is measured at the mean length of the image's sides → {id, tiles, columns, rows, warning? (the mosaic does not have the image's text wrap options, because wrapping text around it would take too much work), warningDetails? (the same warning in a list)}",
            has_image,
            object_mosaic
        ),
        cmd!(
            "object.cropImage",
            "Crop Image",
            ["Object"],
            None,
            "{rect?: [x, y, width, height] | trim?: true (to the pixels that aren't fully transparent, pixel for pixel; an image with none to cut is left as it is, trimmed: false), ppi?: number (without trim: the cropped image's resolution in pixels per inch, resampled from the cut pixels; 1 to 2400, at most the image's own, or 300 for a linked image; default the image's own; a rect over the whole image with a new ppi only resamples it)} crop the selected image (default: to the artboard it sits on); an image that is drawn or resampled declares the resolution it is made at; what its Color Mask hides stays hidden; a linked image that shows its preview is an error: embed or relink it first; the artwork of a Mockup stays where it lies when its photo is cropped, and a crop that leaves the Mockup's surface far off the photo is an error → {id, width, height, trimmed? (with trim), warning? (without trim: as object.rasterize says), warningDetails?: the same warnings as separate strings}",
            has_image,
            crop_image
        ),
        cmd!(
            "object.maskImage",
            "Mask",
            [],
            None,
            "{} clip the selected image with a rectangle around it (its own outline, rotated with it) and select that clipping path, whose handles then crop it; one undo step → {id: the clip group, path: the clipping path}",
            has_image,
            mask_image
        ),
        cmd!(
            "object.createTrimMarks",
            "Create Trim Marks",
            ["Object"],
            None,
            "{style?: \"roman\"|\"japanese\" (default: the japaneseCropMarks preference; japanese: double lines at the trim and bleed edges plus centre marks), allArtboards?: bool (default: true when nothing is selected), offset?: pt (0 or more; 9, roman), length?: pt (0.1 or more; 18), bleed?: pt (0 or more; 8.5, japanese), weight?: pt (0.01 or more; 0.3)} trim marks stroked in [Registration] (printing on every plate) around the selection, or around every artboard, one group each, as one undo step → {id: the first group, ids}",
            has_doc,
            trim_marks
        ),
        cmd!(
            "object.shape.convertToShape",
            "Convert to Shape",
            ["Object", "Shape"],
            None,
            "{} turn paths that are rectangles (any rotation) or axis-aligned ellipses into live shapes → {converted}",
            has_selection,
            convert_to_shape
        ),
        cmd!(
            "artboard.convertToArtboards",
            "Convert to Artboards",
            ["Object", "Artboards"],
            None,
            "{offset?: pt (default: prefs convertToArtboardsOffset, 0; grows each artboard by that much on every side, a negative one shrinks it)} turn each selected object's bounds into a new artboard (the objects are removed; one with no area, or that a negative offset leaves no width or height, makes no artboard and stays) → {artboards: how many were made, warning? (objects too small for the negative offset were kept, and stay selected)}",
            has_selection,
            convert_to_artboards
        ),
        cmd!(
            "artboard.rearrange",
            "Rearrange All Artboards…",
            ["Object", "Artboards"],
            None,
            "{layout?: gridByRow|gridByColumn|row|column (gridByRow; byColumn?: true is gridByColumn), order?: leftToRight|rightToLeft|topToBottom|bottomToTop (leftToRight; right-to-left mirrors the order along the rows; topToBottom and bottomToTop only with layout column: bottomToTop puts the first artboard at the bottom, and every other order puts it at the top), columns?: n (2; the rows for gridByColumn; row and column ignore it), spacing?: pt -100000..100000 (20; below minus a grid row's height, the step past that row goes up instead of down, and below minus a grid column's width, the step past that column goes left instead of right; `at` is still the top-left of the cell in the grid's first row and column), moveArtwork?: true (each object of a layer or sublayer moves with the artboard its center is on, else the one it overlaps most, else the one whose bleed holds it, as artboard.move takes art; locked and hidden art, and art on a locked artboard, only with lockedAndHidden), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles), lockedAndHidden?: bool (default: prefs moveLockedWithArtboard), byColumn?: bool (an older way to ask for layout gridByColumn), indices?: [n] (lay out only these artboards, in document order; the others and their art and guides stay where they are, and the grid can overlap them), at?: [x, y] (the grid's top-left)} lay the artboards out in their order, the grid's top-left at `at`; without `at` the first artboard laid out stays where it is, and the grid goes right and down from it (left and down with rightToLeft in a grid or a row, up with bottomToTop); a locked artboard stays where it is and keeps its place in the grid → {artboards, rows, columns; with indices also indices and moved, the count of artboards that moved}",
            has_doc,
            rearrange_artboards
        ),
    ]
}

fn ids_json(ids: &[NodeId]) -> Value {
    json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() })
}

/// The whole number `p` gives for `key`, written `4` or `4.0`, or `default` when `p` gives none. A value that
/// is not a number, null included, gives the [`check_numbers`] error, and a fraction or a negative number gives
/// "`{key}` must be a whole number".
pub(crate) fn whole_or(p: &Value, key: &str, default: u64, cmd: &str) -> Result<u64> {
    check_numbers(p, &[key], cmd)?;
    let Some(v) = super::given(p, key) else { return Ok(default) };
    match (v.as_u64(), v.as_f64()) {
        (Some(n), _) => Ok(n),
        // A whole number past `u64::MAX` saturates to it.
        (None, Some(x)) if x >= 0.0 && x.fract() == 0.0 => Ok(x as u64),
        _ => Err(bad(cmd, format!("`{key}` must be a whole number"))),
    }
}

/// Run a command's implementation without the enablement check or journaling. A command with a
/// parameter schema runs with its params checked ([`super::run_checked`]).
#[cfg(test)]
pub(crate) fn run_raw(s: &mut Session, id: &str, p: &Value) -> Result<Value> {
    let c = super::find_command(id).ok_or_else(|| EngineError::UnknownCommand(id.into()))?;
    super::run_checked(s, c, p)
}

/// Merge the undo entries pushed since the history had `from` entries into one labelled step.
pub(crate) fn squash(s: &mut Session, from: usize, label: &str) {
    if let Some(st) = s.active_mut() {
        let h = &mut st.history.undo;
        if h.len() > from {
            let edits: Vec<_> = h.drain(from + 1..).flat_map(|e| e.swatch_edits).collect();
            h[from].swatch_edits.extend(edits);
            h[from].recost_paints();
            h[from].label = label.to_string();
            st.history.recost_last(&st.doc);
        }
    }
}

// ---------- Reset Bounding Box ----------

/// Squares each selected object and every object inside it: the children of groups, compound paths,
/// clip groups, blends, envelopes, repeats and intertwines, and the art of the opacity masks that
/// move with them ([`MaskScope`]). A path of a compound path selected on its own is squared alone,
/// as the transforms move it alone.
/// An object in a key that a blend turns, the keys of a selected blend included, is squared where
/// the canvas draws it.
fn reset_bounding_box(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_roots_to_transform(s)?;
    let d = &s.doc()?.doc;
    let turns: HashMap<NodeId, Affine> = drawn_transforms(d, ids.iter().copied()).into_iter().collect();
    let mut changed = 0;
    let squared: Vec<(NodeId, Node)> = ids
        .into_iter()
        .filter_map(|id| {
            let (n, count) = squared(d, d.node(id)?, turns.get(&id).copied(), MaskScope::default());
            changed += count;
            Some((id, n?))
        })
        .collect();
    if !squared.is_empty() {
        s.edit("Reset Bounding Box", |d, _| {
            for (id, n) in squared {
                if let Some(slot) = d.node_mut(id) {
                    *slot = n;
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({ "changed": changed }))
}

// ---------- Rotate Bounding Box ----------

/// Turns the bounding box of the selected objects to one angle without moving their art: by `angle`
/// from the angle they share (0 when it differs), or to `angle` with `absolute`. Each object's box
/// turns by what takes it there, and so do the boxes of the objects inside it (the children of
/// groups and the art of the opacity masks that move with it, [`MaskScope`]), which keep their angle
/// relative to it. The angles are those of the canvas, where a blend can draw a key turned.
fn rotate_bounding_box(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.rotateBoundingBox";
    // A JSON number is always finite.
    let angle = f64_req(p, "angle", C)?;
    let absolute = switch_or(p, "absolute", false, C)?;
    // The same objects the transforms move: a path of a compound path selected on its own turns
    // its own box. Layers are left out, as they have no box.
    let owners = selected_roots_to_transform(s)?;
    let d = &s.doc()?.doc;
    let turns: HashMap<NodeId, Affine> = drawn_transforms(d, owners.iter().copied()).into_iter().collect();
    let start = if absolute { 0.0 } else { drawn_document(d, owners.iter().copied()).bbox_angle(&owners) };
    let target = settled_angle(start + angle);
    let mut changed = 0;
    let turned: Vec<(NodeId, Node)> = owners
        .iter()
        .filter_map(|id| {
            let n = d.node(*id)?;
            let to = stored_angle(target, turns.get(id));
            let by = craft_geom::normalize_deg(to - n.bbox_angle);
            (by.abs() > BOX_EPS_DEG).then(|| {
                let mut c = n.clone();
                c.turn_boxes(by);
                // The selected object's box is set to the target itself, so repeated turns add no
                // rounding error to it.
                c.bbox_angle = to;
                changed += boxes(&c, MaskScope::default());
                (*id, c)
            })
        })
        .collect();
    if !turned.is_empty() {
        s.edit("Rotate Bounding Box", |d, _| {
            for (id, n) in turned {
                if let Some(slot) = d.node_mut(id) {
                    *slot = n;
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({ "angle": target, "changed": changed }))
}

/// Angles closer than this (degrees) are the same, as `vectorcraft_doc::orient` compares them.
const BOX_EPS_DEG: f64 = 1e-6;

/// `a` in (-180, 180], and 0 within the tolerance of 0, as `Node::turn_boxes` stores it.
fn settled_angle(a: f64) -> f64 {
    match craft_geom::normalize_deg(a) {
        a if a.abs() <= BOX_EPS_DEG => 0.0,
        a => a,
    }
}

/// The stored box angle of an object that a blend draws by `turn` ([`drawn_transforms`]) for the
/// angle `shown` on the canvas.
fn stored_angle(shown: f64, turn: Option<&Affine>) -> f64 {
    turn.map_or(shown, |m| settled_angle(vectorcraft_doc::orient::transformed_angle(shown, m.inverse())))
}

/// The number of objects in `n`'s subtree whose box [`Node::turn_boxes`] turns: `n`, its children
/// and the art of the opacity masks that move with it ([`MaskScope`]), layers left out. `outer` is
/// the scope around `n`.
fn boxes(n: &Node, outer: MaskScope) -> usize {
    let scope = outer.at(n);
    let own = usize::from(!n.is_layer());
    let children: usize = n.children().into_iter().flatten().map(|c| boxes(c, scope)).sum();
    let mask = n.extras().mask.as_ref().filter(|m| scope.moves(m)).map_or(0, |m| boxes(&m.art, scope.mask_art()));
    own + children + mask
}

/// A copy of `n` with the box of every object in its subtree square to the page where the canvas
/// draws it, or `None` when every box in it is square already, and the number of objects changed.
/// `turn` is what a blend turns `n` by ([`drawn_transforms`]); the keys of a blend in the subtree
/// take their own turn from it. The subtree takes in children and the art of the opacity masks that
/// move with their object in the scope `outer` around `n` ([`MaskScope`]; the art of any other
/// unlinked mask turns on its own); layers have no box. Only the nodes on the way to a changed
/// object are copied.
fn squared(d: &vectorcraft_doc::Document, n: &Node, turn: Option<Affine>, outer: MaskScope) -> (Option<Node>, usize) {
    let scope = outer.at(n);
    let to = stored_angle(0.0, turn.as_ref());
    let mut out = (!n.is_layer() && n.bbox_angle != to).then(|| {
        let mut c = n.clone();
        c.bbox_angle = to;
        c
    });
    let mut count = usize::from(out.is_some());
    let blend = matches!(n.kind, NodeKind::Blend { .. });
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        let child_turn = if blend { Some(drawn_transform(d, c.id)).filter(|m| *m != Affine::IDENTITY) } else { turn };
        let (child, k) = squared(d, c, child_turn, scope);
        count += k;
        if let Some(child) = child
            && let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i))
        {
            *slot = Arc::new(child);
        }
    }
    if let Some(m) = n.extras().mask.as_ref().filter(|m| scope.moves(m)) {
        let (art, k) = squared(d, &m.art, turn, scope.mask_art());
        count += k;
        if let Some(art) = art
            && let Some(m) = out.get_or_insert_with(|| n.clone()).extras_if_any().and_then(|e| e.mask.as_mut())
        {
            m.art = Arc::new(art);
        }
    }
    (out, count)
}

// ---------- Lock / Hide ----------

fn above(s: &mut Session, lock: bool) -> Result<Value> {
    let st = s.doc()?;
    let d = &st.doc;
    let isolation = super::ordinary_isolation(st);
    // In isolation mode a path of the isolated compound path is an object of its own.
    let roots = match isolation {
        Some(root) => super::edit::selected_roots_inside(s, root, false)?,
        None => selected_roots(s)?,
    };
    let symbols = d.symbol_boxes();
    // `selected` holds each selected object's visual bounds, by layer (the isolated object in
    // isolation mode), with the index there of its ancestor directly inside it. Symbol instances
    // are measured by their art.
    let mut selected: BTreeMap<NodeId, Vec<(usize, Rect)>> = BTreeMap::new();
    for id in &roots {
        let Some(layer) = isolation.or_else(|| d.layer_of(*id)) else { continue };
        // The selected object's ancestor directly inside the layer.
        let anc = d.ancestry(*id).unwrap_or_default();
        let Some(pos) = anc.iter().position(|a| *a == layer) else { continue };
        let top = anc.get(pos + 1).copied().unwrap_or(*id);
        let Some(b) = d.node(*id).and_then(|n| n.visual_bounds_with(&symbols)) else { continue };
        let Some((_, idx, _)) = d.position(top) else { continue };
        selected.entry(layer).or_default().push((idx, b));
    }
    // The loop walks up each layer once, or the isolated object in isolation mode. Each object that
    // is not selected and overlaps a selected object below it is locked (Lock) or hidden (Hide). In
    // isolation mode the selected objects are locked or hidden too.
    let roots: HashSet<NodeId> = roots.into_iter().collect();
    let mut hits: BTreeSet<NodeId> = BTreeSet::new();
    if isolation.is_some() {
        hits.extend(roots.iter().copied());
    }
    for (layer, mut below) in selected {
        below.sort_by_key(|(idx, _)| *idx);
        let mut below = below.into_iter().peekable();
        // `under` holds the bounds of the selected objects below the object at `i`.
        let mut under: Vec<Rect> = vec![];
        for (i, n) in d.children(Some(layer)).into_iter().flatten().enumerate() {
            while let Some((_, b)) = below.next_if(|(idx, _)| *idx < i) {
                under.push(b);
            }
            if under.is_empty() || roots.contains(&n.id) {
                continue;
            }
            if n.visual_bounds_with(&symbols).is_some_and(|nb| under.iter().any(|b| nb.intersect(*b).area() > 0.0 || nb.contains(b.center()))) {
                hits.insert(n.id);
            }
        }
    }
    // When there is no object above, or every one is locked (Lock) or hidden (Hide) already, the
    // document and its undo history stay as they are, and selected objects that are hidden or
    // locked are deselected.
    if hits.iter().all(|id| d.node(*id).is_none_or(|n| if lock { n.locked } else { !n.visible })) {
        s.select(|d, sel| sel.deselect_uneditable(d))?;
        return Ok(json!({ "count": hits.len() }));
    }
    let label = if lock { "Lock" } else { "Hide" };
    let n = hits.len();
    s.edit(label, |d, sel| {
        for id in &hits {
            if let Some(n) = d.node_mut(*id) {
                if lock {
                    n.locked = true;
                } else {
                    n.visible = false;
                }
            }
        }
        sel.deselect_uneditable(d);
        Ok(())
    })?;
    Ok(json!({ "count": n }))
}

fn other_layers(s: &mut Session, lock: bool) -> Result<Value> {
    let st = s.doc()?;
    // In isolation mode the other layers lie outside the isolated group, layer or sublayer, so the
    // document and its undo history stay as they are.
    if super::ordinary_isolation(st).is_some() {
        return Ok(json!({ "count": 0 }));
    }
    let keep: Vec<NodeId> = st.selection.objects.iter().filter_map(|id| st.doc.ancestry(*id)).flatten().collect();
    let others: Vec<NodeId> = st.doc.layers.iter().map(|l| l.id).filter(|l| !keep.contains(l)).collect();
    let n = others.len();
    // When there is no other layer, or every one is locked (Lock) or hidden (Hide) already, the
    // document and its undo history stay as they are.
    if others.iter().all(|id| st.doc.node(*id).is_none_or(|l| if lock { l.locked } else { !l.visible })) {
        return Ok(json!({ "count": n }));
    }
    s.edit(if lock { "Lock Others" } else { "Hide Others" }, |d, _| {
        for id in &others {
            if let Some(n) = d.node_mut(*id) {
                if lock {
                    n.locked = true;
                } else {
                    n.visible = false;
                }
            }
        }
        Ok(())
    })?;
    Ok(json!({ "count": n }))
}

/// Returns the objects [`super::select::walk_selectable`] visits that are not among the selected objects `roots` and
/// hold none of them. A selected layer and its objects count as selected. The walk goes into a plain group, but not a Shaper
/// group, that holds a selected object. With `lock`, it also goes into a clip group or compound path that holds one,
/// and includes guide paths while `guides_locked`. Without `lock`, guide paths and the objects that hold one are left
/// out while `guides_locked`; a clip group, Shaper group, compound path and every other object that holds a selected
/// object or such a guide are left out with their members.
fn unselected(
    d: &vectorcraft_doc::Document,
    iso: Option<NodeId>,
    selection: &[NodeId],
    roots: &[NodeId],
    guides_locked: bool,
    lock: bool,
) -> Vec<NodeId> {
    /// Pushes the visible guide paths in `n`, `n` included, locked ones too.
    fn shown_guides(n: &vectorcraft_doc::Node, out: &mut Vec<NodeId>) {
        if !n.visible {
            return;
        }
        if matches!(n.kind, NodeKind::Path { guide: true, .. }) {
            out.push(n.id);
        }
        for c in n.children().into_iter().flatten() {
            shown_guides(c, out);
        }
    }
    let mut roots: HashSet<NodeId> = roots.iter().copied().collect();
    let layers = || selection.iter().filter_map(|id| d.node(*id)).filter(|n| n.is_layer());
    roots.extend(layers().map(|l| l.id));
    roots.extend(layers().flat_map(|l| l.layer_art(true)));
    let mut kept: Vec<NodeId> = roots.iter().copied().collect();
    if guides_locked && !lock {
        super::select::walk_selectable(d, iso, |n| {
            if matches!(n.kind, NodeKind::Path { guide: true, .. }) {
                kept.push(n.id);
            }
            // The walk skips locked objects, so the guide paths in them are looked for here.
            for c in n.children().into_iter().flatten().filter(|c| c.locked) {
                shown_guides(c, &mut kept);
            }
            true
        });
    }
    let holds: HashSet<NodeId> = d.index_paths(kept).values().filter_map(|p| d.ancestry_at(p)).flatten().collect();
    let mut out = vec![];
    super::select::walk_selectable(d, iso, |n| {
        if !holds.contains(&n.id) {
            out.push(n.id);
            return false;
        }
        !roots.contains(&n.id)
            && (matches!(n.kind, NodeKind::Group { clip: false, .. }) && n.extras().shaper.is_none()
                || lock && (matches!(n.kind, NodeKind::Group { clip: true, .. } | NodeKind::Compound { .. })))
    });
    out
}

fn unselected_art(s: &mut Session, lock: bool) -> Result<Value> {
    // In isolation mode the isolated object itself does not count as a selected object.
    let iso = super::ordinary_isolation(s.doc()?);
    let roots = match iso {
        Some(root) => super::edit::selected_roots_inside(s, root, true)?,
        None => selected_roots_to_transform(s)?,
    };
    let guides_locked = s.menu.guides_locked;
    let st = s.doc()?;
    let selection: Vec<NodeId> = match iso {
        Some(root) => st.selection.objects.iter().copied().filter(|id| super::inside_isolation(&st.doc, root, *id)).collect(),
        None => st.selection.objects.to_vec(),
    };
    let ids = unselected(&st.doc, st.isolation, &selection, &roots, guides_locked, lock);
    // With nothing to lock (Lock) or hide (Hide), the document and its undo history stay as they are.
    if !ids.is_empty() {
        s.edit(if lock { "Lock" } else { "Hide" }, |d, _| {
            // Locking and hiding move no node in the tree, so the paths found up front stay right.
            let paths = d.index_paths(ids.iter().copied());
            for id in &ids {
                if let Some(n) = paths.get(id).and_then(|p| d.node_mut_at(p)) {
                    if lock {
                        n.locked = true;
                    } else {
                        n.visible = false;
                    }
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({ "count": ids.len() }))
}

// ---------- Transform Each ----------

/// The maximum Move displacement in points, allowing a move across the full canvas.
pub fn transform_each_move_limit(coord_limit: f64) -> f64 {
    (2.0 * coord_limit).max(1.0e7)
}

/// Small deterministic PRNG (xorshift64*) for Transform Each → Random.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn about(o: Point, a: Affine) -> Affine {
    Affine::translate(o.to_vec2()) * a * Affine::translate(-o.to_vec2())
}

/// The largest width or height (pt) an Absolute Transform Each takes, so coordinates stay finite.
const MAX_ABSOLUTE: f64 = 1.0e7;

/// The box a symbol instance or any other object has of its own, rotated with it, as the Transform
/// panel and the Control bar show it: Absolute Transform Each measures its targets on this, with
/// `symbols` shared so many instances of one symbol measure its art once.
fn own_box(doc: &vectorcraft_doc::Document, id: NodeId, symbols: &vectorcraft_doc::SymbolBoxes) -> Option<Rect> {
    doc.oriented_bounds_with(&[id], false, symbols).map(|b| b.rect)
}

/// Whether Absolute scaling by `target` leaves a side of `current` as it is, to within a millionth
/// of the size: a square turned 45° measures 100.00000000000001 in its own box, and the size it
/// shows must not scale it.
fn keeps_size(target: f64, current: f64) -> bool {
    (scale_factor(target, current) - 1.0).abs() <= 1.0e-9
}

/// The factor that takes `current` to `target` (Absolute Transform Each). A side of 0 (a line)
/// keeps its factor 1, since no factor gives it another size, and the factor is bounded as the
/// moves are, so a hairline side can't throw coordinates past what a document can hold.
fn scale_factor(target: f64, current: f64) -> f64 {
    if current.abs() > 1.0e-9 { (target / current).clamp(-1.0e7, 1.0e7) } else { 1.0 }
}

/// `object.transformEachByKey`: turns the Control bar's Transform Each switch on or off.
fn transform_each_by_key(s: &mut Session, p: &Value) -> Result<Value> {
    let on = switch_or(p, "on", !s.prefs.transform_key_object_each, "object.transformEachByKey")?;
    s.prefs.transform_key_object_each = on;
    s.note_journal("on", json!(on));
    Ok(json!({ "on": on }))
}

fn transform_each(s: &mut Session, p: &Value) -> Result<Value> {
    transform_each_as(s, p, "Transform Each")
}

/// Object → Transform → Transform Again (⌘D) repeating a Transform Each: the same per-object
/// transform again (or another copy), run as the command so each object turns about its own
/// bounds (see [`transform_again`](super::object::transform_again)).
pub(crate) fn transform_each_again(s: &mut Session, p: &Value) -> Result<Value> {
    transform_each_as(s, p, "Transform Again")
}

/// Transform Each parameters for Transform Again. Each Repeater uses its own extent setting when omitted.
/// A saved step uses the nearest limit for its reference, seed, scale and move.
pub(crate) fn repeated_each_params(p: &Value, coord_limit: f64) -> Value {
    let mut params = p.clone();
    if let Some(params) = params.as_object_mut() {
        params.remove("repeaterExtentDefault");
    }
    if let Some(on) = super::object::repeater_extent_option(p) {
        params["repeaterExtent"] = json!(on);
    }
    let number = |key: &str| p.get(key).and_then(Value::as_f64);
    if number("reference").is_some_and(|n| n > LAST_REFERENCE) {
        params["reference"] = json!(LAST_REFERENCE);
    }
    if number("seed") == Some(0.0) {
        params["seed"] = json!(1);
    } else if seed_overflow(p).is_some() {
        params["seed"] = json!(u64::MAX);
    }
    // test-lint: allow ignored-type Transform Each has run with these params, and it refuses a `relative` of another type
    for (key, limit) in each_limits(bool_or(p, "relative", true), coord_limit) {
        if let Some(v) = number(key).filter(|v| v.abs() > limit) {
            params[key] = json!(limit.copysign(v));
        }
    }
    params
}

/// Transform Each limits in either direction. Relative scale uses percent. Absolute scale and move use points.
fn each_limits(relative: bool, coord_limit: f64) -> [(&'static str, f64); 4] {
    let scale = if relative { 100_000.0 } else { MAX_ABSOLUTE };
    let reach = transform_each_move_limit(coord_limit);
    [("scaleH", scale), ("scaleV", scale), ("moveH", reach), ("moveV", reach)]
}

/// Reads Transform Each scale and move values. Omitted values return `None`.
/// A live call rejects values outside the range. A saved step uses the nearest limit.
fn each_numbers(p: &Value, relative: bool) -> Result<[Option<f64>; 4]> {
    let mut out = [None; 4];
    for (slot, (key, limit)) in out.iter_mut().zip(each_limits(relative, crate::coord_limit())) {
        *slot = param_in(p, key, (-limit, limit), "object.transformEach")?;
    }
    Ok(out)
}

/// Whether a live Transform Each that only moves objects on a standard canvas gives a move past the
/// limit, which is wider than the canvas: every object would leave the drawing area, and the error says
/// so instead of naming the range. A scale, a turn, a reflection or a Random share could keep an object
/// there, and without Transform Objects only pattern tiles move, so then the error names the range.
/// `turned` is whether it also rotates, reflects or has Random on.
fn moves_off_canvas(doc: &vectorcraft_doc::Document, p: &Value, relative: bool, turned: bool) -> bool {
    let reach = transform_each_move_limit(doc.coord_limit());
    let far = |key: &str| p.get(key).and_then(Value::as_f64).is_some_and(|v| v.abs() > reach);
    // A scale left out keeps the size, and so does 100% with Relative.
    let same = relative.then_some(100.0);
    let full_size = ["scaleH", "scaleV"].iter().all(|key| p.get(key).and_then(Value::as_f64).is_none_or(|v| Some(v) == same));
    let only_moves = full_size && !turned && super::object::transforms_objects(p);
    only_moves && !super::is_reading_saved_step() && !doc.canvas.is_infinite() && (far("moveH") || far("moveV"))
}

/// The last point of the 9-point grid that Transform Each's `reference` counts from 0.
const LAST_REFERENCE: f64 = 8.0;

/// Transform Each's `reference`, an index into the 9-point grid (4, the center, when left out).
fn each_reference(p: &Value) -> Result<usize> {
    const C: &str = "object.transformEach";
    let reference = number_or(p, "reference", 4.0, C)?;
    if reference < 0.0 || reference.fract() != 0.0 {
        return Err(bad(C, "`reference` must be a whole number"));
    }
    in_range(reference, "reference", (0.0, LAST_REFERENCE), C).map(|n| n as usize)
}

fn seed_overflow(p: &Value) -> Option<f64> {
    let seed = p.get("seed")?;
    if seed.as_u64().is_some() {
        return None;
    }
    // Converting u64::MAX to f64 rounds up to 2^64.
    seed.as_f64().filter(|&n| n >= u64::MAX as f64)
}

/// Transform Each's `seed`, which [`Rng`] needs to be 1 or more.
fn each_seed(p: &Value) -> Result<u64> {
    const C: &str = "object.transformEach";
    if !super::is_reading_saved_step()
        && let Some(n) = seed_overflow(p)
    {
        return Err(bad(C, format!("`seed` must be at most {}, not {n}", u64::MAX)));
    }
    match whole_or(p, "seed", 0x9E37_79B9_7F4A_7C15, C)? {
        0 => at_least(0.0, "seed", 1.0, C).map(|n| n as u64),
        seed => Ok(seed),
    }
}

/// [`transform_each`] under an undo label. Outside an interaction it records what Transform Again
/// repeats; a dialog's preview records it as it commits (`Session::commit_interaction`).
fn transform_each_as(s: &mut Session, p: &Value, label: &str) -> Result<Value> {
    let roots = selected_roots(s)?;
    check_numbers(p, &["scaleH", "scaleV", "moveH", "moveV", "rotate"], "object.transformEach")?;
    // Relative (the default) scales each object by a percentage of its own size; Absolute
    // (`relative: false`, the dialog's Absolute) takes each object to the width and height given,
    // a side left out staying as it is.
    let relative = switch_or(p, "relative", true, "object.transformEach")?;
    let rot = f64_or(p, "rotate", 0.0);
    let rx = switch_or(p, "reflectX", false, "object.transformEach")?;
    let ry = switch_or(p, "reflectY", false, "object.transformEach")?;
    let random = switch_or(p, "random", false, "object.transformEach")?;
    let copy = switch_or(p, "copy", false, "object.transformEach")?;
    let switches = ["strokes", "corners", "objects", "patterns", "symbolArtStrokes", "repeaterExtent", "repeaterExtentDefault"];
    check_switches(p, &switches, "object.transformEach")?;
    if moves_off_canvas(&s.doc()?.doc, p, relative, rot != 0.0 || rx || ry || random) {
        // As the check of the moved art words it, so that a commit after a refused preview reports it.
        return Err(EngineError::Other(crate::OFF_DRAWING_AREA_ERR.into()));
    }
    let [sh, sv, mh, mv] = each_numbers(p, relative)?;
    let (sh, sv) = if relative { (sh.or(Some(100.0)), sv.or(Some(100.0))) } else { (sh, sv) };
    let (mh, mv) = (mh.unwrap_or(0.0), mv.unwrap_or(0.0));
    let refi = each_reference(p)?;
    let objects = super::object::transforms_objects(p);
    if sh == Some(0.0) || sv == Some(0.0) {
        return Err(bad("object.transformEach", "scale must be non-zero"));
    }
    let mut rng = Rng(each_seed(p)?);
    let relative_scale = relative && (sh != Some(100.0) || sv != Some(100.0));
    let mut sc = if !relative || relative_scale { super::object::scaling(s, p) } else { Default::default() };
    sc.patterns = super::object::transform_patterns(s, p, &roots)?;
    // Note the resize mode for scaling or when an override is given.
    if relative_scale || (!relative && (sh.is_some() || sv.is_some())) || super::object::repeater_extent_option(p).is_some() {
        let doc = &s.doc()?.doc;
        let resize = super::object::ExtentUse::of(doc, &doc.index_paths(roots.iter().copied()), super::object::repeater_extent(s, p));
        resize.note(s);
        sc.repeater_extent = resize.extent;
        sc.repeater_choice = resize.undecided;
    }
    // The objects that can change: with Transform Objects off, those with pattern tiles to move.
    let changing = match (objects, sc.patterns) {
        (true, _) => roots.clone(),
        (false, true) => super::object::with_pattern_tiles(&s.doc()?.doc, &roots),
        (false, false) => vec![],
    };
    // With no object to transform, or without a copy when nothing would change (both scales 100%
    // or, with Absolute, the size each of `changing` already has, and no move, rotation or
    // reflection, with or without Random, or Transform Objects off with no pattern tiles to move),
    // the document, its undo history and what Transform Again repeats stay as they are.
    let scales_change = if relative {
        relative_scale
    } else {
        let doc = &s.doc()?.doc;
        let symbols = doc.symbol_boxes();
        changing.iter().any(|id| {
            own_box(doc, *id, &symbols)
                .is_some_and(|b| sh.is_some_and(|v| !keeps_size(v, b.width())) || sv.is_some_and(|v| !keeps_size(v, b.height())))
        })
    };
    let still = !scales_change && mh == 0.0 && mv == 0.0 && rot == 0.0 && !rx && !ry;
    if roots.is_empty() || (!copy && (still || changing.is_empty())) {
        return Ok(ids_json(&roots));
    }
    let extent_check = super::object::RepeaterExtentCheck::default();
    let edit = |d: &mut vectorcraft_doc::Document, sel: &mut vectorcraft_doc::Selection, record: &mut dyn FnMut(NodeId, Affine, Scaling)| {
        let targets = if copy { duplicate_in(d, sel, &roots, Affine::IDENTITY)? } else { roots.clone() };
        // The document before the transform, copies included, for the Repeater layout check below.
        let before_extent = (objects && sc.repeater_extent != RepeaterExtent::Whole && scales_change).then(|| vectorcraft_doc::Document::clone(d));
        let on_area_before = if objects { super::object::on_drawing_area(d, &targets) } else { Vec::new() };
        // Measure each object's geometric bounds first, with symbol instances measured by their art.
        let symbols = d.symbol_boxes();
        let boxes: Vec<Option<Rect>> = targets.iter().map(|id| d.node(*id).and_then(|n| n.geometric_bounds_with(&symbols))).collect();
        let own: Vec<Option<Rect>> = targets.iter().map(|id| own_box(d, *id, &symbols)).collect();
        let mut extent_targets = Vec::new();
        // Where blends draw the objects whose pattern tiles alone move, found before any paint changes.
        let tiles_only = !objects && sc.patterns;
        let drawn: HashMap<NodeId, Affine> =
            if tiles_only { drawn_transforms(d, targets.iter().copied()).into_iter().collect() } else { HashMap::new() };
        let corners = d.corner_placements(targets.iter().copied().filter(|_| objects));
        let mut moves = vec![];
        let mut masks = TransformedMasks::default();
        for ((id, b), own) in targets.iter().zip(boxes).zip(own) {
            let Some(b) = b else { continue };
            let own = own.unwrap_or(b);
            // Relative scales by a percentage of the object's size; Absolute takes it to the size
            // given, measured on the object's own box, rotated with it, as the dialog shows it (so
            // objects of different sizes come out alike, and a rotated shape keeps its size).
            let (own_w, own_h) = (own.width(), own.height());
            let (mut k_sh, mut k_sv) = (
                sh.map(|v| if relative { v / 100.0 } else { scale_factor(v, own_w) }),
                sv.map(|v| if relative { v / 100.0 } else { scale_factor(v, own_h) }),
            );
            let (mut k_mh, mut k_mv, mut k_rot) = (mh, mv, rot);
            if random {
                // Five draws whatever the scales are, so a seed gives the moves and the rotation
                // the same values whether a side is scaled or not.
                let [r_sh, r_sv, r_mh, r_mv, r_rot] = [rng.next(), rng.next(), rng.next(), rng.next(), rng.next()];
                // The same horizontal and vertical scale take one share, so the object scales
                // evenly (#9320).
                let r_sv = if sh == sv { r_sh } else { r_sv };
                k_sh = k_sh.map(|v| 1.0 + (v - 1.0) * r_sh);
                k_sv = k_sv.map(|v| 1.0 + (v - 1.0) * r_sv);
                k_mh = mh * (r_mh * 2.0 - 1.0);
                k_mv = mv * (r_mv * 2.0 - 1.0);
                k_rot = rot * (r_rot * 2.0 - 1.0);
            }
            // The object's own box, turned with it, as the dialog shows it:
            // the scales act along its axes, about that box's reference point, so a turned square
            // keeps its shape and the size the dialog shows is the one it takes.
            let frame = vectorcraft_doc::OrientedBox { angle: d.bbox_angle(&[*id]), rect: own };
            let o = frame.reference_point(refi);
            // Reflect X / Reflect Y match Object › Transform › Transform Each and Effect › Distort › Transform:
            // Reflect X flips left-right (negate x), Reflect Y flips top-bottom (negate y).
            let refl = Affine::scale_non_uniform(if rx { -1.0 } else { 1.0 }, if ry { -1.0 } else { 1.0 });
            let scale = Affine::rotate(-k_rot.to_radians()) * refl * Affine::scale_non_uniform(k_sh.unwrap_or(1.0), k_sv.unwrap_or(1.0));
            let (shift, turn) = (Affine::translate((k_mh, k_mv)), about(o, frame.conjugate(scale)));
            let mut m = shift * turn;
            if tiles_only {
                // On the canvas the pattern tiles turn and scale about the reference point
                // where a blend draws the object.
                if let Some(&drawn) = drawn.get(id) {
                    m = shift * drawn * turn * drawn.inverse();
                }
                moves.push((*id, m));
            }
            let stretch = super::object::can_resize_repeater_extent(m);
            let sc = if stretch { sc } else { sc.with_repeaters_whole() };
            if let Some(n) = d.node_mut(*id) {
                if let Some(placement) = corners.get(id) {
                    n.start_corner_axes(*placement, Some((m, sc.repeater_extent)));
                }
                super::object::transform_node(n, m, sc, objects, &mut masks);
                if objects && stretch {
                    extent_targets.push(*id);
                }
                if objects && !copy {
                    record(*id, m, sc);
                }
            }
            if objects {
                super::object::keep_compound_aligned(d, *id, sc, &mut masks);
            }
        }
        if let Some(before) = before_extent {
            extent_check.record(before, extent_targets, sc.repeater_extent);
        }
        super::object::transform_character_tiles(d, &moves);
        super::object::ensure_stayed_on_drawing_area(d, &on_area_before)?;
        Ok(targets)
    };
    let ids = s.edit_with_mesh_transforms_validated(label, edit, |stage| extent_check.validate(stage, label))?;
    let in_batch = s.batch_stash.is_some();
    let st = s.doc_mut()?;
    if crate::history::TransformAgain::keeps_step(st, in_batch) {
        let mut params = repeated_each_params(p, st.doc.coord_limit());
        if sc.strokes {
            params["symbolArtStrokes"] = json!(sc.symbol_art_strokes);
        }
        crate::history::TransformAgain::record_step(st, in_batch, true, Some(crate::LastTransform::Each(params)), None);
    }
    Ok(ids_json(&ids))
}

/// `doc` rendered over `region` with `opts` in color model `color` (premultiplied RGBA).
/// The background of `opts`, when present, is opaque and under all of `region`.
fn render_pixels(
    doc: &vectorcraft_doc::Document,
    region: Rect,
    scale: f64,
    opts: &vectorcraft_render::RenderOptions,
    color: RasterColorModel,
) -> Result<vectorcraft_render::Rendered> {
    // No side longer than the renderer draws: it would cut the image off there. The sides are
    // measured in the renderer's whole pixels.
    let side = vectorcraft_render::MAX_RASTER_SIDE;
    let (w, h) = vectorcraft_render::region_pixels(region, scale);
    if region.width() * region.height() * scale * scale > MAX_PIXELS || w > side || h > side {
        return Err(EngineError::Other("image would be too large; lower the resolution".into()));
    }
    let mut img = vectorcraft_render::Renderer::for_pictures().render_region_with(doc, region, scale, opts);
    color.convert_pixels(&mut img.pixels, opts.background.is_some());
    Ok(img)
}

/// The warnings from drawing a raster image. `strokes` holds the counts of white strokes left in
/// halftone dots and brush pieces refused at the stroke limit before the draw.
fn raster_warnings(failed: u64, band_fallbacks: u64, contours: (usize, usize), strokes: (u64, u64)) -> Vec<&'static str> {
    let (uncut_before, cut_before) = strokes;
    super::rasterfx::undecoded_warning(failed)
        .into_iter()
        .chain(super::rasterfx::rasterize_band_warning(band_fallbacks))
        .chain(super::rasterfx::contour_warnings(contours))
        .chain(super::rasterfx::uncut_strokes_warning(uncut_before))
        .chain(super::rasterfx::cut_brush_warning(cut_before))
        .collect()
}

/// [`render_pixels`] as a PNG, with its width, height, and drawing warnings, for an image that takes
/// the place of the art ([`rasterfx::refuse_without_inks`](super::rasterfx::refuse_without_inks)).
fn render_png(
    doc: &vectorcraft_doc::Document,
    region: Rect,
    scale: f64,
    opts: &vectorcraft_render::RenderOptions,
    color: RasterColorModel,
) -> Result<(Vec<u8>, u32, u32, Vec<&'static str>)> {
    let failed = vectorcraft_render::decode_failures();
    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let contours = super::rasterfx::contour_counts();
    let strokes = (vectorcraft_render::addons::halftone::uncut_strokes(), vectorcraft_brush::strokes_cut());
    let img = render_pixels(doc, region, scale, opts, color)?;
    super::rasterfx::refuse_without_inks(failed)?;
    let warnings = raster_warnings(failed, band_fallbacks, contours, strokes);
    Ok((img.to_png().map_err(EngineError::Other)?, img.width, img.height, warnings))
}

/// `doc` over `region` as a CMYK image of its ink amounts (as CMYK exports draw them) that declares the
/// resolution it is drawn at, with the transparency of `img` (the same art in screen colours) as a
/// greyscale PNG when it has any: a CMYK image keeps no alpha of its own.
fn cmyk_raster(
    doc: &vectorcraft_doc::Document,
    region: Rect,
    scale: f64,
    opts: &vectorcraft_render::RenderOptions,
    img: &vectorcraft_render::Rendered,
) -> Result<(vectorcraft_doc::ImageBlob, Option<Vec<u8>>)> {
    let inks = vectorcraft_render::Renderer::for_pictures().render_region_inks(doc, region, scale, opts);
    let alpha = img.pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    let pixels = super::rasterfx::InkPixels::new(img.width, img.height, inks, alpha);
    let blob = pixels.image(scale * 72.0).ok_or_else(|| EngineError::Other("the CMYK image couldn't be written".into()))?;
    Ok((blob, pixels.mask(Default::default()).map_err(EngineError::Other)?))
}

/// The image Object › Rasterize makes of some art, before it goes in a document
/// ([`rasterize_art`]).
#[derive(Clone)]
pub(crate) struct Rasterized {
    /// A PNG (greyscale for the Grayscale colour model), a 1-bit TIFF or greyscale PNG for Bitmap
    /// ([`vectorcraft_render::Rendered::to_bilevel`]), or a CMYK image of the art's inks
    /// ([`cmyk_raster`]). It declares the resolution `ppi`.
    pub(super) blob: vectorcraft_doc::ImageBlob,
    /// A CMYK image's transparency, a greyscale PNG: it becomes the image's opacity mask.
    pub(super) alpha: Option<Vec<u8>>,
    /// The pixels per inch the art is drawn at.
    pub(super) ppi: f64,
    width: u32,
    height: u32,
    /// Image pixels → document.
    xf: Affine,
    /// The art's outline, with Create Clipping Mask.
    clip: Option<(PathData, craft_geom::FillRule)>,
    /// The drawing warnings for this image.
    warnings: Vec<&'static str>,
}

impl Rasterized {
    /// The image as a new object of `d` (its pixels in `d.images`), in a clip group with the art's
    /// outline when it has one.
    pub(crate) fn into_node(self, d: &mut vectorcraft_doc::Document) -> Node {
        let image = |d: &mut vectorcraft_doc::Document, blob: vectorcraft_doc::ImageBlob| {
            let key = unique_key(d, "raster");
            d.images.insert(key.clone(), blob);
            let image =
                ImageObject { key, width: self.width, height: self.height, xf: self.xf, link: None, placement: Default::default(), pixels: None };
            Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)))
        };
        let mut node = image(d, self.blob);
        if let Some(png) = self.alpha {
            let art = image(d, vectorcraft_doc::ImageBlob::png_at(png, (self.ppi, self.ppi)));
            node.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        }
        match self.clip {
            Some((path, rule)) => super::rasterfx::clip_group(d, path, rule, node),
            None => node,
        }
    }
}

/// The bounds of what each of `nodes` draws in the image Object › Rasterize makes of them, which
/// leaves out guides and template layers ([`vectorcraft_render::rasterize_bounds`]), and whether they
/// draw anything. When the nodes hold nothing else, the guides and template layers are measured, and
/// the image is blank.
fn rasterize_bounds(doc: &vectorcraft_doc::Document, nodes: &[Node]) -> (Vec<Rect>, bool) {
    let doc = doc.with_open_fills_hidden();
    let symbols = doc.symbol_boxes();
    let measured = |measure: fn(&vectorcraft_doc::SymbolBoxes, &Node) -> Option<Rect>| -> Vec<Rect> {
        nodes.iter().filter_map(|n| measure(&symbols, &doc.with_open_fills_hidden_in(n))).collect()
    };
    let drawn = measured(vectorcraft_render::rasterize_bounds_with);
    if drawn.is_empty() { (measured(vectorcraft_render::drawn_bounds_with), false) } else { (drawn, true) }
}

/// The warning of a Rasterize whose clipping path is larger than its image ([`cropped_clip`]).
const UNCUT_CLIP: &str = "the clipping path could not be cut to clipBounds and is the whole outline of the art";

/// The part of the art's outline `path` inside `rect`, the area of the image that Rasterize makes with
/// `clipBounds`, so type does not wrap around art that is not in the image. The whole outline, with
/// [`UNCUT_CLIP`], when that part is empty or the outline is too complex to cut.
fn cropped_clip(path: PathData, rule: craft_geom::FillRule, rect: Rect) -> (PathData, craft_geom::FillRule, Option<&'static str>) {
    if path.control_bounds().is_none_or(|b| rect.union(b) == rect) {
        return (path, rule, None);
    }
    match super::cut::intersect(&path, rule, &craft_geom::shapes::rectangle(rect)) {
        Ok(inside) if !inside.subpaths.is_empty() => (inside, craft_geom::FillRule::NonZero, None),
        _ => (path, rule, Some(UNCUT_CLIP)),
    }
}

/// Object › Rasterize's image of `nodes` (drawn also where hidden) with the params `p` of command
/// `cmd`, each defaulting to `doc`'s raster effects settings: over the bounds of what the art draws
/// ([`rasterize_bounds`]) and the room around them, in whole pixels. With `inks`,
/// a CMYK document's colour model makes a CMYK image ([`cmyk_raster`]); otherwise images are PNGs,
/// greyscale for the Grayscale and Bitmap colour models (an opaque Bitmap image is a 1-bit TIFF).
/// The image declares the resolution it is drawn at.
/// `fine_images` draws it as finely as its images need ([`RenderOptions::fine_images`]), and
/// `overprints` as Overprint Preview draws it ([`RenderOptions::overprint_preview`]).
pub(crate) fn rasterize_art(
    doc: &vectorcraft_doc::Document,
    nodes: Vec<Node>,
    p: &Value,
    cmd: &str,
    inks: bool,
    fine_images: bool,
    overprints: bool,
) -> Result<Rasterized> {
    rasterize_art_showing(doc, nodes, None, p, cmd, inks, (fine_images, overprints, false))
}

/// [`rasterize_art`] of `nodes`, using `shown` for the pixels when given. The image still uses `nodes`
/// for its bounds and clipping outline. With `shown`, measuring the bounds may use incomplete effects
/// ([`vectorcraft_render::effects::measuring_effects`]). The outline and pixels are still checked in an
/// evaluation that requires whole effects. With `in_place`, `nodes` are objects of `doc` and knock each
/// other out as the layers and groups around them say ([`isolated_objects`]).
fn rasterize_art_showing(
    doc: &vectorcraft_doc::Document,
    nodes: Vec<Node>,
    shown: Option<Vec<Node>>,
    p: &Value,
    cmd: &str,
    inks: bool,
    (fine_images, overprints, in_place): (bool, bool, bool),
) -> Result<Rasterized> {
    check_numbers(p, &["ppi"], cmd)?;
    let ppi = f64_or(p, "ppi", doc.raster_effects_ppi);
    if !(1.0..=2400.0).contains(&ppi) {
        return Err(bad(cmd, "ppi must be between 1 and 2400"));
    }
    // The document's raster effects settings, changed by the params.
    let mut look = doc.raster_effects.clone();
    let mut background = (look.background == vectorcraft_doc::Background::White).then_some([255; 3]);
    let mut anti_alias = if look.anti_alias { AntiAlias::Art } else { AntiAlias::None };
    for (k, v) in p.as_object().into_iter().flatten().filter(|(key, _)| super::given(p, key).is_some()) {
        match k.as_str() {
            "background" => background = fileio::background(v).map_err(|e| bad(cmd, e))?,
            "antiAlias" => {
                anti_alias = match v {
                    Value::Bool(b) => {
                        if *b {
                            AntiAlias::Art
                        } else {
                            AntiAlias::None
                        }
                    }
                    v => fileio::anti_alias(v.as_str().unwrap_or_default()).map_err(|e| bad(cmd, e))?,
                }
            }
            "padding" | "addAround" => look.add_around = super::rasterfx::add_around(v, cmd, k)?,
            "colorModel" => look.color_model = super::rasterfx::color_model(v, doc.color_mode, cmd)?,
            "clippingMask" => look.clipping_mask = v.as_bool().ok_or_else(|| bad(cmd, "clippingMask must be true or false"))?,
            _ => {}
        }
    }
    let raster = RasterExportOptions { ppi, background, anti_alias, ..Default::default() };
    let pad = look.add_around;
    let visible = |nodes: Vec<Node>| -> Vec<Node> {
        nodes
            .into_iter()
            .map(|mut n| {
                n.visible = true;
                n
            })
            .collect()
    };
    let nodes = visible(nodes);
    // What the art draws, its geometry effects and brushes applied.
    let bounds = || vectorcraft_render::effects::stroke::without_lobe_fallback(|| rasterize_bounds(doc, &nodes));
    let (each, draws) = if shown.is_some() { vectorcraft_render::effects::measuring_effects(bounds) } else { bounds() };
    let b = each.iter().fold(None, |acc, r| craft_geom::union_opt(acc, Some(*r)));
    let drawn = b.ok_or_else(|| bad(cmd, "selection has no bounds"))?;
    let image = vectorcraft_render::effects::Rasterize {
        ppi: Some(ppi),
        color_model: look.color_model,
        white: background.is_some(),
        anti_alias: anti_alias != AntiAlias::None,
        hinted: anti_alias == AntiAlias::Type,
        clipping_mask: look.clipping_mask,
        add_around: pad,
    };
    let mut b = drawn.inflate(pad, pad);
    let mut clip_bounds = None;
    if let Some(v) = super::given(p, "clipBounds") {
        let [x0, y0, x1, y1] = super::finite_numbers::<4>(v).ok_or_else(|| bad(cmd, "clipBounds must be four finite numbers [x0, y0, x1, y1]"))?;
        if x1 <= x0 || y1 <= y0 {
            return Err(bad(cmd, "clipBounds must have x1 greater than x0 and y1 greater than y0"));
        }
        let clip_rect = Rect::new(x0, y0, x1, y1);
        // The rectangle must reach the art itself, not only the padding around it or the gap
        // between two of the selected objects or between the members of a group.
        let reaches = |r: &Rect| {
            let on = r.intersect(clip_rect);
            on.width() > 0.0 && on.height() > 0.0
        };
        let art_in = || {
            vectorcraft_render::effects::stroke::without_lobe_fallback(|| nodes.iter().any(|n| vectorcraft_render::rasterizes_in(doc, n, clip_rect)))
        };
        let art_in = || if shown.is_some() { vectorcraft_render::effects::measuring_effects(art_in) } else { art_in() };
        if !each.iter().any(reaches) || draws && !art_in() {
            return Err(bad(cmd, "clipBounds does not overlap the art"));
        }
        clip_bounds = Some(clip_rect);
        b = b.intersect(clip_rect);
        // The letters lie on the pixels of the clipped image, which can start between those of the whole.
        let clipped = vectorcraft_render::effects::Rasterize { add_around: 0.0, ..image };
        let symbols = doc.symbol_boxes();
        let art = b;
        // Room cut short by the clip moves the pixels, at most once per axis: the right and bottom sides
        // are then measured again from the art.
        for _ in 0..3 {
            let grown = vectorcraft_render::effects::with_letters_room_of(&symbols, &nodes, &clipped, b, clip_bounds);
            let clamped = grown.intersect(clip_rect);
            if (grown.x0 < clamped.x0 && clamped.x0 < b.x0) || (grown.y0 < clamped.y0 && clamped.y0 < b.y0) {
                b = Rect::new(clamped.x0, clamped.y0, art.x1, art.y1);
            } else {
                b = clamped;
                break;
            }
        }
    } else {
        b = vectorcraft_render::effects::with_letters_room_of(&doc.symbol_boxes(), &nodes, &image, drawn, None).inflate(pad, pad);
    }
    let scale = ppi / 72.0;
    // The image covers the bounds in whole pixels.
    let px = |lo: f64, hi: f64| {
        let pixels = (hi - lo) * scale;
        let nearest = pixels.round();
        let error = 8.0 * f64::EPSILON * (lo.abs() + hi.abs()) * scale;
        let pixels = if (pixels - nearest).abs() <= error { nearest } else { pixels };
        vectorcraft_render::effects::Rasterize::whole_pixels(pixels)
    };
    let region = Rect::new(b.x0, b.y0, b.x0 + px(b.x0, b.x1) / scale, b.y0 + px(b.y0, b.y1) / scale);
    // Create Clipping Mask uses the art's outline with its geometry effects applied. The outline
    // places letters on the grid of the image that draws them with Type anti-aliasing.
    let pixels = Affine::scale(scale) * Affine::translate(-region.origin().to_vec2());
    let clip = look
        .clipping_mask
        .then(|| {
            let outlines = nodes.iter().filter_map(|n| {
                let (bp, rule) = vectorcraft_render::drawn_outline_on_pixels(doc, n, pixels, anti_alias)?;
                let mut p = Node::path(n.id, PathData::from_bezpath(&bp), Appearance::default());
                if let NodeKind::Path { rule: r, .. } = &mut p.kind {
                    *r = rule;
                }
                Some(Arc::new(p))
            });
            vectorcraft_render::effects::clip_outline(&Node::group(NodeId(u64::MAX), outlines.collect()))
        })
        .flatten()
        .map(|(bp, rule)| (PathData::from_bezpath(&bp), rule));
    // The image's whole pixels, as they hold what `clipBounds` covers of the ones on its edge.
    let (clip, uncut) = match clip {
        Some((path, rule)) if clip_bounds.is_some() => {
            let (path, rule, uncut) = cropped_clip(path, rule, region);
            (Some((path, rule)), uncut)
        }
        clip => (clip, None),
    };
    let nodes = shown.map_or(nodes, visible);
    let mut tmp = if in_place { isolated_objects(doc, nodes) } else { isolated_doc(doc, nodes) };
    if let Some(rect) = clip_bounds {
        let children = tmp.layers.first_mut().and_then(|layer| Arc::make_mut(layer).children_mut()).map(std::mem::take).unwrap_or_default();
        let art = Node::group(tmp.alloc_id(), children);
        let art = super::rasterfx::clip_group(&mut tmp, craft_geom::shapes::rectangle(rect), craft_geom::FillRule::NonZero, art);
        if let Some(children) = tmp.layers.first_mut().and_then(|layer| Arc::make_mut(layer).children_mut()) {
            children.push(Arc::new(art));
        }
    }
    let opts = vectorcraft_render::RenderOptions { fine_images, overprint_preview: overprints, ..raster.render_options(RasterFormat::Png) };
    let failed = vectorcraft_render::decode_failures();
    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let contours = super::rasterfx::contour_counts();
    let strokes = (vectorcraft_render::addons::halftone::uncut_strokes(), vectorcraft_brush::strokes_cut());
    // Object › Rasterize drops an image that lacks an effect ([`rasterize_whole_art`]), so it is not
    // drawn, or not encoded, once one could not be applied.
    let whole = || {
        let failed = inks && vectorcraft_render::effects::whole_effects_failed();
        if failed { Err(EngineError::Other(RASTERIZE_INCOMPLETE.into())) } else { Ok(()) }
    };
    whole()?;
    let img = render_pixels(&tmp, region, scale, &opts, look.color_model)?;
    whole()?;
    let png =
        |bytes: std::result::Result<Vec<u8>, String>| bytes.map(|b| vectorcraft_doc::ImageBlob::png_at(b, (ppi, ppi))).map_err(EngineError::Other);
    let (blob, alpha) = match look.color_model {
        RasterColorModel::Document if inks && doc.color_mode == vectorcraft_doc::ColorMode::Cmyk => cmyk_raster(&tmp, region, scale, &opts, &img)?,
        RasterColorModel::Document => (png(img.to_png())?, None),
        // Grayscale images, as the colour models say (#6969).
        RasterColorModel::Grayscale => (png(img.to_gray_png())?, None),
        RasterColorModel::Bitmap => {
            let (mime, bytes) = img.to_bilevel(ppi).map_err(EngineError::Other)?;
            (vectorcraft_doc::ImageBlob::new(mime, bytes), None)
        }
    };
    let mut warnings = raster_warnings(failed, band_fallbacks, contours, strokes);
    warnings.extend(uncut);
    let xf = Affine::translate(region.origin().to_vec2()) * Affine::scale(1.0 / scale);
    Ok(Rasterized { blob, alpha, ppi, width: img.width, height: img.height, xf, clip, warnings })
}

/// The objects `ids` names for Rasterize, in paint order: each an object of the active document,
/// listed once, with no locks on it, its descendants, or a layer or group it is in. An object
/// inside another listed one is left out, as `edit::roots_in_paint_order` leaves it out of a selection.
fn rasterize_sources(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let ids = super::checked_ids_param(s, p, "ids", cmd)?;
    let d = &s.doc()?.doc;
    let mut listed = HashSet::with_capacity(ids.len());
    for id in &ids {
        if !listed.insert(*id) {
            return Err(bad(cmd, format!("id {} is listed twice", id.0)));
        }
    }
    let mut roots = Vec::with_capacity(ids.len());
    let locks = d.locked_artboards();
    for id in &ids {
        // The layers and groups from the top down to the object itself.
        let Some(up) = d.ancestry(*id) else { return Err(bad(cmd, format!("no such object id {}", id.0))) };
        if d.node(*id).is_some_and(|n| n.is_layer()) {
            return Err(bad(cmd, format!("id {} is a layer, not an object", id.0)));
        }
        if up.iter().any(|a| a != id && listed.contains(a)) {
            continue;
        }
        let parent = up.len().checked_sub(2).and_then(|i| d.node(up[i]));
        if !parent.is_some_and(|n| matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. })) {
            return Err(bad(cmd, format!("id {} is part of a compound path or another object; give that object's id", id.0)));
        }
        // A clipping path's image would clip its siblings to a rectangle.
        if parent.and_then(Node::clipping_path).is_some_and(|c| c.id == *id) {
            let message = if parent.is_some_and(Node::is_layer) {
                "is a layer's clipping path and cannot be rasterized on its own"
            } else {
                "is a clipping path; give its clip group's id"
            };
            return Err(bad(cmd, format!("id {} {message}", id.0)));
        }
        let mut locked = false;
        if let Some(node) = d.node(*id) {
            node.walk(&mut |n| locked |= n.locked);
        }
        if locked || up.iter().any(|a| d.node(*a).is_some_and(|n| n.locked)) {
            return Err(bad(cmd, format!("id {} is locked, in a locked layer or group, or contains locked art", id.0)));
        }
        if locks.holds_id(*id) {
            return Err(bad(cmd, format!("id {} is on a locked artboard", id.0)));
        }
        if up.iter().any(|a| d.node(*a).is_some_and(|n| !n.visible)) {
            return Err(bad(cmd, format!("id {} is hidden or in a hidden layer or group", id.0)));
        }
        roots.push(*id);
    }
    // The image goes where the last object is, so every object must share its clipping context:
    // the nearest clip group or clipped layer around it, or none.
    let clipper = |id: NodeId| d.ancestry(id).and_then(|up| up.iter().rev().skip(1).copied().find(|a| d.node(*a).is_some_and(Node::clips)));
    if let Some(first) = roots.first() {
        let context = clipper(*first);
        if let Some(other) = roots.iter().find(|id| clipper(**id) != context) {
            return Err(bad(
                cmd,
                format!(
                    "id {} is clipped differently from id {}: the nearest clip group or clipped layer around each object must be the same one, or none for all",
                    other.0, first.0
                ),
            ));
        }
    }
    Ok(vectorcraft_doc::Selection { objects: roots, ..Default::default() }.in_paint_order(d))
}

/// The id of the image in `node`, the node Rasterize makes: the image itself, or the image in its
/// clip group.
fn image_in(node: &Node) -> NodeId {
    match &node.kind {
        NodeKind::Group { children, .. } => children.iter().find(|c| matches!(c.kind, NodeKind::Image(_))).map_or(node.id, |c| c.id),
        _ => node.id,
    }
}

fn rasterize(s: &mut Session, p: &Value) -> Result<Value> {
    super::pathops::with_trim_param(s, p, "object.rasterize", |s| rasterize_selection(s, p))
}

/// Why Object › Rasterize leaves its objects as they are when a geometry effect in them could not be
/// applied in full.
const RASTERIZE_INCOMPLETE: &str = "Rasterize: a geometry effect could not be applied in full";

/// The image that replaces `nodes` ([`rasterize_art`]). Returns an error if a geometry effect needed
/// for the pixels or clipping outline could not be applied in full. When one is found, a second drawing
/// tells whether it counts: only of the art that shows ([`super::flatten::shown_art`]), with the
/// clipping outline of all of `nodes`. The image is always of `nodes`, as hidden art can place what
/// shows, such as crop marks.
fn rasterize_whole_art(doc: &vectorcraft_doc::Document, nodes: Vec<Node>, p: &Value, cmd: &str) -> Result<Rasterized> {
    use vectorcraft_render::effects;

    let draw = |nodes: Vec<Node>, shown: Option<Vec<Node>>| rasterize_art_showing(doc, nodes, shown, p, cmd, true, (false, false, true));
    if let Ok(image) = effects::try_whole_effects(|| draw(nodes.clone(), None)) {
        return image;
    }
    let shown = super::flatten::shown_art(doc, &nodes);
    effects::try_whole_effects(|| draw(nodes.clone(), Some(shown))).map_err(|_| EngineError::Other(RASTERIZE_INCOMPLETE.into()))??;
    draw(nodes, None)
}

/// The child of the innermost object or layer around all of `roots` that is, or holds, the first of them.
fn under_common_holder(d: &vectorcraft_doc::Document, roots: &[NodeId]) -> Option<NodeId> {
    let first = d.ancestry(*roots.first()?)?;
    let mut shared = first.len().saturating_sub(1);
    for id in roots {
        let mut around = d.ancestry(*id)?;
        around.pop();
        shared = first.iter().zip(&around).take(shared).take_while(|(a, b)| a == b).count();
    }
    first.get(shared).copied()
}

/// Replace the source objects with their rendered image in the document.
fn rasterize_selection(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.rasterize";
    let given = p.get("ids").is_some_and(|v| !v.is_null());
    let mut roots = if given { rasterize_sources(s, p, C)? } else { selected_roots(s)? };
    let st = s.doc()?;
    let background = match super::given(p, "background") {
        Some(v) => fileio::background(v).map_err(|e| bad(C, e))?.is_some(),
        None => st.doc.raster_effects.background == vectorcraft_doc::Background::White,
    };
    if !background && !roots.is_empty() {
        // An image without a background would hold nothing of these, and take their hidden fills.
        let drawn = super::effectcmd::DrawnFills::of(&st.doc);
        roots.retain(|id| st.doc.node(*id).is_none_or(|n| !super::effectcmd::only_hidden_fills(&drawn, n)));
        if roots.is_empty() {
            return Err(bad(C, "Don't Fill Open Paths hides the fills, and nothing else would be drawn"));
        }
    }
    let nodes: Vec<Node> = roots.iter().filter_map(|id| st.doc.node(*id).cloned()).collect();
    let failed = vectorcraft_render::decode_failures();
    let mut image = rasterize_whole_art(&st.doc, nodes, p, C)?;
    super::rasterfx::refuse_without_inks(failed)?;
    let (w, h, mut warnings) = (image.width, image.height, std::mem::take(&mut image.warnings));
    if roots.is_empty() {
        return Err(bad(C, "nothing selected"));
    }
    let (id, image_id, wrap_dropped) = s.edit("Rasterize", |d, sel| {
        let threaded = super::threads::frames(d);
        let mut node = image.into_node(d);
        super::object::mark_replacement(d, &roots, &mut node);
        // The image takes the place of the objects in text wrap when they share their options.
        let wrap_dropped = super::textwrap::share_wrap(d, &mut node, &roots);
        let image_id = image_in(&node);
        // The image holds the strokes and effects of the objects too. An envelope around only some of them
        // maps from the box of what it holds then.
        let held = under_common_holder(d, &roots);
        let id = d.keep_envelope_sources(held.as_slice(), |d| d.wrap(&roots, |_| node))?;
        // Rasterized frames of threaded text leave their threads with the text they show.
        super::threads::leave_threads(d, &threaded);
        if given {
            sel.prune(d);
        } else {
            sel.set([id]);
        }
        Ok((id, image_id, wrap_dropped))
    })?;
    if wrap_dropped {
        warnings.push(WRAPS_DROPPED);
    }
    let mut out = json!({ "id": id.0, "imageId": image_id.0, "width": w, "height": h });
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("; "));
        out["warningDetails"] = json!(warnings);
    }
    Ok(out)
}

pub(crate) fn has_image(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    if st.selection.objects.iter().any(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Image(_)))) {
        Ok(())
    } else {
        Err("select an image".into())
    }
}

/// What `object.createObjectMosaic` makes from its params: the image, the tile counts, the tiles'
/// placement, their size and spacing in image pixels, and the options.
struct MosaicPlan {
    id: NodeId,
    im: ImageObject,
    cols: u32,
    rows: u32,
    xf: Affine,
    /// For a distorted image, the map from its pixels to the page that places the tiles instead of
    /// `xf`.
    warp: Option<Homography>,
    tile: (f64, f64),
    gap: (f64, f64),
    gray: bool,
    delete: bool,
}

/// Reads a mosaic tile count. A saved step uses the nearest limit.
fn mosaic_count(p: &Value, key: &str, cmd: &str) -> Result<u32> {
    let n = number_or(p, key, 10.0, cmd)?;
    if n < 0.0 || n.fract() != 0.0 {
        return Err(bad(cmd, format!("`{key}` must be a whole number")));
    }
    in_range(n, key, (1.0, 1000.0), cmd).map(|n| n as u32)
}

/// The mosaic `object.createObjectMosaic` would make from `p`, worked out without decoding the
/// image or changing the document.
fn mosaic_plan(s: &Session, p: &Value) -> Result<MosaicPlan> {
    const C: &str = "object.createObjectMosaic";
    let st = s.doc()?;
    let id = st
        .selection
        .objects
        .iter()
        .copied()
        .find(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Image(_))))
        .ok_or_else(|| bad(C, "select an image"))?;
    let node = st.doc.node(id).ok_or(EngineError::NoNode(id))?;
    let NodeKind::Image(im) = &node.kind else { return Err(bad(C, "select an image")) };
    if !st.doc.images.get(&im.key).is_some_and(|b| !b.bytes.is_empty()) {
        return Err(bad(C, "the image has no embedded pixels"));
    }
    let (mut cols, mut rows) = (mosaic_count(p, "columns", C)?, mosaic_count(p, "rows", C)?);
    let gray = switch_or(p, "gray", false, C)?;
    let percentages = switch_or(p, "percentages", false, C)?;
    // A side named "width" (true) or "height" (false), as `constrain` and `useRatio` take it.
    let side = |key: &str, v: &Value, also: &str| match v.as_str() {
        Some("width") => Ok(true),
        Some("height") => Ok(false),
        _ => Err(bad(C, format!("`{key}` must be one of {}", format_args!("\"width\", \"height\"{also} or null")))),
    };
    let constrain = match p.get("constrain") {
        None | Some(Value::Null) => None,
        Some(v) => Some(side("constrain", v, "")?),
    };
    // Use Ratio's kept side: true keeps Constrain Ratio's side (the width when it is left out).
    let use_ratio = match p.get("useRatio") {
        None | Some(Value::Null | Value::Bool(false)) => None,
        Some(Value::Bool(true)) => Some(constrain.unwrap_or(true)),
        Some(v) => Some(side("useRatio", v, ", true, false")?),
    };
    // Tiles in image space, placed by the image transform (scaled to a new size if asked).
    let b = node.geometric_bounds().ok_or_else(|| bad(C, "image has no bounds"))?;
    check_numbers(p, &["width", "height", "spacingX", "spacingY"], C)?;
    let (bw, bh) = (b.width().max(1e-9), b.height().max(1e-9));
    // A size given (pt, or % of the image's) is from 0.1 to 1,000,000; one left out is the image's.
    let size = |key: &str, base: f64| -> Result<f64> {
        let Some(x) = p.get(key).and_then(Value::as_f64) else { return Ok(base) };
        let (min, max) = (0.1, 1_000_000.0);
        if !(min..=max).contains(&x) {
            return Err(bad(C, format!("`{key}` must be between {min} and {max} (got {x})")));
        }
        Ok(if percentages { base * x / 100.0 } else { x })
    };
    let (mut nw, mut nh) = (size("width", bw)?, size("height", bh)?);
    // Constrain Ratio keeps the image's proportions: the named side leads and the other follows.
    match constrain {
        Some(true) => nh = nw * bh / bw,
        Some(false) => nw = nh * bw / bh,
        None => {}
    }
    // A size under 0.1 pt grows to 0.1 pt, in proportion while Constrain Ratio keeps it. A side
    // Constrain Ratio works out above 1,000,000 pt shrinks to 1,000,000 pt, the other with it.
    let (nw, nh) = match constrain {
        Some(_) => {
            let k = (0.1 / nw.min(nh)).max(1.0).min(1_000_000.0 / nw.max(nh));
            // Proportions over 10,000,000 to 1 leave no size with both sides within the range.
            if nw.min(nh) * k < 0.1 * (1.0 - 1e-9) {
                return Err(bad(C, "the image's proportions leave no size with both sides between 0.1 and 1000000 pt"));
            }
            (nw * k, nh * k)
        }
        None => (nw.max(0.1), nh.max(0.1)),
    };
    let resize = Affine::translate(b.origin().to_vec2()) * Affine::scale_non_uniform(nw / bw, nh / bh) * Affine::translate(-b.origin().to_vec2());
    let xf = resize * im.xf;
    let (iw, ih) = (im.width as f64, im.height as f64);
    // A distorted image's tiles are its cells mapped between its corners, resized the same way.
    let warp = node.image_map().filter(|_| node.is_distorted_image()).map(|h| Homography::from_affine(resize).then_after(&h));
    // Points per image pixel along each of the image's axes (the image may be turned). A distorted
    // image's sides change length along the way: each axis takes the mean of its two sides.
    let (ppx, ppy) = match &warp {
        Some(h) => {
            let corner = |x: f64, y: f64| h.apply(Point::new(x, y)).ok_or_else(|| super::xform::distorted_image_error(C, id));
            let [a, b, c, d] = [corner(0.0, 0.0)?, corner(iw, 0.0)?, corner(iw, ih)?, corner(0.0, ih)?];
            ((a.distance(b) + d.distance(c)) / (2.0 * iw.max(1.0)), (a.distance(d) + b.distance(c)) / (2.0 * ih.max(1.0)))
        }
        None => ((xf * Point::new(1.0, 0.0) - xf * Point::ZERO).hypot(), (xf * Point::new(0.0, 1.0) - xf * Point::ZERO).hypot()),
    };
    let (ppx, ppy) = (ppx.max(1e-9), ppy.max(1e-9));
    let (sx, sy) = (number_at_least(p, "spacingX", 0.0, 0.0, C)?, number_at_least(p, "spacingY", 0.0, 0.0, C)?);
    // Use Ratio: square tiles as drawn, spacing taken off, from the count on the kept side,
    // measured along the image's axes.
    match use_ratio {
        Some(true) => rows = mosaic_square_count(cols, iw * ppx, ih * ppy, sx, sy),
        Some(false) => cols = mosaic_square_count(rows, ih * ppy, iw * ppx, sy, sx),
        None => {}
    }
    let (tw, th) = (iw / cols as f64, ih / rows as f64);
    // Spacing is in points; convert to image pixels along each axis.
    let gap = ((sx / ppx).min(tw * 0.9), (sy / ppy).min(th * 0.9));
    let delete = switch_or(p, "deleteRaster", false, C)?;
    Ok(MosaicPlan { id, im: im.as_ref().clone(), cols, rows, xf, warp, tile: (tw, th), gap, gray, delete })
}

/// The tile counts (columns, rows) `object.createObjectMosaic` would use with `p`, Use Ratio
/// included, without making the mosaic (the dialog's Use Ratio button shows them).
pub fn mosaic_counts(s: &Session, p: &Value) -> Result<(u32, u32)> {
    mosaic_plan(s, p).map(|m| (m.cols, m.rows))
}

fn object_mosaic(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.createObjectMosaic";
    let MosaicPlan { id, im, cols, rows, xf, warp, tile: (tw, th), gap: (gx, gy), gray, delete } = mosaic_plan(s, p)?;
    let blob = s.doc()?.doc.images.get(&im.key).ok_or_else(|| bad(C, "the image has no embedded pixels"))?;
    let (mut raster, profile, layout) = vectorcraft_trace::Raster::decode_with_profile(&blob.bytes).map_err(|e| bad(C, e.to_string()))?;
    let profile = vectorcraft_doc::source_icc::SampleProfile::resolve(profile.as_deref(), !layout.is_gray());
    profile.convert_rgba(raster.rgba.as_chunks_mut::<4>().0, &mut Default::default());
    let space = super::colormgmt::ImageSampleSpace::from_working(profile.uses_working_rgb());
    let colors = vectorcraft_trace::mosaic(&raster, cols, rows);
    // Each tile's corners on the page, its cell less the spacing, through `warp` or `xf`.
    let mut quads = Vec::with_capacity(colors.len());
    for r in 0..rows {
        for c in 0..cols {
            let x0 = c as f64 * tw + gx / 2.0;
            let y0 = r as f64 * th + gy / 2.0;
            let cell = [Point::new(x0, y0), Point::new(x0 + tw - gx, y0), Point::new(x0 + tw - gx, y0 + th - gy), Point::new(x0, y0 + th - gy)];
            let mut quad = cell.map(|q| xf * q);
            if let Some(h) = &warp {
                for (to, q) in quad.iter_mut().zip(cell) {
                    *to = h.apply(q).ok_or_else(|| super::xform::distorted_image_error(C, id))?;
                }
            }
            quads.push(quad);
        }
    }
    let (gid, n, wrap_dropped) = s.edit("Create Object Mosaic", |d, sel| {
        let mut tiles = vec![];
        for r in 0..rows {
            for c in 0..cols {
                let [cr, cg, cb, ca] = colors[(r * cols + c) as usize];
                if ca == 0 {
                    continue;
                }
                let quad = quads[(r * cols + c) as usize];
                let color = if gray {
                    let l = (0.299 * cr as f32 + 0.587 * cg as f32 + 0.114 * cb as f32) / 255.0;
                    space.color([l, l, l])
                } else {
                    space.color([cr, cg, cb].map(|v| f32::from(v) / 255.0))
                };
                let mut tile = Node::path(d.alloc_id(), polygon_path(&quad), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
                if ca < 255 {
                    tile.opacity = ca as f32 / 255.0;
                }
                tiles.push(Arc::new(tile));
            }
        }
        let n = tiles.len();
        let (par, idx, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
        let gid = d.alloc_id();
        let mut g = Node::group(gid, tiles);
        g.name = Some("Object Mosaic".into());
        if delete {
            super::object::mark_replacement(d, &[id], &mut g);
        }
        // Tiles with spacing between them have no room for type inside, and a negative offset takes
        // from all sides of each.
        let spaced = gx > 0.0 || gy > 0.0;
        let mut wrap_dropped = false;
        if let Some(source) = d.node(id)
            && let Some(wrap) = source.extras().wrap
            && !(spaced && (wrap.invert || wrap.offset < 0.0))
        {
            if pieces_keep(wrap, g.children().map(Vec::as_slice).unwrap_or_default(), wrap_outline_units(source)) {
                wrap_dropped = g.take_text_wrap(source);
            } else {
                wrap_dropped = true;
            }
        }
        let before = g.extras().wrap.map(|_| d.clone());
        d.insert(par, idx + 1, g)?;
        if delete {
            d.remove(id)?;
        }
        if let Some(before) = before {
            wrap_dropped |= drop_costly_wraps(&before, d, &[gid], &HashSet::new());
        }
        sel.set([gid]);
        Ok((gid, n, wrap_dropped))
    })?;
    let mut out = json!({ "id": gid.0, "tiles": n, "columns": cols, "rows": rows });
    if wrap_dropped {
        out["warning"] = json!(WRAPS_DROPPED);
        out["warningDetails"] = json!([WRAPS_DROPPED]);
    }
    Ok(out)
}

/// The tile count along one side of an Object Mosaic whose tiles, as drawn, come closest to square
/// (Use Ratio): `kept` tiles span `kept_len` on the other side, and this side is `other_len` long.
/// Each tile is its cell less the gap on its side (`kept_gap`, `other_gap`), and a gap takes at
/// most 90% of a cell, as the tiles are drawn. Within 1..1000, the smaller count on a tie; all
/// lengths in points.
pub(crate) fn mosaic_square_count(kept: u32, kept_len: f64, other_len: f64, kept_gap: f64, other_gap: f64) -> u32 {
    let drawn = |len: f64, n: u32, gap: f64| {
        let cell = len / n.max(1) as f64;
        cell - gap.max(0.0).min(cell * 0.9)
    };
    let side = drawn(kept_len, kept, kept_gap);
    if !(side.is_finite() && side > 0.0 && other_len.is_finite() && other_len > 0.0) {
        return 1;
    }
    // A tile on this side shrinks as the count grows: find the first count whose tile is no wider
    // than `side`, then take it or the count before it, whichever is closer.
    let (mut lo, mut hi) = (1u32, 1000u32);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if drawn(other_len, mid, other_gap) > side { lo = mid + 1 } else { hi = mid }
    }
    let off = |n: u32| (drawn(other_len, n, other_gap) - side).abs();
    if lo > 1 && off(lo - 1) <= off(lo) { lo - 1 } else { lo }
}

fn polygon_path(pts: &[Point]) -> PathData {
    PathData::single(craft_geom::SubPath::new(pts.iter().map(|p| Anchor::corner(*p)).collect(), true))
}

/// Pixels cut from an image as its file stores them: gray or RGB, at 8 or 16 bits a sample.
struct Cut {
    px: image::DynamicImage,
    /// The ICC profile the image's file embeds.
    icc: Option<Vec<u8>>,
    /// The resolution the image's file declares, or that of the pixels the cut is resampled to.
    ppi: Option<(f64, f64)>,
    /// Maps the cut pixels into the document.
    xf: Affine,
}

impl Cut {
    /// The pixels from (`x0`, `y0`) to (`x1`, `y1`) of `blob`, decoded as `px` with ICC profile `icc`: the pixels of
    /// `im`, or its masked ones.
    fn of(
        blob: &vectorcraft_doc::ImageBlob,
        (px, icc): vectorcraft_doc::decode::DecodedImage,
        im: &ImageObject,
        (x0, y0, x1, y1): (u32, u32, u32, u32),
    ) -> Self {
        Self {
            px: px.crop_imm(x0, y0, x1 - x0, y1 - y0),
            icc,
            ppi: fileio::ppi::resolution(&blob.bytes),
            xf: im.xf * Affine::translate((f64::from(x0), f64::from(y0))),
        }
    }

    /// The cut resampled to `w` × `h` pixels at 8 bits a sample, gray when it was gray, with the
    /// resolution those pixels have in the document.
    fn resampled(self, w: u32, h: u32) -> Result<Self> {
        let (cw, ch, color) = (self.px.width(), self.px.height(), self.px.color());
        let resized = resize_premultiplied(&self.px.into_rgba8(), w, h)?;
        let xf = self.xf * Affine::scale_non_uniform(f64::from(cw) / f64::from(w), f64::from(ch) / f64::from(h));
        let ppi = Some(vectorcraft_tools::cropimage::resolution(xf)).filter(vectorcraft_doc::ppi::in_range);
        Ok(Self { px: as_gray_if(resized, color), icc: self.icc, ppi, xf })
    }
}

/// Whether `shown`, a cut of an image's masked pixels, hides any pixel of `own`, the same cut of the image's own
/// pixels, wholly or in part.
fn hides_any(own: &image::DynamicImage, shown: &image::DynamicImage) -> bool {
    alphas(own).zip(alphas(shown)).any(|(own, shown)| shown < own)
}

/// The alpha of each pixel of `img` in 16 bits, as exact as its samples.
fn alphas(img: &image::DynamicImage) -> Box<dyn Iterator<Item = u16> + '_> {
    use image::GenericImageView as _;
    match img {
        image::DynamicImage::ImageLumaA16(img) => Box::new(img.pixels().map(|p| p.0[1])),
        image::DynamicImage::ImageRgba16(img) => Box::new(img.pixels().map(|p| p.0[3])),
        img => Box::new(img.pixels().map(|(.., p)| u16::from(p.0[3]) * 257)),
    }
}

/// The masked pixels `mask` of an image cut by `cut` as `own` was from the image's own pixels. `None` when there are
/// none, or they can't be cut that way: the color mask is then made again for the cut pixels after the edit.
fn cut_mask(mask: Option<MaskPixels>, own: &Cut, cut: impl FnOnce(&vectorcraft_doc::ImageBlob) -> Result<Option<Cut>>) -> Result<Option<MaskPixels>> {
    let Some(MaskPixels::Masked(blob)) = mask else { return Ok(mask) };
    let Some(shown) = cut(&blob)? else { return Ok(None) };
    if !hides_any(&own.px, &shown.px) {
        return Ok(Some(MaskPixels::Own));
    }
    Ok(Some(MaskPixels::Masked(fileio::samples_png(shown.px, shown.icc, shown.ppi)?.blob)))
}

/// The part of image `im` under `r` (in document space) copied out of `blob`, its pixels or its masked ones, with its
/// placement. `None` when the image can't be cut that way (turned or skewed, CMYK, pixels that can't be read, or `r`
/// not on the pixel grid), so the caller draws it instead.
fn crop_pixels(blob: &vectorcraft_doc::ImageBlob, im: &ImageObject, r: Rect) -> Option<Cut> {
    let [a, b, c, d, _, _] = im.xf.as_coeffs();
    if blob.is_cmyk() || b.abs() > 1e-9 || c.abs() > 1e-9 || a.abs() < 1e-9 || d.abs() < 1e-9 {
        return None;
    }
    let inv = im.xf.inverse();
    let (p0, p1) = (inv * Point::new(r.x0, r.y0), inv * Point::new(r.x1, r.y1));
    // Only a rect on the pixel grid is cut from the pixels; one between pixels keeps its exact bounds by being drawn.
    // Checked before decoding, so an off-grid crop of a large image doesn't decode it for nothing.
    let on_grid = |v: f64| (v - v.round()).abs() < 1e-3;
    if ![p0.x, p0.y, p1.x, p1.y].into_iter().all(on_grid) {
        return None;
    }
    let decoded = decode_stored("object.cropImage", blob).ok()?;
    let (w, h) = (decoded.0.width(), decoded.0.height());
    if w == 0 || h == 0 || (w, h) != (im.width, im.height) {
        return None;
    }
    let lo = |v: f64, max: u32| v.round().clamp(0.0, f64::from(max)) as u32;
    let (x0, x1) = (lo(p0.x.min(p1.x), w), lo(p0.x.max(p1.x), w));
    let (y0, y1) = (lo(p0.y.min(p1.y), h), lo(p0.y.max(p1.y), h));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Cut::of(blob, decoded, im, (x0, y0, x1, y1)))
}

/// `img`, resampled from pixels of color type `color`, as 8-bit gray when those were gray, with
/// their alpha channel if they had one.
fn as_gray_if(img: image::RgbaImage, color: image::ColorType) -> image::DynamicImage {
    use image::DynamicImage as D;
    let (w, h) = img.dimensions();
    let gray = match (color.has_color(), color.has_alpha()) {
        (true, _) => None,
        (false, false) => image::GrayImage::from_raw(w, h, img.pixels().map(|p| p[0]).collect()).map(D::ImageLuma8),
        (false, true) => image::GrayAlphaImage::from_raw(w, h, img.pixels().flat_map(|p| [p[0], p[3]]).collect()).map(D::ImageLumaA8),
    };
    gray.unwrap_or(D::ImageRgba8(img))
}

/// Crop Image's `ppi`: the resolution asked for, in pixels per point, and whether it keeps the image's pixels as
/// they are (its own, with square pixels); `None` for the image's own. Refuses a resolution that isn't a positive
/// number or is above what the image allows: its own, or 300 ppi for a linked image, within 1 to 2400 ppi as
/// Rasterize's.
fn crop_resolution(p: &Value, im: &ImageObject) -> Result<Option<(f64, bool)>> {
    const C: &str = "object.cropImage";
    let Some(ppi) = p.get("ppi").filter(|v| !v.is_null()) else { return Ok(None) };
    let ppi = ppi.as_f64().filter(|v| v.is_finite() && *v > 0.0).ok_or_else(|| bad(C, format!("ppi must be a positive number, not {ppi}")))?;
    if !(1.0..=2400.0).contains(&ppi) {
        return Err(bad(C, "ppi must be between 1 and 2400"));
    }
    let (_, max) = vectorcraft_tools::cropimage::image_ppi(im);
    if ppi > max + 1e-6 {
        let max = (max * 100.0 + 1e-6).floor() / 100.0;
        return Err(bad(C, format!("ppi can't be more than {max} for this image")));
    }
    // An image whose pixels are not square is resampled on both sides, even at its denser side's resolution.
    Ok(Some((ppi / 72.0, vectorcraft_tools::cropimage::keeps_resolution(im, ppi, 1e-6))))
}

/// A `w` × `h` image resampled at a resolution asked for, held to the size a drawing may have ([`MAX_PIXELS`], and
/// no side past the renderer's).
fn check_crop_size(w: f64, h: f64) -> Result<()> {
    let side = f64::from(vectorcraft_render::MAX_RASTER_SIDE);
    if w * h > MAX_PIXELS || w > side || h > side {
        let (w, h) = (w as u64, h as u64);
        return Err(bad("object.cropImage", format!("an image of {w} × {h} pixels is too large to draw")));
    }
    Ok(())
}

/// `img` resampled to `w` × `h` with its colors weighted by their alpha, so the color of a fully
/// transparent pixel does not show at the edges of what is opaque. The weighted colors are held in
/// 16 bits a channel until the end, so a nearly transparent pixel keeps its color. An error when
/// the working copies would not fit ([`check_resample_size`]).
fn resize_premultiplied(img: &image::RgbaImage, w: u32, h: u32) -> Result<image::RgbaImage> {
    check_resample_size(img.width(), img.height(), w, h)?;
    let mut pre = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::new(img.width(), img.height());
    for (d, s) in pre.pixels_mut().zip(img.pixels()) {
        let a = u32::from(s[3]);
        for (dc, sc) in d.0[..3].iter_mut().zip(&s.0[..3]) {
            // c × 257 × a / 255, rounded: the color scaled to 16 bits and weighted.
            *dc = ((u32::from(*sc) * 257 * a + 127) / 255) as u16;
        }
        d.0[3] = (a * 257) as u16;
    }
    let out = image::imageops::resize(&pre, w, h, image::imageops::FilterType::Lanczos3);
    let mut res = image::RgbaImage::new(out.width(), out.height());
    for (d, s) in res.pixels_mut().zip(out.pixels()) {
        let a = u64::from(s[3]);
        for (dc, sc) in d.0[..3].iter_mut().zip(&s.0[..3]) {
            // c × 65535 / a back to 8 bits (÷ 257), rounded: c × 255 / a.
            *dc = (u64::from(*sc) * 255 + a / 2).checked_div(a).unwrap_or(0).min(255) as u8;
        }
        d.0[3] = ((a + 128) / 257).min(255) as u8;
    }
    Ok(res)
}

/// Whether resampling a `sw` × `sh` image to `w` × `h` fits in the memory one image may take
/// ([`vectorcraft_doc::max_raster_alloc`]): the source and
/// its weighted 16-bit copy (12 bytes a pixel), the resampler's float rows between its two passes
/// (16 bytes a pixel, `sw` × `h`) and the 16-bit and 8-bit results (12 bytes a pixel of `w` × `h`).
pub(crate) fn check_resample_size(sw: u32, sh: u32, w: u32, h: u32) -> Result<()> {
    let (sw, sh, w, h) = (u64::from(sw), u64::from(sh), u64::from(w), u64::from(h));
    let bytes = (sw * sh).saturating_mul(12).saturating_add((sw * h).saturating_mul(16)).saturating_add((w * h).saturating_mul(12));
    if bytes > vectorcraft_doc::max_raster_alloc() {
        return Err(bad("object.cropImage", format!("an image of {sw} × {sh} pixels is too large to resample")));
    }
    Ok(())
}

/// `img` as PNG bytes.
fn encode_png(img: &image::RgbaImage) -> Result<Vec<u8>> {
    let fail = |e: craft_image_codecs::CodecError| bad("object.cropImage", e.to_string());
    let raw = craft_image_codecs::Image::from_raw(
        img.width(),
        img.height(),
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        img.as_raw().clone(),
    )
    .map_err(fail)?;
    craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).map_err(fail)
}

fn crop_image(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.cropImage";
    let st = s.doc()?;
    let id = st
        .selection
        .objects
        .iter()
        .copied()
        .find(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Image(_))))
        .ok_or_else(|| bad(C, "select an image"))?;
    let node = st.doc.node(id).cloned().ok_or(EngineError::NoNode(id))?;
    let NodeKind::Image(im) = &node.kind else { return Err(bad(C, "select an image")) };
    if node.is_distorted_image() {
        return Err(super::xform::distorted_image_error(C, id));
    }
    // The preview stands in for a file that hasn't been read: the cut would keep only its few
    // pixels and drop the link to the file that has them all.
    if im.link.is_some() && super::links::previewing(&st.doc, &im.key) {
        return Err(bad(C, "the linked image shows its preview: embed or relink it first"));
    }
    if switch_or(p, "trim", false, C)? {
        if p.get("ppi").is_some_and(|v| !v.is_null()) {
            return Err(bad(C, "trim keeps the image's pixels as they are: leave out ppi"));
        }
        return trim_image(s, &node, im);
    }
    let ib = node.geometric_bounds().ok_or_else(|| bad(C, "image has no bounds"))?;
    let asked = crop_resolution(p, im)?;
    // The resolution the image's pixels are resampled to when they are cut straight.
    let target = asked.and_then(|(t, keeps)| (!keeps).then_some(t));
    let rect = match p.get("rect").filter(|v| !v.is_null()) {
        Some(Value::Array(a)) if a.len() == 4 => {
            let v: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
            if v.len() != 4 {
                return Err(bad(C, "rect must be [x, y, width, height]"));
            }
            Rect::new(v[0], v[1], v[0] + v[2], v[1] + v[3]).abs()
        }
        Some(_) => return Err(bad(C, "rect must be [x, y, width, height]")),
        None => {
            let ab = st.doc.artboard_at(ib.center()).and_then(|i| st.doc.artboards.get(i)).map(|a| a.rect);
            match ab {
                Some(r) => r,
                None => return Err(bad(C, "the image is not on an artboard; pass rect")),
            }
        }
    };
    let r = rect.intersect(ib);
    if r.width() <= 0.0 || r.height() <= 0.0 {
        return Err(bad(C, "crop rectangle doesn't overlap the image"));
    }
    // A box over the whole image still resamples it to a new resolution.
    let whole = (r.x0 - ib.x0).abs() < 1e-6 && (r.y0 - ib.y0).abs() < 1e-6 && (r.x1 - ib.x1).abs() < 1e-6 && (r.y1 - ib.y1).abs() < 1e-6;
    // A turned or skewed image is drawn, so a resolution asked for, even its own, still makes a new image.
    let [_, xb, xc, _, _, _] = im.xf.as_coeffs();
    let turned = xb.abs() > 1e-9 || xc.abs() > 1e-9;
    if whole && target.is_none() && (asked.is_none() || !turned) {
        return Err(bad(C, "nothing to crop"));
    }
    if let Some(t) = target {
        check_crop_size((r.width() * t).round().max(1.0), (r.height() * t).round().max(1.0))?;
    }
    // A plain, axis-aligned raster is cut straight from its pixels, so nothing is resampled unless a
    // resolution is asked for. What its color mask shows is cut in the same way.
    let straight = |blob: &vectorcraft_doc::ImageBlob| -> Result<Option<Cut>> {
        let Some(cut) = crop_pixels(blob, im, r) else { return Ok(None) };
        Ok(Some(match target {
            Some(t) => cut.resampled((r.width() * t).round().max(1.0) as u32, (r.height() * t).round().max(1.0) as u32)?,
            None => cut,
        }))
    };
    if let Some(cut) = st.doc.images.get(&im.key).map(straight).transpose()?.flatten() {
        let shown = cut_mask(MaskPixels::of(&st.doc, &node), &cut, straight)?;
        let (cw, ch) = put_pixels(s, id, cut, shown)?;
        return Ok(json!({ "id": id.0, "width": cw, "height": ch }));
    }
    // A drawn crop is made at a resolution asked for even when it is the image's own: the box of a
    // turned or skewed image holds fewer of its pixels a point than the image does.
    let target = asked.map(|(t, _)| t);
    if let Some(t) = target {
        check_crop_size((r.width() * t).round().max(1.0), (r.height() * t).round().max(1.0))?;
    }
    // Drawn at the image's pixel density, or for a resolution asked for at up to twice that (no more
    // than the image's own, measured on its pixel grid however it is turned, nor past the size a
    // drawing may have), and resampled to it.
    let native = (im.width as f64 / ib.width().max(1e-9)).max(im.height as f64 / ib.height().max(1e-9));
    let scale = target.map_or(native, |t| {
        let own = native.max(vectorcraft_tools::cropimage::image_ppi(im).0 / 72.0);
        let side = f64::from(vectorcraft_render::MAX_RASTER_SIDE);
        let budget = (MAX_PIXELS / (r.width() * r.height()).max(1e-9)).sqrt().min(side / r.width().max(1e-9)).min(side / r.height().max(1e-9));
        (2.0 * t).min(own).min(budget).max(t.min(own))
    });
    let mut bare = node.clone();
    bare.opacity = 1.0;
    bare.blend = Default::default();
    bare.appearance = Appearance::default().into();
    bare.visible = true;
    // The image's own pixels are cut, not the masked or colorized ones it shows: the object keeps
    // its opacity mask, its colorize paint and its color mask, whose masked pixels are drawn on
    // their own below.
    if let Some(e) = bare.extras_if_any() {
        e.mask = None;
        e.colorize = None;
        e.color_mask = None;
    }
    let (dw, dh) = ((r.width() * scale).round().max(1.0), (r.height() * scale).round().max(1.0));
    let region = Rect::new(r.x0, r.y0, r.x0 + dw / scale, r.y0 + dh / scale);
    // At a resolution asked for, the drawing is fitted to the box below: the image is stretched
    // about the box's corner so the box fills the whole pixels drawn, and nothing past it is drawn.
    if target.is_some()
        && let NodeKind::Image(bi) = &mut bare.kind
    {
        let o = r.origin().to_vec2();
        bi.xf = Affine::translate(o)
            * Affine::scale_non_uniform(region.width() / r.width(), region.height() / r.height())
            * Affine::translate(-o)
            * bi.xf;
    }
    let read_png = |png: &[u8]| image::load_from_memory_with_format(png, image::ImageFormat::Png).map_err(|e| bad(C, e.to_string()));
    // Fitted to the box at a resolution asked for, so the image keeps its size.
    let xf = match target {
        Some(t) => {
            let (w, h) = ((r.width() * t).round().max(1.0), (r.height() * t).round().max(1.0));
            Affine::translate(r.origin().to_vec2()) * Affine::scale_non_uniform(r.width() / w, r.height() / h)
        }
        None => Affine::translate(region.origin().to_vec2()) * Affine::scale(1.0 / scale),
    };
    // The new image declares the resolution its pixels have in the document.
    let ppi = vectorcraft_tools::cropimage::resolution(xf);
    let stored = |png: Vec<u8>| vectorcraft_doc::ImageBlob::png_at(png, ppi);
    // The image drawn as a PNG, with its size and drawing warnings.
    let draw = |tmp: vectorcraft_doc::Document| -> Result<(vectorcraft_doc::ImageBlob, u32, u32, Vec<&'static str>)> {
        let (png, w, h, warnings) =
            render_png(&tmp, region, scale, &RasterExportOptions::default().render_options(RasterFormat::Png), RasterColorModel::Document)?;
        // At a resolution asked for, the drawing is resampled to the box's size at that resolution.
        let Some(t) = target else { return Ok((stored(png), w, h, warnings)) };
        let drawn = read_png(&png)?.into_rgba8();
        // Only the decoded pixels are held while they are resampled.
        drop(png);
        let (tw, th) = ((r.width() * t).round().max(1.0) as u32, (r.height() * t).round().max(1.0) as u32);
        Ok((stored(encode_png(&resize_premultiplied(&drawn, tw, th)?)?), tw, th, warnings))
    };
    let (own, w, h, warnings) = draw(isolated_doc(&st.doc, vec![bare.clone()]))?;
    // What its color mask shows is drawn in the same way.
    let shown = match MaskPixels::of(&st.doc, &node) {
        Some(MaskPixels::Masked(blob)) => {
            let key = blob.content_key();
            if let NodeKind::Image(im) = &mut bare.kind {
                im.key = key.clone();
            }
            let mut tmp = isolated_doc(&st.doc, vec![bare]);
            tmp.images.insert(key, blob);
            let (masked, _, _, masked_warnings) = draw(tmp)?;
            // Masked pixels that can't be decoded draw nothing: the mask is made again after the edit.
            if masked_warnings != warnings {
                None
            } else if hides_any(&read_png(&own.bytes)?, &read_png(&masked.bytes)?) {
                Some(MaskPixels::Masked(masked))
            } else {
                Some(MaskPixels::Own)
            }
        }
        other => other,
    };
    put_cropped(s, id, own, shown, (w, h), xf)?;
    let mut out = json!({ "id": id.0, "width": w, "height": h });
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("; "));
        out["warningDetails"] = json!(warnings);
    }
    Ok(out)
}

/// The image's pixels as its file stores them, with the ICC profile it embeds, held to the
/// allowance opening a raster has.
fn decode_stored(c: &str, blob: &vectorcraft_doc::ImageBlob) -> Result<vectorcraft_doc::decode::DecodedImage> {
    // Print rasters run to gigabytes decoded: the same allowance opening them has.
    // The image's size as RGBA, read from its header, is held to that allowance before anything
    // is decoded (#1717).
    let allowance = vectorcraft_doc::raster_allowance(&blob.bytes);
    // The size and the memory it needs, by its decoded samples or its RGBA pixels.
    let too_large = || {
        let layout = craft_image_codecs::detect(&blob.bytes).and_then(|format| vectorcraft_doc::decode::decoded_layout(&blob.bytes, format));
        match layout.or_else(|| vectorcraft_doc::header_size(&blob.bytes).map(|(w, h)| (w, h, 4))) {
            Some((w, h, per_pixel)) => bad(c, vectorcraft_doc::too_large_to_draw(w, h, per_pixel, allowance)),
            None => bad(c, "the image is too large to draw"),
        }
    };
    if vectorcraft_doc::header_size(&blob.bytes).is_some_and(|(w, h)| u64::from(w) * u64::from(h) > allowance / 4) {
        return Err(too_large());
    }
    match vectorcraft_doc::decode::decode_within(&blob.bytes, allowance) {
        Ok(Some(decoded)) => Ok(decoded),
        Ok(None) => Err(too_large()),
        Err(e) => Err(bad(c, format!("the image's pixels can't be read: {e}"))),
    }
}

/// The box of `img`'s pixels that aren't fully transparent by their last sample, their alpha:
/// left, top, right and bottom, the right and bottom past its last pixels. `None` when every pixel
/// is.
fn opaque_box<P: image::Pixel>(img: &image::ImageBuffer<P, Vec<P::Subpixel>>) -> Option<(u32, u32, u32, u32)> {
    use image::Primitive as _;
    let mut found = None;
    for (x, y, p) in img.enumerate_pixels() {
        if p.channels().last().is_some_and(|a| *a > P::Subpixel::DEFAULT_MIN_VALUE) {
            let (x0, y0, x1, y1) = found.unwrap_or((x, y, x, y));
            found = Some((x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)));
        }
    }
    found
}

/// Crop Image's trim: image `im` of `node` cut to the box of its pixels that aren't fully
/// transparent, the pixels copied as they are (no resampling) and placed where they were. The pixels
/// a color mask hides count as the image's own; what the mask shows is cut to the same box.
fn trim_image(s: &mut Session, node: &Node, im: &ImageObject) -> Result<Value> {
    const C: &str = "object.cropImage";
    let id = node.id;
    let st = s.doc()?;
    let blob = st.doc.images.get(&im.key).ok_or_else(|| bad(C, "the image's pixels are missing"))?;
    // A CMYK image (kept as its ink amounts) has no alpha: nothing to cut.
    if blob.is_cmyk() {
        return Ok(json!({ "id": id.0, "width": im.width, "height": im.height, "trimmed": false }));
    }
    let decoded = decode_stored(C, blob)?;
    let (w, h) = (decoded.0.width(), decoded.0.height());
    let opaque = match &decoded.0 {
        image::DynamicImage::ImageLumaA8(img) => opaque_box(img),
        image::DynamicImage::ImageLumaA16(img) => opaque_box(img),
        image::DynamicImage::ImageRgba8(img) => opaque_box(img),
        image::DynamicImage::ImageRgba16(img) => opaque_box(img),
        // The other layouts have no alpha.
        _ => Some((0, 0, w, h)),
    };
    let opaque = opaque.ok_or_else(|| bad(C, "the image is fully transparent"))?;
    if opaque == (0, 0, w, h) {
        // Already trimmed: not an error, so a script can trim every image it opens.
        return Ok(json!({ "id": id.0, "width": w, "height": h, "trimmed": false }));
    }
    let cut = Cut::of(blob, decoded, im, opaque);
    let shown = cut_mask(MaskPixels::of(&st.doc, node), &cut, |blob| {
        let decoded = decode_stored(C, blob).ok().filter(|(px, _)| (px.width(), px.height()) == (w, h));
        Ok(decoded.map(|decoded| Cut::of(blob, decoded, im, opaque)))
    })?;
    let (cw, ch) = put_pixels(s, id, cut, shown)?;
    Ok(json!({ "id": id.0, "width": cw, "height": ch, "trimmed": true }))
}

/// Crop Image's edit for a cut made from the image's own pixels: the cut takes the image's place,
/// as a PNG of its samples with a compatible ICC profile, and its color mask shows `shown` of it
/// ([`put_cropped`]). Returns its size in pixels.
fn put_pixels(s: &mut Session, id: NodeId, cut: Cut, shown: Option<MaskPixels>) -> Result<(u32, u32)> {
    let Cut { px, icc, ppi, xf } = cut;
    let png = fileio::samples_png(px, icc, ppi)?;
    let size = (png.width, png.height);
    put_cropped(s, id, png.blob, shown, size, xf)?;
    Ok(size)
}

/// Crop Image's edit: an image of the pixels `own`, `width` × `height` and placed by `xf`, takes the
/// place of image `id`. `shown` is what the image's color mask shows of it: the mask keeps its
/// settings and hides those pixels. With `None`, an image that has a color mask takes one made
/// again for the new pixels ([`super::refresh_color_masks`]). A Mockup's surface stays in place on it.
fn put_cropped(
    s: &mut Session,
    id: NodeId,
    own: vectorcraft_doc::ImageBlob,
    shown: Option<MaskPixels>,
    (width, height): (u32, u32),
    xf: Affine,
) -> Result<()> {
    s.edit("Crop Image", |d, _| {
        let key = unique_key(d, "crop");
        d.images.insert(key.clone(), own);
        let masked = shown.map(|shown| match shown {
            MaskPixels::Own => key.clone(),
            MaskPixels::Masked(blob) => {
                let masked = blob.content_key();
                d.images.entry(masked.clone()).or_insert(blob);
                masked
            }
        });
        let Some(n) = d.node_mut(id) else { return Ok(()) };
        let before = n.clone();
        if let Some(masked) = masked
            && let Some(m) = n.extras_mut().color_mask.as_deref_mut()
        {
            (m.key, m.from) = (masked, key.clone());
        }
        n.kind = NodeKind::Image(Box::new(ImageObject { key, width, height, xf, link: None, placement: Default::default(), pixels: None }));
        super::mockup::photo_cropped(d, &before)
    })
}

/// The Control bar's Mask for an image: a clip group of the image and a clipping path on its
/// outline, with that path selected so dragging its handles crops the image.
fn mask_image(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let (id, outline) = st
        .selection
        .objects
        .iter()
        .find_map(|id| {
            let n = st.doc.node(*id)?;
            match &n.kind {
                // A distorted image's outline joins its corners.
                NodeKind::Image(_) if n.is_distorted_image() => Some((*id, PathData::from_bezpath(&n.image_frame()?))),
                NodeKind::Image(im) => {
                    Some((*id, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, im.width as f64, im.height as f64)).transformed(im.xf)))
                }
                _ => None,
            }
        })
        .ok_or_else(|| bad("object.maskImage", "select an image"))?;
    let (gid, pid) = s.edit("Mask", |d, sel| {
        let mut clip = super::pathops::shape_node(d, outline, None);
        super::object::as_clipping_path(&mut clip)?;
        let pid = clip.id;
        let gid = d.alloc_id();
        // An image that was a clipping path is art in the group, which clips in its place.
        d.wrap(&[id], |mut children| {
            for child in children.iter_mut().filter(|child| child.is_clipping_path()) {
                Arc::make_mut(child).set_clipping_path(false);
            }
            children.push(Arc::new(clip));
            Node::new(gid, NodeKind::Group { children, clip: true })
        })?;
        sel.set([pid]);
        Ok((gid, pid))
    })?;
    Ok(json!({ "id": gid.0, "path": pid.0 }))
}

// ---------- Trim marks ----------

impl Session {
    /// The trim mark style the preferences ask for (General → Use Japanese Crop Marks).
    pub fn crop_mark_style(&self) -> MarkStyle {
        if self.prefs.japanese_crop_marks { MarkStyle::Japanese } else { MarkStyle::Roman }
    }
}

fn trim_marks(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.createTrimMarks";
    let d = TrimMarks::default();
    let offset = number_at_least(p, "offset", d.offset, 0.0, C)?;
    let length = number_at_least(p, "length", d.length, 0.1, C)?;
    let bleed = number_at_least(p, "bleed", d.bleed, 0.0, C)?;
    let weight = number_at_least(p, "weight", d.weight, 0.01, C)?;
    let style = match p.get("style") {
        None | Some(Value::Null) => s.crop_mark_style(),
        Some(v) => v.as_str().and_then(MarkStyle::parse).ok_or_else(|| bad(C, "`style` must be roman or japanese"))?,
    };
    let marks = TrimMarks { style, offset, length, bleed, weight };
    let st = s.doc()?;
    let rects: Vec<Rect> = if switch_or(p, "allArtboards", st.selection.is_empty(), C)? {
        st.doc.artboards.iter().map(|a| a.rect).collect()
    } else {
        st.doc.bounds_of(&selected_roots(s)?, true).into_iter().collect()
    };
    if rects.is_empty() {
        return Err(bad(C, "nothing to mark"));
    }
    let parent = s.doc()?.target_parent()?;
    let ids = s.edit("Create Trim Marks", |d, sel| {
        let mut ids = vec![];
        for r in &rects {
            let g = marks.group(*r, &mut || d.alloc_id());
            ids.push(g.id);
            d.insert(parent, usize::MAX, g)?;
        }
        sel.set(ids.iter().copied());
        Ok(ids)
    })?;
    Ok(json!({ "id": ids[0].0, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

// ---------- Convert to Shape ----------

fn no_handles(a: &Anchor) -> bool {
    !a.has_in() && !a.has_out()
}

/// Recognise a rectangle (any rotation) or an axis-aligned ellipse.
pub(crate) fn detect_shape(path: &PathData) -> Option<LiveShape> {
    let [sp] = path.subpaths.as_slice() else { return None };
    if !sp.closed || sp.anchors.len() != 4 {
        return None;
    }
    let a = &sp.anchors;
    let size = path.bounds()?.size();
    let tol = 1e-3 * size.width.max(size.height).max(1.0);
    if a.iter().all(no_handles) {
        let e0 = a[1].p - a[0].p;
        let e1 = a[2].p - a[1].p;
        let e2 = a[3].p - a[2].p;
        let (w, h) = (e0.hypot(), e1.hypot());
        if w < 1e-9 || h < 1e-9 {
            return None;
        }
        if e0.dot(e1).abs() > tol * (w + h) || (e2 + e0).hypot() > tol {
            return None;
        }
        let rot = Affine::rotate(e0.y.atan2(e0.x));
        let flip = if e0.cross(e1) < 0.0 { Affine::scale_non_uniform(1.0, -1.0) } else { Affine::IDENTITY };
        return Some(LiveShape::Rectangle {
            w,
            h,
            radii: [0.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::translate(a[0].p.to_vec2()) * rot * flip,
        });
    }
    let b = path.bounds()?;
    let c = b.center();
    let mids = [Point::new(c.x, b.y0), Point::new(b.x1, c.y), Point::new(c.x, b.y1), Point::new(b.x0, c.y)];
    let k = 0.5523;
    for an in a {
        if !mids.iter().any(|m| (an.p - *m).hypot() < tol) {
            return None;
        }
        // Handles tangent to the bounds and ~κ·radius long.
        let horizontal = (an.p.y - b.y0).abs() < tol || (an.p.y - b.y1).abs() < tol;
        let want = if horizontal { k * b.width() / 2.0 } else { k * b.height() / 2.0 };
        for hnd in [an.h_in, an.h_out] {
            let v = hnd - an.p;
            let (along, across) = if horizontal { (v.x.abs(), v.y.abs()) } else { (v.y.abs(), v.x.abs()) };
            if across > tol * 10.0 || (along - want).abs() > want * 0.05 + tol {
                return None;
            }
        }
    }
    Some(LiveShape::Ellipse { w: b.width(), h: b.height(), pie: (0.0, 360.0), xf: Affine::translate(b.origin().to_vec2()), anchors: 4 })
}

fn convert_to_shape(s: &mut Session, _: &Value) -> Result<Value> {
    let roots = selected_roots(s)?;
    let n = s.edit("Convert to Shape", |d, sel| {
        let mut n = 0;
        for id in &roots {
            let Some(NodeKind::Path { path, live, .. }) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            if live.is_some() {
                continue;
            }
            if let Some(l) = detect_shape(path) {
                let shape = l.to_path();
                // A rectangle keeps the path's anchor order; an ellipse matches the closest contour order.
                let to: Vec<Vec<Option<usize>>> = path
                    .subpaths
                    .iter()
                    .zip(&shape.subpaths)
                    .map(|(old, new)| {
                        if matches!(l, LiveShape::Rectangle { .. }) {
                            return (0..4).map(Some).collect();
                        }
                        let cost =
                            |order: &[usize; 4]| old.anchors.iter().zip(order).map(|(a, &i)| a.p.distance_squared(new.anchors[i].p)).sum::<f64>();
                        [1, 3]
                            .into_iter()
                            .flat_map(|step| (0..4).map(move |shift| std::array::from_fn(|i| (shift + step * i) % 4)))
                            .min_by(|a, b| cost(a).total_cmp(&cost(b)))
                            .unwrap_or([0, 1, 2, 3])
                            .map(Some)
                            .to_vec()
                    })
                    .collect();
                sel.renumber_anchors(*id, &to, &shape);
                *path = shape;
                *live = Some(Box::new(l));
                n += 1;
            }
        }
        if n == 0 {
            return Err(EngineError::Other("Convert to Shape: no rectangles or ellipses selected".into()));
        }
        Ok(n)
    })?;
    Ok(json!({ "converted": n }))
}

// ---------- Artboards ----------

/// Turns each selected object that has an area into an artboard of its bounds, each side moved out by
/// `offset` points (in when it is negative; default: prefs convertToArtboardsOffset). An object that a
/// negative offset leaves no width or height stays in the document, selected, and the reply's `warning` counts them.
fn convert_to_artboards(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "artboard.convertToArtboards";
    // Steps saved before the offset existed name none: they play back at the objects' bounds.
    let default = if s.replaying() { 0.0 } else { s.prefs.convert_to_artboards_offset };
    let offset = number_or(p, "offset", default, CMD)?;
    let roots = selected_roots(s)?;
    s.note_journal("offset", json!(offset));
    let (n, kept) = s.edit("Convert to Artboards", |d, sel| {
        // Measure each object's geometric bounds first, with symbol instances measured by their art.
        let has_area = |r: &Rect| r.width() > 0.0 && r.height() > 0.0;
        let symbols = d.symbol_boxes();
        let mut boxes: Vec<(NodeId, Rect)> =
            roots.iter().filter_map(|id| Some((*id, d.node(*id)?.geometric_bounds_with(&symbols)?))).filter(|(_, b)| has_area(b)).collect();
        if boxes.is_empty() {
            return Err(EngineError::Other("Convert to Artboards: selection has no area".into()));
        }
        let mut kept = vec![];
        if offset != 0.0 {
            for (_, b) in &mut boxes {
                *b = b.inflate(offset, offset);
            }
            if offset < 0.0 {
                // A side the offset takes up whole can come out a rounding error wide.
                boxes.retain(|(id, b)| {
                    let left = b.width() > 1e-6 && b.height() > 1e-6;
                    if !left {
                        kept.push(*id);
                    }
                    left
                });
            }
            if boxes.is_empty() {
                return Err(EngineError::Other("Convert to Artboards: the negative offset is too large for the selected objects".into()));
            }
            if offset > 0.0 && boxes.iter().any(|(_, b)| !side_in_range(b.width()) || !side_in_range(b.height())) {
                return Err(side_error(CMD, d.units));
            }
        }
        let mut converted = vec![];
        // The highest artboard id the document has, kept up to date as artboards are added.
        let mut top = d.artboards.iter().map(|a| a.id).max();
        for (id, b) in boxes {
            // Named one past the highest artboard id the document has, whatever id it is given.
            let number = top.map_or(1, |m| m.saturating_add(1));
            let aid = d.next_artboard_id_above(top);
            top = top.max(Some(aid));
            d.artboards.push(vectorcraft_doc::Artboard {
                id: aid,
                name: format!("Artboard {number}"),
                rect: b,
                locked: false,
                show_center_mark: false,
                show_cross_hairs: false,
                show_video_safe_areas: false,
                video_ruler_pixel_aspect_ratio: 1.0,
                color: None,
                guide_label: None,
            });
            converted.push(id);
        }
        d.remove_many(&converted)?;
        sel.set(kept.iter().copied());
        Ok((converted.len(), kept.len()))
    })?;
    let mut reply = json!({ "artboards": n });
    if kept > 0 {
        reply["warning"] = json!(format!("Convert to Artboards: {kept} selected object(s) too small for the negative offset were kept"));
    }
    Ok(reply)
}

fn rearrange_artboards(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "artboard.rearrange";
    use super::newdoc::{ArtboardLayout as L, ArtboardOrder as Order};
    // A value given (not null) must be one of the names.
    let named = |key: &str| p.get(key).filter(|v| !v.is_null()).map(|v| v.as_str().unwrap_or_default());
    let by_column = switch_or(p, "byColumn", false, CMD)?;
    let layout = match named("layout") {
        Some(l) => L::parse(l).ok_or_else(|| bad(CMD, "layout must be gridByRow, gridByColumn, row or column"))?,
        None if by_column => L::GridByColumn,
        None => L::GridByRow,
    };
    let order = match named("order") {
        None => Order::default(),
        // Only one column has a top and a bottom to start at.
        Some(o) => Order::parse(o)
            .filter(|o| !o.is_vertical() || layout == L::Column)
            .ok_or_else(|| bad(CMD, "order must be leftToRight or rightToLeft, or with layout column also topToBottom or bottomToTop"))?,
    };
    let count = s.doc()?.doc.artboards.len();
    // `indices` lays out only those artboards, in document order; left out, every artboard.
    let picked: Option<Vec<usize>> = match p.get("indices") {
        Some(v) => Some(super::panelcmds::listed_artboards(&s.doc()?.doc, v, "indices", CMD)?),
        None => None,
    };
    let at = match p.get("at") {
        Some(v) => Some(super::finite_numbers::<2>(v).map(|[x, y]| Point::new(x, y)).ok_or_else(|| bad(CMD, "`at` must be [x, y]"))?),
        None => None,
    };
    // Columns of a grid by row, rows of a grid by column.
    let lines = whole_or(p, "columns", 2, CMD)?;
    let spacing = super::number_in(p, "spacing", 20.0, (-1.0e5, 1.0e5), CMD)?;
    let move_art = switch_or(p, "moveArtwork", true, CMD)?;
    check_switches(p, &["patterns"], CMD)?;
    let locked_and_hidden = super::panelcmds::locked_and_hidden(s, p, move_art, CMD)?;
    let d = &s.doc()?.doc;
    let laid: Vec<usize> = picked.clone().unwrap_or_else(|| (0..count).collect());
    let rects: Vec<Rect> = laid.iter().filter_map(|i| d.artboards.get(*i)).map(|a| a.rect).collect();
    let sizes: Vec<(f64, f64)> = rects.iter().map(|r| (r.width(), r.height())).collect();
    // `at` is the grid's top-left. Without it the grid is laid out around the first artboard, which stays
    // where it is in every order: its cell is at the right from right to left, and at the bottom from
    // bottom to top.
    let start = rects.first().map_or(Point::ZERO, |r| r.origin());
    let (mut origins, rows, cols) = super::newdoc::rearrange_grid(&sizes, at.unwrap_or(start), layout, lines, spacing, order);
    if at.is_none()
        && let Some(&first) = origins.first()
        && first != start
    {
        for o in &mut origins {
            *o = start + (*o - first);
        }
    }
    // A locked artboard stays where it is, and keeps its place in the grid; an artboard not laid
    // out stays where it is.
    let mut deltas = vec![Vec2::ZERO; count];
    for ((i, r), o) in laid.iter().zip(&rects).zip(origins) {
        if let Some(dl) = deltas.get_mut(*i)
            && !d.artboards.get(*i).is_some_and(|a| a.locked)
        {
            *dl = o - r.origin();
        }
    }
    let moved = deltas.iter().filter(|dl| dl.x.abs() > 1e-9 || dl.y.abs() > 1e-9).count();
    let result = match &picked {
        Some(indices) => json!({ "artboards": count, "indices": indices, "moved": moved, "rows": rows, "columns": cols }),
        None => json!({ "artboards": count, "rows": rows, "columns": cols }),
    };
    // When no artboard moves more than 1e-9 pt on either axis, or there is none, the document and
    // its undo history stay as they are.
    if moved == 0 {
        return Ok(result);
    }
    // With moveArtwork, each top-level object (a child of a layer or sublayer) moves with the
    // artboard that owns it (`Document::artboard_owning`: its center is on it, else it overlaps it
    // most, else it lies in its bleed), as Move Artboard takes art, with symbol instances measured
    // by their art; locked and hidden art, and art on a locked artboard, moves only with
    // `locked_and_hidden`.
    fn objects<'a>(n: &'a Node, all: bool, out: &mut Vec<&'a Node>) {
        for c in n.children().into_iter().flatten().filter(|c| c.rides_with_artboard(all)) {
            if c.is_layer() { objects(c, all, out) } else { out.push(c) }
        }
    }
    let locks = d.locked_artboards();
    let symbols = d.symbol_boxes();
    let art: Vec<(NodeId, Vec2)> = if move_art {
        let mut tops = vec![];
        for l in d.layers.iter().filter(|l| l.rides_with_artboard(locked_and_hidden)) {
            objects(l, locked_and_hidden, &mut tops);
        }
        tops.into_iter()
            .filter(|n| locked_and_hidden || !locks.holds(n))
            .filter_map(|n| {
                let b = n.geometric_bounds_with(&symbols)?;
                let dl = *d.artboard_owning(b).and_then(|i| deltas.get(i))?;
                (dl != Vec2::ZERO).then_some((n.id, dl))
            })
            .collect()
    } else {
        vec![]
    };
    let ids: Vec<NodeId> = art.iter().map(|(id, _)| *id).collect();
    let sc = Scaling { patterns: super::object::transform_patterns(s, p, &ids)?, ..Scaling::default() };
    s.edit_with_mesh_transforms("Rearrange Artboards", |d, _, record| {
        let on_area_before = super::object::on_drawing_area(d, &ids);
        let check_boards = !d.canvas.is_infinite();
        let mut masks = TransformedMasks::default();
        for (id, dl) in &art {
            if let Some(n) = d.node_mut(*id) {
                let xf = Affine::translate(*dl);
                n.transform_with(xf, sc, &mut masks);
                record(*id, xf, sc);
                super::object::keep_pixel_aligned_with(n, sc, &mut masks);
            }
        }
        super::object::ensure_stayed_on_drawing_area(d, &on_area_before)?;
        if check_boards {
            for (a, dl) in d.artboards.iter().zip(&deltas) {
                let next = a.rect + *dl;
                if d.artboard_fits_drawing_area(a.rect) && !d.artboard_fits_drawing_area(next) {
                    return Err(EngineError::Other(crate::ARTBOARD_OFF_DRAWING_AREA_ERR.into()));
                }
            }
        }
        let mut moved = vec![];
        for (a, dl) in d.artboards.iter_mut().zip(&deltas) {
            a.rect = a.rect + *dl;
            moved.push((a.id, *dl));
        }
        for (id, dl) in moved {
            d.move_artboard_guides(id, dl);
        }
        Ok(())
    })?;
    Ok(result)
}
