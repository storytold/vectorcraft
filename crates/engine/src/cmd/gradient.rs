//! The Gradient panel and the Gradient tool: in-place gradient edits and the gradient vector.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use craft_geom::{Affine, Point, Rect};
use serde_json::{Map, Value, json};
use vectorcraft_color::gradient::{MAX_REPEATS, StopMatcher, StopTag, TintSource, same_tags};
use vectorcraft_color::{
    Color, Gradient, GradientGeom, GradientKind, GradientMethod, GradientPaint, GradientSpread, GradientStop, MidpointCurve, Paint,
};
use vectorcraft_doc::appearance::stroke_paint_bounds;
use vectorcraft_doc::node::flattens;
use vectorcraft_doc::{Appearance, Document, GraphicStyle, Node, NodeKind, StrokeGradientMode, TextObject};
pub(crate) use vectorcraft_engine_art::{fitted_to_labels, unplaced, unplaced_in_shape};
use vectorcraft_tools::SwatchPlace;
use vectorcraft_tools::params::color_json;

use super::appearance::{ItemTarget, edit_items, edits_stroke, item_target};
use super::edit::{outermost, selected_roots};
use super::paint::swatch_solid;
use super::{
    CommandSpec, NodeId, Result, Session, always, bad, bool_or, check_numbers, check_switches, cmd, color_value, f64_or, has_doc, index,
    leaf_targets, point_param, str_param, text_param,
};
use crate::EngineError;

mod stop_edit;
pub(super) use stop_edit::recolor_of;
use stop_edit::{EditContext, StopEdit};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "paint.editGradient",
            "Gradient",
            ["Window", "Gradient"],
            None,
            "{stroke?: bool (default: the targeted item's kind, else the active proxy), kind?: linear|radial|conic|diamond|freeform|contour (conic, also accepted as angle or conical, sweeps the stops once around the center, clockwise from the vector, with a seam where the last stop meets the first; diamond runs the stops from the center out to a square with a corner at the end of the vector; freeform places points on each object, coloured along the stops), mode?: points|lines (freeform: how the Gradient tool adds points), method?: classic|perceptual|hue-clockwise|hue-counterclockwise (how the colours between the stops mix: in display RGB, perceptually (OKLab) so the steps look even, or around the hue wheel: hue, saturation and brightness each change evenly from one stop to the next, the hue angle falling with hue-clockwise (red, magenta, blue, cyan, green, yellow) and rising with hue-counterclockwise; two stops whose hues are less than half a color level apart keep that hue; a stop whose RGB numbers are less than half a color level apart is gray and takes the hue of the stop it mixes with, and black that stop's saturation too; these two methods are VectorCraft's own, and SVG and PDF exports draw their gradients as RGB images, CMYK and spot color stops included; between neighboring stops linked to two different spot swatches, classic shows the two inks printed over each other, as a DeviceN shading prints them, in any gradient but a freeform one, unless one of the two is named Cyan, Magenta, Yellow or Black, like a process plate: the colors between them then mix evenly; SVG exports draw a Perceptual gradient as an image, and PDF exports do too unless it is linear, radial, conic or diamond, has spot color stops, is not a dithered fill, its curve has at most 4,096 stops and, for a diamond, its stops are opaque: then PDF writes tints of one spot ink (and paper white) as a Separation shading in that ink, and spot inks mixed with each other or with other colors as a DeviceN shading of the spot and process inks, RGB and Lab stops in their CMYK amounts, and the tint of a spot swatch named exactly Cyan, Magenta, Yellow or Black on the process plate of that name, also when it is the only ink (an image in process colors in a PDF/A export, which writes no DeviceN shadings, and, with a stop other than paper white that the file writes in RGB or Lab or a swatch of those four names mixed with other inks, in opacity mask art and composite print jobs; along or across a stroke, slices of linear gradients instead, with process colors at the points added between the stops; a slice leaves the spot ink out when it has a color other than paper white that the file writes in RGB or Lab or mixes a swatch of those four names with other inks, and in a PDF/A export when it has any other color than the ink and paper white; a conic gradient that is not drawn along or across a stroke is an image in a PDF/A export or with more than 97 stops on its curve, with any method); a PDF image of a classic or perceptual gradient with spot color stops, such as a dithered fill, is in the spot and process inks too, for at most 65,536 stops on its curve (in process colors in a PDF/A export, in opacity mask art and in composite print jobs); freeform gradients mix their own way), midpoints?: straight|smooth (how the colors pass through a midpoint off 0.5: straight mixes evenly to it and evenly on from it, smooth along one curve through it without a bend; a gradient with more than 256 such midpoints is drawn straight; default for a new gradient: straight), spread?: pad|repeat|reflect (linear, radial, conic and diamond: what the gradient paints past the ends of its stops: pad carries the end colors on; repeat and reflect run the stops `repeats` times along the vector (around the circle, for a conic) and on past both ends, reflect mirroring every other run; an error on a freeform gradient), repeats?: 1..100 (a whole number: how many times repeat and reflect run the stops along the vector; VectorCraft's own limit; pad keeps it unused), contour?: {direction?: inward|outward, distance?: points, corners?: round|sharp} (Contour follows the geometry of the painted fill or stroke; default inward, 12 pt, round; corners sets how an outward gradient goes past the corners that point out of the shape: sharp runs it to a point, cut off square 4 distances from the corner, VectorCraft's own limit; an inward gradient keeps corners without using it), stops?: [{offset 0..1, color? (needed without swatch; #rrggbbaa and #rgba are refused), opacity? 0..1 (or 0..100), midpoint? 0.13..0.87, swatch?: colour swatch name (a global or spot colour or tint swatch links the stop, so swatch edits recolour it and a spot stop prints on its plate; a process colour just gives its colour), tint?: 0..100 (% of the linked swatch; default 100, or a tint swatch's own)}] (at least 2; a freeform gradient's points are recoloured along them), stop?: {action?: edit|add|copy|remove|swapColors (default edit), index: nonnegative stop index (not with add), with?: index of the other stop (swapColors), color?|swatch?, tint?: %, colorMode?: rgb|cmyk|grayscale|websafe, recolor?: invert|complement (each gradient's own stop color, without its swatch link; cannot accompany color, swatch, tint or colorMode), opacity?: 0..1 (or 0..100), offset?: 0..1 (needed with add and copy), midpoint?: 0..1 (from this stop to the next, clamped to 0.13..0.87), matching?: bool (default false), skipFreeform?: bool (default false), recolorFreeform?: bool (default false)} (edit changes only the given fields on that stop of each targeted gradient; add gives each one a stop at offset with the given color, swatch, tint and opacity, by default the color and opacity it has there; copy adds a copy of the stop at offset; remove takes the stop away, except from a gradient with two stops; swapColors exchanges the colors, swatch links and tints of stops index and with; without matching an index counts in each gradient; with it an index counts in one gradient, never freeform art: the one that countIn names, else without ids, id, item and target contents the one that the Gradient tool's bar or the Fill or Stroke proxy shows, else the first one that the edit changes; every other gradient edits the stop that goes with that one: the one at the same index, or after a move, add, copy or remove with matching, in the same session, the one that was edited together with it; each colorMode converts that gradient's own stop color and removes its color-swatch link; skips solid paints and gradients without that stop; freeform art requires paint.freeform.setPoint unless skipFreeform is true, which skips freeform art, or recolorFreeform is true, which recolors its points along its edited stops (an error with both, and with a global or spot swatch, which these points cannot link to); a freeform default recolors its points along the edited stops; an edit targeting art that changes no paint leaves drawing defaults and remembered paint unchanged; cannot accompany other gradient edits; colorMode cannot accompany color, swatch or tint), countIn?: index (needs stop with matching: names the gradient in which index and with count by its place, from 0, among the gradients that the edit changes, without solid paints and freeform art; a place past the last one names the first one; a recorded step keeps the place of the gradient shown, and a saved step without countIn counts in the first one), keepModel?: bool (as paint.setFill; a stop color the gradient already has keeps its model), angle?: deg counter-clockwise (0: the gradient runs left to right; radial, conic and diamond: the vector turns about the center), aspect?: % (radial, conic and diamond; a negative one mirrors a conic's sweep and is an error for the other kinds; an error when no object is edited, as with nothing selected, the Live Paint Bucket's gradient, the Shape Builder's fill, or a fill edit of a Live Paint group without faces: the default gradient fits each new object and has only the aspect and focal point of the swatch it was chosen as), reverse?: bool (the same ramp the other way round: the stops in reverse order, and a hue method turned the other way unless `method` is given too), dither?: bool (fills only: a linear, radial, conic or diamond gradient fill is drawn with fine noise that hides banding, and as pixels in SVG and PDF exports), skipFreeform?: bool (default false; true leaves out the art whose edited row holds a freeform gradient, and the characters of type that hold one, after checking the params against that gradient, and edits the other targets as usual; cannot accompany stop, which has its own skipFreeform), typePath?: true (internal action replay marker; resolves the currently selected text frame), item?: fill/stroke item index|null (omitted: the Appearance panel's active item when it is of the edited kind), aligned?: bool (as paint.setFill; without stroke, the kind of the row edited), ids?|id?, defaultsOnly?: bool (as paint.setFill), strokeMode?: within|along|across (strokes only: the gradient lies on the page and shows through the stroke, runs from the start of each subpath to its end, or runs from the stroke's left edge to its right all along it; with nothing selected, for the next object drawn; type characters' own strokes always paint within), target?: \"object\"|\"contents\"} edit the gradient in place (keeps its placement); solid/none paints become the default gradient. With characters selected by the Type tool and no ids, id or item, only those characters' gradients change (after Select All in threaded text, those of every frame), the kind is `stroke`, else the active proxy, and the default for new art stays as it is. Whole type without a targeted item edits the runs containing characters or the insertion style for empty text. Without `item`, a Live Paint group's faces take a fill edit and its edges take a stroke edit. On a path directly in a graph series, the graph also stores the gradient when it is on the topmost visible fill or stroke (docs/mcp.md); on a graph label's row, or on a graph's axis line, tick mark or radar ring, the graph stores that object's topmost visible fill and stroke rows for every label or line of its kind (a gradient without its placement), and on its characters their gradient without its placement, fitted to each label or line, a radial, conic or diamond one with its aspect ratio and focal point. While the Live Paint Bucket, or for a fill the Shape Builder, is the active tool and no ids, id or item are given (a null ids or id counts as none), or `defaultsOnly: true` is given, only the default changes (the paint the tool paints with)",
            has_doc,
            edit_gradient
        ),
        cmd!(
            "paint.setGradientGeom",
            "Gradient Vector",
            [],
            None,
            "{start?: [x,y], end?: [x,y] (document coordinates; both or neither: omitted, the vector stays), aspect?: % (radial, conic and diamond: the extent's height / width across the vector, a negative one mirroring a conic's sweep and an error for the other kinds; default: kept), focal?: [x,y] (document coordinates) | null (radial: the focal point, where the first stop sits, pulled inside the extent ellipse; null centres it; default: it keeps its place in the ellipse; an error on a conic or diamond gradient), typePath?: selected type path object id (only with type paths selected and no ids or id; edits that path alone), ids?|id?, stroke?: bool (default: the targeted item's kind, else the active proxy), item?: fill/stroke item index|null (alias: index; omitted: the Appearance panel's active item when it is of the edited kind), aligned?: bool (as paint.editGradient), target?: \"object\"|\"contents\", index?: appearance item index (as item)} set the gradient vector, aspect ratio and focal point (solid paints become the default gradient; with characters selected by the Type tool and no ids, id, item or index, only theirs, as paint.editGradient; whole type without a targeted item sets it in text space on the runs containing characters or the insertion style for empty text). On a path directly in a graph series, the graph also stores the gradient with its placement relative to the path's box when it is on the topmost visible fill or stroke, and every path of the series takes it at the same place on its own box (docs/mcp.md); on a graph label's row, or on a graph's axis line, tick mark or radar ring, the graph stores that object's topmost visible fill and stroke rows for every label or line of its kind (a gradient without its vector), and on its characters their gradient without the vector this command sets, fitted to each label or line with the aspect ratio and focal point; without item, a Live Paint group's faces take a fill edit and its edges take a stroke edit",
            has_doc,
            set_gradient_geom
        ),
        cmd!(
            "gradient.selectStop",
            "Select Gradient Stop",
            [],
            None,
            "{index: stop index (0 = the start) | null to clear} select a stop of the gradient behind the active proxy (the displayed editable gradient while the Gradient tool shows a vector annotator, otherwise the selected art's paint or the default paint; the default paint's while the Live Paint Bucket, or with the Fill proxy in front the Shape Builder, is the active tool), and with an index clear the selected midpoint (`gradient.selectMidpoint`) when it is on the same gradient (null clears only the stop): the stop the Gradient tool's annotator, the Gradient and Color panels and Delete/arrow keys act on; Undo selects the stop that was selected before the step it undoes, and Redo the stop that was selected before that Undo; refused while an object of a symbol instance's art is selected, except while the proxy in front shows the default paint that way → {index}",
            always,
            select_stop
        ),
        cmd!(
            "gradient.selectMidpoint",
            "Select Gradient Midpoint",
            [],
            None,
            "{index: index of the stop the midpoint follows (0 = between the first two stops) | null to clear} select the midpoint diamond between stop `index` and the next stop of the gradient behind the active proxy (the displayed gradient while the Gradient tool shows a vector annotator), as a click on it in the Gradient panel does, and with an index clear the selected stop when it is on the same gradient, the stop a running preview shows as selected included (null clears only the midpoint): the panel's Location field then shows and sets that midpoint; Undo selects the midpoint that was selected before the step it undoes, and Redo the midpoint that was selected before that Undo; null clears the midpoint on a gradient of any kind; refused with an index on a freeform gradient unless the proxy in front shows the Live Paint Bucket's default paint or the Shape Builder's default fill, and with either value while an object of a symbol instance's art is selected, except while the proxy in front shows the default paint that way → {index}",
            always,
            select_midpoint
        ),
    ]
}

/// The gradient behind the active proxy ([`Session::proxy_paints`]).
pub(crate) fn active_gradient(s: &Session) -> Option<GradientPaint> {
    let (fill, stroke) = s.proxy_paints();
    match if s.fill_active { fill } else { stroke } {
        Paint::Gradient(g) => Some(*g),
        _ => None,
    }
}

fn select_stop(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "gradient.selectStop";
    // No document is needed for the default paint's gradient, so this does not use `refuse_symbol_part`.
    // While the Live Paint Bucket is active the proxies show the default paint (the Shape Builder's
    // Fill proxy does too), whose stops can be selected with a part picked.
    if !s.tool_paints(!s.fill_active) && s.active().is_some_and(|st| st.selection.symbol_part.is_some()) {
        return Err(super::brushsym::part_only());
    }
    let index = match p.get("index") {
        None => return Err(bad(C, "missing `index` (a stop index, or null to clear)")),
        Some(Value::Null) => None,
        Some(v) => {
            let i = v.as_u64().map(index).ok_or_else(|| bad(C, "`index` must be a whole number or null"))?;
            let n = active_gradient(s).ok_or_else(|| bad(C, "the active paint is not a gradient"))?.gradient.stops.len();
            if i >= n {
                return Err(bad(C, format!("no stop {i} (the gradient has {n})")));
            }
            Some(i)
        }
    };
    if index.is_some() && s.gradient_mid.is_some_and(|(_, owner)| owner == StopOwner::of(s)) {
        s.gradient_mid = None;
    }
    s.gradient_stop = index.map(|i| (i, StopOwner::of(s)));
    s.gradient_stop_writes = s.gradient_stop_writes.wrapping_add(1);
    s.record_gradient_selection();
    // A stop selected while previews run replaces the stop they show as selected.
    if let Some(it) = s.active_mut().and_then(|st| st.interaction.as_mut()) {
        it.shown_stop = None;
    }
    let uid = s.active().map(|st| st.uid);
    if let Some(held) = s.held_interaction.as_mut().filter(|held| Some(held.uid) == uid) {
        held.interaction.shown_stop = None;
    }
    Ok(json!({ "index": index }))
}

fn select_midpoint(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "gradient.selectMidpoint";
    if !s.tool_paints(!s.fill_active) && s.active().is_some_and(|st| st.selection.symbol_part.is_some()) {
        return Err(super::brushsym::part_only());
    }
    let index = match p.get("index") {
        None => return Err(bad(C, "missing `index` (the index of the stop the midpoint follows, or null to clear)")),
        Some(Value::Null) => None,
        Some(v) => {
            let i = v.as_u64().map(index).ok_or_else(|| bad(C, "`index` must be a whole number or null"))?;
            let g = active_gradient(s).ok_or_else(|| bad(C, "the active paint is not a gradient"))?;
            if g.gradient.kind == GradientKind::Freeform && !s.tool_paints(!s.fill_active) {
                return Err(bad(C, "a freeform gradient has no midpoints"));
            }
            let n = g.gradient.stops.len();
            if n < 2 || i > n - 2 {
                return Err(bad(C, format!("no midpoint after stop {i} (the gradient has {n} stops)")));
            }
            Some(i)
        }
    };
    if index.is_some() && s.gradient_stop.is_some_and(|(_, owner)| owner == StopOwner::of(s)) {
        s.gradient_stop = None;
    }
    // Selecting or clearing a midpoint invalidates this gradient's temporary stop marker.
    {
        let owner = StopOwner::of(s);
        let same = |shown: &mut Option<ShownStop>| {
            if shown.as_ref().is_some_and(|shown| shown.owner == owner) {
                *shown = None;
            }
        };
        if let Some(it) = s.active_mut().and_then(|st| st.interaction.as_mut()) {
            same(&mut it.shown_stop);
        }
        let uid = s.active().map(|st| st.uid);
        if let Some(held) = s.held_interaction.as_mut().filter(|held| Some(held.uid) == uid) {
            same(&mut held.interaction.shown_stop);
        }
    }
    s.select_gradient_midpoint(index);
    s.gradient_midpoint_writes = s.gradient_midpoint_writes.wrapping_add(1);
    s.record_gradient_selection();
    Ok(json!({ "index": index }))
}

/// The selected gradient stop, midpoint diamond and freeform point, each with whose gradient it was selected on, as an
/// undo step keeps them ([`crate::HistoryEntry`]): Undo puts back the ones from before the step, and Redo the ones
/// from before it was undone, so each names the same stop or point in the stops and points the step puts back.
/// A step that an undo group records also keeps, apart from the marks on art, the default-paint marks from the start
/// of the group (`defaults`), so Undo can put back either one. The step Undo turns into a Redo step keeps the undone
/// step's marks (`undone`), and Redo records them again on the step it turns back into an Undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GradientMarks {
    stop: Option<(usize, StopOwner)>,
    mid: Option<(usize, StopOwner)>,
    point: Option<(usize, StopOwner)>,
    defaults: [Option<(usize, StopOwner)>; 3],
    undone: Option<[Option<(usize, StopOwner)>; 6]>,
}

impl GradientMarks {
    pub(crate) fn new(stop: Option<(usize, StopOwner)>, mid: Option<(usize, StopOwner)>, point: Option<(usize, StopOwner)>) -> Self {
        Self { stop, mid, point, defaults: [None; 3], undone: None }
    }

    fn map(self, f: impl Fn(Option<(usize, StopOwner)>) -> Option<(usize, StopOwner)>) -> Self {
        Self { stop: f(self.stop), mid: f(self.mid), point: f(self.point), defaults: self.defaults.map(&f), undone: self.undone.map(|u| u.map(&f)) }
    }

    /// These marks, for the Redo step that Undo of the step holding `step` makes, keeping `step`'s own marks.
    pub(crate) fn undoing(self, step: Self) -> Self {
        let [stop, mid, point] = step.defaults;
        Self { undone: Some([step.stop, step.mid, step.point, stop, mid, point]), ..self }
    }

    /// The marks Redo records on the Undo step it makes: `now`, and where a mark of `now` is one of the two marks of a
    /// kind that the step Undo turned into the Redo step holding these kept, the other one beside it.
    pub(crate) fn redoing(self, now: Self) -> Self {
        let Some([stop, mid, point, stop_d, mid_d, point_d]) = self.undone else { return now };
        let pair = |cur: Option<(usize, StopOwner)>, art: Option<(usize, StopOwner)>, default: Option<(usize, StopOwner)>| match cur {
            Some(_) if cur == art => (cur, default),
            Some(_) if cur == default => (art, default),
            _ => (cur, None),
        };
        let [now_stop_d, now_mid_d, now_point_d] = now.defaults;
        let (stop, stop_d) = if now_stop_d.is_some() { (now.stop, now_stop_d) } else { pair(now.stop, stop, stop_d) };
        let (mid, mid_d) = if now_mid_d.is_some() { (now.mid, now_mid_d) } else { pair(now.mid, mid, mid_d) };
        let (point, point_d) = if now_point_d.is_some() { (now.point, now_point_d) } else { pair(now.point, point, point_d) };
        // A stop and a midpoint are never selected on one gradient: a recovered mark gives way to a newer mark of the
        // other kind on the same gradient.
        let owners = |a: Option<(usize, StopOwner)>, b: Option<(usize, StopOwner)>| [a, b].into_iter().flatten().map(|(_, o)| o).collect::<Vec<_>>();
        let (now_stops, now_mids) = (owners(now.stop, now_stop_d), owners(now.mid, now_mid_d));
        let recovered = |m: Option<(usize, StopOwner)>, kept: [Option<(usize, StopOwner)>; 2], other: &[StopOwner]| {
            m.filter(|(_, o)| kept.contains(&m) || !other.contains(o))
        };
        let (stop, stop_d) = (recovered(stop, [now.stop, now_stop_d], &now_mids), recovered(stop_d, [now.stop, now_stop_d], &now_mids));
        let (mid, mid_d) = (recovered(mid, [now.mid, now_mid_d], &now_stops), recovered(mid_d, [now.mid, now_mid_d], &now_stops));
        Self { stop, mid, point, defaults: [stop_d, mid_d, point_d], undone: None }
    }

    /// Keep the edit's art marks, and the default-paint marks captured with the group's paints beside them.
    pub(crate) fn with_group_defaults(self, group: Self) -> Self {
        let art = |edit: Option<(usize, StopOwner)>| edit.filter(|(_, o)| o.source.is_some() && o.painter.is_none());
        let default = |start: Option<(usize, StopOwner)>| start.filter(|(_, o)| o.source.is_none() || o.painter.is_some());
        Self {
            stop: art(self.stop),
            mid: art(self.mid),
            point: art(self.point),
            defaults: [default(group.stop), default(group.mid), default(group.point)],
            undone: None,
        }
    }

    /// Keep object marks and default-paint marks whose fill or stroke matches the snapshot the reverse step restores.
    pub(crate) fn matching_defaults(self, now: &vectorcraft_tools::PaintDefaults, restored: &vectorcraft_tools::PaintDefaults) -> Self {
        self.map(|mark| {
            mark.filter(|(_, o)| {
                (o.source.is_some() && o.painter.is_none()) || if o.fill { now.fill == restored.fill } else { now.stroke == restored.stroke }
            })
        })
    }

    /// Clear marks on art in the document being restored, keeping default-paint marks.
    pub(crate) fn without_art_in(self, doc: u64) -> Self {
        self.map(|mark| mark.filter(|(_, o)| !o.restored_with(doc, false)))
    }
}

impl Session {
    /// The selected stop, midpoint diamond and freeform point now.
    pub(crate) fn gradient_marks(&self) -> GradientMarks {
        GradientMarks::new(self.gradient_stop, self.gradient_mid, self.freeform_point)
    }

    /// Select the stop, midpoint diamond and freeform point `marks` holds.
    pub(crate) fn put_gradient_marks(&mut self, marks: GradientMarks) {
        let [stop, mid, point] = marks.defaults;
        self.gradient_stop = marks.stop.or(stop);
        self.gradient_mid = marks.mid.or(mid);
        self.freeform_point = marks.point.or(point);
    }

    /// After Undo or Redo in document `doc`: each of the selected stop, midpoint diamond and freeform point keeps its
    /// current mark on another document's art. A default-paint mark stays only when the step leaves its fill or stroke
    /// unchanged; `paints` holds the defaults before and after a restore. Otherwise it takes this document's mark in
    /// `marks` when the step puts that mark's gradient back, and is cleared when it does not.
    pub(crate) fn restore_gradient_marks(
        &mut self,
        doc: u64,
        marks: GradientMarks,
        paints: Option<(&vectorcraft_tools::PaintDefaults, &vectorcraft_tools::PaintDefaults)>,
        restore_row: bool,
    ) {
        let paint_restored = paints.is_some();
        let kept = match paints {
            Some((before, after)) => self.gradient_marks().matching_defaults(before, after),
            None => self.gradient_marks(),
        };
        self.put_gradient_marks(kept);
        self.apply_restored_gradient_marks(doc, marks, paint_restored, restore_row);
    }

    /// Apply a document's saved marks after invalidating current marks whose default paints changed. When a step
    /// keeps both a mark on art and a default-paint mark of one kind, the one on the gradient behind the active proxy
    /// is put back, else the one on art. `restore_row` lets marks select their row only when history
    /// did not supply an explicit row snapshot.
    pub(crate) fn apply_restored_gradient_marks(&mut self, doc: u64, marks: GradientMarks, paint_restored: bool, restore_row: bool) {
        let ours = |m: &Option<(usize, StopOwner)>| m.is_some_and(|(_, o)| o.restored_with(doc, paint_restored));
        // Marks selected on an Appearance row other than the top one put that row back as the active item when the step
        // restores the selection they were made with, no row is active, every restored mark was made on that row and
        // no mark kept on a default paint would stop matching.
        let st = self.active();
        let on_selection = |o: &StopOwner| {
            st.is_some_and(|st| o.doc == Some(st.uid) && o.object == st.selection.objects.first().copied()) && o.fill == self.fill_active && !o.part
        };
        let current = [self.gradient_stop, self.gradient_mid, self.freeform_point];
        // A kind whose current mark stays (on another open document's gradient) does not take a restored one.
        let stays = |now: &Option<(usize, StopOwner)>| {
            now.is_some_and(|(_, o)| o.doc.is_none_or(|doc| self.docs.iter().any(|st| st.uid == doc))) && !ours(now)
        };
        let restored: Vec<StopOwner> = current
            .iter()
            .zip([marks.stop, marks.mid, marks.point])
            .filter(|(now, m)| !stays(now) && ours(m))
            .filter_map(|(_, m)| m.map(|(_, o)| o))
            .collect();
        // Marks left on a closed document's gradients are dropped below, so they keep nothing here. A kept default-paint
        // mark made in another open document with no row active there keeps matching, since the row activated here is
        // this document's; one made on a row would lose that row.
        let unaffected = |o: &StopOwner| o.item.is_none() && o.doc.is_some_and(|doc| st.is_none_or(|st| st.uid != doc));
        let kept_default =
            current.iter().any(|now| stays(now) && now.is_some_and(|(_, o)| (o.source.is_none() || o.painter.is_some()) && !unaffected(&o)));
        // A restored default-paint mark that Undo keeps, on either side, stops matching once a row it was not recorded
        // on is active. A default mark beside an art mark of the same kind is kept only when it matches the proxy now.
        let now_owner = StopOwner::of(self);
        let defaults: Vec<StopOwner> = current
            .iter()
            .zip([marks.stop, marks.mid, marks.point])
            .zip(marks.defaults)
            .filter(|((now, art), m)| !stays(now) && ours(m) && (!ours(art) || m.is_some_and(|(_, o)| o == now_owner)))
            .filter_map(|(_, m)| m.map(|(_, o)| o))
            .collect();
        let item = restored.first().and_then(|o| o.item).filter(|i| restored.iter().all(|o| on_selection(o) && o.item == Some(*i)));
        let restored_default = item.is_some_and(|i| defaults.iter().any(|d| d.item != Some(i)));
        if let Some(item) = item
            && restore_row
            && !kept_default
            && !restored_default
            && self.appearance_item().is_none()
        {
            self.reactivate_appearance_item(item);
        }
        let owner = StopOwner::of(self);
        let pick = |now: Option<(usize, StopOwner)>, art: Option<(usize, StopOwner)>, default: Option<(usize, StopOwner)>| {
            let now = now.filter(|(_, o)| o.doc.is_none_or(|doc| self.docs.iter().any(|st| st.uid == doc)));
            if now.is_some() && !ours(&now) {
                return now;
            }
            let (art, default) = (art.filter(|_| ours(&art)), default.filter(|_| ours(&default)));
            if default.is_some_and(|(_, o)| o == owner) { default } else { art.or(default) }
        };
        let [stop_d, mid_d, point_d] = marks.defaults;
        let (stop, mid, point) = (
            pick(self.gradient_stop, marks.stop, stop_d),
            pick(self.gradient_mid, marks.mid, mid_d),
            pick(self.freeform_point, marks.point, point_d),
        );
        self.put_gradient_marks(GradientMarks::new(stop, mid, point));
        // Undo, Redo and group cancellation restore an authoritative selection, including
        // deselection. A later dropped press must keep it rather than a stale point index.
        if let Some(point) = &mut self.press_point {
            *point = self.freeform_point;
        }
    }

    /// The Gradient panel's selected midpoint diamond, the one after stop `i`, while the gradient it was selected on
    /// is still the one behind the active proxy. Callers check it against the stop count.
    pub fn selected_gradient_midpoint(&self) -> Option<usize> {
        self.gradient_mid.filter(|(_, owner)| *owner == StopOwner::of(self)).map(|(i, _)| i)
    }

    /// Select the midpoint diamond after stop `index` of the gradient behind the active proxy, or none.
    fn select_gradient_midpoint(&mut self, index: Option<usize>) {
        self.gradient_mid = index.map(|i| (i, StopOwner::of(self)));
    }
}

/// Whose gradient a selected stop belongs to: the active document, its first selected object
/// (None: the default paint), whether a part of a symbol instance's art is picked, the proxy in
/// front, the Appearance panel's active item and the tool the proxy in front shows the default
/// paint for (the Live Paint Bucket, or the Shape Builder's Fill proxy). Selecting other art,
/// picking a part of the instance, switching between frame and character paint, toggling the proxy, picking another item or choosing such a
/// tool or leaving it leaves no stop selected, and so does selecting other characters with the Type
/// tool. The Gradient panel keys its selected midpoint
/// diamond and its fields' unfinished values by it as well ([`Session::gradient_owner`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StopOwner {
    /// The active document's uid, which stays the same when its tab moves.
    doc: Option<u64>,
    object: Option<NodeId>,
    /// The object whose paint the active proxy shows, including the Gradient tool's displayed
    /// editable gradient and the next object after a Live Paint group without faces or edges.
    source: Option<NodeId>,
    /// The paint row on `source` (`None`: topmost), independently of the panel's raw row.
    source_item: Option<usize>,
    part: bool,
    type_paths: bool,
    fill: bool,
    item: Option<usize>,
    /// The tool whose color the proxy in front stood for ([`Session::painting_tool`]).
    painter: Option<&'static str>,
    /// The characters whose paint the proxy shows ([`Session::proxy_text_selection`]).
    characters: Option<(NodeId, usize, usize, bool)>,
    freeform_mark: Option<(u64, u64)>,
}

/// Counts successful stop and midpoint selection commands on one gradient while this watch is held.
#[derive(Clone, Debug)]
pub struct GradientSelections(Arc<AtomicU64>);

impl GradientSelections {
    /// The number of commands since the watch began, including the same index or none, wrapping at `u64::MAX`.
    pub fn count(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

impl StopOwner {
    /// A named frame's resolved paint, independent of the first selected object's proxy.
    pub(crate) fn type_path(s: &Session, id: NodeId, item: Option<usize>, fill: bool) -> Self {
        Self { source: Some(id), source_item: item, type_paths: true, fill, painter: None, characters: None, ..Self::of(s) }
    }

    /// Resolve the proxy for the kind and row the point edit will change, or for the selected
    /// characters it will change (`on_characters`).
    pub(crate) fn for_paint(s: &Session, fill: bool, item: Option<Option<usize>>, on_characters: bool) -> Self {
        let source = s.proxy_source(!fill).map(|(n, row)| (n.id, row));
        Self {
            fill,
            source: source.map(|(id, _)| id),
            source_item: item.unwrap_or(source.and_then(|(_, row)| row)),
            painter: s.painting_tool(!fill),
            characters: s.proxy_text_selection().filter(|_| on_characters),
            ..Self::of(s)
        }
    }

    /// The frame and row of a frame mark, independent of the other selected frames.
    pub(crate) fn type_path_target(self) -> Option<(NodeId, Option<usize>)> {
        self.type_paths.then_some((self.source?, self.source_item))
    }

    pub(crate) fn of(s: &Session) -> Self {
        let st = s.active();
        let source = s.proxy_source(!s.fill_active).map(|(n, item)| (n.id, item));
        Self {
            doc: st.map(|d| d.uid),
            object: st.and_then(|d| d.selection.objects.first().copied()),
            source: source.map(|(id, _)| id),
            source_item: source.and_then(|(_, item)| item),
            part: st.is_some_and(|d| d.selection.symbol_part.is_some()),
            type_paths: source.is_some() && st.is_some_and(|d| d.selection.is_type_paths()),
            fill: s.fill_active,
            item: s.appearance_item(),
            painter: s.painting_tool(!s.fill_active),
            characters: s.proxy_text_selection(),
            freeform_mark: None,
        }
    }

    /// The tool whose gradient the stop is on; None for the selection's paint.
    pub(crate) fn painter(&self) -> Option<&'static str> {
        self.painter
    }

    /// The point tag and its selection scope, stored only for a point added to several paints.
    pub(crate) fn with_freeform_mark(mut self, mark: Option<(u64, u64)>) -> Self {
        self.freeform_mark = mark;
        self
    }

    pub(crate) fn freeform_mark(self) -> Option<(u64, u64)> {
        self.freeform_mark
    }

    /// Point count on this mark's paint, even when another proxy or object is active.
    pub(crate) fn freeform_point_count(self, s: &Session) -> Option<usize> {
        Some(self.freeform_points(s)?.points.len())
    }

    /// Fitted points of the marked paint, including text frames and selected characters.
    pub(crate) fn freeform_points(self, s: &Session) -> Option<vectorcraft_color::Freeform> {
        let st = s.docs.iter().find(|st| Some(st.uid) == self.doc)?;
        if let Some(scope) = self.characters {
            return super::freeform::characters_freeform(&st.doc, scope, !self.fill).map(|(points, _)| points);
        }
        let n = st.doc.node(self.source?)?;
        let frame = self.type_paths.then(|| super::typepath::shape_of(n)).flatten();
        let n = if self.type_paths { frame.as_ref()? } else { n };
        n.proxy_freeform(!self.fill, self.source_item).map(|(points, _)| points)
    }

    /// Whether Undo or Redo in document `doc` puts back the gradient this stop is on: the gradient of an object in
    /// `doc`, or the paint defaults while `doc` was active, when the step puts those back too (`paint_restored`).
    fn restored_with(&self, doc: u64, paint_restored: bool) -> bool {
        self.doc == Some(doc) && ((self.painter.is_none() && self.source.is_some()) || paint_restored)
    }
}

/// The stop a running preview shows as selected ([`Session::preview_stop`]): its index, or none, among the stops
/// it was shown among, and the gradient they are on.
#[derive(Clone, Debug)]
pub(crate) struct ShownStop {
    index: Option<usize>,
    stops: Vec<GradientStop>,
    owner: StopOwner,
}

/// The drawing paints affected by an edit from the Gradient panel.
#[derive(PartialEq)]
pub struct GradientEditPaints(Vec<EditedPaint>);

impl GradientEditPaints {
    /// Whether every edited paint satisfies `matches`.
    /// A target without a paint row counts as `Paint::None`.
    pub fn all_paints_match(&self, mut matches: impl FnMut(&Paint) -> bool) -> bool {
        self.0
            .iter()
            .all(|target| if target.paints.is_empty() { matches(&Paint::None) } else { target.paints.iter().all(|paint| matches(&paint.paint)) })
    }

    /// Whether the selected freeform point of every edited paint has this color: the point added with `tag`
    /// ([`Session::added_freeform_point_tag`]), else the one at `index`.
    pub fn all_freeform_point_colors_match(&self, index: usize, tag: Option<u64>, color: Color) -> bool {
        self.0.iter().all(|target| {
            !target.paints.is_empty()
                && target.paints.iter().all(|paint| {
                    let Paint::Gradient(gradient) = &paint.paint else { return false };
                    if gradient.gradient.kind != GradientKind::Freeform {
                        return false;
                    }
                    let freeform = gradient.freeform_on(paint.freeform_bounds.unwrap_or(Rect::ZERO));
                    let point = match tag {
                        Some(tag) => freeform.points.iter().find(|point| point.selection_tag == tag),
                        None => freeform.points.get(index),
                    };
                    point.is_some_and(|point| point.color == color)
                })
        })
    }
}

#[derive(PartialEq)]
struct EditedPaint {
    id: NodeId,
    item: Option<usize>,
    paints: Vec<GradientTargetPaint>,
}

#[derive(PartialEq)]
struct GradientTargetPaint {
    paint: Paint,
    freeform_bounds: Option<Rect>,
}

impl GradientTargetPaint {
    fn new(paint: Paint, bounds: impl FnOnce() -> Option<Rect>) -> Self {
        let freeform_bounds = match &paint {
            Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform && !g.has_freeform_points() => bounds(),
            _ => None,
        };
        Self { paint, freeform_bounds }
    }

    fn character(paint: Paint, text: &TextObject, stroke: bool, stroke_width: f64) -> Self {
        Self::new(paint, || {
            let bounds = text.local_bounds();
            Some(if stroke { stroke_paint_bounds(bounds, stroke_width) } else { bounds })
        })
    }

    fn row(node: &Node, index: Option<usize>, stroke: bool) -> Vec<Self> {
        node.appearance
            .paint_at(index, !stroke)
            .cloned()
            .into_iter()
            .map(|paint| Self::new(paint, || item_paint_bounds(node, index, !stroke)))
            .collect()
    }
}

impl Session {
    /// A new ramp whose first stop carries an existing solid fill's color and link.
    pub fn gradient_from_fill_color(&self, fill: &Paint) -> Option<GradientPaint> {
        let Paint::Solid { color, swatch, tint } = fill else { return None };
        let model = super::paint::new_color_model(self, &Value::Null);
        let mut ramp = gradient_for_edit(&Paint::None, model.as_ref());
        ramp.gradient.stops.first_mut()?.set_color(*color, swatch.clone().map(|name| (name, *tint)));
        if let Ok(st) = self.doc() {
            st.doc.source_stops(&mut ramp.gradient);
        }
        Some(ramp)
    }

    /// Does `paint.editGradient` without `ids` edit objects on the fill (or the stroke, `stroke`)? It does not
    /// while the active tool paints with the chosen fill (or stroke: [`Session::tool_paints`]) or when nothing it
    /// can paint is selected (a Live Paint group stands only for its faces in a fill edit and its edges in a stroke
    /// edit): it then edits no object and takes no `aspect`.
    pub fn gradient_edit_has_objects(&self, stroke: bool) -> bool {
        let p = json!({ "stroke": stroke });
        if super::paint::for_tool(self, &p, stroke) {
            return false;
        }
        if super::typepath::gradient_targets(self, &p).is_ok_and(|ids| !ids.is_empty()) {
            return true;
        }
        item_target(self, &p, "paint.editGradient")
            .is_ok_and(|item| item.of_kind(self, !stroke).targets_for(self, &p, !stroke).is_ok_and(|ids| !ids.is_empty()))
    }

    /// Snapshot the fills the Gradient panel classifies, with their first paint as the seed.
    /// A character selection reads the selected ranges, including Select All across threaded
    /// frames. A caret keeps whole-object scope.
    pub fn gradient_fill_paints(&self) -> Result<(Paint, GradientEditPaints)> {
        if let Some((id, start, end, _)) = self.proxy_text_selection() {
            let story = super::textedit::editing_story(self);
            let ranges = if story.is_empty() { vec![(id, start, end)] } else { story.into_iter().map(|id| (id, 0, usize::MAX)).collect() };
            let out = self.character_edit_paints(false, ranges)?;
            let first = out.iter().flat_map(|target| &target.paints).next().map_or(Paint::None, |target| target.paint.clone());
            return Ok((first, GradientEditPaints(out)));
        }
        Ok((self.proxy_paints().0, self.gradient_edit_paints(false)?))
    }

    /// The fills (or strokes) of the given text ranges, by type object, in document coordinates.
    fn character_edit_paints(&self, stroke: bool, ranges: Vec<(NodeId, usize, usize)>) -> Result<Vec<EditedPaint>> {
        let doc = &self.doc()?.doc;
        let mut out = Vec::with_capacity(ranges.len());
        for (id, start, end) in ranges {
            let Some(NodeKind::Text(text)) = doc.node(id).map(|node| &node.kind) else { return Err(EngineError::NoNode(id)) };
            let mut runs = text.runs.clone();
            let mut paints = Vec::new();
            // Use the application path's range splitting and empty-text handling.
            vectorcraft_text::edit::style_range(&mut runs, start, end, |style| {
                let mut paint = if stroke { style.stroke.clone() } else { style.fill.clone() };
                // Paint application accepts document coordinates; text stores gradient geometry locally.
                if let Paint::Gradient(ramp) = &mut paint {
                    ramp.transform(text.xf);
                }
                paints.push(GradientTargetPaint::character(paint, text, stroke, style.stroke_width));
            });
            out.push(EditedPaint { id, item: None, paints });
        }
        Ok(out)
    }

    /// Snapshot the paints a gradient edit without explicit targets would write, by object and
    /// appearance item. Characters selected with the Type tool read their own paints, and selected
    /// type paths read their own rows. Whole text without an item uses the paints represented by its proxy.
    pub fn gradient_edit_paints(&self, stroke: bool) -> Result<GradientEditPaints> {
        const CMD: &str = "paint.editGradient";
        let p = json!({ "stroke": stroke });
        if super::paint::for_tool(self, &p, stroke) {
            return Ok(GradientEditPaints(Vec::new()));
        }
        let ranges = character_ranges(self);
        if !ranges.is_empty() {
            return Ok(GradientEditPaints(self.character_edit_paints(stroke, ranges)?));
        }
        let doc = &self.doc()?.doc;
        let paths = super::typepath::gradient_targets(self, &p)?;
        if !paths.is_empty() {
            let index = super::typepath::item(self, &p, &paths, !stroke, CMD)?;
            let mut out = vec![];
            for id in paths {
                let Some(shape) = doc.node(id).and_then(super::typepath::shape_of) else { continue };
                let item = index.or_else(|| shape.appearance.items.iter().rposition(|row| row.is_fill() != stroke));
                let paints = GradientTargetPaint::row(&shape, index, stroke);
                out.push(EditedPaint { id, item, paints });
            }
            return Ok(GradientEditPaints(out));
        }
        let rows = self.edited_rows(stroke)?;
        let mut out = Vec::with_capacity(rows.len());
        for (node, index) in rows {
            let (item, paints) = if index.is_none()
                && let NodeKind::Text(text) = &node.kind
            {
                let paints = text
                    .proxy_styles()
                    .map(|style| {
                        let paint = if stroke { &style.stroke } else { &style.fill };
                        GradientTargetPaint::character(paint.clone(), text, stroke, style.stroke_width)
                    })
                    .collect();
                (None, paints)
            } else {
                let item = index.or_else(|| node.appearance.items.iter().rposition(|row| row.is_fill() != stroke));
                (item, GradientTargetPaint::row(node, index, stroke))
            };
            out.push(EditedPaint { id: node.id, item, paints });
        }
        Ok(GradientEditPaints(out))
    }

    /// The objects that a gradient edit without explicit targets writes when no characters and no type paths are selected,
    /// each with its row. `None` stands for the topmost row, or for the characters of type without one.
    pub(super) fn edited_rows(&self, stroke: bool) -> Result<Vec<(&Node, Option<usize>)>> {
        const CMD: &str = "paint.editGradient";
        let p = json!({ "stroke": stroke });
        let doc = &self.doc()?.doc;
        let item = item_target(self, &p, CMD)?.of_kind(self, !stroke);
        let ids = item.targets_for(self, &p, !stroke)?;
        let ids = super::appearance::drop_design_art_rows(self, ids, item, !stroke, CMD)?;
        let mut rows = Vec::with_capacity(ids.len());
        for (id, item) in ids.iter().copied().zip(item.per_target(self, &ids)) {
            let (Some(node), Some(item)) = (doc.node(id), item) else { continue };
            rows.push((node, item.resolve(&node.appearance, !stroke, CMD)?));
        }
        Ok(rows)
    }

    /// The paints that a gradient edit writes on the selected objects when no characters and no type paths are selected:
    /// the object, the byte at which the run starts in its text (0 for a row of its appearance), and the paint.
    pub fn proxy_object_paints(&self, stroke: bool) -> Vec<(NodeId, usize, &Paint)> {
        let mut out = vec![];
        for (node, index) in self.edited_rows(stroke).unwrap_or_default() {
            match &node.kind {
                NodeKind::Text(text) if index.is_none() => {
                    let mut byte = 0;
                    for run in &text.runs {
                        out.push((node.id, byte, if stroke { &run.style.stroke } else { &run.style.fill }));
                        byte += run.text.len();
                    }
                }
                _ => out.extend(node.appearance.paint_at(index, !stroke).map(|paint| (node.id, 0, paint))),
            }
        }
        out
    }

    /// The selected gradient stop (`gradient.selectStop`), while the gradient it was selected on
    /// is still the one behind the active proxy. Callers check it against the stop count (an undo
    /// can remove stops).
    pub fn selected_stop(&self) -> Option<usize> {
        self.gradient_stop.filter(|(_, owner)| *owner == StopOwner::of(self)).map(|(i, _)| i)
    }

    /// The selected stop and the gradient it was selected on, whichever gradient that is.
    pub fn selected_stop_mark(&self) -> Option<(usize, StopOwner)> {
        self.gradient_stop
    }

    /// The selected midpoint and the gradient it was selected on, whichever gradient that is.
    pub fn selected_midpoint_mark(&self) -> Option<(usize, StopOwner)> {
        self.gradient_mid
    }

    /// Watch successful `gradient.selectStop` and `gradient.selectMidpoint` commands on `owner` from now on.
    /// Other gradients leave the count unchanged. Tracking lasts only while the returned watch or a clone is held;
    /// unused records are discarded when another watch begins or a selection command succeeds.
    pub fn gradient_selections_on(&mut self, owner: StopOwner) -> GradientSelections {
        self.gradient_selections.retain(|(_, count)| count.strong_count() > 0);
        let count = Arc::new(AtomicU64::new(0));
        self.gradient_selections.push((owner, Arc::downgrade(&count)));
        GradientSelections(count)
    }

    /// Counts successful `gradient.selectStop` commands, which write the one selected-stop slot, on any gradient,
    /// including the same index or none.
    pub fn gradient_stop_writes(&self) -> u64 {
        self.gradient_stop_writes
    }

    /// Counts successful `gradient.selectMidpoint` commands, which write the one selected-midpoint slot, on any gradient,
    /// including the same index or none.
    pub fn gradient_midpoint_writes(&self) -> u64 {
        self.gradient_midpoint_writes
    }

    fn record_gradient_selection(&mut self) {
        let owner = StopOwner::of(self);
        self.gradient_selections.retain(|(on, count)| {
            let Some(count) = Weak::upgrade(count) else { return false };
            if *on == owner {
                count.fetch_add(1, Ordering::Relaxed);
            }
            true
        });
    }

    /// Show stop `index` of the gradient behind the active proxy as the selected stop while the active document's
    /// interaction runs, or no stop for `None`, for a preview that moved the selected stop to another index or showed
    /// no stop selected ([`Session::shown_stop`]). The selected stop stays as it is: once the interaction is committed
    /// or canceled, the selected stop is shown again, and the caller selects the moved stop after a commit. Selecting a
    /// stop during the interaction ends the preview's choice. Returns false, and changes nothing, without an open
    /// interaction, without a gradient behind the active proxy or with no such stop.
    pub fn preview_stop(&mut self, index: Option<usize>) -> bool {
        if !self.in_interaction() {
            return false;
        }
        let Some(stops) = active_gradient(self).map(|g| g.gradient.stops) else { return false };
        if index.is_some_and(|i| i >= stops.len()) {
            return false;
        }
        let owner = StopOwner::of(self);
        let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) else { return false };
        it.shown_stop = Some(ShownStop { index, stops, owner });
        true
    }

    /// The stop shown as selected. While the open interaction's previews show a stop ([`Session::preview_stop`]) on
    /// the gradient behind the active proxy, it is that stop: at the index it was shown at while the stops are the
    /// ones it was shown among, else the only stop equal to it when it was the only one then, else none, so a later
    /// preview that changes the stop itself shows none, as the Gradient panel's Location gesture loses it. A preview
    /// that showed no stop shows none. Otherwise it is [`Session::selected_stop`]. The Color panel, the Gradient tool
    /// and the commands that act on the selected stop read this one. Callers check it against the stop count.
    pub fn shown_stop(&self) -> Option<usize> {
        let Some(shown) = self.active().and_then(|st| st.interaction.as_ref()).and_then(|it| it.shown_stop.as_ref()) else {
            return self.selected_stop();
        };
        if shown.owner != StopOwner::of(self) {
            return self.selected_stop();
        }
        let index = shown.index?;
        let stops = active_gradient(self)?.gradient.stops;
        if stops == shown.stops {
            return Some(index);
        }
        let stop = shown.stops.get(index)?;
        if shown.stops.iter().filter(|s| *s == stop).count() > 1 {
            return None;
        }
        let mut found = stops.iter().enumerate().filter(|(_, s)| *s == stop).map(|(i, _)| i);
        let at = found.next()?;
        found.next().is_none().then_some(at)
    }

    /// Whether the active document's open interaction holds a previewed stop choice, including a choice of no stop.
    pub fn previews_stop(&self) -> bool {
        self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.shown_stop.is_some())
    }

    /// Whose gradient the active proxy shows now, as a selected stop keeps it ([`StopOwner`]).
    pub fn gradient_owner(&self) -> StopOwner {
        StopOwner::of(self)
    }
}

type Parsed<T> = std::result::Result<T, String>;

/// The string `p` gives for `key`, read as [`super::text_param`] reads it: any other value is
/// "`{key}` must be a string", except a null in a saved step, which reads as left out.
pub(super) fn text<'a>(p: &'a Value, key: &str) -> Parsed<Option<&'a str>> {
    match super::given(p, key) {
        None => Ok(None),
        Some(Value::String(v)) => Ok(Some(v)),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

/// The swatch that `p` (a gradient or one of its stops) names. A null names none; any other value
/// that is not a string is an error.
fn swatch_name(p: &Value) -> Parsed<Option<&str>> {
    if p.get("swatch").is_some_and(Value::is_null) { Ok(None) } else { text(p, "swatch") }
}

/// Parse a kind name.
fn parse_kind(k: &str) -> Parsed<GradientKind> {
    GradientKind::parse(k).ok_or_else(|| format!("unknown gradient kind `{k}` (linear, radial, conic, diamond, freeform, contour)"))
}

fn edit_contour(paint: &mut GradientPaint, p: &Value) -> Parsed<()> {
    let Some(mut contour) = paint.contour() else {
        return if p.get("contour").is_none() { Ok(()) } else { Err("`contour` settings require a contour gradient".into()) };
    };
    if ["angle", "aspect", "start", "end", "focal", "focalOffset", "freeform"].iter().any(|key| p.get(*key).is_some()) {
        return Err("a contour gradient follows the shape's outline; use `contour.distance`, `contour.direction` and `contour.corners`".into());
    }
    if str_param(p, "strokeMode").and_then(StrokeGradientMode::parse).is_some_and(|mode| mode != StrokeGradientMode::Within) {
        return Err("a contour stroke grades from the edges of its outline; choose the Within stroke mode".into());
    }
    if let Some(settings) = p.get("contour") {
        let fields = settings.as_object().ok_or("`contour` must be an object")?;
        if let Some(key) = fields.keys().find(|k| !matches!(k.as_str(), "distance" | "direction" | "corners")) {
            return Err(format!("unknown contour setting `{key}` (distance, direction, corners)"));
        }
        if let Some(distance) = fields.get("distance") {
            contour.distance = distance.as_f64().ok_or("`contour.distance` must be a positive distance in points")?;
        }
        if !contour.valid() {
            return Err(format!(
                "`contour.distance` must be a positive distance in points up to {}",
                vectorcraft_color::ContourGradient::MAX_DISTANCE
            ));
        }
        if let Some(direction) = fields.get("direction") {
            contour.direction = match direction.as_str() {
                Some("inward") => vectorcraft_color::ContourDirection::Inward,
                Some("outward") => vectorcraft_color::ContourDirection::Outward,
                _ => return Err("`contour.direction` must be inward or outward".into()),
            };
        }
        if let Some(corners) = fields.get("corners") {
            let corners = corners.as_str().and_then(vectorcraft_color::ContourCorners::parse);
            contour.corners = corners.ok_or("`contour.corners` must be round or sharp")?;
        }
        paint.contour = Some(contour);
    }
    Ok(())
}

/// The `method` param of `p`, if given: how the colours between the stops mix.
fn method_param(p: &Value) -> Parsed<Option<GradientMethod>> {
    match p.get("method") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_str()
            .and_then(GradientMethod::parse)
            .map(Some)
            .ok_or_else(|| "`method` must be classic, perceptual, hue-clockwise or hue-counterclockwise".into()),
    }
}

/// The `midpoints` param of `p`, if given: the curve of midpoints off center.
fn midpoints_param(p: &Value) -> Parsed<Option<MidpointCurve>> {
    match p.get("midpoints") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_str().and_then(MidpointCurve::parse).map(Some).ok_or_else(|| "`midpoints` must be straight or smooth".into()),
    }
}

/// The `spread` param of `p`, if given: what the gradient paints past the ends of its stops.
fn spread_param(p: &Value) -> Parsed<Option<GradientSpread>> {
    match p.get("spread") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_str().and_then(GradientSpread::parse).map(Some).ok_or_else(|| "`spread` must be pad, repeat or reflect".into()),
    }
}

/// The `repeats` param of `p`, if given: how many times the stops run along the vector with
/// Repeat and Reflect, a whole number from 1 to [`MAX_REPEATS`].
fn repeats_param(p: &Value) -> Parsed<Option<u32>> {
    match p.get("repeats") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_f64()
            .filter(|n| n.fract() == 0.0 && (1.0..=f64::from(MAX_REPEATS)).contains(n))
            .map(|n| Some(n as u32))
            .ok_or_else(|| format!("`repeats` must be a whole number from 1 to {MAX_REPEATS}")),
    }
}

/// An error when `p` gives a spread other than pad for a gradient of `kind` that has no ends to
/// spread past (freeform).
fn spread_for(kind: GradientKind, p: &Value) -> Parsed<()> {
    match spread_param(p)? {
        Some(s) if !s.is_pad() && matches!(kind, GradientKind::Freeform | GradientKind::Contour) => {
            Err("`spread` applies to linear, radial, conic and diamond gradients".into())
        }
        _ => Ok(()),
    }
}

/// The `tint` (a percentage) of stop `i` as 0..1 ([`super::paint::tint_percent`]).
fn stop_tint(i: usize, percent: f64) -> Parsed<f32> {
    super::paint::tint_percent(percent).ok_or_else(|| format!("stop {i}: `{k}` must be from 0 to 100, not {percent}", k = "tint"))
}

/// The field of a resolved stop that holds the RGB color its swatch's tints are mixed from
/// ([`Document::own_ink`]). Only [`resolve_link`] sets it: one given in params is dropped or refused.
const TINT_SOURCE: &str = "tintSource";

/// Give the params `stop` the color, link, tint and [`TINT_SOURCE`] of the solid paint of a swatch
/// (`color`, `swatch` and `tint`).
fn resolve_link(d: &Document, stop: &mut Map<String, Value>, color: &Color, swatch: Option<String>, tint: f32) {
    stop.insert("color".into(), color_json(color));
    for key in ["swatch", "tint", TINT_SOURCE] {
        stop.remove(key);
    }
    let Some(name) = swatch else { return };
    if let Some(ink) = d.ink_color(&name).and_then(|ink| ink.tints) {
        stop.insert(TINT_SOURCE.into(), color_json(&ink));
    }
    stop.insert("swatch".into(), json!(name));
    stop.insert("tint".into(), json!(tint * 100.0));
}

/// The source of the tints of a stop of `color`, from the params `stop` that [`resolve_link`] resolved.
fn tint_source(stop: &Value, color: Color) -> Option<TintSource> {
    stop.get(TINT_SOURCE).and_then(color_value).map(|ink| TintSource { shown: color, ink })
}

/// `v` (params holding `stops`) with each stop that names a `swatch` resolved through `d`
/// ([`swatch_solid`]): a global or spot colour or a tint swatch gives the stop its colour, link and
/// tint, and the source of its tints, a process colour just its colour. A stop linked to a swatch that
/// no longer exists keeps the colour it gives.
pub(crate) fn link_stops(d: &Document, v: &Value) -> Parsed<Value> {
    let mut v = v.clone();
    let Some(stops) = v.get_mut("stops").and_then(Value::as_array_mut) else { return Ok(v) };
    for (i, st) in stops.iter_mut().enumerate() {
        if let Some(o) = st.as_object_mut() {
            o.remove(TINT_SOURCE);
        }
        let Some(name) = swatch_name(st).map_err(|e| format!("stop {i}: {e}"))?.map(str::to_string) else { continue };
        if d.swatch(&name).is_none() && st.get("color").is_some() {
            continue;
        }
        let tint = st
            .get("tint")
            .filter(|v| !v.is_null())
            .map(|v| v.as_f64().ok_or_else(|| format!("stop {i}: `{k}` must be a number", k = "tint")))
            .transpose()?;
        let tint = tint.map(|t| stop_tint(i, t)).transpose()?;
        let Paint::Solid { color, swatch, tint } = swatch_solid(d, &name, tint).map_err(|e| format!("stop {i}: {e}"))? else {
            continue;
        };
        let Some(o) = st.as_object_mut() else { continue };
        resolve_link(d, o, &color, swatch, tint);
    }
    Ok(v)
}

/// Stop colors to store, one per stop of `g` (params holding `stops`, before [`link_stops`]): the
/// color a stop gives and the color the document stores it as when it is new to the gradient, an
/// RGB color in a CMYK document becoming CMYK through the color settings
/// ([`super::paint::new_color`], with `p`'s `keepModel`). `None` for a stop that names a swatch,
/// which gives its color in the swatch's model, and for a color stored as given.
pub(crate) type StopColors = Vec<Option<(vectorcraft_color::Color, vectorcraft_color::Color)>>;

/// The [`StopColors`] of `g`'s stops.
pub(crate) fn stop_colors(s: &Session, p: &Value, g: &Value) -> StopColors {
    let stops = g.get("stops").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let stored = |st: &Value| {
        let c = st.get("color").and_then(color_value).filter(|_| str_param(st, "swatch").is_none())?;
        let to = super::paint::new_color(s, p, c);
        (to != c).then_some((c, to))
    };
    stops.iter().map(stored).collect()
}

/// `g` (params holding `stops`, resolved by [`link_stops`] in their order) for an edit of paint
/// `old`, with each stop's color replaced by the one `stored` ([`stop_colors`]) gives for it,
/// unless `old`'s stops already have that color. A freeform gradient's points are colored from the
/// stored colors, and a stop list sent back with only its positions changed keeps its colors.
pub(crate) fn with_stored_stops<'a>(g: &'a Value, old: &Paint, stored: &StopColors) -> std::borrow::Cow<'a, Value> {
    use std::borrow::Cow;
    if stored.iter().all(Option::is_none) {
        return Cow::Borrowed(g);
    }
    let had = |c: &vectorcraft_color::Color| matches!(old, Paint::Gradient(o) if o.gradient.stops.iter().any(|st| st.color == *c));
    let mut v = g.clone();
    let Some(stops) = v.get_mut("stops").and_then(Value::as_array_mut) else { return Cow::Borrowed(g) };
    for (st, sc) in stops.iter_mut().zip(stored) {
        let Some((from, to)) = sc.filter(|(from, _)| !had(from)) else { continue };
        if st.get("color").and_then(color_value) == Some(from)
            && let Some(o) = st.as_object_mut()
        {
            o.insert("color".into(), color_json(&to));
        }
    }
    Cow::Owned(v)
}

/// Parse `stops` params: at least two, each with a numeric `offset` (clamped to 0..1) and a valid
/// `color`; `opacity` is 0..1 (values above 1 are percentages) and `midpoint` is clamped to the
/// diamond's range; `swatch` and `tint` (%) keep a stop's link as given (resolve them first with
/// [`link_stops`]), and `plates` (C, M, Y, K, 0..1) the process inks a linked stop prints with its
/// spot ink. The result is sorted by offset.
pub(crate) fn parse_stops(v: &Value) -> Parsed<Vec<GradientStop>> {
    let arr = v.as_array().ok_or("`stops` must be an array")?;
    if arr.len() < 2 {
        return Err("a gradient needs at least two stops".into());
    }
    let mut out = arr
        .iter()
        .enumerate()
        .map(|(i, st)| {
            let num = |k: &str| st.get(k).map(|v| v.as_f64().ok_or_else(|| format!("stop {i}: `{k}` must be a number"))).transpose();
            let offset = num("offset")?.ok_or_else(|| format!("stop {i} needs `offset`"))?;
            let color = st.get("color").and_then(color_value).ok_or_else(|| format!("stop {i} needs a valid `color`"))?;
            let opacity = num("opacity")?.map(|o| if o > 1.0 { o / 100.0 } else { o }).unwrap_or(1.0);
            let swatch = swatch_name(st).map_err(|e| format!("stop {i}: {e}"))?.map(str::to_string);
            let tint = num("tint")?.filter(|_| swatch.is_some()).map_or(Ok(1.0), |t| stop_tint(i, t))?;
            let plates = match st.get("plates").filter(|_| swatch.is_some()) {
                None | Some(Value::Null) => None,
                Some(p) => Some(plates_param(p).ok_or_else(|| format!("stop {i}: `plates` must be four numbers from 0 to 1 (C, M, Y, K)"))?),
            };
            Ok(GradientStop {
                offset: offset.clamp(0.0, 1.0) as f32,
                color,
                opacity: opacity.clamp(0.0, 1.0) as f32,
                midpoint: num("midpoint")?.unwrap_or(0.5).clamp(0.13, 0.87) as f32,
                swatch,
                tint,
                plates,
                tints: tint_source(st, color),
                selection_tag: StopTag::default(),
            })
        })
        .collect::<Parsed<Vec<_>>>()?;
    out.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    Ok(out)
}

/// A stop's `plates` param: the process inks (C, M, Y, K, 0..1) printed with its spot swatch.
fn plates_param(v: &Value) -> Option<[f32; 4]> {
    let a = v.as_array().filter(|a| a.len() == 4)?;
    let mut out = [0.0f32; 4];
    for (o, x) in out.iter_mut().zip(a) {
        let x = x.as_f64().filter(|x| x.is_finite())?;
        *o = x.clamp(0.0, 1.0) as f32;
    }
    Some(out)
}

/// Parse a gradient paint object (the `gradient` param of `paint.setFill`). Lossless for everything
/// `vectorcraft_tools::params::gradient_params` writes, except an aspect past [`GradientGeom::ASPECT_RANGE`], which is
/// held to that range. With `fits` (`fitGradient`) the gradient keeps such an aspect, as a gradient swatch does, from
/// a millionth to a million.
pub(crate) fn parse_gradient(g: &Value, fits: bool) -> Parsed<GradientPaint> {
    if !g.is_object() {
        return Err("`gradient` must be an object".into());
    }
    let kind = text(g, "kind")?.map(parse_kind).transpose()?.unwrap_or_default();
    let stops = g.get("stops").map(parse_stops).transpose()?.unwrap_or_else(|| Gradient::default().stops);
    let mut gp = GradientPaint::new(Gradient::new(kind, stops));
    edit_contour(&mut gp, g)?;
    gp.gradient.dither = match g.get("dither") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or("`dither` must be true or false")?,
    };
    gp.gradient.method = method_param(g)?.unwrap_or_default();
    gp.gradient.midpoints = midpoints_param(g)?.unwrap_or_default();
    spread_for(kind, g)?;
    gp.gradient.spread = spread_param(g)?.unwrap_or_default();
    gp.gradient.repeats = repeats_param(g)?.unwrap_or(1);
    gp.angle = f64_or(g, "angle", 0.0);
    gp.swatch = swatch_name(g)?.map(str::to_string);
    let geom = GeomEdit::parse(g)?;
    let given = g.get("aspect").and_then(Value::as_f64).map(|a| a / 100.0).filter(|a| fits && (1e-6..=1e6).contains(&a.abs()));
    let aspect = geom.aspect.map(|a| aspect_for(kind, given.unwrap_or(a))).transpose()?;
    if matches!(kind, GradientKind::Conic | GradientKind::Diamond) {
        no_focal(&geom)?;
    }
    let offset = focal_offset_param(g, kind, &geom)?;
    if geom.vector.is_none() && kind.is_centered() {
        // Without a vector, each object the gradient fits has the aspect ratio and focal point.
        let mut shape = GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect: aspect.unwrap_or(1.0), focal: None };
        if let (Some(at), Some(frame)) = (offset, shape.unit_frame()) {
            shape.set_focal(Some(frame * at));
        }
        gp.shape = (shape.aspect != 1.0 || shape.focal.is_some()).then_some(shape);
    }
    if let Some((start, end)) = geom.vector {
        let mut g = GradientGeom { start, end, aspect: aspect.unwrap_or(1.0), focal: None };
        // Only a radial gradient has a focal point (as `paint.setGradientGeom` keeps it).
        if kind == GradientKind::Radial {
            g.set_focal(geom.focal.flatten());
        }
        gp.angle = g.angle_deg();
        gp.geom = Some(g);
    }
    if let Some(f) = g.get("freeform") {
        let f = super::freeform::parse_freeform(f)?;
        if kind == GradientKind::Freeform && g.get("stops").is_none() {
            gp.set_freeform(f);
        } else {
            gp.freeform = Some(f);
        }
    }
    Ok(gp)
}

/// The `focalOffset` param of a radial gradient without a vector: where its focal point lies from the
/// center, in fractions of the radius along the vector and of the radius across it.
fn focal_offset_param(g: &Value, kind: GradientKind, e: &GeomEdit) -> Parsed<Option<Point>> {
    let Some(v) = super::given(g, "focalOffset") else { return Ok(None) };
    if kind != GradientKind::Radial {
        return Err("`focalOffset` applies to radial gradients".into());
    }
    if e.vector.is_some() || e.focal.is_some() {
        return Err("`focalOffset` applies to a gradient without `start`, `end` and `focal`".into());
    }
    let number = |i: usize| v.get(i).and_then(Value::as_f64).filter(|n| n.is_finite());
    match (v.as_array().map(Vec::len), number(0), number(1)) {
        (Some(2), Some(along), Some(across)) => {
            // `set_focal` pulls the point inside the ellipse, and squares it for that.
            let size = along.abs().max(across.abs()).max(1.0);
            Ok(Some(Point::new(along / size, across / size)))
        }
        _ => Err("`focalOffset` must be [along, across]".into()),
    }
}

/// The `aspect` param (a percentage) as a ratio held to [`GradientGeom::ASPECT_RANGE`], its sign
/// kept: a negative one mirrors a conic gradient's sweep ([`aspect_for`]).
fn aspect_param(p: &Value) -> Parsed<Option<f64>> {
    p.get("aspect")
        .map(|v| {
            v.as_f64()
                .filter(|a| a.is_finite())
                .map(|a| GradientGeom::clamp_aspect(a / 100.0))
                .ok_or_else(|| "`aspect` must be a number (%)".to_string())
        })
        .transpose()
}

/// Aspect ratio `a` ([`aspect_param`]) for a gradient of `kind`: a negative one mirrors a conic's
/// sweep, and is an error for the other kinds.
fn aspect_for(kind: GradientKind, a: f64) -> Parsed<f64> {
    if a < 0.0 && kind != GradientKind::Conic {
        return Err("a negative `aspect` applies to conic gradients".into());
    }
    Ok(a)
}

/// An error when `e` gives a focal point: a conic or diamond gradient has none (`null` is allowed).
fn no_focal(e: &GeomEdit) -> Parsed<()> {
    match e.focal {
        Some(Some(_)) => Err("`focal` applies to radial gradients".into()),
        _ => Ok(()),
    }
}

/// Does the gradient fit the target, keeping the source's direction, aspect and relative focal point?
pub(super) fn fits_as_swatch(p: &Value) -> bool {
    super::paint::names_swatch(p) || p["fitGradient"] == true
}

/// The angle at which gradient swatch `g` fits an object: its `angle`, or the direction of its
/// vector when the two differ (a gradient turned with its art).
fn swatch_fit_angle(g: &GradientPaint) -> f64 {
    let Some(geom) = g.geom else { return g.angle };
    if matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Contour) {
        return g.angle;
    }
    let vector = geom.end - geom.start;
    if !vector.x.is_finite() || !vector.y.is_finite() || (vector.x == 0.0 && vector.y == 0.0) {
        return g.angle;
    }
    let angle = geom.angle_deg();
    let delta = (angle - g.angle % 360.0).abs().rem_euclid(360.0);
    if delta.min(360.0 - delta) > 1e-6 { angle } else { g.angle }
}

/// Fit a gradient with an `aspect` or a `focalOffset` and no vector to the object's bounds. A
/// gradient swatch fits those bounds and keeps its vector direction, aspect, and focal point's
/// relative position in the ellipse.
pub(crate) fn place_paint(paint: &Paint, p: &Value, bounds: Option<Rect>) -> Paint {
    place_as(paint, p, fits_as_swatch(p), bounds)
}

/// `paint`, given by the params `p`, as a style or a graph keeps it for all the type that shares it: a
/// gradient fits each object, at the angle and with the aspect ratio and focal point that
/// [`place_paint`] gives it on one. Freeform points are placed afresh on each object.
pub(crate) fn paint_for_each(paint: &Paint, p: &Value) -> Paint {
    match paint {
        Paint::Gradient(g) if !matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Contour) => {
            unplaced_in_shape(&place_paint(paint, p, Some(GraphicStyle::UNIT_BOX)))
        }
        _ => unplaced(paint),
    }
}

/// [`place_paint`] for a paint that a swatch gives (`swatch`), or one that is not a swatch.
pub(crate) fn place_as(paint: &Paint, p: &Value, swatch: bool, bounds: Option<Rect>) -> Paint {
    let pinned;
    let paint = match paint {
        Paint::Gradient(g) if swatch && g.geom.is_none() && g.own_shape().is_some() => {
            let mut g = g.clone();
            g.pin(GraphicStyle::UNIT_BOX);
            pinned = Paint::Gradient(g);
            &pinned
        }
        _ => paint,
    };
    let Paint::Gradient(g) = paint else { return paint.clone() };
    let given = g.geom.map(|geom| geom.drawn_as(g.gradient.kind));
    let aspect = match given {
        Some(geom) if swatch => (geom.aspect != 1.0).then(|| json!(geom.aspect * 100.0)),
        // Freeform points given with the paint stay where they were put.
        _ if g.freeform.is_some() && !swatch => return paint.clone(),
        // An aspect or a focal point given without a vector.
        None if g.own_shape().is_some() => {
            let mut g = g.clone();
            if let Some(bounds) = bounds {
                g.pin(bounds);
            }
            return Paint::Gradient(g);
        }
        // A swatch comes before a gradient given with it, whose aspect then is not read.
        None if super::paint::names_swatch(p) => None,
        None => p.get("gradient").and_then(|g| g.get("aspect")).cloned(),
        Some(_) => return paint.clone(),
    };
    let mut fitted = unplaced(paint);
    if swatch && let Paint::Gradient(gradient) = &mut fitted {
        gradient.angle = swatch_fit_angle(g);
    }
    let mut fitted = match aspect {
        Some(a) => apply_gradient_edit(&fitted, &json!({ "aspect": a }), bounds).unwrap_or(fitted),
        None => fitted,
    };
    if swatch
        && let Some(orig) = given
        && let Paint::Gradient(gradient) = &mut fitted
        && let Some(geom) = gradient.geom.as_mut()
    {
        // An imported gradient can have an aspect outside the range an explicit edit clamps to.
        // Applying its swatch keeps the aspect it was saved with, as rendering does.
        geom.aspect = orig.aspect;
    }
    if swatch
        && let (Some(before), Some(bounds), Paint::Gradient(gradient)) = (given, bounds, &mut fitted)
        && before.focal.is_some()
    {
        gradient.pin(bounds);
        if let Some(geom) = &mut gradient.geom {
            geom.keep_focal_from(&before);
        }
    }
    fitted
}

/// The fill or stroke for new art that swatch `paint` gives, and how it lies on the art it paints:
/// the swatch without its placement, at the angle it fits an object with.
pub(crate) fn swatch_for_new_art(paint: &Paint) -> (Paint, Option<SwatchPlace>) {
    let place = SwatchPlace::of(&place_as(paint, &Value::Null, true, Some(GraphicStyle::UNIT_BOX)));
    let mut current = unplaced(paint);
    if let (Paint::Gradient(current), Paint::Gradient(swatch)) = (&mut current, paint) {
        current.angle = swatch_fit_angle(swatch);
    }
    (current, place)
}

/// `paint`, a fill or stroke for new art with its swatch's shape ([`vectorcraft_tools::PaintDefaults::shown`]),
/// as an object whose fill or stroke has the box `bounds` takes it. A box without an extent places
/// no gradient: the first anchor of a path has one, and the path grows from there.
pub(crate) fn new_art_paint_on(paint: &Paint, bounds: Option<Rect>) -> Paint {
    match bounds.filter(|b| b.width().max(b.height()) > 0.0) {
        Some(b) => place_as(paint, &Value::Null, true, Some(b)),
        None => unplaced(paint),
    }
}

/// Apply the gradient edits in `p` to `paint` (pure; unit-tested).
pub(crate) fn apply_gradient_edit(paint: &Paint, p: &Value, bounds: Option<Rect>) -> std::result::Result<Paint, String> {
    apply_gradient_edit_in(paint, p, bounds, &|_| true)
}

/// [`apply_gradient_edit`] on a shape that contains the points `inside` does: a gradient turned
/// freeform gets its first points there.
pub(crate) fn apply_gradient_edit_in(
    paint: &Paint,
    p: &Value,
    bounds: Option<Rect>,
    inside: &dyn Fn(Point) -> bool,
) -> std::result::Result<Paint, String> {
    apply_gradient_edit_in_model(paint, p, bounds, inside, &EditContext::default(), bounds.is_some())
}

/// New implicit stops use the document's model; existing gradients retain their own colors.
fn gradient_for_edit(paint: &Paint, model: Option<&super::paint::StoreIn>) -> GradientPaint {
    match paint {
        Paint::Gradient(g) => (**g).clone(),
        _ => {
            let mut gradient = Gradient::default();
            for stop in &mut gradient.stops {
                stop.color = super::paint::stored_color(model, stop.color);
            }
            GradientPaint::new(gradient)
        }
    }
}

fn apply_gradient_edit_in_model(
    paint: &Paint,
    p: &Value,
    bounds: Option<Rect>,
    inside: &dyn Fn(Point) -> bool,
    cx: &EditContext,
    on_art: bool,
) -> std::result::Result<Paint, String> {
    if let Some(stop) = p.get("stop") {
        return edit_one_stop(paint, stop, cx, on_art);
    }
    let mut gp = gradient_for_edit(paint, cx.model);
    let mut switched = false;
    if let Some(k) = text(p, "kind")? {
        let kind = parse_kind(k)?;
        if kind != gp.gradient.kind {
            gp.gradient.kind = kind;
            gp.geom = None;
            gp.shape = None;
            gp.freeform = None;
            gp.contour = None;
            switched = true;
        }
    }
    edit_contour(&mut gp, p)?;
    let reverse = bool_or(p, "reverse", false);
    let recolor = p.get("stops").is_some() || reverse;
    if let Some(stops) = p.get("stops") {
        let stops = parse_stops(stops)?;
        let before = std::mem::replace(&mut gp.gradient.stops, stops);
        if reverse {
            // Midpoints mirrored with their segments.
            gp.gradient.reverse();
        }
        // A paint whose final stops stay as they are keeps its gradient swatch.
        if gp.gradient.stops != before {
            gp.swatch = None;
        }
    } else if reverse {
        // Midpoints mirrored with their segments.
        gp.gradient.reverse();
    }
    if let Some(d) = p.get("dither").and_then(Value::as_bool) {
        gp.gradient.dither = d;
    }
    if let Some(m) = method_param(p)? {
        gp.gradient.method = m;
    }
    if let Some(m) = midpoints_param(p)? {
        gp.gradient.midpoints = m;
    }
    spread_for(gp.gradient.kind, p)?;
    if let Some(sp) = spread_param(p)? {
        gp.gradient.spread = sp;
    }
    if let Some(n) = repeats_param(p)? {
        gp.gradient.repeats = n;
    }
    // Angle and aspect edits keep the focal point in its place in the extent ellipse.
    let mut before = gp.geom.or(gp.shape);
    if let Some(a) = p.get("angle").and_then(Value::as_f64) {
        let a = ((a + 180.0).rem_euclid(360.0)) - 180.0;
        gp.angle = a;
        if let Some(g) = &mut gp.geom {
            let r = a.to_radians();
            let dir = craft_geom::Vec2::new(r.cos(), -r.sin());
            if gp.gradient.kind.is_centered() {
                g.end = g.start + dir * g.length();
            } else {
                let c = g.start.midpoint(g.end);
                let half = g.length() / 2.0;
                g.start = c - dir * half;
                g.end = c + dir * half;
            }
        }
    }
    if let Some(asp) = aspect_param(p)? {
        let asp = aspect_for(gp.gradient.kind, asp)?;
        // The new aspect of a kind other than conic is positive, so the focal point is measured in an ellipse with
        // a positive one too.
        before = before.map(|g| g.drawn_as(gp.gradient.kind));
        if gp.geom.is_none()
            && let Some(b) = bounds
        {
            gp.geom = Some(gp.resolve(b));
            gp.shape = None;
        }
        if let Some(g) = gp.geom.as_mut().or(gp.shape.as_mut()) {
            g.aspect = asp;
        }
    }
    if let (Some(b), Some(g)) = (before, gp.geom.as_mut().or(gp.shape.as_mut())) {
        g.keep_focal_from(&b);
    }
    if gp.gradient.kind == GradientKind::Freeform {
        // Points already shown (automatic ones fitted to the box) stay put; a fresh freeform
        // gradient gets its points inside the shape.
        if let Some(b) = bounds {
            gp.seed_freeform(b, if switched { inside } else { &|_| true });
        }
        // Without points (the default gradient's, placed on no object yet) the stops are the colors.
        if recolor
            && !switched
            && let Some(f) = gp.freeform.as_mut().filter(|f| !f.points.is_empty())
        {
            f.recolor(&gp.gradient);
            gp.gradient.stops = f.stops();
        }
    }
    if let Some(m) = text(p, "mode")? {
        let mode = super::freeform::parse_mode(m)?;
        if gp.gradient.kind != GradientKind::Freeform {
            return Err("`mode` applies to freeform gradients".into());
        }
        gp.freeform.get_or_insert_with(Default::default).mode = mode;
    }
    Ok(Paint::Gradient(Box::new(gp)))
}

pub(super) fn color_mode(p: &Value) -> Parsed<Option<&str>> {
    let mode = p.get("colorMode").map(|v| v.as_str().ok_or("`colorMode` must be rgb|cmyk|grayscale|websafe")).transpose()?;
    if mode.is_some_and(|m| !["rgb", "cmyk", "grayscale", "websafe"].contains(&m)) {
        return Err("`colorMode` must be rgb|cmyk|grayscale|websafe".into());
    }
    Ok(mode)
}

pub(super) fn convert_color_mode(c: Color, mode: &str) -> Color {
    use vectorcraft_color::cms;
    match mode {
        "grayscale" => super::colorcmds::to_gray(c),
        "cmyk" => c.separated(),
        "rgb" if matches!(c, Color::Rgb { .. }) => c,
        _ => {
            let cms = cms::active();
            let mut rgb = cms.convert(&c, cms::Model::Rgb, cms.settings().intent).to_rgb_uncalibrated().map(|v| v.clamp(0.0, 1.0));
            if mode == "websafe" {
                rgb = rgb.map(|v| (v.clamp(0.0, 1.0) * 5.0).round() / 5.0);
            }
            Color::rgb(rgb[0], rgb[1], rgb[2])
        }
    }
}

fn edit_one_stop(paint: &Paint, stop: &Value, cx: &EditContext, on_art: bool) -> Parsed<Paint> {
    let edit = StopEdit::parse(stop)?;
    let Paint::Gradient(g) = paint else { return Ok(paint.clone()) };
    let freeform_art = on_art && g.gradient.kind == GradientKind::Freeform;
    if freeform_art && !edit.recolor_freeform {
        if edit.skip_freeform {
            return Ok(paint.clone());
        }
        return Err("freeform points on art require paint.freeform.setPoint".into());
    }
    if freeform_art && edit.swatch.is_some() {
        return Err("freeform points on art cannot link to a global or spot swatch: give `stop.color` in place of `stop.swatch`".into());
    }
    let mut edited = g.clone();
    edited.gradient.stops = edit.stops(&g.gradient, cx);
    if edited.gradient.stops != g.gradient.stops
        && edited.gradient.kind == GradientKind::Freeform
        && let Some(freeform) = edited.freeform.as_mut().filter(|f| !f.points.is_empty())
    {
        freeform.recolor(&edited.gradient);
        edited.gradient.stops = freeform.stops();
    }
    // A paint that stays as it is keeps its gradient swatch.
    if edited != *g {
        edited.swatch = None;
    }
    Ok(Paint::Gradient(edited))
}

fn link_stop_edit(doc: &Document, mut params: Value) -> Parsed<Value> {
    let Some(mut stop) = params.get("stop").cloned() else { return Ok(params) };
    if stop.get(TINT_SOURCE).is_some() {
        return Err(format!("unknown stop field `{TINT_SOURCE}`"));
    }
    StopEdit::parse(&stop)?;
    // The frame marker is validated and its selected target resolved by `edit_gradient` before
    // stop normalization. Preserve the stop allowlist for all other top-level keys.
    let frame_target = params.get("typePath") == Some(&Value::Bool(true));
    if params.as_object().is_some_and(|object| {
        object.keys().any(|key| {
            !["stop", "countIn", "keepModel", "stroke", "item", "aligned", "ids", "id", "defaultsOnly", "target"].contains(&key.as_str())
                && !(key == "typePath" && frame_target)
                && !(matches!(key.as_str(), "recordedTypePath" | "recordedLiteralTypePathRow") && params["recordedTypePath"] == true)
        })
    }) {
        return Err("`stop` cannot be combined with other gradient edits".into());
    }
    let Some(name) = stop.get("swatch").and_then(Value::as_str) else { return Ok(params) };
    let tint = stop.get("tint").and_then(Value::as_f64).map(|t| (t / 100.0).clamp(0.0, 1.0) as f32);
    let Paint::Solid { color, swatch, tint } = swatch_solid(doc, name, tint)? else {
        return Err("`stop.swatch` must name a color swatch".into());
    };
    let patch = stop.as_object_mut().ok_or("`stop` must be an object")?;
    resolve_link(doc, patch, &color, swatch, tint);
    params["stop"] = stop;
    params["keepModel"] = json!(true);
    Ok(params)
}

/// Resolve a gradient edit's row, treating saved null target keys as omitted for selected type paths
/// so the active row also determines the implicit fill or stroke kind.
pub(super) fn gradient_item_target(s: &Session, p: &Value, cmd: &str) -> Result<ItemTarget> {
    let null_target = ["ids", "id"].iter().any(|k| p.get(*k).is_some_and(Value::is_null));
    if null_target && !super::typepath::gradient_targets(s, p)?.is_empty() {
        let mut p = p.clone();
        if let Some(params) = p.as_object_mut() {
            params.retain(|key, value| !matches!(key.as_str(), "ids" | "id") || !value.is_null());
        }
        return item_target(s, &p, cmd);
    }
    item_target(s, p, cmd)
}

/// The text ranges of the characters selected with the Type tool: one in the type it edits, or the
/// whole text of every frame of the story that holds text after Select All in threaded text. Empty at a
/// caret and for a range that rounds to one ([`super::textedit::selected_characters`]).
pub(super) fn character_ranges(s: &Session) -> Vec<(NodeId, usize, usize)> {
    let Some((id, start, end, _)) = s.proxy_text_selection() else { return vec![] };
    let story = super::textedit::editing_story(s);
    if story.is_empty() {
        return vec![(id, start, end)];
    }
    let Some(st) = s.active() else { return vec![] };
    let holds_text = |id: &NodeId| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Text(t)) if t.runs.iter().any(|r| !r.text.is_empty()));
    story.into_iter().filter(holds_text).map(|id| (id, 0, usize::MAX)).collect()
}

/// The type objects whose whole text lies in its range in `ranges`. A graph keeps an edit of a label's
/// characters for its kind of label only when the edit takes the label's whole text.
pub(super) fn wholly_selected(doc: &Document, ranges: &[(NodeId, usize, usize)]) -> Vec<NodeId> {
    let whole = |&&(id, start, end): &&(NodeId, usize, usize)| {
        start == 0 && matches!(doc.node(id).map(|n| &n.kind), Some(NodeKind::Text(t)) if end >= vectorcraft_text::edit::runs_len(&t.runs))
    };
    ranges.iter().filter(whole).map(|(id, _, _)| *id).collect()
}

/// Keep the gradient that all characters of graph label `id` have on their fill (or stroke) for its
/// kind of label, also when the label already had it. A kind that keeps no stroke weight takes the
/// one of the label's first character, as the label shows it: the graph draws its labels again
/// without the label's own scale. Returns whether what the graph keeps changed.
fn keep_label_gradient(d: &mut Document, id: NodeId, stroke: bool) -> bool {
    let Some(NodeKind::Text(t)) = d.node(id).map(|n| &n.kind) else { return false };
    let paint = |st: &vectorcraft_doc::CharStyle| if stroke { st.stroke.clone() } else { st.fill.clone() };
    let mut styles = t.runs.iter().filter(|r| !r.text.is_empty()).map(|r| &r.style);
    let Some(first) = styles.next() else { return false };
    let (kept, weight) = (paint(first), super::textedit::shown_stroke_weight(d, id).unwrap_or_default());
    if !matches!(kept, Paint::Gradient(_)) || styles.any(|st| paint(st) != kept) {
        return false;
    }
    let kept = fitted_to_labels(&kept);
    super::graph::capture_label_styles(d, &[id], &|st| {
        if stroke {
            if st.stroke_width == 0.0 {
                st.stroke_width = weight;
            }
            st.stroke = kept.clone();
        } else {
            st.fill = kept.clone();
        }
    })
}

/// Whether the gradient edit `p` names objects, a row or a type path to change.
fn names_target(p: &Value) -> bool {
    ["ids", "id"].iter().any(|key| super::given(p, key).is_some()) || ["item", "typePath", "recordedTypePath"].iter().any(|key| p.get(*key).is_some())
}

/// Whether gradient edit `cmd` with params `p` changes the strokes of the characters selected with
/// the Type tool: the `stroke` param, else the proxy in front. None when it does not edit the
/// characters: none are selected, or `p` names objects, a row or a type path, or edits the defaults only.
pub(super) fn characters_edit_stroke(s: &Session, p: &Value, cmd: &str) -> Result<Option<bool>> {
    if names_target(p) || super::paint::asks_defaults_only(p) || character_ranges(s).is_empty() {
        return Ok(None);
    }
    check_switches(p, &["stroke"], cmd)?;
    Ok(Some(p.get("stroke").and_then(Value::as_bool).unwrap_or(!s.fill_active)))
}

/// Run `f` on the fill (or stroke, `stroke`) of the characters selected with the Type tool, in one
/// undo step that is made only when something changes. The typing session ends first. When the
/// document holds all that was typed, `f` runs on a copy before that, so that an edit it refuses, or
/// one that leaves out all the characters, leaves the typing in progress. `f` takes the paint, the box (text space) an unplaced gradient on it fits
/// and the map from text space to the document. Its last argument is true for the document edit,
/// when it can record results. It returns false for characters that the edit leaves out, whose paint
/// it must not change.
/// With `weigh`, for an edit that gives a whole gradient, a stroke without a weight gets 1 pt
/// before `f` runs, and a graph keeps the gradient of a wholly selected label that already had it.
/// Returns the type objects with characters that were not left out, and whether anything changed.
pub(super) fn edit_characters(
    s: &mut Session,
    stroke: bool,
    weigh: bool,
    mut f: impl FnMut(&mut Paint, Rect, Affine, bool) -> Result<bool>,
) -> Result<(Vec<NodeId>, bool)> {
    // The selected range counts typing that the document does not show yet, so it fits only a document that has it.
    if super::edit::typing_in_progress(s) && s.interaction_preview_for_commit().is_none() {
        let mut copy = (*s.doc()?.doc).clone();
        let (mut ran, mut took) = (false, false);
        for (id, start, end) in character_ranges(s) {
            if !copy.is_graph_design_art(id)
                && let Some(NodeKind::Text(t)) = copy.node_mut(id).map(|n| &mut n.kind)
            {
                ran = true;
                took |= restyle_gradient_range(t, start, end, stroke, weigh, |paint, b, xf| f(paint, b, xf, false))?;
            }
        }
        if ran && !took {
            return Ok((vec![], false));
        }
    }
    super::textedit::editing_range(s)?;
    let mut ranges = character_ranges(s);
    ranges.retain(|(id, _, _)| s.active().is_none_or(|st| !st.doc.is_graph_design_art(*id)));
    if ranges.is_empty() {
        return Ok((vec![], false));
    }
    let ids: Vec<NodeId> = ranges.iter().map(|(id, _, _)| *id).collect();
    let before = s.doc()?.doc.clone();
    let whole = wholly_selected(&before, &ranges);
    let mut targets = vec![];
    let outer_suppression = std::mem::replace(&mut s.suppress_step_subject, true);
    let edited = s.keeping_new_art_paints("Gradient", |d| {
        for &(id, start, end) in &ranges {
            let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { return Err(EngineError::NoNode(id)) };
            if restyle_gradient_range(t, start, end, stroke, weigh, |paint, b, xf| f(paint, b, xf, true))? {
                targets.push(id);
            }
            if matches!(before.node(id).map(|n| &n.kind), Some(NodeKind::Text(old)) if old.runs != t.runs) {
                super::typecmd::refresh_bounds(t);
            }
        }
        let mut labels = super::graph::capture_label_changes(&before, d, &whole, false, None);
        // An edit of one stop or point can leave the paint out, so it is kept only when it changed the label.
        for id in &whole {
            if (weigh && targets.contains(id)) || d.node(*id) != before.node(*id) {
                labels |= keep_label_gradient(d, *id, stroke);
            }
        }
        Ok(super::appearance::count_changed(d, &before, &ids) + usize::from(labels))
    });
    s.suppress_step_subject = outer_suppression;
    let changed = edited? > 0;
    Ok((targets, changed))
}

/// Restyle the range and report whether the edit took any of its characters.
fn restyle_gradient_range(
    t: &mut TextObject,
    start: usize,
    end: usize,
    stroke: bool,
    weigh: bool,
    mut f: impl FnMut(&mut Paint, Rect, Affine) -> Result<bool>,
) -> Result<bool> {
    let (xf, lb) = (t.xf, t.local_bounds());
    let mut done = Ok(false);
    vectorcraft_text::edit::restyle_range_if(&mut t.runs, start, end, |style| {
        let Ok(any) = done else { return false };
        let old = style.clone();
        let weight = style.stroke_width;
        if stroke && weigh {
            run_stroke_weight(style);
        }
        let (paint, b) = style_paint_mut(style, stroke, lb);
        let took = f(paint, b, xf);
        if matches!(took, Ok(false)) {
            style.stroke_width = weight;
        }
        done = took.map(|took| any || took);
        // The whole text of a frame splits no run, so it can also take edits that only tag stops.
        *style != old || (end == usize::MAX && !(tagged_alike(&style.fill, &old.fill) && tagged_alike(&style.stroke, &old.stroke)))
    });
    done
}

/// Whether the gradients of two equal paints have the same stop tags ([`same_tags`]).
fn tagged_alike(a: &Paint, b: &Paint) -> bool {
    match (a, b) {
        (Paint::Gradient(a), Paint::Gradient(b)) => same_tags(&a.gradient.stops, &b.gradient.stops),
        _ => true,
    }
}

/// The `strokeMode` param of `p`, if given: how the gradient lies on a stroke (the panel's Stroke
/// buttons). The strokes of selected characters (`on_characters`) take only `within`.
fn stroke_mode_param(p: &Value, stroke: bool, on_characters: bool) -> Parsed<Option<StrokeGradientMode>> {
    let Some(m) = str_param(p, "strokeMode") else { return Ok(None) };
    if !stroke {
        return Err("`strokeMode` applies to strokes (stroke: true)".into());
    }
    let mode = StrokeGradientMode::parse(m).ok_or_else(|| format!("strokeMode must be within|along|across, got {m}"))?;
    if on_characters && mode != StrokeGradientMode::Within {
        return Err("`strokeMode` along and across apply to objects, not to selected characters".into());
    }
    Ok(Some(mode))
}

/// The gradient that the selected characters' proxy shows is the last one used.
pub(super) fn remember_character_paint(s: &mut Session, stroke: bool) {
    let (fill, line) = s.proxy_paints();
    s.remember_paint(if stroke { &line } else { &fill });
}

/// Whether a gradient edit `cmd` with params `p` changes a stroke ([`edits_stroke`]). For characters
/// selected with the Type tool, [`characters_edit_stroke`] answers. With type
/// paths selected ([`super::typepath::gradient_targets`]): the `stroke` param, else the kind of the type
/// path's row that `item` names (in the path `typePath` names, else the first one), else the
/// stroke when the Stroke proxy is in front.
pub(super) fn gradient_edits_stroke(s: &Session, p: &Value, item: ItemTarget, cmd: &str) -> Result<bool> {
    gradient_edits_stroke_with_replay_targets(s, p, item, cmd, &[])
}

/// As [`gradient_edits_stroke`], with targets already validated by `replay_gradient_type_path` for
/// `paint.editGradient` replay. Other callers keep the ordinary selection and proxy behavior.
pub(super) fn gradient_edits_stroke_with_replay_targets(
    s: &Session,
    p: &Value,
    item: ItemTarget,
    cmd: &str,
    replay_targets: &[NodeId],
) -> Result<bool> {
    if replay_targets.is_empty()
        && let Some(stroke) = characters_edit_stroke(s, p, cmd)?
    {
        return Ok(stroke);
    }
    let selected = replay_targets.is_empty().then(|| super::typepath::gradient_targets(s, p)).transpose()?;
    let targets = selected.as_deref().unwrap_or(replay_targets);
    let named = p.get("typePath").and_then(Value::as_u64).map(NodeId).filter(|id| targets.contains(id));
    if let Some(id) = named.as_ref().or(targets.first()) {
        check_switches(p, &["stroke"], cmd)?;
        if let Some(stroke) = p.get("stroke").and_then(Value::as_bool) {
            return Ok(stroke);
        }
        if let ItemTarget::Item { index, .. } = item
            && let Some(n) = s.doc()?.doc.node(*id).and_then(super::typepath::shape_of)
            && let Some(row) = n.appearance.items.get(index)
        {
            return Ok(!row.is_fill());
        }
        return Ok(!s.fill_active);
    }
    edits_stroke(s, p, item, !s.fill_active, cmd)
}

/// `p` without those of `keys` that it gives as null.
fn without_nulls<'a>(p: &'a Value, keys: &[&str]) -> std::borrow::Cow<'a, Value> {
    if !keys.iter().any(|k| p.get(*k).is_some_and(Value::is_null)) {
        return std::borrow::Cow::Borrowed(p);
    }
    let mut p = p.clone();
    if let Some(params) = p.as_object_mut() {
        params.retain(|key, value| !(value.is_null() && keys.contains(&key.as_str())));
    }
    std::borrow::Cow::Owned(p)
}

/// The tool parameters, target row kind and validated replay target of a gradient edit. What a replay needs of them is
/// noted after the parameter checks ([`note_gradient_edit_targets`]).
struct GradientEditSetup {
    for_tool: Option<Value>,
    replay_params: Option<Value>,
    item: ItemTarget,
    stroke: bool,
    replay_targets: Option<Vec<NodeId>>,
}

impl GradientEditSetup {
    /// The params that the edit with the params `p` runs with.
    fn params<'a>(&'a self, p: &'a Value) -> &'a Value {
        self.replay_params.as_ref().or(self.for_tool.as_ref()).unwrap_or(p)
    }
}

/// The [`GradientEditSetup`] of gradient edit `cmd` with the params `p`. It notes nothing.
fn gradient_edit_setup(s: &Session, p: &Value, cmd: &str) -> Result<GradientEditSetup> {
    let replay_targets = recorded_gradient_targets(s, p, cmd)?;
    let replay = replay_targets.is_some();
    let for_tool = if replay { None } else { super::paint::read_tool_gradient_params(s, p, cmd)? };
    let p = for_tool.as_ref().unwrap_or(p);
    let ignore_outer_row =
        replay && p.get("item").is_none() && s.active().is_some_and(|st| !st.selection.is_type_paths()) && s.appearance_item().is_some();
    let replay_params = ignore_outer_row.then(|| {
        let mut params = p.clone();
        params["item"] = Value::Null;
        params
    });
    let p = replay_params.as_ref().unwrap_or(p);
    let item = gradient_item_target(s, p, cmd)?;
    let item = if let Some(targets) = replay_targets.as_ref() {
        match item {
            ItemTarget::Item { index, explicit: false, .. }
                if !s.active().is_some_and(|st| st.selection.is_type_paths())
                    || s.appearance_item() != Some(index)
                    || targets
                        .first()
                        .and_then(|id| s.active()?.doc.node(*id))
                        .and_then(super::typepath::shape_of)
                        .is_none_or(|path| path.appearance.items.get(index).is_none()) =>
            {
                ItemTarget::Top
            }
            _ => item,
        }
    } else {
        item
    };
    let stroke = if let Some(targets) = replay_targets.as_ref() {
        gradient_edits_stroke_with_replay_targets(s, p, item, cmd, targets)?
    } else {
        gradient_edits_stroke(s, p, item, cmd)?
    };
    Ok(GradientEditSetup { for_tool, replay_params, item, stroke, replay_targets })
}

/// The gradient kind of `default_paint` after the gradient edit `p`.
fn edited_kind(p: &Value, default_paint: &Paint) -> Option<GradientKind> {
    str_param(p, "kind").and_then(GradientKind::parse).or(match default_paint {
        Paint::Gradient(g) => Some(g.gradient.kind),
        _ => None,
    })
}

/// Whether the gradient edit `p` of `selected` art has params that `default_paint`, the paint for new art,
/// does not take. `mode` is the stroke mode `p` gives.
fn incompatible_default(p: &Value, default_paint: &Paint, selected: bool, mode: Option<StrokeGradientMode>) -> bool {
    let default_kind = edited_kind(p, default_paint);
    let spreads = matches!(spread_param(p), Ok(Some(sp)) if !sp.is_pad());
    let contour_default = default_kind == Some(GradientKind::Contour);
    selected
        && p.get("kind").is_none()
        && ((!contour_default && p.get("contour").is_some())
            || (default_kind != Some(GradientKind::Freeform) && p.get("mode").is_some())
            || (contour_default
                && (spreads
                    || ["angle", "aspect", "start", "end", "focal", "freeform"].iter().any(|key| p.get(*key).is_some())
                    || mode.is_some_and(|m| m != StrokeGradientMode::Within))))
}

/// `default_paint`, the paint for new art, after the gradient edit `p`. With art `selected`, params that only its
/// gradients take leave the default as it is. `mode` is the stroke mode `p` gives.
fn edited_default(
    p: &Value,
    default_paint: Paint,
    selected: bool,
    mode: Option<StrokeGradientMode>,
    stored: &StopColors,
    cx: &EditContext,
) -> Parsed<Paint> {
    // Distance and direction can target contour art without introducing a contour drawing default, and the
    // Draw mode can target freeform art without introducing a freeform one.
    if incompatible_default(p, &default_paint, selected, mode) {
        return Ok(default_paint);
    }
    // A negative aspect for selected conic gradients gives a default of another kind its size.
    let default_kind = edited_kind(p, &default_paint);
    let for_default = match p.get("aspect").and_then(Value::as_f64) {
        Some(a) if a < 0.0 && selected && default_kind != Some(GradientKind::Conic) => {
            let mut q = p.clone();
            q["aspect"] = json!(-a);
            std::borrow::Cow::Owned(q)
        }
        _ => std::borrow::Cow::Borrowed(p),
    };
    // A spread for selected gradients leaves a freeform default (which has no ends) as it is.
    let spreads = matches!(spread_param(p), Ok(Some(sp)) if !sp.is_pad());
    let for_default = match for_default {
        q if spreads && selected && default_kind == Some(GradientKind::Freeform) => {
            let mut q = q.into_owned();
            if let Some(o) = q.as_object_mut() {
                o.remove("spread");
            }
            std::borrow::Cow::Owned(q)
        }
        q => q,
    };
    apply_gradient_edit_in_model(&default_paint, &with_stored_stops(&for_default, &default_paint, stored), None, &|_| true, cx, false)
}

/// The stops of an edited gradient and their place on the art.
struct EditedRamp<'a> {
    id: NodeId,
    /// The start byte of a selected character run, or zero for a whole object or type path.
    byte: usize,
    stops: &'a [GradientStop],
}

/// What a gradient edit changes.
struct GradientTargets {
    /// The objects of the selected characters, the type paths or the objects with the edited row. None: the paint for
    /// new art.
    ids: Vec<NodeId>,
    /// The type paths, when the edit changes those.
    type_paths: Vec<NodeId>,
    item: ItemTarget,
    stroke: bool,
    on_characters: bool,
    /// Objects were given or selected, even when all of them are graph design art or Live Paint group parts of the other
    /// kind, which `ids` leaves out: the stroke mode is then not one for new art.
    selected: bool,
}

impl GradientTargets {
    /// The targets of gradient edit `cmd` that runs with the params `p` ([`GradientEditSetup::params`]).
    fn resolve(s: &Session, p: &Value, setup: &GradientEditSetup, cmd: &str) -> Result<Self> {
        let GradientEditSetup { for_tool, item, stroke, replay_targets, .. } = setup;
        let (item, stroke) = (*item, *stroke);
        // Characters selected with the Type tool take the edit, not the whole type object, as they take paint.setFill's paint.
        let on_characters = replay_targets.is_none() && characters_edit_stroke(s, p, cmd)?.is_some();
        let item = if replay_targets.is_some() { item } else { item.of_kind(s, !stroke) };
        let type_paths = match replay_targets {
            Some(targets) => targets.clone(),
            None if for_tool.is_none() && !on_characters => super::typepath::gradient_targets(s, p)?,
            None => vec![],
        };
        let (ids, skipped) = if on_characters {
            (character_ranges(s).into_iter().map(|(id, _, _)| id).collect(), false)
        } else if type_paths.is_empty() {
            item.targets_and_skipped(s, p, !stroke)?
        } else {
            (type_paths.clone(), false)
        };
        let selected = !ids.is_empty() || skipped;
        // The default gradient for new art (and the bucket's) is fitted to each object, so it has no aspect of its own. A
        // Live Paint group with no part of the edited kind gives no object either. Graph design art is left out below
        // without an error, as for every other param.
        if ids.is_empty() && p.get("aspect").is_some() {
            return Err(bad(cmd, "`aspect` needs objects to place the gradient on: give ids or select objects"));
        }
        let ids = if on_characters { ids } else { super::appearance::drop_design_art_rows(s, ids, item, !stroke, cmd)? };
        Ok(Self { ids, type_paths, item, stroke, on_characters, selected })
    }

    /// Whether objects are given or selected, also when the edit changes none of them. A `stop` edit then leaves the
    /// gradient for new art as it is.
    fn has_art(&self, s: &Session, p: &Value) -> Result<bool> {
        Ok(self.selected || !super::targets(s, p)?.is_empty())
    }

    /// Finds the stops that go with those that the indices of the `stop` edit in `p` count. The place to keep in the step
    /// comes with it ([`Self::counted`]). `None` without `matching`, when an index counts in each gradient, and when the
    /// edit changes no gradient with stops.
    fn matcher(&self, s: &Session, p: &Value, count_in: Option<usize>, cmd: &str) -> Result<(Option<StopMatcher>, Option<usize>)> {
        if p["stop"]["matching"] != true {
            return Ok((None, None));
        }
        let ramps = self.ramps(s, p, cmd)?;
        let (counted, place) = self.counted(s, p, count_in, &ramps)?;
        let Some(counted) = counted else { return Ok((None, None)) };
        let mut changed: Vec<_> = ramps.iter().map(|ramp| (ramp.id, ramp.byte)).collect();
        changed.sort_unstable();
        changed.dedup();
        let mut places = DefaultHasher::new();
        (changed, self.stroke, !self.type_paths.is_empty()).hash(&mut places);
        Ok((Some(StopMatcher::new(counted, ramps.iter().map(|ramp| ramp.stops), places.finish())), place))
    }

    /// The places and stops of the edited gradients, in edit order. Freeform gradients and the default for new art have no entry.
    fn ramps<'a>(&self, s: &'a Session, p: &Value, cmd: &str) -> Result<Vec<EditedRamp<'a>>> {
        let ramp = |(id, byte, paint)| ramp_stops(paint).map(|stops| EditedRamp { id, byte, stops });
        Ok(self.paints(s, p, cmd)?.into_iter().filter_map(ramp).collect())
    }

    /// The paints that the edit looks at, in edit order: the object of each, and the byte where the run of selected
    /// characters with it starts, or 0. The default for new art has no entry.
    fn paints<'a>(&self, s: &'a Session, p: &Value, cmd: &str) -> Result<Vec<(NodeId, usize, &'a Paint)>> {
        if self.ids.is_empty() {
            return Ok(vec![]);
        }
        let stroke = self.stroke;
        let doc = &s.doc()?.doc;
        if self.on_characters {
            return Ok(s.proxy_character_paints(stroke).into_iter().filter(|(id, _, _)| !doc.is_graph_design_art(*id)).collect());
        }
        let mut paints = Vec::new();
        if !self.type_paths.is_empty() {
            let rows = super::typepath::row_items(s, p, &self.type_paths, !stroke, cmd)?;
            for id in &self.ids {
                if let Some(NodeKind::Text(t)) = doc.node(*id).map(|n| &n.kind)
                    && let Some(&row) = rows.get(id)
                    && let Some(paint) = t.type_path_paint.as_deref().and_then(|ap| ap.paint_at(row, !stroke))
                {
                    paints.push((*id, 0, paint));
                }
            }
            return Ok(paints);
        }
        let of = super::appearance::reference_of(s, p, &self.ids, self.item, cmd)?;
        for (id, row) in super::appearance::item_targets(s, &self.ids, self.item, of, cmd, !stroke)? {
            let Some((n, row)) = doc.node(id).zip(row) else { continue };
            let index = row.resolve(&n.appearance, !stroke, cmd)?;
            let at_object = |paint| (id, 0, paint);
            match (&n.kind, index) {
                (NodeKind::Text(t), None) => {
                    paints.extend(t.proxy_styles().map(|st| if stroke { &st.stroke } else { &st.fill }).map(at_object));
                }
                (_, index) => paints.extend(n.appearance.paint_at(index, !stroke).map(at_object)),
            }
        }
        Ok(paints)
    }

    /// The stops that the indices count when the edit has `matching`: those at the place `count_in` in [`Self::ramps`].
    /// Without it, and unless `p` names what to edit, they are the stops shown ([`Self::shown_at`]). In all other cases they
    /// are the first ones, or the default for new art without objects. There are none when objects are given or selected and
    /// the edit changes none of them. When more than one gradient is edited, the step keeps the place of the stops shown,
    /// since a replay does not read what is shown.
    fn counted<'a>(
        &self,
        s: &'a Session,
        p: &Value,
        count_in: Option<usize>,
        ramps: &[EditedRamp<'a>],
    ) -> Result<(Option<&'a [GradientStop]>, Option<usize>)> {
        if self.ids.is_empty() {
            if self.has_art(s, p)? {
                return Ok((None, None));
            }
            // The stops of a freeform gradient for new art stand for its points.
            let stops = match if self.stroke { &s.paint.stroke } else { &s.paint.fill } {
                Paint::Gradient(g) => Some(g.gradient.stops.as_slice()),
                _ => None,
            };
            return Ok((stops, None));
        }
        let reads_shown = count_in.is_none() && !s.replaying() && !names_target(p) && !super::appearance::targets_contents(p)?;
        let shown = if reads_shown { self.shown_at(s, ramps) } else { None };
        let stops = count_in.or(shown).and_then(|i| ramps.get(i)).or_else(|| ramps.first()).map(|ramp| ramp.stops);
        Ok((stops, shown.filter(|_| ramps.len() > 1)))
    }

    /// The place in `ramps` of the gradient that the Fill or Stroke proxy shows, which is the one on the bar while the Gradient
    /// tool shows a bar. Of several gradients with the same stops, it is the one of the object that the proxy shows. Selected
    /// characters show the paint of their first run.
    fn shown_at(&self, s: &Session, ramps: &[EditedRamp<'_>]) -> Option<usize> {
        let (fill, stroke) = s.proxy_paints();
        let stops = ramp_stops(if self.stroke { &stroke } else { &fill })?;
        let same = |ramp: &EditedRamp<'_>| ramp.stops == stops && same_tags(ramp.stops, stops);
        let source = if self.on_characters { None } else { s.proxy_source_id(self.stroke) };
        let of_source = source.and_then(|(id, _)| ramps.iter().position(|ramp| ramp.id == id && same(ramp)));
        of_source.or_else(|| ramps.iter().position(same))
    }
}

/// The stops of the gradient `paint`. A freeform gradient on art has points in their place.
fn ramp_stops(paint: &Paint) -> Option<&[GradientStop]> {
    match paint {
        Paint::Gradient(g) if g.gradient.kind != GradientKind::Freeform => Some(&g.gradient.stops),
        _ => None,
    }
}

/// The `countIn` of gradient edit `cmd` with the params `p`, which needs a `stop` with `matching`.
fn count_in_param(p: &Value, cmd: &str) -> Result<Option<usize>> {
    let count_in = super::index_opt(p, "countIn", cmd)?;
    if count_in.is_some() && p["stop"]["matching"] != true {
        return Err(bad(cmd, "`countIn` needs a `stop` with `matching`"));
    }
    Ok(count_in)
}

/// [`GradientTargets::matcher`] for a step, which keeps the gradient that its indices count in.
fn step_matcher(s: &mut Session, targets: &GradientTargets, p: &Value, count_in: Option<usize>, cmd: &str) -> Result<Option<StopMatcher>> {
    let (matcher, place) = targets.matcher(s, p, count_in, cmd)?;
    if let Some(place) = place {
        s.note_journal("countIn", json!(place));
    }
    Ok(matcher)
}

/// How many stops the gradient has that the indices of a `paint.editGradient` with the params `p` count, a `stop` edit with
/// `matching`. None when the edit changes no gradient with stops.
pub(super) fn counted_stop_count(s: &Session, p: &Value) -> Result<Option<usize>> {
    const C: &str = "paint.editGradient";
    let setup = gradient_edit_setup(s, p, C)?;
    let p = setup.params(p);
    let targets = GradientTargets::resolve(s, p, &setup, C)?;
    let count_in = count_in_param(p, C)?;
    let ramps = targets.ramps(s, p, C)?;
    let (stops, _) = targets.counted(s, p, count_in, &ramps)?;
    Ok(stops.map(<[GradientStop]>::len))
}

/// The paints that a `paint.editGradient` with the params `p` looks at, in edit order: those of the given or selected
/// objects, or the default for new art without any.
pub(super) fn edited_paints<'a>(s: &'a Session, p: &Value) -> Result<Vec<&'a Paint>> {
    const C: &str = "paint.editGradient";
    let setup = gradient_edit_setup(s, p, C)?;
    let p = setup.params(p);
    let targets = GradientTargets::resolve(s, p, &setup, C)?;
    if targets.ids.is_empty() && !targets.has_art(s, p)? {
        return Ok(vec![if targets.stroke { &s.paint.stroke } else { &s.paint.fill }]);
    }
    Ok(targets.paints(s, p, C)?.into_iter().map(|(_, _, paint)| paint).collect())
}

impl Session {
    /// What finds the stop of each gradient that a `paint.editGradient` with the params `p`, a `stop` edit with `matching`,
    /// changes. `None` when it changes no gradient with stops, and for params that it refuses.
    pub fn stop_matcher(&self, p: &Value) -> Option<StopMatcher> {
        const C: &str = "paint.editGradient";
        let setup = gradient_edit_setup(self, p, C).ok()?;
        let p = setup.params(p);
        let targets = GradientTargets::resolve(self, p, &setup, C).ok()?;
        targets.matcher(self, p, count_in_param(p, C).ok()?, C).ok()?.0
    }
}

/// Edit the targeted gradient, restoring an unpainted type path stroke's weight before fitting
/// new paint to it. Characters selected with the Type tool take the edit instead of the whole type
/// object. A stop-only edit leaves rows without a gradient unchanged.
fn edit_gradient(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "paint.editGradient";
    for key in ["kind", "mode", "strokeMode"] {
        text_param(p, key, C)?;
    }
    let setup = gradient_edit_setup(s, p, C)?;
    let given = p;
    let p = setup.params(given);
    check_switches(p, &["reverse", "dither", "skipFreeform"], C)?;
    check_numbers(p, &["angle"], C)?;
    let count_in = count_in_param(p, C)?;
    // The checks above pass a null only in a saved step, where it reads as left out.
    let p = &without_nulls(p, &["kind", "mode", "strokeMode", "angle", "reverse", "dither", "skipFreeform", "countIn"]);
    let targets = GradientTargets::resolve(s, p, &setup, C)?;
    note_gradient_edit_targets(s, given, &setup, &targets);
    let GradientTargets { stroke, on_characters, selected, .. } = targets;
    let stop_edit = p.get("stop").is_some();
    let stop_targets_art = stop_edit && targets.has_art(s, p)?;
    let mode = stroke_mode_param(p, stroke, on_characters).map_err(|e| bad(C, e))?;
    if p.get("dither").and_then(Value::as_bool).is_some() && stroke {
        return Err(bad(C, "`dither` applies to gradient fills (stroke: false)"));
    }
    super::paint::check_keep_model(p, C)?;
    let model = super::paint::new_color_model(s, p);
    // New RGB stop colors take the document's model; those of the swatches the stops name don't.
    let stored = stop_colors(s, p, p);
    // Stops naming swatches take their colours from them.
    let linked = link_stops(&s.doc()?.doc, p).map_err(|e| bad(C, e))?;
    let linked = link_stop_edit(&s.doc()?.doc, linked).map_err(|e| bad(C, e))?;
    let p = &linked;
    let model = if p.get("keepModel").and_then(Value::as_bool) == Some(true) { None } else { model };
    let doc = stop_edit.then(|| s.doc().map(|st| st.doc.clone())).transpose()?;
    let stops = step_matcher(s, &targets, p, count_in, C)?;
    let GradientTargets { ids, type_paths, item, .. } = targets;
    // New art goes into the opacity mask that is being edited.
    let in_mask = doc.as_deref().is_some_and(|doc| doc.mask_edit.is_some());
    let cx = &EditContext { model: model.as_ref(), doc: doc.as_deref(), stops: stops.as_ref(), in_mask };
    // `skipFreeform` leaves out the rows, frames and characters that hold a freeform gradient, after checking the
    // params against that gradient as for any other target.
    let skip_freeform = bool_or(p, "skipFreeform", false);
    let skips = |paint: &Paint| skip_freeform && matches!(paint, Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform);
    let left_out = |paint: &Paint, b: Option<Rect>| -> Result<bool> {
        if !skips(paint) {
            return Ok(false);
        }
        apply_gradient_edit_in_model(paint, &with_stored_stops(p, paint, &stored), b, &|_| true, cx, true).map_err(|e| bad(C, e))?;
        Ok(true)
    };
    if on_characters {
        // As with paint.setFill on characters, the defaults for new art stay as they are, so the params are
        // checked against the characters' own paints alone.
        let mut shown = None;
        // The selected characters are in one story.
        let cx = &ids.first().map_or(*cx, |id| cx.on(*id));
        let (ids, changed) = edit_characters(s, stroke, !stop_edit, |cur, b, _, record| {
            if left_out(cur, Some(b))? {
                return Ok(false);
            }
            let next = apply_gradient_edit_in_model(cur, &with_stored_stops(p, cur, &stored), Some(b), &|_| true, cx, true).map_err(|e| bad(C, e))?;
            if record && (!stop_edit || next != *cur) {
                shown.get_or_insert_with(|| next.clone());
            }
            *cur = next;
            Ok(true)
        })?;
        // The gradient of the first characters edited is the last one used.
        if let Some(paint) = shown.filter(|_| changed || !stop_edit) {
            s.remember_paint(&paint);
        }
        return Ok(json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
    }
    // Validate against the defaults first so bad params fail without touching the document.
    let default_paint = if stroke { s.paint.stroke.clone() } else { s.paint.fill.clone() };
    let incompatible_default = incompatible_default(p, &default_paint, selected, mode);
    let new_default = edited_default(p, default_paint, selected, mode, &stored, cx).map_err(|e| bad(C, e))?;
    if !type_paths.is_empty() {
        let rows = super::typepath::row_items(s, p, &type_paths, !stroke, C)?;
        let row = type_paths.first().and_then(|id| rows.get(id)).copied().flatten();
        note_multi_frame_gradient_edit(s, p, &type_paths, row, stroke);
        let shapes: std::collections::BTreeMap<_, _> =
            type_paths.iter().filter_map(|id| Some((*id, super::typepath::shape_of(s.doc().ok()?.doc.node(*id)?)?))).collect();
        let mut skipped = vec![];
        let mut first_changed_frame = None;
        let changed = super::typepath::edit(s, &type_paths, "Gradient", |ap, id, bounds| {
            let Some(&index) = rows.get(&id) else { return Ok(()) };
            let cx = &cx.on(id);
            let painted = if stroke { ap.stroke_at(index).map(|st| st.paint_bounds(bounds)) } else { Some(bounds) };
            if left_out(ap.paint_at(index, !stroke).unwrap_or(&Paint::None), painted)? {
                skipped.push(id);
                return Ok(());
            }
            if stroke && !stop_edit {
                super::paint::restore_unpainted_stroke(ap, index, &new_default);
                if ap.stroke_at(index).is_none() {
                    // Create the row for its bounds; the object edit below supplies its gradient once.
                    ap.set_stroke(Paint::None);
                }
            }
            let b = if stroke { ap.stroke_at(index).map(|st| st.paint_bounds(bounds)) } else { Some(bounds) };
            let inside = shapes.get(&id).map(|n| n.contains_fn());
            let inside: &dyn Fn(Point) -> bool = match &inside {
                Some(f) => f,
                None => &|_| true,
            };
            let old = ap.paint_at(index, !stroke).unwrap_or(&Paint::None);
            let np = apply_gradient_edit_in_model(old, &with_stored_stops(p, old, &stored), b, inside, cx, true).map_err(|e| bad(C, e))?;
            if stop_edit {
                if np == *old {
                    keep_stop_tags(ap, index, stroke, np);
                    return Ok(());
                }
                first_changed_frame.get_or_insert(id);
            }
            ap.set_paint_at(index, !stroke, np);
            if let Some(m) = mode
                && let Some(st) = ap.stroke_at_mut(index)
            {
                st.gradient_mode = m;
            }
            Ok(())
        })?;
        let type_paths: Vec<NodeId> = type_paths.into_iter().filter(|id| rows.contains_key(id) && !skipped.contains(id)).collect();
        // With every frame left out, the defaults and the remembered paint stay as they are too.
        if !type_paths.is_empty() && (!stop_edit || changed > 0) {
            let shown_id = if stop_edit { first_changed_frame.as_ref() } else { type_paths.first() };
            if let Some(shown) = shown_id.and_then(|id| {
                let index = *rows.get(id)?;
                let n = super::typepath::shape_of(s.doc().ok()?.doc.node(*id)?)?;
                Some(super::paint::proxy_paint(&n, stroke, index))
            }) {
                s.remember_paint(&shown);
            }
            choose_edited(s, !stroke, new_default, p);
        }
        return Ok(json!({"ids": type_paths.iter().map(|i| i.0).collect::<Vec<_>>()}));
    }
    let of = super::appearance::reference_of(s, p, &ids, item, C)?;
    // Only design art was given or selected: nothing changes, the defaults and the remembered paint included.
    if selected && ids.is_empty() {
        // Params that the drawing default does not take have not been checked against any gradient yet.
        if incompatible_default && !stop_edit {
            let kind = if p.get("contour").is_some() {
                GradientKind::Contour
            } else if p.get("mode").is_some() {
                GradientKind::Freeform
            } else {
                GradientKind::Conic
            };
            let sample = Paint::Gradient(Box::new(GradientPaint::new(Gradient { kind, ..Gradient::default() })));
            apply_gradient_edit_in_model(&sample, &with_stored_stops(p, &sample, &stored), None, &|_| true, cx, false).map_err(|e| bad(C, e))?;
        }
        // An aligned `item` of the art alone is still checked: a row the art lacks, or that no other object has, is an error.
        edit_items(s, &ids, item, of, C, "Gradient", !stroke, |_, _| Ok(()))?;
        return Ok(json!({"ids": []}));
    }
    // The row of each object, found before `skipFreeform` leaves out the one whose stack an aligned `item` is a row of.
    let mut targets = super::appearance::item_targets(s, &ids, item, of, C, !stroke)?;
    // Type whose characters supply the paint is left out when all of them are.
    if skip_freeform {
        let doc = &s.doc()?.doc;
        let mut kept = Vec::with_capacity(targets.len());
        for (id, row) in targets {
            // An object without the row, and one whose row is not of the edited kind, are left to the edit.
            let Some((n, index)) = doc.node(id).zip(row).and_then(|(n, row)| Some((n, row.resolve(&n.appearance, !stroke, C).ok()?))) else {
                kept.push((id, row));
                continue;
            };
            let skipped = if index.is_none()
                && let NodeKind::Text(t) = &n.kind
            {
                let lb = t.local_bounds();
                let (mut runs, mut skipped) = (0, 0);
                for style in t.proxy_styles() {
                    let (paint, b) = if stroke { (&style.stroke, stroke_paint_bounds(lb, style.stroke_width)) } else { (&style.fill, lb) };
                    runs += 1;
                    skipped += usize::from(left_out(paint, Some(b))?);
                }
                runs > 0 && skipped == runs
            } else {
                match n.appearance.paint_at(index, !stroke) {
                    Some(old) if skips(old) => left_out(old, item_paint_bounds(n, index, !stroke))?,
                    _ => false,
                }
            };
            if !skipped {
                kept.push((id, row));
            }
        }
        targets = kept;
        // Everything was left out: the defaults and the remembered paint stay as they are too.
        if selected && targets.iter().all(|(_, row)| row.is_none()) {
            return Ok(json!({"ids": []}));
        }
    }
    let freeform = str_param(p, "kind").and_then(GradientKind::parse) == Some(GradientKind::Freeform);
    let shown_at = targets.iter().find_map(|(id, row)| Some((*id, (*row)?)));
    // Remember the first changed stop, or the first kept run of the first object with skipFreeform.
    let mut first_paint = None;
    // The objects returned: with a design's art, those with a row equal to the art's.
    let edited = super::appearance::edit_items_at(s, &targets, C, "Gradient", !stroke, |n, index| {
        let cx = &cx.on(n.id);
        if index.is_none()
            && let NodeKind::Text(t) = &mut n.kind
        {
            let lb = t.local_bounds();
            for r in t.proxy_runs_mut() {
                let (cur, b) = run_paint_mut(r, stroke, lb);
                if left_out(cur, Some(b))? {
                    continue;
                }
                let next =
                    apply_gradient_edit_in_model(cur, &with_stored_stops(p, cur, &stored), Some(b), &|_| true, cx, true).map_err(|e| bad(C, e))?;
                let changed_stop = stop_edit && next != *cur;
                *cur = next;
                if first_paint.is_none() && (changed_stop || (!stop_edit && skip_freeform && shown_at.is_some_and(|(id, _)| id == n.id))) {
                    first_paint = Some(cur.clone());
                }
            }
            return Ok(());
        }
        let b = item_paint_bounds(n, index, !stroke);
        // Only a gradient turning freeform needs the shape (its first points go inside it).
        let inside = (freeform && b.is_some()).then(|| n.contains_fn());
        let inside: &dyn Fn(Point) -> bool = match &inside {
            Some(f) => f,
            None => &|_| true,
        };
        let old = n.appearance.paint_at(index, !stroke).unwrap_or(&Paint::None);
        let np = apply_gradient_edit_in_model(old, &with_stored_stops(p, old, &stored), b, inside, cx, true).map_err(|e| bad(C, e))?;
        if stop_edit {
            if np == *old {
                keep_stop_tags(&mut n.appearance, index, stroke, np);
                return Ok(());
            }
            if first_paint.is_none() {
                first_paint = Some(np.clone());
            }
        }
        n.appearance.set_paint_at(index, !stroke, np);
        if let Some(m) = mode
            && let Some(st) = n.appearance.stroke_at_mut(index)
        {
            st.gradient_mode = m;
        }
        Ok(())
    })?;
    let answer = json!({"ids": edited.iter().map(|i| i.0).collect::<Vec<_>>()});
    if stop_targets_art && first_paint.is_none() {
        return Ok(answer);
    }
    if let Some(m) = mode
        && !selected
        && (setup.for_tool.is_some() || p.get("ids").is_none())
    {
        s.edit_new_art_stroke(|st| st.gradient_mode = m);
    }
    // Otherwise, remember the first object's paint, or the default without objects.
    let shown = match shown_at {
        _ if first_paint.is_some() => first_paint,
        Some((id, item)) => {
            s.doc()?.doc.node(id).map(|n| super::paint::proxy_paint(n, stroke, item.resolve(&n.appearance, !stroke, C).ok().flatten()))
        }
        None if ids.is_empty() => Some(new_default.clone()),
        None => None,
    };
    if let Some(shown) = shown {
        s.remember_paint(&shown);
    }
    choose_edited(s, !stroke, new_default, p);
    Ok(answer)
}

/// Give fill or stroke (`stroke`) `index` of `ap` the stop tags of `paint`, which equals the paint it has.
fn keep_stop_tags(ap: &mut Appearance, index: Option<usize>, stroke: bool, paint: Paint) {
    // Without a gradient there may be no such row.
    if matches!(paint, Paint::Gradient(_)) {
        ap.set_paint_at(index, !stroke, paint);
    }
}

/// Make `paint` the fill (`fill`) or stroke for new art after the gradient edit `p` of it. It keeps
/// the shape its swatch gives it, except after an edit that places the targeted gradient or gives
/// that one an aspect or a focal point.
fn choose_edited(s: &mut Session, fill: bool, paint: Paint, p: &Value) {
    let reshaped = ["aspect", "start", "end", "focal"].iter().any(|key| p.get(*key).is_some());
    let place = s.paint.swatch_place(fill).filter(|_| !reshaped);
    s.paint.choose_placed(fill, paint, place);
}

/// Whether the edit `p` of command `id` moves, adds or removes a stop, makes a new color from the one a stop has,
/// exchanges the colors of two stops or reverses the stops. Running such an edit on its own result gives another gradient.
pub(crate) fn reorders_stops(id: &str, p: &Value) -> bool {
    id == "paint.editGradient" && (stop_edit::builds_on_itself(&p["stop"]) || p["reverse"] == true)
}

fn gradient_has_text_range(s: &Session) -> bool {
    s.proxy_text_selection().is_some()
}

fn recorded_gradient_targets(s: &Session, p: &Value, cmd: &str) -> Result<Option<Vec<NodeId>>> {
    if let Some(value) = p.get("typePath") {
        return Ok(Some(vec![replay_gradient_type_path(s, p, value)?]));
    }
    if p.get("recordedTypePath").is_some() && !s.replaying() {
        return Err(bad(cmd, "`recordedTypePath` is an internal action replay marker"));
    }
    super::typepath::recorded_targets(s, p, cmd)
}

/// Resolve a recorded frame edit against the raw selection before resolving appearance rows.
fn replay_gradient_type_path(s: &Session, p: &Value, marker: &Value) -> Result<NodeId> {
    const CMD: &str = "paint.editGradient";
    if ["ids", "id"].iter().any(|key| p.get(*key).is_some_and(|value| !value.is_null())) {
        return Err(bad(CMD, "`typePath` cannot be used with `ids` or `id`"));
    }
    if marker.as_bool() != Some(true) {
        return Err(bad(CMD, "`typePath` is an internal replay marker and must be true"));
    }
    if super::switch_or(p, "defaultsOnly", false, CMD)? {
        return Err(bad(CMD, "`defaultsOnly` cannot be combined with a selected text frame replay"));
    }
    if gradient_has_text_range(s) {
        return Err(bad(CMD, "a recorded frame gradient needs a selected frame, not a character selection"));
    }
    let one_frame = || bad(CMD, "a recorded frame gradient needs exactly one selected text frame");
    let st = s.active().ok_or_else(one_frame)?;
    let [id] = st.selection.objects.as_slice() else { return Err(one_frame()) };
    if st.doc.is_graph_design_art(*id) || !st.doc.node(*id).is_some_and(super::select::has_selectable_type_path) {
        return Err(one_frame());
    }
    Ok(*id)
}

/// The legacy single-frame marker remains unchanged. A new multi-frame step keeps the row and
/// the fill or stroke that the live edit resolved.
fn note_multi_frame_gradient_edit(s: &mut Session, p: &Value, paths: &[NodeId], row: Option<usize>, stroke: bool) {
    if paths.len() > 1 && p.get("typePath").is_none() && p.get("recordedTypePath").is_none() && super::typepath::replayable_frames(s) == Some(paths) {
        super::typepath::note_frame_edit(s, p, row, Some(stroke));
    }
}

/// Keeps in the step of a gradient edit what its replay needs: that it changes only the paint for new art (`given` holds the
/// params as they came), the paint kind of a preview, and that it edits the one type path selected.
fn note_gradient_edit_targets(s: &mut Session, given: &Value, setup: &GradientEditSetup, targets: &GradientTargets) {
    if setup.for_tool.is_some() {
        super::paint::note_tool_color_params(s, given);
    }
    // A preview applied again, also as a step of a batch, edits the same paint after the active proxy changed.
    if s.previewing {
        s.note_journal("stroke", json!(targets.stroke));
    }
    // A recording can use the single-frame marker only when its raw selection also satisfies that marker's replay contract.
    if setup.replay_targets.is_none()
        && targets.type_paths.len() == 1
        && s.active().is_some_and(|st| st.selection.objects.len() == 1)
        && !gradient_has_text_range(s)
    {
        s.note_journal("typePath", Value::Bool(true));
    }
}

/// A painted stroke on a type run without a weight gets 1 pt.
pub(crate) fn run_stroke_weight(style: &mut vectorcraft_doc::CharStyle) {
    if style.stroke_width == 0.0 {
        style.stroke_width = 1.0;
    }
}

/// A type run's fill or stroke paint and the box (text space) an unplaced gradient on it fits:
/// the layout bounds `lb`, grown by half the run's stroke weight for strokes.
pub(crate) fn run_paint_mut(r: &mut vectorcraft_doc::TextRun, stroke: bool, lb: Rect) -> (&mut Paint, Rect) {
    style_paint_mut(&mut r.style, stroke, lb)
}

/// [`run_paint_mut`] of a character style.
fn style_paint_mut(style: &mut vectorcraft_doc::CharStyle, stroke: bool, lb: Rect) -> (&mut Paint, Rect) {
    if stroke {
        let b = stroke_paint_bounds(lb, style.stroke_width);
        (&mut style.stroke, b)
    } else {
        (&mut style.fill, lb)
    }
}

/// The box an unplaced gradient on fill or stroke `index` of `n` fits (`None`: the topmost): the
/// geometric bounds, grown by half the weight for a stroke (`None` without that stroke).
pub(crate) fn item_paint_bounds(n: &Node, index: Option<usize>, fill: bool) -> Option<Rect> {
    let b = n.geometric_bounds()?;
    if fill { Some(b) } else { n.appearance.stroke_at(index).map(|st| st.paint_bounds(b)) }
}

/// The box of the topmost stroke that `n` has once `paint.setStroke` gives it `paint`, which can add
/// the stroke or restore its weight.
pub(crate) fn new_stroke_bounds(n: &Node, paint: &Paint) -> Option<Rect> {
    let bounds = n.geometric_bounds()?;
    let mut look = (*n.appearance).clone();
    super::paint::restore_unpainted_stroke(&mut look, None, paint);
    look.set_paint_at(None, false, paint.clone());
    look.stroke_at(None).map(|stroke| stroke.paint_bounds(bounds))
}

/// `paint` as applied to a type run whose text space `xf` maps to the document: a vector given in
/// document coordinates moves into text space, and an aspect without a vector places the gradient
/// on the run's `bounds` (text space). A pattern that `p` names with `pattern` is placed in document
/// coordinates too, and moves into text space.
pub(crate) fn place_run_paint(paint: &Paint, p: &Value, xf: Affine, bounds: Rect) -> Paint {
    let mut out = place_paint(paint, p, Some(bounds));
    if let Paint::Pattern { xf: at, .. } = &mut out
        && super::paint::names_pattern(p)
        && let Some(inv) = invert(xf)
    {
        *at = inv * *at;
    }
    if let (Paint::Gradient(src), Paint::Gradient(g)) = (paint, &mut out)
        && (src.geom.is_some() || src.freeform.is_some())
        && !fits_as_swatch(p)
        && let Some(inv) = invert(xf)
    {
        g.transform(inv);
        g.angle = g.geom.map_or(g.angle, |geom| geom.angle_deg());
    }
    out
}

/// Maximum absolute difference per coefficient of a page placement.
const PAGE_PLACEMENT_TOLERANCE: f64 = 1e-6;

/// Whether storing `to` agrees with `stored` in text space and with `at` on the page, within rounding.
pub(crate) fn same_placement(space: Affine, stored: Affine, to: Affine, at: Affine) -> bool {
    let det = space.determinant();
    if space == Affine::IDENTITY || !det.is_finite() || det == 0.0 {
        return false;
    }
    let inverse = space.inverse();
    let candidate = inverse * to;
    let page = space * candidate;
    nearly(inverse, to, candidate, stored)
        && nearly(space, candidate, page, at)
        && page.as_coeffs().into_iter().zip(at.as_coeffs()).all(|(a, b)| (a - b).abs() <= PAGE_PLACEMENT_TOLERANCE)
}

/// Whether `product` and `expected` differ by at most four machine epsilons times the sum of the
/// magnitudes of the terms in each coefficient of `left * right`.
fn nearly(left: Affine, right: Affine, product: Affine, expected: Affine) -> bool {
    let [a, b, c, d, e, f] = left.as_coeffs();
    let right = right.as_coeffs();
    let product = product.as_coeffs();
    let expected = expected.as_coeffs();
    [0, 2, 4].into_iter().all(|i| {
        let (x, y) = (right[i], right[i + 1]);
        let (tx, ty) = if i == 4 { (e, f) } else { (0.0, 0.0) };
        let close = |j: usize, scale: f64| scale.is_finite() && (product[j] - expected[j]).abs() <= (4.0 * f64::EPSILON) * scale;
        close(i, (a * x).abs() + (c * y).abs() + tx.abs()) && close(i + 1, (b * x).abs() + (d * y).abs() + ty.abs())
    })
}

/// Whether a paint's placement and lengths are finite.
pub(super) fn paint_placement_finite(paint: &Paint) -> bool {
    match paint {
        Paint::Pattern { xf, .. } => xf.is_finite(),
        Paint::Gradient(g) => {
            let mut geoms = [&g.geom, &g.shape].into_iter().flatten();
            geoms.all(|v| [Some(v.start), Some(v.end), v.focal].iter().flatten().all(|p| p.is_finite()) && v.aspect.is_finite())
                && g.freeform.as_ref().is_none_or(|f| f.points.iter().all(|p| p.at.is_finite() && p.spread.is_finite()))
                && g.contour().is_none_or(|c| c.distance.is_finite())
        }
        Paint::None | Paint::Solid { .. } => true,
    }
}

/// Whether the place `p` gives `paint` on the page stays finite in the text space `xf` maps from,
/// and a pattern's matrix can be undone there and maps back to that place. True without a place.
pub(crate) fn places_on_run(paint: &Paint, p: &Value, xf: Affine) -> bool {
    let placed = match paint {
        Paint::Pattern { .. } => super::paint::names_pattern(p),
        Paint::Gradient(g) => (g.geom.is_some() || g.freeform.is_some()) && !fits_as_swatch(p),
        _ => false,
    };
    if !placed {
        return true;
    }
    if invert(xf).is_none() {
        return false;
    }
    // An explicit placement does not depend on the run bounds.
    let placed = place_run_paint(paint, p, xf, Rect::ZERO);
    match (paint, &placed) {
        (Paint::Pattern { xf: at, .. }, Paint::Pattern { xf: local, .. }) => {
            let det = local.determinant();
            det.is_finite()
                && det != 0.0
                && local.inverse().is_finite()
                && (xf * *local)
                    .as_coeffs()
                    .into_iter()
                    .zip(at.as_coeffs())
                    .all(|(a, b)| (a - b).abs() <= PAGE_PLACEMENT_TOLERANCE.max(b.abs() * 1e-11))
        }
        _ => paint_placement_finite(&placed),
    }
}

/// An error when the pattern `p` names with `pattern` cannot be placed on a type run whose text space
/// `xf` maps to the document ([`places_on_run`]): type drawn flat, or a matrix out of range there.
pub(crate) fn check_run_pattern(paint: &Paint, p: &Value, xf: Affine) -> Result<()> {
    if matches!(paint, Paint::Pattern { .. }) && !places_on_run(paint, p, xf) {
        return Err(bad("paint", "`patternMatrix` is out of range in the type's own space"));
    }
    Ok(())
}

/// The inverse of `a`, unless it flattens what it maps ([`flattens`]): also of a very small scale,
/// such as that of type scaled down to a ten-millionth.
fn invert(a: Affine) -> Option<Affine> {
    (!flattens(a)).then(|| a.inverse()).filter(|inv| inv.is_finite())
}

/// What `paint.setGradientGeom` sets, in document coordinates (None: kept).
struct GeomEdit {
    vector: Option<(Point, Point)>,
    aspect: Option<f64>,
    /// Some(None) centres the focal point.
    focal: Option<Option<Point>>,
}

impl GeomEdit {
    fn parse(p: &Value) -> std::result::Result<Self, String> {
        let point = |k: &str| p.get(k).map(|_| point_param(p, k).ok_or_else(|| format!("`{k}` must be [x, y]"))).transpose();
        let vector = match (point("start")?, point("end")?) {
            (Some(s), Some(e)) => Some((s, e)),
            (None, None) => None,
            _ => return Err("give both `start` and `end` [x, y] (or neither)".into()),
        };
        let focal = match p.get("focal") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(_) => Some(point("focal")?),
        };
        Ok(Self { vector, aspect: aspect_param(p)?, focal })
    }
}

/// `cur` with the vector, aspect and focal point of `e` (given in the document). `to_doc` maps
/// the paint's space (text space for type runs) to the document and `bounds` (in that space) fits
/// an unplaced gradient, so what the document shows carries over where `e` keeps it. An error
/// when `e` gives what the gradient's kind can't take (a negative aspect other than a conic's, or
/// a conic's or diamond's focal point).
fn vector_paint(cur: &Paint, e: &GeomEdit, to_doc: Affine, bounds: Option<Rect>, model: Option<&super::paint::StoreIn>) -> Parsed<Option<Paint>> {
    let mut gp = gradient_for_edit(cur, model);
    let kind = gp.gradient.kind;
    if kind == GradientKind::Contour {
        return Err("a contour gradient follows the shape's outline; use `paint.editGradient` to change its distance, direction or corners".into());
    }
    let edit_aspect = e.aspect.map(|a| aspect_for(kind, a)).transpose()?;
    if matches!(kind, GradientKind::Conic | GradientKind::Diamond) {
        no_focal(e)?;
    }
    let Some(from_doc) = invert(to_doc) else { return Ok(None) };
    let map = |mut g: GradientGeom, a: Affine| {
        if a != Affine::IDENTITY {
            g.transform(a, kind);
        }
        g
    };
    let shown = gp.geom.map(|g| g.drawn_as(kind)).or_else(|| bounds.map(|b| gp.resolve(b))).map(|g| map(g, to_doc));
    let Some((start, end)) = e.vector.or_else(|| shown.map(|g| (g.start, g.end))) else { return Ok(None) };
    let aspect = edit_aspect.or_else(|| shown.map(|g| g.aspect)).unwrap_or(1.0);
    let mut geom = GradientGeom { start, end, aspect, focal: None };
    match (e.focal, shown) {
        _ if kind != GradientKind::Radial => {}
        (Some(f), _) => geom.set_focal(f),
        (None, Some(b)) => geom.keep_focal_from(&b),
        (None, None) => {}
    }
    let geom = map(geom, from_doc);
    gp.angle = geom.angle_deg();
    gp.geom = Some(geom);
    gp.shape = None;
    Ok(Some(Paint::Gradient(Box::new(gp))))
}

/// Set the targeted gradient's placement, restoring an unpainted type path stroke's weight
/// before fitting the gradient to its paint bounds. `typePath` limits a type path selection to
/// one selected path without routing the edit to its characters. Characters selected with the Type
/// tool take the placement alone.
fn set_gradient_geom(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "paint.setGradientGeom";
    let edit = GeomEdit::parse(p).map_err(|e| bad(C, e))?;
    // `index` is an alias of `item`.
    let mut p = p.clone();
    if let (None, Some(i)) = (p.get("item"), p.get("index").cloned()) {
        p["item"] = i;
    }
    let p = &p;
    let recorded = super::typepath::recorded_targets(s, p, C)?;
    let item = gradient_item_target(s, p, C)?;
    let stroke = gradient_edits_stroke_with_replay_targets(s, p, item, C, recorded.as_deref().unwrap_or_default())?;
    if recorded.is_none() && characters_edit_stroke(s, p, C)?.is_some() {
        let model = super::paint::new_color_model(s, &Value::Null);
        let (ids, _) = edit_characters(s, stroke, true, |cur, b, xf, _| {
            if let Some(placed) = vector_paint(cur, &edit, xf, Some(b), model.as_ref()).map_err(|e| bad(C, e))? {
                *cur = placed;
            }
            Ok(true)
        })?;
        return Ok(json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
    }
    let item = item.of_kind(s, !stroke);
    let mut type_paths = match recorded {
        Some(ids) => ids,
        None => super::typepath::gradient_targets(s, p)?,
    };
    if let Some(v) = p.get("typePath") {
        let id = v.as_u64().map(NodeId).ok_or_else(|| bad(C, "`typePath` must be a selected type path object id"))?;
        if !type_paths.contains(&id) {
            return Err(bad(C, "`typePath` requires a selected type path and no non-null `ids` or `id`"));
        }
        type_paths.retain(|target| *target == id);
    }
    if !type_paths.is_empty() {
        let rows = super::typepath::row_items(s, p, &type_paths, !stroke, C)?;
        if p.get("typePath").is_none() {
            let row = type_paths.first().and_then(|id| rows.get(id).copied().flatten());
            super::typepath::note_frame_edit(s, p, row, Some(stroke));
        }
        let model = super::paint::new_color_model(s, &Value::Null);
        let changed = super::typepath::edit(s, &type_paths, "Gradient", |ap, id, bounds| {
            let Some(&index) = rows.get(&id) else { return Ok(()) };
            let cur = Paint::Gradient(Box::new(gradient_for_edit(ap.paint_at(index, !stroke).unwrap_or(&Paint::None), model.as_ref())));
            if stroke {
                super::paint::restore_unpainted_stroke(ap, index, &cur);
                if ap.stroke_at(index).is_none() {
                    ap.set_stroke(cur.clone());
                }
            }
            let b = if stroke { ap.stroke_at(index).map(|st| st.paint_bounds(bounds)) } else { Some(bounds) };
            if let Some(np) = vector_paint(&cur, &edit, Affine::IDENTITY, b, model.as_ref()).map_err(|e| bad(C, e))? {
                ap.set_paint_at(index, !stroke, np);
            }
            Ok(())
        })?;
        if changed > 0
            && let Some(shown) = type_paths.first().and_then(|id| {
                let index = *rows.get(id)?;
                let n = super::typepath::shape_of(s.doc().ok()?.doc.node(*id)?)?;
                Some(super::paint::proxy_paint(&n, stroke, index))
            })
        {
            s.remember_paint(&shown);
        }
        return Ok(json!({"ids": type_paths.iter().filter(|id| rows.contains_key(*id)).map(|i| i.0).collect::<Vec<_>>()}));
    }
    let targets = match item {
        ItemTarget::Top if !super::appearance::targets_contents(p)? => {
            let roots = super::given_objects(s, p, C)?.map_or_else(|| selected_roots(s), |ids| Ok(outermost(&s.doc()?.doc, ids)))?;
            // A Live Paint group's fill gradient is on its faces and its stroke gradient on its edges.
            let skipped = super::paint::live_paint_parts_skipped(&s.doc()?.doc, &roots, !stroke);
            leaf_targets(s, &roots)?.into_iter().filter(|id| !skipped.contains(id)).collect()
        }
        _ => item.targets_for(s, p, !stroke)?,
    };
    if targets.is_empty() {
        return Err(EngineError::Other("nothing selected".into()));
    }
    let targets = super::appearance::drop_design_art_rows(s, targets, item, !stroke, C)?;
    let model = super::paint::new_color_model(s, &Value::Null);
    let of = super::appearance::reference_of(s, p, &targets, item, C)?;
    // The objects returned: with a design's art, those with a row equal to the art's.
    let targets = edit_items(s, &targets, item, of, C, "Gradient", !stroke, |n, index| {
        if index.is_none()
            && let NodeKind::Text(t) = &mut n.kind
        {
            let (xf, lb) = (t.xf, t.local_bounds());
            for r in t.proxy_runs_mut() {
                if stroke {
                    run_stroke_weight(&mut r.style);
                }
                let (paint, b) = run_paint_mut(r, stroke, lb);
                if let Some(np) = vector_paint(paint, &edit, xf, Some(b), model.as_ref()).map_err(|e| bad(C, e))? {
                    *paint = np;
                }
            }
            return Ok(());
        }
        let b = item_paint_bounds(n, index, !stroke);
        let cur = n.appearance.paint_at(index, !stroke).unwrap_or(&Paint::None);
        if let Some(np) = vector_paint(cur, &edit, Affine::IDENTITY, b, model.as_ref()).map_err(|e| bad(C, e))? {
            n.appearance.set_paint_at(index, !stroke, np);
        }
        Ok(())
    })?;
    Ok(json!({ "ids": targets.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_color::Color;

    /// A freeform gradient taken off the art it was placed on has its points' colors as stops: one
    /// with its point's color keeps its swatch, another is replaced.
    #[test]
    fn an_unplaced_freeform_gradient_keeps_the_swatches_of_its_points() {
        use vectorcraft_color::freeform::{Freeform, FreeformPoint};
        let (red, blue, green) = (Color::rgb8(200, 20, 30), Color::rgb8(20, 30, 200), Color::rgb8(20, 200, 30));
        let points = [red, blue].map(|c| FreeformPoint::new(kurbo::Point::new(10.0, 10.0), c)).to_vec();
        let linked = |offset, color| GradientStop { swatch: Some("Ink".into()), tint: 0.5, ..GradientStop::new(offset, color) };
        let mut g = GradientPaint::new(vectorcraft_color::gradient::Gradient {
            kind: GradientKind::Freeform,
            stops: vec![linked(0.0, red), linked(1.0, green)],
            ..Default::default()
        });
        g.freeform = Some(Freeform { points, ..Default::default() });
        let Paint::Gradient(out) = unplaced(&Paint::Gradient(Box::new(g))) else { panic!("a gradient") };
        assert!(out.freeform.is_none());
        let stops: Vec<_> = out.gradient.stops.iter().map(|s| (s.color, s.swatch.as_deref(), s.tint)).collect();
        assert_eq!(stops, [(red, Some("Ink"), 0.5), (blue, None, 1.0)]);
    }

    fn linked(stops: &[(f32, &str)]) -> Paint {
        let stops = stops.iter().map(|(offset, hex)| GradientStop::new(*offset, Color::from_hex(hex).unwrap())).collect();
        let mut paint = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
        paint.swatch = Some("Linked".into());
        Paint::Gradient(Box::new(paint))
    }

    fn swatch(paint: &Paint) -> Option<&str> {
        match paint {
            Paint::Gradient(g) => g.swatch.as_deref(),
            _ => None,
        }
    }

    #[test]
    fn writing_the_stops_a_paint_already_has_keeps_its_gradient_swatch() {
        let paint = linked(&[(0.0, "#ffffff"), (1.0, "#000000")]);
        let same = json!({"stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]});
        assert_eq!(swatch(&apply_gradient_edit(&paint, &same, None).unwrap()), Some("Linked"));
        let other = json!({"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#000000"}]});
        assert_eq!(swatch(&apply_gradient_edit(&paint, &other, None).unwrap()), None, "new stops unlink the swatch");
    }

    /// An aspect edit of a gradient that fits each object keeps its focal point at the same place in
    /// the ellipse, with a box to place it on and without one.
    #[test]
    fn an_aspect_edit_of_a_fitted_gradient_keeps_its_focal_point_in_the_ellipse() {
        let mut shape = GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect: 0.5, focal: None };
        shape.set_focal(Some(Point::new(0.2, 0.2)));
        let in_ellipse = |g: &GradientGeom| g.unit_frame().unwrap().inverse() * g.focal.unwrap();
        let radial = vectorcraft_color::Gradient { kind: GradientKind::Radial, ..Default::default() };
        let paint = Paint::Gradient(Box::new(GradientPaint { shape: Some(shape), ..GradientPaint::new(radial) }));
        for bounds in [None, Some(Rect::new(10.0, 10.0, 90.0, 40.0))] {
            let Paint::Gradient(g) = apply_gradient_edit(&paint, &json!({"aspect": 80}), bounds).unwrap() else { panic!("a gradient") };
            assert_eq!((g.geom.is_some(), g.shape.is_some()), (bounds.is_some(), bounds.is_none()));
            let edited = g.geom.or(g.shape).unwrap();
            assert!((edited.aspect - 0.8).abs() < 1e-9, "{edited:?}");
            assert!((in_ellipse(&edited) - in_ellipse(&shape)).hypot() < 1e-6, "{edited:?}");
        }
    }

    #[test]
    fn a_swatch_with_only_a_shape_keeps_its_aspect_and_focal_point() {
        let mut shape = GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect: 0.5, focal: None };
        shape.set_focal(Some(Point::new(0.2, 0.2)));
        let in_ellipse = |g: &GradientGeom| g.unit_frame().unwrap().inverse() * g.focal.unwrap();
        let radial = Gradient { kind: GradientKind::Radial, ..Default::default() };
        let paint = Paint::Gradient(Box::new(GradientPaint { shape: Some(shape), ..GradientPaint::new(radial) }));
        let bounds = Rect::new(10.0, 10.0, 90.0, 40.0);
        let Paint::Gradient(g) = place_as(&paint, &Value::Null, true, Some(bounds)) else { panic!("a gradient") };
        let placed = g.geom.expect("a placed gradient");
        assert!((placed.aspect - 0.5).abs() < 1e-9, "{placed:?}");
        assert!((in_ellipse(&placed) - in_ellipse(&shape)).hypot() < 1e-6, "{placed:?}");
    }

    #[test]
    fn the_stop_and_edit_parsers_refuse_a_name_that_is_not_a_string() {
        let stops = json!([{"offset": 0, "color": "#ffffff", "swatch": 5}, {"offset": 1, "color": "#000000"}]);
        assert_eq!(parse_stops(&stops).unwrap_err(), "stop 0: `swatch` must be a string");
        let paint = linked(&[(0.0, "#ffffff"), (1.0, "#000000")]);
        assert_eq!(apply_gradient_edit(&paint, &json!({"kind": 5}), None).unwrap_err(), "`kind` must be a string");
        assert_eq!(apply_gradient_edit(&paint, &json!({"mode": 5}), None).unwrap_err(), "`mode` must be a string");
    }

    #[test]
    fn writing_the_same_stops_reversed_unlinks_the_gradient_swatch() {
        let paint = linked(&[(0.0, "#ffffff"), (1.0, "#000000")]);
        let reversed = json!({"stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}], "reverse": true});
        assert_eq!(swatch(&apply_gradient_edit(&paint, &reversed, None).unwrap()), None, "reversed stops unlink the swatch");
    }

    #[test]
    fn a_swatch_keeps_a_radial_aspect_past_the_edit_range() {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let mut paint = GradientPaint::new(Gradient::new(GradientKind::Radial, stops));
        paint.swatch = Some("Thin".into());
        paint.geom = Some(GradientGeom { start: Point::new(0.0, 0.0), end: Point::new(1.0, 0.0), aspect: 1000.0, focal: None });
        let placed = place_paint(&Paint::Gradient(Box::new(paint)), &json!({"swatch": "Thin"}), Some(Rect::new(0.0, 0.0, 100.0, 100.0)));
        let Paint::Gradient(g) = placed else { panic!("a gradient") };
        assert_eq!(g.geom.expect("a placed gradient").aspect, 1000.0);
    }

    /// A gradient given to fit objects keeps an aspect ratio past the range of the aspect edits, as a swatch does.
    #[test]
    fn a_gradient_that_fits_objects_keeps_an_aspect_past_the_edit_range() {
        let (least, most) = GradientGeom::ASPECT_RANGE.into_inner();
        let vector = json!({"kind": "radial", "start": [0, 0], "end": [1, 0]});
        for (gradient, percent, fitted, edited) in [
            (json!({"kind": "radial"}), 100_000.0, 1000.0, most),
            (vector.clone(), 100_000.0, 1000.0, most),
            (vector.clone(), 0.1, 0.001, least),
            (vector.clone(), 1e308, most, most),
            (vector, 0.0, least, least),
        ] {
            let mut g = gradient;
            g["aspect"] = json!(percent);
            for (fits, want) in [(true, fitted), (false, edited)] {
                let paint = parse_gradient(&g, fits).unwrap();
                let aspect = paint.geom.or(paint.shape).expect("an ellipse").aspect;
                assert!((aspect - want).abs() < 1e-9, "{g}, fits: {fits}: {aspect}, not {want}");
            }
        }
    }

    /// A gradient of `kind` with the vector `start` to `end` and `focal` in an ellipse that a file gives
    /// the aspect ratio -0.5.
    fn negative_aspect(kind: GradientKind, start: (f64, f64), end: (f64, f64), focal: (f64, f64)) -> Paint {
        let focal = (kind == GradientKind::Radial).then_some(focal.into());
        let geom = GradientGeom { start: start.into(), end: end.into(), aspect: -0.5, focal };
        Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient { kind, ..Default::default() }) }))
    }

    /// A swatch whose stored gradient has a negative aspect ratio gives art the ellipse the swatch shows.
    #[test]
    fn a_swatch_with_a_negative_aspect_is_applied_as_it_is_drawn() {
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        for (kind, aspect) in [(GradientKind::Radial, 0.5), (GradientKind::Diamond, 0.5), (GradientKind::Conic, -0.5)] {
            let swatch = negative_aspect(kind, (0.0, 0.0), (1.0, 0.0), (0.4, 0.1));
            let Paint::Gradient(g) = place_as(&swatch, &Value::Null, true, Some(bounds)) else { panic!("a gradient") };
            let geom = g.geom.expect("a placed gradient");
            assert_eq!(geom.aspect, aspect, "{kind:?}");
            if kind == GradientKind::Radial {
                assert!(geom.focal.is_some_and(|f| f.distance(Point::new(70.0, 55.0)) < 1e-9), "{geom:?}");
            }
        }
    }

    /// The first aspect edit of a radial gradient that a file gives a negative aspect ratio leaves the
    /// focal point on its side of the vector.
    #[test]
    fn an_aspect_edit_of_a_negative_aspect_keeps_the_focal_point_on_its_side() {
        let paint = negative_aspect(GradientKind::Radial, (200.0, 200.0), (300.0, 200.0), (240.0, 210.0));
        for (percent, focal) in [(50.0, Point::new(240.0, 210.0)), (100.0, Point::new(240.0, 220.0))] {
            let p = json!({ "aspect": percent });
            let edited = apply_gradient_edit(&paint, &p, None).unwrap();
            let placed = vector_paint(&paint, &GeomEdit::parse(&p).unwrap(), Affine::IDENTITY, None, None).unwrap().unwrap();
            for (command, out) in [("editGradient", edited), ("setGradientGeom", placed)] {
                let Paint::Gradient(g) = out else { panic!("a gradient") };
                let geom = g.geom.expect("a placed gradient");
                assert_eq!(geom.aspect, percent / 100.0, "{command}");
                assert!(geom.focal.is_some_and(|f| f.distance(focal) < 1e-9), "{command}: {geom:?}");
            }
        }
    }
}
