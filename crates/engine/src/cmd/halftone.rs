//! Object → Vector Halftone: the selected art (vectors, type, images) as vector dots, lines or
//! shapes sized by its tone, as one undo step.
//!
//! The screens, dots and caps are Color Effects' Vector Halftone's
//! ([`vectorcraft_render::effects::addons::halftone`]), which draws the same dots live; the art is
//! read as [`vectorcraft_render::addons::halftone::read`] reads it, which keeps its white strokes.

use std::collections::HashSet;
use std::ops::RangeInclusive;
use std::sync::Arc;

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_doc::{Document, Node, NodeKind, SymbolBoxes, TextWrap, cancel};
use vectorcraft_render::addons::halftone::{Read, UNCUT_STROKES_WARNING, read, read_outline, uncut_strokes};
use vectorcraft_render::effects;
use vectorcraft_render::effects::addons::halftone::{
    DotShape, Halftone, INKS, Ink, MAX_SEED, MIN_DOT_DEFAULT, MIN_DOT_RANGE, SPREAD_DEFAULT, SPREAD_RANGE, Screening, ScreeningSettings, dot_nodes,
    ink_keys, inline_outward_contour, style, style_ids,
};

use super::edit::selected_roots;
use super::menucmds::whole_or;
use super::textwrap_results::{WRAPS_DROPPED, drop_costly_wraps, pieces_keep, set_wrap_alone, shared_by_all, wrapped_units};
use super::{CommandSpec, EngineError, Result, Session, bad, cmd, color_value, has_selection, number_or, switch_or, text_param};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "object.vectorHalftone",
        "Vector Halftone…",
        ["Object"],
        None,
        "{shape?: \"circle\"|\"ellipse\"|\"square\"|\"diamond\"|\"line\"|\"euclidean\"|\"elliptical\"|\"merging\" (circle; with AM screening from 1% up to full tone circle, ellipse and diamond dots stay inside their cell, sized to preserve the tone's coverage; below 1% these three shapes draw no dot; euclidean: round dots that become diamonds with rounded corners from 39% and meet corner to corner at 50%, then light holes, diamonds with rounded corners at first and round from 61%; elliptical: long dots that join into chains at 40% and on all sides at 60%, then long holes; merging: round dots that touch at the middle of each side at 78.5%, then merge along the sides toward each corner past touching (a little over 78.5%; a corner's tone is the mean of the surrounding cells, with clip only those that reach into the art, when any does), leaving curved holes on the corners that shrink to points; with AM at full tone every shape but line is the cell's square, for euclidean, elliptical and merging once the surrounding cells are at full tone too; euclidean, elliptical and merging dots of one color that share a cell side join into one outline without that side, and separate color paths stay separate), style?: \"custom\"|\"grid\"|\"gridAngle\"|\"gridDots\"|\"gridDotsAngle\"|\"mergingDots\"|\"mergingDotsAngle\"|\"gridEllipses\"|\"gridEllipsesAngle\"|\"gridSquares\"|\"gridSquaresAngle\"|\"gridDiamonds\"|\"gridDiamondsAngle\"|\"gridLines\"|\"gridLinesAngle\"|\"gridChains\"|\"gridChainsAngle\" (custom; sets shape and angle unless they are given: grid euclidean, gridDots circle, mergingDots merging, gridEllipses ellipse, gridSquares square, gridDiamonds diamond, gridLines line and gridChains elliptical, each at 0°, and the same name ending in Angle at 45°), frequency?: lines per inch 1–300 (20), angle?: deg clockwise (45; 0: level rows of dots; CMYK: each ink's screen turns from it by that ink's own angle), mode?: \"mono\"|\"cmyk\" (mono), cyanAngle?: deg clockwise from angle (−30; CMYK), magentaAngle?: deg clockwise from angle (30; CMYK), yellowAngle?: deg clockwise from angle (−45; CMYK), blackAngle?: deg clockwise from angle (0; CMYK), cyanVisible?: bool (true; CMYK: false leaves out the cyan dots), magentaVisible?: bool (true; CMYK: false leaves out the magenta dots), yellowVisible?: bool (true; CMYK: false leaves out the yellow dots), blackVisible?: bool (true; CMYK: false leaves out the black dots; CMYK screens require at least one visible ink), color?: mono dot colour (\"#000000\"; #rrggbbaa and #rgba are refused), invert?: bool (dots for light tones), clip?: true (clip the dots to the art's outline, which holds the strokes of paths without a visible fill and of straight lines; the paper around the art then does not lighten the dots on its edge), screening?: \"am\"|\"hybrid\"|\"scattered\" (am; hybrid: below minDot dots keep that size and fewer cells get one, and above 100 − minDot the light holes keep that size and fewer corners get one, so the coverage still follows the tone; circle, ellipse, diamond, euclidean, elliptical and merging only, square and line screen as am; scattered: round dots at irregular positions, about one per cell, that run together into blobs with round necks as the tone rises, the coverage over an area following the tone; shape, style and angle are not used, and each CMYK screen has its own positions), minDot?: percent of the cell 1–20 (10; the smallest dot or hole hybrid screening draws), spread?: percent 0–100 (50; how readily scattered dots run together, from dots that join only where they touch to heavy blobs), seed?: whole number 0–999999 (0; picks the positions of scattered dots), keepOriginal?: false} the selection as vector halftone dots sized by its tone, a group of one path per screen (CMYK screens multiply), as one undo step; an opaque solid white stroke in Normal mode is not halftoned: it stays a stroke in the group, below or above the dots as it is in the art, and art with nothing but white strokes to draw gives those strokes with 0 dots; am closes light holes smaller than 1% of a cell; a geometry effect that shows in the art or shapes the Clip to Art outline gives an error without changes if it can't be applied in full (its result is too complex, or its plug-in fails, is missing or is turned off), and so does an outward contour gradient too complex for that outline; with keepOriginal it gives a warning instead → {id, dots (scattered dots that have run together count as one), warning? (an image in the art couldn't be decoded, as object.rasterize says; the white strokes were halftoned with the art because they could not be cut apart from the objects over them; with keepOriginal, the dots were made with a geometry effect that could not be applied in full; the dots do not have the text wrap options of the art, because wrapping text around them would take too much work), warningDetails? (the same warnings as separate strings)}",
        has_selection,
        halftone
    )]
}

/// The `screening`, `minDot`, `spread` and `seed` in `p`, as command or effect `id` was given them:
/// an error for a screening other than [`Screening::NAMES`] (in any letter case), for a `minDot` that
/// is not a number in [`MIN_DOT_RANGE`], for a `spread` that is not one in [`SPREAD_RANGE`] and for a
/// `seed` that is not a whole number up to [`MAX_SEED`], each given with any screening. Null stands
/// for an omitted value.
pub(crate) fn screening_param(id: &str, p: &Value) -> Result<Screening> {
    let unknown = || bad(id, format!("`screening` must be one of {}", Screening::NAMES.join(", ")));
    let name = match p.get("screening") {
        None | Some(Value::Null) => "am",
        Some(v) => v.as_str().ok_or_else(unknown)?,
    };
    let number = |key: &str, default: f64, range: RangeInclusive<f64>, what: &str| match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|m| range.contains(m))
            .ok_or_else(|| bad(id, format!("`{key}` must be a {what} from {} to {}", range.start(), range.end()))),
    };
    let min_dot = number("minDot", MIN_DOT_DEFAULT, MIN_DOT_RANGE, "percent of the cell")?;
    let spread = number("spread", SPREAD_DEFAULT, SPREAD_RANGE, "percent")?;
    let seed = match p.get("seed") {
        None | Some(Value::Null) => 0,
        Some(_) => whole_or(p, "seed", 0, id)?,
    };
    if seed > MAX_SEED {
        return Err(bad(id, format!("`seed` must be a whole number from 0 to {MAX_SEED}")));
    }
    Screening::parse(name, ScreeningSettings { min_dot, spread, seed }).ok_or_else(unknown)
}

/// Reads the ink settings in `p` ([`INKS`]) for `id`. Each `<ink>Angle` must be finite and each
/// `<ink>Visible` must be a boolean. Omitted settings use [`Ink::defaults`]. CMYK screens require
/// at least one visible ink. The check matches `cmyk` in any letter case and defaults to Mono.
pub(crate) fn inks_param(id: &str, p: &Value) -> Result<[Ink; 4]> {
    let mut inks = Ink::defaults();
    for (ink, (name, ..)) in inks.iter_mut().zip(INKS) {
        let (angle, visible) = ink_keys(name);
        ink.angle = number_or(p, &angle, ink.angle, id)?;
        if !ink.angle.is_finite() {
            return Err(bad(id, format!("`{angle}` must be a finite number of degrees")));
        }
        ink.visible = switch_or(p, &visible, true, id)?;
    }
    let cmyk = p.get("mode").and_then(Value::as_str).is_some_and(|mode| mode.eq_ignore_ascii_case("cmyk"));
    if cmyk && inks.iter().all(|ink| !ink.visible) {
        return Err(bad(id, "at least one of cyanVisible, magentaVisible, yellowVisible and blackVisible must be true"));
    }
    Ok(inks)
}

/// `nodes` with ids of their own in `d`, at every depth.
fn own_nodes(d: &mut Document, nodes: Vec<Node>) -> Vec<Arc<Node>> {
    let mut out = vec![];
    for mut n in nodes {
        d.set_fresh_id(&mut n);
        if let Some(ch) = n.children_mut() {
            let members = std::mem::take(ch).into_iter().map(Arc::unwrap_or_clone).collect();
            *ch = own_nodes(d, members);
        }
        out.push(Arc::new(n));
    }
    out
}

/// Why Object › Vector Halftone leaves its objects as they are when a geometry effect in them could
/// not be applied in full.
const HALFTONE_INCOMPLETE: &str = "Vector Halftone: a geometry effect could not be applied in full";

/// The warning for dots beside their original (Keep Original) when a geometry effect in it could not be
/// applied in full.
const HALFTONE_INCOMPLETE_WARNING: &str = "the dots were made with a geometry effect that could not be applied in full";

/// What [`read_art`] read.
struct ArtRead {
    read: Option<Read>,
    /// Whether a geometry effect that counts could not be applied in full.
    incomplete: bool,
    /// [`vectorcraft_render::decode_failures`] before this read.
    failed: u64,
    /// [`uncut_strokes`] before this read.
    uncut_before: u64,
}

/// `nodes` read for their dots ([`read`]), with whether a geometry effect that the dots or the outline
/// that clips them need could not be applied in full. That is an error unless the objects stay beside
/// the dots (`keep`). When such an effect is found and some of the art does not show, a second
/// evaluation tells whether it counts: the art that shows ([`super::flatten::shown_art`]) is read, with
/// the outline of all of `nodes`, as Clip to Art takes in the shapes of clear art too. The dots are
/// always made from `nodes`.
fn read_art(doc: &Document, nodes: &[Node], ht: &Halftone, (region, scale): (Rect, f64), keep: bool) -> Result<ArtRead> {
    let read_all = |nodes: Vec<Node>| read(doc, nodes, ht, region, scale, false);
    let sample = |incomplete| {
        let failed = vectorcraft_render::decode_failures();
        let uncut_before = uncut_strokes();
        let read = read_all(nodes.to_vec());
        ArtRead { read, incomplete, failed, uncut_before }
    };
    if let Ok(whole) = effects::try_whole_effects(|| sample(false)) {
        return Ok(whole);
    }
    // An evaluation that was canceled is not an effect that failed.
    cancel::check()?;
    let shown = super::flatten::shown_art(doc, nodes);
    // When all of the art shows, the read above already found an effect that counts.
    let incomplete = shown == nodes
        || effects::noting_incomplete_effects(|| {
            // An outline without an area counts too. The whole effect could give it an area that
            // clips the dots.
            if ht.clip {
                let _ = read_outline(doc, nodes.to_vec(), ht);
            }
            if !effects::whole_effects_failed() {
                let _ = read_all(shown);
            }
        })
        .1;
    cancel::check()?;
    if incomplete && !keep {
        return Err(EngineError::Other(HALFTONE_INCOMPLETE.into()));
    }
    // Whole-effect evaluation can stop at a failed effect and omit later effects on the same art.
    // Sample again with the canvas's fallback so the dots include those later effects.
    Ok(sample(incomplete))
}

/// Whether contour paint, that of the `symbols` that `n` shows too, needs bounds measured after geometry
/// effects.
fn needs_drawn_bounds(symbols: &SymbolBoxes, n: &Node, reshaped_by_container: bool) -> bool {
    let outward = |paint: &vectorcraft_color::Paint| paint.contour().is_some_and(|c| c.outset() > 0.0);
    let rows = |appearance: &vectorcraft_doc::Appearance| appearance.items.iter().any(|item| outward(item.paint()));
    let row_geometry = |appearance: &vectorcraft_doc::Appearance| appearance.items.iter().any(|item| effects::has_geometry(item.effects()));
    let reshaped = reshaped_by_container || effects::has_geometry(&n.appearance.effects);
    let type_path = match &n.kind {
        NodeKind::Text(t) => t.type_path_appearance(),
        _ => None,
    };
    let characters = |t: &vectorcraft_doc::TextObject| t.runs.iter().any(|r| outward(&r.style.fill) || outward(&r.style.stroke));
    let contour = rows(&n.appearance)
        || type_path.is_some_and(rows)
        || matches!(&n.kind, NodeKind::Text(t) if characters(t) || (reshaped && inline_outward_contour(symbols, t)));
    let reshapes_members = reshaped && matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    (contour && (reshaped || row_geometry(&n.appearance) || type_path.is_some_and(row_geometry)))
        || n.children().into_iter().flatten().any(|child| needs_drawn_bounds(symbols, child, reshapes_members))
}

fn halftone(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.vectorHalftone";
    let styled = match p.get("style") {
        Some(v) => {
            let v = v.as_str().ok_or_else(|| bad(C, "style must be a string"))?;
            style(v).ok_or_else(|| bad(C, format!("unknown style `{v}` ({})", style_ids("|"))))?
        }
        None => None,
    };
    let shape = match text_param(p, "shape", C)? {
        Some(v) => DotShape::parse(v)
            .ok_or_else(|| bad(C, format!("unknown shape `{v}` (circle|ellipse|square|diamond|line|euclidean|elliptical|merging)")))?,
        None => styled.map_or(DotShape::Circle, |s| s.0),
    };
    let frequency = number_or(p, "frequency", 20.0, C)?;
    if !(1.0..=300.0).contains(&frequency) {
        return Err(bad(C, "frequency must be between 1 and 300 lines per inch"));
    }
    let angle = number_or(p, "angle", styled.map_or(45.0, |s| s.1), C)?;
    if !angle.is_finite() {
        return Err(bad(C, "invalid angle"));
    }
    let mono = match text_param(p, "mode", C)?.unwrap_or("mono") {
        "mono" => true,
        "cmyk" => false,
        other => return Err(bad(C, format!("unknown mode `{other}` (mono|cmyk)"))),
    };
    let color = match super::given(p, "color") {
        None => Color::BLACK,
        Some(v) => color_value(v).ok_or_else(|| bad(C, "invalid color"))?,
    };
    let (invert, clip, keep) = (switch_or(p, "invert", false, C)?, switch_or(p, "clip", true, C)?, switch_or(p, "keepOriginal", false, C)?);
    let screening = screening_param(C, p)?;
    let inks = inks_param(C, p)?;
    let ht = Halftone { shape, frequency, angle, mono, color, from_art: false, invert, clip, screening, inks };

    let roots = selected_roots(s)?;
    let st = s.doc()?;
    let symbols = st.doc.symbol_boxes();
    let b = roots
        .iter()
        .filter_map(|id| st.doc.node(*id))
        .filter_map(|n| {
            needs_drawn_bounds(&symbols, n, false).then(|| vectorcraft_render::drawn_bounds_with_brush_art(&st.doc, n)).flatten().or_else(|| {
                // The dots are made of the facets of a Vector Bevel, which can go past the object.
                let facets = effects::vector_bevel::beveled_object(&st.doc, n);
                facets.as_ref().unwrap_or(n).visual_bounds_with(&symbols)
            })
        })
        .reduce(|a, b| a.union(b))
        .ok_or_else(|| bad(C, "the selection has no bounds"))?;
    if b.width() <= 0.0 || b.height() <= 0.0 || !b.area().is_finite() {
        return Err(bad(C, "the selection has no area"));
    }
    if ht.too_far(b) {
        return Err(bad(C, "the selection is too far from the ruler origin for scattered dots"));
    }
    let (region, scale) = ht.plan(b).ok_or_else(|| bad(C, "too many dots for this size: lower the frequency"))?;
    let nodes: Vec<Node> = roots
        .iter()
        .filter_map(|id| st.doc.node(*id).cloned())
        .map(|mut n| {
            n.visible = true;
            n
        })
        .collect();
    let (around, nodes) = vectorcraft_flatten::art::with_knockout_around(&st.doc, nodes);
    let found = read_art(&around, &nodes, &ht, (region, scale), keep);
    drop(around);
    let ArtRead { read, incomplete, failed, uncut_before } = found?;
    cancel::check()?;
    super::rasterfx::refuse_without_inks(failed)?;
    let decode_warning = super::rasterfx::undecoded_warning(failed);
    let read = read.ok_or_else(|| EngineError::Other("the art could not be sampled".into()))?;
    let stroke_warning = read.uncut.then_some(UNCUT_STROKES_WARNING).or(super::rasterfx::uncut_strokes_warning(uncut_before));
    let (layers, dots) = read.layers(&ht, b);
    if layers.is_empty() {
        // Hidden inks that would have dots are named rather than the tone. Each hidden ink's screen
        // is made on its own, and the check stops at the first one with dots.
        let hidden_has_dots = |k: usize| {
            let only = Halftone { inks: std::array::from_fn(|i| Ink { visible: i == k, ..inks[i] }), ..ht.clone() };
            !read.layers(&only, b).0.is_empty()
        };
        if !mono && (0..inks.len()).any(|k| !inks[k].visible && hidden_has_dots(k)) {
            return Err(EngineError::Other("the shown inks have no dots for this art: show another ink".into()));
        }
        // Art too light for dots still gives its white strokes.
        if read.below.is_empty() && read.above.is_empty() {
            return Err(EngineError::Other("the art is too light for any dots".into()));
        }
    }
    let top = *roots.last().ok_or_else(|| bad(C, "nothing selected"))?;
    let (id, wrap_dropped) = s.edit("Vector Halftone", |d, sel| {
        let mut children = own_nodes(d, read.below);
        children.extend(dot_nodes(layers, mono, &mut || d.alloc_id()));
        children.extend(own_nodes(d, read.above));
        let gid = d.alloc_id();
        let mut g = Node::group(gid, children);
        g.name = Some("Vector Halftone".into());
        // Kept objects still have their outlines, so the dots add to them.
        let sources: Vec<&Node> = roots.iter().filter_map(|r| d.node(*r)).collect();
        let source_units = if keep { 0 } else { wrapped_units(sources.iter().copied()) };
        let pieces = g.children().map(Vec::as_slice).unwrap_or_default();
        // No line of type fits inside a dot, and a negative offset takes from all sides of each.
        let shared = shared_by_all(sources.iter().copied()).filter(|w: &TextWrap| !w.invert && w.offset >= 0.0);
        let wrap = shared.filter(|w| pieces_keep(*w, pieces, source_units));
        let mut wrap_dropped = shared.is_some() && wrap.is_none();
        set_wrap_alone(&mut g, wrap);
        let before = wrap.map(|_| d.clone());
        if keep {
            let (par, idx, _) = d.position(top).ok_or(EngineError::NoNode(top))?;
            d.insert(par, idx + 1, g)?;
        } else {
            super::object::mark_replacement(d, &roots, &mut g);
            d.wrap(&roots, |_| g)?;
        }
        if let Some(before) = before {
            wrap_dropped |= drop_costly_wraps(&before, d, &[gid], &HashSet::new());
        }
        sel.set([gid]);
        Ok((gid, wrap_dropped))
    })?;
    let mut out = json!({ "id": id.0, "dots": dots });
    let effect_warning = incomplete.then_some(HALFTONE_INCOMPLETE_WARNING);
    let wrap_warning = wrap_dropped.then_some(WRAPS_DROPPED);
    let warnings: Vec<_> = [decode_warning, stroke_warning, effect_warning, wrap_warning].into_iter().flatten().collect();
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("; "));
        out["warningDetails"] = json!(warnings);
    }
    Ok(out)
}
