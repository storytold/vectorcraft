//! The strokes in the art of a placed document that an uneven placement stretches.
//!
//! The canvas draws the art under the placement, so a stroke is wider along one axis than along the other.
//! A stroke of the document has one width, so the strokes of paths become their outlines before the art is
//! placed.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::Affine;
use vectorcraft_brush::Brush;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind};
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_render::effects;

use crate::gradient_inks::{InkNotes, noting_inks};
use crate::outline::{compound_shape_path, outlinable, try_outline_compound_shape, try_outline_strokes_with_retry};
use crate::own_paint::{PaintScope, before_stored, paints_members, reshapes, three_d};

/// `art`, a group made of the art of placed document `id` of `d`, whose ids are those of `d`, placed by `m`
/// as objects of `d` ([`vectorcraft_engine_art::placed_as_objects`]). The strokes that an uneven `m`
/// stretches on the canvas become outlines. Where effects or an envelope reshape the placed document, the
/// canvas draws its art with the strokes in the mean scale of `m`, and they stay strokes. Returns the art,
/// and what became of the strokes that should become outlines ([`note_strokes`]).
pub fn place_art(d: &mut Document, id: NodeId, mut art: Node, m: Affine) -> Result<(Node, StretchedStrokes)> {
    let shown = d.stored_node(id).map(|(n, _)| n.clone()).ok_or(EngineError::NoNode(id))?;
    if is_reshaped(d, &shown) {
        return Ok((vectorcraft_engine_art::placed_as_objects(d, art, m, Some(&shown)), StretchedStrokes::default()));
    }
    let strokes = if d.stored_in_clipping_path(id) { StretchedStrokes::default() } else { outline_stretched(d, &mut art, m)? };
    Ok((vectorcraft_engine_art::placed_as_objects(d, art, m, None), strokes))
}

/// [`place_art`] for the art of a file that goes into `parent`, a layer or group of `d`, without a placed
/// document that shows it first: the art looks as that of one placed there would. `clips`: it becomes the
/// clipping path of `parent`.
pub fn place_new_art(d: &mut Document, (parent, clips): (Option<NodeId>, bool), mut art: Node, m: Affine) -> Result<(Node, StretchedStrokes)> {
    let reshaped = parent.is_some_and(|id| {
        let own = d.stored_node(id).is_some_and(|(n, _)| makes_art(n));
        own || d.stored_ancestors(id).iter().any(|n| makes_art(n))
    });
    let stays = reshaped || clips || parent.is_some_and(|id| d.stored_in_clipping_path(id));
    let strokes = if stays { StretchedStrokes::default() } else { outline_stretched(d, &mut art, m)? };
    Ok((vectorcraft_engine_art::placed_as_objects(d, art, m, None), strokes))
}

/// What became of the strokes that an uneven placement stretches.
#[derive(Debug, Default, PartialEq)]
pub struct StretchedStrokes {
    /// Whether a stroke stays one since its outline can't be made.
    pub kept: bool,
    /// The objects whose outlines changed the inks of a gradient along or across their strokes, and how.
    pub inks: Vec<(NodeId, InkNotes)>,
}

/// Makes outlines of the strokes in `art`, whose ids are those of `d`, that an uneven `m` stretches.
fn outline_stretched(d: &mut Document, art: &mut Node, m: Affine) -> Result<StretchedStrokes> {
    if effects::is_similarity(m) || !holds_stroke(art) {
        return Ok(StretchedStrokes::default());
    }
    // The outlines stand for objects of the art, which is not in the document.
    let replacements = d.clipping_replacements.len();
    let mut outliner =
        Outliner { brushes: None, left: vectorcraft_doc::live::max_generated(), in_brush: false, strokes: StretchedStrokes::default() };
    let outlined = effects::with_outlines_placed(m, || outliner.outline_art(d, art));
    d.clipping_replacements.truncate(replacements);
    outlined?;
    Ok(outliner.strokes)
}

/// The warning for strokes that [`place_art`] could not make outlines of.
const STROKES_KEPT: &str =
    "strokes that are too complex to outline in a placed document with an uneven scale took the mean of its horizontal and vertical scale";

/// Adds the warning to `notes`, once, when [`place_art`] `kept` strokes.
pub(crate) fn note_strokes_kept(notes: &mut Vec<String>, kept: bool) {
    if kept && !notes.iter().any(|n| n == STROKES_KEPT) {
        notes.push(STROKES_KEPT.into());
    }
}

/// Adds the warnings about `strokes` that [`place_art`] or [`place_new_art`] gave to `notes`, each once.
pub fn note_strokes(notes: &mut Vec<String>, strokes: &StretchedStrokes) {
    note_strokes_kept(notes, strokes.kept);
    let inks = strokes.inks.iter().fold(InkNotes::default(), |all, (_, inks)| all.and(*inks));
    for warning in inks.warnings() {
        if !notes.iter().any(|n| n == warning) {
            notes.push(warning.into());
        }
    }
}

/// Do the effects of placed document `shown` of `d`, or the objects around it, make other art of what it
/// shows?
fn is_reshaped(d: &Document, shown: &Node) -> bool {
    effects::has_geometry(&shown.appearance.effects) || three_d(shown) || d.stored_ancestors(shown.id).iter().any(|n| makes_art(n))
}

/// Does `n` make other art of what a placed document in it shows?
fn makes_art(n: &Node) -> bool {
    let live = matches!(n.kind, NodeKind::Envelope { .. } | NodeKind::Blend { .. });
    live || reshapes(n) || paints_members(n) || n.is_compound_shape()
}

/// Has `n` a stroke of its own that can become an outline?
fn is_stroked(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st)))
}

/// Is an object in `n`, itself and opacity masks included, stroked ([`is_stroked`])?
fn holds_stroke(n: &Node) -> bool {
    is_stroked(n) || n.extras().mask.as_deref().is_some_and(|m| holds_stroke(&m.art)) || n.children().into_iter().flatten().any(|c| holds_stroke(c))
}

/// Does the app draw `n`, or the objects in it, from settings that outlines would not have?
fn is_made_from_settings(n: &Node) -> bool {
    let e = n.extras();
    e.connector.is_some() || e.dimension.is_some() || e.graph.is_some() || e.generated.is_some() || e.shaper.is_some() || e.objects_on_path.is_some()
}

/// Is `n` a group or layer whose members are drawn one by one, and not as the area of a compound shape?
fn holds_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && !n.is_compound_shape()
}

/// Can the strokes of `n` become outlines, or those of the objects in it?
fn is_outlined(n: &Node) -> bool {
    n.visible && !n.is_guide() && !is_made_from_settings(n) && !three_d(n)
}

struct Outliner {
    /// The brushes of the document, read for the first stroke with a brush.
    brushes: Option<Vec<Brush>>,
    /// How many objects the outlines may still add.
    left: usize,
    /// Whether the strokes are those in the art of a brush, where a stroke with a brush stays.
    in_brush: bool,
    /// What became of the strokes.
    strokes: StretchedStrokes,
}

impl Outliner {
    /// The strokes in `art`, a root of its own such as the art of an opacity mask, as outlines. First the
    /// own paint of a group that a stroke is part of, or that a stroke would change, becomes art among its
    /// members.
    fn outline_art(&mut self, d: &mut Document, art: &mut Node) -> Result<()> {
        let mut strokes = HashSet::new();
        collect(art, PaintScope::default(), false, &mut strokes);
        if !strokes.is_empty() {
            let before = art.count_with_masks();
            self.strokes.kept |= before_stored(d, art, &|n| strokes.contains(&n.id), true, self.left);
            self.left = self.left.saturating_sub(art.count_with_masks().saturating_sub(before));
        }
        self.outline_in(d, art, PaintScope::default())
    }

    /// The strokes of `n`, which has the scope `scope`, and of the objects in it as outlines.
    fn outline_in(&mut self, d: &mut Document, n: &mut Node, scope: PaintScope) -> Result<()> {
        if !is_outlined(n) || !scope.keeps_shapes() {
            return Ok(());
        }
        vectorcraft_doc::cancel::check()?;
        if !reshapes(n)
            && let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
            && holds_stroke(&mask.art)
        {
            self.outline_art(d, Arc::make_mut(&mut mask.art))?;
        }
        if holds_members(n) {
            let clip_at = n.clipping_path_index();
            let scopes = [scope.member(n, false), scope.member(n, true)];
            for (i, c) in n.children_mut().into_iter().flatten().enumerate().filter(|(_, c)| holds_stroke(c)) {
                self.outline_in(d, Arc::make_mut(c), scopes[usize::from(clip_at == Some(i))])?;
            }
        } else if !scope.takes_shapes()
            && is_stroked(n)
            && let Some(outlined) = self.outlined(d, n)?
        {
            *n = outlined;
        }
        Ok(())
    }

    /// Path or compound shape `n` with its strokes as outlines, under its id. `None` for another object, or
    /// when the strokes can't be outlined: they then take the mean scale of the placement.
    fn outlined(&mut self, d: &mut Document, n: &Node) -> Result<Option<Node>> {
        if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !n.is_compound_shape() {
            return Ok(None);
        }
        let brushed = |n: &Node| n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some()));
        if self.in_brush && brushed(n) {
            return Ok(None);
        }
        if self.brushes.is_none() && brushed(n) {
            self.brushes = Some(vectorcraft_brush::library(d));
        }
        let brushes = self.brushes.as_deref().unwrap_or_default();
        let (outlined, inks) = noting_inks(|| {
            effects::try_whole_effects(|| {
                if n.is_compound_shape() {
                    let area = compound_shape_path(d, n)?;
                    return try_outline_compound_shape(d, brushes, n, &area);
                }
                Ok(try_outline_strokes_with_retry(d, brushes, n)?.0)
            })
        });
        let mut outlined = match outlined {
            Ok(Ok(Some(outlined))) => outlined,
            Ok(Err(EngineError::Cancelled)) => return Err(EngineError::Cancelled),
            // The strokes paint nothing.
            Ok(Ok(None)) => return Ok(None),
            Ok(Err(_)) | Err(_) => {
                self.strokes.kept = true;
                return Ok(None);
            }
        };
        let added = outlined.count_with_masks().saturating_sub(n.count_with_masks());
        let Some(left) = self.left.checked_sub(added) else {
            self.strokes.kept = true;
            return Ok(None);
        };
        self.left = left;
        if inks != InkNotes::default() {
            self.strokes.inks.push((n.id, inks));
        }
        crate::wraps::note_dropped(outlined.take_text_wrap(n));
        outlined.id = n.id;
        if brushed(n) && holds_stroke(&outlined) {
            // The art of the brush has strokes of its own.
            self.in_brush = true;
            let done = self.outline_in(d, &mut outlined, PaintScope::default());
            self.in_brush = false;
            done?;
        }
        Ok(Some(outlined))
    }
}

/// Adds the objects in `n`, which has the scope `scope`, whose strokes become outlines, and those that a
/// group around them strokes (`stroked`: one around `n` does).
fn collect(n: &Node, scope: PaintScope, stroked: bool, out: &mut HashSet<NodeId>) {
    if !is_outlined(n) || !scope.keeps_shapes() {
        return;
    }
    if !holds_members(n) {
        if stroked || is_stroked(n) {
            out.insert(n.id);
        }
        return;
    }
    let stroked = stroked || (paints_members(n) && is_stroked(n));
    let clip_at = n.clipping_path_index();
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        collect(c, scope.member(n, clip_at == Some(i)), stroked, out);
    }
}
