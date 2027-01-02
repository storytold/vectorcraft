//! Layers panel, artboards.
//!
//! The Layers panel works on rows: layers, sublayers, groups and objects. Clicking a row makes it
//! the highlighted row (`layer.setCurrent`; Shift and Ctrl change several, `layer.highlight`) and
//! its layer the current one, where new art goes. Panel commands without `ids` act on the
//! highlighted rows, else on the current layer. More panel-menu operations live in
//! [`super::layerpanel`].

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Affine, PathData, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Appearance, Artboard, ArtboardSide, Document, LAYER_COLORS, LayerColor, Node, NodeId, NodeKind, Scaling, Selection};
use vectorcraft_tools::builder::{is_live_paint, node_outline, sources};

use super::buildcmds::LivePaintMove;
use super::intertwine::Placed;
use super::layerpanel::{ClippingPathsAround, is_clipping_path};
use super::textwrap_results::{warn_dropped, with_dropped};
use super::{
    CommandSpec, Result, Session, at_least, bad, bool_or, check_numbers, check_switches, checked_id, checked_ids_param, checked_node,
    checked_nodes_param, cmd, color_value, f64_or, has_doc, has_selection, ids_param, index, object_param, ok, str_param, switch_or,
};
use crate::EngineError;

/// Most rows one panel command takes (ids are untrusted input).
pub(crate) const MAX_ROWS: usize = 100_000;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "layer.new",
            "New Layer…",
            ["Window", "Layers"],
            Some("Cmd+L"),
            "{name?, top?: bool, below?: bool, color?, template?, locked?, visible?, printable?, preview?, dimImages?, dimAllArt?} a layer directly above the current layer, at its level (a sublayer beside a current sublayer), or directly below it in Draw Behind; `top`: above all layers (Ctrl/Cmd-click the button); `below`: directly below the current layer, at its level (Ctrl/Cmd+Alt-click the button), not with `top`. Options as layer.setProps; refused while an opacity mask is edited (the Layers panel lists only the mask) → {id}",
            super::maskedit::outside_mask_editing,
            new_layer
        ),
        cmd!(
            "layer.newSublayer",
            "New Sublayer…",
            ["Window", "Layers"],
            None,
            "{parent?: layer id (default: the highlighted row's layer, else the current layer), bottom?: bool, name?, …options as layer.new} a sublayer on top of the parent's contents; `bottom`: under the parent's contents (Ctrl/Cmd+Alt-click the button); refused while an opacity mask is edited → {id}",
            super::maskedit::outside_mask_editing,
            new_sublayer
        ),
        cmd!(
            "layer.delete",
            "Delete Selection",
            ["Window", "Layers"],
            None,
            "{ids?|id?} delete rows: layers, sublayers, groups or objects with what they hold (default: the highlighted rows, else the current layer). The last layer stays. An object among them, shown or hidden, on a locked artboard is an error, and nothing is deleted → {deleted}",
            has_doc,
            delete_rows
        ),
        cmd!(
            "layer.duplicate",
            "Duplicate Selection",
            ["Window", "Layers"],
            None,
            "{ids?|id?} copy rows (default: the highlighted rows, else the current layer), each just above its original; a layer's copy is named `<name> copy`. The copies are highlighted → {ids}",
            has_doc,
            duplicate_rows
        ),
        cmd!(
            "layer.setCurrent",
            "Set Current Layer",
            [],
            None,
            "{id, keepRows?: bool} click a row: it alone is highlighted, and the layer it is (or the layer it is in) becomes the current layer, where new art goes. `keepRows` true leaves the highlighted rows as they are. Not an undo step → {id, layer}",
            has_doc,
            set_current
        ),
        cmd!(
            "layer.highlight",
            "Highlight Rows",
            [],
            None,
            "{ids, mode?: \"set\"|\"add\"|\"toggle\"} highlight Layers panel rows (Shift-click: a range, Ctrl-click: toggle one); the last one's layer becomes current. Not an undo step → {rows}",
            has_doc,
            highlight
        ),
        cmd!(
            "layer.setProps",
            "Layer Options…",
            ["Window", "Layers"],
            None,
            "{ids?|id? (default: the highlighted rows, else the current layer), name? (with prefs.identifyObjectsBy xmlId: a valid XML ID, stored as the object name), visible?, locked?, template?, printable?, preview?, dimImages?: 0..100|true (50)|false, dimAllArt?: bool, color?: index 0..26|\"#rrggbb\"|preset name (a hex color with an alpha part, #rrggbbaa or #rgba, is an error)} Layer Options; rows that are not layers take name, visible and locked, and `ids` may name ruler guides (their `guide.list` id), which hide or lock on their own. Template on also locks the layer and dims it to 50% (unless given); off unlocks it and stops dimming. `dimAllArt` fades all art (vectors, type, effects and images) on a template layer instead of only its images (default false). A path directly in a Live Paint group can't take the name Face or Edge, which name the group's faces and edges, unless it has it already. One undo step, and none when every row already has every option given",
            has_doc,
            set_props
        ),
        cmd!(
            "layer.collectInNew",
            "Collect in New Layer",
            ["Window", "Layers"],
            None,
            "{ids?} move rows (default: the highlighted rows, else the selected objects) into a new layer where the topmost of them was (a sublayer when they are in a layer), deselecting every selected object left hidden or locked (the key object too). Rows that leave a Live Paint group's paths or an Intertwine group change that group, and a path that leaves a compound path takes its look, as layer.move does. Refused for a clipping path, for art that would leave a clipping path or go into one (rows can be collected across layers and plain groups of one clipping path when those are shown and have no effects, and nothing up to and including the clipping path has a clipping mask of its own; a live object such as a compound shape or a Live Paint group is not a plain group), for art of a clipping path that a Pathfinder effect other than Trap combines, for the sources group of a Live Paint group or a Shaper Group, and while an opacity mask is edited → {id, warning? (objects that left a live object lost text wrap options because wrapping text around them would take too much work)}",
            super::maskedit::outside_mask_editing,
            collect
        ),
        cmd!(
            "layer.selectAll",
            "Select Art",
            [],
            None,
            "{id, add?: bool} or {range: [id…], add?: bool} the Layers panel's selection column: select the visible, unlocked art of a layer (its sublayers' too), or the object itself; `add` (Shift-click with no square clicked before, or Ctrl/Cmd-click) adds it to the selection, or removes it when it is all selected already. `range` (Shift-click, the rows from the last square clicked to this one): the art of every listed row that is visible, unlocked and inside the isolated art is selected, or added to the selection with `add` (Shift+Ctrl/Cmd-click); a range with no such row is an error. Not an undo step; the highlighted rows stay → {selected: [..]} (with `range`: {range, selected})",
            has_doc,
            select_art
        ),
        cmd!(
            "layer.selectHighlighted",
            "Select Art of Highlighted Rows",
            [],
            None,
            "{add?: bool} select the art of the Layers panel's highlighted rows, as clicking each row's selection square does: a layer's or sublayer's visible, unlocked art (its sublayers' too), or the group or object itself; hidden and locked rows and rows outside the isolated art are left out. `add` adds the art to the selection. No highlighted row, or none that is visible and unlocked, is an error. Not an undo step; the highlighted rows stay → {rows, selected: [..]}",
            has_doc,
            select_highlighted
        ),
        cmd!(
            "layer.move",
            "Move Rows",
            [],
            None,
            "{ids|id, target, place?: \"above\"|\"below\"|\"inside\" (default inside), copy?: bool} drag rows in the Layers panel: above or below the target row (beside it, in its layer or group), or inside a layer, group or Intertwine group (on top of its contents). Layers go only in layers or at the top level, objects in layers, groups and Intertwine groups; an object placed beside a top-level layer goes inside it. An opacity mask being edited takes no layers and not the object it masks. An object placed in an Intertwine group becomes a member drawn in its row's order, with no arranged areas, and one placed in a group that is a member becomes part of that member; one that is or holds an Intertwine group, a Repeat, a graph or a Live Paint group is refused. A member moved out of its Intertwine group drops its arranged areas, and a group left with one member is replaced by that member, or becomes a plain group of it when the group has an opacity, blending, appearance, mask, lock or hidden state of its own, or a text wrap that the member cannot take because it is hidden or its outline is over 20,000 anchors and subpaths (with no member, it is removed). A path moved or copied out of a compound path takes its paint, fill rule, transparency and pixel alignment; refused when the copies of the opacity mask for the paths would hold more than 250,000 objects. A row never goes into itself; a locked layer or group takes nothing; the sources group of a Live Paint group or a Shaper Group stays in the group. A clipping path moved among the members of its clip group or clipping layer goes on clipping; one moved out releases the clip. `copy` (Alt-drag) moves copies, which may also go above or below a row they copy (the target among `ids`). A row that goes into a Live Paint group from elsewhere joins its paths as livePaint.merge adds them, and the group is selected (paths, compound paths, groups of them and Live Paint groups; anything else is refused and nothing moves); a row that goes into or leaves a Live Paint group's paths makes the group's faces and edges again, keeping the paint of those that stay. Every selected object left hidden or locked, such as one moved into a hidden layer or group, is deselected (the key object too). One undo step (none when every row is already there) → {ids (a row that joined a Live Paint group is listed as the group), warning? (objects that left a live object lost text wrap options because wrapping text around them would take too much work)}",
            has_doc,
            move_rows
        ),
        cmd!(
            "node.move",
            "Reorder",
            [],
            None,
            "{id, parent?: id (null = top level), index} put a row at `index` (0 = bottom) of `parent` (layers only at the top level or in layers; an opacity mask being edited takes what it takes from layer.move; moving the mask among its siblings retains its clipping role; moving it outside releases the clip; a path also goes into a shown, unlocked compound path whose layer and groups are shown and unlocked and that is not on a locked artboard (unless it is new art there that is still selected), and gives up its own paint (the compound path becomes pixel-aligned when the path or the compound path it leaves was), and an empty compound path takes the paint the first path that goes in was drawn with; a path that leaves a compound path for a layer or a group takes its paint, fill rule, transparency and pixel alignment; an Intertwine group takes and gives up members as layer.move does), deselecting every selected object left hidden or locked (the key object too); a Live Paint group or its paths take a row as layer.move does; the sources group of a Shaper Group stays at the bottom of the group → null, or {warning, warningDetails} (objects that left a live object lost text wrap options because wrapping text around them would take too much work)",
            has_doc,
            move_node
        ),
        cmd!(
            "artboard.new",
            "New Artboard",
            ["Window", "Artboards"],
            None,
            "{x?, y?, width?, height? (each more than 0 and at most 3,999,856 pt, as file.new takes them), name?, color?: color (its background color, as artboard.setProps takes it, #rrggbbaa and #rgba refused; default: none), guideLabel?: name | \"#rrggbb\" | null (its guide label, as artboard.setProps takes it; default: none), showCenterMark?: bool, showCrossHairs?: bool, showVideoSafeAreas?: bool (as artboard.setProps takes them; default false), videoRulerPixelAspectRatio?: number 0.1–10 (as artboard.setProps takes it; default 1), side?: \"left\"|\"right\"|\"top\"|\"bottom\" (the size of artboard `beside`, 20 pt from that side of it; refused with x, y, width or height), beside?: n (the artboard `side` places it by; default the last)} (default place: right of the last)",
            has_doc,
            artboard_new
        ),
        cmd!(
            "artboard.delete",
            "Delete Artboard",
            ["Window", "Artboards"],
            None,
            "{index | indices: [index…]} delete artboards (with their guides) in one step; one is always left, and a locked one, or the one an open Create Font Sheet dialog uses, is an error",
            has_doc,
            artboard_delete
        ),
        cmd!(
            "artboard.deleteEmpty",
            "Delete Empty Artboards",
            ["Window", "Artboards"],
            None,
            "{} delete every artboard with no artwork on it (no object, hidden, locked and template art included, whose visual bounds or brush art meet or touch it, clip groups and clipping layers by their members inside the clip; guides don't count), with its guides, in one step; locked artboards stay; when every artboard is empty and none is locked, artboard 1 stays (with a locked one left, artboard 1 can go); an error, with nothing deleted, when one of them is the artboard an open Create Font Sheet dialog uses → {deleted: [index…]} (the indices before deleting)",
            has_empty_artboards,
            artboard_delete_empty
        ),
        cmd!(
            "artboard.setProps",
            "Artboard Options…",
            ["Window", "Artboards"],
            None,
            "{index | artboards: [{index, name?, color?, guideLabel?, locked?, showCenterMark?, showCrossHairs?, showVideoSafeAreas?, videoRulerPixelAspectRatio?, x?, y?, width?, height?}…] (several artboards in one undo step, each with its own fields; the art on each before any of them changes (as artboard.move takes it) goes with it, and an object on several goes with the first listed that moves or scales its art), name?, color?: color (\"#rrggbb\", {c,m,y,k}, … as the paint commands take, #rrggbbaa and #rgba refused: the background color the canvas draws the artboard's paper in, multiplied with the Simulate Colored Paper color while that is on. Supported artboard exports and printing include it by default. This includes raster exports with `selectedOnly: true` when the output area is an artboard. Set `includeArtboardFill: false` on the export or print command to omit it. Exports cropped to selection bounds, artwork bounds, or an explicit raster region leave it out, as do formats that do not support artboard fills) | null (no background color), guideLabel?: name | \"#rrggbb\" | null (the guide label: the canvas draws the artboard's own guides (guide.add with artboard) in this color instead of the guide color preference, selected ones still in the selection color; a layer color's name spelled exactly as Layer Options lists it (\"Light Blue\", \"Red\", …) or #rrggbb; null for none, which new artboards and older files have; screen-only, so exports and print leave it out; it can change on a locked artboard; an invalid value anywhere in the list changes nothing), locked?: bool (the Artboards panel's lock column: a locked artboard keeps its rectangle (a new x, y, width or height is an error unless locked is false), can't be moved, deleted or cut, and Rearrange and Fit to Artwork Bounds leave it as it is; the art on it (each object of a layer or sublayer whose bounds with strokes overlap it, a group as one object) acts as locked art until it is unlocked: clicks, marquees, select.set, select.all and the tools pass over it (art drawn or pasted onto it stays selected and editable until a selection leaves it out or it is moved off the locked artboards), it is deselected, and when another artboard moves or scales it stays unless lockedAndHidden), showCenterMark?: bool (Artboard Options' Show Center Mark: the canvas draws a mark at the artboard's center), showCrossHairs?: bool (Show Cross Hairs: the canvas draws a line from the middle of each side through the center), showVideoSafeAreas?: bool (Show Video Safe Areas: the canvas draws the action-safe area 3.5% and the title-safe area 5% in from each edge, as EBU R 95 sets them; the three are screen-only, as the artboard's edges are: exports and print leave them out), videoRulerPixelAspectRatio?: number 0.1–10 (Video Ruler Pixel Aspect Ratio: the width of one video pixel over its height, which View › Rulers › Show Video Rulers counts the artboard in; default 1, square pixels), x?, y?, width?, height? (pt, 1 or more: a smaller side is an error unless the artboard has it already), keepOwnSize?: bool (true in the journal's step of a call that gave such a side, so a replay keeps it too while the artboard has it), moveArt?: bool (default false; a position-only change moves the art on the artboard, as artboard.move takes it, with its artboard, and the artboard's own screen print marks group wherever it lies, while another artboard's group lying on it stays with its own), scaleArt?: bool (Scale Artwork with Artboard: resized, the artboard takes the art on it, as artboard.move takes it (locked and hidden art only with lockedAndHidden?: bool, default prefs moveLockedWithArtboard) and its guides from its old rectangle onto the new one, each side by its own ratio; strokes/corners/patterns as object.scale), strokes?: bool, symbolArtStrokes?: bool, corners?: bool, patterns?: bool (the four as object.scale, for art that moves or scales with the artboard), lockedAndHidden?: bool (locked and hidden art moves along; default: the preference; recorded in the journal so a replay matches)} → null, or with scaleArt {scaled: the art scaled}; no undo step when nothing changes; an error, with nothing changed, when a move takes an artboard from inside the drawing area to outside it. A move changes both edges on either axis. A resize that keeps the opposite edge in place is not checked.",
            has_doc,
            artboard_set
        ),
        cmd!(
            "artboard.fitToArt",
            "Fit to Artwork Bounds",
            ["Object", "Artboards"],
            None,
            "{index?: n | indices?: [n…] (0-based; the app passes the selected artboards: the Artboard tool's, else the active one; default: the first)} each artboard fits the art on it that shows (with its strokes, brush art and effects; hidden objects and layers, guides and template layers don't count), in one undo step (none when every artboard already fits): an object counts for every artboard its bounds overlap, and a group or clipping layer counts as one object; an artboard with no art, or a locked one, stays as it is, and the command fails when every artboard it names is locked, none has art, or a fit would move an artboard that lies on the drawing area outside it; → {warning} when the art is measured with clipping paths open because their copies exceed the object limit",
            has_doc,
            artboard_fit_art
        ),
        cmd!(
            "artboard.fitToSelection",
            "Fit to Selected Art",
            ["Object", "Artboards"],
            None,
            "{index?: n (0-based; the app passes the active artboard; default: the first)} the artboard fits the selected art (with its strokes, brush art and effects); a locked artboard stays as it is (an error when the fit would change it); an error when the fit would move an artboard that lies on the drawing area outside it",
            has_selection,
            artboard_fit_sel
        ),
        cmd!(
            "layer.clippingMask.toggle",
            "Make/Release Clipping Mask",
            ["Window", "Layers"],
            None,
            "{id?: layer or group (default: the one highlighted layer or group row, else the one selected group, else the current layer)} make: its top object (a path, compound path or text, which loses its paint) clips the rest and stays on top (new art added over it is clipped too); an error, with nothing changed, for a graph, a Shaper group, a Live Paint group, a compound shape, an Image Trace object, a dimension, a flare, an Objects on Path group, a plug-in's generated art, and a group inside one of these; release: it stops clipping, the clipping path stays unpainted → {clip, warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
            has_doc,
            clip_toggle
        ),
        cmd!(
            "layer.target",
            "Target",
            [],
            None,
            "{id, add?: bool, preserveSelection?: bool} or {range: [id…], add?: bool} target a layer, group or object as clicking its target circle in the Layers panel does: a layer gets its visible, unlocked art (its sublayers' too) selected and becomes the current layer, and appearance.*, effect.*, transparency.* and the opacity-mask commands without `ids` then act on the layer itself; anything else is selected. `add` (Ctrl/Cmd-click): the item joins the selection, or leaves it when all selected; nothing is targeted. `range` (Shift-click, the rows from the last circle clicked to this one): the art of every listed row that is visible, unlocked and inside the isolated group is selected, or added to the selection with `add` (Shift+Ctrl/Cmd-click); nothing is targeted. With `preserveSelection: true`, target a single layer, keep the selection's objects and points, and end editing of any selected symbol part, Objects on Path member or type path. Cannot be combined with a range or `add: true`. Any other selection change ends the targeting (`document.inspect` → target) → {id, selected: [..]} (with `range`: {range, selected})",
            has_doc,
            target
        ),
        cmd!(
            "layer.pasteRemembersLayers",
            "Paste Remembers Layers",
            ["Window", "Layers"],
            None,
            "{on?} (default: toggle) the document option: on, the Paste commands put objects back into the layers or sublayers they were copied from (in that document while they are still there, else by the names of the layer and the layers around it, the topmost match first; a missing sublayer is made inside its layer, a missing top-level layer on top; a hidden or locked one is an error and nothing is pasted), off into the current layer; while an opacity mask is edited, pasted objects go into the mask either way, and art pasted with copied artboards goes back into its own layers; one undo step when it changes (document.inspect → pasteRemembersLayers) → {on}",
            has_doc,
            paste_remembers_layers
        ),
    ]
}

/// The rows a panel command acts on: `ids` or `id`, else the highlighted rows, else the current
/// layer (capped at [`MAX_ROWS`]).
pub(crate) fn rows_param(s: &Session, p: &Value, command: &str) -> Result<Vec<NodeId>> {
    rows_or_guides_param(s, p, command, false)
}

/// The rows [`rows_param`] reads; given ruler guide ids are taken too when `guides`, else refused.
fn rows_or_guides_param(s: &Session, p: &Value, command: &str, guides: bool) -> Result<Vec<NodeId>> {
    // Presence is explicit intent: validate every target before fallback, truncation or edits.
    let mut ids = if p.get("ids").is_some() {
        checked_nodes_param(s, p, "ids", command, guides)?
    } else if let Some(id) = p.get("id") {
        vec![checked_node(s, id, command, guides)?]
    } else {
        let st = s.doc()?;
        let rows = st.highlighted_rows();
        if rows.is_empty() { st.current_layer().into_iter().collect() } else { rows }
    };
    ids.truncate(MAX_ROWS);
    Ok(ids)
}

/// `ids` that exist, without repeats or rows inside another listed row, in paint order (bottom
/// first).
pub(crate) fn row_roots(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let set: HashSet<NodeId> = ids.iter().copied().filter(|i| d.node(*i).is_some()).collect();
    let keep: Vec<NodeId> = set
        .iter()
        .copied()
        .filter(|id| d.ancestry(*id).is_some_and(|a| a.split_last().is_none_or(|(_, above)| !above.iter().any(|x| set.contains(x)))))
        .collect();
    d.paint_order(keep)
}

/// Whether `parent` (None: the top level) can hold `n`: layers go at the top level or in layers,
/// anything else in layers, groups and Intertwine groups (which also check what the object holds:
/// [`super::intertwine::refused_in`]).
pub(crate) fn accepts(d: &Document, parent: Option<NodeId>, n: &Node) -> bool {
    match parent {
        None => n.is_layer(),
        Some(p) => match d.node(p).map(|x| &x.kind) {
            Some(NodeKind::Layer { .. }) => true,
            // A ruler guide stays directly in a layer or sublayer.
            Some(NodeKind::Group { .. } | NodeKind::Intertwine { .. }) => !n.is_layer() && !n.is_ruler_guide(),
            _ => false,
        },
    }
}

/// Whether `id` or a container around it is locked: `layer.move` and `guide.setLayer` put nothing in
/// such a layer or group.
pub fn locked_within(d: &Document, id: NodeId) -> bool {
    d.ancestry(id).unwrap_or_default().iter().any(|a| d.node(*a).is_some_and(|n| n.locked))
}

/// The number and the names of a document's layers and sublayers, from which [`NewLayers::make`]
/// names and colors a new layer. [`NewLayers::of`] reads them in one walk of the document, and
/// [`NewLayers::add`] counts each new layer as it goes in.
pub(crate) struct NewLayers {
    count: usize,
    taken: HashSet<String>,
}

impl NewLayers {
    pub(crate) fn of(d: &Document) -> Self {
        let mut layers = Self { count: 0, taken: HashSet::new() };
        d.walk(|n| layers.note(n));
        layers
    }

    /// A new layer named `name` (default: the next `Layer N`, as [`Document::next_layer_name`]
    /// gives it) in the next layer color.
    pub(crate) fn make(&self, d: &mut Document, name: Option<&str>) -> Node {
        let name = name
            .map(str::to_string)
            .unwrap_or_else(|| (self.count + 1..).map(|i| format!("Layer {i}")).find(|name| !self.taken.contains(name)).unwrap_or_default());
        let id = d.alloc_id();
        Node::layer(id, &name, LayerColor::Preset((self.count % LAYER_COLORS.len()) as u8))
    }

    /// Count `n`, a layer going into the document, and the layers inside it.
    pub(crate) fn add(&mut self, n: &Node) {
        n.walk(&mut |c| self.note(c));
    }

    fn note(&mut self, n: &Node) {
        if n.is_layer() {
            self.count += 1;
            self.taken.extend(n.name.clone());
        }
    }
}

/// A new layer named `name` (default: the next `Layer N`) in the next layer colour.
pub(crate) fn make_layer(d: &mut Document, name: Option<&str>) -> Node {
    NewLayers::of(d).make(d, name)
}

/// A layer colour: a preset index (0–26), `#rrggbb` or a preset's name (any case). A hex color
/// with an alpha part (`#rrggbbaa` or `#rgba`) is an error.
pub(super) fn layer_color_param(v: &Value) -> std::result::Result<LayerColor, String> {
    match v {
        Value::Number(n) => match n.as_u64() {
            Some(i) if index(i) < LAYER_COLORS.len() => Ok(LayerColor::Preset(i as u8)),
            _ => Err(format!("a colour index is 0 to {}, not {n}", LAYER_COLORS.len() - 1)),
        },
        Value::String(s) => {
            if let Some(i) = LAYER_COLORS.iter().position(|(name, _)| name.eq_ignore_ascii_case(s.trim())) {
                return Ok(LayerColor::Preset(i as u8));
            }
            let refused = || format!("`{s}` is not a colour (#rrggbb or a preset name)");
            if super::hex_with_alpha(s) {
                return Err(refused());
            }
            let c = vectorcraft_color::Color::from_hex(s).ok_or_else(refused)?;
            let [r, g, b, _] = c.to_rgba8(1.0);
            Ok(LayerColor::Custom([r, g, b]))
        }
        _ => Err(format!("a colour is an index, #rrggbb or a preset name, not {v}")),
    }
}

/// Layer Options in `p` applied to layer or row `n` (validated first by [`check_options`]).
/// `xml_id`: Preferences › Units › Identify Objects By › XML ID — `name` is an XML id and is
/// stored as the object name ([`vectorcraft_doc::xml_id`]).
fn apply_options(n: &mut Node, p: &Value, xml_id: bool) {
    if let Some(v) = str_param(p, "name") {
        super::buildcmds::keep_live_paint(n);
        if v.trim().is_empty() {
            // A layer keeps a name; an object goes back to its generated `<Kind>` one.
            if !n.is_layer() {
                n.name = None;
            }
        } else {
            let name = if xml_id { vectorcraft_doc::xml_id::to_object_name(v) } else { v.to_string() };
            if n.extras().auto_layer_name.is_some() {
                n.extras_mut().auto_layer_name = None;
            }
            n.name = Some(name.chars().take(512).collect());
        }
    }
    if let Some(v) = p.get("visible").and_then(Value::as_bool) {
        n.visible = v;
    }
    let locked = p.get("locked").and_then(Value::as_bool);
    if let Some(v) = locked {
        n.locked = v;
    }
    let mut lock = None;
    if let NodeKind::Layer { template, printable, color, preview, dim_images, dim_all_art, .. } = &mut n.kind {
        let dim_given = p.get("dimImages").is_some();
        if let Some(v) = p.get("template").and_then(Value::as_bool)
            && v != *template
        {
            *template = v;
            // A template is locked and its images dimmed; it stops being either with it.
            lock = Some(v);
            if !dim_given {
                *dim_images = v.then_some(50);
            }
        }
        if let Some(v) = p.get("printable").and_then(Value::as_bool) {
            *printable = v;
        }
        if let Some(v) = p.get("preview").and_then(Value::as_bool) {
            *preview = v;
        }
        match p.get("dimImages") {
            Some(Value::Bool(false) | Value::Null) => *dim_images = None,
            Some(Value::Bool(true)) => *dim_images = Some(50),
            Some(v) => {
                if let Some(x) = v.as_f64().filter(|x| x.is_finite()) {
                    *dim_images = Some(x.clamp(0.0, 100.0).round() as u8);
                }
            }
            None => {}
        }
        if let Some(v) = p.get("dimAllArt").and_then(Value::as_bool) {
            *dim_all_art = v;
        }
        if let Some(c) = p.get("color").and_then(|v| layer_color_param(v).ok()) {
            *color = c;
        }
    }
    if let (Some(v), None) = (lock, locked) {
        n.locked = v;
    }
}

/// Whether Layer Options `p` ([`apply_options`]) would change row `n`: its name, eye, lock or
/// layer options.
fn changes_options(n: &Node, p: &Value, xml_id: bool) -> bool {
    let mut after = n.clone();
    apply_options(&mut after, p, xml_id);
    let options = |n: &Node| match &n.kind {
        NodeKind::Layer { color, template, printable, preview, dim_images, dim_all_art, .. } => {
            Some((*color, *template, *printable, *preview, *dim_images, *dim_all_art))
        }
        _ => None,
    };
    after.extras().auto_layer_name != n.extras().auto_layer_name
        || after.name != n.name
        || after.visible != n.visible
        || after.locked != n.locked
        || options(&after) != options(n)
}

/// Bad values in Layer Options params, as an error for `cmd`.
/// `xml_id`: Preferences › Units › Identify Objects By › XML ID — a non-empty `name` must be a
/// valid XML id.
fn check_options(cmd: &str, p: &Value, xml_id: bool) -> Result<()> {
    if let Some(v) = p.get("color") {
        layer_color_param(v).map_err(|e| bad(cmd, e))?;
    }
    for k in ["visible", "locked", "template", "printable", "preview", "dimAllArt"] {
        if p.get(k).is_some_and(|v| !v.is_boolean()) {
            return Err(bad(cmd, format!("`{k}` is true or false")));
        }
    }
    if let Some(v) = p.get("dimImages")
        && !(v.is_boolean() || v.is_null() || v.as_f64().is_some_and(f64::is_finite))
    {
        return Err(bad(cmd, "`dimImages` is a percentage or false"));
    }
    let name = super::recorded_text(p, "name", cmd)?;
    if xml_id
        && let Some(name) = name.filter(|n| !n.trim().is_empty())
        && !vectorcraft_doc::xml_id::is_valid(name)
    {
        return Err(bad(cmd, "Identify Objects By is XML ID: the name must be a valid XML ID (start with a letter, underscore or colon; no spaces)"));
    }
    Ok(())
}

/// Layers panel → Paste Remembers Layers.
fn paste_remembers_layers(s: &mut Session, p: &Value) -> Result<Value> {
    let cur = s.doc()?.doc.paste_remembers_layers;
    let on = switch_or(p, "on", !cur, "layer.pasteRemembersLayers")?;
    if on != cur {
        s.edit("Paste Remembers Layers", |d, _| {
            d.paste_remembers_layers = on;
            Ok(())
        })?;
    }
    Ok(json!({ "on": on }))
}

/// The Layers panel's target circle.
fn target(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.target";
    let preserve = switch_or(p, "preserveSelection", false, C)?;
    if let Some(ids) = ids_param(p, "range", C)? {
        if preserve {
            return Err(bad(C, "`preserveSelection` needs a single layer id"));
        }
        return target_range(s, p, ids);
    }
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let st = s.doc()?;
    let n = st.doc.node(id).ok_or(EngineError::NoNode(id))?;
    if !st.doc.is_editable(id) {
        return Err(bad(C, "the object is hidden or locked"));
    }
    if !in_isolation(&st.doc, st.isolation, id) {
        return Err(bad(C, "the object is outside the isolated group"));
    }
    let layer = n.is_layer();
    let rows = st.layer_rows.clone();
    let add = switch_or(p, "add", false, C)?;
    if preserve {
        if !layer || add {
            return Err(bad(C, "`preserveSelection` needs a layer id with `add` off"));
        }
        s.select(|_, sel| {
            sel.symbol_part = None;
            sel.on_path_member = None;
            sel.type_paths.clear();
            sel.target = Some(id);
        })?;
    } else if add {
        s.select(|d, sel| sel.toggle_target(d, id))?;
    } else {
        s.select(|d, sel| sel.set_target(d, id))?;
    }
    let make_current = layer && !s.restoring_selection;
    let st = s.doc_mut()?;
    // Targeting doesn't change which rows are highlighted.
    st.layer_rows = rows;
    if make_current {
        st.active_layer = Some(id);
    }
    Ok(json!({ "id": id.0, "selected": st.selection.objects.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

/// `layer.target` with `range`, a Shift-click range of target circles: the art of every listed row
/// that is visible, unlocked and inside the isolated group is selected, or added to the selection
/// with `add`. Nothing is targeted, and the highlighted rows stay. The current layer follows the
/// selection, as with any selection change ([`Session::select`]).
fn target_range(s: &mut Session, p: &Value, mut ids: Vec<NodeId>) -> Result<Value> {
    const C: &str = "layer.target";
    ids.truncate(MAX_ROWS);
    let add = switch_or(p, "add", false, C)?;
    let rows = {
        let st = s.doc()?;
        // Measures the locked artboards once for every row, not once per row.
        let editable = st.doc.editable();
        ids.retain(|id| st.doc.node(*id).is_some() && editable(*id) && in_isolation(&st.doc, st.isolation, *id));
        st.layer_rows.clone()
    };
    if ids.is_empty() {
        return Err(bad(C, "no row in the range is visible, unlocked and inside the isolated group"));
    }
    s.select(|d, sel| sel.target_range(d, &ids, add))?;
    let st = s.doc_mut()?;
    // Targeting doesn't change which rows are highlighted.
    st.layer_rows = rows;
    Ok(json!({ "range": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "selected": st.selection.objects.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

fn default_clip_target(st: &crate::DocState) -> Option<NodeId> {
    let container = |id: &NodeId| st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }));
    let row = match st.highlighted_rows().as_slice() {
        [id] if container(id) => Some(*id),
        _ => None,
    };
    let group = match st.selection.objects.as_slice() {
        [id] if matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Group { .. })) => Some(*id),
        _ => None,
    };
    row.or(group).or(st.current_layer())
}

fn top_clip_object(n: &Node) -> Option<&Node> {
    n.children()?.iter().rev().find(|c| !c.is_ruler_guide()).map(Arc::as_ref)
}

/// Whether the Layers panel can make or release a clipping mask on its current target.
pub fn can_toggle_layer_clip(st: &crate::DocState) -> bool {
    default_clip_target(st).and_then(|id| st.doc.node(id)).is_some_and(|n| {
        n.clips()
            || (matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. })
                && top_clip_object(n).is_some_and(super::object::is_clipping_path_kind)
                && refuses_mask(&st.doc, n).is_none())
    })
}

/// Why no clipping mask can be made of the objects in layer or group `n`, which then are parts of a
/// live object ([`super::create::refuses_art`]). None when one can, and when `n` clips already: that
/// mask can be released.
fn refuses_mask(d: &Document, n: &Node) -> Option<String> {
    let container = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
    if container && !n.clips() { super::create::refuses_art(d, n.id, false) } else { None }
}

/// The Layers panel's clipping mask button: the top object of a layer (or group) clips the rest,
/// or the clipping mask is released.
fn clip_toggle(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    // An `id` given is used as given: one that isn't an object id fails (#785).
    let given = match crate::cmd::given(p, "id") {
        Some(v) => Some(checked_id(s, v, "layer.clippingMask.toggle")?),
        None => None,
    };
    let id = given.or_else(|| default_clip_target(st)).ok_or_else(|| bad("layer.clippingMask.toggle", "no layer"))?;
    // The check comes before the edit so that a refused call leaves any typing as it is.
    if let Some(why) = st.doc.node(id).and_then(|n| refuses_mask(&st.doc, n)) {
        return Err(bad("layer.clippingMask.toggle", why));
    }
    let toggle = |d: &mut Document| -> Result<bool> {
        let n = d.node(id).ok_or(EngineError::NoNode(id))?;
        if !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
            return Err(bad("layer.clippingMask.toggle", "not a layer or group"));
        }
        if n.clips() {
            super::object::release_clip(d, id);
            return Ok(false);
        }
        // The topmost object: a layer's ruler guides above its art do not clip.
        let top = top_clip_object(n).map(|c| c.id).ok_or_else(|| EngineError::Other("the layer has no objects to clip by".into()))?;
        super::object::make_clipping_path(d, top)?;
        let members: Vec<NodeId> = d.node(id).and_then(Node::children).into_iter().flatten().map(|c| c.id).collect();
        super::object::unmark_but(d, &members, top);
        if let Some(n) = d.node_mut(id) {
            n.set_clips(true);
        }
        Ok(true)
    };
    let (clip, wrap_dropped) = with_dropped(|| {
        s.edit("Make/Release Clipping Mask", |d, _| {
            let before = d.clone();
            let clip = toggle(d)?;
            // A group that no longer clips, or whose clipping path no longer clips to where its members
            // overlap, has the outline of all its members.
            super::intertwine::fit_freed_wraps(&before, d, [id])?;
            Ok(clip)
        })
    })?;
    let mut reply = json!({ "clip": clip });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// A new layer with the options in `p`, at `parent`/`index`; it becomes current and highlighted.
fn add_layer(s: &mut Session, p: &Value, cmd: &str, label: &str, place: impl FnOnce(&Document) -> Result<(Option<NodeId>, usize)>) -> Result<Value> {
    check_switches(p, &["top"], cmd)?;
    let xml_id = s.prefs.identify_objects_by == "xmlId";
    check_options(cmd, p, xml_id)?;
    let name = str_param(p, "name").filter(|n| !n.trim().is_empty()).map(str::to_string);
    let id = s.edit(label, |d, _| {
        let (parent, index) = place(d)?;
        let mut n = make_layer(d, name.as_deref());
        apply_options(&mut n, p, xml_id);
        Ok(d.insert(parent, index, n)?)
    })?;
    let st = s.doc_mut()?;
    st.active_layer = Some(id);
    st.layer_rows = vec![id];
    Ok(json!({ "id": id.0 }))
}

fn new_layer(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.new";
    let below = switch_or(p, "below", false, C)?;
    let top = bool_or(p, "top", false);
    if below && top {
        return Err(bad(C, "`top` and `below` can't both be true"));
    }
    // In Draw Behind a layer given neither `top` nor `below` goes below the current layer.
    let below = below || (!top && s.draw_mode == crate::DrawMode::Behind);
    let st = s.doc()?;
    // Above the current layer, at its level; below it with `below`; on top of everything with `top`.
    let cur = st.current_layer().filter(|_| !top);
    add_layer(s, p, C, "New Layer", |d| match cur.and_then(|c| d.position(c)) {
        Some((parent, i, _)) => Ok((parent, if below { i } else { i + 1 })),
        None => Ok((None, if below { 0 } else { usize::MAX })),
    })
}

fn new_sublayer(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.newSublayer";
    let st = s.doc()?;
    let row = st.highlighted_rows().last().and_then(|r| st.doc.layer_containing(*r));
    // A `parent` given is used as given: one that isn't an object id fails (#785).
    let given = match crate::cmd::given(p, "parent") {
        Some(v) => Some(checked_id(s, v, C)?),
        None => None,
    };
    let parent = given.or(row).or(st.current_layer()).ok_or_else(|| bad(C, "no parent layer"))?;
    if !st.doc.node(parent).is_some_and(Node::is_layer) {
        return Err(bad(C, "the parent must be a layer or sublayer"));
    }
    let index = if switch_or(p, "bottom", false, C)? { 0 } else { usize::MAX };
    add_layer(s, p, C, "New Sublayer", |_| Ok((Some(parent), index)))
}

/// The error of a deletion of an object on a locked artboard.
pub(crate) const ON_LOCKED_ARTBOARD: &str = "cannot delete objects on a locked artboard";

/// Refuses command `cmd`, which deletes `rows` with what they hold, when an object among that is on
/// a locked artboard. The error lists the first 20 such objects.
pub(super) fn refuse_on_locked_artboard(d: &Document, rows: &[NodeId], cmd: &str) -> Result<()> {
    let held = d.locked_artboards().held_in(rows, 20);
    if held.is_empty() {
        return Ok(());
    }
    let list = held.iter().map(|i| i.0.to_string()).collect::<Vec<_>>().join(", ");
    Err(bad(cmd, format!("{ON_LOCKED_ARTBOARD}: {list}")))
}

fn delete_rows(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = rows_param(s, p, "layer.delete")?;
    let st = s.doc()?;
    let ids = row_roots(&st.doc, &ids);
    if ids.is_empty() {
        return Err(bad("layer.delete", "no such rows"));
    }
    let listed: HashSet<NodeId> = ids.iter().copied().collect();
    if st.doc.layers.iter().all(|l| listed.contains(&l.id)) {
        return Err(EngineError::Other("a document needs at least one layer".into()));
    }
    refuse_on_locked_artboard(&st.doc, &ids, "layer.delete")?;
    s.edit("Delete Selection", |d, sel| {
        // The guides on the deleted layers go with them.
        d.remove_many(&ids)?;
        sel.prune(d);
        Ok(())
    })?;
    let st = s.doc_mut()?;
    st.layer_rows.clear();
    if st.current_layer().is_none() {
        st.active_layer = st.doc.default_layer();
    }
    Ok(json!({ "deleted": ids.len() }))
}

fn duplicate_rows(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = rows_param(s, p, "layer.duplicate")?;
    let ids = row_roots(&s.doc()?.doc, &ids);
    if ids.is_empty() {
        return Err(bad("layer.duplicate", "no such rows"));
    }
    let copies = s.edit("Duplicate Selection", |d, _| {
        // A copied layer's ruler guides are copied with it.
        super::edit::copy_above(d, &ids, |_, n, c| {
            if n.is_layer() {
                c.name = Some(format!("{} copy", n.display_name()));
            }
        })
    })?;
    s.doc_mut()?.layer_rows = copies.clone();
    Ok(json!({ "ids": copies.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

fn set_current(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.setCurrent";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let keep_rows = switch_or(p, "keepRows", false, C)?;
    let st = s.doc_mut()?;
    let layer = st.doc.layer_containing(id).ok_or(EngineError::NoNode(id))?;
    st.active_layer = Some(layer);
    if !keep_rows {
        st.layer_rows = vec![id];
    }
    st.revision += 1;
    Ok(json!({ "id": id.0, "layer": layer.0 }))
}

fn highlight(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.highlight";
    let mut ids = ids_param(p, "ids", C)?.ok_or_else(|| bad(C, "missing ids"))?;
    ids.truncate(MAX_ROWS);
    let mode = super::recorded_text(p, "mode", C)?.unwrap_or("set");
    let st = s.doc_mut()?;
    ids.retain(|id| st.doc.node(*id).is_some());
    let mut rows = st.highlighted_rows();
    match mode {
        "set" => rows.clear(),
        "add" | "toggle" => {}
        other => return Err(bad(C, format!("mode is set, add or toggle, not `{other}`"))),
    }
    // `rows` keeps the highlight order. With more than 8 ids, `held` holds the same rows as a set and
    // answers each lookup; with fewer, each lookup searches `rows`.
    let mut held: Option<HashSet<NodeId>> = (ids.len() > 8).then(|| rows.iter().copied().collect());
    let mut last = None;
    for id in ids {
        let has = held.as_ref().map_or_else(|| rows.contains(&id), |h| h.contains(&id));
        if mode == "toggle" && has {
            rows.retain(|r| *r != id);
            if let Some(h) = &mut held {
                h.remove(&id);
            }
        } else if !has {
            rows.push(id);
            if let Some(h) = &mut held {
                h.insert(id);
            }
            last = Some(id);
        }
    }
    if let Some(layer) = last.or(rows.last().copied()).and_then(|id| st.doc.layer_containing(id)) {
        st.active_layer = Some(layer);
    }
    st.layer_rows = rows;
    st.revision += 1;
    Ok(json!({ "rows": st.layer_rows.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

fn set_props(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.setProps";
    let xml_id = s.prefs.identify_objects_by == "xmlId";
    // A ruler guide's row takes visible and locked: its own eye and lock.
    let ids = rows_or_guides_param(s, p, C, true)?;
    if ids.is_empty() {
        return Err(bad(C, "no rows"));
    }
    // An explicit assignment of the stored name makes an automatic name authored.
    // It needs no XML ID conversion, even when the stored name contains spaces.
    let same_automatic_name = str_param(p, "name").is_some_and(|name| {
        s.doc().is_ok_and(|st| {
            ids.iter().all(|id| st.doc.node(*id).is_some_and(|n| n.name.as_deref() == Some(name)))
                && ids.iter().any(|id| st.doc.node(*id).is_some_and(|n| n.extras().auto_layer_name.is_some()))
        })
    });
    let xml_id = xml_id && !same_automatic_name;
    check_options(C, p, xml_id)?;
    if let Some(v) = str_param(p, "name").filter(|v| !v.trim().is_empty()) {
        let name = if xml_id { vectorcraft_doc::xml_id::to_object_name(v) } else { v.to_string() };
        super::buildcmds::check_part_name(&s.doc()?.doc, &ids, &name)?;
    }
    // When every row already has every option given, the document and its undo history stay as
    // they are.
    let d = &s.doc()?.doc;
    if ids.iter().all(|id| d.node(*id).is_some_and(|n| !changes_options(n, p, xml_id))) {
        // Hidden or locked rows' art can't stay selected.
        let flag = |k: &str| p.get(k).and_then(Value::as_bool);
        if flag("visible") == Some(false) || flag("locked") == Some(true) || flag("template") == Some(true) {
            s.select(|d, sel| sel.deselect_uneditable(d))?;
        }
        return ok();
    }
    s.edit("Layer Options", |d, sel| {
        for id in &ids {
            apply_options(d.node_mut(*id).ok_or(EngineError::NoNode(*id))?, p, xml_id);
        }
        sel.deselect_uneditable(d);
        Ok(())
    })?;
    ok()
}

fn collect(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.collectInNew";
    let ids = if p.get("ids").is_some() {
        checked_ids_param(s, p, "ids", C)?
    } else {
        let rows = s.doc()?.highlighted_rows();
        if rows.is_empty() { super::edit::selected_roots(s)? } else { rows }
    };
    let ids = row_roots(&s.doc()?.doc, &ids);
    let Some(top) = ids.last().copied() else { return Err(bad(C, "select rows or objects to collect")) };
    let live_paint = collect_plan(&s.doc()?.doc, &ids, top)?;
    let (lid, wrap_dropped) = with_dropped(|| {
        s.edit("Collect in New Layer", |d, sel| {
            let lid = collect_rows(d, sel, &ids, top, live_paint)?;
            sel.prune(d);
            sel.deselect_uneditable(d);
            Ok(lid)
        })
    })?;
    let st = s.doc_mut()?;
    st.active_layer = Some(lid);
    st.layer_rows = vec![lid];
    let mut reply = json!({ "id": lid.0 });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// Plan [`collect_rows`] for `ids` and `top`, before anything changes. Refuses the clipping path of a
/// clip group or a clipping layer, without which the clip would be released,
/// rows that would leave a clipping path or go into one ([`ClippingPathsAround::keep_shape`]), the
/// sources group of a Shaper Group or a Live Paint group ([`super::shaper::keep_source_groups`],
/// [`LivePaintMove::plan`]), and paths whose opacity masks would hold too many objects
/// ([`super::object::check_moved_masks`]).
fn collect_plan(d: &Document, ids: &[NodeId], top: NodeId) -> Result<LivePaintMove> {
    const C: &str = "layer.collectInNew";
    if ids.iter().any(|id| is_clipping_path(d, *id)) {
        return Err(bad(C, "a clipping path stays in its layer or clip group; release the clipping mask first"));
    }
    // The layer the new layer goes in; none beside a top-level layer.
    let into = ClippingPathsAround::of(d, d.parent_of(top).and_then(|p| d.layer_containing(p)));
    // A ruler guide adds nothing to a clipping region.
    let guide = |id: &NodeId| d.node(*id).is_some_and(Node::is_ruler_guide);
    if !ids.iter().all(|id| guide(id) || into.keep_shape(&ClippingPathsAround::of(d, d.parent_of(*id)))) {
        return Err(bad(C, "this can change the shape of a clipping path; release the clipping mask first"));
    }
    super::shaper::keep_source_groups(d, ids)?;
    super::object::check_moved_masks(d, ids, None)?;
    LivePaintMove::plan(d, ids, d.layer_containing(top), false)
}

/// Move the rows `ids` ([`row_roots`]), of which `top` is the topmost, into a new layer. It goes where
/// `top` is: beside it in its layer, or on top of the layer holding its group. The Live Paint groups
/// and Intertwine groups the rows leave are settled as `layer.move` settles them. Returns its id.
fn collect_rows(d: &mut Document, sel: &mut Selection, ids: &[NodeId], top: NodeId, live_paint: LivePaintMove) -> Result<NodeId> {
    let left = super::intertwine::groups_of(d, ids);
    let beside = d.position(top).is_some_and(|(par, _, _)| par.is_none_or(|p| d.node(p).is_some_and(Node::is_layer)));
    let holder = d.layer_containing(top);
    let placed = Placed::leaving(d, ids, holder);
    let before = Placed::needs_before(&placed, &left).then(|| d.clone());
    let mut layer = make_layer(d, None);
    let lid = layer.id;
    if beside {
        d.wrap(ids, |rows| {
            if let Some(ch) = layer.children_mut() {
                *ch = rows;
            }
            layer
        })?;
        // The new layer goes below the ruler guides that stay, which lie above a layer's art.
        let parent = d.parent_of(lid);
        d.children_mut(parent)?.sort_by_key(|c| c.is_ruler_guide());
    } else {
        d.keep_template_sources(ids, |d| {
            let rows = d.remove_many(ids)?;
            if let Some(ch) = layer.children_mut() {
                *ch = rows;
            }
            d.insert(holder, usize::MAX, layer)
        })?;
    }
    let wraps = super::intertwine::settle_members(d, &placed, &left)?;
    live_paint.finish(d, sel, ids)?;
    wraps.fit(before.as_ref(), d)?;
    Ok(lid)
}

/// Whether the Layers panel offers Collect in New Layer for the rows `ids`: `layer.collectInNew`
/// takes them, and in isolation mode they and the new layer are inside the isolated art, the only
/// art the panel lists.
///
/// The last answer is kept on this thread for its document version, isolation and rows, as the
/// menus ask each frame.
pub fn can_collect_in_new(st: &crate::DocState, ids: &[NodeId]) -> bool {
    COLLECTS.with_borrow_mut(|kept| {
        if let Some((doc, isolation, rows, collects)) = kept.as_ref()
            && doc.as_ptr() == Arc::as_ptr(&st.doc)
            && *isolation == st.isolation
            && rows == ids
        {
            return *collects;
        }
        let collects = find_can_collect(st, ids);
        *kept = Some((Arc::downgrade(&st.doc), st.isolation, ids.to_vec(), collects));
        collects
    })
}

/// [`can_collect_in_new`] for the selected objects, which `layer.collectInNew` takes when no row is
/// highlighted.
pub fn can_collect_selection(st: &crate::DocState) -> bool {
    st.selection.symbol_part.is_none() && st.highlighted_rows().is_empty() && can_collect_in_new(st, &super::edit::selection_roots(st))
}

/// The document version, isolation and rows of the last [`can_collect_in_new`], and its answer. The
/// document is held weakly, so its address is not reused while it is kept, and an edit in place
/// moves it.
type KeptCollects = Option<(std::sync::Weak<Document>, Option<NodeId>, Vec<NodeId>, bool)>;

thread_local! {
    static COLLECTS: std::cell::RefCell<KeptCollects> = const { std::cell::RefCell::new(None) };
}

fn find_can_collect(st: &crate::DocState, ids: &[NodeId]) -> bool {
    let d = &st.doc;
    let roots = row_roots(d, ids);
    let Some(&top) = roots.last() else { return false };
    if d.mask_edit.is_some() {
        return false;
    }
    if let Some(root) = st.isolation.filter(|i| d.node(*i).is_some()) {
        // The layer the new layer goes in; none for a top-level layer's row.
        let place = d.parent_of(top).and_then(|p| d.layer_containing(p));
        let inside = place.and_then(|p| d.ancestry(p)).is_some_and(|a| a.contains(&root));
        if !inside || !roots.iter().all(|id| in_isolation(d, Some(root), *id)) {
            return false;
        }
    }
    let Ok(live_paint) = collect_plan(d, &roots, top) else { return false };
    can_leave(d, &roots, |copy| collect_rows(copy, &mut Selection::default(), &roots, top, live_paint))
}

/// Whether the rows `roots` ([`row_roots`]) can go where `leave` moves them in a document. Layers and
/// plain groups give up any row. For a row inside another kind of object, such as a Repeater, `leave`
/// is tried on a copy of the document. So it is for a row inside a Shaper Group or a Live Paint group
/// that may have nothing left to be made again from ([`draws_without`]). A Shaper Group left with no
/// original shape is removed there too, which can take a Template Repeater's last source. The copy has
/// none of the opacity masks that paths take from a compound path they leave, so none is copied. The
/// caller has checked their size ([`super::object::check_moved_masks`]).
pub(super) fn can_leave<T>(d: &Document, roots: &[NodeId], leave: impl FnOnce(&mut Document) -> Result<T>) -> bool {
    let moved: HashSet<NodeId> = roots.iter().copied().collect();
    let gives_up =
        |id: &NodeId| d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) && draws_without(n, &moved));
    let mut above: HashSet<NodeId> = roots.iter().filter_map(|id| d.ancestry(*id)).flatten().collect();
    above.retain(|id| !moved.contains(id));
    if above.iter().all(gives_up) {
        return true;
    }
    let mut copy = d.clone();
    copy.clear_checked_templates();
    super::object::drop_masks_around(&mut copy, roots);
    vectorcraft_flatten::wraps::on_copy(|| leave(&mut copy)).is_ok()
        && super::shaper::refresh(d, &mut copy).is_ok()
        && copy.recheck_template_sources().is_ok()
}

/// Whether the layer or group `n` surely stays drawable without the rows `moved`. A Shaper Group and
/// a Live Paint group are made again from their original paths, which works when a visible one at
/// least a point wide or high stays. Without one it can fail: for either when shown ones with no size
/// stay, and for a Shaper Group also when only hidden ones do, where a Live Paint group is left with
/// no faces or edges. Others always stay drawable.
fn draws_without(n: &Node, moved: &HashSet<NodeId>) -> bool {
    fn sized(n: &Node, moved: &HashSet<NodeId>) -> bool {
        if !n.visible || n.is_guide() || moved.contains(&n.id) {
            return false;
        }
        match &n.kind {
            // A lone anchor draws nothing, so each subpath with a segment is measured alone.
            // test-lint: allow uncut-outline only paths that are in no clip group are measured
            NodeKind::Path { .. } | NodeKind::Compound { .. } => node_outline(n).is_some_and(|(path, _)| {
                let mut lines = path.subpaths.into_iter().filter(|sp| sp.segment_count() > 0);
                lines.any(|sp| PathData::new(vec![sp]).bounds().is_some_and(|b| b.width().max(b.height()) >= 1.0))
            }),
            NodeKind::Group { children, clip: false } => children.iter().any(|c| sized(c, moved)),
            _ => false,
        }
    }
    let originals = if is_live_paint(n) { sources(n).map(AsRef::as_ref) } else { super::shaper::source_group(n) };
    match originals {
        Some(g) => g.children().into_iter().flatten().any(|c| sized(c, moved)),
        None => n.extras().shaper.is_none(),
    }
}

/// Whether `id` lies inside the isolated group or layer (always, outside isolation mode).
pub(super) fn in_isolation(doc: &Document, isolation: Option<NodeId>, id: NodeId) -> bool {
    isolation.is_none_or(|iso| iso != id && doc.ancestry(id).is_some_and(|a| a.contains(&iso)))
}

/// The selection column: select a row's art.
fn select_art(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.selectAll";
    if let Some(ids) = ids_param(p, "range", C)? {
        let add = switch_or(p, "add", false, C)?;
        let (range, selected) = select_rows_art(s, ids, add, C, "no row in the range is visible, unlocked and inside the isolated art")?;
        return Ok(json!({ "range": range, "selected": selected }));
    }
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let add = switch_or(p, "add", false, C)?;
    let st = s.doc()?;
    let n = st.doc.node(id).ok_or(EngineError::NoNode(id))?;
    // An isolated layer's own row selects the art inside it.
    let isolated_layer = st.isolation == Some(id) && n.is_layer();
    let ids: Vec<NodeId> = if !st.doc.is_editable(id) || !(isolated_layer || in_isolation(&st.doc, st.isolation, id)) {
        vec![]
    } else if n.is_layer() {
        n.layer_art(true)
    } else if n.is_ruler_guide() {
        // A ruler guide row selects the guide through `guide.select`, not as art.
        vec![]
    } else {
        vec![id]
    };
    let all_selected = add && !ids.is_empty() && {
        let selected: HashSet<NodeId> = st.selection.objects.iter().copied().collect();
        ids.iter().all(|i| selected.contains(i))
    };
    let rows = st.layer_rows.clone();
    s.select(|_, sel| {
        if !add {
            sel.set(ids.iter().copied());
        } else if all_selected {
            sel.remove_all(ids.iter().copied());
        } else {
            sel.add_all(ids.iter().copied());
        }
    })?;
    let st = s.doc_mut()?;
    // The selection column leaves the highlighted rows as they are.
    st.layer_rows = rows;
    Ok(json!({ "selected": st.selection.objects.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

/// Select Art of Highlighted Rows: the art of the highlighted rows, as their selection squares
/// select it.
fn select_highlighted(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.selectHighlighted";
    let add = switch_or(p, "add", false, C)?;
    let rows = s.doc()?.highlighted_rows();
    if rows.is_empty() {
        return Err(bad(C, "no row is highlighted"));
    }
    let (rows, selected) = select_rows_art(s, rows, add, C, "no highlighted row is visible, unlocked and inside the isolated art")?;
    Ok(json!({ "rows": rows, "selected": selected }))
}

/// Selects the art of the Layers panel rows `ids` (at most [`MAX_ROWS`]), or adds it to the
/// selection with `add`: each row that is visible, unlocked and inside the isolated art (or is the
/// isolated layer) gives what its selection square selects, a layer's visible, unlocked art (its
/// sublayers' too) or the group or object itself, as [`Selection::target_range`] gathers it for a
/// range of target circles. Nothing is targeted and the highlighted rows stay. Without such a row it
/// is the error `none`. Returns the rows used and the selected objects.
///
/// [`Selection::target_range`]: vectorcraft_doc::Selection::target_range
fn select_rows_art(s: &mut Session, mut ids: Vec<NodeId>, add: bool, c: &str, none: &str) -> Result<(Vec<u64>, Vec<u64>)> {
    ids.truncate(MAX_ROWS);
    let rows = {
        let st = s.doc()?;
        // Measures the locked artboards once for every row, not once per row.
        let editable = st.doc.editable();
        ids.retain(|id| {
            st.doc.node(*id).is_some_and(|n| {
                let isolated_layer = st.isolation == Some(*id) && n.is_layer();
                !n.is_ruler_guide() && editable(*id) && (isolated_layer || in_isolation(&st.doc, st.isolation, *id))
            })
        });
        st.layer_rows.clone()
    };
    if ids.is_empty() {
        return Err(bad(c, none));
    }
    s.select(|d, sel| sel.target_range(d, &ids, add))?;
    let st = s.doc_mut()?;
    // The selection column leaves the highlighted rows as they are.
    st.layer_rows = rows;
    Ok((ids.iter().map(|i| i.0).collect(), st.selection.objects.iter().map(|i| i.0).collect()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Above,
    Below,
    Inside,
}

/// An error when the rows `ids`, which go into `parent`, include the sources group of a Live Paint group
/// or a Shaper Group, which does not leave it but can be copied (`copy`), or when the opacity masks that
/// the paths or their copies take from compound paths ([`super::object::taken_mask_objects`]), with the
/// copies of the masks that other copied rows share ([`super::object::shared_mask_objects`]), would hold
/// too many objects in all.
fn check_rows_leave(d: &Document, ids: &[NodeId], parent: Option<NodeId>, copy: bool) -> Result<()> {
    if !copy {
        super::shaper::keep_source_groups(d, ids)?;
        return super::object::check_moved_masks(d, ids, parent);
    }
    let taken = super::object::taken_mask_objects(d, ids.iter().filter_map(|id| d.parent_of(*id)));
    let own_mask = |id: &&NodeId| !takes_compound_mask(d, **id);
    let shared = super::object::shared_mask_objects(ids.iter().filter(own_mask).filter_map(|id| d.node(*id)));
    super::object::check_mask_objects(taken.saturating_add(shared))
}

/// Whether a copy of row `id` has the opacity mask of the compound path that holds the row, and not the
/// mask of the row itself.
fn takes_compound_mask(d: &Document, id: NodeId) -> bool {
    d.parent_of(id).is_some_and(|from| super::object::is_masked_compound(d, from))
}

/// Row `id` as a copy of it starts: without its own opacity mask when the copy has the mask of the
/// compound path that holds the row.
fn row_to_copy(d: &Document, id: NodeId) -> Result<Node> {
    let mut n = d.node(id).cloned().ok_or(EngineError::NoNode(id))?;
    if takes_compound_mask(d, id) {
        n.extras_mut().mask = None;
    }
    Ok(n)
}

/// Whether a move within `parent` must still settle an Intertwine group with one member.
fn needs_intertwine_settling(d: &Document, parent: Option<NodeId>) -> bool {
    parent.and_then(|p| d.node(p)).is_some_and(|p| vectorcraft_tools::intertwine::is_intertwine(p) && p.children().is_some_and(|c| c.len() == 1))
}

/// Whether moving the rows `ids`, in stacking order, beside `anchor` in `parent` (None: on top of its contents)
/// leaves all of them where they are, as a move of the top object above the layer's ruler guides does.
fn rows_stay_in_place(d: &Document, ids: &[NodeId], parent: Option<NodeId>, anchor: Option<NodeId>, place: Place) -> bool {
    if ids.iter().any(|id| d.parent_of(*id) != parent) || needs_intertwine_settling(d, parent) {
        return false;
    }
    let Some(children) = d.children(parent) else { return false };
    let rows: HashSet<NodeId> = ids.iter().copied().collect();
    let (moving, mut order): (Vec<_>, Vec<_>) = children.iter().partition(|n| rows.contains(&n.id));
    let index = match anchor {
        None => order.len(),
        Some(a) => match order.iter().position(|n| n.id == a) {
            Some(i) => i + usize::from(place == Place::Above),
            None => return false,
        },
    };
    let index = index.max(super::shaper::lowest_index(d, parent)).min(order.len());
    order.splice(index..index, moving);
    order.sort_by_key(|n| n.is_ruler_guide());
    if let Some(src) = parent.and_then(|p| d.node(p)).filter(|p| is_live_paint(p)).and_then(sources) {
        LivePaintMove::keep_sources_first(&mut order, src.id);
    }
    order.iter().map(|n| n.id).eq(children.iter().map(|n| n.id))
}

/// Drag rows in the Layers panel.
fn move_rows(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "layer.move";
    let mut ids = match ids_param(p, "ids", C)? {
        Some(ids) => ids,
        None => vec![object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing ids"))?],
    };
    ids.truncate(MAX_ROWS);
    let target = object_param(p, "target", C)?.ok_or_else(|| bad(C, "missing target"))?;
    let place = match super::recorded_text(p, "place", C)?.unwrap_or("inside") {
        "above" => Place::Above,
        "below" => Place::Below,
        "inside" | "into" => Place::Inside,
        other => return Err(bad(C, format!("place is above, below or inside, not `{other}`"))),
    };
    let copy = switch_or(p, "copy", false, C)?;
    let st = s.doc()?;
    let d = &st.doc;
    d.node(target).ok_or(EngineError::NoNode(target))?;
    let ids = row_roots(d, &ids);
    if ids.is_empty() {
        return Err(bad(C, "no such rows"));
    }
    // Never into itself or a row inside it. A copy may go above or below one of the rows it
    // copies, which a move there would leave where it is (#8237).
    let beside_itself = copy && place != Place::Inside && ids.contains(&target);
    let around = d.ancestry(target).unwrap_or_default();
    if ids.iter().any(|i| around.contains(i) && !(beside_itself && *i == target)) {
        return Err(bad(C, "a row can't go into itself"));
    }
    let nodes: Vec<&Node> = ids.iter().filter_map(|i| d.node(*i)).collect();
    let (parent, anchor) = match place {
        Place::Inside => (Some(target), None),
        _ => match d.parent_of(target) {
            // Objects can't be at the top level: beside a top-level layer means in it.
            None if nodes.iter().any(|n| !n.is_layer()) => (Some(target), None),
            parent => (parent, Some(target)),
        },
    };
    // A copy beside a top-level layer it copies, with objects among the rows, would go inside
    // that layer: into itself.
    if parent.is_some_and(|p| ids.contains(&p)) {
        return Err(bad(C, "a row can't go into itself"));
    }
    if let Some(n) = nodes.iter().find(|n| !accepts(d, parent, n)) {
        let into = parent.and_then(|p| d.node(p)).map_or("the top level", |p| if p.is_layer() { "a layer" } else { p.kind_label() });
        return Err(bad(C, format!("{} can't go into {into}", n.display_name())));
    }
    if let Some(what) = nodes.iter().find_map(|n| super::intertwine::refused_in(d, parent, n)) {
        return Err(bad(C, format!("{what} can't be intertwined")));
    }
    if parent.is_some_and(|p| locked_within(d, p)) {
        return Err(EngineError::Other("the layer or group is locked".into()));
    }
    check_rows_leave(d, &ids, parent, copy)?;
    if !copy && rows_stay_in_place(d, &ids, parent, anchor, place) {
        let reply = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() });
        s.doc_mut()?.layer_rows = ids;
        return Ok(reply);
    }
    // Rows that go into a Live Paint group join its paths, as Live Paint › Merge adds them.
    let live_paint = LivePaintMove::plan(d, &ids, parent, copy)?;
    let label = if live_paint.joins() {
        "Merge Live Paint"
    } else if copy {
        "Duplicate Rows"
    } else {
        "Move Rows"
    };
    // Where each moved row comes from (a copy has a new id, so it comes from nowhere), and the
    // Intertwine groups it leaves.
    let rows = if copy { vec![] } else { Placed::leaving(d, &ids, parent) };
    let left = if copy { vec![] } else { super::intertwine::groups_of(d, &ids) };
    // For each copy, whether its original stays in a live object or compound path that it leaves.
    let mut leaving = super::textwrap::Leaving::new(d, parent);
    let copies: Vec<bool> = if copy { ids.iter().map(|id| leaving.live_from(*id).is_some()).collect() } else { vec![] };
    let before = (Placed::needs_before(&rows, &left) || copies.contains(&true)).then(|| Arc::clone(d));
    let move_rows = |d: &mut Document, sel: &mut Selection| {
        // A copy takes nothing from where it is.
        let taken: &[NodeId] = if copy { &[] } else { &ids };
        let (out, wraps) = d.keep_template_sources(taken, |d| -> Result<_> {
            let nodes = if copy {
                let mut rows = vec![];
                for id in &ids {
                    rows.push(Arc::new(row_to_copy(d, *id)?));
                }
                let mut nodes = vec![];
                let mut outlines = Default::default();
                // A copied layer's ruler guides are copied with it, and a copied connector is attached to
                // the objects copied with it.
                for ((id, mut n), freed) in ids.iter().zip(d.reid_connector_parts(&rows)).zip(&copies) {
                    // A copy outside the live object or compound path the row is in has its text wrap.
                    let from = d.parent_of(*id).filter(|_| *freed);
                    if let Some(wrap) = from.and_then(|from| super::textwrap::wrap_to_take_along_among(d, *id, from, parent, &mut outlines)) {
                        n.extras_mut().wrap = Some(wrap);
                    }
                    // A copy of a path of a compound path has the compound path's look.
                    if let Some(look) = d.parent_of(*id).and_then(|from| super::object::compound_look(d, from)) {
                        super::object::give_compound_look(d, &mut n, &look);
                    }
                    nodes.push(Arc::new(n));
                }
                nodes
            } else {
                d.remove_many(&ids)?
            };
            let count = d.children(parent).map_or(0, Vec::len);
            let index = match anchor {
                None => count,
                Some(a) => {
                    let (_, i, _) = d.position(a).ok_or(EngineError::NoNode(a))?;
                    if place == Place::Above { i + 1 } else { i }
                }
            };
            let out: Vec<NodeId> = nodes.iter().map(|n| n.id).collect();
            let lowest = super::shaper::lowest_index(d, parent);
            let ch = d.children_mut(parent)?;
            let index = index.max(lowest).min(ch.len());
            ch.splice(index..index, nodes);
            // A layer's ruler guides stay above its art, each in the order it now has.
            ch.sort_by_key(|c| c.is_ruler_guide());
            // Copied type whose layout caches `reid` dropped has them again.
            if copy {
                super::typecmd::refresh_bounds_of(d, &out);
            }
            let copies: Vec<Placed> = out.iter().zip(&copies).map(|(id, freed)| Placed::copy(*id, *freed)).collect();
            let wraps = super::intertwine::settle_members(d, if copy { &copies } else { &rows }, &left)?;
            Ok((out, wraps))
        })?;
        let out = live_paint.finish(d, sel, &out)?;
        wraps.fit(before.as_deref(), d)?;
        sel.prune(d);
        sel.deselect_uneditable(d);
        Ok(out)
    };
    let (moved, wrap_dropped) = with_dropped(|| s.edit(label, move_rows))?;
    let st = s.doc_mut()?;
    st.layer_rows = moved.clone();
    let mut reply = json!({ "ids": moved.iter().map(|i| i.0).collect::<Vec<_>>() });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

fn move_node(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "node.move";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    // A null `parent` moves the node to the top level, as the params text says.
    let parent = match p.get("parent") {
        Some(Value::Null) => None,
        _ => object_param(p, "parent", C)?,
    };
    let index = super::recorded_index(p, "index", C)?.unwrap_or(usize::MAX);
    let plan = NodeMove::plan(&s.doc()?.doc, id, parent, index, C)?;
    if stays_in_place(&s.doc()?.doc, id, parent, plan.index)? {
        return Ok(Value::Null);
    }
    let ((), wrap_dropped) = with_dropped(|| s.edit(plan.label(), |d, sel| plan.apply(d, sel)))?;
    let mut reply = Value::Null;
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// Whether moving `id` to `index` of `parent` leaves it where it is, as an index past the top or one
/// that the ruler guides or a container's fixed members push back can.
fn stays_in_place(d: &Document, id: NodeId, parent: Option<NodeId>, index: usize) -> Result<bool> {
    if d.parent_of(id) != parent || needs_intertwine_settling(d, parent) {
        return Ok(false);
    }
    let mut moved = d.clone();
    moved.move_node(id, parent, index)?;
    Ok(moved.position(id) == d.position(id))
}

/// The move of one object to a place in the tree, as `node.move` makes it: planned on the document
/// before the move, which refuses what does not go there, then applied inside an edit.
pub(super) struct NodeMove {
    id: NodeId,
    /// The object with the container it leaves.
    placed: Vec<Placed>,
    parent: Option<NodeId>,
    index: usize,
    /// The compound path the object, a path, goes into.
    into: Option<NodeId>,
    /// The empty compound path the path goes into and the paint it takes.
    paint: Option<(NodeId, vectorcraft_doc::Shared<Appearance>)>,
    /// Whether the compound path the path leaves or goes into is pixel-aligned.
    from_aligned: bool,
    /// The Intertwine group the object leaves.
    left: Vec<NodeId>,
    live_paint: LivePaintMove,
}

impl NodeMove {
    /// Plan moving `id` to `index` among the children of `parent` (`None`: the top level) for
    /// command `cmd`, which the errors name.
    pub(super) fn plan(d: &Document, id: NodeId, parent: Option<NodeId>, index: usize, cmd: &str) -> Result<Self> {
        let n = d.node(id).ok_or(EngineError::NoNode(id))?;
        super::shaper::keep_source_groups(d, &[id])?;
        let index = index.max(super::shaper::lowest_index(d, parent));
        let compound = parent.and_then(|p| d.node(p)).filter(|p| matches!(p.kind, NodeKind::Compound { .. }));
        if let Some(c) = compound {
            if !matches!(n.kind, NodeKind::Path { guide: false, .. }) {
                return Err(bad(cmd, "a compound path holds only paths"));
            }
            if !d.is_editable(c.id) {
                return Err(bad(cmd, "the compound path is hidden or locked"));
            }
        } else if !accepts(d, parent, n) {
            return Err(bad(cmd, "layers go only at the top level or in layers, objects in layers and groups"));
        }
        let from = d.parent_of(id);
        // An empty compound path takes the paint of the first path that goes into it: the path's own,
        // or the paint of the compound path it leaves, which is what painted it.
        let from_compound = from.and_then(|p| d.node(p)).filter(|p| matches!(p.kind, NodeKind::Compound { .. }));
        let shown = from_compound.map_or(&n.appearance, |p| &p.appearance);
        let paint = compound.filter(|c| c.children().is_some_and(Vec::is_empty)).map(|c| (c.id, shown.clone()));
        let into = compound.map(|c| c.id);
        // A compound path that is pixel-aligned already snaps the path it takes, too.
        let from_aligned = from_compound.is_some_and(|c| c.extras().pixel_aligned) || compound.is_some_and(|c| c.extras().pixel_aligned);
        if let Some(what) = super::intertwine::refused_in(d, parent, n) {
            return Err(bad(cmd, format!("{what} can't be intertwined")));
        }
        super::object::check_moved_masks(d, &[id], parent)?;
        let live_paint = LivePaintMove::plan(d, &[id], parent, false)?;
        let left = super::intertwine::groups_of(d, &[id]);
        Ok(Self { id, placed: Placed::leaving(d, &[id], parent), parent, index, into, paint, from_aligned, left, live_paint })
    }

    /// The name of the undo step of a move by itself.
    fn label(&self) -> &'static str {
        if self.live_paint.joins() { "Merge Live Paint" } else { "Reorder" }
    }

    /// Move the object in `d`, the document [`NodeMove::plan`] read, and give it the paint and pixel
    /// alignment it has in its new place. Objects of `sel` that the move left hidden, locked or gone
    /// are deselected.
    pub(super) fn apply(self, d: &mut Document, sel: &mut Selection) -> Result<()> {
        let Self { id, placed, parent, index, into, paint, from_aligned, left, live_paint } = self;
        let before = Placed::needs_before(&placed, &left).then(|| d.clone());
        d.keep_template_sources(&[id], |d| d.move_node(id, parent, index))?;
        if let Some((c, appearance)) = paint
            && let Some(n) = d.node_mut(c)
        {
            n.appearance = appearance;
        }
        // A path in a compound path keeps no paint, live shape or pixel alignment of its own, as
        // Make Compound Path leaves its paths; the compound path becomes pixel-aligned instead when
        // the path was, or when the compound path it leaves was. A compound path that is
        // pixel-aligned snaps the path it takes in.
        if let Some(c) = into {
            let mut aligned = from_aligned;
            if let Some(m) = d.node_mut(id) {
                m.appearance = Appearance::default().into();
                aligned |= std::mem::take(&mut m.extras_mut().pixel_aligned);
                if let NodeKind::Path { live, .. } = &mut m.kind {
                    *live = None;
                }
            }
            if let Some(cn) = d.node_mut(c) {
                aligned |= cn.extras().pixel_aligned;
                if aligned {
                    cn.extras_mut().pixel_aligned = true;
                    super::object::snap_if_aligned(cn);
                }
            }
        }
        let wraps = super::intertwine::settle_members(d, &placed, &left)?;
        live_paint.finish(d, sel, &[id])?;
        wraps.fit(before.as_ref(), d)?;
        sel.prune(d);
        sel.deselect_uneditable(d);
        Ok(())
    }
}

/// The rectangle from `x`, `y`, `width` and `height`, each defaulting to `default`'s. Sides are kept as given.
fn rect_unclamped(p: &Value, default: Rect) -> Rect {
    let x = f64_or(p, "x", default.x0);
    let y = f64_or(p, "y", default.y0);
    let w = f64_or(p, "width", default.width());
    let h = f64_or(p, "height", default.height());
    Rect::new(x, y, x + w, y + h)
}

/// Reads a rectangle and checks each supplied side. An omitted side keeps its current length.
/// With `keeps_own`, an exact match keeps the current length before the 1e-6 pt tolerance at 1 pt applies.
/// A live call rejects other sides below 1 pt. A saved step uses the nearest limit.
fn rect_from(p: &Value, default: Rect, keeps_own: bool, cmd: &str) -> Result<Rect> {
    let r = rect_unclamped(p, default);
    // A side worked out from two edges can be 1 pt less a rounding error.
    let near = |a: f64, b: f64| (a - b).abs() <= 1e-6;
    let side = |key: &str, own: f64| match p.get(key).and_then(Value::as_f64) {
        Some(v) if keeps_own && v == own => Ok(own),
        Some(v) if near(v, 1.0) => Ok(v.max(1.0)),
        Some(v) if !(keeps_own && near(v, own)) => at_least(v, key, 1.0, cmd),
        _ => Ok(own),
    };
    Ok(Rect::new(r.x0, r.y0, r.x0 + side("width", default.width())?, r.y0 + side("height", default.height())?))
}

/// An artboard command's `color` param, its background color: None when absent, `Some(None)` for
/// null (no color), else `Some(Some(color))`.
fn artboard_color(p: &Value, cmd: &str) -> Result<Option<Option<vectorcraft_color::Color>>> {
    match p.get("color") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => color_value(v).map(|c| Some(Some(c))).ok_or_else(|| bad(cmd, format!("bad color {v}"))),
    }
}

/// An artboard command's `guideLabel` param, the color of its own guides: None when absent,
/// `Some(None)` for null (no label), else `Some(Some(label))` for a preset's name exactly as
/// [`LAYER_COLORS`] spells it or `#rrggbb` ([`LayerColor::from_label_text`]). Any other value,
/// such as a preset's index, a name in other letter case or `#rrggbbaa`, is an error.
fn artboard_guide_label(p: &Value, cmd: &str) -> Result<Option<Option<LayerColor>>> {
    match p.get("guideLabel") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => v
            .as_str()
            .and_then(LayerColor::from_label_text)
            .map(|c| Some(Some(c)))
            .ok_or_else(|| bad(cmd, "`guideLabel` is null, a layer color's name or #rrggbb")),
    }
}

/// An artboard command's text param `key`, read by [`text_param`](super::text_param): None when
/// absent, else the string. Any other value, such as null or 5, is an error: "`{key}` must be a
/// string".
fn artboard_str<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<&'a str>> {
    super::text_param(p, key, cmd)
}

/// An artboard command's `side` param: None when absent, else the side it names. Any other
/// value is an error that names the four sides.
pub(crate) fn artboard_side(p: &Value, cmd: &str) -> Result<Option<ArtboardSide>> {
    let bad_side = || bad(cmd, "`side` must be \"left\", \"right\", \"top\" or \"bottom\"");
    match super::given(p, "side") {
        None => Ok(None),
        Some(Value::String(v)) => ArtboardSide::parse(v).map(Some).ok_or_else(bad_side),
        Some(_) => Err(bad_side()),
    }
}

/// An artboard command's `videoRulerPixelAspectRatio` param: None when absent, else a number within
/// [`vectorcraft_doc::VIDEO_PIXEL_ASPECT_RANGE`].
fn video_pixel_aspect(p: &Value, cmd: &str) -> Result<Option<f64>> {
    match p.get("videoRulerPixelAspectRatio") {
        None => Ok(None),
        Some(v) => v
            .as_f64()
            .filter(|r| vectorcraft_doc::VIDEO_PIXEL_ASPECT_RANGE.contains(r))
            .map(Some)
            .ok_or_else(|| bad(cmd, "videoRulerPixelAspectRatio must be a number from 0.1 to 10")),
    }
}

pub(crate) fn artboard_new(s: &mut Session, p: &Value) -> Result<Value> {
    let d0 = &s.doc()?.doc;
    let def = d0.default_new_artboard_rect();
    let color = artboard_color(p, "artboard.new")?.flatten();
    let guide_label = artboard_guide_label(p, "artboard.new")?.flatten();
    check_switches(p, &["showCenterMark", "showCrossHairs", "showVideoSafeAreas"], "artboard.new")?;
    check_numbers(p, &["x", "y", "width", "height"], "artboard.new")?;
    if ["width", "height"].iter().filter_map(|k| p.get(*k).and_then(Value::as_f64)).any(|side| !super::newdoc::side_in_range(side)) {
        return Err(super::newdoc::side_error("artboard.new", d0.units));
    }
    let r = match artboard_side(p, "artboard.new")? {
        Some(side) => {
            if ["x", "y", "width", "height"].iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null())) {
                return Err(bad("artboard.new", "`side` places the artboard: leave out x, y, width and height"));
            }
            let beside = match super::given(p, "beside") {
                None => d0.artboards.len().saturating_sub(1),
                Some(_) => super::appearance::index_param(p, "beside", "artboard.new")?,
            };
            let src = d0.artboards.get(beside).map(|a| a.rect).ok_or_else(|| EngineError::Other("no such artboard".into()))?;
            src + side.offset(src)
        }
        None if super::given(p, "beside").is_some() => return Err(bad("artboard.new", "`beside` needs `side`")),
        None => rect_unclamped(p, def),
    };
    // A size taken from another artboard (`side`, or width or height left out) keeps to the limit too.
    if !super::newdoc::side_in_range(r.width()) || !super::newdoc::side_in_range(r.height()) {
        return Err(super::newdoc::side_error("artboard.new", d0.units));
    }
    let given = artboard_str(p, "name", "artboard.new")?.map(str::trim).filter(|n| !n.is_empty());
    let (show_center_mark, show_cross_hairs) = (bool_or(p, "showCenterMark", false), bool_or(p, "showCrossHairs", false));
    let show_video_safe_areas = bool_or(p, "showVideoSafeAreas", false);
    let video_ruler_pixel_aspect_ratio = video_pixel_aspect(p, "artboard.new")?.unwrap_or(1.0);
    let idx = s.edit("New Artboard", |d, _| {
        let id = d.next_artboard_id();
        let name = given.map_or_else(|| format!("Artboard {}", d.artboards.len() + 1), str::to_string);
        d.artboards.push(Artboard {
            id,
            name,
            rect: r,
            locked: false,
            show_center_mark,
            show_cross_hairs,
            show_video_safe_areas,
            video_ruler_pixel_aspect_ratio,
            color,
            guide_label,
        });
        Ok(d.artboards.len() - 1)
    })?;
    Ok(json!({ "index": idx }))
}

fn artboard_delete(s: &mut Session, p: &Value) -> Result<Value> {
    let indices = super::panelcmds::artboard_indices(&s.doc()?.doc, p, "artboard.delete")?;
    refuse_guarded(s, &indices)?;
    super::panelcmds::refuse_locked(&s.doc()?.doc, &indices)?;
    s.edit("Delete Artboard", |d, sel| remove_artboards(d, sel, &indices))?;
    ok()
}

/// The session's artboard deletion guard's message when deleting artboards `indices` of the
/// active document would delete the artboard it protects.
pub(crate) fn refuse_guarded(s: &Session, indices: &[usize]) -> Result<()> {
    let Some(guard) = &s.artboard_deletion_guard else { return Ok(()) };
    let state = s.doc()?;
    if (state.uid, state.reverts) == guard.document
        && indices.iter().any(|&index| state.doc.artboards.get(index).is_some_and(|a| a.id == guard.artboard))
    {
        return Err(EngineError::Other(guard.message.clone()));
    }
    Ok(())
}

/// Delete artboards `indices` (sorted, each once) of `d` with their guides; at least one must be
/// left. The other artboards keep their order, no later artboard takes a deleted one's id, and
/// `sel` forgets the deleted guides. One walk over the artboards and one over the ruler guides,
/// however many go. Delete Artboard, Delete Empty Artboards, Cut Artboard and Artwork Cleanup's
/// Empty Artboards.
pub(crate) fn remove_artboards(d: &mut Document, sel: &mut vectorcraft_doc::Selection, indices: &[usize]) -> Result<()> {
    if indices.iter().any(|i| *i >= d.artboards.len()) {
        return Err(EngineError::Other("no such artboard".into()));
    }
    if indices.len() >= d.artboards.len() {
        return Err(EngineError::Other("a document needs at least one artboard".into()));
    }
    if indices.is_empty() {
        return Ok(());
    }
    let mut gone: HashSet<u32> = HashSet::with_capacity(indices.len());
    let mut i = 0;
    d.artboards.retain(|a| {
        let keep = indices.binary_search(&i).is_err();
        i += 1;
        if !keep {
            gone.insert(a.id);
        }
        keep
    });
    count_artboard_pass();
    for &id in &gone {
        d.retire_artboard_id(id);
    }
    super::addons::release_screen_marks(d, &gone);
    d.retain_guides(sel, |g| !g.artboard.is_some_and(|a| gone.contains(&a)));
    count_artboard_pass();
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Tests: how many walks [`remove_artboards`] made over the artboards and the ruler guides on
    /// this thread.
    pub(crate) static ARTBOARD_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Tests: count one walk over the artboards or the ruler guides.
fn count_artboard_pass() {
    #[cfg(test)]
    ARTBOARD_PASSES.set(ARTBOARD_PASSES.get() + 1);
}

/// The artboards Delete Empty Artboards deletes: those with no artwork
/// ([`Document::artboard_has_art`]) that aren't locked, but artboard 1 when every artboard is one
/// of them (a document keeps one, as Delete Artboards keeps artboard 1).
pub(crate) fn empty_artboards(d: &Document) -> Vec<usize> {
    let symbols = d.symbol_boxes();
    let mut empty: Vec<usize> = vectorcraft_render::with_path_brush_hits(&symbols, |brush| {
        d.artboards.iter().enumerate().filter(|(_, a)| !a.locked && !d.artboard_has_art_with(&symbols, a.rect, brush)).map(|(i, _)| i).collect()
    });
    if empty.len() == d.artboards.len() {
        empty.retain(|&i| i != 0);
    }
    empty
}

/// Is [`empty_artboards`] of `d` not empty? A document with one artboard keeps it, so there is
/// nothing to delete; with two or more, any unlocked artboard without art settles it (when every
/// artboard is empty, all but artboard 1 go). [`Document::any_artboard_without_art`] finds an
/// artboard away from every path without measuring along the paths.
fn any_empty_artboards(d: &Document) -> bool {
    let boards = d.artboards.iter().filter(|a| !a.locked).map(|a| a.rect);
    d.artboards.len() > 1 && {
        let symbols = d.symbol_boxes();
        vectorcraft_render::with_path_brush_hits(&symbols, |brush| d.any_artboard_without_art_with(&symbols, boards, brush))
    }
}

fn has_empty_artboards(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if st.any_empty_artboards(any_empty_artboards) { Ok(()) } else { Err("no empty artboards to delete".into()) }
}

fn artboard_delete_empty(s: &mut Session, _: &Value) -> Result<Value> {
    let indices = empty_artboards(&s.doc()?.doc);
    if indices.is_empty() {
        return Err(EngineError::Other("no empty artboards to delete".into()));
    }
    refuse_guarded(s, &indices)?;
    s.edit("Delete Empty Artboards", |d, sel| remove_artboards(d, sel, &indices))?;
    Ok(json!({ "deleted": indices }))
}

/// One artboard's part of `artboard.setProps`: its index, new rectangle, name, color, lock,
/// display marks (Show Center Mark, Show Cross Hairs, Show Video Safe Areas) and Video Ruler Pixel
/// Aspect Ratio, how far it moved, whether it was resized, the map its art and guides take when
/// they go with it (`fit` when it scales them), and that art.
struct ArtboardEdit<'a> {
    index: usize,
    now: Rect,
    name: Option<&'a str>,
    color: Option<Option<vectorcraft_color::Color>>,
    guide_label: Option<Option<LayerColor>>,
    lock: Option<bool>,
    center_mark: Option<bool>,
    cross_hairs: Option<bool>,
    safe_areas: Option<bool>,
    pixel_aspect: Option<f64>,
    delta: craft_geom::Vec2,
    resized: bool,
    fit: Option<Affine>,
    transform: Option<Affine>,
    art: Vec<NodeId>,
}

impl ArtboardEdit<'_> {
    /// Does the edit change artboard `a` (the one at its index) or the art and guides on it?
    fn changes(&self, a: &Artboard) -> bool {
        let name = self.name.map(|n| if n.is_empty() { format!("Artboard {}", self.index + 1) } else { n.to_string() });
        self.now != a.rect
            || self.transform.is_some()
            || name.is_some_and(|n| n != a.name)
            || self.color.is_some_and(|c| c != a.color)
            || self.guide_label.is_some_and(|c| c != a.guide_label)
            || self.lock.is_some_and(|l| l != a.locked)
            || self.center_mark.is_some_and(|m| m != a.show_center_mark)
            || self.cross_hairs.is_some_and(|c| c != a.show_cross_hairs)
            || self.safe_areas.is_some_and(|v| v != a.show_video_safe_areas)
            || self.pixel_aspect.is_some_and(|r| r != a.video_ruler_pixel_aspect_ratio)
    }
}

/// Whether `q`, one artboard's part of `artboard.setProps`, gives that artboard a side below 1 pt that it has already.
fn gives_own_short_side(s: &Session, q: &Value) -> bool {
    let Ok(d) = s.doc().map(|st| &st.doc) else { return false };
    let Ok(index) = super::panelcmds::artboard_index(d, q, "artboard.setProps") else { return false };
    let own = |r: Rect| [("width", r.width()), ("height", r.height())];
    let gives = |(key, own): (&str, f64)| own < 1.0 && q.get(key).and_then(Value::as_f64).is_some_and(|v| (v - own).abs() <= 1e-6);
    d.artboards.get(index).is_some_and(|a| own(a.rect).into_iter().any(gives))
}

fn artboard_set(s: &mut Session, p: &Value) -> Result<Value> {
    // One artboard (`index` and its fields), or several (`artboards`, each with its own fields).
    let entries: Vec<&Value> = match p.get("artboards") {
        Some(list) => {
            list.as_array().filter(|l| !l.is_empty()).ok_or_else(|| bad("artboard.setProps", "artboards must be a non-empty list"))?.iter().collect()
        }
        None => vec![p],
    };
    check_switches(p, &["moveArt", "scaleArt", "strokes", "symbolArtStrokes", "corners", "patterns", "lockedAndHidden"], "artboard.setProps")?;
    for q in &entries {
        check_switches(q, &["locked", "showCenterMark", "showCrossHairs", "showVideoSafeAreas"], "artboard.setProps")?;
        check_numbers(q, &["x", "y", "width", "height"], "artboard.setProps")?;
    }
    // Scale Artwork with Artboard: resized, an artboard takes the art on it (as Move Artwork with
    // Artboard gathers it) and its guides from the old rectangle onto the new one.
    let scale_art = bool_or(p, "scaleArt", false);
    // Locked and hidden art too?
    let all = bool_or(p, "lockedAndHidden", s.prefs.move_locked_with_artboard);
    let keeps_own = super::keeps_own_size(p, "artboard.setProps")?;
    if keeps_own && entries.iter().any(|q| gives_own_short_side(s, q)) {
        s.note_journal(super::KEEP_OWN_SIZE, json!(true));
    }
    let d = &s.doc()?.doc;
    // Each artboard's art is the art on it before any of them changes; an object on several of
    // them goes with the first one listed that moves or scales its art.
    let mut taken = HashSet::new();
    let mut edits: Vec<ArtboardEdit> = Vec::with_capacity(entries.len());
    for q in entries {
        let index = super::panelcmds::artboard_index(d, q, "artboard.setProps")?;
        if edits.iter().any(|e| e.index == index) {
            return Err(bad("artboard.setProps", "an artboard is listed twice"));
        }
        let was = d.artboards.get(index).map(|a| a.rect).ok_or_else(|| EngineError::Other("no such artboard".into()))?;
        // The background color: a color sets it, null clears it, absent leaves it as it is.
        let color = artboard_color(q, "artboard.setProps")?;
        // The guide label likewise; a locked artboard's can change, as its name can.
        let guide_label = artboard_guide_label(q, "artboard.setProps")?;
        let now = rect_from(q, was, keeps_own, "artboard.setProps")?;
        let lock = q.get("locked").and_then(Value::as_bool);
        let (center_mark, cross_hairs) = (q.get("showCenterMark").and_then(Value::as_bool), q.get("showCrossHairs").and_then(Value::as_bool));
        let (safe_areas, pixel_aspect) = (q.get("showVideoSafeAreas").and_then(Value::as_bool), video_pixel_aspect(q, "artboard.setProps")?);
        // A locked artboard keeps its rectangle unless this unlocks it; its name can change.
        let reshaped = [now.x0 - was.x0, now.y0 - was.y0, now.x1 - was.x1, now.y1 - was.y1].iter().any(|d| d.abs() > 1e-6);
        if reshaped && lock != Some(false) {
            super::panelcmds::refuse_locked(d, &[index])?;
        }
        // Values within 1e-6 pt of a locked artboard's (as Artboard Options passes them) leave its
        // rectangle exactly as it is.
        let held = lock != Some(false) && d.artboards.get(index).is_some_and(|a| a.locked);
        let now = if held { was } else { now };
        let resized = (now.width() - was.width()).abs() > 1e-6 || (now.height() - was.height()).abs() > 1e-6;
        let fit = if scale_art && resized { rect_map(was, now) } else { None };
        // Position fields honor Move Artwork independently of Scale Artwork. A resize still
        // leaves the art alone unless scaling was requested. Fit-to-art callers keep the default.
        let delta = now.origin() - was.origin();
        let moving = !resized && bool_or(p, "moveArt", false) && delta != craft_geom::Vec2::ZERO;
        let transform = fit.or_else(|| moving.then(|| Affine::translate(delta)));
        edits.push(ArtboardEdit {
            index,
            now,
            name: artboard_str(q, "name", "artboard.setProps")?.map(str::trim),
            color,
            guide_label,
            lock,
            center_mark,
            cross_hairs,
            safe_areas,
            pixel_aspect,
            delta,
            resized,
            fit,
            transform,
            art: vec![],
        });
    }
    // The artboards that move take their own screen print marks groups wherever they lie, and not
    // another artboard's lying on them, as Move Artboard does. An artboard that scales in the same
    // call leaves a moving artboard's marks lying on it to their own artboard.
    // One pass for all of them, in the order listed.
    let movers: Vec<usize> = edits.iter().filter(|e| e.transform.is_some() && e.fit.is_none()).map(|e| e.index).collect();
    let mut found = super::panelcmds::artboards_art(s, &movers, true, all, true)?.into_iter();
    let moved: Vec<Option<Vec<NodeId>>> =
        edits.iter().map(|e| (e.transform.is_some() && e.fit.is_none()).then(|| found.next().map(|(_, a)| a).unwrap_or_default())).collect();
    // Every group that belongs to a moving artboard, taken by it or left where it is; a group whose
    // artboard was deleted is ordinary art.
    let boards: HashSet<u32> = movers.iter().filter_map(|i| d.artboards.get(*i).map(|a| a.id)).collect();
    let reserved: HashSet<NodeId> = super::addons::screen_marks_owners(d).into_iter().filter(|(_, o)| boards.contains(o)).map(|(id, _)| id).collect();
    for (e, own) in edits.iter_mut().zip(moved) {
        let art = match own {
            Some(art) => art,
            None if e.fit.is_some() => d.art_moving_with(e.index, all).into_iter().filter(|id| !reserved.contains(id)).collect(),
            None => vec![],
        };
        e.art = art.into_iter().filter(|id| taken.insert(*id)).collect();
    }
    // Nothing to change: no undo step.
    if !edits.iter().any(|e| d.artboards.get(e.index).is_none_or(|a| e.changes(a))) {
        return if scale_art { Ok(json!({ "scaled": [] })) } else { ok() };
    }
    let rects: Vec<(usize, Rect)> = edits.iter().map(|e| (e.index, e.now)).collect();
    super::panelcmds::refuse_off_drawing_area(d, &rects, "artboard.setProps")?;
    // Noted in the journal when art goes along, so a replay transforms the same objects whatever
    // the preference is then.
    if edits.iter().any(|e| e.transform.is_some()) {
        s.note_journal("lockedAndHidden", json!(all));
    }
    let scaling =
        if edits.iter().any(|e| e.fit.is_some_and(|xf| Scaling::factor(xf).is_some())) { super::object::scaling(s, p) } else { Scaling::default() };
    let art: Vec<NodeId> = edits.iter().flat_map(|e| e.art.iter().copied()).collect();
    let patterns = super::object::transform_patterns(s, p, &art)?;
    let art_scaling = |fit: Option<Affine>| {
        let mut sc = if fit.is_some_and(|xf| Scaling::factor(xf).is_some()) { scaling } else { Scaling::default() };
        sc.patterns = patterns;
        sc
    };
    let transform_mesh = |doc: &Document, id| {
        let ancestors = doc.ancestry(id)?;
        let e = edits.iter().find(|e| e.art.iter().any(|id| ancestors.contains(id)))?;
        Some((e.transform?, art_scaling(e.fit)))
    };
    s.edit_with_mesh_effect("Artboard Options", super::globaledit::MeshEffect::Transform(&transform_mesh), |d, _| {
        let mut masks = vectorcraft_doc::TransformedMasks::default();
        for e in &edits {
            let a = d.artboards.get_mut(e.index).ok_or_else(|| EngineError::Other("no such artboard".into()))?;
            a.rect = e.now;
            if let Some(n) = e.name {
                // A blank name gives the artboard its default name, Artboard N for the Nth artboard.
                a.name = if n.is_empty() { format!("Artboard {}", e.index + 1) } else { n.to_string() };
            }
            if let Some(c) = e.color {
                a.color = c;
            }
            if let Some(c) = e.guide_label {
                a.guide_label = c;
            }
            if let Some(l) = e.lock {
                a.locked = l;
            }
            if let Some(m) = e.center_mark {
                a.show_center_mark = m;
            }
            if let Some(c) = e.cross_hairs {
                a.show_cross_hairs = c;
            }
            if let Some(v) = e.safe_areas {
                a.show_video_safe_areas = v;
            }
            if let Some(r) = e.pixel_aspect {
                a.video_ruler_pixel_aspect_ratio = r;
            }
            let id = a.id;
            if let Some(xf) = e.transform {
                let sc = art_scaling(e.fit);
                d.map_artboard_guides(id, xf);
                for id in &e.art {
                    if let Some(n) = d.node_mut(*id) {
                        n.transform_with(xf, sc, &mut masks);
                        super::object::keep_pixel_aligned_with(n, sc, &mut masks);
                    }
                }
            } else if !e.resized {
                // Moved (not resized), it takes its guides along.
                d.move_artboard_guides(id, e.delta);
            }
        }
        Ok(())
    })?;
    if !scale_art {
        return ok();
    }
    let scaled: Vec<_> = edits.iter().filter(|e| e.fit.is_some()).flat_map(|e| e.art.iter().map(|i| i.0)).collect();
    Ok(json!({ "scaled": scaled }))
}

/// The map taking artboard rectangle `from` onto `to`, each side scaled by its own ratio. None
/// when `from` has no area or the map isn't finite (a size out of range).
fn rect_map(from: Rect, to: Rect) -> Option<Affine> {
    if from.width() <= 1e-9 || from.height() <= 1e-9 {
        return None;
    }
    let (sx, sy) = (to.width() / from.width(), to.height() / from.height());
    let xf = Affine::translate(to.origin().to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-from.origin().to_vec2());
    xf.is_finite().then_some(xf)
}

/// Each artboard of `index` or `indices` (default: the first) fits the art on it that exports
/// draw ([`vectorcraft_render::encode::art_bounds_on`]), with the brush art of brushed strokes:
/// hidden objects and layers, guides and template layers don't count, nor do template sublayers in
/// the Pathfinder effect of the layer that holds them or in the effects of a clipping one. An
/// artboard with no art on it, or a locked one, stays as it is, and the command fails when every one
/// it names is locked or none has art. The fits are one undo step named Artboard Options. The reply has a
/// warning when the art is measured with clipping paths open
/// ([`vectorcraft_render::encode::opened_for_size`]).
fn artboard_fit_art(s: &mut Session, p: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let indices =
        if p.get("index").is_none() && p.get("indices").is_none() { vec![0] } else { super::panelcmds::artboard_indices(d, p, "artboard.fitToArt")? };
    let unlocked: Vec<usize> = indices.iter().copied().filter(|i| d.artboards.get(*i).is_some_and(|a| !a.locked)).collect();
    if unlocked.is_empty() {
        super::panelcmds::refuse_locked(d, &indices)?;
    }
    let mut fits = vec![];
    // One renderer measures every artboard: each 3D solid is built once.
    let mut renderer = vectorcraft_render::Renderer::new();
    let without_templates = d.without_template_sublayers();
    let shown = without_templates.with_open_fills_hidden();
    let open = || vectorcraft_render::encode::opened_for_size(&shown, &shown.layers, &|_| false);
    let (opened, warning) = super::rasterfx::with_opened_clip_warning(open);
    let done = warning.map_or(Value::Null, |warning| json!({ "warning": warning }));
    let art: &Document = opened.as_ref().unwrap_or(&*shown);
    for i in unlocked {
        let was = art.artboards.get(i).map(|a| a.rect).ok_or_else(|| EngineError::Other("no such artboard".into()))?;
        if let Some(b) = renderer.art_bounds_on(art, was) {
            // At least 1 pt a side, as `rect_from` makes Artboard Options' sizes.
            fits.push((i, was, Rect::new(b.x0, b.y0, b.x0 + b.width().max(1.0), b.y0 + b.height().max(1.0))));
        }
    }
    drop(shown);
    drop(without_templates);
    if fits.is_empty() {
        return Err(EngineError::Other("no artwork".into()));
    }
    // An artboard that already fits its art changes nothing, and no undo step is recorded for it.
    fits.retain(|(_, was, now)| [now.x0 - was.x0, now.y0 - was.y0, now.x1 - was.x1, now.y1 - was.y1].iter().any(|d| d.abs() > 1e-6));
    if fits.is_empty() {
        return Ok(done);
    }
    let rects: Vec<(usize, Rect)> = fits.iter().map(|(i, _, now)| (*i, *now)).collect();
    super::panelcmds::refuse_off_drawing_area(d, &rects, "artboard.fitToArt")?;
    s.edit("Artboard Options", |d, _| {
        for &(i, was, now) in &fits {
            let a = d.artboards.get_mut(i).ok_or_else(|| EngineError::Other("no such artboard".into()))?;
            a.rect = now;
            let id = a.id;
            // Moved and not resized, it takes its guides along, as in Artboard Options.
            if (now.width() - was.width()).abs() <= 1e-6 && (now.height() - was.height()).abs() <= 1e-6 {
                d.move_artboard_guides(id, now.origin() - was.origin());
            }
        }
        Ok(())
    })?;
    Ok(done)
}

/// Artboard `index` (default: the first) fits the selected art ([`crate::DocState::selected_art_bounds`]). It is at
/// least 1 pt wide and high, around a straight line too.
fn artboard_fit_sel(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let i = if p.get("index").is_none() { 0 } else { super::panelcmds::artboard_index(&st.doc, p, "artboard.fitToSelection")? };
    let b = st.selected_art_bounds().ok_or_else(|| EngineError::Other("no selection bounds".into()))?;
    let (w, h) = (b.width().max(1.0), b.height().max(1.0));
    s.execute("artboard.setProps", &json!({"index": i, "x": b.x0, "y": b.y0, "width": w, "height": h}))
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{
        Appearance, AppearanceItem, CharStyle, LineCap, LineJoin, LinkInfo, PlacedDocument, StrokeAlign, StrokeLayer, Symbol, SymbolBoxes, TextObject,
    };

    use super::*;

    /// Does art lie on `rect`, measuring every object's visual bounds: the rule of
    /// [`Document::artboard_has_art`] with no quick box in front of it.
    fn measured_has_art(d: &Document, rect: Rect) -> bool {
        let rect = rect.inflate(1e-6, 1e-6);
        fn meets(b: Option<Rect>, r: Rect) -> bool {
            b.is_some_and(|b| b.x0 <= r.x1 && r.x0 <= b.x1 && b.y0 <= r.y1 && r.y0 <= b.y1)
        }
        fn has(c: &Node, s: &SymbolBoxes, rect: Rect) -> bool {
            match &c.kind {
                NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                    let Some((clip, mut rest)) = vectorcraft_doc::split_clipping_path(children) else { return false };
                    let paint = clip.clip_paint();
                    if (paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some()) && meets(clip.visual_bounds_with(s), rect) {
                        return true;
                    }
                    let Some(b) = clip.clip_box(Some(s)).filter(|b| meets(Some(*b), rect)) else { return false };
                    let inside = b.intersect(rect);
                    rest.any(|m| has(m, s, inside))
                }
                NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => children.iter().any(|m| has(m, s, rect)),
                NodeKind::Path { guide: true, .. } => false,
                _ => meets(c.visual_bounds_with(s), rect),
            }
        }
        let symbols = d.symbol_boxes();
        d.layers.iter().any(|l| has(l, &symbols, rect))
    }

    /// Would Delete Empty Artboards delete something, by [`measured_has_art`] of each artboard:
    /// the unlocked artboards without art, less artboard 1 when that is every artboard.
    fn measured_any_empty(d: &Document) -> bool {
        let mut empty: Vec<usize> =
            d.artboards.iter().enumerate().filter(|(_, a)| !a.locked && !measured_has_art(d, a.rect)).map(|(i, _)| i).collect();
        if empty.len() == d.artboards.len() {
            empty.retain(|&i| i != 0);
        }
        !empty.is_empty()
    }

    fn wide_brush(d: &mut Document) -> StrokeLayer {
        let mut brushes = vectorcraft_brush::library(d);
        let Some(vectorcraft_brush::BrushKind::Calligraphic(nib)) = brushes.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
            panic!("the default round brush is calligraphic");
        };
        nib.size = 100.0;
        vectorcraft_brush::store(d, &brushes);
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        stroke.brush = Some("3 pt. Round".into());
        stroke
    }

    #[test]
    fn delete_empty_artboards_keeps_only_the_boards_reached_by_a_containers_own_brush() {
        for (layer, template, blurred) in [(false, false, false), (true, false, false), (true, true, false), (false, false, true)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
            let reached_x = if blurred { 105 } else { 90 };
            s.execute("artboard.new", &json!({"x": reached_x, "y": 10, "width": 5, "height": 10})).unwrap();
            // The blur narrows the gap between the members' brush art from 67..103 to 79..91.
            s.execute("artboard.new", &json!({"x": 90, "y": 80, "width": 5, "height": 10})).unwrap();
            s.edit("Container with two brushed members", |d, _| {
                let members = [15.0, 155.0].map(|y| {
                    let path = craft_geom::shapes::line((50.0, y - 2.0).into(), (50.0, y + 2.0).into());
                    Arc::new(Node::path(d.alloc_id(), path, Appearance::default_art()))
                });
                let owner = d.alloc_id();
                let mut n = if layer {
                    let mut n = Node::layer(owner, "Brush owner", LayerColor::Preset(0));
                    n.children_mut().unwrap().extend(members);
                    if let NodeKind::Layer { template: flag, .. } = &mut n.kind {
                        *flag = template;
                    }
                    n
                } else {
                    Node::group(owner, members.to_vec())
                };
                n.appearance.items.push(AppearanceItem::Stroke(wide_brush(d)));
                if blurred {
                    n.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 8}), visible: true });
                }
                let parent = d.layers[0].id;
                d.insert(Some(parent), 0, n)?;
                Ok(())
            })
            .unwrap();
            assert!(has_empty_artboards(&s).is_ok());
            let result = s.execute("artboard.deleteEmpty", &json!({})).unwrap();
            assert_eq!(result["deleted"], json!([2]), "layer={layer}, template={template}, blurred={blurred}");
            assert!(has_empty_artboards(&s).is_err());
        }
    }

    #[test]
    fn delete_empty_artboards_keeps_boards_reached_by_type_symbols_and_placed_brushes() {
        for owner in ["type", "symbol", "placed"] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
            s.execute("artboard.new", &json!({"x": 80, "y": 32, "width": 5, "height": 6})).unwrap();
            s.edit("Artwork with a wide brush", |d, _| {
                let id = d.alloc_id();
                let mut source = Document::new(65.0, 65.0);
                let brush = wide_brush(if owner == "placed" { &mut source } else { d });
                let line = || {
                    let path = craft_geom::shapes::line((50.0, 30.0).into(), (50.0, 40.0).into());
                    let appearance = Appearance { items: vec![AppearanceItem::Stroke(brush.clone())], ..Appearance::default() };
                    Node::path(NodeId(11), path, appearance)
                };
                let n = match owner {
                    "type" => {
                        let style = CharStyle { size: 20.0, ..Default::default() };
                        let t = TextObject::point((45.0, 40.0).into(), "H", style);
                        let mut n = Node::new(id, NodeKind::Text(Box::new(t)));
                        n.appearance.items.push(AppearanceItem::Stroke(brush));
                        n
                    }
                    "symbol" => {
                        d.symbols.push(Symbol { name: "Brushed line".into(), dynamic: false, art: Arc::new(line()) });
                        Node::new(id, NodeKind::SymbolInstance { symbol: "Brushed line".into(), xf: Affine::IDENTITY })
                    }
                    _ => {
                        let p = PlacedDocument {
                            link: LinkInfo::new("brush-art.vectorcraft"),
                            key: "empty-artboards-placed-brush".into(),
                            bounding: false,
                            page_box: Default::default(),
                            width: 65.0,
                            height: 65.0,
                            xf: Affine::IDENTITY,
                            placement: Default::default(),
                        };
                        d.keep_placed_read(&p, Arc::new(b"brush artwork".to_vec()), (source, line(), Rect::new(0.0, 0.0, 65.0, 65.0)));
                        Node::new(id, NodeKind::PlacedDocument(Box::new(p)))
                    }
                };
                let parent = d.layers[0].id;
                d.insert(Some(parent), 0, n)?;
                Ok(())
            })
            .unwrap();
            assert!(has_empty_artboards(&s).is_err(), "{owner}");
            assert!(empty_artboards(&s.doc().unwrap().doc).is_empty(), "{owner}");
        }
    }

    #[test]
    fn delete_empty_artboards_keeps_a_board_reached_only_by_the_live_effects_in_brush_art() {
        for (offset, reached) in [(60.0, true), (1.0, false)] {
            for owner in ["path", "group", "symbol"] {
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
                s.execute("artboard.new", &json!({"x": 300, "y": 90, "width": 10, "height": 10})).unwrap();
                s.edit("Artwork with an offset brush", |d, _| {
                    let mut art = Node::path(
                        NodeId(12),
                        craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
                        Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0),
                    );
                    art.appearance.effects =
                        vec![vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": offset}), visible: true }];
                    let kind = vectorcraft_brush::BrushKind::Scatter(vectorcraft_brush::Scatter { art, ..Default::default() });
                    vectorcraft_brush::store(d, &[vectorcraft_brush::Brush { name: "Offset".into(), kind }]);
                    let mut stroke = StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
                    stroke.brush = Some("Offset".into());
                    let path = craft_geom::shapes::line((250.0, 80.0).into(), (250.0, 110.0).into());
                    let line = Node::path(d.alloc_id(), path, Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() });
                    let n = match owner {
                        "path" => line,
                        "group" => Node::group(d.alloc_id(), vec![Arc::new(line)]),
                        _ => {
                            d.symbols.push(Symbol { name: "Brushed line".into(), dynamic: false, art: Arc::new(line) });
                            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Brushed line".into(), xf: Affine::IDENTITY })
                        }
                    };
                    let parent = d.layers[0].id;
                    d.insert(Some(parent), 0, n)?;
                    Ok(())
                })
                .unwrap();
                let kept = !empty_artboards(&s.doc().unwrap().doc).contains(&1);
                assert_eq!(kept, reached, "{owner}, {offset} pt");
            }
        }
    }

    /// On documents made from a fixed seed (one to five artboards placed anywhere, overlapping
    /// some of the time, some locked; rectangles, long curved paths and symbol instances, some
    /// with wide strokes reaching past their shape, some grouped or clipped), the menu's check
    /// [`any_empty_artboards`] gives the same answer as `!empty_artboards(d).is_empty()` and as
    /// measuring every object against every artboard, and both answers come up.
    #[test]
    fn the_empty_artboard_check_matches_measuring_every_artboard() {
        let mut seed: u64 = 0x0a2d_5eed_e4b7;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let (mut enabled, mut disabled_with_art) = (0, 0);
        for _ in 0..120 {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
            for _ in 0..next(5) {
                let (x, y) = (next(1400) as f64 - 100.0, next(800) as f64 - 100.0);
                s.execute("artboard.new", &json!({"x": x, "y": y, "width": 20 + next(300), "height": 20 + next(200)})).unwrap();
            }
            let artboards = s.doc().unwrap().doc.artboards.len();
            for i in 0..artboards {
                if next(5) == 0 {
                    s.execute("artboard.setProps", &json!({"index": i, "locked": true})).unwrap();
                }
            }
            let mut symbol = false;
            let mut ids = vec![];
            for _ in 0..next(6) {
                let id = match next(4) {
                    0 => {
                        let (segments, span) = (20 + next(80), 10 + next(700));
                        let (x, y) = (next(1400) as i64 - 100, next(800) as i64 - 100);
                        let mut pt = || format!("{} {}", x + next(span) as i64, y + next(span) as i64);
                        let mut d = format!("M {}", pt());
                        for _ in 0..segments {
                            d += &format!(" C {} {} {}", pt(), pt(), pt());
                        }
                        s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap()
                    }
                    1 => {
                        let (x, y) = (next(1400) as f64 - 100.0, next(800) as f64 - 100.0);
                        if !symbol {
                            let r = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5 + next(60), "height": 5 + next(60)})).unwrap();
                            s.execute("symbol.new", &json!({"name": "Mark", "ids": [r["id"]]})).unwrap();
                            symbol = true;
                        }
                        s.execute("symbol.place", &json!({"name": "Mark", "x": x, "y": y})).unwrap()["id"].as_u64().unwrap()
                    }
                    _ => {
                        let (x, y) = (next(1400) as f64 - 100.0, next(800) as f64 - 100.0);
                        let r = json!({"x": x, "y": y, "width": 1 + next(150), "height": 1 + next(150)});
                        s.execute("shape.rectangle", &r).unwrap()["id"].as_u64().unwrap()
                    }
                };
                if next(2) == 0 {
                    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0 + next(120) as f64);
                    st.join = [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel][next(3) as usize];
                    st.cap = [LineCap::Butt, LineCap::Round, LineCap::Square][next(3) as usize];
                    st.align = [StrokeAlign::Center, StrokeAlign::Inside, StrokeAlign::Outside][next(3) as usize];
                    st.miter_limit = 1.0 + next(20) as f64;
                    let look = Appearance { items: vec![AppearanceItem::Stroke(st)], ..Appearance::default() };
                    s.edit("Strokes", |d, _| {
                        d.node_mut(NodeId(id)).unwrap().appearance = look.into();
                        Ok(())
                    })
                    .unwrap();
                }
                ids.push(id);
            }
            if ids.len() > 1 {
                match next(3) {
                    0 => {
                        s.execute("select.set", &json!({"ids": ids})).unwrap();
                        s.execute("object.group", &json!({})).unwrap();
                    }
                    1 => {
                        let (x, y) = (next(1400) as f64 - 100.0, next(800) as f64 - 100.0);
                        let clip = json!({"x": x, "y": y, "width": 1 + next(400), "height": 1 + next(300)});
                        let clip = s.execute("shape.rectangle", &clip).unwrap()["id"].as_u64().unwrap();
                        let members: Vec<u64> = ids.iter().copied().chain([clip]).collect();
                        s.execute("select.set", &json!({"ids": members})).unwrap();
                        s.execute("object.clippingMask.make", &json!({})).unwrap();
                    }
                    _ => {}
                }
            }
            let d = &s.doc().unwrap().doc;
            let measured = measured_any_empty(d);
            let at = || d.artboards.iter().map(|a| (a.rect, a.locked)).collect::<Vec<_>>();
            assert_eq!(any_empty_artboards(d), measured, "{:?}", at());
            assert_eq!(!empty_artboards(d).is_empty(), measured, "{:?}", at());
            enabled += usize::from(measured);
            let several = d.artboards.len() > 1 && !ids.is_empty();
            disabled_with_art += usize::from(several && !measured);
        }
        assert!(enabled > 15 && enabled < 105, "both answers come up: {enabled} of 120 enabled");
        assert!(disabled_with_art > 3, "documents with several artboards and art come up disabled: {disabled_with_art}");
    }
}
