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

use std::collections::{BTreeMap, HashSet};

use craft_geom::{Affine, Vec2};
use craft_pathops as po;
use serde_json::{Value, json};
use vectorcraft_color::recolor::ColorKey;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{AppearanceItem, BlendSpacing, ColorMode, Document, LineCap, LineJoin, LockedArtboards, Node, NodeId, NodeKind, Scaling};

use super::colorcmds::edit_if_changed;
use super::select::{note_matches, on_artboard, same_paint, walk_selectable};
use super::typecmd::local_type_value;
use super::wand::{color_tolerance_max, fill_of, similar_paint, stroke_of};
use super::{CommandSpec, Result, Session, bad, cmd, color_value, has_doc, str_param, switch_or, text_param};

/// Tolerance for comparing stored `f32` opacity values expressed as percentages (`0.6f32 * 100.0`).
const OPACITY_EPS: f64 = 1e-4;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "art.find",
            "Find Art",
            [],
            None,
            "{scope?: \"document\"|\"artboard\"|\"selection\" (default \"document\"), artboard?: index (0-based; default 0), mode?: \"preview\"|\"replace\"|\"add\"|\"remove\"|\"intersect\" (default \"preview\"), match?: \"all\"|\"any\" (default \"all\"), hiddenLayers?: false, lockedLayers?: false, includeTints?: true (a linked swatch matches every tint when true), tolerance?: number (RGB 0..255, CMYK 0..100; default 0), fillColor?: color|\"none\"|{swatch, tint?: 0..100} (a named global or spot swatch matches linked art regardless of tolerance. A process swatch matches its color. Tint applies only to global and spot swatches), strokeColor?: as fillColor, anyColor?: as fillColor, fillType?: \"any\"|\"none\"|\"solid\"|\"gradient\"|\"pattern\", strokeType?: \"any\"|\"none\"|\"solid\"|\"gradient\"|\"pattern\"|\"dashed\", strokeMin?: pt, strokeMax?: pt, strokeCap?: \"any\"|\"butt\"|\"round\"|\"square\", strokeJoin?: \"any\"|\"miter\"|\"round\"|\"bevel\", opacityMin?: 0..100, opacityMax?: 0..100, blendMode?: string, objectType?: \"any\"|\"path\"|\"openPath\"|\"closedPath\"|\"strayPoint\"|\"compound\"|\"group\"|\"clippingMask\"|\"text\"|\"image\"|\"symbol\"|\"blend\"|\"envelope\", minPoints?: n, maxPoints?: n, fontFamily?: string, fontStyle?: string, fontSizeMin?: pt, fontSizeMax?: pt, graphicStyle?: string, overprint?: \"any\"|\"fill\"|\"stroke\"|\"either\"|\"none\", blendSteps?: n, symbol?: string, image?: string, name?: string, note?: string, caseSensitive?: false, wholeWord?: false}",
            has_doc,
            find
        ),
        cmd!(
            "art.replace",
            "Replace Art",
            [],
            None,
            "{scope?: \"document\"|\"artboard\"|\"selection\" (default \"document\"), artboard?: index (0-based; default 0), mode?: \"preview\"|\"replace\"|\"add\"|\"remove\"|\"intersect\" (default \"preview\"), match?: \"all\"|\"any\" (default \"all\"), hiddenLayers?: false, lockedLayers?: false, includeTints?: true (a linked swatch matches every tint when true), tolerance?: number (RGB 0..255, CMYK 0..100; default 0), fillColor?: color|\"none\"|{swatch, tint?: 0..100} (a named global or spot swatch matches linked art regardless of tolerance. A process swatch matches its color. Tint applies only to global and spot swatches), strokeColor?: as fillColor, anyColor?: as fillColor, fillType?: \"any\"|\"none\"|\"solid\"|\"gradient\"|\"pattern\", strokeType?: \"any\"|\"none\"|\"solid\"|\"gradient\"|\"pattern\"|\"dashed\", strokeMin?: pt, strokeMax?: pt, strokeCap?: \"any\"|\"butt\"|\"round\"|\"square\", strokeJoin?: \"any\"|\"miter\"|\"round\"|\"bevel\", opacityMin?: 0..100, opacityMax?: 0..100, blendMode?: string, objectType?: \"any\"|\"path\"|\"openPath\"|\"closedPath\"|\"strayPoint\"|\"compound\"|\"group\"|\"clippingMask\"|\"text\"|\"image\"|\"symbol\"|\"blend\"|\"envelope\", minPoints?: n, maxPoints?: n, fontFamily?: string, fontStyle?: string, fontSizeMin?: pt, fontSizeMax?: pt, graphicStyle?: string, overprint?: \"any\"|\"fill\"|\"stroke\"|\"either\"|\"none\", blendSteps?: n, symbol?: string, image?: string, name?: string, note?: string, caseSensitive?: false, wholeWord?: false, replaceFillColor?: color|\"none\"|{swatch, tint?: 0..100} (a direct RGB color is stored as CMYK in a CMYK document. A swatch keeps its color and link. Tint applies only to global and spot swatches), replaceStrokeColor?: as replaceFillColor, replaceColor?: as replaceFillColor, colorTarget?: \"both\"|\"fill\"|\"stroke\" (default \"both\"), replaceStrokeWidth?: pt (>= 0), replaceStrokeCap?: \"butt\"|\"round\"|\"square\", replaceStrokeJoin?: \"miter\"|\"round\"|\"bevel\", replaceOpacity?: 0..100, replaceBlendMode?: string, replaceFontFamily?: string, replaceFontStyle?: string, replaceFontSize?: pt (> 0), replaceBlendSteps?: n (>= 1), simplifyTolerance?: pt (> 0), rotateDeg?: number, scaleX?: percent (> 0), scaleY?: percent (> 0), replaceName?: string, replaceNote?: string, remove?: \"none\"|\"objects\"|\"invisible\"|\"fill\"|\"stroke\"|\"effects\"|\"overprint\" (default \"none\")}",
            has_doc,
            replace
        ),
        cmd!(
            query "art.used",
            "Used Art Inventory",
            [],
            None,
            "{hiddenLayers?: false, lockedLayers?: false}",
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

struct Query {
    scope: Scope,
    mode: SelectMode,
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
    fn matches(&self, doc: &Document, n: &Node, color_mode: ColorMode) -> bool {
        if let Some(kind) = self.object_type
            && !object_type_matches(n, kind)
        {
            return false;
        }
        let mut checks = Vec::new();
        self.check_paint(n, color_mode, &mut checks);
        self.check_stroke_and_opacity(n, &mut checks);
        self.check_text(n, &mut checks);
        self.check_meta(doc, n, &mut checks);
        if checks.is_empty() {
            return true;
        }
        match self.combinator {
            MatchCombinator::All => checks.into_iter().all(|c| c),
            MatchCombinator::Any => checks.into_iter().any(|c| c),
        }
    }

    fn check_paint(&self, n: &Node, color_mode: ColorMode, checks: &mut Vec<bool>) {
        if let Some(f) = &self.fill_color {
            checks.push(paint_matches(&fill_of(n), f, self.tolerance, self.include_tints, color_mode));
        }
        if let Some(f) = &self.stroke_color {
            checks.push(paint_matches(&stroke_of(n).0, f, self.tolerance, self.include_tints, color_mode));
        }
        if let Some(f) = &self.any_color {
            let fill_ok = paint_matches(&fill_of(n), f, self.tolerance, self.include_tints, color_mode);
            let stroke_ok = paint_matches(&stroke_of(n).0, f, self.tolerance, self.include_tints, color_mode);
            checks.push(fill_ok || stroke_ok);
        }
        if let Some(kind) = self.fill_type {
            checks.push(paint_kind_matches(&fill_of(n), kind, false));
        }
        if let Some(kind) = self.stroke_type {
            checks.push(paint_kind_matches(&stroke_of(n).0, kind, has_dash(n)));
        }
    }

    fn check_stroke_and_opacity(&self, n: &Node, checks: &mut Vec<bool>) {
        if self.stroke_min.is_some() || self.stroke_max.is_some() {
            let (paint, width) = stroke_of(n);
            let ok = !paint.is_none() && self.stroke_min.is_none_or(|m| width + 1e-9 >= m) && self.stroke_max.is_none_or(|m| width <= m + 1e-9);
            checks.push(ok);
        }
        if let Some(cap) = self.stroke_cap {
            checks.push(node_has_stroke_cap(n, cap));
        }
        if let Some(join) = self.stroke_join {
            checks.push(node_has_stroke_join(n, join));
        }
        if self.opacity_min.is_some() || self.opacity_max.is_some() {
            let pct = (n.opacity as f64) * 100.0;
            let ok = self.opacity_min.is_none_or(|m| pct + OPACITY_EPS >= m) && self.opacity_max.is_none_or(|m| pct <= m + OPACITY_EPS);
            checks.push(ok);
        }
        if let Some(mode) = self.blend_mode {
            checks.push(n.blend == mode);
        }
    }

    fn check_text(&self, n: &Node, checks: &mut Vec<bool>) {
        let has_font = self.font_family.is_some() || self.font_style.is_some() || self.font_size_min.is_some() || self.font_size_max.is_some();
        if !has_font {
            return;
        }
        let NodeKind::Text(t) = &n.kind else {
            // In `any` mode push one false per configured criterion so non-text still behaves consistently.
            checks.push(false);
            return;
        };
        let scale = t.style_scale().map_or(1.0, |sc| sc.points);
        let run_fam = |r: &vectorcraft_doc::TextRun| {
            self.font_family.as_deref().is_none_or(|q| note_matches(&r.style.font_family, q, self.case_sensitive, false))
        };
        let run_sty = |r: &vectorcraft_doc::TextRun| {
            self.font_style.as_deref().is_none_or(|q| note_matches(&r.style.font_style, q, self.case_sensitive, false))
        };
        let run_size = |r: &vectorcraft_doc::TextRun| {
            let shown = r.style.size * scale;
            self.font_size_min.is_none_or(|m| shown + 1e-6 >= m) && self.font_size_max.is_none_or(|m| shown <= m + 1e-6)
        };
        match self.combinator {
            MatchCombinator::All => {
                checks.push(t.runs.iter().any(|r| run_fam(r) && run_sty(r) && run_size(r)));
            }
            MatchCombinator::Any => {
                if self.font_family.is_some() {
                    checks.push(t.runs.iter().any(run_fam));
                }
                if self.font_style.is_some() {
                    checks.push(t.runs.iter().any(run_sty));
                }
                if self.font_size_min.is_some() || self.font_size_max.is_some() {
                    checks.push(t.runs.iter().any(run_size));
                }
            }
        }
    }

    fn check_meta(&self, doc: &Document, n: &Node, checks: &mut Vec<bool>) {
        if self.min_points.is_some() || self.max_points.is_some() {
            let ok = n
                .path_data()
                .map(|p| p.anchor_count())
                .is_some_and(|c| self.min_points.is_none_or(|m| c >= m) && self.max_points.is_none_or(|m| c <= m));
            checks.push(ok);
        }
        if let Some(style_q) = &self.graphic_style {
            let actual = graphic_style_name(doc, n).unwrap_or("");
            checks.push(note_matches(actual, style_q, self.case_sensitive, self.whole_word));
        }
        if let Some(op) = self.overprint {
            let (ov_fill, ov_stroke) = overprint_flags(n);
            checks.push(match op {
                OverprintFilter::Fill => ov_fill,
                OverprintFilter::Stroke => ov_stroke,
                OverprintFilter::Either => ov_fill || ov_stroke,
                OverprintFilter::None => !ov_fill && !ov_stroke,
            });
        }
        if let Some(steps) = self.blend_steps {
            checks.push(matches!(&n.kind, NodeKind::Blend { spec, .. } if spec.spacing == BlendSpacing::Steps(steps)));
        }
        if let Some(sym_q) = &self.symbol {
            checks.push(
                matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if note_matches(symbol, sym_q, self.case_sensitive, self.whole_word)),
            );
        }
        if let Some(img_q) = &self.image {
            let ok = matches!(&n.kind, NodeKind::Image(img) if note_matches(image_label(img), img_q, self.case_sensitive, self.whole_word));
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
    color_target: ColorTarget,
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
    fn has_any_change(&self) -> bool {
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
            || self.remove != RemoveAction::None
    }

    fn has_transform(&self) -> bool {
        let rot = self.rotate_deg.unwrap_or(0.0);
        let sx = self.scale_x.map_or(1.0, |v| v / 100.0);
        let sy = self.scale_y.map_or(1.0, |v| v / 100.0);
        rot.abs() >= 1e-9 || (sx - 1.0).abs() >= 1e-9 || (sy - 1.0).abs() >= 1e-9
    }
}

fn node_has_stroke_cap(n: &Node, cap: LineCap) -> bool {
    match &n.kind {
        NodeKind::Text(t) => t.runs.iter().any(|r| !r.style.stroke.is_none() && r.style.stroke_cap == cap),
        _ => n.appearance.stroke().is_some_and(|s| !s.paint.is_none() && s.cap == cap),
    }
}

fn node_has_stroke_join(n: &Node, join: LineJoin) -> bool {
    match &n.kind {
        NodeKind::Text(t) => t.runs.iter().any(|r| !r.style.stroke.is_none() && r.style.stroke_join == join),
        _ => n.appearance.stroke().is_some_and(|s| !s.paint.is_none() && s.join == join),
    }
}

fn graphic_style_name<'a>(doc: &'a Document, n: &Node) -> Option<&'a str> {
    let id = n.extras().graphic_style?;
    doc.graphic_styles.iter().find(|s| s.id == id).map(|s| s.name.as_str())
}

fn image_label(img: &vectorcraft_doc::ImageObject) -> &str {
    img.link.as_ref().map(|l| l.path.as_str()).filter(|p| !p.is_empty()).unwrap_or(img.key.as_str())
}

fn overprint_flags(n: &Node) -> (bool, bool) {
    match &n.kind {
        NodeKind::Text(t) => (t.runs.iter().any(|r| r.style.overprint_fill), t.runs.iter().any(|r| r.style.overprint_stroke)),
        _ => {
            let f = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(l) if l.overprint));
            let s = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(l) if l.overprint));
            (f, s)
        }
    }
}

fn node_has_visible_paint_or_effects(n: &Node) -> bool {
    let any_visible_stroke = n.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none()));
    n.appearance.has_visible_fill() || any_visible_stroke || !n.appearance.effects.is_empty()
}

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
        if matches!(parent.kind, NodeKind::Compound { .. }) {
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

fn is_effectively_invisible(doc: &Document, n: &Node) -> bool {
    if is_active_clip_geometry(doc, n) {
        return false;
    }
    if n.opacity <= 0.0 {
        return true;
    }
    match &n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => !node_has_visible_paint_or_effects(n) && !has_painted_ancestor(doc, n),
        _ => false,
    }
}

fn has_protected_descendant(n: &Node, locks: &LockedArtboards<'_>) -> bool {
    n.children()
        .into_iter()
        .flatten()
        .any(|child| !child.visible || child.locked || child.is_template() || locks.holds_id(child.id) || has_protected_descendant(child, locks))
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
    let c = color_value(v).ok_or_else(|| bad(cmd, format!("`{key}`: not a colour: {v}")))?;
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

fn parse_non_empty_text(p: &Value, key: &str, cmd: &str) -> Result<Option<String>> {
    match text_param(p, key, cmd)? {
        Some(s) => {
            let trimmed = s.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
        }
        None => Ok(None),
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

fn parse_line_cap(v: Option<&str>, key: &str, cmd: &str) -> Result<Option<LineCap>> {
    let Some(s) = v else { return Ok(None) };
    match s.to_ascii_lowercase().as_str() {
        "" | "any" | "keep" => Ok(None),
        "butt" => Ok(Some(LineCap::Butt)),
        "round" => Ok(Some(LineCap::Round)),
        "square" => Ok(Some(LineCap::Square)),
        _ => Err(bad(cmd, format!("unknown `{key}`: \"{s}\""))),
    }
}

fn parse_line_join(v: Option<&str>, key: &str, cmd: &str) -> Result<Option<LineJoin>> {
    let Some(s) = v else { return Ok(None) };
    match s.to_ascii_lowercase().as_str() {
        "" | "any" | "keep" => Ok(None),
        "miter" => Ok(Some(LineJoin::Miter)),
        "round" => Ok(Some(LineJoin::Round)),
        "bevel" => Ok(Some(LineJoin::Bevel)),
        _ => Err(bad(cmd, format!("unknown `{key}`: \"{s}\""))),
    }
}

fn parse_overprint_filter(v: Option<&str>, cmd: &str) -> Result<Option<OverprintFilter>> {
    let Some(s) = v else { return Ok(None) };
    match s.to_ascii_lowercase().as_str() {
        "" | "any" => Ok(None),
        "fill" => Ok(Some(OverprintFilter::Fill)),
        "stroke" => Ok(Some(OverprintFilter::Stroke)),
        "either" => Ok(Some(OverprintFilter::Either)),
        "none" => Ok(Some(OverprintFilter::None)),
        _ => Err(bad(cmd, format!("unknown `overprint`: \"{s}\""))),
    }
}

fn parse_paint_kind(v: Option<&str>, key: &str, allow_dashed: bool, cmd: &str) -> Result<Option<PaintKindFilter>> {
    let Some(s) = v else { return Ok(None) };
    match s {
        "any" | "" => Ok(None),
        "none" => Ok(Some(PaintKindFilter::None)),
        "solid" => Ok(Some(PaintKindFilter::Solid)),
        "gradient" => Ok(Some(PaintKindFilter::Gradient)),
        "pattern" => Ok(Some(PaintKindFilter::Pattern)),
        "dashed" if allow_dashed => Ok(Some(PaintKindFilter::Dashed)),
        _ => Err(bad(cmd, format!("unknown `{key}`: \"{s}\""))),
    }
}

fn parse_object_type(v: Option<&str>, cmd: &str) -> Result<Option<ObjectTypeFilter>> {
    let Some(s) = v else { return Ok(None) };
    match s {
        "any" | "" => Ok(None),
        "path" => Ok(Some(ObjectTypeFilter::Path)),
        "openPath" => Ok(Some(ObjectTypeFilter::OpenPath)),
        "closedPath" => Ok(Some(ObjectTypeFilter::ClosedPath)),
        "strayPoint" => Ok(Some(ObjectTypeFilter::StrayPoint)),
        "compound" => Ok(Some(ObjectTypeFilter::Compound)),
        "group" => Ok(Some(ObjectTypeFilter::Group)),
        "clippingMask" => Ok(Some(ObjectTypeFilter::ClippingMask)),
        "text" => Ok(Some(ObjectTypeFilter::Text)),
        "image" => Ok(Some(ObjectTypeFilter::Image)),
        "symbol" => Ok(Some(ObjectTypeFilter::Symbol)),
        "blend" => Ok(Some(ObjectTypeFilter::Blend)),
        "envelope" => Ok(Some(ObjectTypeFilter::Envelope)),
        _ => Err(bad(cmd, format!("unknown `objectType`: \"{s}\""))),
    }
}

fn parse_query(s: &Session, p: &Value, color_mode: ColorMode, cmd: &str) -> Result<Query> {
    let scope = match str_param(p, "scope").unwrap_or("document") {
        "document" => Scope::Document,
        "selection" => Scope::Selection,
        "artboard" => Scope::Artboard(parse_opt_usize(p, "artboard", cmd)?.unwrap_or(0)),
        other => return Err(bad(cmd, format!("unknown `scope`: \"{other}\""))),
    };
    let mode = match str_param(p, "mode").unwrap_or("preview") {
        "replace" => SelectMode::Replace,
        "add" => SelectMode::Add,
        "remove" => SelectMode::Remove,
        "intersect" => SelectMode::Intersect,
        "preview" => SelectMode::Preview,
        other => return Err(bad(cmd, format!("unknown `mode`: \"{other}\""))),
    };
    let combinator = match str_param(p, "match").unwrap_or("all") {
        "all" => MatchCombinator::All,
        "any" => MatchCombinator::Any,
        other => return Err(bad(cmd, format!("unknown `match`: \"{other}\""))),
    };
    let max_tol = color_tolerance_max(color_mode);
    let tolerance = parse_opt_f64(p, "tolerance", cmd)?.unwrap_or(0.0);
    if tolerance < 0.0 || tolerance > max_tol {
        return Err(bad(cmd, format!("`tolerance` must be from 0 to {max_tol}")));
    }
    let blend_mode = match text_param(p, "blendMode", cmd)? {
        Some(s) if !s.is_empty() && !s.eq_ignore_ascii_case("any") => {
            Some(BlendMode::parse(s).ok_or_else(|| bad(cmd, format!("unknown `blendMode`: \"{s}\"")))?)
        }
        _ => None,
    };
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
        mode,
        combinator,
        hidden_layers: switch_or(p, "hiddenLayers", false, cmd)?,
        locked_layers: switch_or(p, "lockedLayers", false, cmd)?,
        include_tints: switch_or(p, "includeTints", true, cmd)?,
        tolerance,
        fill_color: parse_paint_filter(s, p, "fillColor", cmd)?,
        stroke_color: parse_paint_filter(s, p, "strokeColor", cmd)?,
        any_color: parse_paint_filter(s, p, "anyColor", cmd)?,
        fill_type: parse_paint_kind(str_param(p, "fillType"), "fillType", false, cmd)?,
        stroke_type: parse_paint_kind(str_param(p, "strokeType"), "strokeType", true, cmd)?,
        stroke_min,
        stroke_max,
        stroke_cap: parse_line_cap(str_param(p, "strokeCap"), "strokeCap", cmd)?,
        stroke_join: parse_line_join(str_param(p, "strokeJoin"), "strokeJoin", cmd)?,
        opacity_min,
        opacity_max,
        blend_mode,
        object_type: parse_object_type(str_param(p, "objectType"), cmd)?,
        min_points: parse_opt_usize(p, "minPoints", cmd)?,
        max_points: parse_opt_usize(p, "maxPoints", cmd)?,
        font_family: parse_non_empty_text(p, "fontFamily", cmd)?,
        font_style: parse_non_empty_text(p, "fontStyle", cmd)?,
        font_size_min,
        font_size_max,
        graphic_style: parse_non_empty_text(p, "graphicStyle", cmd)?,
        overprint: parse_overprint_filter(str_param(p, "overprint"), cmd)?,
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
    let color_target = match str_param(p, "colorTarget").unwrap_or("both") {
        "both" => ColorTarget::Both,
        "fill" => ColorTarget::Fill,
        "stroke" => ColorTarget::Stroke,
        other => return Err(bad(cmd, format!("unknown `colorTarget`: \"{other}\""))),
    };
    let remove = match str_param(p, "remove").unwrap_or("none") {
        "none" | "" => RemoveAction::None,
        "objects" => RemoveAction::Objects,
        "invisible" => RemoveAction::Invisible,
        "fill" => RemoveAction::Fill,
        "stroke" => RemoveAction::Stroke,
        "effects" => RemoveAction::Effects,
        "overprint" => RemoveAction::Overprint,
        other => return Err(bad(cmd, format!("unknown `remove`: \"{other}\""))),
    };
    let stroke_width = parse_opt_f64(p, "replaceStrokeWidth", cmd)?;
    if stroke_width.is_some_and(|v| v < 0.0) {
        return Err(bad(cmd, "`replaceStrokeWidth` must be non-negative"));
    }
    let opacity = parse_opt_f64(p, "replaceOpacity", cmd)?;
    if opacity.is_some_and(|v| !(0.0..=100.0).contains(&v)) {
        return Err(bad(cmd, "`replaceOpacity` must be from 0 to 100"));
    }
    let blend_mode = match text_param(p, "replaceBlendMode", cmd)? {
        Some(s) if !s.is_empty() && !s.eq_ignore_ascii_case("keep") => {
            Some(BlendMode::parse(s).ok_or_else(|| bad(cmd, format!("unknown `replaceBlendMode`: \"{s}\"")))?)
        }
        _ => None,
    };
    let font_size = parse_opt_f64(p, "replaceFontSize", cmd)?;
    if font_size.is_some_and(|v| v <= 0.0) {
        return Err(bad(cmd, "`replaceFontSize` must be positive"));
    }
    let blend_steps = parse_opt_u32(p, "replaceBlendSteps", cmd)?;
    if blend_steps.is_some_and(|v| v == 0 || v > 1000) {
        return Err(bad(cmd, "`replaceBlendSteps` must be from 1 to 1000"));
    }
    let simplify_tolerance = parse_opt_f64(p, "simplifyTolerance", cmd)?;
    if simplify_tolerance.is_some_and(|v| v <= 0.0) {
        return Err(bad(cmd, "`simplifyTolerance` must be positive"));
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
        color_target,
        stroke_width,
        stroke_cap: parse_line_cap(str_param(p, "replaceStrokeCap"), "replaceStrokeCap", cmd)?,
        stroke_join: parse_line_join(str_param(p, "replaceStrokeJoin"), "replaceStrokeJoin", cmd)?,
        opacity,
        blend_mode,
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
        remove,
    })
}

fn has_dash(n: &Node) -> bool {
    n.appearance.stroke().is_some_and(|s| s.dash.is_some())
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
        ObjectTypeFilter::ClippingMask => matches!(n.kind, NodeKind::Path { clipping: true, .. }),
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

/// Collect candidate nodes in paint order, along with flags for whether the node is effectively
/// hidden or locked (including artboard locks and isolation boundaries).
fn collect_candidates(doc: &Document, iso: Option<NodeId>, selection: &[NodeId], query: &Query, cmd: &str) -> Result<Vec<(NodeId, bool, bool)>> {
    let artboard_rect = match query.scope {
        Scope::Artboard(idx) => {
            let ab = doc.artboards.get(idx).ok_or_else(|| bad(cmd, format!("no artboard at index {idx}")))?;
            Some(ab.rect)
        }
        Scope::Document | Scope::Selection => None,
    };
    let symbols = doc.symbol_boxes();
    let locks = doc.locked_artboards();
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
                sel: &HashSet<NodeId>,
                locks: &LockedArtboards<'_>,
                visit: &mut impl FnMut(&Node, bool, bool, bool),
            ) {
                let hidden = hidden_anc || !n.visible;
                let locked = locked_anc || n.locked || locks.holds_id(n.id);
                let is_sel = under_sel || sel.contains(&n.id);
                visit(n, hidden, locked, is_sel);
                if !matches!(n.kind, NodeKind::Compound { .. }) {
                    for c in n.children().into_iter().flatten() {
                        walk_sel(c, hidden, locked, is_sel, sel, locks, visit);
                    }
                }
            }
            for layer in &doc.layers {
                walk_sel(layer, false, false, false, &sel, &locks, &mut visit);
            }
        }
        Scope::Document | Scope::Artboard(_) => {
            if !query.hidden_layers && !query.locked_layers {
                walk_selectable(doc, iso, |n| {
                    if is_art_object(n) && in_scope(n) {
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
                    locks: &LockedArtboards<'_>,
                    in_scope: &impl Fn(&Node) -> bool,
                    out: &mut Vec<(NodeId, bool, bool)>,
                ) {
                    let hidden = hidden_anc || !n.visible;
                    let locked = locked_anc || n.locked || locks.holds_id(n.id);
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
                                walk_all(c, hidden_anc || !root.visible, locked_anc || root.locked, query, &locks, &in_scope, &mut out);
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
    let st = s.doc()?;
    let color_mode = st.doc.color_mode;
    let query = parse_query(s, p, color_mode, C)?;
    let candidates = collect_candidates(&st.doc, st.isolation, &st.selection.objects, &query, C)?;
    let hits: Vec<NodeId> = candidates
        .into_iter()
        .filter(|(id, _, _)| st.doc.node(*id).is_some_and(|n| query.matches(&st.doc, n, color_mode)))
        .map(|(id, _, _)| id)
        .collect();
    let count = hits.len();
    let ids: Vec<u64> = hits.iter().map(|id| id.0).collect();

    if query.mode == SelectMode::Preview {
        return Ok(json!({ "count": count, "ids": ids }));
    }
    let existing = st.selection.objects.clone();
    let next: Vec<NodeId> = match query.mode {
        SelectMode::Replace | SelectMode::Preview => hits,
        SelectMode::Add => {
            let seen: HashSet<NodeId> = existing.iter().copied().collect();
            existing.into_iter().chain(hits.into_iter().filter(|id| !seen.contains(id))).collect()
        }
        SelectMode::Remove => {
            let drop: HashSet<NodeId> = hits.into_iter().collect();
            existing.into_iter().filter(|id| !drop.contains(id)).collect()
        }
        SelectMode::Intersect => {
            let keep: HashSet<NodeId> = hits.into_iter().collect();
            existing.into_iter().filter(|id| keep.contains(id)).collect()
        }
    };
    s.select(|_, sel| {
        sel.set(next);
    })?;
    let committed: Vec<u64> = s.doc()?.selection.objects.iter().map(|id| id.0).collect();
    Ok(json!({ "count": committed.len(), "matched": count, "ids": committed }))
}

fn used(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "art.used";
    let st = s.doc()?;
    let hidden_layers = switch_or(p, "hiddenLayers", false, C)?;
    let locked_layers = switch_or(p, "lockedLayers", false, C)?;
    let query = parse_query(s, &json!({ "hiddenLayers": hidden_layers, "lockedLayers": locked_layers }), st.doc.color_mode, C)?;
    // Document-wide inventory stays independent of isolation mode.
    let candidates = collect_candidates(&st.doc, None, &[], &query, C)?;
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
        match &n.kind {
            NodeKind::Text(t) => {
                for r in &t.runs {
                    if let Some(c) = r.style.fill.color() {
                        push_unique(colors.entry(c.to_hex()).or_default(), raw_id);
                    }
                    if let Some(c) = r.style.stroke.color() {
                        push_unique(colors.entry(c.to_hex()).or_default(), raw_id);
                    }
                    push_unique(fonts.entry((r.style.font_family.clone(), r.style.font_style.clone())).or_default(), raw_id);
                }
            }
            _ => {
                for item in &n.appearance.items {
                    let paint = match item {
                        AppearanceItem::Fill(f) => &f.paint,
                        AppearanceItem::Stroke(s) => &s.paint,
                    };
                    if let Some(c) = paint.color() {
                        push_unique(colors.entry(c.to_hex()).or_default(), raw_id);
                    }
                }
            }
        }
        if let Some(style_name) = graphic_style_name(&st.doc, n) {
            push_unique(styles.entry(style_name.to_string()).or_default(), raw_id);
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            push_unique(symbols.entry(symbol.clone()).or_default(), raw_id);
        }
        if let NodeKind::Image(img) = &n.kind {
            push_unique(images.entry(image_label(img).to_string()).or_default(), raw_id);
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

fn apply_node_changes(n: &mut Node, query: &Query, spec: &ReplaceSpec, color_mode: ColorMode, allow_transform: bool, cmd: &str) -> Result<()> {
    apply_paint_changes(n, query, spec, color_mode);
    apply_stroke_and_appearance_changes(n, spec);
    apply_text_and_path_changes(n, spec, cmd)?;
    if allow_transform {
        apply_transform(n, spec);
    }
    apply_meta_and_removals(n, spec);
    Ok(())
}

fn apply_paint_changes(n: &mut Node, query: &Query, spec: &ReplaceSpec, color_mode: ColorMode) {
    if let Some(target) = &spec.color {
        let new_paint = filter_to_paint(target);
        let match_fill = spec.fill_color.is_none()
            && matches!(spec.color_target, ColorTarget::Both | ColorTarget::Fill)
            && match query.fill_color.as_ref().or(query.any_color.as_ref()) {
                Some(f) => paint_matches(&fill_of(n), f, query.tolerance, query.include_tints, color_mode),
                None => !fill_of(n).is_none(),
            };
        let match_stroke = spec.stroke_color.is_none()
            && matches!(spec.color_target, ColorTarget::Both | ColorTarget::Stroke)
            && match query.stroke_color.as_ref().or(query.any_color.as_ref()) {
                Some(f) => paint_matches(&stroke_of(n).0, f, query.tolerance, query.include_tints, color_mode),
                None => !stroke_of(n).0.is_none(),
            };
        if match_fill {
            set_node_fill(n, new_paint.clone());
        }
        if match_stroke {
            set_node_stroke(n, new_paint);
        }
    }
    if let Some(f) = &spec.fill_color {
        set_node_fill(n, filter_to_paint(f));
    }
    if let Some(f) = &spec.stroke_color {
        set_node_stroke(n, filter_to_paint(f));
    }
}

fn apply_stroke_and_appearance_changes(n: &mut Node, spec: &ReplaceSpec) {
    if let Some(width) = spec.stroke_width {
        set_node_stroke_width(n, width);
    }
    if spec.stroke_cap.is_some() || spec.stroke_join.is_some() {
        if let NodeKind::Text(t) = &mut n.kind {
            for r in &mut t.runs {
                if r.style.stroke.is_none() {
                    continue;
                }
                if let Some(cap) = spec.stroke_cap {
                    r.style.stroke_cap = cap;
                }
                if let Some(join) = spec.stroke_join {
                    r.style.stroke_join = join;
                }
            }
        } else if let Some(st) = n.appearance.stroke_mut()
            && !st.paint.is_none()
        {
            if let Some(cap) = spec.stroke_cap {
                st.cap = cap;
            }
            if let Some(join) = spec.stroke_join {
                st.join = join;
            }
        }
    }
    if let Some(opacity_pct) = spec.opacity {
        n.opacity = (opacity_pct / 100.0).clamp(0.0, 1.0) as f32;
    }
    if let Some(mode) = spec.blend_mode {
        n.blend = mode;
    }
}

fn apply_text_and_path_changes(n: &mut Node, spec: &ReplaceSpec, cmd: &str) -> Result<()> {
    if (spec.font_family.is_some() || spec.font_style.is_some() || spec.font_size.is_some())
        && let NodeKind::Text(t) = &mut n.kind
    {
        let local_size = match spec.font_size {
            Some(sz) => Some(local_type_value(t, sz, (0.1, 1296.0), false, cmd)?),
            None => None,
        };
        for r in &mut t.runs {
            if let Some(fam) = &spec.font_family {
                r.style.font_family = fam.clone();
            }
            if let Some(sty) = &spec.font_style {
                r.style.font_style = sty.clone();
            }
            if let Some(sz) = local_size {
                r.style.size = sz;
            }
        }
    }
    if let Some(steps) = spec.blend_steps
        && let NodeKind::Blend { spec: blend_spec, .. } = &mut n.kind
    {
        blend_spec.spacing = BlendSpacing::Steps(steps);
    }
    if let Some(tol) = spec.simplify_tolerance
        && let NodeKind::Path { path, live, .. } = &mut n.kind
    {
        let opts = po::SimplifyOptions { tolerance: tol.clamp(1e-4, 1e4), ..Default::default() };
        let simplified = po::simplify_with(path, &opts);
        if simplified != *path {
            *path = simplified;
            *live = None;
        }
    }
    Ok(())
}

fn apply_transform(n: &mut Node, spec: &ReplaceSpec) {
    if !spec.has_transform() {
        return;
    }
    let rot = spec.rotate_deg.unwrap_or(0.0);
    let sx = spec.scale_x.map_or(1.0, |v| v / 100.0);
    let sy = spec.scale_y.map_or(1.0, |v| v / 100.0);
    if let Some(bounds) = n.geometric_bounds() {
        let c = bounds.center();
        let v = Vec2::new(c.x, c.y);
        let xf = Affine::translate(v) * craft_geom::rotate_deg(rot) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-v);
        n.transform(xf, Scaling::default());
    }
}

fn apply_meta_and_removals(n: &mut Node, spec: &ReplaceSpec) {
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
    match spec.remove {
        RemoveAction::Fill => clear_all_fills(n),
        RemoveAction::Stroke => clear_all_strokes(n),
        RemoveAction::Effects => {
            n.appearance.effects.clear();
            for item in &mut n.appearance.items {
                item.effects_mut().clear();
            }
        }
        RemoveAction::Overprint => clear_overprint(n),
        RemoveAction::None | RemoveAction::Objects | RemoveAction::Invisible => {}
    }
}

fn clear_all_fills(n: &mut Node) {
    match &mut n.kind {
        NodeKind::Text(t) => {
            for r in &mut t.runs {
                r.style.fill = Paint::None;
            }
        }
        _ => {
            for item in &mut n.appearance.items {
                if let AppearanceItem::Fill(f) = item {
                    f.paint = Paint::None;
                }
            }
        }
    }
}

fn clear_all_strokes(n: &mut Node) {
    match &mut n.kind {
        NodeKind::Text(t) => {
            for r in &mut t.runs {
                r.style.stroke = Paint::None;
            }
        }
        _ => {
            for item in &mut n.appearance.items {
                if let AppearanceItem::Stroke(s) = item {
                    s.paint = Paint::None;
                }
            }
        }
    }
}

fn clear_overprint(n: &mut Node) {
    for item in &mut n.appearance.items {
        match item {
            AppearanceItem::Fill(l) => l.overprint = false,
            AppearanceItem::Stroke(l) => l.overprint = false,
        }
    }
    if let NodeKind::Text(t) = &mut n.kind {
        for r in &mut t.runs {
            r.style.overprint_fill = false;
            r.style.overprint_stroke = false;
        }
    }
}

fn set_node_fill(n: &mut Node, paint: Paint) {
    match &mut n.kind {
        NodeKind::Text(t) => {
            for r in &mut t.runs {
                if r.style.fill != paint {
                    r.style.fill = paint.clone();
                }
            }
        }
        _ => {
            if paint.is_none() && n.appearance.fill_paint().is_none() {
                return;
            }
            if n.appearance.fill_paint() != paint {
                n.appearance.set_fill(paint);
            }
        }
    }
}

fn set_node_stroke(n: &mut Node, paint: Paint) {
    match &mut n.kind {
        NodeKind::Text(t) => {
            for r in &mut t.runs {
                if r.style.stroke != paint {
                    r.style.stroke = paint.clone();
                }
            }
        }
        _ => {
            if paint.is_none() && n.appearance.stroke_paint().is_none() {
                return;
            }
            if n.appearance.stroke_paint() != paint {
                n.appearance.set_stroke(paint);
            }
        }
    }
}

fn set_node_stroke_width(n: &mut Node, width: f64) {
    match &mut n.kind {
        NodeKind::Text(t) => {
            for r in &mut t.runs {
                if !r.style.stroke.is_none() {
                    r.style.stroke_width = width;
                }
            }
        }
        _ => {
            if let Some(st) = n.appearance.stroke_mut()
                && !st.paint.is_none()
            {
                st.width = width;
            }
        }
    }
}

fn has_matched_ancestor(doc: &Document, id: NodeId, matched_set: &HashSet<NodeId>) -> bool {
    let Some(anc) = doc.ancestry(id) else { return false };
    anc.iter().take(anc.len().saturating_sub(1)).any(|aid| matched_set.contains(aid))
}

fn replace(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "art.replace";
    let (color_mode, iso, sel_objects) = {
        let st = s.doc()?;
        (st.doc.color_mode, st.isolation, st.selection.objects.clone())
    };
    let query = parse_query(s, p, color_mode, C)?;
    let spec = parse_replace(s, p, C)?;
    if !spec.has_any_change() {
        return Err(bad(C, "specify at least one replacement or removal"));
    }
    let result = edit_if_changed(s, "Replace Art", |orig, doc| {
        let candidates = collect_candidates(orig, iso, &sel_objects, &query, C)?;
        let locks = orig.locked_artboards();
        let matched_eligible: HashSet<NodeId> = candidates
            .iter()
            .filter(|(id, is_hidden, is_locked)| {
                !*is_hidden
                    && !*is_locked
                    && orig.node(*id).is_some_and(|n| !has_protected_descendant(n, &locks) && query.matches(orig, n, color_mode))
            })
            .map(|(id, _, _)| *id)
            .collect();

        let mut matched = 0usize;
        let mut changed = 0usize;
        let mut locked = 0usize;
        let mut hidden = 0usize;
        let mut to_remove: Vec<NodeId> = Vec::new();
        let mut not_removed: Vec<Value> = Vec::new();

        for (id, is_hidden, is_locked) in candidates {
            let Some(orig_node) = orig.node(id) else { continue };
            if !query.matches(orig, orig_node, color_mode) {
                continue;
            }
            matched += 1;
            if is_locked {
                locked += 1;
                continue;
            }
            if is_hidden {
                hidden += 1;
                continue;
            }
            match spec.remove {
                RemoveAction::Objects => {
                    if has_protected_descendant(orig_node, &locks) {
                        not_removed.push(json!({ "id": id.0, "reason": "contains hidden or locked descendants" }));
                    } else {
                        to_remove.push(id);
                    }
                    continue;
                }
                RemoveAction::Invisible => {
                    if is_effectively_invisible(orig, orig_node) {
                        if has_protected_descendant(orig_node, &locks) {
                            not_removed.push(json!({ "id": id.0, "reason": "contains hidden or locked descendants" }));
                        } else {
                            to_remove.push(id);
                        }
                    }
                    continue;
                }
                _ => {}
            }
            let allow_transform =
                spec.has_transform() && !has_matched_ancestor(orig, id, &matched_eligible) && !has_protected_descendant(orig_node, &locks);
            if let Some(node) = doc.node_mut(id) {
                apply_node_changes(node, &query, &spec, color_mode, allow_transform, C)?;
                if node != orig_node {
                    changed += 1;
                }
            }
        }
        if matches!(spec.remove, RemoveAction::Objects | RemoveAction::Invisible) {
            for id in to_remove.into_iter().rev() {
                if doc.node(id).is_none() {
                    continue;
                }
                match doc.remove(id) {
                    Ok(_) => changed += 1,
                    Err(e) => not_removed.push(json!({ "id": id.0, "reason": e.to_string() })),
                }
            }
        }
        let mut out = json!({ "count": matched, "changed": changed, "notChanged": { "locked": locked, "hidden": hidden } });
        if !not_removed.is_empty() {
            out["notRemoved"] = json!(not_removed);
        }
        Ok((out, changed > 0))
    })?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;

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
}
