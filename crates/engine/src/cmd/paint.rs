//! Fill and stroke paint (the toolbar proxies and their defaults) and the Transparency panel.

use std::borrow::Cow;

use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, GradientPaint, Paint};
use vectorcraft_doc::appearance::{FillLayer, StrokeLayer};
use vectorcraft_doc::swatches::colorizes_transparency;
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, GraySource, Node, NodeId, NodeKind, TextRun};
use vectorcraft_tools::builder::{edges, faces, is_live_paint};
use vectorcraft_tools::xform::{annotatable_gradient_source, gradient_source};

use super::appearance::{ItemTarget, aligned_row, edit_items, edit_items_then, item_target, row_targets};
use super::gradient::{check_run_pattern, item_paint_bounds, place_paint, place_run_paint, run_paint_mut, run_stroke_weight, unplaced};
use super::{
    Affine, CommandSpec, Result, Session, always, appearance_owner, bad, bool_or, check_numbers, check_switches, cmd, color_value, finite_numbers,
    has_doc, leaf_targets, ok, owns_members_appearance, paint_targets, stands_for_contents, switch_or,
};
use crate::inspect::proxy_text_strokes;
use crate::{DocState, EngineError};

/// The Live Paint Bucket's tool id. While it is active, a fill or stroke color chosen for no
/// object in particular is the color it paints with ([`apply_paint`]).
pub(crate) const LIVE_PAINT_BUCKET: &str = "livePaintBucket";

/// The Shape Builder's tool id. While it is active, a fill chosen for no object in particular is
/// the current fill only, which merges fill with when Pick Color From is Color Swatches; a stroke
/// chosen then still paints the selection.
const SHAPE_BUILDER: &str = "shapeBuilder";

/// Tool `id`'s id when it paints with the fill (or the stroke, `stroke`) chosen while it is
/// active: the Live Paint Bucket with both, the Shape Builder with the fill.
pub(crate) fn painting_tool_of(id: &str, stroke: bool) -> Option<&'static str> {
    match id {
        LIVE_PAINT_BUCKET => Some(LIVE_PAINT_BUCKET),
        SHAPE_BUILDER if !stroke => Some(SHAPE_BUILDER),
        _ => None,
    }
}

pub(super) use vectorcraft_doc::coverage::gradient_has_positive_opacity;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "paint.setFill",
            "Fill",
            [],
            None,
            "{color?: \"#rrggbb\"|[r,g,b]|{c,m,y,k}|{gray}|{l,a,b} (CIE Lab; #rrggbbaa and #rgba are refused), none?: true, swatch?: name (null names none, and any other value that is not a string is an error; a global or spot colour stays linked, so swatch edits recolour it; a tint swatch links to its base at its tint; a gradient swatch is recorded as the gradient's swatch and fits each object, keeping its aspect; the built-in \"[Registration]\" prints on every plate), tint?: 0..100 (% of a global or spot `swatch`; default 100, or a tint swatch's own), pattern?: name of a pattern of the document (an error next to a color, swatch, tint, gradient or none), patternMatrix?: [a,b,c,d,e,f] (places the `pattern`: its own coordinates to document coordinates, or to the symbol's own for an object selected in a symbol instance; graph labels drawn again go back to the identity in their own text space; an error on the characters of type flattened to a line; default the identity, while a pattern `swatch` keeps the placement of a pattern it replaces), gradient?: {kind?: linear|radial|conic|diamond|freeform|contour (conic, also accepted as angle or conical: the stops sweep once around the center `start`, clockwise from the vector; diamond: the stops run from the center `start` out to a square with a corner at `end`), method?: classic|perceptual|hue-clockwise|hue-counterclockwise (as paint.editGradient; default classic), midpoints?: straight|smooth (as paint.editGradient; default straight), spread?: pad|repeat|reflect (as paint.editGradient; default pad), repeats?: 1..100 (as paint.editGradient; default 1), contour?: {direction?: inward|outward, distance?: points, corners?: round|sharp} (Contour follows the geometry of the painted fill or stroke; default inward, 12 pt, round; corners as paint.editGradient), stops?: [{offset 0..1, color, opacity? 0..1 (or 0..100), midpoint? 0.13..0.87, swatch?: global or spot colour (or tint) swatch the stop links to (its colour comes from the swatch), tint?: 0..100}] (at least 2; default white→black), angle?: deg counter-clockwise (0: the gradient runs left to right), start?: [x,y], end?: [x,y] (the vector in document coordinates, both or neither; type objects keep it in text space), aspect?: % (radial, conic and diamond; a negative one mirrors a conic's sweep, counterclockwise, and is an error for the other kinds; without start/end the gradient is placed on each object's bounds), focal?: [x,y] (radial, with start/end: the focal point, where the first stop sits; an error with a conic or diamond), focalOffset?: [along, across] (radial, without start/end: where the focal point lies from the center on each object the gradient fits, in fractions of the radius along the vector and of the radius across it, 90 degrees clockwise from the vector; pulled inside the ellipse; an error with start/end, `focal` or another kind), dither?: bool (linear, radial, conic and diamond fills: drawn with fine noise that hides banding, and as pixels in SVG and PDF exports; strokes ignore it), swatch?: linked gradient swatch name}, item?: appearance item index|null (omitted: the Appearance panel's active item if it is a fill, else the top fill), aligned?: bool (index and item are rows of the stack of the first of ids, else of the first selected object's reference stack (see docs/mcp.md for compound members and Contents edits): each other target edits its equal one, as the Appearance panel does for a mixed selection; with the art of a graph design in a series given first, rows of the art's stack: docs/mcp.md), opacity?: 0..100 (a percentage, as transparency.set's; the opacity of that fill item on each target, in the undo step of the paint, or alone without color, none, swatch or gradient, when it changes neither the defaults nor the recent colors (with New Art Has Basic Appearance off, the next shape copies the first selected object's appearance after any command, its opacity included); with no paint or a solid color, the gradient mesh points picked with the Mesh tool, Direct Selection or the Lasso take it themselves, and with another paint the fill item takes it; with no paint, a target without that fill item is left as it is (a paint given with the opacity creates the item, which then takes it, except for the color a grayscale or 1-bit image is drawn in, which creates none), and an opacity that no target takes is an error that also leaves the paint undone; type characters have no opacity of their own, so an opacity that only characters would take is an error, and so are one with nothing selected and no ids and one for an object selected in a symbol instance), ids?|id?, meshPoints?: [{id, index | points: [index…]}…] (with a solid color, an opacity or both, and without `item`: the points of the targeted gradient meshes that take it instead of their meshes; omitted: the picked ones, which the journal records; [] for none: the mesh objects take it, and their points keep their own colors and opacity), objectOnly?: bool (requires ids or id; keeps new-art paint, the active proxy and remembered colors), typePaths?: bool (requires ids or id: the type paths of that area type or type on a path take the paint, not its characters; type that is hidden or locked is an error; item is then a row of the type path), defaultsOnly?: bool, focus?: true (false keeps the active proxy), keepModel?: false (in a CMYK document, RGB colours and gradient stops are stored as CMYK unless true; Gray stays Gray), fitGradient?: false (fit an explicit gradient to each target like a swatch, keeping its direction, aspect and relative focal point, including for new art; requires span: \"object\"), target?: \"object\"|\"contents\", span?: \"object\" (default: each target fits a gradient to its own bounds)|\"selection\" (a linear, radial, conic or diamond `gradient` without start/end is placed once on the union of the targets' bounds, so it runs across them)} sets the selection's fill and the default (new art fits a gradient to itself, a gradient swatch with its aspect, focal point and direction); a solid color recolors only the gradient mesh points picked with the Mesh tool, Direct Selection or the Lasso (unless an `item` index is given or the Appearance panel's active item is a fill); while the Type tool has characters selected (and no ids, id or item are given), the paint goes to those characters only; without `item`, a Live Paint group among the targets (or inside one) takes the fill on its faces only; without `item`, a grayscale or 1-bit image takes a solid color as the color it is drawn in (white pixels transparent; `none` takes it off; an image with an alpha channel takes only a spot color, black or white; a colorized image whose link is missing takes a solid color as its new colorize color, and refuses a process color while its color is a spot color, black or white); with an object of a dynamic symbol instance selected by Direct Selection and no ids, id or item, that object's fill changes for this instance only (solid, none, gradient or pattern). On a path directly in a graph series, the graph also stores the paint of the topmost visible fill when the command wrote that row or changed it, and its opacity when `opacity` wrote that row (exceptions: docs/mcp.md); on a graph label, the graph stores the paint for every label of its kind, as a character fill when the characters took it and with the label's rows when a row did; on a graph's axis line, tick mark or radar ring, its rows for every line of its kind. While the Live Paint Bucket or the Shape Builder is the active tool and no ids, id or item are given, or `defaultsOnly: true` is given, only the default changes (the color the bucket paints with, and the fill the Shape Builder's merges take with Pick Color From Color Swatches) and the selection keeps its paint; `defaultsOnly` with ids, id or item is refused, and the journal records a change either tool made this way with `defaultsOnly: true`, so a replay with another tool active changes the default too → {objects: how many objects took the paint (the objects inside a group or the key objects of a blend, unless an appearance item of its own is targeted; 0 when only the default changed), or with an opacity alone how many took the opacity}",
            has_doc,
            |s, p| set_paint(s, p, true)
        ),
        cmd!(
            "paint.setStroke",
            "Stroke",
            [],
            None,
            "{…as paint.setFill, item?: the stroke item to set, aligned?: bool (as paint.setFill), typePaths?: bool (as paint.setFill), opacity?: 0..100 (the opacity of that stroke item, as paint.setFill's for the fill item)} same as paint.setFill, for the stroke (while the Shape Builder is the active tool, the selection still takes the stroke); without `item`, a Live Paint group among the targets (or inside one) takes the stroke on its edges only; with an object of a dynamic symbol instance selected by Direct Selection and no ids, id or item, that object's stroke changes for this instance only (solid, none, gradient or pattern). On a path directly in a graph series, the graph also stores the paint and weight of the topmost visible stroke when the command wrote that row or changed it, and its opacity when `opacity` wrote that row (exceptions: docs/mcp.md); on a graph label, as paint.setFill",
            has_doc,
            |s, p| { set_paint(s, p, false) }
        ),
        cmd!(
            "paint.swap",
            "Swap Fill and Stroke",
            [],
            Some("Shift+X"),
            "{ids?|id?, defaultsOnly?: bool} swap the fill and stroke of the selection (type too) and of the defaults. A Live Paint group's faces take the stroke its edges share and its edges take the fill its faces share, a gradient fitted to each face or edge; a group whose faces' fills or edges' strokes differ (a freeform gradient counts as differing), or that has no face or no edge, keeps its paint. On a path directly in a graph series, the graph also stores the swapped paints and the stroke weight, and on a graph label the swapped paints of its characters for every label of its kind, and on a graph's axis line, tick mark or radar ring what the swap changes on its rows for every line of its kind (exceptions: docs/mcp.md). While the Live Paint Bucket or the Shape Builder is the active tool and no ids or id are given (saved steps count a null one as none), or `defaultsOnly: true` is given, only the defaults change (with the Shape Builder, the default fill takes the stroke the Stroke proxy shows, the selection's)",
            has_doc,
            swap
        ),
        cmd!(
            "paint.default",
            "Default Fill and Stroke",
            [],
            Some("D"),
            "{ids?|id?, defaultsOnly?: bool} white fill and 1 pt black stroke for the selection and the defaults (in a document whose Default Graphic Style differs from the shipped one, as a New Document profile can redefine it: that style's fills, strokes and effects, without its opacity or a link to it); type characters get black fill and no stroke. With only type paths selected and no ids or id, the type paths instead get the default art appearance (white fill and 1 pt black stroke, or the redefined Default Graphic Style), and the characters keep their appearance. A Live Paint group's faces get no fill and its edges get a 0.5 pt black stroke, in place of their whole appearance and also when the Default Graphic Style is redefined, and with only Live Paint groups selected (or in ids) the defaults become no fill and a 0.5 pt black stroke (with New Art Has Basic Appearance off, new art then takes the selection's appearance, as after any command). On a path directly in a graph series, the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke, and on a graph label the black fill and no stroke of its characters for every label of its kind, and on a graph's axis line, tick mark or radar ring its rows for every line of its kind (exceptions: docs/mcp.md). While the Live Paint Bucket or the Shape Builder is the active tool and no ids or id are given (saved steps count a null one as none), or `defaultsOnly: true` is given, only the defaults change",
            has_doc,
            default_paint
        ),
        cmd!(
            "paint.toggleActive",
            "Toggle Fill/Stroke Focus",
            [],
            Some("X"),
            "{fill?: bool (true: bring the Fill proxy forward, false: the Stroke proxy; omitted: swap which is in front)} → {fillActive}",
            always,
            |s, p| {
                s.fill_active = switch_or(p, "fill", !s.fill_active, "paint.toggleActive")?;
                Ok(json!({ "fillActive": s.fill_active }))
            }
        ),
        cmd!(
            "paint.none",
            "None",
            [],
            Some("/"),
            "{defaultsOnly?: bool} set the active proxy (fill or stroke) to None, as paint.setFill or paint.setStroke with none does (while the Live Paint Bucket, or for a fill the Shape Builder, is the active tool, or with `defaultsOnly: true`, only the default changes) → {objects}",
            has_doc,
            |s, p| {
                let only = switch_or(p, "defaultsOnly", false, "paint.none")?;
                let mut params = with_defaults_only(json!({"none": true}), only);
                let mut fill = s.fill_active;
                if s.replaying() && p.get("recordedTypePath") == Some(&Value::Bool(true)) {
                    fill = !stroke_param(s, p, "paint.none")?;
                    for key in ["recordedTypePath", "recordedLiteralTypePathRow", "item"] {
                        if let Some(value) = p.get(key) {
                            params[key] = value.clone();
                        }
                    }
                }
                set_paint(s, &params, fill)
            }
        ),
        cmd!(
            "transparency.set",
            "Transparency",
            ["Window", "Transparency"],
            None,
            "{ids?|id?, opacity?: 0..100, meshPoints?: [{id, index | points: [index…]}…] (with opacity, and without `item`: the points of the targets that take the opacity instead of the targets, which must all be gradient meshes with points listed; omitted: the picked ones, which the journal records; [] for none: the mesh objects take it, and their points keep their own opacity), blend?: name, isolate?, knockout?: \"on\"|\"off\"|\"neutral\"|bool (true = on, false = neutral), knockoutShape?: bool, item?: appearance item index|null, target?: \"object\"|\"contents\", aligned?: bool (index and item are rows of the stack of the first of ids, else of the first selected object's reference stack (see docs/mcp.md for compound members and Contents edits): each other target edits its equal one, as the Appearance panel does for a mixed selection; with the art of a graph design in a series given first, rows of the art's stack: docs/mcp.md)} for `ids`, the selection, or the object whose opacity mask is being edited; opacity and blend go to the targeted fill/stroke item (omitted: the Appearance panel's active item, else the objects; when every target is a gradient mesh with points picked by the Mesh tool, Direct Selection or the Lasso, those points take the opacity themselves). With target contents, every value goes to the objects inside the groups, layers and blends (or inside the object whose mask is being edited), and the groups, layers and blends keep theirs; without ids or id, a targeted layer, or a layer whose mask is being edited, leaves its hidden and locked objects and those on locked artboards as they are. Object flag edits with no opacity or blend do not require the reference object among the targets. An explicit aligned item index must exist in the reference stack, including a graph design's stack. With only type paths selected and no ids or id (saved steps replay null targets as omitted), an explicit or active item is required: only opacity and blend of that row are supported, matched by kind and rank in paint order from the first listed type path, skipping paths without that row; a missing first row, invalid blend names or non-string blends, requests with neither opacity nor blend (saved steps replay null opacity as omitted), object transparency, object-only keys and target contents are refused. Outside opacity mask editing, with an object of a dynamic symbol instance selected by Direct Selection and no ids, id or item, opacity and blend change that object for this instance only (isolate, knockout, knockoutShape, aligned and target are refused). While a mask is edited, the masked object takes them when ids, id and item are omitted, subject to the target contents rule above. On a path directly in a graph series (for a fill or stroke item, a series group's id stands for those paths), the graph also stores the opacity and blend mode of the object and of the topmost visible fill and stroke, and on a series group without an item, the group's own opacity, blend mode, isolate, knockout and knockoutShape (exceptions: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (for a fill or stroke item, a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels; when their rows differ, `item` needs `aligned` and is a row of the backmost one), the graph stores that object's opacity and blend mode for every label or line of its kind, and with `item` its topmost visible fill and stroke rows too",
            has_doc,
            transparency
        ),
    ]
}

/// Commands of the Fill/Stroke proxies, registered at the end of the command list.
pub fn proxy_specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "paint.invert",
            "Invert",
            [],
            None,
            "{stroke?: bool (default: the active proxy), ids?|id?, defaultsOnly?: bool, item?: appearance item index|null, aligned?: bool (as paint.setFill), target?: \"object\"|\"contents\"} invert the active proxy's colours of the selection (or ids; groups and blends recolor their contents and, except with target \"contents\", their own fills and strokes; a compound member uses its own stack for a Contents edit and its compound's stack otherwise; a Live Paint group recolors its faces' fills or its edges' strokes) keeping each colour's model, as edit.colors.invert does; the Appearance panel's active fill/stroke item (appearance.setActiveItem) is inverted instead when it is of that kind and no ids are given; with an object of a dynamic symbol instance selected by Direct Selection and no ids, id or item, that object's solid color changes for this instance only, and a gradient or pattern, or type whose characters differ in color, is refused; with nothing selected, or while the Live Paint Bucket, or for a fill the Shape Builder, is the active tool and no ids, id or item are given, or `defaultsOnly: true` is given, invert the default. On a path directly in a graph series, the graph also stores the new color of the topmost visible fill or stroke, and on a graph label the new color of its characters and rows for every label of its kind, and on a graph's axis line, tick mark or radar ring its rows for every line of its kind (docs/mcp.md); no undo step when no color changes → {changed}",
            has_doc,
            |s, p| proxy_recolor(s, p, "paint.invert", "Invert", &super::colorcmds::invert)
        ),
        cmd!(
            "paint.complement",
            "Complement",
            [],
            None,
            "{stroke?: bool (default: the active proxy), ids?|id?, defaultsOnly?: bool, item?: appearance item index|null, aligned?: bool (as paint.setFill), target?: \"object\"|\"contents\"} replace the active proxy's colours by their complements ((highest + lowest) − each component, over RGB or CMY; grey unchanged) keeping each colour's model; a Live Paint group recolors its faces' fills or its edges' strokes as with paint.invert; honours the Appearance panel's active item and a selected object of a dynamic symbol instance as paint.invert does; with nothing selected, or while the Live Paint Bucket, or for a fill the Shape Builder, is the active tool and no ids, id or item are given, or `defaultsOnly: true` is given, the default; no undo step when no color changes → {changed}",
            has_doc,
            |s, p| proxy_recolor(s, p, "paint.complement", "Complement", &|c: Color| c.complement_keep_model())
        ),
        cmd!(
            "paint.lastColor",
            "Apply Last Color",
            [],
            Some(","),
            "{stroke?: bool (default: the active proxy), ids?|id?, defaultsOnly?: bool, item?: appearance item index|null, aligned?: bool (as paint.setFill), target?: \"object\"|\"contents\", meshPoints?: [{id, index | points: [index…]}…] (for a fill, as paint.setFill)} apply the last solid colour used (paint.recent lastColor) to the active proxy of the selection and the default (while the Live Paint Bucket, or for a fill the Shape Builder, is the active tool and no ids, id or item are given, or `defaultsOnly: true` is given, to the default only) → {objects} (as paint.setFill)",
            has_doc,
            |s, p| {
                let paint = Paint::solid(s.last_solid);
                apply_to_proxy(s, p, paint, "paint.lastColor")
            }
        ),
        cmd!(
            "paint.lastGradient",
            "Apply Last Gradient",
            [],
            Some("."),
            "{stroke?: bool (default: the active proxy), ids?|id?, defaultsOnly?: bool, item?: appearance item index|null, aligned?: bool (as paint.setFill), target?: \"object\"|\"contents\"} apply the last gradient used (paint.recent lastGradient), fitted to each object, to the active proxy of the selection and the default (while the Live Paint Bucket, or for a fill the Shape Builder, is the active tool and no ids, id or item are given, or `defaultsOnly: true` is given, to the default only) → {objects} (as paint.setFill)",
            has_doc,
            |s, p| {
                let paint = super::gradient::unplaced(&Paint::Gradient(Box::new(s.last_gradient.clone())));
                apply_to_proxy(s, p, paint, "paint.lastGradient")
            }
        ),
        cmd!(
            query "paint.recent",
            "Recent Colors",
            [],
            None,
            "{} → {colors: [{hex, color}] newest first, at most 30, each once, kept across documents for the session (fed by every paint command and the eyedropper), lastColor: {hex, color}, lastGradient: gradient paint}",
            always,
            |s, _| {
                let c = |c: &Color| json!({"hex": c.to_hex(), "color": c});
                Ok(json!({
                    "colors": s.recent_colors.iter().map(c).collect::<Vec<_>>(),
                    "lastColor": c(&s.last_solid),
                    "lastGradient": s.last_gradient,
                }))
            }
        ),
        cmd!(
            query "paint.proxies",
            "Fill and Stroke",
            [],
            None,
            "{} → {fill, stroke: the paints the Fill/Stroke proxies show (the first selected character's paint while the Type tool has characters selected; otherwise the Appearance panel's active item for the proxy of its kind, else the first selected object's, a group's or blend's first painted object's, a Live Paint group's first face's fill and first edge's stroke, for an object in a compound path or compound shape the outermost compound's, for whole text its first nonempty run's or its insertion paint when empty; else the defaults for new art; when that object is a gradient mesh with points picked by the Mesh tool, Direct Selection or the Lasso and no fill item is active, the fill is its first picked point's color), fillActive, fillMixed, strokeMixed: the selected objects' (or a selected group's or blend's contents') fills (strokes) differ, counting only the characters the Type tool has selected, or the nonempty runs for a whole type object whose characters supply the paint, a Live Paint group counting with its faces' fills and its edges' strokes, shown as a \"?\" proxy (a gradient mesh with points picked counts with their colors), fillOpacity, strokeOpacity: 0..100, the opacity of the fill item that paint.setFill {opacity} sets (the stroke item that paint.setStroke {opacity} sets), from the first selected object (or painted object in a selected group or blend; a selected path of a compound path stands for its compound, and a Live Paint group for its faces' fills and its edges' strokes) that has one (a gradient mesh's first picked point's), or null with nothing selected (the defaults for new art), for an object selected in a symbol instance, while the Live Paint Bucket is the active tool (for fillOpacity, also the Shape Builder), while the Type tool has characters selected, and when only type characters or objects without that item are selected}",
            always,
            proxies
        ),
    ]
}

impl Session {
    /// How many colors Recent Colors keeps. The Session holds the list, so it stays the same when
    /// another document is opened or made active.
    pub const RECENT_MAX: usize = 30;

    /// Remember an applied paint: a solid colour becomes the last colour and the newest recent
    /// colour, a gradient the last gradient. During a live preview this waits for the commit.
    pub(crate) fn remember_paint(&mut self, p: &Paint) {
        if self.in_interaction() {
            self.set_pending_paint(Some(p.clone()));
        } else {
            self.note_paint_change(PaintChange::Applies(p.clone()));
            self.remember_paint_now(p);
        }
    }

    /// Sets the paint that waits for the recent colors.
    pub(crate) fn set_pending_paint(&mut self, paint: Option<Paint>) {
        self.note_paint_change(PaintChange::Waits(paint.clone()));
        self.pending_paint = paint;
    }

    /// Before an undo group opens: starts to keep what a cancel needs ([`GroupPaints`]), or goes on with what is kept for a
    /// group that is still open. The paint that waits is part of it in a batch, whose steps before the group applied it.
    pub(crate) fn keep_paints_outside_groups(&mut self) {
        if self.previewing {
            return;
        }
        let open: Vec<u64> = self.docs.iter().filter(|st| groups_paints(st)).map(|st| st.uid).collect();
        if let Some(kept) = self.paints_outside_groups.as_mut().filter(|_| !open.is_empty()) {
            // A document can lose its group without an end of the group. The group that opens now does not take its paints.
            kept.leave_groups(|uid| !open.contains(&uid));
            return;
        }
        let before = PaintMemory {
            last_solid: self.last_solid,
            last_gradient: self.last_gradient.clone(),
            recent_colors: self.recent_colors.clone(),
            pending: if self.batch_stash.is_some() { self.pending_paint.clone() } else { None },
        };
        self.paints_outside_groups = Some(GroupPaints { before, changes: vec![] });
    }

    /// While an undo group is open: keeps `change` with the group that the current command or batch step is in.
    fn note_paint_change(&mut self, change: PaintChange) {
        if self.paints_outside_groups.is_none() {
            return;
        }
        let active = self.active().filter(|st| groups_paints(st)).map(|st| st.uid);
        let group = active.or_else(|| self.batch_stash.as_ref().and_then(|stash| stash.step_group));
        if let Some(kept) = &mut self.paints_outside_groups {
            kept.add(group, change);
        }
    }

    /// After the undo groups of the documents `closed` closed: a cancel that took back edits in the documents `canceled`
    /// also takes back the paints applied in their groups. The paints of the other groups stay, closed or open. Nothing is
    /// kept once no group is open.
    pub(crate) fn end_paints_outside_groups(&mut self, closed: &[u64], canceled: &[u64]) {
        if let Some(kept) = &mut self.paints_outside_groups {
            if !canceled.is_empty() {
                let left = kept.without_groups(canceled);
                self.last_solid = left.last_solid;
                self.last_gradient = left.last_gradient;
                self.recent_colors = left.recent_colors;
                if self.batch_stash.is_some() {
                    self.pending_paint = left.pending;
                }
            }
            kept.leave_groups(|uid| closed.contains(&uid));
        }
        if let Some(stash) = &mut self.batch_stash {
            stash.step_group = stash.step_group.filter(|uid| !closed.contains(uid));
        }
        if !self.docs.iter().any(groups_paints) {
            self.paints_outside_groups = None;
        }
    }

    /// Before a batch starts inside no other one: no paint of its steps waits yet, whichever open undo groups are canceled.
    pub(crate) fn start_batch_paints(&mut self) {
        if self.batch_stash.is_none()
            && !self.previewing
            && let Some(kept) = &mut self.paints_outside_groups
        {
            kept.add(None, PaintChange::Waits(self.pending_paint.clone()));
        }
    }

    /// After a batch: remembers the last paint of its steps or, when it repeats a `discarded` preview, drops it. When the
    /// batch ran inside no other one, the same holds for the last paint that is left after a later cancel, whichever
    /// document is active.
    pub(crate) fn end_batch_paints(&mut self, discarded: bool) {
        if self.batch_stash.is_none()
            && let Some(kept) = &mut self.paints_outside_groups
        {
            kept.add(None, if discarded { PaintChange::Waits(None) } else { PaintChange::Remembers });
        }
        if discarded {
            self.set_pending_paint(None);
        } else {
            self.remember_pending_paint();
        }
    }

    /// Remember the paint a live preview applied (as its interaction is kept).
    pub(crate) fn remember_pending_paint(&mut self) {
        self.note_paint_change(PaintChange::Remembers);
        if let Some(p) = self.pending_paint.take() {
            self.remember_paint_now(&p);
        }
    }

    /// The paint that waits for the recent colors, and what a cancel of the open undo groups needs, for
    /// [`Session::put_back_waiting_paint`].
    pub(crate) fn waiting_paint(&self) -> (Option<Paint>, Option<GroupPaints>) {
        (self.pending_paint.clone(), self.paints_outside_groups.clone())
    }

    /// Puts back what [`Session::waiting_paint`] gave, after commands whose paints are not remembered.
    pub(crate) fn put_back_waiting_paint(&mut self, waiting: (Option<Paint>, Option<GroupPaints>)) {
        (self.pending_paint, self.paints_outside_groups) = waiting;
    }

    /// The fill and stroke the Fill/Stroke proxies show: the Appearance panel's active item (in the
    /// first selected object's own stack) for the proxy of its kind, else the first selected
    /// object's (a group's first painted object's; a Live Paint group's first face's fill and first
    /// edge's stroke, or the next selected object's when it has no face or edge; whole text: its
    /// first nonempty run, or its insertion paint when empty), else the defaults for new art, a
    /// gradient with the shape its swatch gives it ([`vectorcraft_tools::PaintDefaults::shown`]).
    /// Characters selected with the Type tool take precedence: the proxies show the first one's paints.
    /// When the object whose fill the proxy shows is a gradient mesh with points picked
    /// ([`Session::fill_mesh_points`]), the fill is its first picked point's paint, including its
    /// swatch link and tint. The Gradient tool uses the same editable gradient for the proxy and
    /// the annotator.
    pub fn proxy_paints(&self) -> (Paint, Paint) {
        let characters = self.selected_character_paints();
        let points = self.fill_mesh_points();
        let show = |stroke: bool| {
            if !self.tool_paints(stroke)
                && let Some((paint, _)) = characters[usize::from(stroke)]
            {
                return paint.clone();
            }
            match self.proxy_source(stroke) {
                Some((n, None)) if !stroke && let Some(p) = picked_paints(&n, &points).first() => p.clone(),
                Some((n, item)) => proxy_paint(&n, stroke, item),
                None => self.paint.shown(!stroke),
            }
        };
        (show(false), show(true))
    }

    /// The text, ordered byte range, and threaded-story flag for a character paint selection.
    /// A local range rounds down to character boundaries, as a paint edit rounds it.
    /// Moving this selection leaves the document revision unchanged.
    pub fn proxy_text_selection(&self) -> Option<(NodeId, usize, usize, bool)> {
        super::textedit::selected_characters(self)
    }

    /// The type object ID, selected start byte within its frame, and paint of each selected run.
    /// Includes every frame with text after Select All in a threaded story.
    pub fn proxy_character_paints(&self, stroke: bool) -> Vec<(NodeId, usize, &Paint)> {
        let Some((scope, st)) = self.proxy_text_selection().zip(self.active()) else { return vec![] };
        selected_character_styles(&st.doc, scope)
            .into_iter()
            .map(|(id, byte, _, style)| (id, byte, if stroke { &style.stroke } else { &style.fill }))
            .collect()
    }

    /// The paint of each selected type path at the proxy's row.
    pub fn proxy_type_path_paints(&self, stroke: bool) -> Vec<(NodeId, Paint)> {
        let Some(st) = self.active().filter(|st| st.selection.is_type_paths()) else { return vec![] };
        let Some((_, item)) = self.proxy_source(stroke) else { return vec![] };
        st.selection
            .objects
            .iter()
            .map(|&id| {
                let paint = st.doc.node(id).and_then(super::typepath::shape_of).map_or(Paint::None, |n| proxy_paint(&n, stroke, item));
                (id, paint)
            })
            .collect()
    }

    /// First paint and mixed state per proxy for the characters selected with the Type tool.
    fn selected_character_paints(&self) -> [Option<(&Paint, bool)>; 2] {
        let Some((scope, st)) = self.proxy_text_selection().zip(self.active()) else { return [None, None] };
        let styles = selected_character_styles(&st.doc, scope);
        let compare = |paint: fn(&CharStyle) -> &Paint| {
            let first = paint(styles.first()?.3);
            Some((first, styles.iter().any(|(_, _, _, style)| !same_in_proxy(first, paint(style)))))
        };
        [compare(|style| &style.fill), compare(|style| &style.stroke)]
    }

    /// The object whose fill (or stroke) the proxy shows, with the Appearance panel's active item
    /// when it stands for it (see [`Session::proxy_paints`]); None: the defaults for new art. With
    /// an object of a dynamic symbol instance selected ([`DocState::selected_symbol_part`]), that
    /// object as the instance draws it. None while the active tool paints with the chosen fill (or
    /// stroke), or another tool works for it ([`Session::tool_paints`]): the proxy shows the color
    /// it paints with.
    /// Selected type paths read their active row of the requested kind when it applies to every target.
    /// In the Gradient tool the proxies follow the displayed editable gradient.
    pub(crate) fn proxy_source(&self, stroke: bool) -> Option<(Cow<'_, Node>, Option<usize>)> {
        if self.tool_paints(stroke) {
            return None;
        }
        let st = self.active()?;
        let gradient_tool = self.tool_id() == "gradient";
        if gradient_tool && st.selection.symbol_part.as_ref().is_some_and(|part| st.doc.is_graph_design_art(part.instance)) {
            return None;
        }
        if let Some(part) = st.selected_symbol_part() {
            return Some((Cow::Owned(part), None));
        }
        let frames = st.selection.is_type_paths();
        let params = json!({});
        let frame_ids = if frames && gradient_tool { super::typepath::gradient_targets(self, &params).ok()? } else { Vec::new() };
        let item = if frames {
            let ids = if gradient_tool { &frame_ids } else { &st.selection.objects };
            super::typepath::item(self, &params, ids, !stroke, "paint").ok()?
        } else {
            self.appearance_item()
        };
        if gradient_tool
            && let Some((n, row)) = annotatable_gradient_source(&st.doc, &st.selection, stroke, item)
                .or_else(|| gradient_source(&st.doc, &st.selection, stroke, item, false))
        {
            let row = n.appearance.item_of_kind(row, !stroke);
            return Some((n, row));
        }
        if frames {
            let ids = if gradient_tool { &frame_ids } else { &st.selection.objects };
            return super::typepath::shape_of(st.doc.node(*ids.first()?)?).map(|n| (Cow::Owned(n), item));
        }
        let first = self.first_appearance_subject()?;
        Self::object_proxy_source(st, first, stroke, item, gradient_tool)
    }

    fn object_proxy_source<'a>(
        st: &'a crate::DocState,
        first: &'a Node,
        stroke: bool,
        item: Option<usize>,
        gradient_tool: bool,
    ) -> Option<(Cow<'a, Node>, Option<usize>)> {
        // Only an active Appearance row is shown here: it is a row of the first selected object.
        let generated = || st.doc.is_graph_design_art(first.id) || st.selection.subjects().first().is_some_and(|id| st.doc.is_graph_design_art(*id));
        if first.appearance.item_of_kind(item, !stroke).is_some() && (!gradient_tool || !generated()) {
            return Some((Cow::Borrowed(first), item));
        }
        // A Live Paint group without faces (or edges) shows the next selected object's paint; any other
        // object without a painted object shows the defaults for new art. A face or edge selected with
        // its Live Paint group counts with the group, wherever it is in the selection. A targeted
        // layer stands for its selected editable art, which the paint commands edit
        // (ItemTarget::targets), not for a locked or hidden object in it.
        let covered = st.selection_live_paint_covered(&st.selection.objects);
        for id in st.selection.objects.iter().filter(|id| !covered.contains(*id)) {
            if gradient_tool && st.doc.is_graph_design_art(*id) {
                continue;
            }
            let Some(n) = st.doc.node(*id).map(|n| appearance_owner(&st.doc, n)) else { continue };
            if gradient_tool && st.doc.is_graph_design_art(n.id) {
                continue;
            }
            let mut nodes = vec![];
            painted(n, true, stroke, &mut nodes);
            let has_painted_nodes = !nodes.is_empty();
            if let Some(n) = nodes.into_iter().find(|n| !gradient_tool || !st.doc.is_graph_design_art(n.id)) {
                return Some((Cow::Borrowed(n), None));
            }
            if gradient_tool && has_painted_nodes {
                continue;
            }
            if !is_live_paint(n) {
                return None;
            }
        }
        None
    }

    /// The proxy's object-level paint source for `stroke`, with its optional Appearance item.
    /// Selected characters can supply their own paint through [`Session::proxy_paints`].
    /// Returns `None` for defaults, tool paint, or a symbol instance part.
    pub fn proxy_source_id(&self, stroke: bool) -> Option<(NodeId, Option<usize>)> {
        let st = self.active()?;
        if st.selection.symbol_part.is_some() {
            return None;
        }
        self.proxy_source(stroke).map(|(n, item)| (n.id, item))
    }

    /// The opacity (0..1) of the fill that `paint.setFill {opacity}` sets (or of the stroke that
    /// `paint.setStroke {opacity}` sets): the item's, or for a gradient mesh with points picked the
    /// first picked point's. The rows the command would edit are read in order (a group without an
    /// active Appearance row stands for its contents), and the first that exists answers. `None`
    /// with nothing selected, for an object selected in a symbol instance, while the active tool
    /// paints with the chosen fill (or stroke), or another tool works for it ([`Session::tool_paints`]), while
    /// the Type tool has characters selected, and when only type
    /// characters, objects without that item or the art of graph designs in a graph series are
    /// selected.
    /// Selected type paths use the active row when every target has that kind there, else the topmost row of that kind.
    pub fn proxy_opacity(&self, stroke: bool) -> Option<f32> {
        let st = self.active()?;
        // Such a tool takes a fill or stroke chosen as the color it paints with, and the selection
        // keeps its own (for_tool).
        if st.selection.symbol_part.is_some() || self.tool_paints(stroke) {
            return None;
        }
        // The command would give the opacity to the characters, which have none of their own.
        if self.proxy_text_selection().is_some() {
            return None;
        }
        // Selected type paths: the first one that has that fill or stroke.
        if st.selection.is_type_paths() {
            let item = super::typepath::item(self, &json!({}), &st.selection.objects, !stroke, "paint.proxies").ok()?;
            return st
                .selection
                .objects
                .iter()
                .filter_map(|id| super::typepath::shape_of(st.doc.node(*id)?))
                .find_map(|n| if stroke { n.appearance.stroke_at(item).map(|l| l.opacity) } else { n.appearance.fill_at(item).map(|l| l.opacity) });
        }
        let item = self.appearance_item();
        let of = |n: &Node, item: Option<usize>| -> Option<f32> {
            if item.is_none() && matches!(n.kind, NodeKind::Text(_)) {
                return None;
            }
            if !stroke
                && item.is_none()
                && let NodeKind::Mesh(m) = &n.kind
                && let Some((_, points)) = picked_mesh_points(self, &[n.id]).first()
            {
                return points.first().and_then(|i| m.points.get(*i)).map(|q| q.opacity);
            }
            if stroke { n.appearance.stroke_at(item).map(|s| s.opacity) } else { n.appearance.fill_at(item).map(|f| f.opacity) }
        };
        // The command leaves out the art of a graph design in a series, which the graph draws again
        // from the design, and a series group stands for the paths directly in it
        // (graph::paint_targets).
        let editable = |id: &&NodeId| !super::graph::is_design_art(&st.doc, **id);
        // As the command picks its rows (ItemTarget::of_kind): the active item when it is a row of
        // this kind in the first selected object's stack, read in the stacks the command edits;
        // else the topmost one of the painted leaves of the selected objects (a group's
        // contents; for a targeted layer, its editable art, ItemTarget::targets). A row of a
        // graph design's art selected first stands for nothing (item_target_at).
        let first = self.first_appearance_subject().filter(|node| !super::graph::is_design_art(&st.doc, node.id));
        let active = item.filter(|i| first.and_then(|n| n.appearance.items.get(*i)).is_some_and(|it| it.is_fill() == !stroke));
        if let Some(index) = active {
            // The objects whose own stacks the command edits (appearance_targets: a selected
            // compound-path member stands for its compound, and an object inside another selected
            // one is left out), with the one whose stack the row belongs to first.
            // Each target reads the row the command edits there (ItemTarget::per_target and
            // ItemTarget::resolve): the row equal to the active one, else its topmost of the kind.
            let row = ItemTarget::active(index);
            let mut roots = super::appearance::appearance_targets(self, &Value::Null).ok()?;
            let anchor = row.anchor(self, &roots);
            if let Some(head) = roots.get_mut(..=anchor) {
                head.rotate_right(1);
            }
            let targets: Vec<NodeId> = super::graph::series_group_marks_where(&st.doc, &roots, |n| n.extras().series_index.is_some())
                .into_iter()
                .filter(|id| editable(&id))
                .collect();
            return targets.iter().zip(row.each_target(self, &targets)).find_map(|(id, at)| {
                let n = st.doc.node(*id)?;
                of(n, at?.resolve(&n.appearance, !stroke, "paint.proxies").ok()?)
            });
        }
        // A Live Paint group stands for its faces in a fill edit and for its edges in a stroke edit
        // (ItemTarget::targets_for).
        let leaves = super::leaf_targets(self, &st.selection.objects).ok()?;
        let skipped = live_paint_parts_skipped(&st.doc, &st.selection.objects, !stroke);
        leaves.iter().filter(editable).filter(|id| !skipped.contains(*id)).filter_map(|id| st.doc.node(*id)).find_map(|n| of(n, None))
    }

    pub(crate) fn remember_paint_now(&mut self, p: &Paint) {
        remember(p, &mut self.last_solid, &mut self.last_gradient, &mut self.recent_colors);
    }
}

/// The last color, the last gradient, the recent colors and the paint that waits for them.
#[derive(Clone, Debug)]
struct PaintMemory {
    last_solid: Color,
    last_gradient: GradientPaint,
    recent_colors: Vec<Color>,
    pending: Option<Paint>,
}

impl PaintMemory {
    fn remember(&mut self, p: &Paint) {
        remember(p, &mut self.last_solid, &mut self.last_gradient, &mut self.recent_colors);
    }

    fn change(&mut self, change: &PaintChange) {
        match change {
            PaintChange::Applies(p) => self.remember(p),
            PaintChange::Waits(paint) => self.pending.clone_from(paint),
            PaintChange::Remembers => {
                if let Some(p) = self.pending.take() {
                    self.remember(&p);
                }
            }
        }
    }
}

/// A change of a [`PaintMemory`].
#[derive(Clone, Debug)]
enum PaintChange {
    /// The paint is remembered.
    Applies(Paint),
    /// The paint waits in place of the one that waited.
    Waits(Option<Paint>),
    /// The paint that waits is remembered and waits no longer.
    Remembers,
}

/// What a cancel of undo groups needs to take back the paints applied in them and no others, kept while a group is open
/// ([`Session::paints_outside_groups`]).
#[derive(Clone, Debug)]
pub(crate) struct GroupPaints {
    /// The values from before the first of the groups.
    before: PaintMemory,
    /// The changes since then, each with the document ([`DocState::uid`]) whose undo group it was made in. `None` is
    /// outside every open group. Changes without an effect on any result are left out, so many edits in a group keep no
    /// more solid colors than Recent Colors does.
    changes: Vec<(Option<u64>, PaintChange)>,
}

impl GroupPaints {
    /// Adds a change made in `group`.
    fn add(&mut self, group: Option<u64>, change: PaintChange) {
        match change {
            PaintChange::Applies(p) => self.add_applied(group, p),
            PaintChange::Waits(paint) => {
                self.changes.pop_if(|(of, last)| group.is_none_or(|uid| *of == Some(uid)) && matches!(last, PaintChange::Waits(_)));
                if paint.is_some() || !self.nothing_waits() {
                    self.changes.push((group, PaintChange::Waits(paint)));
                }
            }
            PaintChange::Remembers => {
                if self.nothing_waits() {
                    return;
                }
                let waits = self.changes.pop_if(|(of, last)| group.is_none_or(|uid| *of == Some(uid)) && matches!(last, PaintChange::Waits(Some(_))));
                match waits {
                    Some((of, PaintChange::Waits(Some(p)))) if self.nothing_waits() => self.add_applied(of, p),
                    waits => {
                        self.changes.extend(waits);
                        self.changes.push((group, PaintChange::Remembers));
                    }
                }
            }
        }
    }

    /// Adds a remembered paint, in place of an equal color, or of a gradient for a gradient, that `group` applied since a
    /// paint last waited. Of the group's colors since then, only as many as Recent Colors shows are kept.
    fn add_applied(&mut self, group: Option<u64>, p: Paint) {
        let start = self.changes.iter().rposition(|(_, change)| !matches!(change, PaintChange::Applies(_))).map_or(0, |at| at + 1);
        let mut colors = vec![];
        for at in (start..self.changes.len()).rev() {
            let (of, PaintChange::Applies(earlier)) = &self.changes[at] else { continue };
            if *of != group {
                continue;
            }
            let replaced = match (earlier, &p) {
                (Paint::Solid { color: earlier, .. }, Paint::Solid { color, .. }) => {
                    colors.push(at);
                    earlier == color
                }
                (Paint::Gradient(_), Paint::Gradient(_)) => true,
                _ => false,
            };
            if replaced {
                self.changes.remove(at);
                colors.clear();
                break;
            }
        }
        if colors.len() >= Session::RECENT_MAX
            && let Some(oldest) = colors.pop()
        {
            self.changes.remove(oldest);
        }
        if matches!(p, Paint::Solid { .. } | Paint::Gradient(_)) {
            self.changes.push((group, PaintChange::Applies(p)));
        }
    }

    /// Whether no paint waits after the changes, whichever groups are canceled.
    fn nothing_waits(&self) -> bool {
        match self.changes.iter().rev().find(|(_, change)| !matches!(change, PaintChange::Applies(_))) {
            Some((group, change)) => group.is_none() && matches!(change, PaintChange::Waits(None) | PaintChange::Remembers),
            None => self.before.pending.is_none(),
        }
    }

    /// Makes the paints of the groups that `closed` accepts stay after a cancel of other groups. They are added again, so a
    /// color that was also applied outside the groups is kept once.
    fn leave_groups(&mut self, closed: impl Fn(u64) -> bool) {
        for (group, change) in std::mem::take(&mut self.changes) {
            self.add(group.filter(|uid| !closed(*uid)), change);
        }
    }

    /// Takes out the paints of the groups of the documents `canceled`, and gives the values without them.
    fn without_groups(&mut self, canceled: &[u64]) -> PaintMemory {
        self.changes.retain(|(group, _)| group.is_none_or(|uid| !canceled.contains(&uid)));
        let mut left = self.before.clone();
        for (_, change) in &self.changes {
            left.change(change);
        }
        left
    }
}

/// Makes a solid color the last color and the newest recent color, and a gradient the last gradient.
fn remember(p: &Paint, last_solid: &mut Color, last_gradient: &mut GradientPaint, recent_colors: &mut Vec<Color>) {
    match p {
        Paint::Solid { color, .. } => {
            *last_solid = *color;
            recent_colors.retain(|c| c != color);
            recent_colors.insert(0, *color);
            recent_colors.truncate(Session::RECENT_MAX);
        }
        Paint::Gradient(g) => *last_gradient = (**g).clone(),
        Paint::None | Paint::Pattern { .. } => {}
    }
}

/// Whether `st` has an undo group open whose cancel takes back the paints applied in it. The group that a scope or a
/// command opened for its own edits ([`crate::UndoGroup::own_step`]) is not one.
pub(crate) fn groups_paints(st: &DocState) -> bool {
    st.undo_group.as_ref().is_some_and(|g| !g.own_step)
}

/// The character styles in a byte range, with both ends rounded down as in a paint edit.
pub(super) fn character_styles(runs: &[TextRun], start: usize, end: usize) -> impl Iterator<Item = (usize, &CharStyle)> {
    let mut offset = 0;
    runs.iter().filter_map(move |run| {
        let at = |byte: usize| vectorcraft_text::edit::floor_char(&run.text, byte.saturating_sub(offset));
        let first = at(start);
        let selected = (first < at(end)).then_some((offset + first, &run.style));
        offset += run.text.len();
        selected
    })
}

/// The styles of the characters `scope` ([`Session::proxy_text_selection`]) selects, in text order,
/// each with its type object: every frame's text after Select All in threaded text.
pub(super) fn selected_character_styles(
    doc: &Document,
    (id, start, end, story): (NodeId, usize, usize, bool),
) -> Vec<(NodeId, usize, &vectorcraft_doc::TextObject, &CharStyle)> {
    let story = if story { super::threads::story_of(doc, id) } else { vec![] };
    let (frames, start, end) = if story.is_empty() { (std::slice::from_ref(&id), start, end) } else { (story.as_slice(), 0, usize::MAX) };
    frames
        .iter()
        .filter_map(|&frame| match &doc.node(frame)?.kind {
            NodeKind::Text(text) => Some((frame, &**text)),
            _ => None,
        })
        .flat_map(|(id, text)| character_styles(&text.runs, start, end).map(move |(byte, style)| (id, byte, text, style)))
        .collect()
}

/// The fill or stroke a proxy shows for `n`. Whole text uses its first nonempty run when its
/// characters supply the paint. Empty text uses its insertion paint.
pub(crate) fn proxy_paint(n: &Node, stroke: bool, item: Option<usize>) -> Paint {
    match n.proxy_paint_only(stroke, item) {
        Some(p) => p.clone(),
        // Type without runs shows the default character style.
        None if matches!(n.kind, NodeKind::Text(_)) => {
            let st = CharStyle::default();
            if stroke { st.stroke } else { st.fill }
        }
        None => Paint::None,
    }
}

/// The owner's matching row, or its topmost row of the kind when the matching row is missing.
pub(super) fn active_paint_source<'a>(owner: &'a Node, first: &Appearance, index: usize, stroke: bool) -> Option<(&'a Node, Option<usize>)> {
    if !owner.appearance.items.iter().any(|it| it.is_fill() != stroke) {
        return None;
    }
    let row = aligned_row(first, &owner.appearance, index);
    Some((owner, owner.appearance.item_of_kind(Some(row), !stroke)))
}

/// Each paint that counts toward a mixed proxy without an active Appearance row.
pub(super) fn compared_paints(n: &Node, stroke: bool) -> impl Iterator<Item = Paint> + '_ {
    let text = match &n.kind {
        NodeKind::Text(text) if stroke || n.extras().colorize.is_none() => Some(text),
        _ => None,
    };
    let mut paints =
        text.into_iter().flat_map(|text| text.proxy_styles()).map(move |style| if stroke { &style.stroke } else { &style.fill }).peekable();
    let fallback = paints.peek().is_none().then(|| proxy_paint(n, stroke, None));
    paints.cloned().chain(fallback)
}

/// Do two paints look the same in a proxy? Solid colours compare without their swatch link and
/// gradients without their per-object geometry.
fn same_in_proxy(a: &Paint, b: &Paint) -> bool {
    match (a, b) {
        (Paint::Solid { color: x, .. }, Paint::Solid { color: y, .. }) => x == y,
        (Paint::Gradient(x), Paint::Gradient(y)) => x.gradient == y.gradient,
        _ => a == b,
    }
}

fn paints_differ(mut paints: impl Iterator<Item = Paint>) -> bool {
    paints.next().is_some_and(|first| paints.any(|paint| !same_in_proxy(&first, &paint)))
}

/// Does `n` stand for its contents in the proxies? Groups, layers and blends ([`stands_for_contents`])
/// do, and so do other containers inside them (`top` false). A compound path or compound shape does
/// not: it is one object, which paints its members with its own appearance.
pub(super) fn expands(n: &Node, top: bool) -> bool {
    !owns_members_appearance(n) && (stands_for_contents(n) || (!top && n.is_container()))
}

/// The objects whose paints the proxies show for a selected `n` (a selected member of a compound path
/// or compound shape gives its [`appearance_owner`] here), the ones the paint commands change
/// ([`leaf_targets`]): `n`, or its contents when it [`expands`]. A Live Paint group stands for its
/// faces in the fill proxy (`stroke` false) and for its edges in the stroke proxy, the parts a fill
/// or a stroke given to it changes ([`live_paint_parts_skipped`]).
pub(crate) fn painted<'a>(n: &'a Node, top: bool, stroke: bool, out: &mut Vec<&'a Node>) {
    // A ruler guide has no paints.
    if n.is_ruler_guide() {
        return;
    }
    if is_live_paint(n) {
        out.extend(if stroke { edges(n) } else { faces(n) }.into_iter().map(|part| &**part));
        return;
    }
    if expands(n, top) {
        n.children().into_iter().flatten().for_each(|c| painted(c, false, stroke, out));
    } else {
        out.push(n);
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how many fills [`SelectionPaints`] read or took out on this thread.
    pub(crate) static PAINTS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many stroke weights [`SelectionPaints`] read or took out on this thread.
    pub(crate) static WEIGHTS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The objects that reading objects `ids` meets, one item each ([`SelectionPaints::reads_no_more_than`]):
/// each id, and the contents of a group, a layer, a blend, a Live Paint group or a container inside
/// one, as [`painted`] expands them. An id with no object and a ruler guide count once each. A type
/// object counts once for each of its runs, since the stroke weights are read run by run.
struct Reads<'a> {
    doc: &'a Document,
    ids: std::slice::Iter<'a, NodeId>,
    /// The contents not counted yet of the objects met, innermost last.
    left: Vec<std::slice::Iter<'a, std::sync::Arc<Node>>>,
    /// The runs not counted yet of the type object met last.
    runs: usize,
}

impl<'a> Reads<'a> {
    fn new(doc: &'a Document, ids: &'a [NodeId]) -> Self {
        Self { doc, ids: ids.iter(), left: vec![], runs: 0 }
    }
}

impl Iterator for Reads<'_> {
    type Item = ();

    fn next(&mut self) -> Option<()> {
        if self.runs > 0 {
            self.runs -= 1;
            return Some(());
        }
        loop {
            let (n, top) = match self.left.last_mut() {
                Some(contents) => match contents.next() {
                    Some(c) => (&**c, false),
                    None => {
                        self.left.pop();
                        continue;
                    }
                },
                None => match self.doc.node(*self.ids.next()?) {
                    Some(n) => (appearance_owner(self.doc, n), true),
                    None => return Some(()),
                },
            };
            // A ruler guide has no paints, but reading meets it, so it counts once.
            if n.is_ruler_guide() {
                return Some(());
            }
            // A Live Paint group is a group too, so it expands without looking for its parts.
            if let Some(contents) = n.children().filter(|_| expands(n, top)) {
                self.left.push(contents.iter());
            }
            if let NodeKind::Text(t) = &n.kind {
                self.runs = t.runs.len().saturating_sub(1);
            }
            return Some(());
        }
    }
}

/// What the proxies read from selected objects: the first fill, stroke and stroke weight met, and
/// whether another one differs ([`DocState::proxy_mixed`] without an active Appearance item or
/// picked mesh points, and [`DocState::proxy_weight_mixed`]), and whether an object lies in a
/// Live Paint group or may hold a gradient mesh. The objects added to a selection are read with
/// [`SelectionPaints::add`], and the objects taken out of it with [`SelectionPaints::remove`].
#[derive(Clone, Debug, Default)]
pub(crate) struct SelectionPaints {
    fill: Tally<Paint>,
    stroke: Tally<Paint>,
    weight: Tally<f64>,
    /// The objects that are a face or edge of a Live Paint group, or lie inside one
    /// ([`live_paint_covered`]).
    in_live_paint: usize,
    /// The objects that are a gradient mesh or a container ([`Session::fill_mesh_points`]).
    may_hold_mesh: usize,
}

/// The first value met, how many of the values met are the same as it, and how many were met.
#[derive(Clone, Debug)]
struct Tally<T> {
    first: Option<T>,
    same: usize,
    all: usize,
}

impl<T> Default for Tally<T> {
    fn default() -> Self {
        Self { first: None, same: 0, all: 0 }
    }
}

impl<T> Tally<T> {
    fn add(&mut self, value: T, same: impl Fn(&T, &T) -> bool) {
        self.all += 1;
        match &self.first {
            Some(f) if same(f, &value) => self.same += 1,
            Some(_) => {}
            None => (self.first, self.same) = (Some(value), 1),
        }
    }
    /// Take out a value met before. → false when the values left must be met again to know which
    /// differ: every value the same as the first one is gone, and others are left.
    fn remove(&mut self, value: &T, same: impl Fn(&T, &T) -> bool) -> bool {
        let Some(f) = &self.first else { return false };
        if self.all == 0 {
            return false;
        }
        self.all -= 1;
        if same(f, value) {
            self.same = self.same.saturating_sub(1);
        }
        if self.same == 0 {
            self.first = None;
            return self.all == 0;
        }
        true
    }
    fn mixed(&self) -> bool {
        self.same < self.all
    }
}

impl SelectionPaints {
    /// Read objects `ids` of `doc`.
    pub(crate) fn of(doc: &Document, ids: &[NodeId]) -> Self {
        let mut p = Self::default();
        p.add(doc, ids);
        p
    }

    /// Do the fills differ?
    pub(crate) fn fill_mixed(&self) -> bool {
        self.fill.mixed()
    }

    /// Do the strokes differ?
    pub(crate) fn stroke_mixed(&self) -> bool {
        self.stroke.mixed()
    }

    /// Do the stroke weights differ?
    pub(crate) fn weight_mixed(&self) -> bool {
        self.weight.mixed()
    }

    /// Is an object a face or edge of a Live Paint group, or inside one?
    pub(crate) fn in_live_paint(&self) -> bool {
        self.in_live_paint > 0
    }

    /// Is an object a gradient mesh or a container?
    pub(crate) fn may_hold_mesh(&self) -> bool {
        self.may_hold_mesh > 0
    }

    /// Does reading objects `ids` of `doc` meet no more objects than reading objects `others`?
    /// Each id counts once, and a group, a layer, a blend, a Live Paint group or a container inside one
    /// also counts its contents, as [`painted`] expands them. The two counts go up one object at a
    /// time in turn and stop when either side runs out, so the check meets at most twice as many
    /// objects as the smaller side holds.
    pub(crate) fn reads_no_more_than(doc: &Document, ids: &[NodeId], others: &[NodeId]) -> bool {
        let (mut these, mut those) = (Reads::new(doc, ids), Reads::new(doc, others));
        loop {
            if these.next().is_none() {
                return true;
            }
            if those.next().is_none() {
                return false;
            }
        }
    }

    /// Read objects `ids` of `doc` too: ids that are not read yet, each named once.
    pub(crate) fn add(&mut self, doc: &Document, ids: &[NodeId]) {
        self.each(doc, ids, true);
    }

    /// Take out objects `ids` of `doc`, read before in the same document: ids that are read, each
    /// named once. → false when the objects left must be read again ([`Tally::remove`]); the
    /// paints are then wrong.
    pub(crate) fn remove(&mut self, doc: &Document, ids: &[NodeId]) -> bool {
        self.each(doc, ids, false)
    }

    /// [`Self::add`] (`add`) or [`Self::remove`].
    fn each(&mut self, doc: &Document, ids: &[NodeId], add: bool) -> bool {
        let mut ok = true;
        let mut meet = |tally: &mut Tally<Paint>, value: Paint| {
            if add {
                tally.add(value, same_in_proxy);
            } else {
                ok &= tally.remove(&value, same_in_proxy);
            }
        };
        // As in `proxy_mixed_with`: every node with one of the ids, in tree order. Each selected member
        // of a compound counts the compound's paints once, so one that leaves takes out only its own.
        let (mut fills, mut strokes) = (vec![], vec![]);
        for n in doc.nodes_in_order(ids.iter().copied()) {
            let n = appearance_owner(doc, n);
            painted(n, true, false, &mut fills);
            painted(n, true, true, &mut strokes);
        }
        #[cfg(test)]
        PAINTS_READ.with(|c| c.set(c.get() + fills.len()));
        for n in fills {
            compared_paints(n, false).for_each(|paint| meet(&mut self.fill, paint));
        }
        for n in strokes {
            compared_paints(n, true).for_each(|paint| meet(&mut self.stroke, paint));
        }
        // As in `proxy_weight_mixed`: the node each id names.
        let step = |count: &mut usize, yes: bool| {
            if yes {
                *count = if add { *count + 1 } else { count.saturating_sub(1) };
            }
        };
        let mut seen = std::collections::HashSet::new();
        for id in ids.iter().filter(|id| seen.insert(**id)) {
            let Some(n) = doc.node(*id) else { continue };
            step(&mut self.in_live_paint, in_live_paint(doc, *id));
            step(&mut self.may_hold_mesh, matches!(n.kind, NodeKind::Mesh(_)) || n.is_container());
            let mut nodes = vec![];
            painted(appearance_owner(doc, n), true, true, &mut nodes);
            for n in nodes {
                let widths: Vec<f64> = match &n.kind {
                    NodeKind::Text(t) => proxy_text_strokes(t).map(|s| s.width).collect(),
                    _ => n.appearance.stroke().map(|s| s.width).into_iter().collect(),
                };
                #[cfg(test)]
                WEIGHTS_READ.with(|c| c.set(c.get() + widths.len()));
                for w in widths {
                    if add {
                        self.weight.add(w, |a, b| a == b);
                    } else {
                        ok &= self.weight.remove(&w, |a, b| a == b);
                    }
                }
            }
        }
        ok
    }
}

impl DocState {
    /// Whether the selected objects' fills and strokes differ as the proxies show them (a "?"
    /// proxy; a group whose contents differ counts). `item` (the Appearance panel's active item)
    /// stands for the proxy of its kind, as in [`Session::proxy_paints`]. With an active row, the
    /// targeted object contributes its own row, or each selected object contributes its matching
    /// or topmost row of that kind. A group with no row of that kind contributes the paints of its
    /// contents. The selected objects are found through the id
    /// cache ([`vectorcraft_doc::Document::nodes_in_order`]); a large selection takes one walk
    /// of the document, so callers that ask every frame cache it by revision.
    pub fn proxy_mixed(&self, item: Option<usize>) -> (bool, bool) {
        self.proxy_mixed_with(item, &[])
    }

    /// [`DocState::proxy_mixed`] with the gradient mesh points a solid fill color recolors
    /// (`points`, see [`Session::fill_mesh_points`]). When comparing fills without an active row or
    /// falling back to painted contents beside one, a mesh counts with the colors of its picked
    /// points instead of its fill. Type paths compare their active row of each kind when every target has it.
    fn proxy_mixed_with(&self, item: Option<usize>, points: &[(NodeId, Vec<usize>)]) -> (bool, bool) {
        if self.selection.is_empty() {
            return (false, false);
        }
        if self.selection.symbol_part.is_some() {
            return (false, false);
        }
        // Selected type paths compare their own fills and strokes.
        if self.selection.is_type_paths() {
            let shapes: Vec<Node> = self.selection.objects.iter().filter_map(|id| super::typepath::shape_of(self.doc.node(*id)?)).collect();
            let differ = |stroke: bool| {
                let item = item.filter(|i| shapes.iter().all(|n| n.appearance.item_of_kind(Some(*i), !stroke).is_some()));
                shapes.windows(2).any(|w| !same_in_proxy(&proxy_paint(&w[0], stroke, item), &proxy_paint(&w[1], stroke, item)))
            };
            return (differ(false), differ(true));
        }
        let mut subjects = item.into_iter().flat_map(|_| self.appearance_selection());
        let first = subjects.next();
        let active = |stroke: bool| first.and_then(|f| f.appearance.item_of_kind(item, !stroke).map(|index| (&*f.appearance, index)));
        let (active_fill, active_stroke) = (active(false), active(true));
        let targeted = self.selection.target.is_some();
        let owners: std::collections::HashSet<_> = first.into_iter().chain(subjects).map(|node| node.id).collect();
        let (mut selected, mut fills, mut strokes) = (vec![], vec![], vec![]);
        // The faces and edges of the selected Live Paint groups (or of those inside selected groups): selected as well,
        // they count with their group's.
        let covered = self.selection_live_paint_covered(&self.selection.objects);
        // Every node with a selected id, in tree order: a repeated id (a damaged file) counts at each
        // place it appears.
        for n in self.doc.nodes_in_order(self.selection.objects.iter().copied()) {
            #[cfg(test)]
            tests::note_gathered();
            if !targeted && (active_fill.is_some() || active_stroke.is_some()) {
                let owner = super::appearance::selected_appearance_owner(self, n);
                if owners.contains(&owner.id) {
                    selected.push(owner);
                }
            }
            if covered.contains(&n.id) {
                continue;
            }
            let n = appearance_owner(&self.doc, n);
            if active_fill.is_none() {
                painted(n, true, false, &mut fills);
            }
            if active_stroke.is_none() {
                painted(n, true, true, &mut strokes);
            }
        }
        let differ = |stroke: bool| {
            let active = if stroke { active_stroke } else { active_fill };
            let points = if stroke { &[] } else { points };
            let top_paints = |n| {
                let picked = picked_paints(n, points);
                let compared = picked.is_empty().then(|| compared_paints(n, stroke));
                picked.into_iter().chain(compared.into_iter().flatten())
            };
            let Some((row_stack, index)) = active else {
                let set = if stroke { &strokes } else { &fills };
                return paints_differ(set.iter().copied().flat_map(top_paints));
            };
            let set = if targeted { first.as_slice() } else { &selected };
            let mut seen = std::collections::HashSet::new();
            paints_differ(set.iter().flat_map(|&n| {
                let owner = super::appearance::selected_appearance_owner(self, n);
                if !seen.insert(std::ptr::from_ref(owner)) {
                    return vec![];
                }
                if let Some((source, row)) = active_paint_source(owner, row_stack, index, stroke) {
                    return vec![proxy_paint(source, stroke, row)];
                }
                let mut nodes = vec![];
                painted(appearance_owner(&self.doc, n), true, stroke, &mut nodes);
                nodes.into_iter().flat_map(top_paints).collect()
            }))
        };
        (differ(false), differ(true))
    }

    /// The object of a dynamic symbol instance's art selected with Direct Selection
    /// ([`vectorcraft_doc::Selection::symbol_part`]), with the instance's own appearance changes
    /// applied, in the symbol's coordinates. `None` without one.
    pub(crate) fn selected_symbol_part(&self) -> Option<Node> {
        let sp = self.selection.symbol_part.as_ref()?;
        let inst = self.doc.node(sp.instance)?;
        let NodeKind::SymbolInstance { symbol, .. } = &inst.kind else { return None };
        let sym = self.doc.symbols.iter().find(|s| s.name == *symbol)?;
        let art = vectorcraft_doc::symbol_overrides::dynamic_art(&sym.art, inst);
        vectorcraft_doc::symbol_overrides::part(&art, &sp.path).cloned()
    }
}

/// The id of tool `t`, or of the tool its armed pick switches back to, when that tool paints with
/// the chosen fill or stroke ([`painting_tool_of`]).
fn painter_of(t: &dyn vectorcraft_tools::Tool) -> Option<&'static str> {
    let of = |id: &str| painting_tool_of(id, false).or_else(|| painting_tool_of(id, true));
    of(t.id()).or_else(|| t.returns_to().and_then(of))
}

impl Session {
    /// The tool that lent the active tool (a Cmd+click) when it paints with the chosen colors, or
    /// the Eyedropper armed for such a tool did ([`painter_of`]).
    pub(crate) fn lent_by_painter(&self) -> Option<&'static str> {
        self.lender.as_deref().and_then(painter_of)
    }

    /// Do the fill proxy (the stroke proxy, with `stroke`), and the fill (stroke) commands that
    /// name no objects, stand for the color the active tool paints with ([`painting_tool_of`]: the
    /// Live Paint Bucket's fill and stroke, the Shape Builder's fill)? They do while such a tool is
    /// active, while a Cmd+click with it uses the Selection tool, and while the Eyedropper samples
    /// into that color for the Fill and Stroke popover's eyedropper, or into a stop of its gradient
    /// for the Gradient panel's, up to and including the sample its click takes before it switches
    /// back to that tool.
    pub fn tool_paints(&self, stroke: bool) -> bool {
        self.painting_tool(stroke).is_some()
    }

    /// The id of the tool whose fill (or stroke, `stroke`) the proxy stands for
    /// ([`Session::tool_paints`]); None when it stands for the selection's.
    pub(crate) fn painting_tool(&self, stroke: bool) -> Option<&'static str> {
        let of =
            |t: &dyn vectorcraft_tools::Tool| painting_tool_of(t.id(), stroke).or_else(|| t.returns_to().and_then(|id| painting_tool_of(id, stroke)));
        // A Cmd+click lends the Selection tool to such a tool, or to the Eyedropper armed for it.
        self.back_to_painter
            .and_then(|id| painting_tool_of(id, stroke))
            .or_else(|| of(self.tool.as_ref()))
            .or_else(|| self.lender.as_deref().and_then(of))
    }

    /// The tool the active tool's armed one-shot pick switches back to after its click
    /// ([`vectorcraft_tools::Tool::returns_to`]).
    pub fn tool_returns_to(&self) -> Option<String> {
        self.tool.returns_to().map(str::to_string)
    }

    /// [`DocState::proxy_mixed`] of the active document for the Appearance panel's active item.
    /// A gradient mesh with points picked ([`Session::fill_mesh_points`]) counts with their colors.
    /// A proxy that stands for the color the active tool paints with ([`Session::tool_paints`]) is
    /// not mixed ([`Session::proxy_source`]). With characters selected by the Type tool, only the
    /// selected characters count.
    pub fn proxy_mixed(&self) -> (bool, bool) {
        self.proxy_mixed_with_tally(None)
    }

    /// Use a whole-object tally when available, with selected characters overriding each applicable paint.
    pub(crate) fn proxy_mixed_with_tally(&self, paints: Option<&SelectionPaints>) -> (bool, bool) {
        if self.tool_paints(false) && self.tool_paints(true) {
            return (false, false);
        }
        let [characters_fill, characters_stroke] = self.selected_character_paints();
        let (fill, stroke) = if characters_fill.is_some() && characters_stroke.is_some() {
            (false, false)
        } else if let Some(paints) = paints {
            (paints.fill_mixed(), paints.stroke_mixed())
        } else {
            self.active().map_or((false, false), |st| st.proxy_mixed_with(self.appearance_item(), &self.fill_mesh_points()))
        };
        let fill = characters_fill.map_or(fill, |(_, mixed)| mixed);
        let stroke = characters_stroke.map_or(stroke, |(_, mixed)| mixed);
        (fill && !self.tool_paints(false), stroke && !self.tool_paints(true))
    }

    /// Whether the fill proxy (the stroke proxy, with `stroke`) shows the paint of everything that a
    /// fill (stroke) command naming no objects would paint, swatch link and tint included. No
    /// characters may be selected with the Type tool. When an edit targets characters rather than
    /// an Appearance row, every run must match, since the proxy shows only the first run's paint.
    pub fn proxy_shows_all(&self, stroke: bool) -> bool {
        if self.tool_paints(stroke) {
            return true;
        }
        if self.proxy_text_selection().is_some() {
            return false;
        }
        let Some(st) = self.active() else { return true };
        if st.selection.symbol_part.is_some() {
            return st.selected_symbol_part().is_some_and(|n| runs_share_paint(&n, stroke));
        }
        let cmd = if stroke { "paint.setStroke" } else { "paint.setFill" };
        let params = json!({});
        let Ok(paths) = super::typepath::targets(self, &params) else { return false };
        if !paths.is_empty() {
            let Ok(item) = super::typepath::item(self, &params, &paths, !stroke, cmd) else { return false };
            let (fill, line) = self.proxy_paints();
            let shown = if stroke { line } else { fill };
            return paths
                .iter()
                .all(|id| st.doc.node(*id).and_then(super::typepath::shape_of).is_some_and(|n| proxy_paint(&n, stroke, item) == shown));
        }
        let Ok(item) = item_target(self, &params, cmd) else { return false };
        let item = item.of_kind(self, !stroke);
        let Ok(selected) = item.targets_for(self, &params, !stroke) else { return false };
        let ids = super::graph::paint_targets(&st.doc, &selected);
        let (fill, line) = self.proxy_paints();
        let shown = if stroke { line } else { fill };
        let points = self.fill_mesh_points();
        // Resolve aligned rows just as the paint command does. A text target without the row
        // takes the paint on every character, even when the first selected object has that row.
        ids.iter().zip(item.each_target(self, &ids)).all(|(id, target)| {
            let (Some(n), Some(target)) = (st.doc.node(*id), target) else { return false };
            let Ok(index) = target.resolve(&n.appearance, !stroke, cmd) else { return false };
            if index.is_none() && !runs_share_paint(n, stroke) {
                return false;
            }
            let paints = if !stroke && index.is_none() { picked_paints(n, &points) } else { vec![] };
            if paints.is_empty() { proxy_paint(n, stroke, index) == shown } else { paints.into_iter().all(|p| p == shown) }
        })
    }
}

/// Whether every character takes the complete paint shown by the first run's proxy.
fn runs_share_paint(n: &Node, stroke: bool) -> bool {
    match &n.kind {
        NodeKind::Text(t) => {
            let mut paints = t.runs.iter().map(|r| if stroke { &r.style.stroke } else { &r.style.fill });
            paints.next().is_none_or(|first| paints.all(|p| p == first))
        }
        _ => true,
    }
}

fn proxies(s: &mut Session, _: &Value) -> Result<Value> {
    let (fill, stroke) = s.proxy_paints();
    let (fill_mixed, stroke_mixed) = s.proxy_mixed();
    // As transparency.info answers an opacity: a percentage to two places.
    let percent = |o: Option<f32>| o.map(|o| (f64::from(o) * 10_000.0).round() / 100.0);
    Ok(json!({
        "fill": fill, "stroke": stroke, "fillActive": s.fill_active, "fillMixed": fill_mixed, "strokeMixed": stroke_mixed,
        "fillOpacity": percent(s.proxy_opacity(false)), "strokeOpacity": percent(s.proxy_opacity(true)),
    }))
}

/// `stroke` param, defaulting to the proxy that is in front.
fn stroke_param(s: &Session, p: &Value, cmd: &str) -> Result<bool> {
    switch_or(p, "stroke", !s.fill_active, cmd)
}

/// Error unless `p` gives `keepModel` as true or false, or leaves it out ("`keepModel` must
/// be true or false"). [`paint_from`] calls it first, and each command whose params text lists
/// `keepModel` calls it before it changes anything.
pub(crate) fn check_keep_model(p: &Value, cmd: &str) -> Result<()> {
    check_switches(p, &["keepModel"], cmd)
}

/// The model a document stores RGB colours in, with the color settings that convert them.
#[derive(Clone)]
pub(crate) struct StoreIn {
    model: vectorcraft_color::cms::Model,
    cms: std::sync::Arc<vectorcraft_color::cms::Cms>,
}

impl StoreIn {
    /// For the document `d`: its color mode's model and the working settings with its own profiles
    /// ([`super::colormgmt::doc_cms`]). `None` in an RGB document.
    pub(crate) fn document(d: &Document) -> Option<Self> {
        (d.color_mode != vectorcraft_doc::ColorMode::Rgb).then(|| Self { model: d.color_mode.model(), cms: super::colormgmt::doc_cms(d) })
    }

    /// The color settings the colors convert through.
    pub(crate) fn cms(&self) -> &std::sync::Arc<vectorcraft_color::cms::Cms> {
        &self.cms
    }
}

/// The color settings colors given to a command convert through: the working settings with the
/// profiles of the document in front ([`super::colormgmt::doc_cms`]), or the active settings with
/// no document open.
pub(crate) fn front_cms(s: &Session) -> std::sync::Arc<vectorcraft_color::cms::Cms> {
    s.active().map_or_else(vectorcraft_color::cms::active, |d| super::colormgmt::doc_cms(&d.doc))
}

/// What RGB colours given in `p` are stored as: the model of the document in front in a CMYK
/// document, through that document's color settings (`None` in an RGB one, or with `keepModel`).
pub(super) fn new_color_model(s: &Session, p: &Value) -> Option<StoreIn> {
    if bool_or(p, "keepModel", false) {
        return None;
    }
    StoreIn::document(&s.active()?.doc)
}

/// `c` in the model of `to` ([`new_color_model`]) when it is an RGB color, converted through its
/// color settings (the working spaces with the document's own profiles, and their intent) as
/// Document Color Mode converts it. Other colors are returned as given.
pub(crate) fn stored_color(to: Option<&StoreIn>, c: Color) -> Color {
    match (c, to) {
        (Color::Rgb { .. }, Some(t)) => t.cms.convert(&c, t.model, t.cms.settings().intent),
        _ => c,
    }
}

/// A color given in `p` as the document stores it: an RGB color in a CMYK document (without
/// `keepModel`) becomes CMYK through the color settings ([`stored_color`]).
pub(crate) fn new_color(s: &Session, p: &Value, c: Color) -> Color {
    stored_color(new_color_model(s, p).as_ref(), c)
}

/// The swatch `p` names, or `None` when it leaves `swatch` out or gives null. Any other value, such
/// as `5`, is an error: "`swatch` must be a string".
pub(crate) fn swatch_name<'a>(p: &'a Value, cmd: &str) -> Result<Option<&'a str>> {
    match p.get("swatch") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(name)) => Ok(Some(name)),
        Some(_) => Err(bad(cmd, "`swatch` must be a string")),
    }
}

/// Whether `p`, whose `swatch` passed [`swatch_name`], names a swatch: null names none.
pub(crate) fn names_swatch(p: &Value) -> bool {
    p.get("swatch").is_some_and(|v| !v.is_null())
}

/// Whether `p` names a pattern with `pattern`: null names none.
pub(crate) fn names_pattern(p: &Value) -> bool {
    p.get("pattern").is_some_and(|v| !v.is_null())
}

/// How many of `swatch`, `gradient` and `pattern` the params `p` give; null counts as not given.
pub(super) fn named_paint_count(p: &Value) -> usize {
    ["swatch", "gradient", "pattern"].into_iter().filter(|k| p.get(*k).is_some_and(|v| !v.is_null())).count()
}

/// `paint`, given by the params `p`, as a graph keeps it for all of its labels of a kind: without a
/// placement in the document, which each label drawn again would read in its own text space. A
/// gradient has the aspect ratio and focal point it has on one label ([`super::gradient::paint_for_each`]).
pub(super) fn label_paint(paint: &Paint, p: &Value) -> Paint {
    match paint {
        Paint::Pattern { pattern, .. } if names_pattern(p) => vectorcraft_doc::pattern::pattern_paint(pattern),
        _ => super::gradient::paint_for_each(paint, p),
    }
}

/// The key of a paint `p` gives besides `pattern`: `swatch`, `color`, `gradient` or `none`. A null
/// gives no paint, and neither does a `none` of false.
fn paint_beside_pattern(p: &Value) -> Option<&'static str> {
    ["swatch", "color", "gradient", "none"]
        .into_iter()
        .find(|k| p.get(*k).is_some_and(|v| !v.is_null() && (*k != "none" || *v != Value::Bool(false))))
}

/// Is `m` a pattern placement that draws: finite, with a finite inverse?
pub(crate) fn can_be_undone(m: Affine) -> bool {
    m.is_finite() && m.determinant().is_normal() && m.inverse().is_finite()
}

/// The pattern paint `p` names with `pattern`, placed by its `patternMatrix` (the pattern's own
/// coordinates to document coordinates; the identity when it is left out), or `None` when it leaves
/// `pattern` out or gives null. A `pattern` that is not a string or that the document does not have,
/// one next to another paint ([`paint_beside_pattern`]) or a `tint`, a `patternMatrix` without a
/// `pattern`, and one that is not six numbers of a transformation that can be undone are errors.
fn named_pattern(s: &Session, p: &Value) -> Result<Option<Paint>> {
    let matrix = super::given(p, "patternMatrix");
    let Some(name) = p.get("pattern").filter(|v| !v.is_null()) else {
        return if matrix.is_some() { Err(bad("paint", "`patternMatrix` goes with a `pattern`")) } else { Ok(None) };
    };
    let name = name.as_str().ok_or_else(|| bad("paint", "`pattern` must be a string"))?;
    if let Some(other) = paint_beside_pattern(p) {
        return Err(bad("paint", format!("give `{other}` or `pattern`, not both")));
    }
    if super::given(p, "tint").is_some() {
        return Err(bad("paint", "`tint` applies to global and spot colours"));
    }
    if s.doc()?.doc.pattern(name).is_none() {
        return Err(bad("paint", format!("no pattern `{name}`")));
    }
    let xf = match matrix {
        None => Affine::IDENTITY,
        Some(m) => finite_numbers::<6>(m)
            .map(Affine::new)
            .filter(|m| can_be_undone(*m))
            .ok_or_else(|| bad("paint", "`patternMatrix` must be [a, b, c, d, e, f], the numbers of a transformation that can be undone"))?,
    };
    Ok(Some(Paint::Pattern { pattern: name.to_string(), xf }))
}

/// Parse a paint from params (color / none / swatch / pattern / gradient). None = no paint given: no
/// color, no gradient, no swatch or pattern name and no `none` of true. A color or gradient (its
/// stops and freeform points) given in RGB takes the document's color model ([`new_color_model`]),
/// converted through the color settings. A `none` or `keepModel` other than true or false is an
/// error, and so is a `swatch` that is neither a string nor null ([`swatch_name`]) or a bad
/// `pattern` or `patternMatrix` ([`named_pattern`]), also next to another paint.
pub(crate) fn paint_from(s: &Session, p: &Value) -> Result<Option<Paint>> {
    check_keep_model(p, "paint")?;
    let swatch = swatch_name(p, "paint")?;
    let model = new_color_model(s, p);
    let new_color = |c: Color| stored_color(model.as_ref(), c);
    let pattern = named_pattern(s, p)?;
    if switch_or(p, "none", false, "paint")? {
        return Ok(Some(Paint::None));
    }
    if pattern.is_some() {
        return Ok(pattern);
    }
    if let Some(name) = swatch {
        let d = &s.doc()?.doc;
        let tint = tint_param(p, "paint")?;
        let no_tint = || bad("paint", "`tint` applies to global and spot colours");
        // A pattern definition works as its swatch even without a swatch entry.
        if d.swatch(name).is_none() && d.pattern(name).is_some() {
            return if tint.is_some() { Err(no_tint()) } else { Ok(Some(vectorcraft_doc::pattern::pattern_paint(name))) };
        }
        let sw = d.swatch(name).ok_or_else(|| EngineError::Other(format!("no swatch `{name}`")))?;
        return match &sw.paint {
            Paint::Solid { .. } => swatch_solid(d, name, tint).map(Some).map_err(|e| bad("paint", e)),
            _ if tint.is_some() => Err(no_tint()),
            Paint::Gradient(g) => Ok(Some(Paint::Gradient(Box::new(GradientPaint { swatch: Some(name.to_string()), ..(**g).clone() })))),
            other => Ok(Some(other.clone())),
        };
    }
    if let Some(g) = p.get("gradient") {
        check_numbers(g, &["angle"], "paint")?;
        // A stop naming a process swatch keeps the swatch's model.
        let stored = super::gradient::stop_colors(s, p, g);
        let g = super::gradient::link_stops(&s.doc()?.doc, g).map_err(|e| bad("paint", e))?;
        let mut gp = super::gradient::parse_gradient(&super::gradient::with_stored_stops(&g, &Paint::None, &stored)).map_err(|e| bad("paint", e))?;
        if g.get("stops").is_none() {
            // The default stops, white to black.
            gp.gradient.stops.iter_mut().for_each(|st| st.color = new_color(st.color));
        }
        if let Some(f) = &mut gp.freeform {
            f.points.iter_mut().for_each(|pt| pt.color = new_color(pt.color));
        }
        return Ok(Some(Paint::Gradient(Box::new(gp))));
    }
    if let Some(c) = p.get("color") {
        let c = color_value(c).ok_or_else(|| bad("paint", format!("bad color {c}")))?;
        return Ok(Some(Paint::solid(new_color(c))));
    }
    Ok(None)
}

/// The `tint` param (a percentage) as 0..1. A number outside 0 to 100 is an error, except in a saved
/// step, where the nearest end is used as when it was recorded.
pub(crate) fn tint_param(p: &Value, cmd: &str) -> Result<Option<f32>> {
    let Some(v) = super::given(p, "tint") else { return Ok(None) };
    let tint = v.as_f64().ok_or_else(|| bad(cmd, "`tint` must be a number (%)"))?;
    tint_percent(tint).map(Some).ok_or_else(|| bad(cmd, format!("`tint` must be from 0 to 100, not {tint}")))
}

/// The tint `percent` as 0..1; `None` when it is outside 0 to 100, except in a saved step, where the
/// nearest end is used.
pub(crate) fn tint_percent(percent: f64) -> Option<f32> {
    ((0.0..=100.0).contains(&percent) || super::is_reading_saved_step()).then(|| (percent / 100.0).clamp(0.0, 1.0) as f32)
}

/// The solid paint colour swatch `name` applies at `tint` (0..1): a global or spot colour links to
/// itself (default 100%), a tint swatch to its base (default: its own tint), a process colour is
/// just its colour (it has no tints).
pub(crate) fn swatch_solid(d: &Document, name: &str, tint: Option<f32>) -> std::result::Result<Paint, String> {
    let sw = d.swatch(name).ok_or_else(|| format!("no swatch `{name}`"))?;
    if sw.paint.color().is_none() {
        return Err(format!("`{name}` isn't a colour swatch"));
    }
    match (d.swatch_link(name), tint) {
        (Some((base, own)), _) => match d.tint_paint(&base, tint.unwrap_or(own)) {
            Some(paint) => Ok(paint),
            None if tint.is_some() && !super::is_reading_saved_step() => {
                Err(format!("`{name}` takes no tint: its base swatch `{base}` is not in the document"))
            }
            // A tint swatch whose base is gone keeps its colour.
            None => Ok(sw.paint.clone()),
        },
        (None, None) => Ok(sw.paint.clone()),
        (None, Some(_)) => Err(format!("`{name}` is a process colour: tints apply to global and spot colours")),
    }
}

/// An error when `p` gives a `tint` without a `swatch`, or either is of the wrong kind. A saved step
/// with such a `tint` plays without it.
pub(super) fn check_tint(p: &Value, cmd: &str) -> Result<()> {
    let swatch = swatch_name(p, cmd)?;
    if swatch.is_none() && super::is_reading_saved_step() {
        return Ok(());
    }
    if tint_param(p, cmd)?.is_some() && swatch.is_none() {
        return Err(bad(cmd, "`tint` goes with a global or spot `swatch`"));
    }
    Ok(())
}

/// Whether `paint`, which the params `p` give, is a gradient with a `dither` of its own, which a
/// stroke refuses. As `paint.editGradient`: a `dither` given applies to gradient fills only. A
/// gradient swatch (named) keeps its own dither; `"swatch": null` names none.
pub(super) fn gives_dither(paint: Option<&Paint>, p: &Value) -> bool {
    matches!(paint, Some(Paint::Gradient(g)) if g.gradient.dither) && !names_swatch(p)
}

fn set_paint(s: &mut Session, p: &Value, fill: bool) -> Result<Value> {
    let cmd = if fill { "paint.setFill" } else { "paint.setStroke" };
    check_tint(p, cmd)?;
    check_keep_model(p, cmd)?;
    let opacity = opacity_param(p, cmd)?;
    let paint = paint_from(s, p)?;
    if switch_or(p, "fitGradient", false, cmd)? && (p.get("gradient").is_none() || names_swatch(p) || !matches!(paint, Some(Paint::Gradient(_)))) {
        return Err(bad(cmd, "`fitGradient` requires a `gradient`"));
    }
    if paint.is_none() && opacity.is_none() {
        return Err(bad(cmd, "give color, none, swatch, gradient, pattern or opacity"));
    }
    if !fill && gives_dither(paint.as_ref(), p) {
        return Err(bad(cmd, "`dither` applies to gradient fills (paint.setFill)"));
    }
    apply_paint_opacity(s, p, paint, opacity, fill, true)
}

/// The `opacity` param of `paint.setFill`, `paint.setStroke` and `color.format` (a percentage) as
/// 0..1; `None` when it is left out.
pub(crate) fn opacity_param(p: &Value, cmd: &str) -> Result<Option<f32>> {
    match super::given(p, "opacity") {
        None => Ok(None),
        Some(v) => match v.as_f64() {
            Some(o) if (0.0..=100.0).contains(&o) => Ok(Some((o / 100.0) as f32)),
            _ => Err(bad(cmd, "`opacity` must be a number from 0 to 100")),
        },
    }
}

/// Whether `p` gives `key`, excluding the nulls omitted during saved-step replay.
fn names(p: &Value, key: &str) -> bool {
    super::given(p, key).is_some()
}

/// The error for an `opacity` that would go to type characters, which have no opacity of their own.
fn characters_have_no_opacity(cmd: &str) -> EngineError {
    bad(cmd, "type characters have no opacity of their own: add a fill or stroke with the Appearance panel's Add New Fill or Add New Stroke")
}

/// An error when the pattern `paint` that `p` names has no place on the type whose characters the Type tool has
/// selected ([`check_run_pattern`]): in any frame of a story after Select All.
fn check_characters_place(s: &Session, p: &Value, paint: &Paint) -> Result<()> {
    let Some((id, _, _)) = super::textedit::selected_range(s).filter(|(_, a, b)| a != b) else { return Ok(()) };
    let story = super::textedit::editing_story(s);
    let frames = if story.is_empty() { vec![id] } else { story };
    let d = &s.doc()?.doc;
    for frame in frames {
        if let Some(NodeKind::Text(t)) = d.node(frame).map(|n| &n.kind) {
            check_run_pattern(paint, p, t.xf)?;
        }
    }
    Ok(())
}

/// [`apply_paint`] on the proxy named by `stroke` (default: the active one), focusing it.
fn apply_to_proxy(s: &mut Session, p: &Value, paint: Paint, cmd: &str) -> Result<Value> {
    let fill = !stroke_param(s, p, cmd)?;
    apply_paint_opacity(s, p, Some(paint), None, fill, true)
}

/// Set the fill (or stroke) of the targets of `p` (the `item` and `ids` params, see
/// `paint.setFill`) and of the defaults for new art, focus its proxy unless `focus` is false, and
/// remember the paint. Replies `{objects}`: how many objects took the paint.
pub(crate) fn apply_paint(s: &mut Session, p: &Value, paint: Paint, fill: bool) -> Result<Value> {
    apply_paint_opacity(s, p, Some(paint), None, fill, false)
}

pub(crate) fn object_only(s: &mut Session, p: &Value, cmd: &str, run: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
    if !switch_or(p, "objectOnly", false, cmd)? {
        return run(s);
    }
    if (!names(p, "ids") && !names(p, "id")) || asks_defaults_only(p) {
        return Err(bad(cmd, "objectOnly needs ids or id and cannot be combined with defaultsOnly"));
    }
    let kept = (s.paint.clone(), s.fill_active, s.last_solid, s.last_gradient.clone(), s.recent_colors.clone());
    let waiting = s.waiting_paint();
    let steps = s.weight_steps_mut().map(|steps| *steps);
    let result = run(s);
    if let (Some(steps), Some(now)) = (steps, s.weight_steps_mut()) {
        *now = steps;
    }
    (s.paint, s.fill_active, s.last_solid, s.last_gradient, s.recent_colors) = kept;
    s.put_back_waiting_paint(waiting);
    if result.is_ok() {
        s.note_defaults_only();
    }
    result
}

fn has_type_path_paint(s: &Session, rows: &std::collections::HashMap<NodeId, Option<usize>>, fill: bool) -> bool {
    let Ok(state) = s.doc() else { return false };
    rows.iter().any(|(&id, &index)| {
        state.doc.node(id).and_then(super::typepath::shape_of).is_some_and(|shape| shape.appearance.paint_at(index, fill).is_some())
    })
}

/// Fit a captured gradient on the picked symbol part's own bounds.
fn place_picked_symbol_paint(part: Option<&Node>, paint: &Paint, p: &Value, fill: bool) -> Result<Paint> {
    match part {
        Some(part) if p["fitGradient"] == true && !matches!(part.kind, NodeKind::Text(_)) => {
            let bounds = if fill { part.geometric_bounds() } else { super::gradient::new_stroke_bounds(part, paint) };
            Ok(place_paint(paint, p, bounds))
        }
        _ => super::brushsym::placed_on_part(part, paint.clone(), p, fill),
    }
}

/// [`apply_paint`] with `paint` optional, which also sets the `opacity` (0..1) of the fill (or
/// stroke) item each target takes it on, in the same undo step: the picked gradient mesh points'
/// own opacity for a fill (with no paint or a solid color), nothing on a target without that item.
/// The opacity alone changes neither the defaults for new art nor the remembered colors; with New
/// Art Has Basic Appearance off, new art copies the first selected object's appearance after any
/// command, its opacity included. An opacity that would go only to type
/// characters, to an object selected in a symbol instance, or to no target at all is an error.
/// A selection span places a gradient once on the targeted object or type path paint bounds.
/// An opacity-only type path edit counts only paths with a row that takes the opacity.
/// `note_points` notes the mesh points it goes to in the journal entry, for a command that takes
/// `meshPoints` ([`fill_points`]).
fn apply_paint_opacity(s: &mut Session, p: &Value, paint: Option<Paint>, opacity: Option<f32>, fill: bool, note_points: bool) -> Result<Value> {
    let cmd = if fill { "paint.setFill" } else { "paint.setStroke" };
    let recorded = super::typepath::recorded_targets(s, p, cmd)?;
    let for_tool = if recorded.is_some() { None } else { tool_color_params(s, p, cmd, !fill)? };
    let p = for_tool.as_ref().unwrap_or(p);
    // A bad `target` or `aligned` is refused for every kind of target: selected characters take
    // the paint before `item_target` reads either.
    super::appearance::aligned(p, cmd)?;
    super::appearance::targets_contents(p)?;
    let focus = switch_or(p, "focus", true, cmd)?;
    // An opacity alone places no gradient, so `span` may only be "object" with it.
    let span = spans_targets(p, paint.as_ref().unwrap_or(&Paint::None)).map_err(|e| bad(cmd, e))?;
    // Characters selected with the Type tool take the paint, not the whole type object (#1063). A
    // null `ids` or `id` names no object during replay, as `given_nodes` reads it.
    let recorded_rows = recorded.as_ref().map(|ids| super::typepath::row_items(s, p, ids, fill, cmd)).transpose()?;
    if let Some(rows) = &recorded_rows
        && opacity.is_some()
        && paint.is_none()
        && !has_type_path_paint(s, rows, fill)
    {
        return Err(bad(cmd, "no target has that fill or stroke to take the opacity"));
    }
    if recorded.is_some() && super::edit::typing_in_progress(s) {
        s.set_tool_option("commitTyping", &Value::Bool(true));
        super::edit::settle_interaction(s)?;
    }
    let on_characters = recorded.is_none() && !names(p, "ids") && !names(p, "id") && p.get("item").is_none();
    check_mesh_point_targets(s, p, for_tool.is_some(), on_characters, cmd)?;
    // An opacity for the characters is refused before their typing session ends, so the session
    // and its undo step stay as they are.
    if on_characters && opacity.is_some() && super::textedit::selected_characters(s).is_some() {
        return Err(characters_have_no_opacity(cmd));
    }
    // So is a pattern that has no place on them.
    if on_characters && let Some(paint) = &paint {
        check_characters_place(s, p, paint)?;
    }
    if on_characters && let Some((id, a, b)) = super::textedit::editing_characters(s)? {
        let (Some(paint), None) = (paint, opacity) else { return Err(characters_have_no_opacity(cmd)) };
        // After Select All in threaded text, every frame's text takes it.
        let story = super::textedit::editing_story(s);
        let ranges: Vec<(NodeId, usize, usize)> =
            if story.is_empty() { vec![(id, a, b)] } else { story.iter().map(|f| (*f, 0, usize::MAX)).collect() };
        let ids: Vec<NodeId> = ranges.iter().map(|(f, _, _)| *f).collect();
        // When the type comes out as it was, the document and its undo history stay as they are.
        let before = s.doc()?.doc.clone();
        // The graph labels whose whole text takes the paint: a graph keeps it for their kind of label.
        let whole = super::gradient::wholly_selected(&before, &ranges);
        let outer_suppression = std::mem::replace(&mut s.suppress_step_subject, true);
        let edited = s.keeping_new_art_paints(if fill { "Fill Color" } else { "Stroke Color" }, |d| {
            for &(id, a, b) in &ranges {
                let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { return Err(EngineError::NoNode(id)) };
                let (xf, lb) = (t.xf, t.local_bounds());
                vectorcraft_text::edit::restyle_range(&mut t.runs, a, b, |st| {
                    if fill {
                        st.fill = place_run_paint(&keep_pattern_xf(&paint, p, Some(&st.fill)), p, xf, lb);
                    } else {
                        if !paint.is_none() {
                            run_stroke_weight(st);
                        }
                        let around = vectorcraft_doc::appearance::stroke_paint_bounds(lb, st.stroke_width);
                        st.stroke = place_run_paint(&keep_pattern_xf(&paint, p, Some(&st.stroke)), p, xf, around);
                    }
                });
                super::typecmd::refresh_bounds(t);
            }
            let labels = super::graph::capture_label_styles(d, &whole, &|st| {
                if fill {
                    st.fill = label_paint(&paint, p);
                } else {
                    if !paint.is_none() {
                        run_stroke_weight(st);
                    }
                    st.stroke = label_paint(&paint, p);
                }
            });
            Ok(super::appearance::count_changed(d, &before, &ids) + usize::from(labels))
        });
        s.suppress_step_subject = outer_suppression;
        edited?;
        if focus {
            s.fill_active = fill;
        }
        s.remember_paint(&paint);
        return Ok(json!({"objects": ids.len()}));
    }
    // An object of a dynamic symbol instance's art selected with Direct Selection: that object's
    // fill or stroke changes for this instance only (solid, none, gradient or pattern).
    if recorded.is_none()
        && let Some((id, path)) = selected_part_target(s, p, cmd)?
    {
        let Some(paint) = paint.filter(|_| opacity.is_none()) else {
            return Err(bad(cmd, "an object selected in a symbol instance has no fill or stroke opacity of its own"));
        };
        let part = s.doc()?.selected_symbol_part();
        let placed = place_picked_symbol_paint(part.as_ref(), &paint, p, fill)?;
        super::brushsym::edit_part(s, id, &path, if fill { "Fill Color" } else { "Stroke Color" }, |o| {
            if fill {
                o.fill = Some(placed);
            } else {
                o.stroke = Some(placed);
            }
        })?;
        paint_new_art(s, &paint, p, fill);
        if focus {
            s.fill_active = fill;
        }
        s.remember_paint(&paint);
        return Ok(json!({"objects": 1}));
    }
    // The type paths selected with Direct Selection or Group Selection take the paint and the
    // opacity as a path's own fill or stroke does, and their characters keep theirs.
    let type_paths = match recorded {
        Some(ids) => ids,
        None if for_tool.is_none() => super::typepath::targets(s, p)?,
        None => vec![],
    };
    if !type_paths.is_empty() {
        let rows = match recorded_rows {
            Some(rows) => rows,
            None => super::typepath::row_items(s, p, &type_paths, fill, cmd)?,
        };
        let row = type_paths.first().and_then(|id| rows.get(id).copied().flatten());
        super::typepath::note_frame_edit(s, p, row, Some(!fill));
        if opacity.is_some() && paint.is_none() && !has_type_path_paint(s, &rows, fill) {
            return Err(bad(cmd, "no target has that fill or stroke to take the opacity"));
        }
        let paint = match paint {
            Some(paint) if span => {
                let d = &s.doc()?.doc;
                let bounds = type_paths.iter().filter_map(|id| {
                    let index = *rows.get(id)?;
                    let mut n = super::typepath::shape_of(d.node(*id)?)?;
                    if n.appearance.paint_at(index, fill).is_none() {
                        n.appearance.set_paint_at(index, fill, Paint::None);
                    }
                    if !fill {
                        restore_unpainted_stroke(&mut n.appearance, index, &paint);
                    }
                    item_paint_bounds(&n, index, fill)
                });
                Some(placed_across(bounds, paint.clone(), p))
            }
            paint => paint,
        };
        let label = match &paint {
            None => "Opacity",
            Some(_) if fill => "Fill Color",
            Some(_) => "Stroke Color",
        };
        let mut took_opacity = 0;
        super::typepath::edit(s, &type_paths, label, |ap, id, b| {
            let Some(&index) = rows.get(&id) else { return Ok(()) };
            if let Some(paint) = &paint {
                if ap.paint_at(index, fill).is_none() {
                    ap.set_paint_at(index, fill, Paint::None);
                }
                if !fill {
                    restore_unpainted_stroke(ap, index, paint);
                }
                let new_paint = keep_pattern_xf(paint, p, ap.paint_at(index, fill));
                let bounds = if fill { Some(b) } else { ap.stroke_at(index).map(|st| st.paint_bounds(b)) };
                ap.set_paint_at(index, fill, place_paint(&new_paint, p, bounds));
                if !fill
                    && paint.is_none()
                    && let Some(stroke) = ap.stroke_at_mut(index)
                {
                    // As on a path: a stroke without paint has no weight, and its other options stay.
                    stroke.width = 0.0;
                }
            }
            if let Some(o) = opacity {
                let item = if fill { ap.fill_at_mut(index).map(|f| &mut f.opacity) } else { ap.stroke_at_mut(index).map(|s| &mut s.opacity) };
                if let Some(item) = item {
                    *item = o;
                    took_opacity += 1;
                }
            }
            Ok(())
        })?;
        if focus {
            s.fill_active = fill;
        }
        if let Some(paint) = &paint {
            paint_new_art(s, paint, p, fill);
            s.remember_paint(paint);
        }
        return Ok(json!({"objects": if paint.is_some() { rows.len() } else { took_opacity }}));
    }
    // Resolve the requested targets before mutating defaults or the active proxy.
    let item = item_target(s, p, cmd)?.of_kind(s, fill);
    let selected = item.targets_for(s, p, fill)?;
    let ids = super::graph::paint_targets(&s.doc()?.doc, &selected);
    let of = super::appearance::reference_of(s, p, &ids, item, cmd)?;
    // An opacity has nothing to go to without targets; with a paint, the defaults then stay too.
    if opacity.is_some() && ids.is_empty() {
        return Err(bad(cmd, "select objects or give ids"));
    }
    let paint = match paint {
        Some(paint) if span => {
            // With a design's art, the gradient spans only the objects with a row equal to the art's, which take it. Each
            // object's box is that of the row it edits.
            let d = &s.doc()?.doc;
            let mut spanned = Vec::with_capacity(ids.len());
            for (id, it) in ids.iter().zip(item.per_target_of(s, of, &ids)) {
                let (Some(it), Some(n)) = (it, d.node(*id)) else { continue };
                spanned.push((*id, it.resolve(&n.appearance, fill, cmd)?));
            }
            let bounds = spanned.iter().filter_map(|(id, index)| {
                let n = d.node(*id)?;
                item_paint_bounds(n, *index, fill).or_else(|| n.geometric_bounds())
            });
            Some(placed_across(bounds, paint, p))
        }
        paint => paint,
    };
    // The gradient mesh points picked with the Mesh tool, Direct Selection or the Lasso: a solid
    // fill recolors just those points of their meshes (the proxies show them: `fill_mesh_points`),
    // and a fill opacity fades just them.
    let on_points = fill && item == ItemTarget::Top && matches!(paint, Some(Paint::Solid { .. }) | None);
    let mesh_points = fill_points(s, p, &ids, on_points, note_points, cmd)?;
    // Without `item`, unless the Appearance panel's active fill item takes the paint.
    let colorized = match &paint {
        Some(paint) if fill && p.get("item").is_none() && item == ItemTarget::Top => {
            colorized_images(&s.doc()?.doc, &ids, paint).map_err(|e| bad(cmd, e))?
        }
        _ => vec![],
    };
    let label = match paint {
        None => "Opacity",
        Some(_) if fill => "Fill Color",
        Some(_) => "Stroke Color",
    };
    // Each object whose appearance took the paint, with the row it went to, for the paint a graph stores for its series
    // (a series mark is a path, so it always has a row here).
    let written = std::cell::RefCell::new(Vec::new());
    // The type objects whose characters took the paint (no row targeted): only those change what a graph's labels keep
    // for their characters; a row edit is kept with the label's rows.
    let characters = std::cell::RefCell::new(Vec::new());
    // The targets that took the opacity, and whether one would have given it to its characters.
    let (took_opacity, characters_skipped) = (std::cell::RefCell::new(std::collections::BTreeSet::new()), std::cell::Cell::new(false));
    // The row each target took the opacity on, for what a graph keeps.
    let opacity_written = std::cell::RefCell::new(Vec::new());
    // The opacity masks that follow a target's snap to the pixel grid.
    let masks = std::cell::RefCell::new(vectorcraft_doc::TransformedMasks::default());
    let paint_one = |n: &mut Node, index: Option<usize>, paint: &Paint| -> Result<()> {
        if index.is_none() && matches!(n.kind, NodeKind::Text(_)) {
            characters.borrow_mut().push(n.id);
        }
        if index.is_none() && colorized.contains(&n.id) {
            let colorize = paint.color().map(|_| Box::new(paint.clone()));
            // Without a color the image has nothing to overprint, and a later color starts
            // knocking out.
            if colorize.is_none() {
                n.extras_mut().colorize_overprint = false;
            }
            n.extras_mut().colorize = colorize;
            return Ok(());
        }
        if index.is_none()
            && matches!(paint, Paint::Solid { .. })
            && let Some((_, points)) = mesh_points.iter().find(|(id, _)| *id == n.id)
            && let NodeKind::Mesh(m) = &mut n.kind
        {
            for i in points {
                if let Some(q) = m.points.get_mut(*i) {
                    q.set_paint(paint);
                }
            }
            return Ok(());
        }
        if index.is_none()
            && let NodeKind::Text(t) = &mut n.kind
        {
            let (xf, lb) = (t.xf, t.local_bounds());
            check_run_pattern(paint, p, xf)?;
            for r in &mut t.runs {
                if !fill && !paint.is_none() {
                    run_stroke_weight(&mut r.style);
                }
                let (cur, b) = run_paint_mut(r, !fill, lb);
                *cur = place_run_paint(&keep_pattern_xf(paint, p, Some(&*cur)), p, xf, b);
            }
            return Ok(());
        }
        // A missing top fill or stroke is created first: a new stroke's weight sizes the box its
        // gradient fits.
        if n.appearance.paint_at(index, fill).is_none() {
            n.appearance.set_paint_at(index, fill, Paint::None);
        }
        if !fill {
            restore_unpainted_stroke(&mut n.appearance, index, paint);
        }
        let new_paint = keep_pattern_xf(paint, p, n.appearance.paint_at(index, fill));
        let placed = place_paint(&new_paint, p, item_paint_bounds(n, index, fill));
        n.appearance.set_paint_at(index, fill, placed);
        if !fill
            && paint.is_none()
            && let Some(stroke) = n.appearance.stroke_at_mut(index)
        {
            // A stroke without paint has no weight; painting it again restores the 1 pt default.
            stroke.width = 0.0;
        }
        if !fill {
            super::object::snap_if_aligned_with(n, &mut masks.borrow_mut());
        }
        let at = match index {
            Some(_) => n.appearance.item_of_kind(index, fill),
            None => n.appearance.items.iter().rposition(|it| it.is_fill() == fill),
        };
        written.borrow_mut().extend(at.map(|at| (n.id, at)));
        Ok(())
    };
    // The opacity goes to what the paint went to: the picked mesh points, else the fill or stroke
    // item. Characters, and targets without that item, are left as they are.
    let opacity_one = |n: &mut Node, index: Option<usize>, o: f32| {
        if index.is_none() && matches!(n.kind, NodeKind::Text(_)) {
            characters_skipped.set(true);
            return;
        }
        if index.is_none()
            && let Some((_, points)) = mesh_points.iter().find(|(id, _)| *id == n.id)
            && let NodeKind::Mesh(m) = &mut n.kind
        {
            for i in points {
                if let Some(q) = m.points.get_mut(*i) {
                    q.opacity = o;
                    took_opacity.borrow_mut().insert(n.id);
                }
            }
            return;
        }
        let item =
            if fill { n.appearance.fill_at_mut(index).map(|f| &mut f.opacity) } else { n.appearance.stroke_at_mut(index).map(|s| &mut s.opacity) };
        if let Some(item) = item {
            *item = o;
            took_opacity.borrow_mut().insert(n.id);
            let at = index.or_else(|| n.appearance.items.iter().rposition(|it| it.is_fill() == fill));
            opacity_written.borrow_mut().extend(at.map(|at| (n.id, at)));
        }
    };
    // Picked mesh points can take the paint without changing the whole mesh.
    let outer_suppression = s.suppress_step_subject;
    s.suppress_step_subject |= !mesh_points.is_empty();
    // The objects counted: with a design's art, those with a row equal to the art's.
    let edited = edit_items_then(
        s,
        &ids,
        item,
        of,
        cmd,
        label,
        fill,
        |n, index| {
            if let Some(paint) = &paint {
                paint_one(n, index, paint)?;
            }
            if let Some(o) = opacity {
                opacity_one(n, index, o);
            }
            Ok(())
        },
        |before, d, changed| {
            // An opacity that no target took is an error, which also takes back the paint given with it.
            if opacity.is_some() && took_opacity.borrow().is_empty() {
                if characters_skipped.get() {
                    return Err(characters_have_no_opacity(cmd));
                }
                return Err(bad(cmd, "no target has that fill or stroke to take the opacity"));
            }
            // A graph keeps the opacity of a series mark's topmost visible fill and stroke for the whole series, and of a
            // graph line's, also when the object already showed it.
            let kept = opacity.is_some() && {
                let rows = opacity_written.borrow();
                let on = super::graph::RowWrites { opacity: true, ..super::graph::RowWrites::NONE };
                let (on_fill, on_stroke) = if fill { (on, super::graph::RowWrites::NONE) } else { (super::graph::RowWrites::NONE, on) };
                let marks = super::appearance::capture_series_changes(before, d, changed);
                let written = super::appearance::capture_series_opacity_writes(d, &rows);
                marks | written | super::graph::capture_line_row_writes(d, &rows, on_fill, on_stroke)
            };
            let Some(paint) = &paint else { return Ok(kept) };
            let series = super::appearance::capture_series_paint_writes(before, d, changed, &written.borrow());
            // A graph line keeps the paint written to it, also when it already showed it.
            let lines = super::graph::capture_line_paint_writes(d, &written.borrow());
            let labels = super::graph::capture_label_styles(d, &characters.borrow(), &|st| {
                if fill {
                    st.fill = label_paint(paint, p);
                } else {
                    if !paint.is_none() {
                        run_stroke_weight(st);
                    }
                    st.stroke = label_paint(paint, p);
                }
            });
            Ok(series || lines || labels || kept)
        },
    );
    s.suppress_step_subject = outer_suppression;
    let ids = edited?;
    if focus {
        s.fill_active = fill;
    }
    // Rejected edits leave the next shape's appearance and active proxy untouched.
    if let Some(paint) = &paint {
        paint_new_art(s, paint, p, fill);
        s.remember_paint(paint);
    }
    // An opacity alone counts only the targets that took it.
    let objects = if paint.is_none() { took_opacity.borrow().len() } else { ids.iter().collect::<std::collections::BTreeSet<_>>().len() };
    Ok(json!({"objects": objects}))
}

/// Does `p` name no `ids`, `id` or `item`?
fn names_no_target(p: &Value) -> bool {
    // Only replay omits null object targets; `item: null` names the object itself.
    !names(p, "ids") && !names(p, "id") && p.get("item").is_none()
}

/// Does the active tool paint with the chosen fill (or stroke, `stroke`: [`Session::tool_paints`],
/// the Live Paint Bucket's fill and stroke, the Shape Builder's fill), or does `p` give
/// `defaultsOnly: true`, while `p` names no `ids`, `id` or `item`? A fill, stroke or stroke weight
/// of that kind chosen then is what the tool paints with, so it goes to the defaults and the
/// selection keeps its paint.
pub(crate) fn for_tool(s: &Session, p: &Value, stroke: bool) -> bool {
    names_no_target(p) && (s.tool_paints(stroke) || asks_defaults_only(p))
}

/// Does `p` give `defaultsOnly: true`?
pub(crate) fn asks_defaults_only(p: &Value) -> bool {
    p.get("defaultsOnly") == Some(&Value::Bool(true))
}

/// `p` with `ids: []` (and without `defaultsOnly`) when [`for_tool`] for the fill (or stroke,
/// `stroke`): the paint goes to the defaults only. None otherwise. A bad `target` or `aligned` is
/// refused first, as it is when the selection takes the paint, and so is a `defaultsOnly` that is
/// not a bool or comes with `ids`, `id` or `item`. When the active tool routed the command, the
/// journal entry notes `defaultsOnly: true`, so replaying it with another tool active changes the
/// defaults only as well.
pub(crate) fn tool_color_params(s: &mut Session, p: &Value, cmd: &str, stroke: bool) -> Result<Option<Value>> {
    let only = switch_or(p, "defaultsOnly", false, cmd)?;
    if only && !names_no_target(p) {
        return Err(bad(cmd, "`defaultsOnly` cannot be combined with `ids`, `id` or `item`"));
    }
    // `typePaths` without a target is refused here, before the defaults or selected characters take the paint.
    if super::typepath::names_type_paths(p)? {
        super::typepath::named_targets(s, p)?;
    }
    if !for_tool(s, p, stroke) {
        return Ok(None);
    }
    super::appearance::aligned(p, cmd)?;
    super::appearance::targets_contents(p)?;
    if !only {
        s.note_journal("defaultsOnly", json!(true));
    }
    s.note_defaults_only();
    let mut v = p.as_object().cloned().unwrap_or_default();
    v.remove("defaultsOnly");
    v.insert("ids".into(), json!([]));
    Ok(Some(Value::Object(v)))
}

/// The kind of gradient `p` of a gradient command (`cmd`) edits when the active tool can paint
/// with it: the kind `stroke` names, else the proxy in front's when the tool paints with it, else
/// the kind `p` edits on the selection (the Appearance panel's active row's).
pub(crate) fn tool_gradient_kind(s: &Session, p: &Value, cmd: &str) -> Result<bool> {
    check_switches(p, &["stroke"], cmd)?;
    // A tool that paints with both kinds (the Live Paint Bucket), or with neither, needs no kind.
    Ok(if s.tool_paints(false) == s.tool_paints(true) || p.get("stroke").is_some_and(Value::is_boolean) {
        p.get("stroke").and_then(Value::as_bool).unwrap_or(!s.fill_active)
    } else if s.tool_paints(!s.fill_active) {
        !s.fill_active
    } else {
        // Omit null object targets only during replay, as `for_tool` does.
        let mut q = p.clone();
        if let Some(o) = q.as_object_mut() {
            o.retain(|k, _| !matches!(k.as_str(), "ids" | "id") || super::given(p, k).is_some());
        }
        super::appearance::edits_stroke(s, &q, item_target(s, &q, cmd)?, !s.fill_active, cmd)?
    })
}

/// [`tool_color_params`] for `paint.editGradient` or `gradient.presets.apply` (`cmd`), for the kind
/// [`tool_gradient_kind`] gives. The params name that kind as their `stroke` when `p` gives none,
/// since the selection's Appearance row no longer picks it.
pub(crate) fn tool_gradient_params(s: &mut Session, p: &Value, cmd: &str) -> Result<Option<Value>> {
    let stroke = tool_gradient_kind(s, p, cmd)?;
    Ok(tool_color_params(s, p, cmd, stroke)?.map(|mut v| {
        if p.get("stroke").is_none_or(Value::is_null) {
            v["stroke"] = json!(stroke);
        }
        v
    }))
}

/// Whether the paint commands that `cmd` runs with params of its own for the fill (or the stroke,
/// `stroke`) change only the defaults: `p` gives `defaultsOnly: true`, or the active tool paints
/// with that kind ([`Session::tool_paints`]), which the journal entry of `cmd` notes for a replay.
pub(crate) fn defaults_only(s: &mut Session, p: &Value, cmd: &str, stroke: bool) -> Result<bool> {
    if switch_or(p, "defaultsOnly", false, cmd)? {
        s.note_defaults_only();
        return Ok(true);
    }
    let tool = s.tool_paints(stroke);
    if tool {
        s.note_journal("defaultsOnly", json!(true));
        s.note_defaults_only();
    }
    Ok(tool)
}

impl Session {
    /// Keep the current selection from replacing the paint defaults after this command
    /// ([`Session::inherit_new_art`]). In a batch, mark the step as choosing or keeping its
    /// defaults. Capture the selection's appearance only when inheritance is active.
    pub(crate) fn note_defaults_only(&mut self) {
        self.note_paint_defaults(false);
    }

    fn note_paint_defaults(&mut self, characters: bool) {
        let inherits = !self.prefs.new_art_basic && !(self.tool_paints(false) && self.tool_paints(true));
        let source = if inherits { self.new_art_source() } else { None };
        if let Some(stash) = &mut self.batch_stash {
            stash.noted = true;
            if characters {
                stash.characters_edited = true;
            } else {
                stash.chosen = Some(source.clone());
            }
        }
        self.defaults_only_ran = Some(source);
    }

    /// Edit the selected characters while keeping the new-art paints from before the edit.
    pub(crate) fn keeping_new_art_paints(&mut self, label: &str, f: impl FnOnce(&mut Document) -> Result<usize>) -> Result<usize> {
        let inherits = !self.prefs.new_art_basic;
        if inherits && self.batch_stash.as_ref().is_some_and(|stash| stash.ordinary) {
            self.inherit_new_art();
        }
        let edited = super::overprint::edit_counted(self, label, f)?;
        if inherits {
            self.note_paint_defaults(true);
        }
        Ok(edited)
    }
}

/// `q` with `defaultsOnly: true` when `only` ([`defaults_only`]).
pub(crate) fn with_defaults_only(mut q: Value, only: bool) -> Value {
    if only && let Some(o) = q.as_object_mut() {
        o.insert("defaultsOnly".into(), json!(true));
    }
    q
}

/// Returns the Live Paint groups given or selected whole in `roots` or inside them, with the ids of
/// their faces and edges, found where [`leaf_targets`] finds the objects a paint command changes.
/// Roots map through [`appearance_owner`], so a Live Paint group in a compound path or compound shape
/// is left out; with `contents`, for an edit of the contents of the roots themselves
/// ([`super::contents_targets`]), they do not. A given or selected object other than a group, layer
/// or blend (whose key objects are searched) is painted as one object, and a Live Paint group among
/// another one's hidden sources is left out too, as is the art of graph designs drawn in graph series.
fn live_paint_groups(d: &Document, roots: &[NodeId], contents: bool) -> Vec<(NodeId, Vec<NodeId>, Vec<NodeId>)> {
    fn find<'a>(n: &'a Node, top: bool, out: &mut Vec<&'a Node>) {
        if is_live_paint(n) {
            out.push(n);
        } else if (stands_for_contents(n) || !top) && !n.is_compound_shape() && !matches!(n.kind, NodeKind::Compound { .. }) {
            n.children().into_iter().flatten().for_each(|c| find(c, false, out));
        }
    }
    let mut found = vec![];
    for n in roots.iter().filter_map(|r| d.node(*r)) {
        find(if contents { n } else { appearance_owner(d, n) }, true, &mut found);
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|g| seen.insert(g.id));
    let kept: std::collections::HashSet<NodeId> = super::appearance::drop_design_art(d, found.iter().map(|g| g.id).collect()).into_iter().collect();
    let ids = |parts: Vec<&std::sync::Arc<Node>>| parts.into_iter().map(|part| part.id).collect();
    found.into_iter().filter(|g| kept.contains(&g.id)).map(|g| (g.id, ids(faces(g)), ids(edges(g)))).collect()
}

/// Every object inside the Live Paint groups `groups` (faces, edges and the hidden source paths).
fn inside_live_paint(d: &Document, groups: &[(NodeId, Vec<NodeId>, Vec<NodeId>)]) -> std::collections::HashSet<NodeId> {
    let mut out = std::collections::HashSet::new();
    for n in groups.iter().filter_map(|(g, _, _)| d.node(*g)) {
        n.walk(&mut |c| {
            if c.id != n.id {
                out.insert(c.id);
            }
        });
    }
    out
}

/// The objects inside the Live Paint groups in `roots` (or inside them) that a fill (`fill`) or a
/// stroke given to the whole group leaves as they are: a fill paints the group's faces only, and a
/// stroke its edges only. Their edges (faces) and hidden source paths are left out.
pub(crate) fn live_paint_parts_skipped(d: &Document, roots: &[NodeId], fill: bool) -> std::collections::HashSet<NodeId> {
    parts_skipped_in(d, &live_paint_groups(d, roots, false), fill)
}

/// [`live_paint_parts_skipped`] of an edit of the contents of `roots` themselves.
pub(crate) fn live_paint_contents_skipped(d: &Document, roots: &[NodeId], fill: bool) -> std::collections::HashSet<NodeId> {
    parts_skipped_in(d, &live_paint_groups(d, roots, true), fill)
}

/// The objects inside Live Paint groups `groups` that a fill (`fill`) or stroke given to them leaves
/// as they are.
fn parts_skipped_in(d: &Document, groups: &[(NodeId, Vec<NodeId>, Vec<NodeId>)], fill: bool) -> std::collections::HashSet<NodeId> {
    let mut out = inside_live_paint(d, groups);
    for (_, faces, edges) in groups {
        for id in if fill { faces } else { edges } {
            out.remove(id);
        }
    }
    out
}

/// Faces, edges and the other objects (the hidden source paths) of Live Paint groups.
pub(crate) type LivePaintParts = (std::collections::HashSet<NodeId>, std::collections::HashSet<NodeId>, std::collections::HashSet<NodeId>);

/// The faces, the edges and the hidden source paths of the Live Paint groups in `roots` (or inside them),
/// found as [`live_paint_contents_skipped`] finds them.
pub(crate) fn live_paint_split(d: &Document, roots: &[NodeId]) -> LivePaintParts {
    let groups = live_paint_groups(d, roots, true);
    let mut hidden = inside_live_paint(d, &groups);
    let (mut faces, mut edges) = (std::collections::HashSet::new(), std::collections::HashSet::new());
    for (_, f, e) in &groups {
        faces.extend(f.iter().copied());
        edges.extend(e.iter().copied());
    }
    hidden.retain(|id| !faces.contains(id) && !edges.contains(id));
    (faces, edges, hidden)
}

/// The faces and edges in `selected` whose Live Paint group is selected too, itself or inside another selected
/// object: they count with their group, wherever they are in `selected`. The groups are looked for only when an
/// object in `selected` is inside a Live Paint group. In a compound they all stand for the compound
/// ([`appearance_owner`]), so none counts with its group.
pub(crate) fn live_paint_covered(d: &Document, selected: &[NodeId]) -> std::collections::HashSet<NodeId> {
    if !selected.iter().any(|id| in_live_paint(d, *id)) {
        return std::collections::HashSet::new();
    }
    live_paint_groups(d, selected, false).into_iter().flat_map(|(_, faces, edges)| faces.into_iter().chain(edges)).collect()
}

/// Is `id` inside a Live Paint group (one of the groups around it is one)?
fn in_live_paint(d: &Document, id: NodeId) -> bool {
    d.ancestry(id).is_some_and(|up| up.iter().rev().skip(1).filter_map(|a| d.node(*a)).any(is_live_paint))
}

impl DocState {
    /// [`live_paint_covered`] for `ids`, the selected objects or the selection's subjects: none
    /// when the [`SelectionPaints`] of the selection say no selected object is in a Live Paint group,
    /// else as [`DocState::live_paint_covered_kept`] keeps it for this version of the document.
    pub(crate) fn selection_live_paint_covered(&self, ids: &[NodeId]) -> std::collections::HashSet<NodeId> {
        if self.selection_paints().is_some_and(|p| !p.in_live_paint()) {
            return std::collections::HashSet::new();
        }
        self.live_paint_covered_kept(ids)
    }
}

/// The instance whose object is selected with Direct Selection, and that object's path
/// ([`super::brushsym::selected_paint_part`]), when `p` names no `ids`, `id` or `item`: the paint
/// commands then change that object. A bad `target` or `aligned` is refused as it is for any other
/// selection, and so is a nested symbol instance, which takes no fill or stroke here.
fn selected_part_target(s: &Session, p: &Value, cmd: &str) -> Result<Option<(NodeId, Vec<u32>)>> {
    if names(p, "ids") || names(p, "id") || p.get("item").is_some() {
        return Ok(None);
    }
    let part = super::brushsym::selected_paint_part(s)?;
    if part.is_some() {
        item_target(s, p, cmd)?;
    }
    Ok(part)
}

/// Can Invert / Complement recolour `paint` on an object of a dynamic symbol instance's art selected
/// with Direct Selection? A solid color or none can; a gradient or pattern cannot (one override
/// holds one paint, and those commands recolour solid colours only).
pub(crate) fn part_takes(paint: &Paint) -> bool {
    matches!(paint, Paint::Solid { .. } | Paint::None)
}

/// Make `paint`, which the params `p` give, the fill or stroke of new art. New art takes an unplaced
/// gradient so that it fits the new object's own bounds, with the shape a swatch gives it, and a
/// painted stroke on art that had none gets the 1 pt default.
fn paint_new_art(s: &mut Session, paint: &Paint, p: &Value, fill: bool) {
    if !fill && !paint.is_none() && s.paint.stroke.is_none() && s.paint.stroke_width == 0.0 {
        s.paint.stroke_width = 1.0;
    }
    if let Paint::Gradient(gradient) = paint
        && gradient.geom.is_none()
        && p["fitGradient"] == true
    {
        let paint = place_paint(paint, p, Some(vectorcraft_doc::GraphicStyle::UNIT_BOX));
        choose_new_art(s, &paint, true, fill);
    } else {
        choose_new_art(s, paint, super::gradient::fits_as_swatch(p), fill);
    }
}

/// Choose `paint` as the fill or stroke of new art; `swatch`: it is a swatch, whose shape and
/// pattern placement each new object takes as it takes the swatch itself.
pub(super) fn choose_new_art(s: &mut Session, paint: &Paint, swatch: bool, fill: bool) {
    let (paint, place) = if swatch { super::gradient::swatch_for_new_art(paint) } else { (unplaced(paint), None) };
    s.paint.choose_placed(fill, paint, place);
}

/// Does `p` ask for `span: "selection"` (#2127)? Only an unplaced linear, radial, conic or
/// diamond gradient can span the targets. Freeform and contour paints use each object's shape.
fn spans_targets(p: &Value, paint: &Paint) -> std::result::Result<bool, String> {
    match super::given(p, "span") {
        None => return Ok(false),
        Some(Value::String(v)) if v == "object" => return Ok(false),
        Some(Value::String(v)) if v == "selection" => {}
        Some(v) => return Err(format!("span must be \"object\" or \"selection\", got {v}")),
    }
    let Paint::Gradient(g) = paint else { return Err("span: \"selection\" places a gradient: give `gradient`".into()) };
    if names_swatch(p) {
        return Err("span: \"selection\" places a `gradient`, not a swatch".into());
    }
    if p["fitGradient"] == true {
        return Err("`fitGradient` requires span: \"object\"".into());
    }
    if matches!(g.gradient.kind, vectorcraft_color::GradientKind::Freeform | vectorcraft_color::GradientKind::Contour) || g.freeform.is_some() {
        return Err("span: \"selection\" requires a linear, radial, conic or diamond gradient".into());
    }
    if g.geom.is_some() {
        return Err(
            "span: \"selection\" places the gradient itself: leave out `start` and `end` (they already place it in document coordinates)".into()
        );
    }
    Ok(true)
}

/// `paint` placed once on the union of finite `bounds`, at the gradient's angle and aspect.
/// Callers supply each targeted object's or type path's fill box or edited stroke's paint box,
/// so every target gets the same vector in document coordinates (#2127).
fn placed_across(bounds: impl Iterator<Item = craft_geom::Rect>, paint: Paint, p: &Value) -> Paint {
    let union = bounds.filter(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite())).reduce(|a, b| a.union(b));
    let (Some(union), Paint::Gradient(g)) = (union, &paint) else { return paint };
    // An `aspect` places a radial gradient on the box already; otherwise fit it there.
    match place_paint(&paint, p, Some(union)) {
        Paint::Gradient(placed) if placed.geom.is_some() => Paint::Gradient(placed),
        _ => {
            let geom = vectorcraft_color::GradientGeom::fit(g.gradient.kind, union, g.angle);
            Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..(**g).clone() }))
        }
    }
}

/// The images among `ids` that a fill of `paint` colorizes: grayscale and 1-bit images, for a solid
/// color (or none on a colorized image, which takes the color off). The color may be black, white,
/// a process color or a spot color; on an image with an alpha channel, only a spot color, black or
/// white, and other colors are an error. A colorized image that shows a preview that isn't
/// grayscale, such as a missing link's placeholder, takes a solid color as its new colorize paint;
/// while its paint is one an alpha channel allows, a process color is an error there too.
pub(crate) fn colorized_images(d: &Document, ids: &[NodeId], paint: &Paint) -> std::result::Result<Vec<NodeId>, String> {
    let mut out = vec![];
    for id in ids {
        let Some(n) = d.node(*id) else { continue };
        let NodeKind::Image(im) = &n.kind else { continue };
        // `none` takes a color off whatever the image's pixels have become since.
        if matches!(paint, Paint::None) && n.extras().colorize.is_some() {
            out.push(*id);
            continue;
        }
        // The Fill proxy shows such an image's colorize paint. Its pixels are not known until the
        // file is relinked: a process color replaces only a process color, which the image's
        // pixels already accepted, so a relink can't bring back an alpha channel under one.
        if matches!(paint, Paint::Solid { .. })
            && let Some(old) = n.extras().colorize.as_deref()
            && d.image_blob(im).is_some_and(|b| !b.takes_colorize())
        {
            if !colorizes_transparency(d, paint) && colorizes_transparency(d, old) {
                return Err(PROCESS_ON_TRANSPARENCY.into());
            }
            out.push(*id);
            continue;
        }
        // A color-masked image is colorized as it shows: its masked pixels, which have an alpha
        // channel.
        let Some(gray) = d.image_blob(&d.shown_image(n, im)).and_then(|b| b.gray_source()) else { continue };
        match paint {
            // Without a color, `none` goes to the image's fill item.
            Paint::None => continue,
            Paint::Solid { .. } => {
                if gray.alpha && !colorizes_transparency(d, paint) {
                    return Err(PROCESS_ON_TRANSPARENCY.into());
                }
            }
            _ => continue,
        }
        out.push(*id);
    }
    Ok(out)
}

/// The message for a process color on a grayscale image with an alpha channel.
pub(super) const PROCESS_ON_TRANSPARENCY: &str =
    "a process color can't colorize a grayscale image with transparency: use a spot color, black or white";

/// An error when an image with an alpha channel in `d` (its art, opacity masks, symbols, graph
/// designs and pattern tiles) is colorized with a color that [`colorizes_transparency`] refuses,
/// as a swatch edit that turns a spot color into a process color or recolors a process swatch
/// can leave one.
pub(super) fn check_colorized(d: &Document) -> std::result::Result<(), String> {
    let mut refused = false;
    let mut visit = |n: &Node| {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
            if !refused && gray_colorized_with_process(d, m).is_some_and(|g| g.alpha) {
                refused = true;
            }
        })
    };
    d.layers
        .iter()
        .chain(d.symbols.iter().map(|s| &s.art))
        .chain(d.graph_designs.iter().map(|g| &g.art))
        .chain(d.patterns.iter().flat_map(|p| &p.art))
        .for_each(|n| visit(n));
    if refused { Err(PROCESS_ON_TRANSPARENCY.into()) } else { Ok(()) }
}

/// [`check_colorized`] after an edit, when the document passed it before the edit (`was_ok`), so
/// an edit doesn't fail over an image it didn't change.
pub(super) fn check_colorized_kept(was_ok: bool, d: &Document) -> std::result::Result<(), String> {
    if was_ok { check_colorized(d) } else { Ok(()) }
}

/// Is `n` an image colorized with a color that [`colorizes_transparency`] refuses? When its pixels
/// are grayscale or 1-bit, they can't have an alpha channel.
pub(super) fn colorized_with_process(d: &Document, n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(_)) && n.extras().colorize.as_deref().is_some_and(|paint| !colorizes_transparency(d, paint))
}

/// How the pixels `n` shows are gray, when `n` is a grayscale or 1-bit image colorized with a
/// color that [`colorizes_transparency`] refuses ([`colorized_with_process`]).
pub(super) fn gray_colorized_with_process(d: &Document, n: &Node) -> Option<GraySource> {
    let NodeKind::Image(im) = &n.kind else { return None };
    if colorized_with_process(d, n) { d.image_blob(&d.shown_image(n, im)).and_then(|b| b.gray_source()) } else { None }
}

/// Is `e` the refusal of [`check_colorized`]?
pub(super) fn is_colorize_refusal(e: &EngineError) -> bool {
    e.to_string().contains(PROCESS_ON_TRANSPARENCY)
}

/// The active tool's picked points on the gradient meshes among `ids`, in range and ordered by mesh and point index.
fn picked_mesh_points(s: &Session, ids: &[NodeId]) -> Vec<(NodeId, Vec<usize>)> {
    let Some(st) = s.active() else { return vec![] };
    let Some(picked) = s.tool_mesh_points() else {
        return if s.tool_id() == "eyedropper" { eyedropper_mesh_points(s, &st.doc, ids) } else { vec![] };
    };
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .filter_map(|id| {
            let NodeKind::Mesh(mesh) = &st.doc.node(id)?.kind else { return None };
            let points: Vec<_> = picked.range((id, 0)..(id, mesh.points.len())).map(|(_, index)| *index).collect();
            (!points.is_empty()).then_some((id, points))
        })
        .collect()
}

/// The Eyedropper keeps the order of points carried over from its previous tool or supplied in its options.
fn eyedropper_mesh_points(s: &Session, doc: &Document, ids: &[NodeId]) -> Vec<(NodeId, Vec<usize>)> {
    let options = s.tool_options();
    let Some(points) = options.get("meshPoints") else { return vec![] };
    let mut out: Vec<(NodeId, Vec<usize>)> = vec![];
    for (id, index) in vectorcraft_tools::meshedit::points_of(points) {
        if !ids.contains(&id) || !matches!(doc.node(id).map(|n| &n.kind), Some(NodeKind::Mesh(mesh)) if index < mesh.points.len()) {
            continue;
        }
        match out.iter_mut().find(|(mesh, _)| *mesh == id) {
            Some((_, indices)) => indices.push(index),
            None => out.push((id, vec![index])),
        }
    }
    out
}

/// The picked gradient mesh points (see [`picked_mesh_points`]) when each of `ids` is a gradient
/// mesh with points picked: the Transparency panel's opacity is theirs then.
pub(crate) fn picked_mesh_points_of(s: &Session, ids: &[NodeId]) -> Option<Vec<(NodeId, Vec<usize>)>> {
    let v = picked_mesh_points(s, ids);
    (!ids.is_empty() && ids.iter().all(|id| v.iter().any(|(mesh, _)| mesh == id))).then_some(v)
}

/// Gradient meshes, each with the points of it that a command changes.
type MeshPoints = Vec<(NodeId, Vec<usize>)>;

/// Refuses mesh points in `p` (`meshPoints`) for a paint or an opacity that goes to art without any: only the
/// defaults (`defaults`), selected characters or an object selected in a symbol instance (`unnamed`: `p` names no
/// target), or type paths. A replay on such art leaves the list out.
fn check_mesh_point_targets(s: &Session, p: &Value, defaults: bool, unnamed: bool, cmd: &str) -> Result<()> {
    let Some(list) = super::given(p, "meshPoints") else { return Ok(()) };
    if s.replaying() || list.as_array().is_some_and(Vec::is_empty) {
        return Ok(());
    }
    let elsewhere = unnamed && (super::textedit::selected_characters(s).is_some() || super::brushsym::selected_paint_part(s)?.is_some());
    if defaults || elsewhere || !super::typepath::targets(s, p)?.is_empty() {
        return Err(bad(cmd, "`meshPoints` needs gradient meshes as the targets"));
    }
    Ok(())
}

/// The points of the gradient meshes among the targets `ids` that the `meshPoints` of `p` lists, as `{id, index |
/// points}`; `None` when `p` gives no list. An object that is not a target or not a gradient mesh, an index out of
/// range, and points where the command takes none (`takes` is false) are errors. A replay on other art leaves such
/// objects out, and is `None` when it leaves out all of them.
fn listed_mesh_points(s: &Session, p: &Value, ids: &[NodeId], takes: bool, cmd: &str) -> Result<Option<MeshPoints>> {
    let Some(list) = super::given(p, "meshPoints") else { return Ok(None) };
    if !list.is_array() {
        return Err(bad(cmd, "`meshPoints` must be a list of {id, points}"));
    }
    let mut listed = super::live::mesh_point_items(&json!({ "items": list }), cmd)?;
    listed.retain(|(_, points)| !points.is_empty());
    let targets: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
    let replaying = s.replaying();
    let given_points = !listed.is_empty();
    if !takes && given_points && !replaying {
        return Err(bad(cmd, "`meshPoints` goes with a solid color or an opacity, and without `item`"));
    }
    let doc = &s.doc()?.doc;
    let mut out = Vec::with_capacity(listed.len());
    for (id, points) in listed {
        let mesh = doc.node(id).filter(|_| targets.contains(&id)).and_then(|n| if let NodeKind::Mesh(m) = &n.kind { Some(m) } else { None });
        let in_range = mesh.is_some_and(|m| points.last().is_none_or(|i| *i < m.points.len()));
        if takes && in_range {
            out.push((id, points.into_iter().collect()));
        } else if !replaying && mesh.is_some() {
            return Err(bad(cmd, "index out of range"));
        } else if !replaying {
            return Err(bad(cmd, format!("meshPoints: object {id} is not a gradient mesh that the command changes")));
        }
    }
    Ok((!given_points || !out.is_empty()).then_some(out))
}

/// Notes `points` as the `meshPoints` of the running command's journal entry when a gradient mesh is among the targets
/// `ids`, an empty list for meshes changed whole: a replay then changes the same points, whatever is picked at that time.
fn note_mesh_points(s: &mut Session, ids: &[NodeId], points: &[(NodeId, Vec<usize>)]) -> Result<()> {
    let doc = &s.doc()?.doc;
    if ids.iter().any(|id| doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Mesh(_)))) {
        let list: Vec<Value> = points.iter().map(|(id, points)| json!({"id": id.0, "points": points})).collect();
        s.note_journal("meshPoints", Value::Array(list));
    }
    Ok(())
}

/// The gradient mesh points among the targets `ids` that take a fill or its opacity instead of their meshes: those
/// `p` lists ([`listed_mesh_points`]), else the picked ones ([`picked_mesh_points`]), which `note` notes for a replay
/// ([`note_mesh_points`]). None when the fill goes to no points (`takes` is false).
fn fill_points(s: &mut Session, p: &Value, ids: &[NodeId], takes: bool, note: bool, cmd: &str) -> Result<MeshPoints> {
    if let Some(points) = listed_mesh_points(s, p, ids, takes, cmd)? {
        return Ok(points);
    }
    if !takes {
        return Ok(vec![]);
    }
    let points = picked_mesh_points(s, ids);
    if note {
        note_mesh_points(s, ids, &points)?;
    }
    Ok(points)
}

/// The gradient mesh points that take the opacity of `transparency.set` instead of its targets `ids`, `None` when the
/// targets take it: those `p` lists ([`listed_mesh_points`]), which must be on every target except in a replay, else
/// the picked ones ([`picked_mesh_points_of`]), noted for a replay ([`note_mesh_points`]).
fn opacity_points(s: &mut Session, p: &Value, ids: &[NodeId], takes: bool, cmd: &str) -> Result<Option<MeshPoints>> {
    if let Some(points) = listed_mesh_points(s, p, ids, takes, cmd)? {
        let on_every_target = || ids.iter().all(|id| points.iter().any(|(mesh, _)| mesh == id));
        if !points.is_empty() && !s.replaying() && !on_every_target() {
            return Err(bad(cmd, "`meshPoints` must list points of every object"));
        }
        return Ok(Some(points).filter(|points| !points.is_empty()));
    }
    if !takes {
        return Ok(None);
    }
    let points = picked_mesh_points_of(s, ids);
    note_mesh_points(s, ids, points.as_deref().unwrap_or_default())?;
    Ok(points)
}

/// Checks the `meshPoints` in the params `p` of `cmd`, which paints the selection with [`paint_selection`], before the
/// command changes anything. They go with a solid color for the fill (`fills_with_color`) and name points of the selected
/// gradient meshes. A replay leaves out those it does not find.
pub(crate) fn check_selection_mesh_points(s: &Session, p: &Value, fills_with_color: bool, cmd: &str) -> Result<()> {
    let Some(list) = super::given(p, "meshPoints") else { return Ok(()) };
    let points = list.as_array().ok_or_else(|| bad(cmd, "`meshPoints` must be a list of {id, points}"))?;
    if points.is_empty() || s.replaying() {
        return Ok(());
    }
    if !fills_with_color {
        return Err(bad(cmd, "`meshPoints` goes with a solid color for the fill"));
    }
    let q = json!({ "meshPoints": list });
    let defaults = switch_or(p, "defaultsOnly", false, cmd)? || s.tool_paints(false);
    check_mesh_point_targets(s, &q, defaults, true, cmd)?;
    let item = item_target(s, &q, cmd)?.of_kind(s, true);
    let ids = super::graph::paint_targets(&s.doc()?.doc, &item.targets_for(s, &q, true)?);
    listed_mesh_points(s, &q, &ids, item == ItemTarget::Top, cmd).map(drop)
}

/// Runs `set`, `paint.setFill` or `paint.setStroke`, with `params` on the selection (with `only`, on the defaults alone) as
/// a part of the running command, whose own params are `p`. A fill goes to the gradient mesh points `p` lists in
/// `meshPoints`, else to the picked ones, and the command's journal entry records them for a replay.
pub(crate) fn paint_selection(s: &mut Session, p: &Value, set: &str, mut params: Value, only: bool) -> Result<()> {
    if set == "paint.setFill"
        && let Some(points) = super::given(p, "meshPoints")
    {
        params["meshPoints"] = points.clone();
    }
    let (_, mut noted) = s.execute_step(set, &with_defaults_only(params, only))?;
    if let Some(points) = noted.get_mut("meshPoints") {
        s.note_journal("meshPoints", points.take());
    }
    Ok(())
}

/// The paints of the picked points of `n` (see [`picked_mesh_points`]) when it is a gradient mesh
/// among `points`, in the order they were picked; empty otherwise.
fn picked_paints(n: &Node, points: &[(NodeId, Vec<usize>)]) -> Vec<Paint> {
    match (&n.kind, points.iter().find(|(id, _)| *id == n.id)) {
        (NodeKind::Mesh(m), Some((_, v))) => v.iter().filter_map(|i| m.points.get(*i)).map(|q| q.paint()).collect(),
        _ => vec![],
    }
}

impl Session {
    /// The picked gradient mesh points that a solid fill color (`paint.setFill` without `ids` or
    /// `item`) recolors instead of their meshes' fills, each mesh with its points: the targets are
    /// resolved as [`set_paint`] resolves them, so this is empty while the Appearance panel's
    /// active item is a fill row or an object of a symbol instance is selected, and a mesh with
    /// points picked counts even when other objects are selected with it.
    pub fn fill_mesh_points(&self) -> Vec<(NodeId, Vec<usize>)> {
        if self.tool_mesh_points().is_none() && self.tool_id() != "eyedropper" {
            return vec![];
        }
        let Some(st) = self.active() else { return vec![] };
        // The mesh editing tools also pick points of other art, such as mesh envelopes.
        let may_hold_mesh = |id: &NodeId| st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Mesh(_)) || n.is_container());
        let none_may = || st.selection_paints().map_or_else(|| !st.selection.subjects().iter().any(may_hold_mesh), |p| !p.may_hold_mesh());
        if st.selection.symbol_part.is_some() || none_may() {
            return vec![];
        }
        let Ok(item) = item_target(self, &Value::Null, "paint.setFill").map(|t| t.of_kind(self, true)) else { return vec![] };
        if item != ItemTarget::Top {
            return vec![];
        }
        let Ok(selected) = item.targets(self, &Value::Null) else { return vec![] };
        picked_mesh_points(self, &super::graph::paint_targets(&st.doc, &selected))
    }

    /// The picked gradient mesh points that the Transparency panel's opacity (`transparency.set`
    /// without `ids` or `item`) fades instead of their objects: `None` unless every target is a
    /// gradient mesh with points picked, and while the Appearance panel's active item takes the
    /// opacity (outside opacity mask editing).
    pub fn mesh_points_picked(&self) -> Option<Vec<(NodeId, Vec<usize>)>> {
        if !self.can_pick_mesh_points() {
            return None;
        }
        let st = self.active()?;
        let ids = super::opacitymask::transparency_targets(self, &Value::Null).ok()?;
        if st.doc.mask_edit.is_none() && self.appearance_item().is_some() {
            return None;
        }
        self.mesh_points_picked_on(&ids)
    }

    /// The picked gradient mesh points that `transparency.set` with `ids` fades instead of the objects, whatever is
    /// selected: `None` unless each of `ids` is a gradient mesh with points picked.
    pub fn mesh_points_picked_on(&self, ids: &[NodeId]) -> Option<Vec<(NodeId, Vec<usize>)>> {
        if !self.can_pick_mesh_points() {
            return None;
        }
        let st = self.active()?;
        // Only gradient meshes have points to pick: other targets skip reading the tool's options.
        let mesh = |id: &NodeId| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Mesh(_)));
        if ids.iter().all(mesh) { picked_mesh_points_of(self, ids) } else { None }
    }

    /// Whether the active tool can hold picked gradient mesh points now.
    fn can_pick_mesh_points(&self) -> bool {
        self.tool_mesh_points().is_some() || self.tool_id() == "eyedropper"
    }
}

/// A type run's stroke; a painted stroke on a run without one gets 1 pt.
pub(super) fn set_run_stroke(style: &mut CharStyle, paint: Paint) {
    if !paint.is_none() {
        run_stroke_weight(style);
    }
    style.stroke = paint;
}

/// `paint` as it replaces `old`: a pattern swatch picked over a pattern keeps the placement that
/// pattern already had, so only the pattern changes (#1970).
pub(super) fn keep_pattern_xf<'a>(paint: &'a Paint, p: &Value, old: Option<&Paint>) -> Cow<'a, Paint> {
    if gives_swatch(paint, p) { keep_swatch_xf(paint, old) } else { Cow::Borrowed(paint) }
}

/// Whether the params `p` give `paint` as a swatch, without a pattern placement of their own.
pub(super) fn gives_swatch(paint: &Paint, p: &Value) -> bool {
    names_swatch(p) && !matches!(paint, Paint::Pattern { xf, .. } if *xf != Affine::IDENTITY)
}

/// [`keep_pattern_xf`] for a `paint` that is a swatch.
pub(super) fn keep_swatch_xf<'a>(paint: &'a Paint, old: Option<&Paint>) -> Cow<'a, Paint> {
    match (paint, old) {
        (Paint::Pattern { pattern, .. }, Some(Paint::Pattern { xf: kept, .. })) => Cow::Owned(Paint::Pattern { pattern: pattern.clone(), xf: *kept }),
        _ => Cow::Borrowed(paint),
    }
}

/// Use the existing 1 pt default when adding paint to an unpainted zero-width stroke.
pub(super) fn restore_unpainted_stroke(ap: &mut Appearance, index: Option<usize>, paint: &Paint) {
    if !paint.is_none()
        && let Some(stroke) = ap.stroke_at_mut(index)
        && stroke.paint.is_none()
        && stroke.width == 0.0
    {
        stroke.width = 1.0;
    }
}

/// The paint every one of `parts` has on top as its fill (`fill`) or stroke, swatch link included
/// and gradient placement left out ([`unplaced`]: each part fits it to its own bounds), or None
/// when they differ or there are none. A freeform gradient's points and their colors belong to the
/// part they sit on, so a freeform gradient on any part counts as a paint the parts do not share.
fn shared_paint(d: &Document, parts: &[NodeId], fill: bool) -> Option<Paint> {
    let mut paints = parts.iter().filter_map(|id| d.node(*id)).map(|n| if fill { n.appearance.fill_paint() } else { n.appearance.stroke_paint() });
    let first = paints.next()?;
    let freeform =
        |p: &Paint| matches!(p, Paint::Gradient(g) if g.gradient.kind == vectorcraft_color::GradientKind::Freeform || g.freeform.is_some());
    if freeform(&first) {
        return None;
    }
    let first = unplaced(&first);
    paints.all(|p| !freeform(&p) && unplaced(&p) == first).then_some(first)
}

fn swap(s: &mut Session, p: &Value) -> Result<Value> {
    // The swap changes a fill, so it goes to the defaults only while the active tool paints with the chosen fill.
    let for_tool = tool_color_params(s, p, "paint.swap", false)?;
    let p = for_tool.as_ref().unwrap_or(p);
    // A tool that paints with the fill only (the Shape Builder): the Stroke proxy shows the
    // selection's stroke, which the current fill takes unless the proxy shows mixed strokes. With
    // nothing selected it shows the stroke for new art, which the swap moves as it is.
    // A swap with `defaultsOnly` and no such tool swaps the defaults alone.
    let fill_only = s.tool_paints(false) && !s.tool_paints(true);
    let shown_stroke = (for_tool.is_some() && fill_only && !s.proxy_mixed().1)
        .then(|| {
            s.proxy_source(true)
                .filter(|(n, item)| !s.has_current_swatch(n, *item, false))
                .map(|(n, item)| super::gradient::unplaced(&proxy_paint(&n, true, item)))
        })
        .flatten();
    // Selected type paths swap their own fill and stroke; the defaults swap as below.
    let type_paths = if for_tool.is_none() { super::typepath::targets(s, p)? } else { vec![] };
    if !type_paths.is_empty() {
        super::typepath::edit(s, &type_paths, "Swap Fill and Stroke", |ap, _, _| {
            let (f, st) = (ap.fill_paint(), ap.stroke_paint());
            ap.set_fill(st);
            restore_unpainted_stroke(ap, None, &f);
            ap.set_stroke(f);
            Ok(())
        })?;
    }
    let targets = if type_paths.is_empty() { paint_targets(s, p)? } else { vec![] };
    let given = !targets.is_empty();
    // A whole Live Paint group: its faces take the stroke its edges share and its edges the fill its faces share.
    let groups = live_paint_groups(&s.doc()?.doc, &super::targets(s, p)?, false);
    let inside = inside_live_paint(&s.doc()?.doc, &groups);
    let ids = super::appearance::drop_design_art(&s.doc()?.doc, targets.into_iter().filter(|id| !inside.contains(id)).collect());
    // Only design art was given or selected: nothing changes, the defaults included.
    if given && ids.is_empty() && groups.is_empty() {
        return ok();
    }
    if !ids.is_empty() || !groups.is_empty() {
        // When every object comes out as it was, the document and its undo history stay as they are.
        let before = s.doc()?.doc.clone();
        // A group whose faces' fills (or edges' strokes) differ or are freeform gradients, or that has no face or no edge,
        // keeps its paint.
        let swaps: Vec<(&[NodeId], &[NodeId], Paint, Paint)> = groups
            .iter()
            .filter_map(|(_, faces, edges)| {
                Some((faces.as_slice(), edges.as_slice(), shared_paint(&before, faces, true)?, shared_paint(&before, edges, false)?))
            })
            .collect();
        let parts: Vec<NodeId> = groups.iter().flat_map(|(_, faces, edges)| faces.iter().chain(edges)).copied().collect();
        super::overprint::edit_counted(s, "Swap Fill and Stroke", |d| {
            for (faces, edges, fill, stroke) in &swaps {
                for id in *faces {
                    if let Some(n) = d.node_mut(*id) {
                        n.appearance.set_fill(stroke.clone());
                    }
                }
                for id in *edges {
                    if let Some(n) = d.node_mut(*id) {
                        restore_unpainted_stroke(&mut n.appearance, None, fill);
                        n.appearance.set_stroke(fill.clone());
                    }
                }
            }
            let parts_changed = super::appearance::count_changed(d, &before, &parts);
            for id in &ids {
                let Some(n) = d.node_mut(*id) else { continue };
                if let NodeKind::Text(t) = &mut n.kind {
                    for r in &mut t.runs {
                        let fill = std::mem::take(&mut r.style.fill);
                        r.style.fill = std::mem::take(&mut r.style.stroke);
                        set_run_stroke(&mut r.style, fill);
                    }
                    continue;
                }
                let f = n.appearance.fill_paint();
                let st = n.appearance.stroke_paint();
                n.appearance.set_fill(st);
                restore_unpainted_stroke(&mut n.appearance, None, &f);
                n.appearance.set_stroke(f);
            }
            // The swap writes the paint of the topmost fill and stroke, not their opacity.
            let kept = super::appearance::capture_series_writes(&before, d, &ids, (true, true), (false, false), true, false);
            let labels = super::graph::capture_label_changes(&before, d, &ids, false, None);
            Ok(super::appearance::count_changed(d, &before, &ids) + parts_changed + usize::from(kept || labels))
        })?;
    }
    if s.paint.stroke.is_none() && !s.paint.fill.is_none() && s.paint.stroke_width == 0.0 {
        s.paint.stroke_width = 1.0;
    }
    let (fill_place, stroke_place) = (s.paint.swatch_place(true), s.paint.swatch_place(false));
    let (fill, stroke) = (std::mem::take(&mut s.paint.fill), std::mem::take(&mut s.paint.stroke));
    s.paint.choose_placed(true, stroke, stroke_place);
    s.paint.choose_placed(false, fill, fill_place);
    if let Some(stroke) = shown_stroke {
        s.paint.choose(true, stroke);
    }
    ok()
}

/// The weight of the stroke [`paint.default`](default_paint) gives the edges of a whole Live Paint group.
const LIVE_PAINT_DEFAULT_WEIGHT: f64 = 0.5;

fn default_paint(s: &mut Session, p: &Value) -> Result<Value> {
    // As with paint.swap, the new fill decides whether only the defaults change.
    let for_tool = tool_color_params(s, p, "paint.default", false)?;
    let p = for_tool.as_ref().unwrap_or(p);
    let defaults = vectorcraft_tools::PaintDefaults::for_mode(s.doc()?.doc.color_mode);
    let black = defaults.stroke.clone();
    let basic = Appearance::basic(defaults.fill, black.clone(), defaults.stroke_width);
    // Selected type paths take the default fill and stroke of other art (a redefined Default
    // Graphic Style's, placed on each type path); the defaults reset as below.
    let type_paths = if for_tool.is_none() { super::typepath::targets(s, p)? } else { vec![] };
    if !type_paths.is_empty() {
        let style = super::newart::redefined_default_style(&s.doc()?.doc).cloned();
        let shapes: std::collections::HashMap<NodeId, Node> =
            type_paths.iter().filter_map(|id| Some((*id, super::typepath::shape_of(s.doc().ok()?.doc.node(*id)?)?))).collect();
        let changed = super::typepath::edit(s, &type_paths, "Default Fill and Stroke", |ap, id, _| {
            *ap = match (&style, shapes.get(&id)) {
                (Some(g), Some(n)) => g.appearance_on(n).into_owned(),
                _ => basic.clone(),
            };
            Ok(())
        })?;
        if changed > 0 {
            super::typepath::rows_changed(s);
        }
        s.active_appearance_item = None;
    }
    let targets = if type_paths.is_empty() { paint_targets(s, p)? } else { vec![] };
    let given = !targets.is_empty();
    // A whole Live Paint group: its faces lose their fill and its edges take a black 0.5 pt stroke.
    let groups = live_paint_groups(&s.doc()?.doc, &super::targets(s, p)?, false);
    let inside = inside_live_paint(&s.doc()?.doc, &groups);
    let ids = super::appearance::drop_design_art(&s.doc()?.doc, targets.into_iter().filter(|id| !inside.contains(id)).collect());
    // Only design art was given or selected: nothing changes, the defaults included.
    if given && ids.is_empty() && groups.is_empty() {
        return ok();
    }
    if !ids.is_empty() || !groups.is_empty() {
        // When every object comes out as it was, the document and its undo history stay as they are.
        let before = s.doc()?.doc.clone();
        // A redefined Default Graphic Style gives other art its fills, strokes and effects, placed on each object.
        let style = super::newart::redefined_default_style(&before).cloned();
        let parts: Vec<NodeId> = groups.iter().flat_map(|(_, faces, edges)| faces.iter().chain(edges)).copied().collect();
        super::overprint::edit_counted(s, "Default Fill and Stroke", |d| {
            for (_, faces, edges) in &groups {
                let face = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::None))], ..Appearance::default() };
                let edge = Appearance {
                    items: vec![AppearanceItem::Stroke(StrokeLayer::new(black.clone(), LIVE_PAINT_DEFAULT_WEIGHT))],
                    ..Appearance::default()
                };
                for (ids, look) in [(faces, &face), (edges, &edge)] {
                    for id in ids {
                        if let Some(n) = d.node_mut(*id) {
                            n.replace_look(look.clone());
                        }
                    }
                }
            }
            let parts_changed = super::appearance::count_changed(d, &before, &parts);
            for id in &ids {
                let Some(n) = d.node_mut(*id) else { continue };
                match &mut n.kind {
                    NodeKind::Text(t) => {
                        for r in &mut t.runs {
                            r.style.fill = black.clone();
                            r.style.fill_opacity = 1.0;
                            r.style.stroke = Paint::None;
                            r.style.stroke_opacity = 1.0;
                        }
                    }
                    _ => {
                        let look = match &style {
                            Some(g) => g.appearance_on(n).into_owned(),
                            None => basic.clone(),
                        };
                        n.replace_look(look);
                    }
                }
            }
            let kept = super::appearance::capture_series_writes(&before, d, &ids, (true, true), (true, true), false, false);
            // The graph keeps the default paint for every label of a kind it reached, and the default fill and stroke rows
            // for every line of a kind it reached, also when one already showed them; the object opacity a line kind keeps
            // stays.
            let labels = super::graph::capture_label_styles(d, &ids, &|st| {
                st.fill = black.clone();
                st.fill_opacity = 1.0;
                st.stroke = Paint::None;
                st.stroke_opacity = 1.0;
            });
            let lines = super::graph::capture_line_fill_stroke_rows(d, &ids);
            Ok(super::appearance::count_changed(d, &before, &ids) + parts_changed + usize::from(kept || labels || lines))
        })?;
    }
    if ids.is_empty() && !groups.is_empty() {
        // With only whole Live Paint groups given or selected, new art takes what their parts took, and nothing else.
        s.paint.patterns.all_chosen();
        s.paint = vectorcraft_tools::PaintDefaults {
            patterns: std::mem::take(&mut s.paint.patterns),
            fill: Paint::None,
            stroke: black,
            ..Default::default()
        };
        s.choose_new_art_weight(LIVE_PAINT_DEFAULT_WEIGHT);
    } else {
        super::newart::reset(s);
    }
    ok()
}

/// Invert / Complement (`cmd`, undone as `label`): recolour the active proxy of the targets (or the
/// default when there are none) and remember the first target's new paint. The Appearance panel's
/// active item of the proxy's kind is recolored in each selected object's or selected type path's own stack instead.
/// Type path edits validate `target` and `aligned` before changing paint.
fn proxy_recolor(s: &mut Session, p: &Value, cmd: &str, label: &str, f: &dyn Fn(Color) -> Color) -> Result<Value> {
    let stroke = stroke_param(s, p, cmd)?;
    let for_tool = tool_color_params(s, p, cmd, stroke)?;
    let p = for_tool.as_ref().unwrap_or(p);
    // An object of a dynamic symbol instance's art selected with Direct Selection: the solid color
    // it shows is recolored for this instance only. A gradient or pattern is refused, and so is type
    // whose characters differ in that paint, since one change holds one paint.
    if let Some((id, path)) = selected_part_target(s, p, cmd)? {
        let part = s.doc()?.selected_symbol_part();
        let mut paint = part.as_ref().map_or(Paint::None, |n| proxy_paint(n, stroke, None));
        let runs_differ = match part.as_ref().map(|n| &n.kind) {
            Some(NodeKind::Text(t)) => t.runs.iter().any(|r| !same_in_proxy(if stroke { &r.style.stroke } else { &r.style.fill }, &paint)),
            _ => false,
        };
        if runs_differ || !part_takes(&paint) {
            return Err(super::brushsym::part_only());
        }
        let changed = super::colorcmds::map_paint(&mut paint, f);
        if changed {
            super::brushsym::edit_part(s, id, &path, label, |o| {
                if stroke {
                    o.stroke = Some(paint.clone());
                } else {
                    o.fill = Some(paint.clone());
                }
            })?;
            s.remember_paint(&paint);
        }
        return Ok(json!({ "changed": changed as usize }));
    }
    // Selected type paths recolor their active or topmost fill or stroke.
    let type_paths = if for_tool.is_none() { super::typepath::targets(s, p)? } else { vec![] };
    if !type_paths.is_empty() {
        super::appearance::aligned(p, cmd)?;
        super::appearance::targets_contents(p)?;
        let rows = super::typepath::row_items(s, p, &type_paths, !stroke, cmd)?;
        let first_index = type_paths.first().and_then(|id| rows.get(id).copied()).flatten();
        let changed = super::typepath::edit(s, &type_paths, label, |ap, id, _| {
            let Some(&index) = rows.get(&id) else { return Ok(()) };
            let paint = if stroke { ap.stroke_at_mut(index).map(|l| &mut l.paint) } else { ap.fill_at_mut(index).map(|l| &mut l.paint) };
            if let Some(paint) = paint {
                super::colorcmds::map_paint(paint, f);
            }
            Ok(())
        })?;
        if changed > 0
            && let Some(shown) = super::typepath::first_paint(s, &type_paths, stroke, first_index)
        {
            s.remember_paint(&shown);
        }
        return Ok(json!({ "changed": changed }));
    }
    let contents = super::appearance::targets_contents(p)?;
    let ids = match super::given_objects(s, p, cmd)? {
        Some(ids) => ids,
        None if contents => super::appearance::appearance_roots(s, p, false)?,
        None => super::edit::selected_roots(s)?,
    };
    // Read before the default is recolored, so that a bad `target` or `aligned` is refused with nothing selected too.
    let item = item_target(s, p, cmd)?;
    if ids.is_empty() {
        if for_tool.is_none() && contents && s.doc()?.selection.target.is_some() {
            return Ok(json!({ "changed": 0 }));
        }
        let def = if stroke { &mut s.paint.stroke } else { &mut s.paint.fill };
        let changed = super::colorcmds::map_paint(def, f);
        let shown = def.clone();
        if changed {
            let place = s.paint.swatch_place(!stroke);
            s.paint.choose_placed(!stroke, shown.clone(), place);
        }
        s.remember_paint(&shown);
        return Ok(json!({ "changed": changed as usize }));
    }
    let item = item.of_kind(s, !stroke);
    // Read before the check below, so that a bad param (such as `target` or `aligned`, or an explicit `item` the art has
    // no row for) is still an error.
    let targets = super::appearance::drop_design_art_rows(s, item.targets_for(s, p, !stroke)?, item, !stroke, cmd)?;
    let of = super::appearance::reference_of(s, p, &targets, item, cmd)?;
    let ids = super::appearance::drop_design_art(&s.doc()?.doc, ids);
    // Only design art was given or selected: nothing changes, the defaults and remembered colors included.
    if ids.is_empty() {
        return Ok(json!({ "changed": 0 }));
    }
    let (r, shown_at) = match item {
        ItemTarget::Item { .. } => {
            // Only design art was given or selected: nothing changes, the remembered colors included.
            if targets.is_empty() {
                return Ok(json!({ "changed": 0 }));
            }
            // The row shown is the one edited in the first object that has it: an aligned row maps to each object's equal row.
            let shown_at = super::appearance::first_edited(s, item, of, &targets).and_then(|(id, it)| match it {
                ItemTarget::Item { index, .. } => Some((id, Some(index))),
                ItemTarget::Top => None,
            });
            let mut changed = 0;
            edit_items(s, &targets, item, of, cmd, label, !stroke, |n, i| {
                let paint =
                    if stroke { n.appearance.stroke_at_mut(i).map(|l| &mut l.paint) } else { n.appearance.fill_at_mut(i).map(|l| &mut l.paint) };
                changed += paint.is_some_and(|paint| super::colorcmds::map_paint(paint, f)) as usize;
                Ok(())
            })?;
            (json!({ "changed": changed }), shown_at)
        }
        // The proxy recolors its paints, including a colorized image's fill, without changing image pixels or pattern tiles.
        // A given group's or blend's own fills and strokes change with the objects inside it, except with `target: "contents"`; other
        // objects change as their paint targets do. An explicit Contents edit keeps the member's own stack.
        // Design art inside a given graph or series group is left out.
        ItemTarget::Top => {
            let mut roots = if contents { targets } else { vec![] };
            for id in ids.iter().filter(|_| !contents) {
                let d = &s.doc()?.doc;
                let Some(n) = d.node(*id).map(|n| appearance_owner(d, n)) else { continue };
                if stands_for_contents(n) {
                    roots.push(n.id);
                } else {
                    roots.extend(leaf_targets(s, &[n.id])?);
                }
            }
            let d = &s.doc()?.doc;
            let mut seen = std::collections::HashSet::new();
            roots.retain(|id| seen.insert(*id));
            let roots = super::appearance::drop_design_art(d, roots);
            if roots.is_empty() {
                return Ok(json!({ "changed": 0 }));
            }
            // A Live Paint group's fill is its faces' fills and its stroke its edges' strokes, also with `target: "contents"`;
            // like any group, it recolors rows of its own as well.
            let parts_skipped = if contents { live_paint_contents_skipped(d, &ids, !stroke) } else { live_paint_parts_skipped(d, &ids, !stroke) };
            let roots: Vec<NodeId> = roots.into_iter().filter(|id| !parts_skipped.contains(id)).collect();
            if roots.is_empty() {
                return Ok(json!({ "changed": 0 }));
            }
            let mut art: std::collections::HashSet<NodeId> = super::appearance::design_art_in(d, &roots).into_iter().collect();
            art.extend(parts_skipped.iter().copied());
            // A compound paints its members with its own appearance, so their paints stay as they are.
            for n in roots.iter().filter_map(|id| d.node(*id)).filter(|n| owns_members_appearance(n)) {
                art.extend(n.children().into_iter().flatten().map(|child| child.id));
            }
            // The fill or stroke the proxy shows of each group among the roots, before the edit (a Live Paint group shows
            // its faces' or edges').
            let own = |d: &Document, id: NodeId| {
                d.node(id).filter(|n| stands_for_contents(n) && !is_live_paint(n)).and_then(|n| n.proxy_paint_only(stroke, None)).cloned()
            };
            let own_before: std::collections::HashMap<NodeId, Paint> = roots.iter().filter_map(|id| Some((*id, own(d, *id)?))).collect();
            let q = json!({"fill": !stroke, "stroke": stroke, "includeImages": false, "includePatterns": false, "ids": roots.iter().map(|i| i.0).collect::<Vec<_>>()});
            let r = super::colorcmds::recolor_except(s, &q, cmd, label, f, art)?;
            // As the proxy shows a group: its own fill or stroke when the edit changed it, else the first object inside it
            // that is not design art (which keeps its paint). The first object given that has either shows it.
            let d = &s.doc()?.doc;
            let mut shown_at = if contents { roots.first().map(|id| (*id, None)) } else { None };
            for id in ids.iter().filter(|_| !contents) {
                if let Some(was) = own_before.get(id)
                    && own(d, *id).as_ref() != Some(was)
                {
                    shown_at = Some((*id, None));
                    break;
                }
                let leaves = leaf_targets(s, &[*id])?;
                let leaves = leaves.into_iter().filter(|leaf| !parts_skipped.contains(leaf)).collect();
                if let Some(leaf) = super::appearance::drop_design_art(d, leaves).first() {
                    shown_at = Some((*leaf, None));
                    break;
                }
            }
            (r, shown_at)
        }
    };
    // The paint remembered is one the edit recolored: a graph design's art that the item edit leaves out gives none.
    if let Some(shown) = shown_at.and_then(|(id, at)| s.doc().ok()?.doc.node(id).map(|n| proxy_paint(n, stroke, at))) {
        s.remember_paint(&shown);
    }
    Ok(r)
}

/// Set object or row transparency. With selected type paths and no ids or id, only opacity and blend
/// on an explicit or active row are supported; matching rows change together in one undo step.
/// Invalid non-null blend values and requests without non-null opacity or blend are refused before editing;
/// omitted properties, nullable blend values and replayed null opacity remain omitted when forwarding a row edit.
/// Saved null target keys count as omitted when resolving the active type path row.
fn transparency(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "transparency.set";
    let recorded_ids = super::typepath::recorded_targets(s, p, C)?;
    let recorded = recorded_ids.is_some();
    let mask_editing = s.doc()?.doc.mask_edit.is_some();
    if recorded && mask_editing {
        return Err(bad(C, "a recorded frame edit cannot run while editing an opacity mask"));
    }
    let unnamed = !mask_editing && !recorded && ["ids", "id", "item"].iter().all(|key| p.get(*key).is_none());
    // `transparency.set` changes the type object of selected characters.
    let on_part = unnamed && super::brushsym::selected_part(s)?.is_some();
    // While a mask is edited, the points are the masked object's, whatever is selected in the mask's art.
    if !mask_editing {
        check_mesh_point_targets(s, p, on_part, false, C)?;
    }
    if !mask_editing && (recorded || !super::typepath::targets(s, p)?.is_empty()) {
        for key in p.as_object().into_iter().flat_map(|p| p.keys()) {
            // The check above leaves only an empty list, or one a replay leaves out.
            if !(matches!(key.as_str(), "item" | "opacity" | "blend" | "aligned" | "target" | "ids" | "id" | "meshPoints")
                || (recorded && key == "recordedTypePath"))
            {
                return Err(bad(C, format!("`{key}` is not supported on a selected type path row; give ids to edit the type object")));
            }
        }
        if super::appearance::targets_contents(p)? {
            return Err(bad(C, "`target: contents` is not supported on selected type paths; give ids to edit the type object"));
        }
        let mut row_params = p.clone();
        if let Some(params) = row_params.as_object_mut() {
            params.remove("ids");
            params.remove("id");
        }
        let ItemTarget::Item { index, .. } = item_target(s, &row_params, C)? else {
            return Err(bad(C, "select a type path fill or stroke row or give `item`; give ids to edit the type object's own transparency"));
        };
        check_numbers(p, &["opacity"], C)?;
        if let Some(b) = p.get("blend").filter(|v| !v.is_null())
            && b.as_str().and_then(BlendMode::parse).is_none()
        {
            return Err(bad(C, format!("unknown blend mode {b}")));
        }
        if !["opacity", "blend"].iter().any(|key| p.get(*key).is_some_and(|v| !v.is_null())) {
            return Err(bad(C, "give opacity or blend"));
        }
        let mut row = json!({"index": index});
        if recorded {
            row["recordedTypePath"] = Value::Bool(true);
        }
        if p.get("item").is_none() {
            s.note_journal("item", json!(index));
        }
        for key in ["opacity", "blend"] {
            if let Some(value) = p.get(key).filter(|v| !v.is_null()) {
                row[key] = value.clone();
            }
        }
        if let Some(ids) = &recorded_ids
            && super::edit::typing_in_progress(s)
        {
            // A missing row is refused before the typing session ends.
            super::typepath::rows(s, ids, index, C)?;
            s.set_tool_option("commitTyping", &Value::Bool(true));
            super::edit::settle_interaction(s)?;
        }
        return super::appearance::set_item(s, &row);
    }
    // An object of a dynamic symbol instance's art selected with Direct Selection: opacity and
    // blend change that object for this instance only. Isolate, knockout and Appearance `item` /
    // `target` stay refused here (they act on the instance or a stack row).
    if !mask_editing
        && p.get("ids").is_none()
        && p.get("id").is_none()
        && p.get("item").is_none()
        && let Some((id, path)) = super::brushsym::selected_part(s)?
    {
        for key in ["isolate", "knockout", "knockoutShape", "aligned", "target"] {
            if p.get(key).is_some() {
                return Err(super::brushsym::part_only());
            }
        }
        if p.get("opacity").is_none() && p.get("blend").is_none() {
            return Err(bad(C, "give opacity or blend"));
        }
        // A null `opacity` takes the object's override back, as a null `blend` does.
        if p.get("opacity").is_some_and(|v| !v.is_null()) {
            check_numbers(p, &["opacity"], C)?;
        }
        let opacity = match p.get("opacity") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(v) => Some(Some(v.as_f64().map(super::opacitymask::percent).ok_or_else(|| bad(C, "opacity must be a number"))?)),
        };
        let blend = match p.get("blend") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(b) => {
                let name = b.as_str().ok_or_else(|| bad(C, "blend must be a mode name"))?;
                Some(Some(BlendMode::parse(name).ok_or_else(|| bad(C, format!("unknown blend mode {b}")))?))
            }
        };
        super::brushsym::edit_part(s, id, &path, "Transparency", |o| {
            if let Some(op) = opacity {
                o.opacity = op;
            }
            if let Some(b) = blend {
                o.blend = b;
            }
        })?;
        return ok();
    }
    super::opacitymask::refuse_symbol_part_unnamed(s, p)?;
    let editing_mask = mask_editing && p.get("ids").is_none() && p.get("id").is_none();
    let mut ids = super::opacitymask::transparency_targets(s, p)?;
    if super::appearance::targets_contents(p)? {
        ids = transparency_contents(s, p, &ids, editing_mask)?;
    }
    if ids.is_empty() {
        return Err(bad(C, "select objects or give ids"));
    }
    // The object-level opacity, blend mode, isolation and knockout of a graph design's art in a series are drawn again
    // from the design too.
    let ids = super::appearance::without_design_art(&s.doc()?.doc, ids, C)?;
    // The Appearance panel's active item is a row of the mask's art while the mask is edited, so it
    // doesn't stand for the masked object.
    let item = if editing_mask && p.get("item").is_none() { ItemTarget::Top } else { item_target(s, p, C)? };
    let mut q = p.as_object().cloned().unwrap_or_default();
    // `object.setProps`, which takes the rest, has no rows: it refuses the keys that pick them.
    for key in ["item", "target", "aligned", "id", "meshPoints"] {
        q.remove(key);
    }
    q.insert("ids".into(), json!(ids.iter().map(|id| id.0).collect::<Vec<_>>()));
    if matches!(item, ItemTarget::Item { .. }) {
        q.retain(|key, value| !matches!(key.as_str(), "opacity" | "blend") || !value.is_null());
    }
    super::object::check_props(s, &Value::Object(q.clone()))?;
    // The gradient mesh points picked with the Mesh tool, Direct Selection or the Lasso take the
    // opacity themselves, so only the mesh around them fades (#4206, #4170, #4208).
    let opacity = q.get("opacity").and_then(Value::as_f64);
    let on_points = matches!(item, ItemTarget::Top) && opacity.is_some();
    if let Some(points) = opacity_points(s, p, &ids, on_points, C)?
        && let Some(o) = opacity
    {
        q.remove("opacity");
        let opacity = f64::from(super::opacitymask::percent(o));
        let items: Vec<Value> = points.iter().map(|(id, v)| json!({"id": id.0, "points": v})).collect();
        return set_part_and_props(s, "object.mesh.setPointColor", &json!({"items": items, "opacity": opacity}), q);
    }
    let ItemTarget::Item { index, explicit, aligned, contents, .. } = item else {
        return s.execute("object.setProps", &Value::Object(q));
    };
    // Opacity and blend belong to the targeted fill/stroke; isolate/knockout/knockoutShape stay object-level.
    let item_ids = if editing_mask { ids } else { row_targets(s, p, C)? };
    if !editing_mask {
        super::appearance::check_part_rows(s, p, aligned || !explicit, C)?;
    }
    // The art of a graph design whose stack an explicit aligned item is a row of: appearance.setItem leaves it as it is
    // and matches the other objects' rows against it.
    let (opacity, blend) = (q.remove("opacity"), q.remove("blend"));
    let reads_row = opacity.is_some() || blend.is_some();
    let of = if editing_mask {
        None
    } else if explicit {
        if reads_row {
            super::appearance::reference_of(s, p, &item_ids, item, C)?
        } else {
            super::appearance::design_reference_without_anchor_check(s, p, C)?
        }
    } else {
        if reads_row {
            item.check_anchor(s, p, &item_ids)?;
        }
        None
    };
    check_transparency_item(s, p, item, of, &item_ids, reads_row, editing_mask)?;
    if let Some(b) = &blend
        && b.as_str().and_then(BlendMode::parse).is_none()
    {
        return Err(bad(C, format!("unknown blend mode {b}")));
    }
    if let Some(k) = q.get("knockout")
        && vectorcraft_doc::Knockout::from_value(k).is_none()
    {
        return Err(bad(C, format!("unknown knockout state {k}")));
    }
    if reads_row {
        let mut row = json!({ "index": index, "aligned": aligned });
        // Without explicit alignment, the active row can fall back to the first remaining target.
        if editing_mask || (!explicit && super::appearance::listed_at(s, &item_ids, contents).is_none()) {
            row["ids"] = json!(item_ids.iter().map(|id| id.0).collect::<Vec<_>>());
        } else {
            // appearance.setItem finds the same objects, and the one whose row an aligned `index` is.
            for key in ["ids", "id", "target"] {
                if let Some(v) = p.get(key).filter(|v| !v.is_null()) {
                    row[key] = v.clone();
                }
            }
        }
        for (key, v) in [("opacity", opacity), ("blend", blend)] {
            if let Some(v) = v {
                row[key] = v;
            }
        }
        return set_part_and_props(s, "appearance.setItem", &row, q);
    }
    if q.keys().all(|k| k == "ids") {
        return ok();
    }
    s.execute("object.setProps", &Value::Object(q))
}

/// The objects that take the object-level values of `transparency.set {target: "contents"}`: those inside
/// the groups, layers and blends of `p`, or inside the `masked` object while its mask is edited. A masked
/// layer gives its editable art, as a targeted layer does. An id of `named` that is not in the document is
/// kept, so that `object.setProps` refuses it.
fn transparency_contents(s: &Session, p: &Value, named: &[NodeId], masked: bool) -> Result<Vec<NodeId>> {
    let d = &s.doc()?.doc;
    let mut ids = if masked {
        let named: Vec<u64> = named.iter().map(|id| id.0).collect();
        super::appearance::appearance_targets(s, &json!({"ids": named, "target": "contents"}))?
    } else {
        super::appearance::appearance_targets(s, p)?
    };
    if masked && named.iter().any(|id| d.node(*id).is_some_and(Node::is_layer)) {
        let editable = d.editable();
        ids.retain(|id| editable(*id));
    }
    ids.extend(named.iter().copied().filter(|id| d.node(*id).is_none()));
    Ok(ids)
}

/// `transparency.set`'s two edits as one undo step: `command` with `params` for the mesh points or
/// the Appearance row, then `object.setProps` with `props` when they hold more than `ids`.
fn set_part_and_props(s: &mut Session, command: &str, params: &Value, props: serde_json::Map<String, Value>) -> Result<Value> {
    if props.keys().all(|k| k == "ids") {
        s.execute(command, params)?;
        return ok();
    }
    let props = Value::Object(props);
    edits_as_one(s, |s| {
        s.execute(command, params)?;
        s.execute("object.setProps", &props)
    })
}

/// Run `f`, the edits of one command, as one undo step, and take them all back when one is refused.
/// Typing in progress ends first, as an undo step of its own, unless `f` is refused before its first
/// edit or changes nothing. During an interaction, whose edits record no step, a refusal puts back
/// the document and selection `f` started from, and the interaction's step names its objects as it
/// did before `f`.
pub(super) fn edits_as_one(s: &mut Session, f: impl Fn(&mut Session) -> Result<Value>) -> Result<Value> {
    if !s.previewing && super::typing_in_progress(s) {
        let mut unchanged = false;
        s.check_before_edit(|s| {
            let reply = f(s)?;
            unchanged = true;
            Ok(reply)
        })?;
        if unchanged {
            return ok();
        }
        super::settle_interaction(s)?;
    }
    let started = s.active().and_then(|st| st.interaction.as_ref().map(|it| (st.uid, st.doc.clone(), st.selection.clone(), it.suppress_subject)));
    let Some((uid, doc, selection, suppress_subject)) = started else {
        return super::library::in_one_step(s, f);
    };
    let r = f(s);
    if r.is_err()
        && let Some(st) = s.document_mut(uid)
    {
        st.doc = doc;
        st.selection = selection;
        if let Some(it) = &mut st.interaction {
            it.suppress_subject = suppress_subject;
        }
        st.revision += 1;
        super::globaledit::follow_history(st);
    }
    r
}

/// Returns an error if the explicit transparency item does not exist.
fn check_transparency_item(
    s: &Session,
    p: &Value,
    item: ItemTarget,
    of: Option<NodeId>,
    item_ids: &[NodeId],
    reads_row: bool,
    editing_mask: bool,
) -> Result<()> {
    let ItemTarget::Item { index, explicit: true, aligned, listed, contents } = item else {
        return Ok(());
    };
    let d = &s.doc()?.doc;
    let found = match of {
        Some(id) if !reads_row => d.node(id).is_some_and(|n| index < n.appearance.items.len()),
        Some(_) => super::appearance::rows_per_target(d, of, item_ids, &[index], true, 0).iter().any(|r| !r.is_empty()),
        None if !reads_row && listed && !editing_mask => super::appearance::listed_at(s, item_ids, contents)
            .and_then(|at| item_ids.get(at))
            .and_then(|id| d.node(*id))
            .or_else(|| s.first_appearance_subject())
            .is_some_and(|n| index < n.appearance.items.len()),
        None if aligned => {
            let anchor = if editing_mask { 0 } else { super::appearance::aligned_anchor(s, p, item_ids) };
            item_ids.get(anchor).and_then(|id| d.node(*id)).is_some_and(|n| index < n.appearance.items.len())
        }
        None => item_ids.iter().any(|id| d.node(*id).is_some_and(|n| index < n.appearance.items.len())),
    };
    if !found {
        return Err(bad("transparency.set", format!("no appearance item {index}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
