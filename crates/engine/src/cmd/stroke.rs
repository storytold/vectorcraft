//! The Stroke panel: weight, cap, join, alignment, dashes, arrowheads, width profiles and brushes.
//! With type selected it edits the characters' stroke (weight, cap, join, miter limit, dashes).
//! Selected type paths edit and show their own strokes.

use std::borrow::Cow;

use craft_geom::PathData;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    ArrowAlign, Arrowhead, CharStyle, CustomArrowhead, Dash, Document, LineCap, LineJoin, Node, NodeKind, SavedProfile, StrokeAlign,
    StrokeGradientMode, StrokeLayer, TextObject, Unit, WidthProfile,
};
use vectorcraft_tools::builder::is_live_paint;

use super::appearance::{ItemTarget, edit_items, item_target, targets_contents};
use super::paint::{live_paint_parts_skipped, painted};
use super::{
    CommandSpec, Result, Session, always, appearance_owner, bad, check_numbers, check_switches, cmd, has_doc, in_range, index_opt, ok, param_in,
    stands_for_contents, str_param, switch_or, text_param,
};
use crate::DocState;
use crate::inspect::{ALIGNS, CAPS, JOINS, StrokeMixed, char_stroke_scale, node_stroke, proxy_text_strokes, scale_layer, text_strokes};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "stroke.set",
            "Stroke Options",
            ["Window", "Stroke"],
            None,
            "{weight?: pt 0..1000, cap?: butt|round|square, join?: miter|round|bevel, miterLimit?: 1..500 (it and weight: outside, an error), align?: center|inside|outside, dash?: [d,g,…]|null (a 0 dash with a round or projecting cap draws dots or squares; a new pattern keeps the current offset and alignment), dashOffset? (exact dashes only), alignDashes?: bool (true: dashes fitted to corners and path ends, every run between them holding whole periods with a dash centred on each corner and end; false, the default for a new pattern: exact lengths), startArrow?, endArrow?: Arrow|NotchedArrow|ArrowOpen|LineArrow|Barbed|Concave|DoubleArrow|HalfArrowLeft|HalfArrowRight|Chevron|Feather|Swallowtail|Triangle|TriangleOpen|TriangleReverse|TriangleBar|Kite|Leaf|Drop|Circle|CircleOpen|HalfCircle|Oval|Target|Square|SquareOpen|Tag|TagOpen|Diamond|DiamondOpen|Hexagon|HexagonOpen|Star|Cross|Plus|Bar|DoubleBar|DotOnBar|Slash|DoubleSlash|Bracket|Fork|null|{custom: name} (a custom arrowhead of the arrowheads file, stroke.arrowheads.list)|{Custom: {name, path, stop?}} (a custom head with its art, as document.inspect reports one; stop: where the stroke ends under the head, in head units back from the tip, 0..64 (otherwise, or without one, halfway along the head); refused when the path fills no area, parts thinner than a millionth of a head unit counting as none, or has more than 4096 anchors, more than 4096 subpaths or a point more than 64 head units from the tip) (HalfArrowLeft/Right: one barb, left or right of the direction the head points), arrowAlign?: \"extend\" (tip past the end point, default)|\"tip\" (tip on the end point; the stroke is shortened), profile?: \"uniform\"|\"lens\"|\"taperStart\"|\"taperEnd\"|\"pinch\"|\"teardrop\"|\"wave\"|a saved profile's name (stroke.widthProfile.list), widthPoints?, profileStart?, gradientMode? (as document.inspect reports them in strokeOptions, so those read back unchanged; ignored here: a custom profile is set with the Width tool, profileStart with stroke.widthProfile.setStart, gradientMode with paint.editGradient), item?: stroke item index|null (omitted: the Appearance panel's active item if it is a stroke, else the top stroke, created when missing: a selected or given group's, layer's or blend's own (a layer targeted in the Layers panel stands for its art) when it has one and `target` is not \"contents\", else that of each object in it (a blend's key objects, and its steps follow); for an object in a compound path or compound shape, the outermost compound's), ids?|id?, objectOnly?: bool (requires ids or id; keeps new-art paint, the active proxy and remembered colors), typePaths?: bool (requires ids or id: the stroke of the type paths of that area type or type on a path, not its characters'; type that is hidden or locked is an error; item is then a row of the type path), defaultsOnly?: bool, target?: \"object\"|\"contents\", aligned?: bool (index and item are rows of the stack of the first of ids, else of the first selected object's reference stack (see docs/mcp.md for compound members and Contents edits): each other target edits its equal one, as the Appearance panel does for a mixed selection; with the art of a graph design in a series given first, rows of the art's stack: docs/mcp.md)} Without a stroke item, type takes weight, cap, join, miterLimit, align (around its glyph outlines; the type stays live) and the dash options as its characters' stroke (every run; text.setRangeStyle `strokeOptions` styles a range), and images and symbol instances (also in groups) are left alone; a Live Paint group takes them on its edges only. With nothing selected (and no ids) they set up the next object drawn (appearance.newArt; weight always does). On a path directly in a graph series, the graph also stores the weight, caps, joins, miter limit and dashes it changes on the topmost visible stroke (docs/mcp.md); on a graph label's stroke row, the graph stores the label's topmost visible fill and stroke rows for every label of its kind, and on its characters the stroke options they take; on a graph's axis line, tick mark or radar ring, the graph stores the paint, weight, opacity and blend mode of its topmost visible fill and stroke rows that the edit changes, and the weight it writes to the topmost visible stroke, for every line of its kind, and not its caps, joins, dashes, alignment or arrowheads. While the Live Paint Bucket is the active tool and no ids, id or item are given (a null ids or id counts as none), or `defaultsOnly: true` is given (refused with ids, id or item), only the stroke for new art changes (the bucket paints edges with its color and weight) → {objects: how many objects took the stroke options}",
            has_doc,
            stroke_set
        ),
        cmd!(
            "stroke.weightUp",
            "Stroke Weight Up",
            [],
            Some("Cmd+Alt+."),
            "{ids?|id?, defaultsOnly?: bool (as stroke.set), orNewArt?: bool (leave strokes without paint alone, and when no stroke with paint is a target, step the weight of the next object drawn)} raise each selected stroke's weight by one step of Units › Stroke (a quarter unit below one unit, then whole units; up to 1000 pt), each from its own weight: the selected objects' active or top stroke (a group's, layer's or blend's own when it has one, as stroke.set), type's stroked characters; objects without a stroke, and a Live Paint group's faces, are left alone. When the stepped strokes end up with one weight, the next object drawn takes it too. With nothing selected (and no ids), the weight of the next object drawn, and so while the Live Paint Bucket is the active tool and no ids or id are given (a null one counts as none), or `defaultsOnly: true` is given. On a path directly in a graph series, the graph also stores the new weight of the topmost visible stroke, and on a graph label the new weight of its characters' stroke or its stroke row for every label of its kind, and on a graph's axis line, tick mark or radar ring its rows for every line of its kind (docs/mcp.md) → {objects}",
            has_doc,
            |s, p| stroke_step(s, p, true)
        ),
        cmd!(
            "stroke.weightDown",
            "Stroke Weight Down",
            [],
            Some("Cmd+Alt+,"),
            "{ids?|id?, defaultsOnly?: bool (as stroke.set), orNewArt?: bool (as stroke.weightUp)} lower each selected stroke's weight by one step, as stroke.weightUp raises it, down to a quarter unit (a thinner weight is kept) → {objects}",
            has_doc,
            |s, p| stroke_step(s, p, false)
        ),
        cmd!(
            "stroke.setAdvanced",
            "Stroke Options",
            [],
            None,
            "{arrowScale?: [start %|null, end %|null] (1..1000, outside: an error; null: each stroke keeps its own scale at that end), swapArrows?: bool, flipProfile?: \"along\"|\"across\", brush?: name|null, item?: stroke item index|null, aligned?: bool (as stroke.set), ids?|id?, defaultsOnly?: bool (as stroke.set; refused with brush), target?: \"object\"|\"contents\"} Stroke panel extras (selected type paths without ids or id edit their own stroke rows, as stroke.set; with nothing selected, all but brush set up the next object drawn, and so while the Live Paint Bucket is the active tool, or with `defaultsOnly: true`, and no ids, id, item or brush are given, saved steps counting a null ids or id as none; without item, a group's, layer's or blend's own stroke takes them when it has one and `target` is not \"contents\", as stroke.set, except with brush, which goes to the objects in it; a Live Paint group's edges take them and its faces are left alone)",
            has_doc,
            stroke_advanced
        ),
        cmd!(
            "stroke.widthProfile.add",
            "Add to Profiles",
            [],
            None,
            "{name?} save the selected stroke's variable width to the Profile list (kept with the preferences) under `name` (default \"Width Profile N\"; unique, not a built-in's) → {name}",
            can_add_profile,
            profile_add
        ),
        cmd!(
            "stroke.widthProfile.delete",
            "Delete Profile",
            [],
            None,
            "{name?} remove a saved profile from the Profile list (default: the selected stroke's); built-in profiles can't be deleted, and strokes keep their widths → {deleted}",
            has_saved_profiles,
            profile_delete
        ),
        cmd!(
            "stroke.widthProfile.rename",
            "Rename Profile",
            [],
            None,
            "{name: a saved profile's name, to: its new name (trimmed; unique, not a built-in's, and not its current name; a change of case alone is allowed)} rename a saved profile in its place in the Profile list (kept with the preferences, no undo step); built-in profiles can't be renamed, and strokes keep their widths → {name}",
            has_saved_profiles,
            profile_rename
        ),
        cmd!(
            "stroke.widthProfile.reset",
            "Reset Profiles",
            [],
            None,
            "{} remove every saved profile, leaving the built-ins in their first order → {removed: count}",
            can_reset_profiles,
            profile_reset
        ),
        cmd!(
            "stroke.widthProfile.move",
            "Move Width Profile",
            [],
            None,
            "{name: a profile's id or label (stroke.widthProfile.list; not Uniform, which stays first), to: its new place among the profiles after Uniform (0 = right after Uniform)} reorder the Profile list (kept with the preferences) → {order: the ids after Uniform}",
            always,
            profile_move
        ),
        cmd!(
            query "stroke.widthProfile.list",
            "Width Profiles",
            [],
            None,
            "{} → {profiles: [{id (stroke.set `profile`), label, builtIn, points: [[t, left, right]…]}], current: the selected stroke's profile id or name (nothing selected: the next object drawn's), \"custom\" when it isn't listed, null without a stroke}",
            always,
            profile_list
        ),
    ]
}

/// The stroke attributes object and character strokes share, parsed from `stroke.set` params
/// (also the `strokeOptions` of `text.setRangeStyle`).
#[derive(Clone, Debug, Default)]
pub(crate) struct StrokeChange {
    pub(crate) weight: Option<f64>,
    cap: Option<LineCap>,
    join: Option<LineJoin>,
    miter_limit: Option<f64>,
    /// `Some(None)`: solid.
    dash: Option<Option<Vec<f64>>>,
    dash_offset: Option<f64>,
    align_dashes: Option<bool>,
    /// Align Stroke: centred, inside or outside the shape (or the glyphs, on type).
    align: Option<StrokeAlign>,
}

/// The value param `key` names in `table` (see [`crate::inspect::CAPS`]); `None` when absent, an error
/// when it is not a string or names nothing there.
fn named<T: Copy>(table: &[(T, &str)], p: &Value, key: &str, cmd: &str) -> Result<Option<T>> {
    let Some(s) = text_param(p, key, cmd)? else { return Ok(None) };
    let s = if key == "cap" && s == "projecting" { "square" } else { s };
    match table.iter().find(|(_, n)| *n == s) {
        Some((v, _)) => Ok(Some(*v)),
        None => Err(bad(cmd, format!("{key} must be {}, got {s}", table.iter().map(|(_, n)| *n).collect::<Vec<_>>().join("|")))),
    }
}

/// The stroke weights a command takes, in points.
pub(crate) const STROKE_WEIGHTS: (f64, f64) = (0.0, 1000.0);

/// The arrowhead scales a command takes, in percent.
const ARROW_SCALES: (f64, f64) = (1.0, 1000.0);

impl StrokeChange {
    /// Reads the stroke parameters. A wrong type is an error. A live call rejects an out-of-range
    /// weight or miter limit. A saved step uses the nearest limit.
    pub(crate) fn parse(p: &Value, cmd: &str) -> Result<Self> {
        check_numbers(p, &["weight", "miterLimit", "dashOffset"], cmd)?;
        check_switches(p, &["alignDashes"], cmd)?;
        let dash = match p.get("dash") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(Value::Array(a)) => {
                // Do not silently omit malformed segments and change the user's dash pattern.
                let values: Vec<f64> =
                    a.iter().map(|v| v.as_f64().ok_or_else(|| bad(cmd, format!("dash lengths must be numbers, got {v}")))).collect::<Result<_>>()?;
                Some(Some(values).filter(|d| !d.is_empty()))
            }
            Some(v) => return Err(bad(cmd, format!("dash must be a list of lengths or null, got {v}"))),
        };
        Ok(Self {
            weight: param_in(p, "weight", STROKE_WEIGHTS, cmd)?,
            cap: named(&CAPS, p, "cap", cmd)?,
            join: named(&JOINS, p, "join", cmd)?,
            miter_limit: param_in(p, "miterLimit", super::pathops::MITER_LIMITS, cmd)?,
            dash,
            dash_offset: p.get("dashOffset").and_then(Value::as_f64),
            align_dashes: p.get("alignDashes").and_then(Value::as_bool),
            align: named(&ALIGNS, p, "align", cmd)?,
        })
    }

    /// A change of the weight, cap and join, those given.
    pub(crate) fn weight_cap_join(weight: Option<f64>, cap: Option<LineCap>, join: Option<LineJoin>) -> Self {
        Self { weight, cap, join, ..Default::default() }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.weight.is_none()
            && self.cap.is_none()
            && self.join.is_none()
            && self.miter_limit.is_none()
            && self.dash.is_none()
            && self.dash_offset.is_none()
            && self.align_dashes.is_none()
            && self.align.is_none()
    }

    pub(crate) fn apply(&self, st: &mut StrokeLayer) {
        if let Some(w) = self.weight {
            st.width = w;
        }
        if let Some(a) = self.align {
            st.align = a;
        }
        if let Some(c) = self.cap {
            st.cap = c;
        }
        if let Some(j) = self.join {
            st.join = j;
        }
        if let Some(m) = self.miter_limit {
            st.miter_limit = m;
        }
        if let Some(pattern) = &self.dash {
            // A new pattern keeps the offset and alignment of the one it replaces.
            st.dash = pattern.clone().map(|pattern| Dash { pattern, ..st.dash.take().unwrap_or_default() });
        }
        if let Some(d) = st.dash.as_mut() {
            if let Some(o) = self.dash_offset {
                d.offset = o;
            }
            if let Some(a) = self.align_dashes {
                d.align_corners = a;
            }
        }
    }

    /// [`Self::apply`] to a character stroke.
    pub(crate) fn apply_char(&self, style: &mut CharStyle) {
        let mut st = style.stroke_layer();
        self.apply(&mut st);
        style.set_stroke_layer(&st);
    }

    /// The scale [`Self::apply_char_scaled`] takes for `t` ([`char_stroke_scale`]). An error when a
    /// length is too large in the type's own units ([`Self::check_char_lengths`]).
    pub(crate) fn char_scale(&self, t: &TextObject, cmd: &str) -> Result<f64> {
        let k = char_stroke_scale(t);
        self.check_char_lengths(k, || char_length_limit(t), cmd)?;
        Ok(k)
    }

    /// An error when type drawn at scale `k` would store a weight or dash length over `limit` that is
    /// larger than the one given, or a dash offset that is no number: layout and bounds can't hold them.
    /// `limit` reads every run, so it is asked once, and only for a length over [`crate::MAX_COORD`].
    fn check_char_lengths(&self, k: f64, limit: impl FnOnce() -> f64, cmd: &str) -> Result<()> {
        let limit = std::cell::LazyCell::new(limit);
        let too_large = |v: &f64| {
            let local = (v / k).abs();
            !local.is_finite() || (local > crate::MAX_COORD.max(v.abs()) && local > *limit)
        };
        let dash = self.dash.iter().flatten().flatten();
        if self.weight.iter().chain(dash).any(too_large) || self.dash_offset.is_some_and(|v| !(v / k).is_finite()) {
            return Err(bad(cmd, "a stroke weight or dash length cannot be represented with this text transform"));
        }
        Ok(())
    }

    /// [`Self::apply_char`] to type drawn at mean scale `k` ([`Self::char_scale`]): the weight and
    /// dash lengths are document-space, the character stroke is drawn in text space. A weight or
    /// dash length equal to the one drawn, within its rounding, leaves the stored one as it is.
    pub(crate) fn apply_char_scaled(&self, style: &mut CharStyle, k: f64) {
        let stored = style.stroke_layer();
        let mut drawn = stored.clone();
        scale_layer(&mut drawn, k);
        let mut st = drawn.clone();
        self.apply(&mut st);
        // `text.getRange {effective: true}` rounds a length by up to 1e-9 of it. The limit in points
        // keeps an edit of a very large dash offset, which moves the dashes by its remainder. The
        // lengths are equal when both are infinite.
        let local = |v: f64, drawn: f64, stored: f64| {
            if v == drawn || (v - drawn).abs() <= (drawn.abs() * 2e-9).min(1e-6) { stored } else { v / k }
        };
        st.width = local(st.width, drawn.width, stored.width);
        if let Some(dash) = &mut st.dash {
            let (drawn, stored) = (drawn.dash.unwrap_or_default(), stored.dash.unwrap_or_default());
            let mut own = drawn.pattern.iter().zip(&stored.pattern);
            for v in &mut dash.pattern {
                *v = own.next().map_or(*v / k, |(drawn, stored)| local(*v, *drawn, *stored));
            }
            dash.offset = local(dash.offset, drawn.offset, stored.offset);
        }
        style.set_stroke_layer(&st);
    }
}

/// The largest weight or dash length the characters of `t` take in text space: [`crate::MAX_COORD`],
/// or the largest one they already have, with room for its rounding. A negative length, which a file
/// can hold, counts by its magnitude, as [`StrokeChange::check_char_lengths`] compares it.
fn char_length_limit(t: &TextObject) -> f64 {
    let lengths = t.runs.iter().flat_map(|r| r.style.stroke_dash.iter().flat_map(|d| d.pattern.iter().copied()).chain([r.style.stroke_width]));
    lengths.map(f64::abs).fold(crate::MAX_COORD, f64::max) * (1.0 + 1e-8)
}

/// Does a Stroke panel edit find nothing selected (and no `ids`)? It then sets up new art.
fn no_targets(ids: &[vectorcraft_doc::NodeId], p: &Value) -> bool {
    ids.is_empty() && p.get("ids").is_none() && p.get("id").is_none()
}

/// Is `n` a group, layer or blend whose own stroke row the Stroke panel edits when it is selected
/// (#6739)? A Live Paint group's stroke is its edges' strokes, also when it has a stroke row of its own.
fn has_own_stroke(n: &Node) -> bool {
    stands_for_contents(n) && n.appearance.stroke().is_some() && !is_live_paint(n)
}

/// The objects whose top strokes `stroke.set` edits for a selected `n` (a selected member of a
/// compound gives its [`appearance_owner`] here), which the Stroke panel shows: `n` when it
/// [`has_own_stroke`], else the objects the Stroke proxy shows ([`painted`]).
fn edited_by_stroke_set<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
    if has_own_stroke(n) {
        out.push(n);
    } else {
        painted(n, true, true, out);
    }
}

/// The objects a Stroke panel command edits (`item`: its target among their rows), and whether it
/// left out an object inside a Live Paint group ([`ItemTarget::targets_and_skipped`]). On the top
/// stroke these are [`own_stroke_or_leaves`], or the painted leaves with `target: "contents"`. Each
/// object is listed once, so a step or a swap changes an object given twice once.
fn stroke_targets(s: &Session, p: &Value, item: ItemTarget) -> Result<(Vec<vectorcraft_doc::NodeId>, bool)> {
    if item != ItemTarget::Top || targets_contents(p)? {
        return item.targets_and_skipped(s, p, false);
    }
    let skipped = !live_paint_parts_skipped(&s.doc()?.doc, &super::targets(s, p)?, false).is_empty();
    let mut ids = own_stroke_or_leaves(s, p)?;
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(*id));
    Ok((ids, skipped))
}

/// The objects the Stroke panel's commands edit with no `item`: a selected group, layer or blend with a
/// stroke row of its own edits that row ([`has_own_stroke`]); the other targets reach their painted leaves (a
/// Live Paint group's edges, not its faces).
fn own_stroke_or_leaves(s: &Session, p: &Value) -> Result<Vec<vectorcraft_doc::NodeId>> {
    let picked = super::targets(s, p)?;
    let d = &s.doc()?.doc;
    // A group in a compound shape takes its options on the compound shape, which draws it.
    let own = |id: &vectorcraft_doc::NodeId| d.node(*id).is_some_and(|n| has_own_stroke(n) && appearance_owner(d, n).id == n.id);
    let (mut out, rest): (Vec<_>, Vec<_>) = picked.into_iter().partition(own);
    let faces = live_paint_parts_skipped(d, &rest, false);
    // A leaf already listed is skipped; a set keeps this linear in the number of leaves.
    let mut seen: std::collections::HashSet<vectorcraft_doc::NodeId> = out.iter().copied().collect();
    for id in super::leaf_targets(s, &rest)? {
        if !faces.contains(&id) && seen.insert(id) {
            out.push(id);
        }
    }
    Ok(out)
}

fn stroke_set(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "stroke.set";
    let change = StrokeChange::parse(p, C)?;
    // The stroke the Live Paint Bucket paints with changes; the selection keeps its own, and its
    // active Appearance row is not a target.
    let bucket_p = super::paint::tool_color_params(s, p, C, true)?;
    let bucket = bucket_p.is_some();
    let p = bucket_p.as_ref().unwrap_or(p);
    // Selected type paths take the stroke options on their own stroke, not their characters.
    let type_paths = if bucket { vec![] } else { super::typepath::targets(s, p)? };
    let item = item_target(s, p, C)?.of_kind(s, false);
    // A Live Paint group without edges was still selected or given: the options do not go to new art.
    let (mut ids, live_paint) = if bucket || !type_paths.is_empty() { (vec![], false) } else { stroke_targets(s, p, item)? };
    let new_art = bucket || (no_targets(&ids, p) && !live_paint && type_paths.is_empty());
    let given = !ids.is_empty() || live_paint;
    // The art of a graph design in a series keeps the design's stroke.
    ids = super::appearance::drop_design_art_rows(s, ids, item, false, C)?;
    // With only design art, or only Live Paint groups without edges, the weight for new art stays as it is too.
    let only_design_art = given && ids.is_empty();
    if item == ItemTarget::Top {
        // Images and symbol instances take no stroke from the panel.
        let d = &s.doc()?.doc;
        ids.retain(|id| !matches!(d.node(*id).map(|n| &n.kind), Some(NodeKind::Image(_) | NodeKind::SymbolInstance { .. })));
    }
    let arrow = |k: &str| -> Result<Option<Option<Arrowhead>>> {
        match p.get(k) {
            None => Ok(None),
            Some(Value::Null) => Ok(Some(None)),
            Some(Value::String(n)) if n == "none" => Ok(Some(None)),
            // A custom head by name, from the arrowheads file (stroke.arrowheads.list).
            Some(Value::Object(o)) if o.len() == 1 && o.contains_key("custom") => {
                let Some(Value::String(name)) = o.get("custom") else { return Err(bad(C, format!("{k}: custom must be a name"))) };
                let head = s.arrowheads.get(name).ok_or_else(|| bad(C, format!("no custom arrowhead {name} (see stroke.arrowheads.list)")))?;
                Ok(Some(Some(Arrowhead::Custom(head))))
            }
            // A custom head with its art: an outline the head would drop is refused, not drawn empty.
            Some(Value::Object(o)) if o.contains_key("Custom") => {
                let raw = o.get("Custom").and_then(|c| c.get("path")).cloned().unwrap_or(Value::Null);
                let path: PathData = serde_json::from_value(raw).map_err(|e| bad(C, format!("{k}: bad custom arrowhead path: {e}")))?;
                // The region the outline fills (non-zero rule), down to slivers a millionth of a
                // head unit thin. Measured only once `fits` has bounded the anchors.
                let fills = |p: &PathData| {
                    let area = craft_pathops::unite_all_with(&[(p, craft_geom::FillRule::NonZero)], 1e-6);
                    area.subpaths.iter().map(|sp| sp.area().abs()).sum::<f64>() > 1e-12
                };
                if !CustomArrowhead::fits(&path) || !fills(&path) {
                    let (most, far) = (CustomArrowhead::MAX_ANCHORS, CustomArrowhead::MAX_UNITS);
                    return Err(bad(
                        C,
                        format!(
                            "{k}: a custom arrowhead's path needs an area to fill and at most {most} anchors and {most} subpaths, each anchor within {far} head units of its tip"
                        ),
                    ));
                }
                let head = p.get(k).cloned().unwrap_or(Value::Null);
                serde_json::from_value::<Arrowhead>(head).map(|a| Some(Some(a))).map_err(|e| bad(C, format!("{k}: bad custom arrowhead: {e}")))
            }
            Some(v) => serde_json::from_value::<Arrowhead>(v.clone()).map(|a| Some(Some(a))).map_err(|_| bad(C, format!("unknown arrowhead {v}"))),
        }
    };
    let (sa, ea) = (arrow("startArrow")?, arrow("endArrow")?);
    let arrow_align = match text_param(p, "arrowAlign", C)? {
        None => None,
        Some("extend") => Some(ArrowAlign::Extend),
        Some("tip") => Some(ArrowAlign::Tip),
        Some(o) => return Err(bad(C, format!("arrowAlign must be extend|tip, got {o}"))),
    };
    let profile = match text_param(p, "profile", C)? {
        None => None,
        Some(id) => Some(s.resolve_profile(id).ok_or_else(|| bad(C, format!("unknown profile {id} (see stroke.widthProfile.list)")))?),
    };
    let set = |st: &mut StrokeLayer| {
        change.apply(st);
        if let Some(a) = &sa {
            st.start_arrow = a.clone();
        }
        if let Some(a) = &ea {
            st.end_arrow = a.clone();
        }
        if let Some(a) = arrow_align {
            st.arrow_align = a;
        }
        if let Some(pr) = &profile {
            st.set_width_profile(pr.clone());
        }
    };
    if !type_paths.is_empty() {
        // As on a path without a stroke: options alone make none, a weight, an arrowhead or a
        // profile gives it a black one (#6739).
        let visible = change.weight.is_some() || sa.is_some() || ea.is_some() || profile.is_some();
        let rows = super::typepath::row_items(s, p, &type_paths, false, C)?;
        super::typepath::edit(s, &type_paths, "Stroke", |ap, id, _| {
            let Some(&index) = rows.get(&id) else { return Ok(()) };
            if ap.stroke().is_none() {
                ap.set_stroke(if visible { Paint::solid(Color::BLACK) } else { Paint::None });
            }
            if let Some(st) = ap.stroke_at_mut(index) {
                set(st);
            }
            Ok(())
        })?;
        if let Some(w) = change.weight {
            s.choose_new_art_weight(w);
        }
        return Ok(json!({"objects": rows.len()}));
    }
    let of = super::appearance::reference_of(s, p, &ids, item, C)?;
    // The objects counted: with a design's art, those with a row equal to the art's. A graph line keeps the weight
    // given to it, also when it already showed it.
    let writes = super::graph::RowWrites { weight: change.weight.is_some(), ..super::graph::RowWrites::NONE };
    let mut masks = vectorcraft_doc::TransformedMasks::default();
    let ids = super::appearance::edit_items_writing(s, &ids, item, of, C, "Stroke", false, writes, |n, index| {
        if index.is_none()
            && let NodeKind::Text(t) = &mut n.kind
        {
            // Character strokes are drawn in text space, scaled by the type's transform.
            let k = change.char_scale(t, C)?;
            t.runs.iter_mut().for_each(|r| change.apply_char_scaled(&mut r.style, k));
            return Ok(());
        }
        if index.is_none() && n.appearance.stroke().is_none() {
            // Options alone (cap, join, miter limit, dashes, alignment) don't make a stroke
            // visible: the row made for them has no paint. A weight, an arrowhead or a profile
            // still gives the object the black stroke the panel draws (#6739).
            let visible = change.weight.is_some() || sa.is_some() || ea.is_some() || profile.is_some();
            n.appearance.set_stroke(if visible { Paint::solid(Color::BLACK) } else { Paint::None });
        }
        if let Some(st) = n.appearance.stroke_at_mut(index) {
            set(st);
        }
        super::object::snap_if_aligned_with(n, &mut masks);
        Ok(())
    })?;
    // Commit the new-art template only after the complete request is validated
    // and the selected artwork edit has succeeded.
    if let Some(w) = change.weight
        && !only_design_art
    {
        s.choose_new_art_weight(w);
    }
    if new_art {
        s.edit_new_art_stroke(set);
    }
    Ok(json!({"objects": ids.iter().collect::<std::collections::BTreeSet<_>>().len()}))
}

/// `w` (pt) one step up or down in `unit` (Units › Stroke): a quarter unit up to one unit,
/// whole units above it, from 0.25 unit to 1000 pt. A weight between steps goes to the next step
/// in that direction (0.6 pt up is 0.75 pt); a weight below a quarter unit doesn't go down.
pub(crate) fn step_weight(w: f64, unit: Unit, up: bool) -> f64 {
    const EPS: f64 = 1e-9;
    let k = Some(unit.to_pt(1.0)).filter(|k| k.is_finite() && *k > 0.0).unwrap_or(1.0);
    let w = if w.is_finite() { w.max(0.0) } else { 0.0 };
    let v = w / k;
    let next = if up {
        if v < 1.0 - EPS { ((v * 4.0 + EPS).floor() + 1.0) / 4.0 } else { (v + EPS).floor() + 1.0 }
    } else if v <= 1.0 + EPS {
        (((v * 4.0 - EPS).ceil() - 1.0) / 4.0).max(0.25)
    } else {
        (v - EPS).ceil() - 1.0
    };
    let r = (next * k).min(1000.0);
    // Never a step the wrong way: past 1000 pt up stays, below a quarter unit down stays.
    if up { r.max(w) } else { r.min(w) }
}

/// The weight the painted strokes of one `stroke.weightUp` or `stroke.weightDown` have after the step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum SteppedWeight {
    /// No painted stroke was stepped.
    #[default]
    None,
    /// Every one has this weight, in points.
    Same(f64),
    /// They differ.
    Mixed,
}

impl SteppedWeight {
    /// Counts a stroke painted with `paint` that is `w` pt wide after the step. One without paint does not count.
    fn add(&mut self, paint: &Paint, w: f64) {
        if paint.is_none() {
            return;
        }
        *self = match *self {
            Self::None => Self::Same(w),
            Self::Same(v) if (v - w).abs() < 1e-9 => Self::Same(v),
            Self::Same(_) | Self::Mixed => Self::Mixed,
        };
    }

    /// Gives the next object drawn the weight the strokes share, as `stroke.set` gives it the weight it sets.
    /// Without a shared weight it keeps its own. The undo step made since the one numbered `last`, or the one the
    /// interaction in progress ends as, keeps both weights, so undo and redo turn this back too; a step of an open undo
    /// group does not. A preview leaves new art as it is until it is committed, so canceling it leaves no trace. In the
    /// preview of a batch new art takes the weight at once, for the steps after it, and a cancel puts it back.
    fn give_new_art(self, s: &mut Session, last: Option<u64>) {
        let Self::Same(w) = self else { return };
        let before = s.paint.stroke_width;
        let previewing = s.previewing && s.batch_stash.is_none();
        if !previewing {
            s.paint.stroke_width = w;
        }
        let Some(st) = s.active_mut() else { return };
        if let Some(it) = &mut st.interaction {
            match &mut it.new_art_weight {
                // A preview's steps so far left `before` as it is, unless another step of it chose a weight between.
                Some((start, end)) if !previewing || *start == before => *end = w,
                slot => *slot = Some((before, w)),
            }
        } else if st.undo_group.is_none()
            && let Some(step) = st.history.undo.last_mut().filter(|e| Some(e.serial()) != last)
        {
            step.new_art_weight = Some((before, w));
        }
    }
}

/// Steps the weight of the next object drawn.
fn step_new_art(s: &mut Session, unit: Unit, up: bool) -> Value {
    let w = step_weight(s.paint.stroke_width, unit, up);
    s.choose_new_art_weight(w);
    s.edit_new_art_stroke(|st| st.width = w);
    json!({"objects": 0})
}

/// `stroke.weightUp` / `stroke.weightDown`: validate targeting, then step each target stroke from its own weight.
fn stroke_step(s: &mut Session, p: &Value, up: bool) -> Result<Value> {
    let c = if up { "stroke.weightUp" } else { "stroke.weightDown" };
    let unit = s.stroke_unit();
    // With `orNewArt`, strokes without paint keep their weight, and new art's steps when no other stroke does.
    let or_new_art = switch_or(p, "orNewArt", false, c)?;
    let last = s.active().and_then(|st| st.history.undo.last()).map(crate::HistoryEntry::serial);
    // The weight the Live Paint Bucket paints with changes; the selection keeps its own, and its
    // active Appearance row is not a target.
    let bucket_p = super::paint::tool_color_params(s, p, c, true)?;
    let bucket = bucket_p.is_some();
    let p = bucket_p.as_ref().unwrap_or(p);
    let type_paths = if bucket { vec![] } else { super::typepath::targets(s, p)? };
    let item = item_target(s, p, c)?.of_kind(s, false);
    if !type_paths.is_empty() {
        let index = super::typepath::item(s, p, &type_paths, false, c)?;
        let label = if up { "Stroke Weight Up" } else { "Stroke Weight Down" };
        let mut objects = 0;
        let mut stepped = SteppedWeight::default();
        super::typepath::edit(s, &type_paths, label, |ap, _, _| {
            if let Some(st) = ap.stroke_at_mut(index).filter(|st| !(or_new_art && st.paint.is_none())) {
                objects += 1;
                st.width = step_weight(st.width, unit, up);
                stepped.add(&st.paint, st.width);
            }
            Ok(())
        })?;
        if or_new_art && stepped == SteppedWeight::None {
            s.note_defaults_only();
            return Ok(step_new_art(s, unit, up));
        }
        stepped.give_new_art(s, last);
        return Ok(json!({"objects": objects}));
    }
    let (ids, skipped) = if bucket { (vec![], false) } else { stroke_targets(s, p, item)? };
    if bucket || (no_targets(&ids, p) && !skipped) {
        return Ok(step_new_art(s, unit, up));
    }
    let ids = super::appearance::drop_design_art_rows(s, ids, item, false, c)?;
    let label = if up { "Stroke Weight Up" } else { "Stroke Weight Down" };
    let mut stepped = SteppedWeight::default();
    let mut masks = vectorcraft_doc::TransformedMasks::default();
    edit_items(s, &ids, item, None, c, label, false, |n, index| {
        if index.is_none()
            && let NodeKind::Text(t) = &mut n.kind
        {
            // Character strokes are drawn in text space, scaled by the type's transform.
            let (k, limit) = (char_stroke_scale(t), char_length_limit(t));
            for r in t.runs.iter_mut().filter(|r| !matches!(r.style.stroke, Paint::None)) {
                let w = step_weight(r.style.stroke_width * k, unit, up);
                let change = StrokeChange { weight: Some(w), ..StrokeChange::default() };
                change.check_char_lengths(k, || limit, c)?;
                change.apply_char_scaled(&mut r.style, k);
                stepped.add(&r.style.stroke, w);
            }
            return Ok(());
        }
        if or_new_art && n.appearance.stroke_at(index).is_none_or(|st| st.paint.is_none()) {
            return Ok(());
        }
        if let Some(st) = n.appearance.stroke_at_mut(index) {
            st.width = step_weight(st.width, unit, up);
        }
        super::object::snap_if_aligned_with(n, &mut masks);
        // Read after the snap, which rounds the weight of an object aligned to the pixel grid.
        if let Some(st) = n.appearance.stroke_at_mut(index) {
            stepped.add(&st.paint, st.width);
        }
        Ok(())
    })?;
    if or_new_art && stepped == SteppedWeight::None {
        s.note_defaults_only();
        return Ok(step_new_art(s, unit, up));
    }
    stepped.give_new_art(s, last);
    Ok(json!({"objects": ids.iter().collect::<std::collections::BTreeSet<_>>().len()}))
}

impl Session {
    /// Units > Stroke (Preferences): the unit stroke weights and dash lengths show in.
    pub fn stroke_unit(&self) -> Unit {
        self.unit(crate::units::Measure::Stroke)
    }

    /// The stroke the Stroke panel, the Control bar and the Properties panel show, the one
    /// `stroke.set` edits: the Appearance panel's active item when it is a stroke, else
    /// the first selected object's (a group's own, or without one its first painted object's; for a
    /// path of a compound path or compound shape, the compound's; a Live Paint group's first
    /// edge's, or the next selected object's when a Live Paint group has no edge) top stroke, type's
    /// first run's character stroke; with an object of a dynamic symbol instance selected
    /// ([`DocState::selected_symbol_part`]), that object's as the instance draws it; with nothing
    /// selected, the next object drawn's ([`Session::new_art_stroke`]), and so while the Live Paint
    /// Bucket is the active tool (the stroke it paints with). None without a document or the
    /// selection's stroke. Selected type paths show their active stroke row when it applies to every target, else their top stroke.
    /// The art of graph designs drawn in graph series, which `stroke.set` leaves out, gives its stroke only when
    /// nothing else is selected.
    pub fn shown_stroke(&self) -> Option<StrokeLayer> {
        let st = self.active()?;
        if self.tool_paints(true) {
            return Some(self.new_art_stroke());
        }
        if let Some(part) = st.selected_symbol_part() {
            return node_stroke(&part);
        }
        if st.selection.is_type_paths() {
            let n = super::typepath::shape_of(st.doc.node(*st.selection.objects.first()?)?)?;
            let item = super::typepath::item(self, &json!({}), &st.selection.objects, false, "stroke.set").ok()?;
            return n.appearance.stroke_at(item).cloned();
        }
        let Some(first) = st.selection.objects.first() else { return Some(self.new_art_stroke()) };
        let first = st.doc.node(*first)?;
        let is_design_art = |n: &Node| super::graph::is_design_art(&st.doc, n.id);
        // An active row belongs to the subject that draws the selected object.
        if let Some(index) = self.edited_appearance_item() {
            let owner = self.first_appearance_subject().unwrap_or(first);
            if let Some(i) = owner.appearance.item_of_kind(Some(index), false) {
                return owner.appearance.stroke_at(Some(i)).cloned();
            }
        }
        let mut design_art = None;
        // A Live Paint group without edges shows the next selected object's stroke; any other object
        // without a painted object shows none. A face or edge selected with its Live Paint group counts
        // with the group, wherever it is in the selection.
        let covered = st.selection_live_paint_covered(&st.selection.objects);
        for id in st.selection.objects.iter().filter(|id| !covered.contains(*id)) {
            let Some(n) = st.doc.node(*id).map(|n| appearance_owner(&st.doc, n)) else { continue };
            let mut nodes = vec![];
            edited_by_stroke_set(n, &mut nodes);
            if let Some(n) = nodes.iter().find(|n| !is_design_art(n)) {
                return node_stroke(n);
            }
            if nodes.is_empty() && !is_live_paint(n) && !is_design_art(n) {
                return None;
            }
            design_art = design_art.or(nodes.first().copied());
        }
        design_art.and_then(node_stroke)
    }

    /// Returns the whole-object stroke behind the Stroke proxy ([`Session::proxy_source`]).
    /// A group with a stroke of its own gives paints to its contents, unlike the Stroke panel's
    /// options ([`Session::shown_stroke`]). Where the proxy shows the paint for new art, this returns
    /// that stroke. Returns `None` without a document, for an object without a stroke, or
    /// when the selection has no object that takes a stroke, such as an empty group or a Live Paint
    /// group without edges.
    pub(crate) fn proxy_stroke(&self) -> Option<StrokeLayer> {
        match self.proxy_source(true) {
            Some((n, Some(item))) => n.appearance.stroke_at(Some(item)).cloned(),
            Some((n, None)) => match &n.kind {
                NodeKind::Text(t) => Some(proxy_text_strokes(t).next().unwrap_or_else(|| CharStyle::default().stroke_layer())),
                _ => node_stroke(&n),
            },
            None if self.active()?.selection.objects.is_empty() || self.tool_paints(true) => Some(self.new_art_stroke()),
            None => None,
        }
    }

    /// Returns how the gradient of the stroke behind the Stroke proxy lies on it, as set by
    /// `paint.editGradient {strokeMode}`. Returns `None` without a document, for an object without a stroke, or
    /// when the selection has no object that takes a stroke, such as an empty group or a Live Paint
    /// group without edges. Also returns `None` with characters selected by the Type tool: their strokes
    /// have no mode.
    pub fn proxy_stroke_mode(&self) -> Option<StrokeGradientMode> {
        if self.proxy_text_selection().is_some() && !self.tool_paints(true) {
            return None;
        }
        self.proxy_stroke().map(|st| st.gradient_mode)
    }

    /// Do all the strokes that `stroke.set` edits without `ids` or `item` draw with a brush
    /// ([`vectorcraft_brush::keeps_brush_size`])? If they do, a width profile changes none of
    /// them, and the result is `Some`, holding whether any of them has a width profile. The result
    /// is `None` when a profile changes at least one of them.
    ///
    /// The strokes are the ones `stroke.set` edits:
    /// - the Appearance panel's active stroke row in each target that has an equal row
    ///   ([`ItemTarget::per_target`]), and the top stroke in the others;
    /// - else a selected group's own stroke;
    /// - else the top strokes of the objects it paints ([`own_stroke_or_leaves`]).
    ///
    /// The art of graph designs is left out, and so are images and symbol instances without an
    /// active row. The result is also `None` with nothing selected, with an object inside a symbol
    /// instance selected, with type among the targets while no Appearance row is active for it,
    /// and with a target that has no stroke row, since `stroke.set` gives such a target a plain
    /// stroke. Selected type paths read their active stroke row when every target has it, else their top strokes.
    pub fn brushed_strokes_profiled(&self) -> Option<bool> {
        let st = self.active()?;
        let strokes: Vec<Cow<'_, StrokeLayer>> =
            self.edited_strokes(false)?.into_iter().map(|s| s.filter(|s| s.brush.is_some())).collect::<Option<_>>()?;
        if strokes.is_empty() {
            return None;
        }
        // The library is read only when every stroke names a brush.
        let lib = vectorcraft_brush::library(&st.doc);
        strokes.iter().all(|s| vectorcraft_brush::keeps_brush_size(&lib, s)).then(|| strokes.iter().any(|s| s.profile.is_some()))
    }

    /// Does any of the strokes that `stroke.set` edits without `ids` or `item` have a width
    /// profile? The strokes are the ones [`Session::brushed_strokes_profiled`] reads, with or without
    /// a brush. Type without an active Appearance row is left out, since `stroke.set` gives its
    /// characters no profile. False with nothing selected, with an object inside a symbol instance
    /// selected, and with a target that has no stroke row, which a profile from `stroke.set` would
    /// give a plain stroke. Selected type paths prefer the active Appearance stroke row when it
    /// applies to every selected type path, falling back to each path's topmost stroke otherwise.
    pub fn edited_strokes_profiled(&self) -> bool {
        self.edited_strokes(true)
            .and_then(|strokes| strokes.into_iter().collect::<Option<Vec<_>>>())
            .is_some_and(|strokes| strokes.iter().any(|s| s.profile.is_some()))
    }

    /// Does any of the strokes that `stroke.setAdvanced {flipProfile}` edits without `ids` or `item` have a width profile
    /// that it can draw with? The width points of Uniform do not count, and neither does a profile on a stroke with a brush
    /// that takes none ([`vectorcraft_brush::keeps_brush_size`]). The art of graph designs is left out, as the command
    /// leaves it out.
    ///
    /// `None` when the command edits no stroke in the document: without a document, while the Live Paint Bucket is active
    /// or no object is selected (the command then edits the next object's stroke), and with an object inside a symbol
    /// instance selected. An empty layer targeted in the Layers panel counts only with an active stroke row.
    pub fn can_flip_profile(&self) -> Option<bool> {
        const C: &str = "stroke.setAdvanced";
        let st = self.active().filter(|st| st.selected_symbol_part().is_none() && !self.tool_paints(true))?;
        let strokes: Vec<Cow<'_, StrokeLayer>> = if st.selection.is_type_paths() {
            self.edited_strokes(true).into_iter().flatten().flatten().collect()
        } else {
            let p = json!({});
            let targets = item_target(self, &p, C).and_then(|item| {
                let item = item.of_kind(self, false);
                Ok((item, stroke_targets(self, &p, item)?))
            });
            // The command refuses the edit.
            let Ok((item, (ids, skipped))) = targets else { return Some(false) };
            if no_targets(&ids, &p) && !skipped {
                return None;
            }
            let rows = self.stroke_rows(ids, item, C).into_iter().flatten();
            rows.filter_map(|(n, row)| n.appearance.stroke_at(row)).map(Cow::Borrowed).collect()
        };
        // The library is read once, and only for a stroke that has both a profile and a brush.
        let lib = std::cell::LazyCell::new(|| vectorcraft_brush::library(&st.doc));
        Some(strokes.iter().any(|s| varied_profile(s).is_some() && (s.brush.is_none() || !vectorcraft_brush::keeps_brush_size(&lib, s))))
    }

    /// Returns which values the strokes that `stroke.set` edits do not share and whether they can align.
    /// An active stroke row follows the same targeting as the edit. It returns the default without a document.
    pub fn stroke_mixed(&self) -> StrokeMixed {
        let Some(st) = self.active() else { return StrokeMixed::default() };
        if st.selection.is_type_paths() {
            let item = super::typepath::item(self, &json!({}), &st.selection.objects, false, "stroke.set").ok().flatten();
            return st.stroke_mixed_at(item);
        }
        let mixed = st.stroke_mixed();
        let Ok(item) = item_target(self, &json!({}), "stroke.set") else { return mixed };
        if item.of_kind(self, false) == ItemTarget::Top {
            return mixed;
        }
        let Some(targets) = self.edited_stroke_targets() else { return mixed };
        // An open compound member in a direct selection still rules out inside/outside alignment.
        // Its visible stroke can come from the compound's active Appearance row.
        let mut can_align = st
            .selection
            .subjects()
            .iter()
            .filter_map(|id| st.doc.node(*id))
            .all(|node| super::appearance::selected_appearance_owner(st, node).id == node.id || encloses(node));
        let mut strokes = vec![];
        for (n, row) in targets {
            can_align &= matches!(n.kind, NodeKind::Text(_)) || encloses(n);
            if row.is_none()
                && let NodeKind::Text(t) = &n.kind
            {
                strokes.extend(text_strokes(t));
            } else {
                strokes.extend(n.appearance.stroke_at(row).cloned());
            }
        }
        compare_strokes(&strokes, can_align)
    }

    /// The strokes that `stroke.set` edits without `ids` or `item`, one for each target, `None` for
    /// a target without a stroke row (see [`Session::brushed_strokes_profiled`]). Type without an
    /// active Appearance row is skipped with `skip_type`, and makes the result `None` without it.
    /// Selected type paths use their active stroke row when every target has it, else their top strokes.
    fn edited_strokes(&self, skip_type: bool) -> Option<Vec<Option<Cow<'_, StrokeLayer>>>> {
        const C: &str = "stroke.set";
        let st = self.active()?;
        if st.selected_symbol_part().is_some() {
            return None;
        }
        if st.selection.is_type_paths() {
            let item = super::typepath::item(self, &json!({}), &st.selection.objects, false, C).ok()?;
            return st
                .selection
                .objects
                .iter()
                .map(|id| {
                    let n = super::typepath::shape_of(st.doc.node(*id)?)?;
                    Some(n.appearance.stroke_at(item).cloned().map(Cow::Owned))
                })
                .collect();
        }
        let mut strokes = vec![];
        for (n, row) in self.edited_stroke_targets()? {
            if row.is_none() && matches!(n.kind, NodeKind::Text(_)) {
                if skip_type {
                    continue;
                }
                return None;
            }
            strokes.push(n.appearance.stroke_at(row).map(Cow::Borrowed));
        }
        Some(strokes)
    }

    /// Returns each target node and the row that `stroke.set` edits without `ids` or `item`.
    fn edited_stroke_targets(&self) -> Option<Vec<(&Node, Option<usize>)>> {
        const C: &str = "stroke.set";
        let st = self.active()?;
        if st.selected_symbol_part().is_some() {
            return None;
        }
        let p = json!({});
        let item = item_target(self, &p, C).ok()?.of_kind(self, false);
        let mut ids = if item == ItemTarget::Top { own_stroke_or_leaves(self, &p).ok()? } else { item.targets(self, &p).ok()? };
        if item == ItemTarget::Top {
            ids.retain(|id| !matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Image(_) | NodeKind::SymbolInstance { .. })));
        }
        self.stroke_rows(ids, item, C)
    }

    /// Each of `ids` with the stroke row that `cmd` edits there for `item`, without the art of graph designs.
    fn stroke_rows(&self, ids: Vec<vectorcraft_doc::NodeId>, item: ItemTarget, cmd: &str) -> Option<Vec<(&Node, Option<usize>)>> {
        let doc = &self.active()?.doc;
        let ids = super::appearance::drop_design_art_rows(self, ids, item, false, cmd).ok()?;
        let mut targets = vec![];
        for (id, each) in ids.iter().zip(item.each_target(self, &ids)) {
            let n = doc.node(*id)?;
            let row = each?.resolve(&n.appearance, false, cmd).ok()?;
            targets.push((n, row));
        }
        Some(targets)
    }
}

impl DocState {
    /// Which Stroke panel values the selected objects' strokes (type: every run's) don't share,
    /// and whether Align Stroke applies to them (no open path among them). With an object of a
    /// dynamic symbol instance selected ([`DocState::selected_symbol_part`]), that object alone is
    /// read. Selected type paths read their own top strokes and path closure. The art of graph designs
    /// drawn in graph series counts only when nothing else is selected. One walk of the
    /// selection, so callers that ask every frame cache it by revision. Use [`Session::stroke_mixed`]
    /// to include the session's active type path stroke row.
    pub fn stroke_mixed(&self) -> StrokeMixed {
        self.stroke_mixed_at(None)
    }

    /// Compare selected strokes, using `item` for type path strokes and their top strokes when absent.
    fn stroke_mixed_at(&self, item: Option<usize>) -> StrokeMixed {
        self.stroke_mixed_at_scope(item, false)
    }

    /// Whether the weights of the strokes the Stroke proxy shows ([`painted`]) differ.
    pub(crate) fn proxy_weight_mixed(&self) -> bool {
        self.stroke_mixed_at_scope(None, true).weight
    }

    fn stroke_mixed_at_scope(&self, item: Option<usize>, proxy: bool) -> StrokeMixed {
        fn proxy_strokes<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
            painted(n, true, true, out);
        }
        let read = if proxy { proxy_strokes } else { edited_by_stroke_set };
        let part = self.selected_symbol_part();
        let (mut nodes, mut only_design_art) = (vec![], false);
        let type_paths = self.selection.is_type_paths();
        let item = if type_paths { item } else { None };
        let shapes: Vec<Node> =
            if type_paths { self.selection.objects.iter().filter_map(|id| super::typepath::shape_of(self.doc.node(*id)?)).collect() } else { vec![] };
        if type_paths {
            nodes.extend(shapes.iter());
        } else if let Some(part) = &part {
            read(part, &mut nodes);
        } else {
            let selected: Vec<&Node> = self.selection.objects.iter().filter_map(|id| self.doc.node(*id)).collect();
            // The faces and edges of the selected Live Paint groups: selected as well, they count with their group's.
            let covered = self.selection_live_paint_covered(&self.selection.objects);
            let mut seen = std::collections::HashSet::new();
            for n in selected.into_iter().filter(|n| !covered.contains(&n.id)) {
                let owner = appearance_owner(&self.doc, n);
                if seen.insert(owner.id) {
                    read(owner, &mut nodes);
                }
            }
            if !proxy {
                (nodes, only_design_art) = without_design_art(&self.doc, nodes);
            }
        }
        let mut strokes = vec![];
        let mut can_align = true;
        for n in &nodes {
            match &n.kind {
                NodeKind::Text(t) if proxy => strokes.extend(proxy_text_strokes(t)),
                NodeKind::Text(t) => {
                    // The characters' stroke aligns to the glyph outlines, which are closed.
                    strokes.extend(text_strokes(t));
                }
                _ => {
                    can_align &= encloses(n);
                    strokes.extend(n.appearance.stroke_at(item).cloned());
                }
            }
        }
        let mixed = compare_strokes(&strokes, can_align);
        // No command changes an arrowhead of that art.
        if only_design_art { StrokeMixed { has_arrowhead: (false, false), ..mixed } } else { mixed }
    }
}

/// The width profile of `st`, `None` also for width points that make the plain Uniform stroke.
fn varied_profile(st: &StrokeLayer) -> Option<&WidthProfile> {
    st.profile.as_ref().filter(|p| p.preset_id() != Some("uniform"))
}

/// `nodes` without the art of graph designs drawn in graph series, which `stroke.set` leaves out; all of them, with
/// `true`, when they are all such art.
fn without_design_art<'a>(d: &Document, nodes: Vec<&'a Node>) -> (Vec<&'a Node>, bool) {
    let mut counts = super::graph::SeriesCounts::default();
    let kept: Vec<&Node> = nodes.iter().copied().filter(|n| !d.is_graph_design_art_with(n.id, |group| counts.is_group(d, group))).collect();
    if kept.is_empty() { (nodes, true) } else { (kept, false) }
}

/// Which values `strokes` do not share and at which ends any of them has an arrowhead, with `can_align` for whether
/// Align Stroke applies to them.
fn compare_strokes(strokes: &[StrokeLayer], can_align: bool) -> StrokeMixed {
    let Some((first, rest)) = strokes.split_first() else { return StrokeMixed { can_align, ..Default::default() } };
    let differs = |same: fn(&StrokeLayer, &StrokeLayer) -> bool| rest.iter().any(|s| !same(first, s));
    StrokeMixed {
        weight: differs(|a, b| a.width == b.width),
        cap: differs(|a, b| a.cap == b.cap),
        join: differs(|a, b| a.join == b.join),
        miter_limit: differs(|a, b| a.miter_limit == b.miter_limit),
        align: differs(|a, b| a.align == b.align),
        dash: differs(|a, b| a.dash == b.dash),
        start_arrow: differs(|a, b| a.start_arrow == b.start_arrow),
        end_arrow: differs(|a, b| a.end_arrow == b.end_arrow),
        has_arrowhead: (strokes.iter().any(|s| s.start_arrow.is_some()), strokes.iter().any(|s| s.end_arrow.is_some())),
        arrow_scale: (differs(|a, b| a.arrow_scale.0 == b.arrow_scale.0), differs(|a, b| a.arrow_scale.1 == b.arrow_scale.1)),
        arrow_align: differs(|a, b| a.arrow_align == b.arrow_align),
        profile: differs(|a, b| varied_profile(a) == varied_profile(b)),
        can_align,
    }
}

#[cfg(test)]
thread_local! {
    /// Counts nodes visited by stroke alignment checks on this thread.
    pub(crate) static ENCLOSURE_NODES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Does `n` enclose an area a stroke can be aligned inside or outside of (no open path)?
fn encloses(n: &Node) -> bool {
    #[cfg(test)]
    ENCLOSURE_NODES_READ.with(|c| c.set(c.get() + 1));
    match &n.kind {
        NodeKind::Path { path, .. } => path.is_closed(),
        NodeKind::Compound { children, .. } => children.iter().all(|c| encloses(c)),
        _ if stands_for_contents(n) => {
            let mut nodes = vec![];
            painted(n, true, true, &mut nodes);
            nodes.into_iter().all(encloses)
        }
        _ => true,
    }
}

/// Mirror a width profile along the path (t → 1 − t; the two sides of a discontinuous point swap
/// too) or across it (swap left/right widths).
pub(crate) fn flip_profile(p: &WidthProfile, along: bool) -> WidthProfile {
    let mut pts: Vec<(f64, f64, f64)> =
        if along { p.points.iter().rev().map(|&(t, l, r)| (1.0 - t, l, r)).collect() } else { p.points.iter().map(|&(t, l, r)| (t, r, l)).collect() };
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    WidthProfile { points: pts }
}

/// Whether `flipped`, from [`flip_profile`], has the width points of `p`: the same widths, at places
/// that differ by no more than the rounding of `1 − t`.
fn flips_to_itself(p: &WidthProfile, flipped: &WidthProfile) -> bool {
    p.points.len() == flipped.points.len()
        && p.points.iter().zip(&flipped.points).all(|(a, b)| (a.0 - b.0).abs() <= f64::EPSILON && (a.1, a.2) == (b.1, b.2))
}

/// Edit arrowheads, profiles, and brushes on the targeted stroke rows. Selected type paths use
/// their own rows in one undo step, recording none when no row changes; explicit object targets
/// and new-art defaults retain their usual routing.
fn stroke_advanced(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "stroke.setAdvanced";
    let scale = match p.get("arrowScale") {
        None => None,
        Some(v) => {
            let a = v.as_array().filter(|a| a.len() == 2).ok_or_else(|| bad(C, "arrowScale must be [start, end]"))?;
            let f = |i: usize| match &a[i] {
                Value::Null => Ok(None),
                v => in_range(v.as_f64().ok_or_else(|| bad(C, "bad arrowScale"))?, "arrowScale", ARROW_SCALES, C).map(Some),
            };
            let ends = (f(0)?, f(1)?);
            (ends != (None, None)).then_some(ends)
        }
    };
    let flip = match text_param(p, "flipProfile", C)? {
        None => None,
        Some("along") => Some(true),
        Some("across") => Some(false),
        Some(o) => return Err(bad(C, format!("flipProfile must be along|across, got {o}"))),
    };
    let swap = switch_or(p, "swapArrows", false, C)?;
    let brush = match p.get("brush") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(b)) => Some(Some(b.clone())),
        Some(_) => return Err(bad(C, "brush must be a name or null")),
    };
    if scale.is_none() && flip.is_none() && !swap && brush.is_none() {
        return Err(bad(C, "nothing to change"));
    }
    // As stroke.set: the stroke the Live Paint Bucket paints with changes; the selection keeps its own.
    // A brush still goes to the selection, and new art has no brush for `defaultsOnly` to set.
    if brush.is_some() && switch_or(p, "defaultsOnly", false, C)? {
        return Err(bad(C, "`defaultsOnly` cannot be combined with `brush`"));
    }
    let bucket_p = if brush.is_none() { super::paint::tool_color_params(s, p, C, true)? } else { None };
    let bucket = bucket_p.is_some();
    let p = bucket_p.as_ref().unwrap_or(p);
    let type_paths = if bucket { vec![] } else { super::typepath::targets(s, p)? };
    let item = item_target(s, p, C)?.of_kind(s, false);
    let arrows_and_profile = |st: &mut StrokeLayer| {
        if let Some((start, end)) = scale {
            st.arrow_scale = (start.unwrap_or(st.arrow_scale.0), end.unwrap_or(st.arrow_scale.1));
        }
        if swap {
            std::mem::swap(&mut st.start_arrow, &mut st.end_arrow);
            st.arrow_scale = (st.arrow_scale.1, st.arrow_scale.0);
        }
        if let (Some(along), Some(pr)) = (flip, &st.profile) {
            let flipped = flip_profile(pr, along);
            if !flips_to_itself(pr, &flipped) {
                st.set_width_profile(Some(flipped));
            }
        }
    };
    if !type_paths.is_empty() {
        let rows = super::typepath::row_items(s, p, &type_paths, false, C)?;
        super::typepath::edit(s, &type_paths, "Stroke", |ap, id, _| {
            let Some(&index) = rows.get(&id) else { return Ok(()) };
            let Some(st) = ap.stroke_at_mut(index) else { return Ok(()) };
            arrows_and_profile(st);
            if let Some(b) = &brush {
                if st.brush != *b {
                    st.clear_brush_options();
                }
                st.brush = b.clone();
            }
            Ok(())
        })?;
        return ok();
    }
    // A brush goes to the strokes brush.apply gives it to: a group's contents, not its own stroke.
    let (ids, skipped) = match &brush {
        _ if bucket => (vec![], false),
        Some(_) => item.targets_and_skipped(s, p, false)?,
        None => stroke_targets(s, p, item)?,
    };
    let new_art = bucket || (no_targets(&ids, p) && !skipped);
    // The art of a graph design in a series keeps the design's stroke.
    let ids = super::appearance::drop_design_art_rows(s, ids, item, false, C)?;
    // As stroke.set: with nothing selected, for the next object drawn.
    if new_art && (scale.is_some() || swap || flip.is_some()) {
        s.edit_new_art_stroke(arrows_and_profile);
    }
    let of = super::appearance::reference_of(s, p, &ids, item, C)?;
    edit_items(s, &ids, item, of, C, "Stroke", false, |n, index| {
        let Some(st) = n.appearance.stroke_at_mut(index) else { return Ok(()) };
        arrows_and_profile(st);
        if let Some(b) = &brush {
            // The path's own brush settings (Options of Selected Object) go with the brush they set.
            if st.brush != *b {
                st.clear_brush_options();
            }
            st.brush = b.clone();
        }
        Ok(())
    })?;
    ok()
}

/// One row of the Profile list: a built-in profile or a saved one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfileEntry<'a> {
    /// What `stroke.set {profile}` takes: a built-in's id, a saved profile's name.
    pub id: &'a str,
    pub label: &'a str,
    pub points: &'a [(f64, f64, f64)],
    pub built_in: bool,
}

impl ProfileEntry<'_> {
    /// Does this row describe `p` (`None`: the plain stroke, the Uniform row)?
    pub fn matches(&self, p: Option<&WidthProfile>) -> bool {
        match p {
            None => self.built_in && self.id == "uniform",
            Some(p) => p.points == self.points,
        }
    }
}

impl Session {
    /// The Profile list: Uniform, then the other built-in profiles and the saved ones in
    /// [`Prefs::width_profile_order`](crate::Prefs::width_profile_order) (by default the built-ins, then the saved
    /// ones). A profile the order doesn't name follows the ones it does, in the default order.
    pub fn profile_entries(&self) -> impl Iterator<Item = ProfileEntry<'_>> {
        let uniform = std::iter::once(WidthProfile::PRESETS[0]).map(|p| ProfileEntry { id: p.id, label: p.label, points: p.points, built_in: true });
        let mut rest: Vec<ProfileEntry<'_>> = WidthProfile::PRESETS[1..]
            .iter()
            .map(|p| ProfileEntry { id: p.id, label: p.label, points: p.points, built_in: true })
            .chain(self.prefs.width_profiles.iter().map(|p| ProfileEntry { id: &p.name, label: &p.name, points: &p.profile.points, built_in: false }))
            .collect();
        let order = &self.prefs.width_profile_order;
        if !order.is_empty() {
            let place: std::collections::HashMap<&str, usize> = order.iter().enumerate().rev().map(|(at, id)| (id.as_str(), at)).collect();
            // A stable sort keeps the default order among the profiles the order doesn't name.
            rest.sort_by_key(|e| place.get(e.id).copied().unwrap_or(usize::MAX));
        }
        uniform.chain(rest)
    }

    /// The Profile list row showing `p` (`None`: the plain stroke), if it is listed.
    pub fn profile_entry(&self, p: Option<&WidthProfile>) -> Option<ProfileEntry<'_>> {
        self.profile_entries().find(|e| e.matches(p))
    }

    /// The profile `stroke.set {profile: key}` applies: `Some(None)` for "uniform" (the plain
    /// stroke), else a built-in's id or a saved profile's name; `None` when nothing is called `key`.
    pub fn resolve_profile(&self, key: &str) -> Option<Option<WidthProfile>> {
        let e = self.profile_entries().find(|e| e.id == key)?;
        Some((!e.matches(None)).then(|| WidthProfile { points: e.points.to_vec() }))
    }

    /// The name Add to Profiles suggests: the first free "Width Profile N".
    pub fn next_profile_name(&self) -> String {
        (1..).map(|n| format!("Width Profile {n}")).find(|n| !self.profile_name_taken(n)).unwrap_or_default()
    }

    /// Does a listed profile have `name` as its id or label (ignoring case)?
    fn profile_name_taken(&self, name: &str) -> bool {
        self.profile_entries().any(|e| same_profile_name(e.id, name) || same_profile_name(e.label, name))
    }

    /// The variable width Add to Profiles saves: the shown stroke's profile, when it isn't listed.
    fn profile_to_add(&self) -> std::result::Result<WidthProfile, String> {
        let p = self.shown_stroke().and_then(|s| s.profile).ok_or("select a stroke with a variable width")?;
        match self.profile_entry(Some(&p)) {
            Some(e) => Err(format!("the selected stroke's profile is already listed as {}", e.label)),
            None => Ok(p),
        }
    }
}

/// Are `a` and `b` the same profile name apart from the case of their letters, non-ASCII letters included?
fn same_profile_name(a: &str, b: &str) -> bool {
    a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase))
}

fn can_add_profile(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    s.profile_to_add().map(|_| ())
}

fn has_saved_profiles(s: &Session) -> std::result::Result<(), String> {
    if s.prefs.width_profiles.is_empty() { Err("no saved profiles".into()) } else { Ok(()) }
}

fn can_reset_profiles(s: &Session) -> std::result::Result<(), String> {
    if s.prefs.width_profiles.is_empty() && s.prefs.width_profile_order.is_empty() {
        Err("no saved profiles, and the list is in its first order".into())
    } else {
        Ok(())
    }
}

/// Keeps `order` (the ids after Uniform) as the Profile list's order, storing none when it is the default one.
fn set_profile_order(s: &mut Session, order: Vec<String>) {
    let default: Vec<&str> = WidthProfile::PRESETS[1..].iter().map(|p| p.id).chain(s.prefs.width_profiles.iter().map(|p| p.name.as_str())).collect();
    let is_default = order.len() == default.len() && order.iter().zip(&default).all(|(a, b)| a == b);
    s.prefs.width_profile_order = if is_default { vec![] } else { order };
}

fn profile_add(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "stroke.widthProfile.add";
    let profile = s.profile_to_add().map_err(|e| bad(C, e))?;
    let name = match text_param(p, "name", C)?.map(str::trim) {
        None => s.next_profile_name(),
        Some("") => return Err(bad(C, "the name is empty")),
        Some(n) if s.profile_name_taken(n) => return Err(bad(C, format!("a profile is already called {n}"))),
        Some(n) => n.to_string(),
    };
    s.prefs.width_profiles.push(SavedProfile { name: name.clone(), profile });
    Ok(json!({ "name": name }))
}

fn profile_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "stroke.widthProfile.delete";
    let name = match text_param(p, "name", C)? {
        Some(n) => n.to_string(),
        None => {
            let shown = s.shown_stroke().and_then(|st| st.profile);
            let entry = shown.as_ref().and_then(|p| s.profile_entry(Some(p)));
            entry.map(|e| e.id.to_string()).ok_or_else(|| bad(C, "give a name, or select a stroke with a saved profile"))?
        }
    };
    if WidthProfile::PRESETS.iter().any(|b| b.id == name || b.label == name) {
        return Err(bad(C, format!("{name} is built in and can't be deleted")));
    }
    let i = s.prefs.width_profiles.iter().position(|sp| sp.name == name).ok_or_else(|| bad(C, format!("no saved profile called {name}")))?;
    s.prefs.width_profiles.remove(i);
    // A profile saved later under the same name goes to the end of the list, not to this one's place.
    if !s.prefs.width_profile_order.is_empty() {
        // The whole list as it now shows, so an order that matches the default is no longer stored.
        let order = s.profile_entries().skip(1).map(|e| e.id.to_string()).collect();
        set_profile_order(s, order);
    }
    Ok(json!({ "deleted": name }))
}

fn profile_rename(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "stroke.widthProfile.rename";
    let name = str_param(p, "name").ok_or_else(|| bad(C, "missing `name`"))?;
    let to = str_param(p, "to").map(str::trim).ok_or_else(|| bad(C, "missing `to`"))?;
    if WidthProfile::PRESETS.iter().any(|b| same_profile_name(b.id, name) || same_profile_name(b.label, name)) {
        return Err(bad(C, format!("{name} is built in and can't be renamed")));
    }
    let i = s.prefs.width_profiles.iter().position(|sp| sp.name == name).ok_or_else(|| bad(C, format!("no saved profile called {name}")))?;
    if to.is_empty() {
        return Err(bad(C, "the name is empty"));
    }
    if to == name {
        return Err(bad(C, format!("{name} already has that name")));
    }
    // Every listed profile but the renamed one counts, so a change of case alone is allowed unless another profile
    // (one saved before names were compared without case) already has the name in some case.
    let taken = WidthProfile::PRESETS.iter().any(|b| same_profile_name(b.id, to) || same_profile_name(b.label, to))
        || s.prefs.width_profiles.iter().enumerate().any(|(j, sp)| j != i && same_profile_name(&sp.name, to));
    if taken {
        return Err(bad(C, format!("a profile is already called {to}")));
    }
    s.prefs.width_profiles[i].name = to.to_string();
    // The order names saved profiles by name, so the renamed one keeps its place under its new name.
    let order = &mut s.prefs.width_profile_order;
    order.retain(|id| id != to);
    for id in order.iter_mut().filter(|id| *id == name) {
        *id = to.to_string();
    }
    Ok(json!({ "name": to }))
}

fn profile_reset(s: &mut Session, _: &Value) -> Result<Value> {
    let removed = std::mem::take(&mut s.prefs.width_profiles).len();
    s.prefs.width_profile_order.clear();
    Ok(json!({ "removed": removed }))
}

fn profile_move(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "stroke.widthProfile.move";
    let name = match p.get("name") {
        None | Some(Value::Null) => return Err(bad(C, "missing `name`")),
        Some(v) => v.as_str().ok_or_else(|| bad(C, "`name` must be a profile's id or label"))?,
    };
    let to = index_opt(p, "to", C)?.ok_or_else(|| bad(C, "missing `to`"))?;
    let mut entries = s.profile_entries();
    let uniform = entries.next().map(|e| (e.id, e.label));
    if uniform.is_some_and(|(id, label)| id == name || label == name) {
        return Err(bad(C, "Uniform stays first in the Profile list"));
    }
    let mut order: Vec<String> = entries.map(|e| e.id.to_string()).collect();
    let from = s
        .profile_entries()
        .skip(1)
        .position(|e| e.id == name || e.label == name)
        .ok_or_else(|| bad(C, format!("no width profile called {name} (see stroke.widthProfile.list)")))?;
    if to >= order.len() {
        return Err(bad(C, format!("`to` must be less than {}, the number of profiles after Uniform", order.len())));
    }
    if from != to {
        let id = order.remove(from);
        order.insert(to, id);
        set_profile_order(s, order.clone());
    }
    Ok(json!({ "order": order }))
}

fn profile_list(s: &mut Session, _: &Value) -> Result<Value> {
    let profiles: Vec<Value> = s
        .profile_entries()
        .map(|e| json!({"id": e.id, "label": e.label, "builtIn": e.built_in, "points": e.points.iter().map(|&(t, l, r)| [t, l, r]).collect::<Vec<_>>()}))
        .collect();
    let current = s.shown_stroke().map(|st| s.profile_entry(st.profile.as_ref()).map_or("custom", |e| e.id).to_string());
    Ok(json!({ "profiles": profiles, "current": current }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::NodeId;

    #[test]
    fn weight_steps_follow_units_and_stop_at_their_bounds() {
        assert_eq!(step_weight(0.6, Unit::Points, true), 0.75);
        assert_eq!(step_weight(0.6, Unit::Points, false), 0.5);
        assert_eq!(step_weight(2.5, Unit::Points, true), 3.0);
        assert_eq!(step_weight(2.5, Unit::Points, false), 2.0);
        assert_eq!(step_weight(0.1, Unit::Points, false), 0.1, "below a quarter point a step down keeps it");
        assert_eq!(step_weight(1000.0, Unit::Points, true), 1000.0);
        assert_eq!(step_weight(2000.0, Unit::Points, true), 2000.0, "a step up never lowers a weight");
        assert_eq!(step_weight(f64::NAN, Unit::Points, true), 0.25);
        let mm = Unit::Millimeters.to_pt(1.0);
        assert!((step_weight(mm, Unit::Millimeters, true) - 2.0 * mm).abs() < 1e-9);
        assert!((step_weight(mm, Unit::Millimeters, false) - 0.75 * mm).abs() < 1e-9);
    }

    /// The limit on the lengths of a character stroke reads every run and dash of the type, so a
    /// pattern with many long dashes asks for it once, and one with short dashes not at all.
    #[test]
    fn a_long_dash_pattern_asks_once_for_the_length_limit() {
        let reads = std::cell::Cell::new(0);
        let limit = || {
            reads.set(reads.get() + 1);
            4_000_000.04
        };
        let dashes = |v: f64| StrokeChange { dash: Some(Some(vec![v; 6])), ..StrokeChange::default() };
        dashes(3.0).check_char_lengths(0.5, limit, "stroke.set").unwrap();
        assert_eq!(reads.get(), 0, "short dashes");
        dashes(2_000_000.01).check_char_lengths(0.5, limit, "stroke.set").unwrap();
        assert_eq!(reads.get(), 1, "six dashes over the fixed limit");
    }

    /// Type that already has a dash of 8,000,000 pt in its own units takes dashes up to that length,
    /// and other type takes them up to 4,000,000 pt.
    #[test]
    fn a_stored_dash_raises_the_length_limit() {
        let scaled = |dash: f64| {
            let mut t = TextObject { xf: craft_geom::Affine::scale(0.5), ..TextObject::point(craft_geom::Point::ZERO, "Ab", CharStyle::default()) };
            t.runs[0].style.stroke_dash = Some(Dash { pattern: vec![dash, 2.0], ..Dash::default() });
            t
        };
        let dash = |v: f64| StrokeChange { dash: Some(Some(vec![v])), ..StrokeChange::default() };
        assert_eq!(dash(3e6).char_scale(&scaled(8e6), "stroke.set").unwrap(), 0.5, "6,000,000 pt is under the dash it has");
        assert!(dash(5e6).char_scale(&scaled(8e6), "stroke.set").is_err(), "10,000,000 pt is over it");
        assert!(dash(3e6).char_scale(&scaled(4.0), "stroke.set").is_err(), "6,000,000 pt is over the fixed limit");
        // A file can hold a negative length, which counts by its magnitude.
        assert_eq!(dash(-4e6).char_scale(&scaled(-8e6), "stroke.set").unwrap(), 0.5, "the negative dash it has, given back");
        assert!(dash(-5e6).char_scale(&scaled(-8e6), "stroke.set").is_err(), "-10,000,000 pt is over it");
    }

    fn run(s: &mut Session, id: &str, p: Value) -> Value {
        s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
    }

    fn made(v: Value) -> NodeId {
        NodeId(v["id"].as_u64().unwrap_or_else(|| panic!("no id in {v}")))
    }

    /// The targets of [`own_stroke_or_leaves`] merged by a linear search of the growing list.
    fn listed_merge(s: &Session, p: &Value) -> Vec<NodeId> {
        let d = &s.doc().unwrap().doc;
        let own = |id: &NodeId| {
            d.node(*id).is_some_and(|n| {
                matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Blend { .. })
                    && !n.is_compound_shape()
                    && n.appearance.stroke().is_some()
            })
        };
        let (mut out, rest): (Vec<_>, Vec<_>) = super::super::targets(s, p).unwrap().into_iter().partition(own);
        for id in super::super::leaf_targets(s, &rest).unwrap() {
            if !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }

    /// `stroke.set` with no `item` lists the same targets in the same order as a linear merge:
    /// groups, layers and blends with a stroke of their own (repeats kept), the leaves of plain ones,
    /// compound paths and compound shapes for their members, and each leaf once, also
    /// when it is named both directly and through its group.
    #[test]
    fn stroke_targets_match_the_listed_merge() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 2000, "height": 400}));
        let base = s.doc().unwrap().doc.layers[0].id;
        let mut x = 0.0;
        let mut rect = |s: &mut Session| {
            x += 120.0;
            made(run(s, "shape.rectangle", json!({"x": x, "y": 100, "width": 100, "height": 100})))
        };
        let (a, b) = (rect(&mut s), rect(&mut s));
        let plain = made(run(&mut s, "object.group", json!({"ids": [a.0, b.0]})));
        let (c, d) = (rect(&mut s), rect(&mut s));
        let owned = made(run(&mut s, "object.group", json!({"ids": [c.0, d.0]})));
        run(&mut s, "appearance.addStroke", json!({"ids": [owned.0]}));
        let (e, f) = (rect(&mut s), rect(&mut s));
        run(&mut s, "select.set", json!({"ids": [e.0, f.0]}));
        let compound = made(run(&mut s, "object.compoundPath.make", json!({})));
        let (g, h) = (rect(&mut s), rect(&mut s));
        run(&mut s, "select.set", json!({"ids": [g.0, h.0]}));
        let shape = made(run(&mut s, "object.compoundShape.make", json!({})));
        let lone = rect(&mut s);
        let mut blend = |s: &mut Session| {
            let keys = [rect(s), rect(s)];
            (made(run(s, "object.blend.make", json!({"ids": keys.map(|k| k.0)}))), keys)
        };
        let (plain_blend, [l, _]) = blend(&mut s);
        let (own_blend, [m, _]) = blend(&mut s);
        run(&mut s, "appearance.addStroke", json!({"ids": [own_blend.0]}));
        let layer = made(run(&mut s, "layer.new", json!({})));
        let (j, k) = (rect(&mut s), rect(&mut s));
        run(&mut s, "appearance.addStroke", json!({"ids": [layer.0]}));
        {
            let doc = &s.doc().unwrap().doc;
            assert_eq!((doc.parent_of(j), doc.parent_of(k)), (Some(layer), Some(layer)), "the new layer holds the last two");
            assert_eq!((doc.parent_of(e), doc.parent_of(g)), (Some(compound), Some(shape)));
            assert!(doc.node(owned).unwrap().appearance.stroke().is_some() && doc.node(layer).unwrap().appearance.stroke().is_some());
        }
        let named = json!({"ids": [plain.0, a.0, owned.0, owned.0, c.0, e.0, compound.0, g.0, lone.0, layer.0, j.0]});
        let cases = [
            named.clone(),
            json!({"ids": [j.0, h.0, f.0, b.0, plain.0, layer.0, owned.0, k.0, shape.0]}),
            json!({"ids": [base.0, layer.0, base.0]}),
            json!({"ids": [d.0, owned.0, base.0]}),
            json!({"ids": [l.0, plain_blend.0, own_blend.0, m.0]}),
            json!({"ids": []}),
        ];
        for p in &cases {
            assert_eq!(own_stroke_or_leaves(&s, p).unwrap(), listed_merge(&s, p), "{p}");
        }
        run(&mut s, "select.set", json!({"ids": [lone.0, owned.0, f.0, plain.0, b.0, layer.0]}));
        assert_eq!(own_stroke_or_leaves(&s, &json!({})).unwrap(), listed_merge(&s, &json!({})), "the selection");

        // The edit reaches every listed target, counting a repeated one once, and leaves the other
        // member of the group with its own stroke alone.
        let want = listed_merge(&s, &named);
        assert_eq!(want.iter().filter(|id| **id == owned).count(), 2, "{want:?}");
        let distinct: std::collections::HashSet<_> = want.iter().collect();
        let before = s.doc().unwrap().doc.node(d).unwrap().clone();
        let r = run(&mut s, "stroke.set", json!({"ids": named["ids"], "weight": 3}));
        let doc = &s.doc().unwrap().doc;
        assert_eq!(r["objects"], distinct.len(), "{r} {want:?}");
        for id in &want {
            assert_eq!(doc.node(*id).unwrap().appearance.stroke().map(|st| st.width), Some(3.0), "{id:?}");
        }
        assert_eq!(doc.node(d), Some(&before), "a member reached only through its group's own stroke is left alone");
    }
}
