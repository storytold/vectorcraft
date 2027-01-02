//! Advanced Find & Replace Art: non-modal graphic search, selection refinement, bulk attribute
//! replacement, and global used-asset inventory across the document, active artboard, or selection.
//!
//! Three commands back the dockable **Advanced Find & Replace Art** panel (and remain directly
//! callable from scripts, Actions, and MCP):
//! - `art.find` (query): matches objects against structured criteria and either previews the match
//!   count (`mode: "preview"`, the default) or updates the selection (`replace` / `add` / `remove` /
//!   `intersect`).
//! - `art.replace`: finds matching objects with the same matcher and applies attribute replacements,
//!   per-object transforms, simplify, or removals as a single undo step (recording none when nothing
//!   changes).
//! - `art.used` (query): returns a document-wide inventory of used colors, fonts, graphic styles,
//!   symbols, images, and names with their matching object IDs for simultaneous multi-category
//!   selection.
//!
//! A color param takes a color, `"none"` or `{swatch, tint?}`, a color swatch of the document. A
//! global or spot swatch stands for the art linked to it, and a process swatch for its color.
//!
//! Type is compared run by run ([`Query::hit`]): it matches when one of its runs does, and
//! `art.replace` changes the paints and the type of those runs only.

use std::collections::{BTreeMap, HashMap, HashSet};

use craft_geom::{Affine, Vec2};
use craft_pathops as po;
use serde_json::{Value, json};
use vectorcraft_color::recolor::ColorKey;
use vectorcraft_color::{BlendMode, Color, GradientKind, Paint};
use vectorcraft_doc::blend::blend_steps;
use vectorcraft_doc::swatches::{node_paints, override_paints};
use vectorcraft_doc::{
    AppearanceItem, BlendSpacing, CharStyle, ColorMode, Document, LineCap, LineJoin, LockedArtboards, Node, NodeId, NodeKind, Scaling, Selection,
    SymbolBoxes, TextObject,
};

use super::colorcmds::{keeping_series_paint, prepare_edit_if_changed};
use super::select::{note_matches, on_artboard, same_name, same_paint, select_and_remember, select_whole, walk_selectable};
use super::stroke::StrokeChange;
use super::typecmd::{TYPE_SIZES, change_font, local_type_value, refresh_bounds};
use super::wand::{color_tolerance_max, similar_paint};
use super::{CommandSpec, Result, Session, bad, cmd, color_value, has_doc, switch_or, text_param};
use crate::inspect::char_stroke_scale;

/// Tolerance for comparing stored `f32` opacity values expressed as percentages (`0.6f32 * 100.0`).
const OPACITY_EPS: f64 = 1e-4;

/// The commands `art.find`, `art.replace` and `art.used`.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "art.find",
            "Find Art",
            [],
            None,
            "{scope?: \"document\"|\"artboard\"|\"selection\" (default \"document\"), artboard?: index (0-based; default 0; only with the artboard scope), mode?: \"preview\"|\"replace\"|\"add\"|\"remove\"|\"intersect\" (default \"preview\"; the others select, hidden and locked matches left out; \"remove\" and \"intersect\" reach the members of selected groups), match?: \"all\"|\"any\" (default \"all\"), hiddenLayers?: false, lockedLayers?: false (a guide path counts as locked while guides are locked), includeTints?: true (a linked swatch matches every tint when true), tolerance?: number (RGB 0..255, CMYK 0..100; default 0), fillColor?: color|\"none\"|{swatch, tint?: 0..100} (a named global or spot swatch matches linked art regardless of tolerance. A process swatch matches its color. Tint applies only to global and spot swatches), strokeColor?: as fillColor, anyColor?: as fillColor, fillType?: \"any\"|\"none\"|\"solid\"|\"gradient\"|\"pattern\", strokeType?: \"any\"|\"none\"|\"solid\"|\"gradient\"|\"pattern\"|\"dashed\", strokeMin?: pt, strokeMax?: pt, strokeCap?: \"any\"|\"butt\"|\"round\"|\"square\", strokeJoin?: \"any\"|\"miter\"|\"round\"|\"bevel\", opacityMin?: 0..100, opacityMax?: 0..100, blendMode?: string, objectType?: \"any\"|\"path\"|\"openPath\"|\"closedPath\"|\"strayPoint\"|\"compound\"|\"group\"|\"clippingMask\"|\"text\"|\"image\"|\"symbol\"|\"blend\"|\"envelope\", minPoints?: n, maxPoints?: n, fontFamily?: string (the whole name, in any letter case), fontStyle?: as fontFamily, fontSizeMin?: pt, fontSizeMax?: pt, graphicStyle?: as fontFamily, overprint?: \"any\"|\"fill\"|\"stroke\"|\"either\"|\"none\", blendSteps?: n, symbol?: as fontFamily, image?: string, name?: string, note?: string, caseSensitive?: false, wholeWord?: false} → {count, ids}, and in a mode that selects also {matched, notSelected: {locked, hidden}}, where count and ids are those of the new selection",
            has_doc,
            find
        ),
        cmd!(
            "art.replace",
            "Replace Art",
            [],
            None,
            "{scope?: \"document\"|\"artboard\"|\"selection\" (default \"document\"), artboard?: index (0-based; default 0; only with the artboard scope), match?: \"all\"|\"any\" (default \"all\"), hiddenLayers?: false, lockedLayers?: false (a guide path counts as locked while guides are locked), includeTints?: true (a linked swatch matches every tint when true), tolerance?: number (RGB 0..255, CMYK 0..100; default 0), fillColor?: color|\"none\"|{swatch, tint?: 0..100} (a named global or spot swatch matches linked art regardless of tolerance. A process swatch matches its color. Tint applies only to global and spot swatches), strokeColor?: as fillColor, anyColor?: as fillColor, fillType?: \"any\"|\"none\"|\"solid\"|\"gradient\"|\"pattern\", strokeType?: \"any\"|\"none\"|\"solid\"|\"gradient\"|\"pattern\"|\"dashed\", strokeMin?: pt, strokeMax?: pt, strokeCap?: \"any\"|\"butt\"|\"round\"|\"square\", strokeJoin?: \"any\"|\"miter\"|\"round\"|\"bevel\", opacityMin?: 0..100, opacityMax?: 0..100, blendMode?: string, objectType?: \"any\"|\"path\"|\"openPath\"|\"closedPath\"|\"strayPoint\"|\"compound\"|\"group\"|\"clippingMask\"|\"text\"|\"image\"|\"symbol\"|\"blend\"|\"envelope\", minPoints?: n, maxPoints?: n, fontFamily?: string (the whole name, in any letter case), fontStyle?: as fontFamily, fontSizeMin?: pt, fontSizeMax?: pt, graphicStyle?: as fontFamily, overprint?: \"any\"|\"fill\"|\"stroke\"|\"either\"|\"none\", blendSteps?: n, symbol?: as fontFamily, image?: string, name?: string, note?: string, caseSensitive?: false, wholeWord?: false, replaceFillColor?: color|\"none\"|{swatch, tint?: 0..100} (a direct RGB color is stored as CMYK in a CMYK document. A swatch keeps its color and link. Tint applies only to global and spot swatches), replaceStrokeColor?: as replaceFillColor, replaceColor?: as replaceFillColor, colorTarget?: \"both\"|\"fill\"|\"stroke\" (default: the paints that match the color filters, both without one), replaceStrokeWidth?: pt (0..1000), replaceStrokeCap?: \"butt\"|\"round\"|\"square\", replaceStrokeJoin?: \"miter\"|\"round\"|\"bevel\", replaceOpacity?: 0..100, replaceBlendMode?: string, replaceFontFamily?: string, replaceFontStyle?: string, replaceFontSize?: pt (0.1..1296), replaceBlendSteps?: n (1..1000), simplifyTolerance?: pt (0.0001..10000), rotateDeg?: number, scaleX?: percent (> 0), scaleY?: percent (> 0), replaceName?: string, replaceNote?: string, remove?: \"none\"|\"objects\"|\"invisible\"|\"fill\"|\"stroke\"|\"effects\"|\"overprint\" (default \"none\"; \"objects\" and \"invisible\" take no replacement; \"invisible\" keeps the keys of a blend whose steps can show)} change the matches in one undo step; of type, only the runs that match take new paints, strokes and fonts. A specific objectType lets a replacement add a missing fill or stroke to an object that can carry an appearance. → {count, changed, notChanged: {locked, hidden}, notRemoved?: [{id, reason}], notTransformed?: [{id, reason}]}",
            has_doc,
            replace
        ),
        cmd!(
            query "art.used",
            "Used Art Inventory",
            [],
            None,
            "{hiddenLayers?: false, lockedLayers?: false} → {colors, fonts, styles, symbols, images, names}: each a list of {label, count, ids}",
            has_doc,
            used
        ),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Document,
    Artboard(usize),
    Selection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectMode {
    Replace,
    Add,
    Remove,
    Intersect,
    Preview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MatchCombinator {
    All,
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorTarget {
    Both,
    Fill,
    Stroke,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverprintFilter {
    Fill,
    Stroke,
    Either,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemoveAction {
    None,
    Objects,
    Invisible,
    Fill,
    Stroke,
    Effects,
    Overprint,
}

#[derive(Clone, Debug, PartialEq)]
enum PaintFilter {
    None,
    Color(Color),
    /// A solid paint linked to a global or spot swatch, at its tint.
    Swatch(Paint),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaintKindFilter {
    None,
    Solid,
    Gradient,
    Pattern,
    Dashed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObjectTypeFilter {
    Path,
    OpenPath,
    ClosedPath,
    StrayPoint,
    Compound,
    Group,
    ClippingMask,
    Text,
    Image,
    Symbol,
    Blend,
    Envelope,
}

/// The paints and type of an object, or of one run of type.
struct Look<'a> {
    fill: Paint,
    stroke: Paint,
    /// The stroke width and the type size are in points as shown, with the scale of the type.
    width: f64,
    dashed: bool,
    cap: LineCap,
    join: LineJoin,
    overprint_fill: bool,
    overprint_stroke: bool,
    /// Whether a missing fill or stroke makes it unpainted ([`takes_paint`]).
    own_paint: bool,
    /// The family, style and size.
    font: Option<(&'a str, &'a str, f64)>,
}

impl<'a> Look<'a> {
    /// The look of an object that is not type.
    fn object(n: &Node, object_type: Option<ObjectTypeFilter>) -> Self {
        let (overprint_fill, overprint_stroke) = overprint_flags(n);
        let stroke = n.appearance.stroke();
        Look {
            fill: n.appearance.fill_paint(),
            stroke: n.appearance.stroke_paint(),
            width: n.appearance.stroke_width(),
            dashed: stroke.is_some_and(|s| s.dash.is_some()),
            cap: stroke.map(|s| s.cap).unwrap_or_default(),
            join: stroke.map(|s| s.join).unwrap_or_default(),
            overprint_fill,
            overprint_stroke,
            own_paint: takes_paint(n, object_type),
            font: None,
        }
    }

    /// The look of the runs of `t`, the type of `n`, in `style`. The fills and strokes in the appearance of `n` overprint
    /// for every run.
    fn run(n: &Node, t: &TextObject, style: &'a CharStyle) -> Self {
        let (overprint_fill, overprint_stroke) = overprint_flags(n);
        Look {
            fill: style.fill.clone(),
            stroke: style.stroke.clone(),
            width: style.stroke_width * char_stroke_scale(t),
            dashed: style.stroke_dash.is_some(),
            cap: style.stroke_cap,
            join: style.stroke_join,
            overprint_fill: overprint_fill || style.overprint_fill,
            overprint_stroke: overprint_stroke || style.overprint_stroke,
            own_paint: true,
            font: Some((&style.font_family, &style.font_style, style.size * t.style_scale().map_or(1.0, |sc| sc.points))),
        }
    }
}

/// The document a search reads.
#[derive(Clone, Copy)]
struct Place<'a> {
    doc: &'a Document,
    /// The file that the paths of its links are followed from.
    path: Option<&'a str>,
}

struct Query {
    scope: Scope,
    combinator: MatchCombinator,
    hidden_layers: bool,
    locked_layers: bool,
    include_tints: bool,
    tolerance: f64,
    fill_color: Option<PaintFilter>,
    stroke_color: Option<PaintFilter>,
    any_color: Option<PaintFilter>,
    fill_type: Option<PaintKindFilter>,
    stroke_type: Option<PaintKindFilter>,
    stroke_min: Option<f64>,
    stroke_max: Option<f64>,
    stroke_cap: Option<LineCap>,
    stroke_join: Option<LineJoin>,
    opacity_min: Option<f64>,
    opacity_max: Option<f64>,
    blend_mode: Option<BlendMode>,
    object_type: Option<ObjectTypeFilter>,
    min_points: Option<usize>,
    max_points: Option<usize>,
    font_family: Option<String>,
    font_style: Option<String>,
    font_size_min: Option<f64>,
    font_size_max: Option<f64>,
    graphic_style: Option<String>,
    overprint: Option<OverprintFilter>,
    blend_steps: Option<u32>,
    symbol: Option<String>,
    image: Option<String>,
    name: Option<String>,
    note: Option<String>,
    case_sensitive: bool,
    whole_word: bool,
}

impl Query {
    /// Whether `n` matches: `None` when it does not, else for type whether each of its runs does, and nothing for other
    /// objects. Under `all` one run has to meet every criterion that a run can meet.
    fn hit(&self, place: Place, n: &Node) -> Option<Vec<bool>> {
        if self.object_type.is_some_and(|kind| !object_type_matches(n, kind)) {
            return None;
        }
        let mode = place.doc.color_mode;
        let mut own = Vec::new();
        self.check_transparency(n, &mut own);
        self.check_meta(place, n, &mut own);
        let NodeKind::Text(t) = &n.kind else {
            if self.reads_look() {
                self.check_look(&Look::object(n, self.object_type), mode, &mut own);
            }
            return self.meets(&own).then(Vec::new);
        };
        let run_hits = |style: &CharStyle| {
            let mut checks = own.clone();
            if self.reads_look() {
                self.check_look(&Look::run(n, t, style), mode, &mut checks);
            }
            self.meets(&checks)
        };
        if t.runs.is_empty() {
            return run_hits(&CharStyle::default()).then(Vec::new);
        }
        let runs: Vec<bool> = t.runs.iter().map(|r| run_hits(&r.style)).collect();
        runs.contains(&true).then_some(runs)
    }

    /// Whether `checks`, one for each criterion given, make a match.
    fn meets(&self, checks: &[bool]) -> bool {
        match self.combinator {
            MatchCombinator::All => !checks.contains(&false),
            MatchCombinator::Any => checks.is_empty() || checks.contains(&true),
        }
    }

    /// Whether a criterion compares the paints or the type.
    fn reads_look(&self) -> bool {
        self.has_color()
            || self.fill_type.is_some()
            || self.stroke_type.is_some()
            || self.stroke_min.is_some()
            || self.stroke_max.is_some()
            || self.stroke_cap.is_some()
            || self.stroke_join.is_some()
            || self.overprint.is_some()
            || self.font_family.is_some()
            || self.font_style.is_some()
            || self.font_size_min.is_some()
            || self.font_size_max.is_some()
    }

    /// Whether a color filter is given.
    fn has_color(&self) -> bool {
        self.fill_color.is_some() || self.stroke_color.is_some() || self.any_color.is_some()
    }

    fn check_look(&self, look: &Look, mode: ColorMode, checks: &mut Vec<bool>) {
        let says = |paint: &Paint| look.own_paint || !paint.is_none();
        let is = |paint: &Paint, f: &PaintFilter| says(paint) && self.paint_is(paint, f, mode);
        if let Some(f) = &self.fill_color {
            checks.push(is(&look.fill, f));
        }
        if let Some(f) = &self.stroke_color {
            checks.push(is(&look.stroke, f));
        }
        if let Some(f) = &self.any_color {
            checks.push(is(&look.fill, f) || is(&look.stroke, f));
        }
        if let Some(kind) = self.fill_type {
            checks.push(says(&look.fill) && paint_kind_matches(&look.fill, kind, false));
        }
        if let Some(kind) = self.stroke_type {
            checks.push(says(&look.stroke) && paint_kind_matches(&look.stroke, kind, look.dashed));
        }
        let stroked = !look.stroke.is_none();
        if self.stroke_min.is_some() || self.stroke_max.is_some() {
            checks.push(stroked && within(look.width, self.stroke_min, self.stroke_max, 1e-6));
        }
        if let Some(cap) = self.stroke_cap {
            checks.push(stroked && look.cap == cap);
        }
        if let Some(join) = self.stroke_join {
            checks.push(stroked && look.join == join);
        }
        if let Some(op) = self.overprint {
            let (fill, stroke) = (look.overprint_fill, look.overprint_stroke);
            checks.push(match op {
                OverprintFilter::Fill => fill,
                OverprintFilter::Stroke => stroke,
                OverprintFilter::Either => fill || stroke,
                OverprintFilter::None => !fill && !stroke,
            });
        }
        self.check_font(look, checks);
    }

    /// The family and the style are one criterion, and the size is another.
    fn check_font(&self, look: &Look, checks: &mut Vec<bool>) {
        let named = |name: &str, wanted: Option<&str>| wanted.is_none_or(|w| same_name(name.trim(), w));
        if self.font_family.is_some() || self.font_style.is_some() {
            checks.push(
                look.font.is_some_and(|(family, style, _)| named(family, self.font_family.as_deref()) && named(style, self.font_style.as_deref())),
            );
        }
        if self.font_size_min.is_some() || self.font_size_max.is_some() {
            checks.push(look.font.is_some_and(|(_, _, size)| within(size, self.font_size_min, self.font_size_max, 1e-6)));
        }
    }

    fn paint_is(&self, actual: &Paint, filter: &PaintFilter, mode: ColorMode) -> bool {
        paint_matches(actual, filter, self.tolerance, self.include_tints, mode)
    }

    fn check_transparency(&self, n: &Node, checks: &mut Vec<bool>) {
        if self.opacity_min.is_some() || self.opacity_max.is_some() {
            let pct = (n.opacity as f64) * 100.0;
            checks.push(within(pct, self.opacity_min, self.opacity_max, OPACITY_EPS));
        }
        if let Some(mode) = self.blend_mode {
            checks.push(n.blend == mode);
        }
    }

    fn check_meta(&self, place: Place, n: &Node, checks: &mut Vec<bool>) {
        if self.min_points.is_some() || self.max_points.is_some() {
            let ok = n
                .path_data()
                .map(|p| p.anchor_count())
                .is_some_and(|c| self.min_points.is_none_or(|m| c >= m) && self.max_points.is_none_or(|m| c <= m));
            checks.push(ok);
        }
        if let Some(style_q) = &self.graphic_style {
            checks.push(graphic_style_name(place.doc, n).is_some_and(|name| same_name(name.trim(), style_q)));
        }
        if let Some(steps) = self.blend_steps {
            checks.push(matches!(&n.kind, NodeKind::Blend { spec, .. } if spec.spacing == BlendSpacing::Steps(steps)));
        }
        if let Some(sym_q) = &self.symbol {
            checks.push(matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if same_name(symbol.trim(), sym_q)));
        }
        if let Some(img_q) = &self.image {
            let ok =
                matches!(&n.kind, NodeKind::Image(img) if note_matches(image_label(img, place.path), img_q, self.case_sensitive, self.whole_word));
            checks.push(ok);
        }
        if let Some(name) = &self.name {
            checks.push(note_matches(n.name.as_deref().unwrap_or(""), name, self.case_sensitive, self.whole_word));
        }
        if let Some(note) = &self.note {
            let actual = n.extras().attrs.as_deref().map_or("", |a| a.note.as_str());
            checks.push(note_matches(actual, note, self.case_sensitive, self.whole_word));
        }
    }
}

struct ReplaceSpec {
    fill_color: Option<PaintFilter>,
    stroke_color: Option<PaintFilter>,
    color: Option<PaintFilter>,
    /// The paints that `color` replaces; `None` for those that the color filters name.
    color_target: Option<ColorTarget>,
    stroke_width: Option<f64>,
    stroke_cap: Option<LineCap>,
    stroke_join: Option<LineJoin>,
    opacity: Option<f64>,
    blend_mode: Option<BlendMode>,
    font_family: Option<String>,
    font_style: Option<String>,
    font_size: Option<f64>,
    blend_steps: Option<u32>,
    simplify_tolerance: Option<f64>,
    rotate_deg: Option<f64>,
    scale_x: Option<f64>,
    scale_y: Option<f64>,
    name: Option<String>,
    note: Option<String>,
    remove: RemoveAction,
}

impl ReplaceSpec {
    /// Whether it changes anything besides what `remove` names.
    fn replaces(&self) -> bool {
        self.fill_color.is_some()
            || self.stroke_color.is_some()
            || self.color.is_some()
            || self.stroke_width.is_some()
            || self.stroke_cap.is_some()
            || self.stroke_join.is_some()
            || self.opacity.is_some()
            || self.blend_mode.is_some()
            || self.font_family.is_some()
            || self.font_style.is_some()
            || self.font_size.is_some()
            || self.blend_steps.is_some()
            || self.simplify_tolerance.is_some()
            || self.rotate_deg.is_some()
            || self.scale_x.is_some()
            || self.scale_y.is_some()
            || self.name.is_some()
            || self.note.is_some()
    }

    /// Whether `remove` removes whole objects.
    fn removes_objects(&self) -> bool {
        matches!(self.remove, RemoveAction::Objects | RemoveAction::Invisible)
    }

    fn has_transform(&self) -> bool {
        let rot = self.rotate_deg.unwrap_or(0.0);
        let sx = self.scale_x.map_or(1.0, |v| v / 100.0);
        let sy = self.scale_y.map_or(1.0, |v| v / 100.0);
        rot.abs() >= 1e-9 || (sx - 1.0).abs() >= 1e-9 || (sy - 1.0).abs() >= 1e-9
    }
}

/// Whether `value` is from `min` to `max`, those given, with `slack` for rounding.
fn within(value: f64, min: Option<f64>, max: Option<f64>, slack: f64) -> bool {
    min.is_none_or(|m| value + slack >= m) && max.is_none_or(|m| value <= m + slack)
}

/// Whether a missing fill or stroke can match and take new paint.
fn takes_paint(n: &Node, object_type: Option<ObjectTypeFilter>) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) || (object_type.is_some() && !n.is_guide())
}

fn graphic_style_name<'a>(doc: &'a Document, n: &Node) -> Option<&'a str> {
    let id = n.extras().graphic_style?;
    doc.graphic_styles.iter().find(|s| s.id == id).map(|s| s.name.as_str())
}

/// The path of the linked file of `img`, in the document at `path`, or its file name alone when the caller asking now may
/// not read it; the key of an embedded image.
fn image_label<'a>(img: &'a vectorcraft_doc::ImageObject, path: Option<&str>) -> &'a str {
    match img.link.as_ref().filter(|link| !link.path.is_empty()) {
        Some(link) if super::links::path_shown(&link.path, path) => &link.path,
        Some(link) => link.name(),
        None => &img.key,
    }
}

/// Whether a fill and a stroke of `n`, an object that is not type, overprint.
fn overprint_flags(n: &Node) -> (bool, bool) {
    let f = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(l) if l.overprint));
    let s = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(l) if l.overprint));
    (f, s)
}

fn node_has_visible_paint_or_effects(n: &Node) -> bool {
    let any_visible_stroke = n.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none()));
    n.appearance.has_visible_fill() || any_visible_stroke || !n.appearance.effects.is_empty()
}

/// Whether `n` is a clipping path, or a part of the compound path or the group that is one.
fn is_active_clip_geometry(doc: &Document, n: &Node) -> bool {
    let mut cur = n.id;
    let mut cur_node = n;
    loop {
        if cur_node.is_clipping_path() {
            return true;
        }
        let Some(parent_id) = doc.parent_of(cur) else { return false };
        let Some(parent) = doc.node(parent_id) else { return false };
        if let Some(idx) = parent.clipping_path_index()
            && parent.children().and_then(|c| c.get(idx)).is_some_and(|clip| clip.id == cur)
        {
            return true;
        }
        if matches!(parent.kind, NodeKind::Compound { .. } | NodeKind::Group { .. }) {
            cur = parent_id;
            cur_node = parent;
        } else {
            return false;
        }
    }
}

fn has_painted_ancestor(doc: &Document, n: &Node) -> bool {
    let mut cur = n.id;
    while let Some(parent_id) = doc.parent_of(cur) {
        let Some(parent) = doc.node(parent_id) else { break };
        if matches!(parent.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Compound { .. })
            && node_has_visible_paint_or_effects(parent)
        {
            return true;
        }
        cur = parent_id;
    }
    false
}

/// Whether removing `n` leaves the artwork as it looks. `blends` is that of [`makes_visible_steps`].
fn is_effectively_invisible(doc: &Document, n: &Node, blends: &mut HashMap<NodeId, bool>) -> bool {
    if is_active_clip_geometry(doc, n) {
        return false;
    }
    let shows_nothing = match &n.kind {
        _ if n.opacity <= 0.0 => true,
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => !node_has_visible_paint_or_effects(n) && !has_painted_ancestor(doc, n),
        _ => false,
    };
    shows_nothing && !makes_visible_steps(doc, n, blends)
}

/// Whether `n` is a key, or a part of one, of a blend whose steps can show ([`steps_can_show`]). `blends` keeps the
/// answers for the blends looked at.
fn makes_visible_steps(doc: &Document, n: &Node, blends: &mut HashMap<NodeId, bool>) -> bool {
    let mut cur = n.id;
    while let Some(parent) = doc.parent_of(cur).and_then(|id| doc.node(id)) {
        if matches!(parent.kind, NodeKind::Blend { .. }) && *blends.entry(parent.id).or_insert_with(|| steps_can_show(doc, parent)) {
            return true;
        }
        cur = parent.id;
    }
    false
}

/// Whether `blend` can draw steps, now or once one of more than two keys is gone. A step mixes the opacity and the paints
/// of two keys, so it can show beside a key that does not.
fn steps_can_show(doc: &Document, blend: &Node) -> bool {
    fn holds_paint(n: &Node) -> bool {
        node_has_visible_paint_or_effects(n)
            || match n.children() {
                Some(children) => children.iter().any(|child| holds_paint(child)),
                None => !matches!(n.kind, NodeKind::Path { .. }),
            }
    }

    let NodeKind::Blend { children: keys, spec } = &blend.kind else { return false };
    blend.opacity > 0.0
        && keys.iter().any(|key| key.opacity > 0.0)
        && (holds_paint(blend) || has_painted_ancestor(doc, blend))
        && (keys.len() > 2 || blend_steps(keys, spec).iter().any(|steps| *steps > 0))
}

/// What locks art besides a lock on what holds it.
struct Locks<'a> {
    /// The locked artboards; `None` in isolation, where the art on them can be edited.
    boards: Option<LockedArtboards<'a>>,
    /// Lock Guides, which locks the paths made into guides too.
    guides: bool,
}

impl<'a> Locks<'a> {
    /// The locks of `doc` with the object `isolation` isolated and Lock Guides `guides`.
    fn new(doc: &'a Document, isolation: Option<NodeId>, guides: bool) -> Self {
        Locks { boards: isolation.is_none().then(|| doc.locked_artboards()), guides }
    }

    /// Whether `n` is a guide path that Lock Guides locks.
    fn guide(&self, n: &Node) -> bool {
        self.guides && matches!(n.kind, NodeKind::Path { guide: true, .. })
    }

    /// Whether `n` itself is locked, on a locked artboard or a template layer.
    fn holds(&self, n: &Node) -> bool {
        n.locked || n.is_template() || self.guide(n) || self.boards.as_ref().is_some_and(|boards| boards.holds_id(n.id))
    }
}

fn has_protected_descendant(n: &Node, locks: &Locks) -> bool {
    n.children().into_iter().flatten().any(|child| !child.visible || locks.holds(child) || has_protected_descendant(child, locks))
}

fn parse_paint_filter(s: &Session, p: &Value, key: &str, cmd: &str) -> Result<Option<PaintFilter>> {
    let Some(v) = super::given(p, key) else { return Ok(None) };
    if v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("none")) {
        return Ok(Some(PaintFilter::None));
    }
    if v.get("swatch").is_some() {
        return parse_swatch_filter(s, v, key, cmd).map(Some);
    }
    super::paint::check_tint(v, cmd)?;
    let c = color_value(v).ok_or_else(|| bad(cmd, format!("`{key}`: not a color: {v}")))?;
    Ok(Some(PaintFilter::Color(c)))
}

/// The paint of the color swatch that `v`, `{swatch, tint?}`, names, as `paint.setFill` applies it.
fn parse_swatch_filter(s: &Session, v: &Value, key: &str, cmd: &str) -> Result<PaintFilter> {
    if let Some(other) = v.as_object().and_then(|o| o.keys().find(|k| !matches!(k.as_str(), "swatch" | "tint"))) {
        return Err(bad(cmd, format!("`{key}`: a swatch takes `swatch` and `tint`, not `{other}`")));
    }
    let name = v["swatch"].as_str().ok_or_else(|| bad(cmd, format!("`{key}`: `swatch` must be a string")))?;
    let tint = parse_opt_f64(v, "tint", cmd)?;
    if tint.is_some_and(|t| !(0.0..=100.0).contains(&t)) {
        return Err(bad(cmd, format!("`{key}`: `tint` must be from 0 to 100")));
    }
    let tint = tint.map(|t| (t / 100.0) as f32);
    let paint = super::paint::swatch_solid(&s.doc()?.doc, name, tint).map_err(|e| bad(cmd, format!("`{key}`: {e}")))?;
    Ok(match paint {
        Paint::Solid { color, swatch: None, .. } => PaintFilter::Color(color),
        linked => PaintFilter::Swatch(linked),
    })
}

/// A paint that `art.replace` writes: a color given in RGB takes the document's color model, as
/// `paint.setFill` stores it, and a swatch keeps its own.
fn parse_new_paint(s: &Session, p: &Value, key: &str, cmd: &str) -> Result<Option<PaintFilter>> {
    Ok(match parse_paint_filter(s, p, key, cmd)? {
        Some(PaintFilter::Color(c)) if p[key].get("swatch").is_none() => Some(PaintFilter::Color(super::paint::new_color(s, &Value::Null, c))),
        given => given,
    })
}

/// The text `p` gives for `key`, without the spaces around it. An empty one is an error: a filter that is left out
/// matches everything.
fn parse_non_empty_text(p: &Value, key: &str, cmd: &str) -> Result<Option<String>> {
    match text_param(p, key, cmd)?.map(str::trim) {
        Some("") => Err(bad(cmd, format!("`{key}` is empty"))),
        text => Ok(text.map(str::to_string)),
    }
}

/// The value that `p` names for `key` in `options`; `None` when it is left out or names an option without a value
/// (`any`, `none`). Any other value is an error.
fn parse_choice<T: Copy>(p: &Value, key: &str, options: &[(&str, Option<T>)], cmd: &str) -> Result<Option<T>> {
    let Some(given) = text_param(p, key, cmd)? else { return Ok(None) };
    match options.iter().find(|(name, _)| *name == given) {
        Some((_, value)) => Ok(*value),
        None => Err(bad(cmd, format!("unknown `{key}`: \"{given}\""))),
    }
}

fn parse_opt_f64(p: &Value, key: &str, cmd: &str) -> Result<Option<f64>> {
    let Some(v) = super::given(p, key) else { return Ok(None) };
    let n = v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| bad(cmd, format!("`{key}` must be a finite number")))?;
    Ok(Some(n))
}

fn parse_opt_usize(p: &Value, key: &str, cmd: &str) -> Result<Option<usize>> {
    let Some(v) = super::given(p, key) else { return Ok(None) };
    let n = v.as_u64().ok_or_else(|| bad(cmd, format!("`{key}` must be a non-negative integer")))?;
    Ok(Some(usize::try_from(n).map_err(|_| bad(cmd, format!("`{key}` is too large")))?))
}

fn parse_opt_u32(p: &Value, key: &str, cmd: &str) -> Result<Option<u32>> {
    let Some(v) = super::given(p, key) else { return Ok(None) };
    let n = v.as_u64().ok_or_else(|| bad(cmd, format!("`{key}` must be a non-negative integer")))?;
    Ok(Some(u32::try_from(n).map_err(|_| bad(cmd, format!("`{key}` is too large")))?))
}

const CAPS: [(&str, Option<LineCap>); 3] = [("butt", Some(LineCap::Butt)), ("round", Some(LineCap::Round)), ("square", Some(LineCap::Square))];

const JOINS: [(&str, Option<LineJoin>); 3] = [("miter", Some(LineJoin::Miter)), ("round", Some(LineJoin::Round)), ("bevel", Some(LineJoin::Bevel))];

const OVERPRINTS: [(&str, Option<OverprintFilter>); 5] = [
    ("any", None),
    ("fill", Some(OverprintFilter::Fill)),
    ("stroke", Some(OverprintFilter::Stroke)),
    ("either", Some(OverprintFilter::Either)),
    ("none", Some(OverprintFilter::None)),
];

/// The last one is for a stroke only.
const PAINT_KINDS: [(&str, Option<PaintKindFilter>); 6] = [
    ("any", None),
    ("none", Some(PaintKindFilter::None)),
    ("solid", Some(PaintKindFilter::Solid)),
    ("gradient", Some(PaintKindFilter::Gradient)),
    ("pattern", Some(PaintKindFilter::Pattern)),
    ("dashed", Some(PaintKindFilter::Dashed)),
];

const OBJECT_TYPES: [(&str, Option<ObjectTypeFilter>); 13] = [
    ("any", None),
    ("path", Some(ObjectTypeFilter::Path)),
    ("openPath", Some(ObjectTypeFilter::OpenPath)),
    ("closedPath", Some(ObjectTypeFilter::ClosedPath)),
    ("strayPoint", Some(ObjectTypeFilter::StrayPoint)),
    ("compound", Some(ObjectTypeFilter::Compound)),
    ("group", Some(ObjectTypeFilter::Group)),
    ("clippingMask", Some(ObjectTypeFilter::ClippingMask)),
    ("text", Some(ObjectTypeFilter::Text)),
    ("image", Some(ObjectTypeFilter::Image)),
    ("symbol", Some(ObjectTypeFilter::Symbol)),
    ("blend", Some(ObjectTypeFilter::Blend)),
    ("envelope", Some(ObjectTypeFilter::Envelope)),
];

const REMOVALS: [(&str, Option<RemoveAction>); 7] = [
    ("none", None),
    ("objects", Some(RemoveAction::Objects)),
    ("invisible", Some(RemoveAction::Invisible)),
    ("fill", Some(RemoveAction::Fill)),
    ("stroke", Some(RemoveAction::Stroke)),
    ("effects", Some(RemoveAction::Effects)),
    ("overprint", Some(RemoveAction::Overprint)),
];

const COLOR_TARGETS: [(&str, Option<ColorTarget>); 3] =
    [("both", Some(ColorTarget::Both)), ("fill", Some(ColorTarget::Fill)), ("stroke", Some(ColorTarget::Stroke))];

/// The cap or join filter `key`, which also takes `any`.
fn parse_stroke_filter<T: Copy>(p: &Value, key: &str, options: &[(&str, Option<T>)], cmd: &str) -> Result<Option<T>> {
    if text_param(p, key, cmd)? == Some("any") { Ok(None) } else { parse_choice(p, key, options, cmd) }
}

/// The blend mode that `p` names for `key`, by its name in any letter case.
fn parse_blend_mode(p: &Value, key: &str, cmd: &str) -> Result<Option<BlendMode>> {
    let Some(given) = text_param(p, key, cmd)? else { return Ok(None) };
    BlendMode::parse(given).map(Some).ok_or_else(|| bad(cmd, format!("unknown `{key}`: \"{given}\"")))
}

/// What `art.find` does with the matches.
fn parse_select_mode(p: &Value, cmd: &str) -> Result<SelectMode> {
    let modes = [
        ("preview", Some(SelectMode::Preview)),
        ("replace", Some(SelectMode::Replace)),
        ("add", Some(SelectMode::Add)),
        ("remove", Some(SelectMode::Remove)),
        ("intersect", Some(SelectMode::Intersect)),
    ];
    Ok(parse_choice(p, "mode", &modes, cmd)?.unwrap_or(SelectMode::Preview))
}

fn parse_scope(p: &Value, cmd: &str) -> Result<Scope> {
    let board = parse_opt_usize(p, "artboard", cmd)?;
    let scope = match text_param(p, "scope", cmd)?.unwrap_or("document") {
        "document" => Scope::Document,
        "selection" => Scope::Selection,
        "artboard" => return Ok(Scope::Artboard(board.unwrap_or(0))),
        other => return Err(bad(cmd, format!("unknown `scope`: \"{other}\""))),
    };
    if board.is_some() {
        return Err(bad(cmd, "`artboard` needs the scope \"artboard\""));
    }
    Ok(scope)
}

fn parse_query(s: &Session, p: &Value, color_mode: ColorMode, cmd: &str) -> Result<Query> {
    let scope = parse_scope(p, cmd)?;
    let combinators = [("all", Some(MatchCombinator::All)), ("any", Some(MatchCombinator::Any))];
    let combinator = parse_choice(p, "match", &combinators, cmd)?.unwrap_or(MatchCombinator::All);
    let max_tol = color_tolerance_max(color_mode);
    let tolerance = parse_opt_f64(p, "tolerance", cmd)?.unwrap_or(0.0);
    if tolerance < 0.0 || tolerance > max_tol {
        return Err(bad(cmd, format!("`tolerance` must be from 0 to {max_tol}")));
    }
    let stroke_min = parse_opt_f64(p, "strokeMin", cmd)?;
    let stroke_max = parse_opt_f64(p, "strokeMax", cmd)?;
    if stroke_min.is_some_and(|v| v < 0.0) || stroke_max.is_some_and(|v| v < 0.0) {
        return Err(bad(cmd, "stroke width bounds must be non-negative"));
    }
    let opacity_min = parse_opt_f64(p, "opacityMin", cmd)?;
    let opacity_max = parse_opt_f64(p, "opacityMax", cmd)?;
    for (k, v) in [("opacityMin", opacity_min), ("opacityMax", opacity_max)] {
        if v.is_some_and(|n| !(0.0..=100.0).contains(&n)) {
            return Err(bad(cmd, format!("`{k}` must be from 0 to 100")));
        }
    }
    let font_size_min = parse_opt_f64(p, "fontSizeMin", cmd)?;
    let font_size_max = parse_opt_f64(p, "fontSizeMax", cmd)?;
    if font_size_min.is_some_and(|v| v < 0.0) || font_size_max.is_some_and(|v| v < 0.0) {
        return Err(bad(cmd, "font size bounds must be non-negative"));
    }
    Ok(Query {
        scope,
        combinator,
        hidden_layers: switch_or(p, "hiddenLayers", false, cmd)?,
        locked_layers: switch_or(p, "lockedLayers", false, cmd)?,
        include_tints: switch_or(p, "includeTints", true, cmd)?,
        tolerance,
        fill_color: parse_paint_filter(s, p, "fillColor", cmd)?,
        stroke_color: parse_paint_filter(s, p, "strokeColor", cmd)?,
        any_color: parse_paint_filter(s, p, "anyColor", cmd)?,
        fill_type: parse_choice(p, "fillType", &PAINT_KINDS[..5], cmd)?,
        stroke_type: parse_choice(p, "strokeType", &PAINT_KINDS, cmd)?,
        stroke_min,
        stroke_max,
        stroke_cap: parse_stroke_filter(p, "strokeCap", &CAPS, cmd)?,
        stroke_join: parse_stroke_filter(p, "strokeJoin", &JOINS, cmd)?,
        opacity_min,
        opacity_max,
        blend_mode: parse_blend_mode(p, "blendMode", cmd)?,
        object_type: parse_choice(p, "objectType", &OBJECT_TYPES, cmd)?,
        min_points: parse_opt_usize(p, "minPoints", cmd)?,
        max_points: parse_opt_usize(p, "maxPoints", cmd)?,
        font_family: parse_non_empty_text(p, "fontFamily", cmd)?,
        font_style: parse_non_empty_text(p, "fontStyle", cmd)?,
        font_size_min,
        font_size_max,
        graphic_style: parse_non_empty_text(p, "graphicStyle", cmd)?,
        overprint: parse_choice(p, "overprint", &OVERPRINTS, cmd)?,
        blend_steps: parse_opt_u32(p, "blendSteps", cmd)?,
        symbol: parse_non_empty_text(p, "symbol", cmd)?,
        image: parse_non_empty_text(p, "image", cmd)?,
        name: parse_non_empty_text(p, "name", cmd)?,
        note: parse_non_empty_text(p, "note", cmd)?,
        case_sensitive: switch_or(p, "caseSensitive", false, cmd)?,
        whole_word: switch_or(p, "wholeWord", false, cmd)?,
    })
}

fn parse_replace(s: &Session, p: &Value, cmd: &str) -> Result<ReplaceSpec> {
    let stroke_width = parse_opt_f64(p, "replaceStrokeWidth", cmd)?;
    if stroke_width.is_some_and(|v| !(0.0..=1000.0).contains(&v)) {
        return Err(bad(cmd, "`replaceStrokeWidth` must be from 0 to 1000"));
    }
    let opacity = parse_opt_f64(p, "replaceOpacity", cmd)?;
    if opacity.is_some_and(|v| !(0.0..=100.0).contains(&v)) {
        return Err(bad(cmd, "`replaceOpacity` must be from 0 to 100"));
    }
    let font_size = parse_opt_f64(p, "replaceFontSize", cmd)?;
    let (smallest, largest) = TYPE_SIZES;
    if font_size.is_some_and(|v| !(smallest..=largest).contains(&v)) {
        return Err(bad(cmd, format!("`replaceFontSize` must be from {smallest} to {largest}")));
    }
    let blend_steps = parse_opt_u32(p, "replaceBlendSteps", cmd)?;
    if blend_steps.is_some_and(|v| v == 0 || v > 1000) {
        return Err(bad(cmd, "`replaceBlendSteps` must be from 1 to 1000"));
    }
    let simplify_tolerance = parse_opt_f64(p, "simplifyTolerance", cmd)?;
    if simplify_tolerance.is_some_and(|v| !(1e-4..=1e4).contains(&v)) {
        return Err(bad(cmd, "`simplifyTolerance` must be from 0.0001 to 10000"));
    }
    let scale_x = parse_opt_f64(p, "scaleX", cmd)?;
    let scale_y = parse_opt_f64(p, "scaleY", cmd)?;
    for (k, v) in [("scaleX", scale_x), ("scaleY", scale_y)] {
        if v.is_some_and(|n| n <= 0.0) {
            return Err(bad(cmd, format!("`{k}` must be positive")));
        }
    }
    Ok(ReplaceSpec {
        fill_color: parse_new_paint(s, p, "replaceFillColor", cmd)?,
        stroke_color: parse_new_paint(s, p, "replaceStrokeColor", cmd)?,
        color: parse_new_paint(s, p, "replaceColor", cmd)?,
        color_target: parse_choice(p, "colorTarget", &COLOR_TARGETS, cmd)?,
        stroke_width,
        stroke_cap: parse_choice(p, "replaceStrokeCap", &CAPS, cmd)?,
        stroke_join: parse_choice(p, "replaceStrokeJoin", &JOINS, cmd)?,
        opacity,
        blend_mode: parse_blend_mode(p, "replaceBlendMode", cmd)?,
        font_family: parse_non_empty_text(p, "replaceFontFamily", cmd)?,
        font_style: parse_non_empty_text(p, "replaceFontStyle", cmd)?,
        font_size,
        blend_steps,
        simplify_tolerance,
        rotate_deg: parse_opt_f64(p, "rotateDeg", cmd)?,
        scale_x,
        scale_y,
        name: text_param(p, "replaceName", cmd)?.map(str::to_string),
        note: text_param(p, "replaceNote", cmd)?.map(str::to_string),
        remove: parse_choice(p, "remove", &REMOVALS, cmd)?.unwrap_or(RemoveAction::None),
    })
}

fn paint_matches(actual: &Paint, filter: &PaintFilter, tolerance: f64, include_tints: bool, mode: ColorMode) -> bool {
    match filter {
        PaintFilter::None => actual.is_none(),
        PaintFilter::Color(target) => {
            let Some(color) = actual.color() else { return false };
            let tint_ok = include_tints || !matches!(actual, Paint::Solid { tint, .. } if (*tint - 1.0).abs() >= 1e-4);
            tint_ok && (reads_as(color, *target) || tolerance > 0.0 && similar_paint(actual, &Paint::solid(*target), tolerance, mode))
        }
        // Only the art linked to the swatch: a tolerance would add unlinked art and other swatches.
        PaintFilter::Swatch(target) => same_paint(actual, target, !include_tints),
    }
}

/// Whether `a` and `b` are one color: by their own components when both are in one model other than
/// RGB, so two inks that look alike on screen stay apart, and else by the `#rrggbb` they show.
fn reads_as(a: Color, b: Color) -> bool {
    let own = !matches!(a, Color::Rgb { .. }) && std::mem::discriminant(&a) == std::mem::discriminant(&b);
    if own { ColorKey::of(&a) == ColorKey::of(&b) } else { a.to_hex() == b.to_hex() }
}

fn paint_kind_matches(actual: &Paint, kind: PaintKindFilter, dashed: bool) -> bool {
    match kind {
        PaintKindFilter::None => actual.is_none(),
        PaintKindFilter::Solid => matches!(actual, Paint::Solid { .. }),
        PaintKindFilter::Gradient => matches!(actual, Paint::Gradient(_)),
        PaintKindFilter::Pattern => matches!(actual, Paint::Pattern { .. }),
        PaintKindFilter::Dashed => !actual.is_none() && dashed,
    }
}

fn object_type_matches(n: &Node, kind: ObjectTypeFilter) -> bool {
    match kind {
        ObjectTypeFilter::Path => matches!(n.kind, NodeKind::Path { guide: false, .. }),
        ObjectTypeFilter::OpenPath => matches!(n.kind, NodeKind::Path { guide: false, .. }) && n.path_data().is_some_and(|p| !p.is_closed()),
        ObjectTypeFilter::ClosedPath => matches!(n.kind, NodeKind::Path { guide: false, .. }) && n.path_data().is_some_and(|p| p.is_closed()),
        ObjectTypeFilter::StrayPoint => n.path_data().is_some_and(|p| p.anchor_count() == 1),
        ObjectTypeFilter::Compound => matches!(n.kind, NodeKind::Compound { .. }),
        ObjectTypeFilter::Group => matches!(n.kind, NodeKind::Group { .. }),
        ObjectTypeFilter::ClippingMask => n.is_clipping_path(),
        ObjectTypeFilter::Text => matches!(n.kind, NodeKind::Text(_)),
        ObjectTypeFilter::Image => matches!(n.kind, NodeKind::Image(_)),
        ObjectTypeFilter::Symbol => matches!(n.kind, NodeKind::SymbolInstance { .. }),
        ObjectTypeFilter::Blend => matches!(n.kind, NodeKind::Blend { .. }),
        ObjectTypeFilter::Envelope => matches!(n.kind, NodeKind::Envelope { .. }),
    }
}

fn is_art_object(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Layer { .. }) && !n.is_ruler_guide()
}

/// An object that a search found.
struct Hit {
    id: NodeId,
    hidden: bool,
    locked: bool,
    /// For type, whether each of its runs matches.
    runs: Vec<bool>,
}

/// Where a search looks besides what its query says.
struct Reach<'a> {
    place: Place<'a>,
    /// The isolated object.
    isolation: Option<NodeId>,
    selection: &'a [NodeId],
    /// Lock Guides.
    guides_locked: bool,
}

/// The objects that `query` finds, in paint order.
fn hits(reach: &Reach, query: &Query, cmd: &str) -> Result<Vec<Hit>> {
    let doc = reach.place.doc;
    Ok(collect_candidates(reach, query, cmd)?
        .into_iter()
        .filter_map(|(id, hidden, locked)| Some(Hit { id, hidden, locked, runs: query.hit(reach.place, doc.node(id)?)? }))
        .collect())
}

/// What a search reads of the document `st` of `s`.
fn reach_of<'a>(s: &Session, st: &'a crate::DocState) -> Reach<'a> {
    Reach {
        place: Place { doc: &st.doc, path: super::links::LinkBase::of(st).doc },
        isolation: st.isolation,
        selection: &st.selection.objects,
        guides_locked: s.menu.guides_locked,
    }
}

/// Collect candidate nodes in paint order, along with flags for whether the node is effectively
/// hidden or locked (including artboard and guide locks and isolation boundaries).
fn collect_candidates(reach: &Reach, query: &Query, cmd: &str) -> Result<Vec<(NodeId, bool, bool)>> {
    let (doc, iso, selection) = (reach.place.doc, reach.isolation, reach.selection);
    let artboard_rect = match query.scope {
        Scope::Artboard(idx) => {
            let ab = doc.artboards.get(idx).ok_or_else(|| bad(cmd, format!("no artboard at index {idx}")))?;
            Some(ab.rect)
        }
        Scope::Document | Scope::Selection => None,
    };
    let symbols = doc.symbol_boxes();
    let locks = Locks::new(doc, iso, reach.guides_locked);
    let in_scope = |n: &Node| -> bool {
        match artboard_rect {
            Some(rect) => on_artboard(n, &symbols, rect),
            None => true,
        }
    };
    let mut out = Vec::new();
    match query.scope {
        Scope::Selection => {
            let sel: HashSet<NodeId> = selection.iter().copied().collect();
            // The parts of a compound path are objects of their own only while it is isolated.
            let open: HashSet<NodeId> = iso.and_then(|id| doc.ancestry(id)).into_iter().flatten().collect();
            let mut visit = |n: &Node, hidden: bool, locked: bool, under_sel: bool| {
                let is_sel = under_sel || sel.contains(&n.id);
                if is_sel && is_art_object(n) && (!hidden || query.hidden_layers) && (!locked || query.locked_layers) {
                    out.push((n.id, hidden, locked));
                }
            };
            fn walk_sel(
                n: &Node,
                hidden_anc: bool,
                locked_anc: bool,
                under_sel: bool,
                (sel, open): (&HashSet<NodeId>, &HashSet<NodeId>),
                locks: &Locks,
                visit: &mut impl FnMut(&Node, bool, bool, bool),
            ) {
                let hidden = hidden_anc || !n.visible;
                let locked = locked_anc || locks.holds(n);
                let is_sel = under_sel || sel.contains(&n.id);
                visit(n, hidden, locked, is_sel);
                if !matches!(n.kind, NodeKind::Compound { .. }) || open.contains(&n.id) {
                    for c in n.children().into_iter().flatten() {
                        walk_sel(c, hidden, locked, is_sel, (sel, open), locks, visit);
                    }
                }
            }
            for layer in &doc.layers {
                walk_sel(layer, false, false, false, (&sel, &open), &locks, &mut visit);
            }
        }
        Scope::Document | Scope::Artboard(_) => {
            if !query.hidden_layers && !query.locked_layers {
                walk_selectable(doc, iso, |n| {
                    if is_art_object(n) && !locks.guide(n) && in_scope(n) {
                        out.push((n.id, false, false));
                    }
                    !matches!(n.kind, NodeKind::Compound { .. })
                });
            } else {
                fn walk_all(
                    n: &Node,
                    hidden_anc: bool,
                    locked_anc: bool,
                    query: &Query,
                    locks: &Locks,
                    in_scope: &impl Fn(&Node) -> bool,
                    out: &mut Vec<(NodeId, bool, bool)>,
                ) {
                    let hidden = hidden_anc || !n.visible;
                    let locked = locked_anc || locks.holds(n);
                    if (hidden && !query.hidden_layers) || (locked && !query.locked_layers) {
                        return;
                    }
                    if is_art_object(n) && in_scope(n) {
                        out.push((n.id, hidden, locked));
                    }
                    if !matches!(n.kind, NodeKind::Compound { .. }) {
                        for c in n.children().into_iter().flatten() {
                            walk_all(c, hidden, locked, query, locks, in_scope, out);
                        }
                    }
                }
                if let Some(iso_id) = iso {
                    if let Some(anc) = doc.ancestry(iso_id)
                        && let Some(root) = doc.node(iso_id)
                    {
                        let mut hidden_anc = false;
                        let mut locked_anc = false;
                        for &aid in anc.iter().take(anc.len().saturating_sub(1)) {
                            if let Some(a) = doc.node(aid) {
                                hidden_anc |= !a.visible;
                                locked_anc |= a.locked || a.is_template();
                            }
                        }
                        if root.is_container() {
                            for c in root.children().into_iter().flatten() {
                                walk_all(c, hidden_anc || !root.visible, locked_anc || locks.holds(root), query, &locks, &in_scope, &mut out);
                            }
                        } else {
                            walk_all(root, hidden_anc, locked_anc, query, &locks, &in_scope, &mut out);
                        }
                    }
                } else {
                    for layer in &doc.layers {
                        walk_all(layer, false, false, query, &locks, &in_scope, &mut out);
                    }
                }
            }
        }
    }
    Ok(out)
}

fn find(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "art.find";
    let mode = parse_select_mode(p, C)?;
    let found = search(s, p, C)?;
    let count = found.len();
    if mode == SelectMode::Preview {
        let ids: Vec<u64> = found.iter().map(|hit| hit.id.0).collect();
        return Ok(json!({ "count": count, "ids": ids }));
    }
    let st = s.doc()?;
    let existing = &st.selection.objects;
    let mut left_out = json!({ "locked": 0, "hidden": 0 });
    let next: Vec<NodeId> = match mode {
        SelectMode::Remove => without_found(&st.doc, &st.selection, &found),
        SelectMode::Intersect => {
            let (kept, unselected) = found_in_selection(&st.doc, existing, &found);
            left_out = not_selected(unselected);
            kept
        }
        SelectMode::Preview | SelectMode::Replace | SelectMode::Add => {
            left_out = not_selected(&found);
            let kept: &[NodeId] = if mode == SelectMode::Add { existing } else { &[] };
            let free = found.iter().filter(|hit| !hit.locked && !hit.hidden).map(|hit| hit.id);
            outermost(&st.doc, kept.iter().copied().chain(free))
        }
    };
    if mode == SelectMode::Replace {
        select_and_remember(s, C, p, next)?;
    } else {
        select_whole(s, next)?;
    }
    s.journal_query();
    let committed: Vec<u64> = s.doc()?.selection.objects.iter().map(|id| id.0).collect();
    Ok(json!({ "count": committed.len(), "matched": count, "ids": committed, "notSelected": left_out }))
}

/// How many of `hits`, which a search leaves unselected, are locked, and how many of the others are hidden.
fn not_selected<'a>(hits: impl IntoIterator<Item = &'a Hit>) -> Value {
    let (mut locked, mut hidden) = (0, 0);
    for hit in hits {
        if hit.locked {
            locked += 1;
        } else if hit.hidden {
            hidden += 1;
        }
    }
    json!({ "locked": locked, "hidden": hidden })
}

/// The objects of `selection` without those `found`. A selected object that holds a match gives way to the other objects in
/// it, as in `select.remove`, unless the match is locked or hidden.
fn without_found(doc: &Document, selection: &Selection, found: &[Hit]) -> Vec<NodeId> {
    let drop: HashSet<NodeId> = found.iter().map(|hit| hit.id).collect();
    let mut rest = selection.clone();
    rest.remove_all(drop.iter().copied());
    let selected: HashSet<NodeId> = rest.objects.iter().copied().collect();
    // A match inside another one that leaves the selection goes with it.
    let inside = found.iter().filter(|hit| !hit.locked && !hit.hidden).map(|hit| hit.id).filter(|id| {
        let around = doc.ancestry(*id).unwrap_or_default();
        let mut holders = around.iter().filter(|a| *a != id).skip_while(|a| !selected.contains(a));
        holders.next().is_some() && !holders.any(|a| drop.contains(a))
    });
    rest.expand_to_each(doc, inside);
    rest.remove_all(drop);
    rest.objects
}

/// The objects `found` that are among the objects `selected` or inside them, in the order of `selected`, and the locked and
/// hidden matches inside them, which are left out.
fn found_in_selection<'a>(doc: &Document, selected: &[NodeId], found: &'a [Hit]) -> (Vec<NodeId>, Vec<&'a Hit>) {
    let holders: HashSet<NodeId> = selected.iter().copied().collect();
    let mut inside: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    let mut left_out = Vec::new();
    for hit in found {
        if holders.contains(&hit.id) {
            inside.entry(hit.id).or_default().push(hit.id);
        } else if let Some(holder) = doc.ancestry(hit.id).into_iter().flatten().find(|a| holders.contains(a)) {
            if hit.locked || hit.hidden {
                left_out.push(hit);
            } else {
                inside.entry(holder).or_default().push(hit.id);
            }
        }
    }
    let kept = selected.iter().filter_map(|id| inside.remove(id)).flatten();
    (outermost(doc, kept), left_out)
}

/// The stroke width of `n` as [`matching_art`] compares it: of type, the width that the stroke of its first run is drawn
/// with.
pub fn stroke_width_shown(n: &Node) -> f64 {
    match &n.kind {
        NodeKind::Text(t) => t.runs.first().map_or(0.0, |r| Look::run(n, t, &r.style).width),
        _ => n.appearance.stroke_width(),
    }
}

/// `ids`, each once, without the objects inside another of them.
fn outermost(doc: &Document, ids: impl Iterator<Item = NodeId>) -> Vec<NodeId> {
    let mut seen = HashSet::new();
    let ids: Vec<NodeId> = ids.filter(|id| seen.insert(*id)).collect();
    ids.into_iter().filter(|id| !has_matched_ancestor(doc, *id, &seen)).collect()
}

/// What the query `p` of the command `cmd` finds in the active document.
fn search(s: &Session, p: &Value, cmd: &str) -> Result<Vec<Hit>> {
    let st = s.doc()?;
    let query = parse_query(s, p, st.doc.color_mode, cmd)?;
    hits(&reach_of(s, st), &query, cmd)
}

/// The objects that `art.find` finds with the filters `p`, in paint order, without selecting them.
pub fn matching_art(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    Ok(search(s, p, "art.find")?.into_iter().map(|hit| hit.id).collect())
}

/// Gives `f` each color of `n` itself: those of its paints ([`node_paints`], [`override_paints`]), with the stops of
/// gradients or the placed points of freeform ones, and those of the points of a mesh. A color used more than once comes
/// again.
fn for_each_color(n: &Node, mut f: impl FnMut(&Color)) {
    for paint in node_paints(n).chain(override_paints(n)) {
        match paint {
            Paint::Solid { color, .. } => f(color),
            Paint::Gradient(g) => match &g.freeform {
                Some(freeform) if g.gradient.kind == GradientKind::Freeform && !freeform.points.is_empty() => {
                    freeform.points.iter().for_each(|point| f(&point.color));
                }
                _ => g.gradient.stops.iter().for_each(|stop| f(&stop.color)),
            },
            _ => {}
        }
    }
    if let NodeKind::Mesh(mesh) = &n.kind {
        mesh.points.iter().for_each(|point| f(&point.color));
    }
}

fn used(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "art.used";
    let st = s.doc()?;
    let hidden_layers = switch_or(p, "hiddenLayers", false, C)?;
    let locked_layers = switch_or(p, "lockedLayers", false, C)?;
    let query = parse_query(s, &json!({ "hiddenLayers": hidden_layers, "lockedLayers": locked_layers }), st.doc.color_mode, C)?;
    // Document-wide inventory stays independent of isolation mode.
    let reach = Reach { isolation: None, ..reach_of(s, st) };
    let candidates = collect_candidates(&reach, &query, C)?;
    let mut colors: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let mut fonts: BTreeMap<(String, String), Vec<u64>> = BTreeMap::new();
    let mut styles: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let mut symbols: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let mut images: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let mut names: BTreeMap<String, Vec<u64>> = BTreeMap::new();

    let push_unique = |list: &mut Vec<u64>, id: u64| {
        if list.last().copied() != Some(id) {
            list.push(id);
        }
    };

    for (id, _, _) in candidates {
        let Some(n) = st.doc.node(id) else { continue };
        let raw_id = id.0;
        for_each_color(n, |c| push_unique(colors.entry(c.to_hex()).or_default(), raw_id));
        if let NodeKind::Text(t) = &n.kind {
            for r in &t.runs {
                push_unique(fonts.entry((r.style.font_family.clone(), r.style.font_style.clone())).or_default(), raw_id);
            }
        }
        if let Some(style_name) = graphic_style_name(&st.doc, n) {
            push_unique(styles.entry(style_name.to_string()).or_default(), raw_id);
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            push_unique(symbols.entry(symbol.clone()).or_default(), raw_id);
        }
        if let NodeKind::Image(img) = &n.kind {
            push_unique(images.entry(image_label(img, reach.place.path).to_string()).or_default(), raw_id);
        }
        if let Some(name) = n.name.as_deref().filter(|s| !s.trim().is_empty()) {
            push_unique(names.entry(name.to_string()).or_default(), raw_id);
        }
    }

    let colors_json: Vec<Value> = colors.into_iter().map(|(hex, ids)| json!({ "label": hex, "count": ids.len(), "ids": ids })).collect();
    let fonts_json: Vec<Value> = fonts
        .into_iter()
        .map(|((family, style), ids)| json!({ "family": family, "style": style, "label": format!("{family} {style}"), "count": ids.len(), "ids": ids }))
        .collect();
    let styles_json: Vec<Value> = styles.into_iter().map(|(label, ids)| json!({ "label": label, "count": ids.len(), "ids": ids })).collect();
    let symbols_json: Vec<Value> = symbols.into_iter().map(|(label, ids)| json!({ "label": label, "count": ids.len(), "ids": ids })).collect();
    let images_json: Vec<Value> = images.into_iter().map(|(label, ids)| json!({ "label": label, "count": ids.len(), "ids": ids })).collect();
    let names_json: Vec<Value> = names.into_iter().map(|(label, ids)| json!({ "label": label, "count": ids.len(), "ids": ids })).collect();

    Ok(json!({
        "colors": colors_json,
        "fonts": fonts_json,
        "styles": styles_json,
        "symbols": symbols_json,
        "images": images_json,
        "names": names_json,
    }))
}

fn filter_to_paint(f: &PaintFilter) -> Paint {
    match f {
        PaintFilter::None => Paint::None,
        PaintFilter::Color(c) => Paint::solid(*c),
        PaintFilter::Swatch(paint) => paint.clone(),
    }
}

/// The change that `art.replace` makes: the paints that `query` matched take the replacements of `spec`.
struct Change<'a> {
    query: &'a Query,
    spec: &'a ReplaceSpec,
    mode: ColorMode,
}

impl Change<'_> {
    /// Change `n`, whose runs `runs` lists as [`Hit::runs`] does.
    fn apply(&self, n: &mut Node, runs: &[bool], cmd: &str) -> Result<()> {
        let spec = self.spec;
        if let NodeKind::Text(t) = &mut n.kind {
            self.restyle_runs(t, runs, cmd)?;
        } else {
            self.repaint(n);
        }
        // The fills and strokes that type has besides those of its characters paint every run.
        if !runs.contains(&false) {
            self.strip_items(n);
        }
        if let Some(opacity_pct) = spec.opacity {
            n.opacity = (opacity_pct / 100.0) as f32;
        }
        if let Some(mode) = spec.blend_mode {
            n.blend = mode;
        }
        apply_path_changes(n, spec);
        apply_meta(n, spec);
        Ok(())
    }

    /// The new fill and stroke of what is painted `fill` and `stroke`; `None` for one that stays.
    fn new_paints(&self, fill: &Paint, stroke: &Paint) -> (Option<Paint>, Option<Paint>) {
        let (query, spec) = (self.query, self.spec);
        let target = spec.color_target.unwrap_or(match (query.any_color.is_some(), query.fill_color.is_some(), query.stroke_color.is_some()) {
            (false, true, false) => ColorTarget::Fill,
            (false, false, true) => ColorTarget::Stroke,
            _ => ColorTarget::Both,
        });
        // `replaceColor` recolors the paints that match a color filter for them, or that are there when none is given.
        let recolored = |paint: &Paint, filter: Option<&PaintFilter>, other: ColorTarget| {
            let color = spec.color.as_ref().filter(|_| target != other)?;
            let mut filters = filter.into_iter().chain(query.any_color.as_ref()).peekable();
            let matched = if filters.peek().is_some() { filters.any(|f| query.paint_is(paint, f, self.mode)) } else { !paint.is_none() };
            matched.then(|| filter_to_paint(color))
        };
        let new_fill = spec.fill_color.as_ref().map(filter_to_paint);
        let new_stroke = spec.stroke_color.as_ref().map(filter_to_paint);
        (
            new_fill.or_else(|| recolored(fill, query.fill_color.as_ref(), ColorTarget::Stroke)),
            new_stroke.or_else(|| recolored(stroke, query.stroke_color.as_ref(), ColorTarget::Fill)),
        )
    }

    /// The new weight, cap and join of a stroke.
    fn stroke(&self) -> StrokeChange {
        StrokeChange::weight_cap_join(self.spec.stroke_width, self.spec.stroke_cap, self.spec.stroke_join)
    }

    /// Change the paints of `n`, which is not type.
    fn repaint(&self, n: &mut Node) {
        let takes_paint = takes_paint(n, self.query.object_type);
        let (fill, stroke) = (n.appearance.fill_paint(), n.appearance.stroke_paint());
        let (new_fill, new_stroke) = self.new_paints(&fill, &stroke);
        if let Some(paint) = new_fill.filter(|paint| *paint != fill && (takes_paint || n.appearance.fill().is_some())) {
            n.appearance.set_fill(paint);
        }
        if let Some(paint) = new_stroke.filter(|paint| *paint != stroke && (takes_paint || n.appearance.stroke().is_some())) {
            n.appearance.set_stroke(paint);
        }
        if let Some(stroke) = n.appearance.stroke_mut().filter(|stroke| !stroke.paint.is_none()) {
            self.stroke().apply(stroke);
        }
    }

    /// Take the paint or the overprint that `remove` names from the fills and strokes in the appearance of `n`.
    fn strip_items(&self, n: &mut Node) {
        for item in &mut n.appearance.items {
            match (self.spec.remove, item) {
                (RemoveAction::Fill, AppearanceItem::Fill(f)) => f.paint = Paint::None,
                (RemoveAction::Stroke, AppearanceItem::Stroke(s)) => s.paint = Paint::None,
                (RemoveAction::Overprint, AppearanceItem::Fill(f)) => f.overprint = false,
                (RemoveAction::Overprint, AppearanceItem::Stroke(s)) => s.overprint = false,
                _ => {}
            }
        }
    }

    /// Change the runs of `t` that `runs` marks.
    fn restyle_runs(&self, t: &mut TextObject, runs: &[bool], cmd: &str) -> Result<()> {
        let stroke = self.stroke();
        // The width has to fit the type's own units only where a run gets it.
        let stroked = |style: &CharStyle| !self.new_paints(&style.fill, &style.stroke).1.as_ref().unwrap_or(&style.stroke).is_none();
        let writes = !stroke.is_empty() && t.runs.iter().zip(runs).any(|(run, hit)| *hit && stroked(&run.style));
        let scale = if writes { stroke.char_scale(t, cmd)? } else { 1.0 };
        let size = self.spec.font_size.map(|size| local_type_value(t, size, TYPE_SIZES, false, cmd)).transpose()?;
        let mut changed = false;
        for (run, _) in t.runs.iter_mut().zip(runs).filter(|(_, hit)| **hit) {
            let mut style = run.style.clone();
            self.restyle(&mut style, &stroke, scale, size);
            if style != run.style {
                run.style = style;
                changed = true;
            }
        }
        if changed {
            vectorcraft_text::edit::normalize(&mut t.runs);
            refresh_bounds(t);
        }
        Ok(())
    }

    /// Change `style`, of type whose strokes are drawn at `scale`; `size` is in the type's own units.
    fn restyle(&self, style: &mut CharStyle, stroke: &StrokeChange, scale: f64, size: Option<f64>) {
        let spec = self.spec;
        let (new_fill, new_stroke) = self.new_paints(&style.fill, &style.stroke);
        if let Some(paint) = new_fill {
            style.fill = paint;
        }
        if let Some(paint) = new_stroke {
            style.stroke = paint;
        }
        if !style.stroke.is_none() && !stroke.is_empty() {
            stroke.apply_char_scaled(style, scale);
        }
        // Type already in the font keeps the font's own settings.
        let (family, face) = (spec.font_family.as_deref(), spec.font_style.as_deref());
        if family.is_some_and(|f| f != style.font_family) || face.is_some_and(|f| f != style.font_style) {
            change_font(style, family, face);
        }
        if let Some(size) = size {
            style.size = size;
        }
        match spec.remove {
            RemoveAction::Fill => style.fill = Paint::None,
            RemoveAction::Stroke => style.stroke = Paint::None,
            RemoveAction::Overprint => (style.overprint_fill, style.overprint_stroke) = (false, false),
            RemoveAction::None | RemoveAction::Objects | RemoveAction::Invisible | RemoveAction::Effects => {}
        }
    }
}

fn apply_path_changes(n: &mut Node, spec: &ReplaceSpec) {
    if let Some(steps) = spec.blend_steps
        && let NodeKind::Blend { spec: blend_spec, .. } = &mut n.kind
    {
        blend_spec.spacing = BlendSpacing::Steps(steps);
    }
    if let Some(tol) = spec.simplify_tolerance
        && let NodeKind::Path { path, live, .. } = &mut n.kind
    {
        let opts = po::SimplifyOptions { tolerance: tol, ..Default::default() };
        let simplified = po::simplify_with(path, &opts);
        // A path that the refit leaves nothing of stays.
        if simplified != *path && simplified.anchor_count() > 0 {
            *path = simplified;
            *live = None;
        }
    }
}

/// Turns and scales `n` as `spec` says about the center of its box, in which symbol instances have the size of their art in
/// `symbols`. `placement` is where blends draw it ([`Node::start_corner_axes`]). `orig` is the document of `n`.
fn apply_transform(n: &mut Node, placement: Affine, spec: &ReplaceSpec, symbols: &SymbolBoxes, orig: &Document) {
    let rot = spec.rotate_deg.unwrap_or(0.0);
    let sx = spec.scale_x.map_or(1.0, |v| v / 100.0);
    let sy = spec.scale_y.map_or(1.0, |v| v / 100.0);
    if let Some(bounds) = n.geometric_bounds_with(symbols) {
        let c = bounds.center();
        let v = Vec2::new(c.x, c.y);
        let xf = Affine::translate(v) * craft_geom::rotate_deg(rot) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-v);
        let sc = Scaling::default().for_edit();
        super::object::DrawnGradients::default().pin(orig, n, xf, sc);
        n.start_corner_axes(placement, Some((xf, sc.repeater_extent)));
        n.transform(xf, sc);
    }
}

fn apply_meta(n: &mut Node, spec: &ReplaceSpec) {
    if let Some(name) = &spec.name {
        n.name = (!name.is_empty()).then(|| name.clone());
    }
    if let Some(note) = &spec.note {
        let cur_note = n.extras().attrs.as_deref().map_or("", |a| a.note.as_str());
        if cur_note != note {
            let mut attrs = n.extras().attrs.as_deref().cloned().unwrap_or_default();
            attrs.note = note.clone();
            n.extras_mut().attrs = Some(Box::new(attrs));
        }
    }
    if spec.remove == RemoveAction::Effects {
        n.appearance.effects.clear();
        for item in &mut n.appearance.items {
            item.effects_mut().clear();
        }
    }
}

fn has_matched_ancestor(doc: &Document, id: NodeId, matched_set: &HashSet<NodeId>) -> bool {
    let Some(anc) = doc.ancestry(id) else { return false };
    anc.iter().take(anc.len().saturating_sub(1)).any(|aid| matched_set.contains(aid))
}

fn replace(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "art.replace";
    let st = s.doc()?;
    let query = parse_query(s, p, st.doc.color_mode, C)?;
    let spec = parse_replace(s, p, C)?;
    if !spec.replaces() && spec.remove == RemoveAction::None {
        return Err(bad(C, "specify at least one replacement or removal"));
    }
    if spec.replaces() && spec.removes_objects() {
        return Err(bad(C, "`remove` of objects takes no replacement"));
    }
    let Reach { place, isolation, guides_locked, .. } = reach_of(s, st);
    let (path, selection) = (place.path.map(str::to_string), st.selection.objects.clone());
    let ((report, changed), doc) = prepare_edit_if_changed(s, |orig, doc| {
        let place = Place { doc: orig, path: path.as_deref() };
        let found = hits(&Reach { place, isolation, selection: &selection, guides_locked }, &query, C)?;
        let locked = found.iter().filter(|hit| hit.locked).count();
        let hidden = found.iter().filter(|hit| hit.hidden && !hit.locked).count();
        let mut report = json!({ "count": found.len(), "notChanged": { "locked": locked, "hidden": hidden } });
        let free: Vec<Hit> = found.into_iter().filter(|hit| !hit.locked && !hit.hidden).collect();
        let locks = Locks::new(orig, isolation, guides_locked);
        if spec.removes_objects() {
            let (removed, not_removed) = remove_hits(orig, doc, &free, &spec, &locks)?;
            report["changed"] = json!(removed);
            if !not_removed.is_empty() {
                report["notRemoved"] = json!(not_removed);
            }
            return Ok(((report, Vec::new()), removed > 0));
        }
        let (changed, not_transformed) = change_hits(orig, doc, &free, &Change { query: &query, spec: &spec, mode: orig.color_mode }, &locks, C)?;
        report["changed"] = json!(changed.len());
        if !not_transformed.is_empty() {
            report["notTransformed"] = json!(not_transformed);
        }
        let any = !changed.is_empty();
        Ok(((report, changed), any))
    })?;
    if let Some(doc) = doc {
        s.edit_with_unselected_geometry(
            "Replace Art",
            |d, sel| {
                if spec.simplify_tolerance.is_some() {
                    drop_refitted_points(d, &doc, sel, &changed);
                }
                *d = doc;
                Ok(changed)
            },
            |changed| changed.clone(),
        )?;
    }
    Ok(report)
}

/// Take the points of the objects `ids` whose path differs in `old` and `new` out of the direct selection `sel`: a
/// simplified path numbers its anchors again.
fn drop_refitted_points(old: &Document, new: &Document, sel: &mut Selection, ids: &[NodeId]) {
    let path = |doc, id| Document::node(doc, id).and_then(Node::path_data);
    for id in ids.iter().copied().filter(|id| path(old, *id) != path(new, *id)) {
        sel.anchors.remove(&id);
        sel.segments.remove(&id);
        sel.renumber_key_anchor(id, |_| None);
    }
}

/// Remove the art of `found` that `spec` removes from `doc`, a copy of `orig`. Returns how many objects that was, and a
/// reason for each that stays.
fn remove_hits(orig: &Document, doc: &mut Document, found: &[Hit], spec: &ReplaceSpec, locks: &Locks) -> Result<(usize, Vec<Value>)> {
    let mut gone: Vec<NodeId> = Vec::new();
    let mut kept: Vec<Value> = Vec::new();
    let mut blends = HashMap::new();
    for hit in found {
        let Some(n) = orig.node(hit.id) else { continue };
        if spec.remove == RemoveAction::Invisible && !is_effectively_invisible(orig, n, &mut blends) {
            continue;
        }
        if has_protected_descendant(n, locks) {
            kept.push(json!({ "id": hit.id.0, "reason": PROTECTED_DESCENDANTS }));
        } else {
            gone.push(hit.id);
        }
    }
    let mut boundaries: HashSet<NodeId> = gone.iter().copied().filter(|&id| is_repeater_boundary(orig, id)).collect();
    let mut outer = outermost(orig, gone.iter().copied().filter(|id| !boundaries.contains(id)));
    boundaries.extend(last_boundary_paths(orig, &outer));
    outer.retain(|id| !boundaries.contains(id));
    remove_batch(doc, &outer, &mut kept)?;
    let remaining = doc.index_paths(gone.iter().copied());
    kept.extend(
        gone.iter()
            .copied()
            .filter(|id| boundaries.contains(id) && remaining.contains_key(id))
            .map(|id| json!({ "id": id.0, "reason": REPEATER_BOUNDARY_REMOVAL })),
    );
    let count = gone.iter().filter(|&&id| !remaining.contains_key(&id)).count();
    Ok((count, kept))
}

const PROTECTED_DESCENDANTS: &str = "contains hidden or locked descendants";
const REPEATER_BOUNDARY_REMOVAL: &str = "release the Repeater before removing its boundary";

fn is_repeater_boundary(doc: &Document, id: NodeId) -> bool {
    doc.parent_of(id).and_then(|parent| doc.node(parent)).and_then(Node::repeater_boundary) == Some(id)
}

/// Keep the last matched path when removal would leave a compound boundary without a path.
fn last_boundary_paths(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let removing: HashSet<NodeId> = ids.iter().copied().collect();
    let mut checked = HashSet::new();
    let mut keep = Vec::new();
    for &id in ids.iter().rev() {
        let Some(parent) = doc.parent_of(id).and_then(|parent| doc.node(parent)) else { continue };
        let NodeKind::Compound { children, .. } = &parent.kind else { continue };
        if doc.node(id).and_then(Node::path_data).is_some()
            && checked.insert(parent.id)
            && is_repeater_boundary(doc, parent.id)
            && children.iter().all(|child| child.path_data().is_none() || removing.contains(&child.id))
        {
            keep.push(id);
        }
    }
    keep
}

/// Split a refused batch to isolate removals that would invalidate a Repeater boundary.
fn remove_batch(doc: &mut Document, ids: &[NodeId], kept: &mut Vec<Value>) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    // Compound cleanup can fail after the initial removals.
    let mut without = doc.clone();
    match super::edit::remove_objects(&mut without, ids, false) {
        Ok(()) => *doc = without,
        Err(crate::EngineError::Other(reason)) if reason == REPEATER_BOUNDARY_REMOVAL => {
            if let [id] = ids {
                kept.push(json!({ "id": id.0, "reason": reason }));
            } else {
                let (first, rest) = ids.split_at(ids.len() / 2);
                remove_batch(doc, first, kept)?;
                remove_batch(doc, rest, kept)?;
            }
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

/// Apply replacements and return the changed objects and any skipped transforms.
fn change_hits(orig: &Document, doc: &mut Document, found: &[Hit], change: &Change, locks: &Locks, cmd: &str) -> Result<(Vec<NodeId>, Vec<Value>)> {
    let mut moving = HashSet::new();
    let mut blocked = Vec::new();
    if change.spec.has_transform() {
        for hit in found {
            let Some(node) = orig.node(hit.id) else { continue };
            if has_protected_descendant(node, locks) {
                blocked.push(hit.id);
            } else {
                moving.insert(hit.id);
            }
        }
    }
    // A transformed ancestor carries its matches with it.
    let not_transformed = blocked
        .into_iter()
        .filter(|id| !has_matched_ancestor(orig, *id, &moving))
        .map(|id| json!({ "id": id.0, "reason": PROTECTED_DESCENDANTS }))
        .collect();
    let ids: Vec<NodeId> = found.iter().map(|hit| hit.id).collect();
    let mut changed = Vec::new();
    keeping_series_paint(doc, &ids, |doc| {
        // Everything turns and scales first, so new stroke widths and type sizes are those shown afterward.
        if !moving.is_empty() {
            let symbols = orig.symbol_boxes();
            let placements = orig.corner_placements(moving.iter().copied());
            for id in moving.iter().filter(|id| !has_matched_ancestor(orig, **id, &moving)) {
                let placement = placements.get(id).copied().unwrap_or(Affine::IDENTITY);
                if let Some(node) = doc.node_mut(*id) {
                    apply_transform(node, placement, change.spec, &symbols, orig);
                }
            }
        }
        for hit in found {
            if let (Some(node), Some(before)) = (doc.node_mut(hit.id), orig.node(hit.id)) {
                change.apply(node, &hit.runs, cmd)?;
                if node != before {
                    changed.push(hit.id);
                }
            }
        }
        Ok(changed.len())
    })?;
    Ok((changed, not_transformed))
}

#[cfg(test)]
mod tests {
    use craft_geom::Affine;
    use serde_json::{Value, json};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, LineCap, LineJoin, Node, NodeId, NodeKind, TextObject};

    use crate::Session;
    use crate::cmd::typecmd::refresh_bounds;
    use crate::inspect::char_stroke_scale;

    fn rect(s: &mut Session, x: f64, fill: &str, stroke: &str, sw: f64) -> u64 {
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [id], "color": fill})).unwrap();
        if stroke == "none" {
            s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
        } else {
            s.execute("paint.setStroke", &json!({"ids": [id], "color": stroke})).unwrap();
            s.execute("stroke.set", &json!({"ids": [id], "weight": sw})).unwrap();
        }
        id
    }

    #[test]
    fn find_filters_and_selection_modes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = rect(&mut s, 10.0, "#ff0000", "#000000", 2.0);
        let b = rect(&mut s, 60.0, "#ff0000", "#000000", 6.0);
        let c = rect(&mut s, 110.0, "#0000ff", "#000000", 2.0);

        // Default mode is preview (non-mutating query).
        s.execute("select.set", &json!({"ids": [c]})).unwrap();
        let preview = s.execute("art.find", &json!({"fillColor": "#ff0000"})).unwrap();
        assert_eq!(preview["count"], json!(2));
        assert_eq!(preview["ids"], json!([a, b]));
        assert_eq!(s.doc().unwrap().selection.objects.iter().map(|i| i.0).collect::<Vec<_>>(), vec![c]);

        let r = s.execute("art.find", &json!({"fillColor": "#ff0000", "strokeMin": 4.0, "strokeMax": 8.0, "mode": "replace"})).unwrap();
        assert_eq!(r["ids"], json!([b]));

        let r = s.execute("art.find", &json!({"fillColor": "#0000ff", "mode": "add"})).unwrap();
        assert_eq!(r["ids"], json!([b, c]));

        let r = s.execute("art.find", &json!({"strokeMin": 5.0, "mode": "remove"})).unwrap();
        assert_eq!(r["ids"], json!([c]));

        s.execute("select.set", &json!({"ids": [a, c]})).unwrap();
        let r = s.execute("art.find", &json!({"fillColor": "#ff0000", "mode": "intersect"})).unwrap();
        assert_eq!(r["ids"], json!([a]));

        let r = s.execute("art.find", &json!({"match": "any", "fillColor": "#0000ff", "strokeMin": 5.0, "mode": "preview"})).unwrap();
        assert_eq!(r["ids"], json!([b, c]));
    }

    #[test]
    fn find_scopes_artboard_and_selection_and_name_note() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let on_first = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        let on_second = rect(&mut s, 300.0, "#ff0000", "none", 0.0);
        s.execute("artboard.new", &json!({"x": 280, "y": 0, "width": 200, "height": 200})).unwrap();
        s.execute("object.setProps", &json!({"ids": [on_first], "name": "Hero Badge"})).unwrap();
        s.execute("attributes.set", &json!({"ids": [on_second], "note": "needs review"})).unwrap();

        let ab0 = s.execute("art.find", &json!({"scope": "artboard", "artboard": 0, "mode": "preview"})).unwrap();
        assert_eq!(ab0["ids"], json!([on_first]));
        let ab1 = s.execute("art.find", &json!({"scope": "artboard", "artboard": 1, "mode": "preview"})).unwrap();
        assert_eq!(ab1["ids"], json!([on_second]));

        let by_name = s.execute("art.find", &json!({"name": "hero", "mode": "preview"})).unwrap();
        assert_eq!(by_name["ids"], json!([on_first]));
        let by_note = s.execute("art.find", &json!({"note": "review", "mode": "preview"})).unwrap();
        assert_eq!(by_note["ids"], json!([on_second]));
    }

    /// A CMYK document with process swatches "Warm" and "Near", global swatch "Brand" of the ink values of "Warm" and
    /// spot swatch "Ink", and an object filled with each, in that order.
    fn swatch_art() -> (Session, [u64; 4]) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
        let ids = [
            ("Warm", json!({"c": 0, "m": 40, "y": 80, "k": 0}), "global"),
            ("Near", json!({"c": 0, "m": 40.05, "y": 80, "k": 0}), "global"),
            ("Brand", json!({"c": 0, "m": 40, "y": 80, "k": 0}), "global"),
            ("Ink", json!({"c": 90, "m": 20, "y": 0, "k": 0}), "spot"),
        ]
        .map(|(name, color, kind)| {
            let on = matches!(name, "Brand" | "Ink");
            s.execute("swatch.new", &json!({"name": name, "color": color, kind: on})).unwrap();
            let id = rect(&mut s, 10.0, "#000000", "none", 0.0);
            s.execute("paint.setFill", &json!({"ids": [id], "swatch": name})).unwrap();
            id
        });
        (s, ids)
    }

    fn found(s: &mut Session, color: serde_json::Value) -> serde_json::Value {
        s.execute("art.find", &json!({"fillColor": color})).unwrap()["ids"].clone()
    }

    /// A process swatch finds the art of its own ink values, and a linked swatch the art linked to it, tints included.
    #[test]
    fn a_swatch_finds_its_own_art() {
        let (mut s, [warm, near, brand, ink]) = swatch_art();
        assert_eq!(found(&mut s, json!({"swatch": "Warm"})), json!([warm, brand]));
        assert_eq!(found(&mut s, json!({"swatch": "Near"})), json!([near]));
        assert_eq!(found(&mut s, json!({"swatch": "Brand"})), json!([brand]));
        assert_eq!(found(&mut s, json!({"swatch": "Ink"})), json!([ink]));
        let tolerant = s.execute("art.find", &json!({"fillColor": {"swatch": "Brand"}, "tolerance": 20})).unwrap();
        assert_eq!(tolerant["ids"], json!([brand]), "a tolerance adds no art of other swatches");

        s.execute("paint.setFill", &json!({"ids": [warm], "swatch": "Ink", "tint": 50})).unwrap();
        let tints =
            |s: &mut Session, on: bool, color| s.execute("art.find", &json!({"fillColor": color, "includeTints": on})).unwrap()["ids"].clone();
        assert_eq!(tints(&mut s, true, json!({"swatch": "Ink"})), json!([warm, ink]));
        assert_eq!(tints(&mut s, true, json!({"swatch": "Ink", "tint": 50})), json!([warm, ink]));
        assert_eq!(tints(&mut s, false, json!({"swatch": "Ink"})), json!([ink]));
        assert_eq!(tints(&mut s, false, json!({"swatch": "Ink", "tint": 50})), json!([warm]));

        let any = json!({"fillColor": {"c": 45, "m": 10, "y": 0, "k": 0}, "tolerance": 100, "includeTints": false});
        assert_eq!(s.execute("art.find", &any).unwrap()["ids"], json!([near, brand, ink]), "a tolerance adds no tint");
    }

    /// Art takes a replacement swatch with its link, and an RGB color as CMYK in a CMYK document.
    #[test]
    fn a_replacement_keeps_the_swatch_and_the_color_model() {
        let (mut s, [warm, near, ..]) = swatch_art();
        let fill = |s: &Session, id: u64| s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.fill_paint();
        s.execute("art.replace", &json!({"fillColor": {"swatch": "Near"}, "replaceFillColor": {"swatch": "Ink"}})).unwrap();
        assert!(matches!(fill(&s, near), super::Paint::Solid { swatch: Some(name), .. } if name == "Ink"));

        s.execute("paint.setStroke", &json!({"ids": [near], "swatch": "Warm"})).unwrap();
        let query = json!({"strokeColor": {"swatch": "Warm"}, "replaceStrokeColor": {"swatch": "Ink", "tint": 50}});
        s.execute("art.replace", &query).unwrap();
        let stroke = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(near)).unwrap().appearance.stroke_paint();
        assert!(matches!(stroke, super::Paint::Solid { swatch: Some(name), tint, .. } if name == "Ink" && tint == 0.5));
        assert!(matches!(fill(&s, near), super::Paint::Solid { tint, .. } if tint == 1.0));

        let rgb = "#336699";
        s.execute("swatch.new", &json!({"name": "RGB Process", "color": rgb, "keepModel": true})).unwrap();
        let replaced = s.execute("art.replace", &json!({"fillColor": {"swatch": "Warm"}, "replaceFillColor": {"swatch": "RGB Process"}})).unwrap();
        assert_eq!(replaced["changed"], json!(2));
        assert_eq!(fill(&s, warm), super::Paint::solid(super::Color::rgb8(0x33, 0x66, 0x99)));

        s.execute("art.replace", &json!({"fillColor": {"swatch": "RGB Process"}, "replaceColor": rgb, "colorTarget": "fill"})).unwrap();
        assert!(matches!(fill(&s, warm), super::Paint::Solid { color: super::Color::Cmyk { .. }, swatch: None, .. }));
    }

    #[test]
    fn invalid_swatch_and_tint_params_are_errors() {
        let (mut s, _) = swatch_art();
        let ramp = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
        s.execute("swatch.new", &json!({"name": "Ramp", "gradient": ramp})).unwrap();
        for (color, says) in [
            (json!({"swatch": "Missing"}), "no swatch"),
            (json!({"swatch": 5}), "must be a string"),
            (json!({"swatch": "Ink", "tint": "half"}), "`tint` must be a finite number"),
            (json!({"swatch": "Ink", "tint": 101}), "from 0 to 100"),
            (json!({"swatch": "Warm", "tint": 50}), "process"),
            (json!({"swatch": "Ramp"}), "isn't a colour swatch"),
            (json!({"c": 0, "m": 40, "y": 80, "k": 0, "tint": 50}), "`tint` goes with a global or spot `swatch`"),
            (json!({"swatch": "Ink", "shade": 5}), "shade"),
        ] {
            for (cmd, key) in [("art.find", "anyColor"), ("art.replace", "replaceColor")] {
                let error = s.execute(cmd, &json!({key: color})).unwrap_err().to_string();
                assert!(error.contains(says), "{cmd} {color}: {error}");
            }
        }
    }

    #[test]
    fn replace_updates_in_single_undo_step_and_skips_locked_and_hidden() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = rect(&mut s, 10.0, "#ff0000", "#000000", 6.0);
        let b = rect(&mut s, 60.0, "#ff0000", "#000000", 6.0);
        let locked_id = rect(&mut s, 110.0, "#ff0000", "#000000", 6.0);
        let hidden_id = rect(&mut s, 160.0, "#ff0000", "#000000", 6.0);
        s.execute("object.setProps", &json!({"ids": [locked_id], "locked": true})).unwrap();
        s.execute("object.setProps", &json!({"ids": [hidden_id], "visible": false})).unwrap();

        let undo_before = s.doc().unwrap().history.undo.len();
        let r = s
            .execute(
                "art.replace",
                &json!({
                    "fillColor": "#ff0000",
                    "replaceColor": "#00ff00",
                    "colorTarget": "fill",
                    "replaceStrokeWidth": 3.0,
                    "replaceOpacity": 50.0,
                    "replaceBlendMode": "Multiply",
                    "hiddenLayers": true,
                    "lockedLayers": true
                }),
            )
            .unwrap();
        assert_eq!(r["count"], json!(4));
        assert_eq!(r["changed"], json!(2));
        assert_eq!(r["notChanged"], json!({"locked": 1, "hidden": 1}));
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 1, "single undo step");

        for id in [a, b] {
            let n = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
            assert_eq!(n.appearance.fill_paint().color().unwrap().to_hex(), "#00ff00");
            assert_eq!(n.appearance.stroke_width(), 3.0);
            assert!((n.opacity - 0.5).abs() < 1e-4);
            assert_eq!(n.blend, vectorcraft_color::BlendMode::Multiply);
        }
        for id in [locked_id, hidden_id] {
            let n = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
            assert_eq!(n.appearance.fill_paint().color().unwrap().to_hex(), "#ff0000");
            assert_eq!(n.appearance.stroke_width(), 6.0);
        }

        let undo_mid = s.doc().unwrap().history.undo.len();
        let noop = s
            .execute(
                "art.replace",
                &json!({
                    "fillColor": "#00ff00",
                    "replaceFillColor": "#00ff00",
                    "replaceStrokeWidth": 3.0
                }),
            )
            .unwrap();
        assert_eq!(noop["changed"], json!(0));
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_mid);
    }

    #[test]
    fn replace_rejects_unknown_keys_and_reports_net_noop() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        let b = rect(&mut s, 60.0, "#00ff00", "none", 0.0);
        s.execute("paint.setFill", &json!({"ids": [b], "none": true})).unwrap();

        // Unknown/misspelled filter key is rejected before mutation.
        assert!(s.execute("art.replace", &json!({"fillColour": "#ff0000", "remove": "objects"})).is_err());
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(a)).is_some());

        // Set fill then remove fill on a path that already has no fill -> net noop, no undo step.
        s.execute("select.set", &json!({"ids": [b]})).unwrap();
        let undo_before = s.doc().unwrap().history.undo.len();
        let r = s.execute("art.replace", &json!({"scope": "selection", "replaceFillColor": "#ff0000", "remove": "fill"})).unwrap();
        assert_eq!(r["changed"], json!(0));
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
    }

    #[test]
    fn replace_skips_group_with_protected_descendant_and_transforms_once() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        let b = rect(&mut s, 60.0, "#ff0000", "none", 0.0);
        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.setProps", &json!({"ids": [b], "locked": true})).unwrap();

        // Scaling unfiltered transforms the group once (child width doubles once, not twice).
        s.execute("art.replace", &json!({"scaleX": 200.0})).unwrap();
        let w = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap().geometric_bounds().unwrap().width();
        assert!((w - 60.0).abs() < 1e-3, "expected width 60, got {w}");

        // Removing objects skips the group because descendant `b` is locked.
        let r = s.execute("art.replace", &json!({"remove": "objects"})).unwrap();
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(g)).is_some());
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(b)).is_some());
        assert!(r["notRemoved"].as_array().is_some_and(|arr| arr.iter().any(|x| x["id"] == g)));
    }

    #[test]
    fn opacity_float32_boundary_and_multiple_fills_and_invisible_guard() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        s.execute("object.setProps", &json!({"ids": [a], "opacity": 60})).unwrap();
        let found = s.execute("art.find", &json!({"opacityMin": 60, "opacityMax": 60})).unwrap();
        assert_eq!(found["ids"], json!([a]));

        // Multiple fills are all cleared by remove: "fill".
        s.execute("appearance.addFill", &json!({"ids": [a]})).unwrap();
        s.execute("art.replace", &json!({"objectType": "path", "remove": "fill"})).unwrap();
        let node = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap();
        assert!(!node.appearance.has_visible_fill());
    }

    #[test]
    fn extended_attributes_overprint_cap_join_transform_invisible_and_used() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = rect(&mut s, 10.0, "#ff0000", "#000000", 2.0);
        let invis = rect(&mut s, 60.0, "#00ff00", "none", 0.0);
        s.execute("object.setProps", &json!({"ids": [a], "name": "Button"})).unwrap();
        s.execute("attributes.set", &json!({"ids": [a], "overprintFill": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [invis], "none": true})).unwrap();

        let ov = s.execute("art.find", &json!({"overprint": "fill", "mode": "preview"})).unwrap();
        assert_eq!(ov["ids"], json!([a]));
        s.execute("art.replace", &json!({"overprint": "fill", "remove": "overprint"})).unwrap();
        let ov_after = s.execute("art.find", &json!({"overprint": "fill", "mode": "preview"})).unwrap();
        assert_eq!(ov_after["count"], json!(0));

        s.execute(
            "art.replace",
            &json!({
                "name": "Button",
                "replaceStrokeCap": "round",
                "replaceStrokeJoin": "bevel",
                "scaleX": 200.0,
                "scaleY": 100.0,
                "rotateDeg": 0.0
            }),
        )
        .unwrap();
        let node = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap();
        assert_eq!(node.appearance.stroke().unwrap().cap, vectorcraft_doc::LineCap::Round);
        assert_eq!(node.appearance.stroke().unwrap().join, vectorcraft_doc::LineJoin::Bevel);
        let w = node.geometric_bounds().unwrap().width();
        assert!((w - 60.0).abs() < 1e-3, "expected doubled width 60, got {w}");

        let used = s.execute("art.used", &json!({})).unwrap();
        assert!(used["colors"].as_array().unwrap().iter().any(|c| c["label"] == "#ff0000"));
        assert!(used["names"].as_array().unwrap().iter().any(|n| n["label"] == "Button"));

        let rem = s.execute("art.replace", &json!({"remove": "invisible"})).unwrap();
        assert_eq!(rem["changed"], json!(1));
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(invis)).is_none());
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(a)).is_some());
    }

    #[test]
    fn object_type_gates_before_any_combinator() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let rect = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [rect], "color": "#ff0000"})).unwrap();
        let text = s.execute("text.create", &json!({"x": 80, "y": 40, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [text], "color": "#ff0000"})).unwrap();

        let res = s
            .execute(
                "art.find",
                &json!({
                    "objectType": "path",
                    "match": "any",
                    "fillType": "solid",
                    "strokeMin": 9.0,
                    "mode": "preview"
                }),
            )
            .unwrap();
        assert_eq!(res["ids"], json!([rect]), "text must not match when objectType is path even under match: any");
    }

    #[test]
    fn invisible_removal_preserves_member_painted_by_ancestor_group() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let p = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [p], "none": true})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [p], "none": true})).unwrap();
        let grp = s.execute("object.group", &json!({"ids": [p]})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [grp], "color": "#ff0000"})).unwrap();

        let rem = s.execute("art.replace", &json!({"remove": "invisible"})).unwrap();
        assert_eq!(rem["changed"], json!(0));
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(p)).is_some());
    }

    #[test]
    fn noop_replace_note_and_none_paint_record_no_undo() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let p = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [p], "none": true})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [p], "none": true})).unwrap();
        let undo_before = s.doc().unwrap().history.undo.len();

        let r1 = s.execute("art.replace", &json!({"replaceNote": ""})).unwrap();
        let r2 = s.execute("art.replace", &json!({"replaceFillColor": "none", "replaceStrokeColor": "none"})).unwrap();
        assert_eq!(r1["changed"], json!(0));
        assert_eq!(r2["changed"], json!(0));
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
    }

    fn new_doc() -> Session {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        s
    }

    /// Run `cmd` with `p` → its reply.
    fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
        s.execute(cmd, &p).unwrap()
    }

    fn node(s: &Session, id: u64) -> &Node {
        s.doc().unwrap().doc.node(NodeId(id)).unwrap()
    }

    fn type_of(s: &Session, id: u64) -> &TextObject {
        let NodeKind::Text(t) = &node(s, id).kind else { panic!("{id} is not type") };
        t
    }

    fn undo_steps(s: &Session) -> usize {
        s.doc().unwrap().history.undo.len()
    }

    /// Type "One Two" whose "One " and "Two" are styled by `first` and `second`.
    fn two_runs(s: &mut Session, first: impl Fn(&mut CharStyle), second: impl Fn(&mut CharStyle)) -> u64 {
        let id = run(s, "text.create", json!({"x": 50, "y": 100, "text": "One Two"}))["id"].as_u64().unwrap();
        s.edit("Style", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(NodeId(id)).unwrap().kind else { panic!("not type") };
            vectorcraft_text::edit::restyle_range(&mut t.runs, 0, 4, &first);
            vectorcraft_text::edit::restyle_range(&mut t.runs, 4, 7, &second);
            refresh_bounds(t);
            Ok(())
        })
        .unwrap();
        assert_eq!(type_of(s, id).runs.len(), 2);
        id
    }

    fn colored(hex: &'static str) -> impl Fn(&mut CharStyle) {
        move |style| style.fill = Paint::solid(Color::from_hex(hex).unwrap())
    }

    /// `f` of each run of the type `id`.
    fn runs<T>(s: &Session, id: u64, f: impl Fn(&CharStyle) -> T) -> Vec<T> {
        type_of(s, id).runs.iter().map(|r| f(&r.style)).collect()
    }

    /// `art.replace` always edits, so it takes no `mode`.
    #[test]
    fn a_replacement_in_preview_mode_is_an_error() {
        let mut s = new_doc();
        let art = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        let (before, steps) = (node(&s, art).clone(), undo_steps(&s));
        for change in [json!({"mode": "preview", "remove": "objects"}), json!({"mode": "preview", "replaceColor": "#00ff00"})] {
            let error = s.execute("art.replace", &change).unwrap_err().to_string();
            assert!(error.contains("mode"), "{error}");
        }
        assert_eq!((node(&s, art), undo_steps(&s)), (&before, steps));
    }

    /// A filter of the wrong type, an unknown one and an empty one are errors, so no more art is found than was asked for.
    #[test]
    fn a_filter_that_is_not_text_is_an_error() {
        let mut s = new_doc();
        let art = rect(&mut s, 10.0, "#ff0000", "#000000", 2.0);
        let steps = undo_steps(&s);
        let keys = [
            "scope",
            "match",
            "fillType",
            "strokeType",
            "strokeCap",
            "strokeJoin",
            "blendMode",
            "objectType",
            "fontFamily",
            "fontStyle",
            "graphicStyle",
            "overprint",
            "symbol",
            "image",
            "name",
            "note",
        ];
        for key in keys {
            for value in [json!(5), json!(["path"]), json!("")] {
                for (cmd, mut p) in [("art.find", json!({"mode": "replace"})), ("art.replace", json!({"remove": "objects"}))] {
                    p[key] = value.clone();
                    let error = s.execute(cmd, &p).unwrap_err().to_string();
                    assert!(error.contains(key), "{cmd} {p}: {error}");
                }
            }
        }
        for key in ["colorTarget", "remove", "replaceStrokeCap", "replaceStrokeJoin", "replaceBlendMode", "replaceFontFamily", "replaceFontStyle"] {
            for value in [json!(5), json!("")] {
                let error = s.execute("art.replace", &json!({"replaceOpacity": 50, key: value})).unwrap_err().to_string();
                assert!(error.contains(key), "{key}: {error}");
            }
        }
        for p in [json!({"artboard": 0}), json!({"fillType": "dashed"}), json!({"strokeCap": "keep"}), json!({"objectType": "circle"})] {
            assert!(s.execute("art.find", &p).is_err(), "{p}");
        }
        for p in [json!({"replaceStrokeWidth": 1001}), json!({"replaceFontSize": 0.05}), json!({"replaceFontSize": 1297})] {
            assert!(s.execute("art.replace", &p).is_err(), "{p}");
        }
        assert!(s.doc().unwrap().doc.node(NodeId(art)).is_some());
        assert_eq!(undo_steps(&s), steps);
    }

    /// Only the runs of type that match take the new color, wherever they are.
    #[test]
    fn a_new_color_goes_to_the_runs_that_match() {
        let green = "#00ff00";
        for (color, after) in [("#ff0000", [green, "#0000ff"]), ("#0000ff", ["#ff0000", green])] {
            for change in [json!({"fillColor": color, "replaceFillColor": green}), json!({"anyColor": color, "replaceColor": green})] {
                let mut s = new_doc();
                let id = two_runs(&mut s, colored("#ff0000"), colored("#0000ff"));
                assert_eq!(run(&mut s, "art.replace", change.clone())["changed"], json!(1));
                assert_eq!(runs(&s, id, |style| style.fill.color().unwrap().to_hex()), after, "{change}");
            }
        }
    }

    /// The font, size, stroke and removals of a replacement go to the matching runs only too.
    #[test]
    fn a_new_font_size_and_stroke_go_to_the_runs_that_match() {
        let styled = |family: &'static str| {
            move |style: &mut CharStyle| {
                style.font_family = family.into();
                style.font_style = "Regular".into();
                style.size = 12.0;
                style.stroke = Paint::solid(Color::BLACK);
                style.stroke_width = 1.0;
                style.overprint_fill = true;
            }
        };
        let families = ["Inter", "Source Sans 3"];
        for (at, family) in families.into_iter().enumerate() {
            let mut s = new_doc();
            let id = two_runs(&mut s, styled(families[0]), styled(families[1]));
            let change = json!({
                "fontFamily": family, "replaceFontFamily": "JetBrains Mono", "replaceFontSize": 20, "replaceStrokeWidth": 3,
                "replaceStrokeCap": "round", "replaceStrokeJoin": "bevel", "remove": "overprint"
            });
            run(&mut s, "art.replace", change);
            let mut expected = families.map(|family| (family.to_string(), 12.0, 1.0, LineCap::Butt, LineJoin::Miter, true));
            expected[at] = ("JetBrains Mono".to_string(), 20.0, 3.0, LineCap::Round, LineJoin::Bevel, false);
            let after = runs(&s, id, |style| {
                (style.font_family.clone(), style.size, style.stroke_width, style.stroke_cap, style.stroke_join, style.overprint_fill)
            });
            assert_eq!(after, expected, "{family}");

            run(&mut s, "art.replace", json!({"fontFamily": "JetBrains Mono", "remove": "stroke"}));
            let unstroked = runs(&s, id, |style| style.stroke.is_none());
            assert!(unstroked[at] && !unstroked[1 - at], "{family}");
        }
    }

    /// The overprint of a fill in the appearance of type is found, and `remove` clears it when every run matches.
    #[test]
    fn the_overprint_of_a_fill_added_to_type_is_found_and_removed() {
        let mut s = new_doc();
        let id = two_runs(&mut s, colored("#ff0000"), colored("#0000ff"));
        run(&mut s, "appearance.addFill", json!({"ids": [id]}));
        s.edit("Overprint", |d, _| {
            for item in &mut d.node_mut(NodeId(id)).unwrap().appearance.items {
                *item.overprint_mut() = true;
            }
            Ok(())
        })
        .unwrap();
        let filled = |s: &Session| super::overprint_flags(node(s, id)).0;
        assert!(filled(&s));
        assert_eq!(run(&mut s, "art.find", json!({"overprint": "fill"}))["ids"], json!([id]));
        run(&mut s, "art.replace", json!({"fillColor": "#ff0000", "remove": "overprint"}));
        assert!(filled(&s), "it paints the run that does not match too");
        assert_eq!(run(&mut s, "art.replace", json!({"overprint": "fill", "remove": "overprint"}))["changed"], json!(1));
        assert!(!filled(&s));
    }

    /// Under `all` one run has to meet every criterion, and under `any` one of them.
    #[test]
    fn criteria_hold_for_one_run_together() {
        let mut s = new_doc();
        let of = |family: &'static str, hex: &'static str| {
            move |style: &mut CharStyle| {
                style.font_family = family.into();
                colored(hex)(style);
            }
        };
        let id = two_runs(&mut s, of("Inter", "#ff0000"), of("Source Sans 3", "#0000ff"));
        let mut find = |family: &str, hex: &str, how: &str| {
            run(&mut s, "art.find", json!({"fontFamily": family, "fillColor": hex, "match": how}))["ids"].clone()
        };
        assert_eq!(find("Source Sans 3", "#0000ff", "all"), json!([id]));
        assert_eq!(find("Source Sans 3", "#ff0000", "all"), json!([]));
        assert_eq!(find("Source Sans 3", "#ff0000", "any"), json!([id]));
    }

    /// A new font drops the settings of the old one and the type is measured again. Type already in the font keeps them.
    #[test]
    fn a_new_font_has_no_settings_of_the_old_one() {
        let mut s = new_doc();
        let set = |style: &mut CharStyle| {
            style.font_family = "Inter".into();
            style.font_style = "Regular".into();
            style.font_version = Some("4.0".into());
            style.font_postscript = Some("Inter-Regular".into());
            style.font_axes.insert("wght".into(), 450.0);
        };
        let id = two_runs(&mut s, set, |style| {
            set(style);
            style.size = 30.0;
        });
        let steps = undo_steps(&s);
        assert_eq!(run(&mut s, "art.replace", json!({"replaceFontFamily": "Inter"}))["changed"], json!(0));
        assert_eq!(undo_steps(&s), steps);

        let before = type_of(&s, id).clone();
        run(&mut s, "art.replace", json!({"fontFamily": "inter", "replaceFontFamily": "JetBrains Mono"}));
        assert_eq!(
            runs(&s, id, |style| (style.font_version.clone(), style.font_postscript.clone(), style.font_axes.len())),
            vec![(None, None, 0); 2]
        );
        let after = type_of(&s, id);
        let mut measured = after.clone();
        refresh_bounds(&mut measured);
        assert_eq!(after.cached_bounds, measured.cached_bounds);
        assert_ne!(after.cached_bounds, before.cached_bounds);
    }

    /// Selecting what is found is recorded for actions, and a preview is not.
    #[test]
    fn a_find_that_selects_is_journaled() {
        let mut s = new_doc();
        let art = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        rect(&mut s, 60.0, "#0000ff", "none", 0.0);
        run(&mut s, "select.none", json!({}));
        let start = s.journal.len();
        run(&mut s, "art.find", json!({"fillColor": "#ff0000"}));
        assert_eq!(s.journal.len(), start);
        for mode in ["replace", "add", "remove", "intersect"] {
            let start = s.journal.len();
            let p = json!({"fillColor": "#ff0000", "mode": mode});
            run(&mut s, "art.find", p.clone());
            assert_eq!(s.journal_for_action(start), [("art.find".to_string(), p)]);
        }
        run(&mut s, "art.find", json!({"fillColor": "#ff0000", "mode": "replace"}));
        run(&mut s, "select.none", json!({}));
        run(&mut s, "select.reselect", json!({}));
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(art)], "Reselect finds the art again");
    }

    /// Art that is not selected is checked as selected art is: a scale that no document can hold is an error.
    #[test]
    fn a_huge_scale_of_art_that_is_not_selected_is_an_error() {
        let mut s = new_doc();
        let art = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        run(&mut s, "select.none", json!({}));
        let (before, steps) = (node(&s, art).clone(), undo_steps(&s));
        assert!(s.execute("art.replace", &json!({"scaleX": 1e100})).is_err());
        assert_eq!((node(&s, art), undo_steps(&s)), (&before, steps));
    }

    /// Locked and hidden matches count, but are not selected.
    #[test]
    fn a_find_leaves_locked_and_hidden_art_unselected() {
        let mut s = new_doc();
        let [free, locked, hidden] = [10.0, 60.0, 110.0].map(|x| rect(&mut s, x, "#ff0000", "none", 0.0));
        run(&mut s, "object.setProps", json!({"ids": [locked], "locked": true}));
        run(&mut s, "object.setProps", json!({"ids": [hidden], "visible": false}));
        for mode in ["replace", "add"] {
            run(&mut s, "select.none", json!({}));
            let r = run(&mut s, "art.find", json!({"mode": mode, "lockedLayers": true, "hiddenLayers": true}));
            assert_eq!((&r["matched"], &r["ids"], &r["notSelected"]), (&json!(3), &json!([free]), &json!({"locked": 1, "hidden": 1})));
            assert_eq!(s.doc().unwrap().selection.objects, [NodeId(free)]);
        }
    }

    /// A group and its members that all match select as the group, whether it was selected before or not.
    #[test]
    fn a_find_selects_a_matching_group_whole() {
        let mut s = new_doc();
        let ids = [10.0, 60.0].map(|x| rect(&mut s, x, "#ff0000", "none", 0.0));
        let group = run(&mut s, "object.group", json!({"ids": ids}))["id"].clone();
        let r = run(&mut s, "art.find", json!({"mode": "replace"}));
        assert_eq!((&r["matched"], &r["ids"]), (&json!(3), &json!([group])));
        let r = run(&mut s, "art.find", json!({"fillColor": "#ff0000", "mode": "add"}));
        assert_eq!(r["ids"], json!([group]));
    }

    /// Remove takes the matching members out of a selected group and keeps the others, and Intersect keeps the matching
    /// ones. A group without a match stays whole in Remove and leaves the selection in Intersect.
    #[test]
    fn remove_and_intersect_reach_the_members_of_a_selected_group() {
        let mut s = new_doc();
        let [a, b, c] = [(10.0, "#ff0000"), (60.0, "#0000ff"), (110.0, "#ff0000")].map(|(x, fill)| rect(&mut s, x, fill, "none", 0.0));
        let group = run(&mut s, "object.group", json!({"ids": [a, b]}))["id"].as_u64().unwrap();
        let mut refined = |selected: &[u64], mut query: Value, mode: &str| {
            run(&mut s, "select.set", json!({"ids": selected}));
            query["mode"] = json!(mode);
            run(&mut s, "art.find", query)["ids"].clone()
        };
        let red = || json!({"fillColor": "#ff0000"});
        assert_eq!(refined(&[group, c], red(), "remove"), json!([b]));
        assert_eq!(refined(&[group, c], red(), "intersect"), json!([a, c]));
        assert_eq!(refined(&[c, group], red(), "intersect"), json!([c, a]));
        let green = || json!({"fillColor": "#00ff00"});
        assert_eq!(refined(&[group], green(), "remove"), json!([group]));
        assert_eq!(refined(&[group], green(), "intersect"), json!([]));
        // The group matches too, so it leaves or stays whole.
        assert_eq!(refined(&[group, c], json!({}), "remove"), json!([]));
        assert_eq!(refined(&[group, c], json!({}), "intersect"), json!([group, c]));
    }

    /// A match that holds another one leaves a selected group whole, with the members that do not match.
    #[test]
    fn remove_takes_a_matching_inner_group_out_whole() {
        let mut s = new_doc();
        let [a, b, c] = [10.0, 60.0, 110.0].map(|x| rect(&mut s, x, "#ff0000", "none", 0.0));
        let inner = run(&mut s, "object.group", json!({"ids": [a, b]}))["id"].as_u64().unwrap();
        run(&mut s, "object.setProps", json!({"ids": [inner, a], "name": "Badge"}));
        let outer = run(&mut s, "object.group", json!({"ids": [inner, c]}))["id"].as_u64().unwrap();
        run(&mut s, "select.set", json!({"ids": [outer]}));
        let r = run(&mut s, "art.find", json!({"name": "Badge", "mode": "remove"}));
        assert_eq!((&r["matched"], &r["ids"]), (&json!(2), &json!([c])));
    }

    /// A locked or hidden member of a selected group is not selected on its own, and the group that holds it stays whole.
    #[test]
    fn remove_and_intersect_leave_locked_and_hidden_members_alone() {
        for (props, params, left_out) in [
            (json!({"locked": true}), json!({"lockedLayers": true}), json!({"locked": 1, "hidden": 0})),
            (json!({"visible": false}), json!({"hiddenLayers": true}), json!({"locked": 0, "hidden": 1})),
        ] {
            let mut s = new_doc();
            let [a, b] = [(10.0, "#ff0000"), (60.0, "#0000ff")].map(|(x, fill)| rect(&mut s, x, fill, "none", 0.0));
            let group = run(&mut s, "object.group", json!({"ids": [a, b]}))["id"].as_u64().unwrap();
            let mut set = props.clone();
            set["ids"] = json!([a]);
            run(&mut s, "object.setProps", set);
            run(&mut s, "select.set", json!({"ids": [group]}));
            let mut query = params.clone();
            query["fillColor"] = json!("#ff0000");
            query["mode"] = json!("remove");
            let r = run(&mut s, "art.find", query.clone());
            assert_eq!((&r["matched"], &r["ids"]), (&json!(1), &json!([group])), "{props}");
            query["mode"] = json!("intersect");
            let r = run(&mut s, "art.find", query);
            assert_eq!((&r["ids"], &r["notSelected"]), (&json!([]), &left_out), "{props}");
        }
    }

    /// While guides are locked, a guide in a selected group that is the only match does not break the group up.
    #[test]
    fn remove_keeps_a_group_whole_when_only_a_locked_guide_matches() {
        let mut s = new_doc();
        let [guide, b] = [(10.0, "#ff0000"), (60.0, "#0000ff")].map(|(x, fill)| rect(&mut s, x, fill, "none", 0.0));
        let group = run(&mut s, "object.group", json!({"ids": [guide, b]}))["id"].as_u64().unwrap();
        s.edit("Guide", |d, _| {
            let NodeKind::Path { guide, .. } = &mut d.node_mut(NodeId(guide)).unwrap().kind else { panic!("not a path") };
            *guide = true;
            Ok(())
        })
        .unwrap();
        s.menu.guides_locked = true;
        run(&mut s, "select.set", json!({"ids": [group]}));
        let r = run(&mut s, "art.find", json!({"fillColor": "#ff0000", "lockedLayers": true, "mode": "remove"}));
        assert_eq!((&r["matched"], &r["ids"]), (&json!(1), &json!([group])));
    }

    /// An invisible key goes when the two keys of its blend are too close together for a step.
    #[test]
    fn an_invisible_key_of_a_blend_without_steps_goes() {
        let mut s = new_doc();
        let ids = [10.0, 100.0].map(|x| rect(&mut s, x, "#ff0000", "none", 0.0));
        run(&mut s, "transparency.set", json!({"ids": [ids[0]], "opacity": 0}));
        let blend = run(&mut s, "object.blend.make", json!({"ids": ids}))["id"].as_u64().unwrap();
        s.edit("Blend Spacing", |d, _| {
            let NodeKind::Blend { spec, .. } = &mut d.node_mut(NodeId(blend)).unwrap().kind else { panic!("not a blend") };
            spec.spacing = vectorcraft_doc::BlendSpacing::Distance(1000.0);
            Ok(())
        })
        .unwrap();
        assert_eq!(run(&mut s, "art.replace", json!({"remove": "invisible"}))["changed"], json!(1));
    }

    /// Invisible art that is a key of a blend, or a part of one, stays while the steps of the blend can show.
    #[test]
    fn invisible_keys_stay_while_the_steps_of_their_blend_show() {
        // The opacity of each key, whether it has a fill, and how many keys go.
        for (keys, gone) in [
            ([(0, true), (100, true)], 0),
            ([(100, false), (100, true)], 0),
            ([(0, true), (100, false)], 0),
            ([(0, true), (0, true)], 2),
            ([(100, false), (100, false)], 2),
        ] {
            let mut s = new_doc();
            let ids = [10.0, 100.0].map(|x| rect(&mut s, x, "#ff0000", "none", 0.0));
            for (id, (opacity, filled)) in ids.into_iter().zip(keys) {
                run(&mut s, "transparency.set", json!({"ids": [id], "opacity": opacity}));
                if !filled {
                    run(&mut s, "paint.setFill", json!({"ids": [id], "none": true}));
                }
            }
            run(&mut s, "object.blend.make", json!({"ids": ids}));
            let r = run(&mut s, "art.replace", json!({"objectType": "path", "remove": "invisible"}));
            assert_eq!(r["changed"], json!(gone), "{keys:?}");
        }

        let mut s = new_doc();
        let [bare, a, b] = [10.0, 60.0, 200.0].map(|x| rect(&mut s, x, "#ff0000", "none", 0.0));
        run(&mut s, "paint.setFill", json!({"ids": [bare], "none": true}));
        let key = run(&mut s, "object.group", json!({"ids": [bare, a]}))["id"].as_u64().unwrap();
        run(&mut s, "object.blend.make", json!({"ids": [key, b]}));
        assert_eq!(run(&mut s, "art.replace", json!({"remove": "invisible"}))["changed"], json!(0));
    }

    /// A symbol instance, and a group that holds one, scale about the center of the symbol's art, also when the art is not
    /// centered in the symbol.
    #[test]
    fn a_symbol_instance_scales_about_the_center_of_its_art() {
        for grouped in [false, true] {
            let mut s = new_doc();
            let art = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
            let mut id = run(&mut s, "symbol.new", json!({"name": "Mark", "ids": [art]}))["id"].as_u64().unwrap();
            s.edit("Move Symbol Art", |d, _| {
                let symbol = d.symbols.iter_mut().find(|symbol| symbol.name == "Mark").unwrap();
                std::sync::Arc::make_mut(&mut symbol.art).transform(Affine::translate((20.0, 0.0)), false);
                Ok(())
            })
            .unwrap();
            if grouped {
                id = run(&mut s, "object.group", json!({"ids": [id]}))["id"].as_u64().unwrap();
            }
            let bounds = |s: &Session| {
                let doc = &s.doc().unwrap().doc;
                node(s, id).geometric_bounds_with(&doc.symbol_boxes()).unwrap()
            };
            let before = bounds(&s);
            let kind = if grouped { "group" } else { "symbol" };
            assert_eq!(run(&mut s, "art.replace", json!({"objectType": kind, "scaleX": 200}))["changed"], json!(1));
            let after = bounds(&s);
            for (got, want) in [
                (after.x0, before.x0 - before.width() / 2.0),
                (after.x1, before.x1 + before.width() / 2.0),
                (after.y0, before.y0),
                (after.y1, before.y1),
            ] {
                assert!((got - want).abs() < 1e-6, "{kind}: {before:?} became {after:?}");
            }
        }
    }

    /// The names of fonts, graphic styles and symbols are compared whole, in any letter case.
    #[test]
    fn a_name_does_not_find_a_longer_one() {
        let mut s = new_doc();
        let font = |family: &'static str, face: &'static str| {
            move |style: &mut CharStyle| {
                style.font_family = family.into();
                style.font_style = face.into();
            }
        };
        let plain = two_runs(&mut s, font("Inter", "Bold"), font("Inter", "bold"));
        let longer = two_runs(&mut s, font("Inter Display", "Bold Italic"), font("Inter Display", "Semibold"));
        let mut art = Vec::new();
        for (x, name) in [(10.0, "Dot"), (60.0, "Dotted")] {
            let id = rect(&mut s, x, "#ff0000", "none", 0.0);
            run(&mut s, "graphicStyle.new", json!({"name": name, "id": id}));
            run(&mut s, "graphicStyle.apply", json!({"name": name, "ids": [id]}));
            let copy = rect(&mut s, x, "#00ff00", "none", 0.0);
            let instance = run(&mut s, "symbol.new", json!({"name": name, "ids": [copy]}))["id"].clone();
            art.push((json!([id]), json!([instance])));
        }
        let mut find = |key: &str, name: &str| run(&mut s, "art.find", json!({key: name}))["ids"].clone();
        assert_eq!(find("fontFamily", "INTER"), json!([plain]));
        assert_eq!(find("fontFamily", "inter display"), json!([longer]));
        assert_eq!(find("fontStyle", "bold"), json!([plain]));
        assert_eq!((find("graphicStyle", "dot"), find("symbol", "DOT")), art[0]);
        assert_eq!((find("graphicStyle", "dotted"), find("symbol", "Dotted")), art[1]);
        for key in ["fontFamily", "fontStyle", "graphicStyle", "symbol"] {
            assert_eq!(find(key, "in"), json!([]), "{key}");
        }
    }

    /// The stroke of scaled type is found and replaced at the width it is drawn with, and its size as shown.
    #[test]
    fn scaled_type_has_the_stroke_width_it_shows() {
        let mut s = new_doc();
        let stroked = |style: &mut CharStyle| {
            style.size = 12.0;
            style.stroke = Paint::solid(Color::BLACK);
            style.stroke_width = 1.0;
        };
        let id = two_runs(&mut s, stroked, |style| {
            stroked(style);
            style.stroke_width = 5.0;
        });
        run(&mut s, "object.scale", json!({"ids": [id], "sx": 200, "sy": 200, "strokes": true}));
        let shown = |s: &Session| {
            let (t, points) = (type_of(s, id), type_of(s, id).style_scale().unwrap().points);
            t.runs.iter().map(|r| (r.style.stroke_width * char_stroke_scale(t), r.style.size * points)).collect::<Vec<_>>()
        };
        let first = shown(&s)[0];
        assert!(first.0 > 1.5, "the scale widens the stroke: {first:?}");
        let found = |s: &mut Session, width: f64| run(s, "art.find", json!({"strokeMin": width, "strokeMax": width}))["count"].clone();
        assert_eq!((found(&mut s, first.0), found(&mut s, 1.0)), (json!(1), json!(0)));

        run(&mut s, "art.replace", json!({"strokeMax": first.0, "replaceStrokeWidth": 6, "replaceFontSize": 30}));
        let [(width, size), (other, _)] = shown(&s)[..] else { panic!("two runs") };
        assert!((width - 6.0).abs() < 1e-6 && (size - 30.0).abs() < 1e-6, "{width} {size}");
        assert!((other - first.0 * 5.0).abs() < 1e-6, "{other}");
    }

    /// While guides are locked, a path made into a guide counts as locked.
    #[test]
    fn a_locked_guide_path_does_not_change() {
        let mut s = new_doc();
        let guide = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        run(&mut s, "object.setProps", json!({"ids": [guide], "name": "Edge"}));
        run(&mut s, "select.set", json!({"ids": [guide]}));
        run(&mut s, "view.guides.make", json!({}));
        run(&mut s, "view.guides.lock", json!({"locked": true}));
        let steps = undo_steps(&s);
        assert_eq!(run(&mut s, "art.find", json!({"name": "Edge"}))["count"], json!(0));
        for change in
            [json!({"name": "Edge", "lockedLayers": true, "scaleX": 200}), json!({"name": "Edge", "lockedLayers": true, "remove": "objects"})]
        {
            let r = run(&mut s, "art.replace", change);
            assert_eq!((&r["changed"], &r["notChanged"]["locked"]), (&json!(0), &json!(1)));
        }
        assert_eq!(undo_steps(&s), steps);
        run(&mut s, "view.guides.lock", json!({"locked": false}));
        assert_eq!(run(&mut s, "art.replace", json!({"name": "Edge", "scaleX": 200}))["changed"], json!(1));
    }

    /// A group with a locked guide path stays in place and can change opacity.
    #[test]
    fn a_group_with_a_locked_guide_path_stays() {
        let mut s = new_doc();
        let ids = [10.0, 60.0].map(|x| rect(&mut s, x, "#ff0000", "none", 0.0));
        run(&mut s, "select.set", json!({"ids": [ids[0]]}));
        run(&mut s, "view.guides.make", json!({}));
        let group = run(&mut s, "object.group", json!({"ids": ids}))["id"].as_u64().unwrap();
        run(&mut s, "view.guides.lock", json!({"locked": true}));
        let r = run(&mut s, "art.replace", json!({"objectType": "group", "remove": "objects"}));
        assert_eq!((&r["changed"], &r["notRemoved"][0]["id"]), (&json!(0), &json!(group)));
        assert_eq!(run(&mut s, "art.replace", json!({"objectType": "group", "scaleX": 200}))["changed"], json!(0));
        let bounds = ids.map(|id| node(&s, id).geometric_bounds().unwrap());
        let changed = run(&mut s, "art.replace", json!({"objectType": "group", "rotateDeg": 30, "replaceOpacity": 50}));
        assert_eq!(changed["changed"], json!(1));
        assert_eq!(node(&s, group).opacity, 0.5);
        assert_eq!(ids.map(|id| node(&s, id).geometric_bounds().unwrap()), bounds);
        assert_eq!(changed["notTransformed"], r["notRemoved"]);
    }

    /// Without `colorTarget`, `replaceColor` recolors the paint that the color filter names and leaves the other.
    #[test]
    fn a_new_color_replaces_the_paint_that_was_searched() {
        let paints = |s: &Session, id| {
            let look = &node(s, id).appearance;
            (look.fill_paint().color().unwrap().to_hex(), look.stroke_paint().color().unwrap().to_hex())
        };
        let (red, black, green) = ("#ff0000", "#000000", "#00ff00");
        for (query, after) in [
            (json!({"fillColor": red, "replaceColor": green}), (green, black)),
            (json!({"strokeColor": black, "replaceColor": green}), (red, green)),
            (json!({"fillColor": red, "replaceColor": green, "colorTarget": "both"}), (green, green)),
            (json!({"replaceColor": green}), (green, green)),
        ] {
            let mut s = new_doc();
            let art = rect(&mut s, 10.0, red, black, 2.0);
            run(&mut s, "art.replace", query.clone());
            assert_eq!(paints(&s, art), (after.0.to_string(), after.1.to_string()), "{query}");
        }
    }

    /// A group without paints of its own is not unpainted art, and a new fill goes to its members only.
    #[test]
    fn a_group_takes_no_paint_of_its_own() {
        let mut s = new_doc();
        let art = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        let group = run(&mut s, "object.group", json!({"ids": [art]}))["id"].as_u64().unwrap();
        assert_eq!(run(&mut s, "art.find", json!({"fillType": "none"}))["ids"], json!([]));
        assert_eq!(run(&mut s, "art.find", json!({"strokeColor": "none"}))["ids"], json!([art]));
        run(&mut s, "art.replace", json!({"replaceFillColor": "#00ff00", "replaceStrokeColor": "#0000ff"}));
        assert!(node(&s, group).appearance.items.is_empty());
        assert_eq!(node(&s, art).appearance.fill_paint().color().unwrap().to_hex(), "#00ff00");
    }

    #[test]
    fn an_explicit_group_type_adds_a_missing_fill() {
        let mut s = new_doc();
        let art = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        let group = run(&mut s, "object.group", json!({"ids": [art]}))["id"].as_u64().unwrap();
        let mut replacement = json!({"replaceFillColor": "#00ff00"});
        run(&mut s, "art.replace", replacement.clone());
        assert!(node(&s, group).appearance.items.is_empty());

        assert_eq!(run(&mut s, "art.find", json!({"objectType": "group", "fillColor": "none"}))["ids"], json!([group]));
        replacement["objectType"] = json!("group");
        assert_eq!(run(&mut s, "art.replace", replacement)["changed"], json!(1));
        assert_eq!(node(&s, group).appearance.fill_paint().color().unwrap().to_hex(), "#00ff00");
    }

    /// The clipping path of a mask is found whatever kind of object it is, and removing invisible art leaves the unpainted
    /// members of a group that clips.
    #[test]
    fn a_group_that_clips_is_a_clipping_mask() {
        let mut s = new_doc();
        let art = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        let members = [10.0, 50.0].map(|x| rect(&mut s, x, "#0000ff", "none", 0.0));
        let clip = run(&mut s, "object.group", json!({"ids": members}))["id"].as_u64().unwrap();
        let outer = run(&mut s, "object.group", json!({"ids": [art, clip]}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"ids": members, "none": true}));
        s.edit("Clip", |d, _| {
            d.node_mut(NodeId(clip)).unwrap().set_clipping_path(true);
            let NodeKind::Group { clip, .. } = &mut d.node_mut(NodeId(outer)).unwrap().kind else { panic!("not a group") };
            *clip = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(run(&mut s, "art.find", json!({"objectType": "clippingMask"}))["ids"], json!([clip]));
        assert_eq!(run(&mut s, "art.replace", json!({"remove": "invisible"}))["changed"], json!(0));
        assert_eq!(node(&s, clip).children().unwrap().len(), 2);
    }

    /// The selected part of an isolated compound path is found and changed alone.
    #[test]
    fn the_selection_holds_a_part_of_an_isolated_compound_path() {
        let mut s = new_doc();
        let parts = [10.0, 60.0].map(|x| rect(&mut s, x, "#ff0000", "none", 0.0));
        run(&mut s, "select.set", json!({"ids": parts}));
        let compound = run(&mut s, "object.compoundPath.make", json!({}))["id"].clone();
        run(&mut s, "object.isolate", json!({"id": compound}));
        run(&mut s, "select.set", json!({"ids": [parts[1]]}));
        assert_eq!(run(&mut s, "art.find", json!({"scope": "selection"}))["ids"], json!([parts[1]]));
        assert_eq!(run(&mut s, "art.replace", json!({"scope": "selection", "replaceName": "Part"}))["changed"], json!(1));
        assert_eq!(parts.map(|id| node(&s, id).name.clone()), [None, Some("Part".to_owned())]);
    }

    /// In isolation the art on a locked artboard is found and changed, with and without hidden art, as it can be edited there.
    #[test]
    fn isolated_art_on_a_locked_artboard_is_found() {
        let mut s = new_doc();
        let parts = [10.0, 60.0].map(|x| rect(&mut s, x, "#ff0000", "none", 0.0));
        let group = run(&mut s, "object.group", json!({"ids": parts}))["id"].clone();
        run(&mut s, "object.isolate", json!({"id": group}));
        s.edit("Lock", |d, _| {
            d.artboards[0].locked = true;
            Ok(())
        })
        .unwrap();
        for filter in [json!({}), json!({"hiddenLayers": true}), json!({"lockedLayers": true})] {
            assert_eq!(run(&mut s, "art.find", filter.clone())["ids"], json!(parts), "{filter}");
        }
        let reply = run(&mut s, "art.replace", json!({"hiddenLayers": true, "replaceOpacity": 50}));
        assert_eq!((&reply["changed"], &reply["notChanged"]), (&json!(2), &json!({"locked": 0, "hidden": 0})));
    }

    /// With two color filters, `replaceColor` recolors a paint that matches either.
    #[test]
    fn a_new_color_goes_to_the_paint_that_any_color_finds() {
        let mut s = new_doc();
        let art = rect(&mut s, 10.0, "#0000ff", "none", 0.0);
        let change = json!({"match": "any", "fillColor": "#ff0000", "anyColor": "#0000ff", "replaceColor": "#00ff00"});
        assert_eq!(run(&mut s, "art.replace", change)["changed"], json!(1));
        assert_eq!(node(&s, art).appearance.fill_paint().color().unwrap().to_hex(), "#00ff00");
    }

    /// Simplify leaves no selected points on a path whose anchors it numbers again, and keeps them on one that stays.
    #[test]
    fn simplify_drops_the_selected_points_of_the_paths_it_changes() {
        let mut s = new_doc();
        let points: String = (1..20).map(|i| format!(" L {} 100", 10 + i * 10)).collect();
        let line = run(&mut s, "path.create", json!({"d": format!("M 10 100{points}")}))["id"].as_u64().unwrap();
        let square = rect(&mut s, 250.0, "#ff0000", "none", 0.0);
        s.edit("Points", |_, sel| {
            sel.objects = vec![NodeId(line), NodeId(square)];
            sel.anchors.insert(NodeId(line), [(0, 7)].into());
            sel.anchors.insert(NodeId(square), [(0, 1)].into());
            Ok(())
        })
        .unwrap();
        run(&mut s, "art.replace", json!({"simplifyTolerance": 1}));
        assert!(node(&s, line).path_data().unwrap().anchor_count() < 20);
        let anchors = &s.doc().unwrap().selection.anchors;
        assert_eq!((anchors.get(&NodeId(line)), anchors.contains_key(&NodeId(square))), (None, true));
    }

    /// The Blend Steps filter and its replacement change the blends with that number of steps only.
    #[test]
    fn new_blend_steps_go_to_the_blends_that_match() {
        let mut s = new_doc();
        let [three, five] = [3, 5].map(|steps| {
            let keys = [10.0, 100.0].map(|x| rect(&mut s, x, "#ff0000", "none", 0.0));
            let blend = run(&mut s, "object.blend.make", json!({"ids": keys}))["id"].as_u64().unwrap();
            run(&mut s, "art.replace", json!({"scope": "selection", "objectType": "blend", "replaceBlendSteps": steps}));
            blend
        });
        let found = |s: &mut Session, steps: u32| run(s, "art.find", json!({"blendSteps": steps}))["ids"].clone();
        assert_eq!((found(&mut s, 3), found(&mut s, 5)), (json!([three]), json!([five])));
        assert_eq!(run(&mut s, "art.replace", json!({"blendSteps": 3, "replaceBlendSteps": 8}))["changed"], json!(1));
        assert_eq!((found(&mut s, 8), found(&mut s, 5)), (json!([three]), json!([five])));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(found(&mut s, 3), json!([three]));
    }

    /// Removing effects takes those of the object and of its fill and keeps the paints.
    #[test]
    fn removing_effects_keeps_the_paints() {
        let mut s = new_doc();
        let ids = ["#ff0000", "#0000ff"].map(|color| {
            let id = rect(&mut s, 10.0, color, "none", 0.0);
            run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [id]}));
            id
        });
        s.edit("Effect", |d, _| {
            for id in ids {
                let look = &mut d.node_mut(NodeId(id)).unwrap().appearance;
                let effects = look.effects.clone();
                look.items.iter_mut().for_each(|item| *item.effects_mut() = effects.clone());
            }
            Ok(())
        })
        .unwrap();
        run(&mut s, "art.replace", json!({"fillColor": "#ff0000", "remove": "effects"}));
        let left = ids.map(|id| {
            let look = &node(&s, id).appearance;
            (look.effects.len(), look.fill().unwrap().effects.len(), look.fill_paint().color().unwrap().to_hex())
        });
        assert_eq!(left, [(0, 0, "#ff0000".to_owned()), (1, 1, "#0000ff".to_owned())]);
    }

    /// The colors of a fill that type has besides those of its characters are listed.
    #[test]
    fn the_used_colors_have_those_of_a_fill_added_to_type() {
        let mut s = new_doc();
        let id = two_runs(&mut s, colored("#ff0000"), colored("#0000ff"));
        s.edit("Fill", |d, _| {
            d.node_mut(NodeId(id)).unwrap().appearance.set_fill(Paint::solid(Color::from_hex("#12ab34").unwrap()));
            Ok(())
        })
        .unwrap();
        let used = run(&mut s, "art.used", json!({}));
        let ids = used["colors"].as_array().unwrap().iter().find(|color| color["label"] == "#12ab34").map(|color| &color["ids"]);
        assert_eq!(ids, Some(&json!([id])));
    }

    /// The stops of gradients, on objects and on characters, and the points of a mesh are among the used colors, with
    /// each object once per color.
    #[test]
    fn the_used_colors_have_those_of_gradients_and_meshes() {
        let mut s = new_doc();
        let stops = json!([{"offset": 0, "color": "#123456"}, {"offset": 0.5, "color": "#abcdef"}, {"offset": 1, "color": "#123456"}]);
        let shape = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        run(&mut s, "paint.setFill", json!({"ids": [shape], "gradient": {"kind": "linear", "stops": stops}}));
        let Paint::Gradient(gradient) = node(&s, shape).appearance.fill_paint() else { panic!("not a gradient") };
        let text = two_runs(&mut s, |style| style.fill = Paint::Gradient(gradient.clone()), colored("#0000ff"));
        let mesh = rect(&mut s, 200.0, "#12ab34", "none", 0.0);
        run(&mut s, "object.mesh.create", json!({"ids": [mesh], "rows": 1, "cols": 1}));
        s.edit("Point Color", |d, _| {
            let NodeKind::Mesh(m) = &mut d.node_mut(NodeId(mesh)).unwrap().kind else { panic!("not a mesh") };
            m.points[0].color = Color::from_hex("#654321").unwrap();
            Ok(())
        })
        .unwrap();

        let used = run(&mut s, "art.used", json!({}));
        let ids = |label: &str| {
            let entry = used["colors"].as_array().unwrap().iter().find(|color| color["label"] == label);
            let mut ids: Vec<u64> = entry.map(|e| e["ids"].as_array().unwrap().iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
            ids.sort_unstable();
            ids
        };
        let mut both = vec![shape, text];
        both.sort_unstable();
        assert_eq!((ids("#123456"), ids("#abcdef")), (both.clone(), both));
        assert_eq!((ids("#12ab34"), ids("#654321")), (vec![mesh], vec![mesh]));
    }

    /// A freeform gradient uses the colors of its placed points and not those of its stops, and the paint of a type path
    /// is among the used colors.
    #[test]
    fn the_used_colors_have_those_of_freeform_points_and_type_paths() {
        let mut s = new_doc();
        let shape = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        let stops = json!([{"offset": 0, "color": "#123456"}, {"offset": 1, "color": "#abcdef"}]);
        let points = json!([{"at": [15, 15], "color": "#654321"}, {"at": [30, 30], "color": "#12ab34"}]);
        let freeform = json!({"kind": "freeform", "stops": stops, "freeform": {"points": points}});
        run(&mut s, "paint.setFill", json!({"ids": [shape], "gradient": freeform}));
        let area =
            run(&mut s, "text.create", json!({"x": 100, "y": 100, "area": {"width": 80, "height": 40}, "text": "One"}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"ids": [area], "typePaths": true, "gradient": {"kind": "linear", "stops": stops}}));

        let used = run(&mut s, "art.used", json!({}));
        let ids = |label: &str| used["colors"].as_array().unwrap().iter().find(|color| color["label"] == label).map(|color| color["ids"].clone());
        assert_eq!((ids("#654321"), ids("#12ab34")), (Some(json!([shape])), Some(json!([shape]))));
        assert_eq!((ids("#123456"), ids("#abcdef")), (Some(json!([area])), Some(json!([area]))));
    }

    /// A number outside its range and a removal of objects with a replacement are errors that change nothing.
    #[test]
    fn a_number_out_of_range_is_an_error() {
        let mut s = new_doc();
        let art = rect(&mut s, 10.0, "#ff0000", "#000000", 2.0);
        let (before, steps) = (node(&s, art).clone(), undo_steps(&s));
        let filters = [
            json!({"tolerance": 256}),
            json!({"strokeMin": -1}),
            json!({"opacityMax": 101}),
            json!({"fontSizeMin": -1}),
            json!({"scope": "artboard", "artboard": 9}),
        ];
        let changes = [
            json!({"replaceOpacity": 101}),
            json!({"replaceBlendSteps": 0}),
            json!({"simplifyTolerance": 0.00001}),
            json!({"simplifyTolerance": 10001}),
            json!({"scaleX": 0}),
            json!({"remove": "objects", "replaceOpacity": 50}),
            json!({"remove": "invisible", "replaceName": "Edge"}),
        ];
        for (command, params) in filters.iter().map(|p| ("art.find", p)).chain(changes.iter().map(|p| ("art.replace", p))) {
            let reply = s.execute(command, params);
            assert!(reply.is_err(), "{command} {params}: {reply:?}");
        }
        assert_eq!((node(&s, art), undo_steps(&s)), (&before, steps));
    }

    /// The last path of the compound path that bounds a Repeater stays with its reason, and other matches go.
    #[test]
    fn the_last_path_of_a_repeater_boundary_stays() {
        let mut s = new_doc();
        let shape = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        let parts = [60.0, 100.0].map(|x| rect(&mut s, x, "#0000ff", "none", 0.0));
        run(&mut s, "select.set", json!({"ids": parts}));
        let frame = run(&mut s, "object.compoundPath.make", json!({}))["id"].clone();
        run(&mut s, "object.repeater.make", json!({"ids": [shape, frame], "boundary": frame}));
        run(&mut s, "object.isolate", json!({"id": frame}));
        let reply = run(&mut s, "art.replace", json!({"objectType": "path", "remove": "objects"}));
        assert_eq!((&reply["changed"], reply["notRemoved"].as_array().unwrap().len()), (&json!(1), 1));
        assert_eq!(s.doc().unwrap().doc.node(NodeId(frame.as_u64().unwrap())).unwrap().children().unwrap().len(), 1);
    }

    /// Removing the art of a clipping mask releases the mask, as Clear does.
    #[test]
    fn removing_clipped_art_releases_the_mask() {
        let mut s = new_doc();
        let art = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        let mask = rect(&mut s, 10.0, "#0000ff", "none", 0.0);
        run(&mut s, "object.setProps", json!({"ids": [mask], "name": "Edge"}));
        run(&mut s, "select.set", json!({"ids": [art, mask]}));
        run(&mut s, "object.clippingMask.make", json!({}));
        let group = s.doc().unwrap().doc.parent_of(NodeId(art)).unwrap();
        assert!(node(&s, group.0).clips());
        run(&mut s, "art.replace", json!({"name": "Edge", "remove": "objects"}));
        assert!(!node(&s, group.0).clips());
    }

    /// A new stroke width is the one shown after the scale, for type alone, type in a group that scales, and paths.
    #[test]
    fn a_new_stroke_width_is_not_scaled() {
        let mut s = new_doc();
        let stroked = |hex: &'static str| {
            move |style: &mut CharStyle| {
                colored(hex)(style);
                style.stroke = Paint::solid(Color::BLACK);
            }
        };
        let alone = two_runs(&mut s, stroked("#ff0000"), stroked("#0000ff"));
        let inside = two_runs(&mut s, stroked("#ff0000"), stroked("#0000ff"));
        let path = rect(&mut s, 10.0, "#ff0000", "#000000", 1.0);
        run(&mut s, "object.group", json!({"ids": [inside, path]}));
        run(&mut s, "art.replace", json!({"replaceStrokeWidth": 6, "scaleX": 200, "scaleY": 200}));
        for id in [alone, inside, path] {
            let width = super::stroke_width_shown(node(&s, id));
            assert!((width - 6.0).abs() < 1e-6, "{width}");
        }
    }

    /// The boundary of a Repeater stays with a reason, and the other matches are removed.
    #[test]
    fn the_boundary_of_a_repeater_stays_while_other_art_goes() {
        let mut s = new_doc();
        let shape = rect(&mut s, 10.0, "#ff0000", "none", 0.0);
        let siblings = [50.0, 90.0, 130.0].map(|x| rect(&mut s, x, "#ff0000", "none", 0.0));
        let frame = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 200, "height": 200}))["id"].clone();
        let other = rect(&mut s, 300.0, "#ff0000", "none", 0.0);
        let [a, b, c] = siblings;
        run(&mut s, "object.repeater.make", json!({"ids": [shape, a, b, c, frame], "boundary": frame}));
        run(&mut s, "object.setProps", json!({"ids": [a, b, c, frame, other], "name": "Edge"}));
        let steps = undo_steps(&s);
        let r = run(&mut s, "art.replace", json!({"name": "Edge", "remove": "objects"}));
        assert_eq!((&r["count"], &r["changed"]), (&json!(5), &json!(4)));
        assert_eq!(r["notRemoved"], json!([{"id": frame, "reason": "release the Repeater before removing its boundary"}]));
        let doc = &s.doc().unwrap().doc;
        for id in [a, b, c, other] {
            assert!(doc.node(NodeId(id)).is_none());
        }
        assert!(doc.node(NodeId(frame.as_u64().unwrap())).is_some());
        assert_eq!(undo_steps(&s), steps + 1);
    }

    /// A stroke width too large for the units of scaled type is an error only when the type has a stroke that takes it.
    #[test]
    fn a_stroke_width_for_other_art_passes_type_without_a_stroke() {
        let mut s = new_doc();
        let stroked = rect(&mut s, 10.0, "#ff0000", "#000000", 1.0);
        let id = two_runs(&mut s, colored("#ff0000"), colored("#0000ff"));
        s.edit("Shrink", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(NodeId(id)).unwrap().kind else { panic!("not type") };
            t.xf = Affine::scale(1e-9);
            refresh_bounds(t);
            Ok(())
        })
        .unwrap();
        let wide = json!({"replaceStrokeWidth": 900});
        assert_eq!(run(&mut s, "art.replace", wide.clone())["changed"], json!(1));
        assert_eq!(node(&s, stroked).appearance.stroke_width(), 900.0);
        run(&mut s, "text.setRangeStyle", json!({"id": id, "stroke": "#000000"}));
        assert!(s.execute("art.replace", &wide).is_err());
    }

    /// With read access limited to a folder, the path of a linked image outside it is neither listed nor found by.
    #[test]
    fn the_path_of_an_image_the_caller_may_not_read_is_left_out() {
        let link = vectorcraft_doc::LinkInfo { path: "/private/art/photo.png".into(), ..Default::default() };
        let img = vectorcraft_doc::ImageObject {
            key: "photo".into(),
            width: 4,
            height: 4,
            xf: Affine::IDENTITY,
            link: Some(link),
            placement: Default::default(),
            pixels: None,
        };
        assert_eq!(super::image_label(&img, None), "/private/art/photo.png");
        let krate = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR"));
        let roots = crate::file_access::AutomationRoots::new(&[krate.as_path()], &[]).unwrap().unwrap();
        assert_eq!(crate::file_access::confine(Some(&roots), || super::image_label(&img, None)), "photo.png");
    }
}
