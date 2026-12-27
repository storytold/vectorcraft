//! Advanced Find & Replace Art: non-modal graphic search, selection refinement, bulk attribute
//! replacement, and global used-asset inventory across the document, active artboard, or selection.
//!
//! Three commands back the dockable **Advanced Find & Replace Art** panel (and remain directly
//! callable from scripts, Actions, and MCP):
//! - `art.find` (query): matches objects against structured criteria and either previews the match
//!   count (`mode: "preview"`) or updates the selection (`replace` / `add` / `remove` / `intersect`).
//! - `art.replace`: finds matching objects with the same matcher and applies attribute replacements,
//!   per-object transforms, simplify, or removals as a single undo step (recording none when nothing
//!   changes).
//! - `art.used` (query): returns a document-wide inventory of used colors, fonts, graphic styles,
//!   symbols, images, and names with their matching object IDs for simultaneous multi-category
//!   selection.

use std::collections::{BTreeMap, HashSet};

use craft_geom::{Affine, Vec2};
use craft_pathops as po;
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{AppearanceItem, BlendSpacing, ColorMode, Document, LineCap, LineJoin, Node, NodeId, NodeKind, Scaling};

use super::colorcmds::edit_if_changed;
use super::select::{note_matches, on_artboard, same_paint, walk_selectable};
use super::wand::{color_tolerance_max, fill_of, similar_paint, stroke_of};
use super::{CommandSpec, Result, Session, bad, cmd, color_value, has_doc, str_param, switch_or, text_param};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "art.find",
            "Find Art",
            [],
            None,
            "{scope?: \"document\"|\"artboard\"|\"selection\" (default \"document\"), artboard?: index (0-based; default 0), mode?: \"replace\"|\"add\"|\"remove\"|\"intersect\"|\"preview\" (default \"replace\"), match?: \"all\"|\"any\" (default \"all\"), hiddenLayers?: false, lockedLayers?: false, includeTints?: true, tolerance?: number (RGB 0..255, CMYK 0..100; default 0), fillColor?: colour|\"none\", strokeColor?: colour|\"none\", anyColor?: colour|\"none\", fillType?: \"any\"|\"none\"|\"solid\"|\"gradient\"|\"pattern\", strokeType?: \"any\"|\"none\"|\"solid\"|\"gradient\"|\"pattern\"|\"dashed\", strokeMin?: pt, strokeMax?: pt, strokeCap?: \"any\"|\"butt\"|\"round\"|\"square\", strokeJoin?: \"any\"|\"miter\"|\"round\"|\"bevel\", opacityMin?: 0..100, opacityMax?: 0..100, blendMode?: string, objectType?: \"any\"|\"path\"|\"openPath\"|\"closedPath\"|\"strayPoint\"|\"compound\"|\"group\"|\"clippingMask\"|\"text\"|\"image\"|\"symbol\"|\"blend\"|\"envelope\", minPoints?: n, maxPoints?: n, fontFamily?: string, fontStyle?: string, fontSizeMin?: pt, fontSizeMax?: pt, graphicStyle?: string, overprint?: \"any\"|\"fill\"|\"stroke\"|\"either\"|\"none\", blendSteps?: n, symbol?: string, image?: string, name?: string, note?: string, caseSensitive?: false, wholeWord?: false} match objects by graphic and object attributes. In `preview` mode the selection is untouched; otherwise it is updated according to `mode` → {count, ids}",
            has_doc,
            find
        ),
        cmd!(
            "art.replace",
            "Replace Art",
            [],
            None,
            "{...same filters as art.find, replaceFillColor?: colour|\"none\", replaceStrokeColor?: colour|\"none\", replaceColor?: colour|\"none\", colorTarget?: \"both\"|\"fill\"|\"stroke\" (default \"both\"), replaceStrokeWidth?: pt (>= 0), replaceStrokeCap?: \"butt\"|\"round\"|\"square\", replaceStrokeJoin?: \"miter\"|\"round\"|\"bevel\", replaceOpacity?: 0..100, replaceBlendMode?: string, replaceFontFamily?: string, replaceFontStyle?: string, replaceFontSize?: pt (> 0), replaceBlendSteps?: n (>= 1), simplifyTolerance?: pt (> 0), rotateDeg?: number, scaleX?: percent (> 0), scaleY?: percent (> 0), replaceName?: string, replaceNote?: string, remove?: \"none\"|\"objects\"|\"invisible\"|\"fill\"|\"stroke\"|\"effects\"|\"overprint\" (default \"none\")} replace graphic attributes, apply per-object transforms, simplify paths, or remove attributes/objects on matching selectable art in a single undo step (records none when nothing changes). Hidden and locked objects are never modified and are counted in `notChanged` → {count, changed, notChanged: {locked, hidden}}",
            has_doc,
            replace
        ),
        cmd!(
            query "art.used",
            "Used Art Inventory",
            [],
            None,
            "{hiddenLayers?: false, lockedLayers?: false} return a document-wide inventory of used colors, fonts, graphic styles, symbols, images, and names with matching object IDs → {colors, fonts, styles, symbols, images, names}",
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
    fn has_any_predicate(&self) -> bool {
        self.fill_color.is_some()
            || self.stroke_color.is_some()
            || self.any_color.is_some()
            || self.fill_type.is_some()
            || self.stroke_type.is_some()
            || self.stroke_min.is_some()
            || self.stroke_max.is_some()
            || self.stroke_cap.is_some()
            || self.stroke_join.is_some()
            || self.opacity_min.is_some()
            || self.opacity_max.is_some()
            || self.blend_mode.is_some()
            || self.object_type.is_some()
            || self.min_points.is_some()
            || self.max_points.is_some()
            || self.font_family.is_some()
            || self.font_style.is_some()
            || self.font_size_min.is_some()
            || self.font_size_max.is_some()
            || self.graphic_style.is_some()
            || self.overprint.is_some()
            || self.blend_steps.is_some()
            || self.symbol.is_some()
            || self.image.is_some()
            || self.name.is_some()
            || self.note.is_some()
    }

    fn matches(&self, doc: &Document, n: &Node, color_mode: ColorMode) -> bool {
        let mut checks: Vec<bool> = Vec::new();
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
        if self.stroke_min.is_some() || self.stroke_max.is_some() {
            let (paint, width) = stroke_of(n);
            let ok = if paint.is_none() {
                false
            } else {
                let min_ok = self.stroke_min.is_none_or(|m| width + 1e-9 >= m);
                let max_ok = self.stroke_max.is_none_or(|m| width <= m + 1e-9);
                min_ok && max_ok
            };
            checks.push(ok);
        }
        if let Some(cap) = self.stroke_cap {
            checks.push(n.appearance.stroke().is_some_and(|s| !s.paint.is_none() && s.cap == cap));
        }
        if let Some(join) = self.stroke_join {
            checks.push(n.appearance.stroke().is_some_and(|s| !s.paint.is_none() && s.join == join));
        }
        if self.opacity_min.is_some() || self.opacity_max.is_some() {
            let pct = (n.opacity as f64) * 100.0;
            let min_ok = self.opacity_min.is_none_or(|m| pct + 1e-6 >= m);
            let max_ok = self.opacity_max.is_none_or(|m| pct <= m + 1e-6);
            checks.push(min_ok && max_ok);
        }
        if let Some(mode) = self.blend_mode {
            checks.push(n.blend == mode);
        }
        if let Some(kind) = self.object_type {
            checks.push(object_type_matches(n, kind));
        }
        if self.min_points.is_some() || self.max_points.is_some() {
            let pts = n.path_data().map(|p| p.anchor_count());
            let ok = pts.is_some_and(|c| self.min_points.is_none_or(|m| c >= m) && self.max_points.is_none_or(|m| c <= m));
            checks.push(ok);
        }
        if self.font_family.is_some() || self.font_style.is_some() || self.font_size_min.is_some() || self.font_size_max.is_some() {
            let ok = match &n.kind {
                NodeKind::Text(t) => t.runs.iter().any(|r| {
                    let fam_ok = self.font_family.as_deref().is_none_or(|q| note_matches(&r.style.font_family, q, self.case_sensitive, false));
                    let sty_ok = self.font_style.as_deref().is_none_or(|q| note_matches(&r.style.font_style, q, self.case_sensitive, false));
                    let min_ok = self.font_size_min.is_none_or(|m| r.style.size + 1e-9 >= m);
                    let max_ok = self.font_size_max.is_none_or(|m| r.style.size <= m + 1e-9);
                    fam_ok && sty_ok && min_ok && max_ok
                }),
                _ => false,
            };
            checks.push(ok);
        }
        if let Some(style_q) = &self.graphic_style {
            let actual = graphic_style_name(doc, n).unwrap_or("");
            checks.push(note_matches(actual, style_q, self.case_sensitive, self.whole_word));
        }
        if let Some(op) = self.overprint {
            let (ov_fill, ov_stroke) = overprint_flags(n);
            let ok = match op {
                OverprintFilter::Fill => ov_fill,
                OverprintFilter::Stroke => ov_stroke,
                OverprintFilter::Either => ov_fill || ov_stroke,
                OverprintFilter::None => !ov_fill && !ov_stroke,
            };
            checks.push(ok);
        }
        if let Some(steps) = self.blend_steps {
            let ok = matches!(&n.kind, NodeKind::Blend { spec, .. } if spec.spacing == BlendSpacing::Steps(steps));
            checks.push(ok);
        }
        if let Some(sym_q) = &self.symbol {
            let ok = matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if note_matches(symbol, sym_q, self.case_sensitive, self.whole_word));
            checks.push(ok);
        }
        if let Some(img_q) = &self.image {
            let ok = match &n.kind {
                NodeKind::Image(img) => {
                    let label = image_label(img);
                    note_matches(label, img_q, self.case_sensitive, self.whole_word)
                }
                _ => false,
            };
            checks.push(ok);
        }
        if let Some(name) = &self.name {
            let actual = n.name.as_deref().unwrap_or("");
            checks.push(note_matches(actual, name, self.case_sensitive, self.whole_word));
        }
        if let Some(note) = &self.note {
            let actual = n.extras().attrs.as_deref().map_or("", |a| a.note.as_str());
            checks.push(note_matches(actual, note, self.case_sensitive, self.whole_word));
        }
        if checks.is_empty() {
            return true;
        }
        match self.combinator {
            MatchCombinator::All => checks.into_iter().all(|c| c),
            MatchCombinator::Any => checks.into_iter().any(|c| c),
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

fn is_effectively_invisible(n: &Node) -> bool {
    if n.opacity <= 0.0 {
        return true;
    }
    match &n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
            !n.appearance.has_visible_fill()
                && n.appearance.stroke().is_none_or(|s| !s.visible || s.paint.is_none())
                && n.appearance.effects.is_empty()
        }
        _ => false,
    }
}

fn parse_paint_filter(p: &Value, key: &str, cmd: &str) -> Result<Option<PaintFilter>> {
    let Some(v) = super::given(p, key) else { return Ok(None) };
    if v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("none")) {
        return Ok(Some(PaintFilter::None));
    }
    let c = color_value(v).ok_or_else(|| bad(cmd, format!("`{key}`: not a colour: {v}")))?;
    Ok(Some(PaintFilter::Color(c)))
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

fn parse_query(p: &Value, color_mode: ColorMode, cmd: &str) -> Result<Query> {
    let scope = match str_param(p, "scope").unwrap_or("document") {
        "document" => Scope::Document,
        "selection" => Scope::Selection,
        "artboard" => Scope::Artboard(parse_opt_usize(p, "artboard", cmd)?.unwrap_or(0)),
        other => return Err(bad(cmd, format!("unknown `scope`: \"{other}\""))),
    };
    let mode = match str_param(p, "mode").unwrap_or("replace") {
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
        fill_color: parse_paint_filter(p, "fillColor", cmd)?,
        stroke_color: parse_paint_filter(p, "strokeColor", cmd)?,
        any_color: parse_paint_filter(p, "anyColor", cmd)?,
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

fn parse_replace(p: &Value, cmd: &str) -> Result<ReplaceSpec> {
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
        fill_color: parse_paint_filter(p, "replaceFillColor", cmd)?,
        stroke_color: parse_paint_filter(p, "replaceStrokeColor", cmd)?,
        color: parse_paint_filter(p, "replaceColor", cmd)?,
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
            let target_paint = Paint::solid(*target);
            if tolerance > 0.0 {
                similar_paint(actual, &target_paint, tolerance, mode)
            } else if same_paint(actual, &target_paint, !include_tints) {
                true
            } else if include_tints {
                actual.color().is_some_and(|c| c.to_hex() == target.to_hex())
            } else {
                false
            }
        }
    }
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
        ObjectTypeFilter::OpenPath => n.path_data().is_some_and(|p| !p.is_closed()),
        ObjectTypeFilter::ClosedPath => n.path_data().is_some_and(|p| p.is_closed()),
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

/// Whether `n` is an art object worth matching (skips layers and ruler guides).
fn is_art_object(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Layer { .. }) && !n.is_ruler_guide()
}

/// Collect candidate nodes in paint order, along with flags for whether the node is effectively
/// hidden or locked (when `hidden_layers` / `locked_layers` are requested).
fn collect_candidates(doc: &Document, iso: Option<NodeId>, selection: &[NodeId], query: &Query, cmd: &str) -> Result<Vec<(NodeId, bool, bool)>> {
    let artboard_rect = match query.scope {
        Scope::Artboard(idx) => {
            let ab = doc.artboards.get(idx).ok_or_else(|| bad(cmd, format!("no artboard at index {idx}")))?;
            Some(ab.rect)
        }
        Scope::Document | Scope::Selection => None,
    };
    let symbols = doc.symbol_boxes();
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
                visit: &mut impl FnMut(&Node, bool, bool, bool),
            ) {
                let hidden = hidden_anc || !n.visible;
                let locked = locked_anc || n.locked;
                let is_sel = under_sel || sel.contains(&n.id);
                visit(n, hidden, locked, is_sel);
                if !matches!(n.kind, NodeKind::Compound { .. }) {
                    for c in n.children().into_iter().flatten() {
                        walk_sel(c, hidden, locked, is_sel, sel, visit);
                    }
                }
            }
            for layer in &doc.layers {
                walk_sel(layer, false, false, false, &sel, &mut visit);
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
                    in_scope: &impl Fn(&Node) -> bool,
                    out: &mut Vec<(NodeId, bool, bool)>,
                ) {
                    let hidden = hidden_anc || !n.visible;
                    let locked = locked_anc || n.locked;
                    if (hidden && !query.hidden_layers) || (locked && !query.locked_layers) {
                        return;
                    }
                    if is_art_object(n) && in_scope(n) {
                        out.push((n.id, hidden, locked));
                    }
                    if !matches!(n.kind, NodeKind::Compound { .. }) {
                        for c in n.children().into_iter().flatten() {
                            walk_all(c, hidden, locked, query, in_scope, out);
                        }
                    }
                }
                for layer in &doc.layers {
                    walk_all(layer, false, false, query, &in_scope, &mut out);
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
    let query = parse_query(p, color_mode, C)?;
    if !query.has_any_predicate() && query.mode == SelectMode::Preview {
        // Still allow previewing scope count cleanly when no filter is set.
    }
    let candidates = collect_candidates(&st.doc, st.isolation, &st.selection.objects, &query, C)?;
    let hits: Vec<NodeId> = candidates
        .into_iter()
        .filter(|(id, _, _)| st.doc.node(*id).is_some_and(|n| query.matches(&st.doc, n, color_mode)))
        .map(|(id, _, _)| id)
        .collect();
    let count = hits.len();
    let ids: Vec<u64> = hits.iter().map(|id| id.0).collect();

    if query.mode != SelectMode::Preview {
        let existing = st.selection.objects.clone();
        let next: Vec<NodeId> = match query.mode {
            SelectMode::Replace => hits,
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
            SelectMode::Preview => unreachable!(),
        };
        let next_ids: Vec<u64> = next.iter().map(|id| id.0).collect();
        s.select(|_, sel| {
            sel.set(next);
        })?;
        return Ok(json!({ "count": next_ids.len(), "matched": count, "ids": next_ids }));
    }
    Ok(json!({ "count": count, "ids": ids }))
}

fn used(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "art.used";
    let st = s.doc()?;
    let hidden_layers = switch_or(p, "hiddenLayers", false, C)?;
    let locked_layers = switch_or(p, "lockedLayers", false, C)?;
    let query = Query {
        scope: Scope::Document,
        mode: SelectMode::Preview,
        combinator: MatchCombinator::All,
        hidden_layers,
        locked_layers,
        include_tints: true,
        tolerance: 0.0,
        fill_color: None,
        stroke_color: None,
        any_color: None,
        fill_type: None,
        stroke_type: None,
        stroke_min: None,
        stroke_max: None,
        stroke_cap: None,
        stroke_join: None,
        opacity_min: None,
        opacity_max: None,
        blend_mode: None,
        object_type: None,
        min_points: None,
        max_points: None,
        font_family: None,
        font_style: None,
        font_size_min: None,
        font_size_max: None,
        graphic_style: None,
        overprint: None,
        blend_steps: None,
        symbol: None,
        image: None,
        name: None,
        note: None,
        case_sensitive: false,
        whole_word: false,
    };
    let candidates = collect_candidates(&st.doc, st.isolation, &[], &query, C)?;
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
        if let Some(c) = fill_of(n).color() {
            push_unique(colors.entry(c.to_hex()).or_default(), raw_id);
        }
        if let Some(c) = stroke_of(n).0.color() {
            push_unique(colors.entry(c.to_hex()).or_default(), raw_id);
        }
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
    }
}

fn apply_node_changes(n: &mut Node, query: &Query, spec: &ReplaceSpec, color_mode: ColorMode) -> bool {
    let mut changed = false;

    // Convenience freehand-style `replaceColor` + `colorTarget`.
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
        if match_fill && set_node_fill(n, new_paint.clone()) {
            changed = true;
        }
        if match_stroke && set_node_stroke(n, new_paint) {
            changed = true;
        }
    }

    if let Some(f) = &spec.fill_color
        && set_node_fill(n, filter_to_paint(f))
    {
        changed = true;
    }
    if let Some(f) = &spec.stroke_color
        && set_node_stroke(n, filter_to_paint(f))
    {
        changed = true;
    }
    if let Some(width) = spec.stroke_width
        && set_node_stroke_width(n, width)
    {
        changed = true;
    }
    if spec.stroke_cap.is_some() || spec.stroke_join.is_some() {
        if let Some(st) = n.appearance.stroke_mut()
            && !st.paint.is_none()
        {
            if let Some(cap) = spec.stroke_cap
                && st.cap != cap
            {
                st.cap = cap;
                changed = true;
            }
            if let Some(join) = spec.stroke_join
                && st.join != join
            {
                st.join = join;
                changed = true;
            }
        }
    }
    if let Some(opacity_pct) = spec.opacity {
        let target = (opacity_pct / 100.0).clamp(0.0, 1.0) as f32;
        if (n.opacity - target).abs() > 1e-6 {
            n.opacity = target;
            changed = true;
        }
    }
    if let Some(mode) = spec.blend_mode
        && n.blend != mode
    {
        n.blend = mode;
        changed = true;
    }
    if (spec.font_family.is_some() || spec.font_style.is_some() || spec.font_size.is_some())
        && let NodeKind::Text(t) = &mut n.kind
    {
        for r in &mut t.runs {
            if let Some(fam) = &spec.font_family
                && r.style.font_family != *fam
            {
                r.style.font_family = fam.clone();
                changed = true;
            }
            if let Some(sty) = &spec.font_style
                && r.style.font_style != *sty
            {
                r.style.font_style = sty.clone();
                changed = true;
            }
            if let Some(sz) = spec.font_size
                && (r.style.size - sz).abs() > 1e-9
            {
                r.style.size = sz;
                changed = true;
            }
        }
    }
    if let Some(steps) = spec.blend_steps
        && let NodeKind::Blend { spec: blend_spec, .. } = &mut n.kind
        && blend_spec.spacing != BlendSpacing::Steps(steps)
    {
        blend_spec.spacing = BlendSpacing::Steps(steps);
        changed = true;
    }
    if let Some(tol) = spec.simplify_tolerance
        && let Some(path) = n.path_data().cloned()
    {
        let opts = po::SimplifyOptions { tolerance: tol.clamp(1e-4, 1e4), ..Default::default() };
        let simplified = po::simplify_with(&path, &opts);
        if simplified != path
            && let Some(dest) = n.path_data_mut()
        {
            *dest = simplified;
            changed = true;
        }
    }
    if spec.rotate_deg.is_some() || spec.scale_x.is_some() || spec.scale_y.is_some() {
        let rot = spec.rotate_deg.unwrap_or(0.0);
        let sx = spec.scale_x.map_or(1.0, |v| v / 100.0);
        let sy = spec.scale_y.map_or(1.0, |v| v / 100.0);
        let no_op = rot.abs() < 1e-9 && (sx - 1.0).abs() < 1e-9 && (sy - 1.0).abs() < 1e-9;
        if !no_op && let Some(bounds) = n.geometric_bounds() {
            let c = bounds.center();
            let v = Vec2::new(c.x, c.y);
            let xf = Affine::translate(v) * Affine::rotate(rot.to_radians()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-v);
            n.transform(xf, Scaling::default());
            changed = true;
        }
    }
    if let Some(name) = &spec.name {
        let next = (!name.is_empty()).then(|| name.clone());
        if n.name != next {
            n.name = next;
            changed = true;
        }
    }
    if let Some(note) = &spec.note {
        let current = n.extras().attrs.as_deref().map_or("", |a| a.note.as_str());
        if current != note {
            let mut attrs = n.extras().attrs.as_deref().cloned().unwrap_or_default();
            attrs.note = note.clone();
            n.extras_mut().attrs = Some(Box::new(attrs));
            changed = true;
        }
    }
    match spec.remove {
        RemoveAction::Fill => {
            if set_node_fill(n, Paint::None) {
                changed = true;
            }
        }
        RemoveAction::Stroke => {
            if set_node_stroke(n, Paint::None) {
                changed = true;
            }
        }
        RemoveAction::Effects => {
            if !n.appearance.effects.is_empty() {
                n.appearance.effects.clear();
                changed = true;
            }
            for item in &mut n.appearance.items {
                let fx = item.effects_mut();
                if !fx.is_empty() {
                    fx.clear();
                    changed = true;
                }
            }
        }
        RemoveAction::Overprint => {
            for item in &mut n.appearance.items {
                match item {
                    AppearanceItem::Fill(l) if l.overprint => {
                        l.overprint = false;
                        changed = true;
                    }
                    AppearanceItem::Stroke(l) if l.overprint => {
                        l.overprint = false;
                        changed = true;
                    }
                    _ => {}
                }
            }
            if let NodeKind::Text(t) = &mut n.kind {
                for r in &mut t.runs {
                    if r.style.overprint_fill {
                        r.style.overprint_fill = false;
                        changed = true;
                    }
                    if r.style.overprint_stroke {
                        r.style.overprint_stroke = false;
                        changed = true;
                    }
                }
            }
        }
        RemoveAction::None | RemoveAction::Objects | RemoveAction::Invisible => {}
    }
    changed
}

fn set_node_fill(n: &mut Node, paint: Paint) -> bool {
    match &mut n.kind {
        NodeKind::Text(t) => {
            let mut any = false;
            for r in &mut t.runs {
                if r.style.fill != paint {
                    r.style.fill = paint.clone();
                    any = true;
                }
            }
            any
        }
        _ => {
            if n.appearance.fill_paint() == paint {
                return false;
            }
            n.appearance.set_fill(paint);
            true
        }
    }
}

fn set_node_stroke(n: &mut Node, paint: Paint) -> bool {
    match &mut n.kind {
        NodeKind::Text(t) => {
            let mut any = false;
            for r in &mut t.runs {
                if r.style.stroke != paint {
                    r.style.stroke = paint.clone();
                    any = true;
                }
            }
            any
        }
        _ => {
            if n.appearance.stroke_paint() == paint {
                return false;
            }
            n.appearance.set_stroke(paint);
            true
        }
    }
}

fn set_node_stroke_width(n: &mut Node, width: f64) -> bool {
    match &mut n.kind {
        NodeKind::Text(t) => {
            let mut any = false;
            for r in &mut t.runs {
                if !r.style.stroke.is_none() && (r.style.stroke_width - width).abs() > 1e-9 {
                    r.style.stroke_width = width;
                    any = true;
                }
            }
            any
        }
        _ => {
            if let Some(st) = n.appearance.stroke_mut()
                && !st.paint.is_none()
                && (st.width - width).abs() > 1e-9
            {
                st.width = width;
                return true;
            }
            false
        }
    }
}

fn replace(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "art.replace";
    let (color_mode, iso, sel_objects) = {
        let st = s.doc()?;
        (st.doc.color_mode, st.isolation, st.selection.objects.clone())
    };
    let query = parse_query(p, color_mode, C)?;
    let spec = parse_replace(p, C)?;
    if !spec.has_any_change() {
        return Err(bad(C, "specify at least one replacement or removal"));
    }
    let result = edit_if_changed(s, "Replace Art", |orig, doc| {
        let candidates = collect_candidates(orig, iso, &sel_objects, &query, C)?;
        let mut matched = 0usize;
        let mut changed = 0usize;
        let mut locked = 0usize;
        let mut hidden = 0usize;
        let mut to_remove: Vec<NodeId> = Vec::new();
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
                    to_remove.push(id);
                    continue;
                }
                RemoveAction::Invisible => {
                    if is_effectively_invisible(orig_node) {
                        to_remove.push(id);
                    }
                    continue;
                }
                _ => {}
            }
            if let Some(node) = doc.node_mut(id)
                && apply_node_changes(node, &query, &spec, color_mode)
            {
                changed += 1;
            }
        }
        if matches!(spec.remove, RemoveAction::Objects | RemoveAction::Invisible) {
            for id in to_remove.into_iter().rev() {
                if doc.remove(id).is_ok() {
                    changed += 1;
                }
            }
        }
        Ok((json!({ "count": matched, "changed": changed, "notChanged": { "locked": locked, "hidden": hidden } }), changed > 0))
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

        s.execute("select.set", &json!({"ids": [c]})).unwrap();
        let preview = s.execute("art.find", &json!({"fillColor": "#ff0000", "mode": "preview"})).unwrap();
        assert_eq!(preview["count"], json!(2));
        assert_eq!(preview["ids"], json!([a, b]));
        assert_eq!(s.doc().unwrap().selection.objects.iter().map(|i| i.0).collect::<Vec<_>>(), vec![c]);

        let r = s.execute("art.find", &json!({"fillColor": "#ff0000", "strokeMin": 4.0, "strokeMax": 8.0})).unwrap();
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
    fn replace_remove_fill_stroke_and_objects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = rect(&mut s, 10.0, "#ff0000", "#000000", 2.0);
        let b = rect(&mut s, 60.0, "#0000ff", "#000000", 2.0);

        s.execute("art.replace", &json!({"fillColor": "#ff0000", "remove": "stroke"})).unwrap();
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap().appearance.stroke_paint().is_none());

        s.execute("art.replace", &json!({"fillColor": "#0000ff", "remove": "fill"})).unwrap();
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(b)).unwrap().appearance.fill_paint().is_none());

        s.execute("art.replace", &json!({"strokeType": "none", "remove": "objects"})).unwrap();
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(a)).is_none());
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(b)).is_some());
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

        // Overprint match + remove overprint.
        let ov = s.execute("art.find", &json!({"overprint": "fill", "mode": "preview"})).unwrap();
        assert_eq!(ov["ids"], json!([a]));
        s.execute("art.replace", &json!({"overprint": "fill", "remove": "overprint"})).unwrap();
        let ov_after = s.execute("art.find", &json!({"overprint": "fill", "mode": "preview"})).unwrap();
        assert_eq!(ov_after["count"], json!(0));

        // Cap/Join + per-object scale & rotate.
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

        // Global Used inventory lists colors and names.
        let used = s.execute("art.used", &json!({})).unwrap();
        assert!(used["colors"].as_array().unwrap().iter().any(|c| c["label"] == "#ff0000"));
        assert!(used["names"].as_array().unwrap().iter().any(|n| n["label"] == "Button"));

        // Remove invisible objects drops only the unpainted rectangle.
        let rem = s.execute("art.replace", &json!({"remove": "invisible"})).unwrap();
        assert_eq!(rem["changed"], json!(1));
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(invis)).is_none());
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(a)).is_some());
    }
}
