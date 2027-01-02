//! Object › Mockup and the Mockup panel: artwork laid on a surface of a photo.
//!
//! `object.mockup.make` puts the photo and an envelope around the artwork in a group that keeps the
//! surface ([`vectorcraft_doc::mockup`]). `object.mockup.set` moves the surface's corners, bends it
//! and places the artwork on it, `object.mockup.relief` lets the artwork follow the folds of the
//! photo or a depth picture, `object.mockup.replaceArtwork` puts other artwork on the surface and
//! `object.mockup.release` gives the photo and the flat artwork back. The artwork itself is edited
//! with the envelope's Edit Contents. After an edit that moves the photo, [`refresh`] lays the
//! artwork on it again.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect};
use craft_texture::relief::SurfaceOffsets;
use serde_json::{Value, json};
use vectorcraft_doc::hit::drawn_transform;
use vectorcraft_doc::live::{self, EnvelopeKind, EnvelopeOptions};
use vectorcraft_doc::mockup::{MockupSpec, Placement, RELIEF_GRID, Relief, corners_under, parts};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{CanvasKind, ColorMode, Document, ImageBlob, Node, NodeId, NodeKind, Selection, StoredRoot, changed_nodes};

use super::oncanvas::holding;
use super::pathops::{Beside, as_one_key};
use super::textwrap_results::{warn_dropped, with_dropped};
use super::{
    CommandSpec, EngineError, Result, Session, bad, checked_id, checked_ids_or_selection, checked_ids_param, cmd, finite_numbers, has_doc, number_or,
    object_param, switch_or, text_param,
};

/// The commands of Object › Mockup and the Mockup panel.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.mockup.make",
            "Make Mockup",
            ["Object", "Mockup"],
            None,
            "{ids?: the photo and the artwork to lay on it (default: the selection), photo?: id of the image to lay the artwork on (default: the lowest image of them), corners?: [[x, y], [x, y], [x, y], [x, y]] (the surface's corners in the document: top left, top right, bottom right, bottom left; without them the surface is the artwork's box when all of it lies on the photo, otherwise the middle of the photo), bend?: [down, across] (-100 to 100, default 0: how far the middle of the surface bows out of its corners, down the surface and across it, 100 being half its size), placement?: {x?: number, y?: number, width?: number, height?: number, rotation?: degrees clockwise} (the artwork's center and size in percent of the surface; default: centered, as large as fits with its proportions, or the whole surface when it is the artwork's own box)} put the photo and the artwork in a Mockup, which bends the artwork onto the surface and keeps it editable → {id, artwork: id of the envelope around the artwork}",
            can_make,
            make
        ),
        cmd!(
            "object.mockup.set",
            "Edit Mockup",
            [],
            None,
            "{id?: a Mockup or an object in it (default: the selected one), corners?: [[x, y], [x, y], [x, y], [x, y]] (the surface's corners in the document: top left, top right, bottom right, bottom left; null in place of a corner leaves it), bend?: [down, across] (-100 to 100), placement?: {x?: number, y?: number, width?: number, height?: number, rotation?: degrees clockwise} (percent of the surface; a value left out stays), strength?: 0 to 100 (how far the artwork follows the relief; needs relief, and null without one changes nothing), drawn?: bool (false; true: the corners are where the canvas shows them, in a blend key that the blend turns too, and what the call does not change stays where it is drawn)} change the surface and the artwork's place on it; values left out stay → {id}",
            has_doc,
            set
        ),
        cmd!(
            "object.mockup.relief",
            "Mockup Relief",
            [],
            None,
            "{id?: a Mockup or an object in it (default: the selected one), source: photo (the folds that the light and dark of the photo show)|depth (a depth picture of the same view, white nearest)|none (a smooth surface), depth?: id of the image to read as the depth picture (stretched over the photo; required with depth; it can be deleted afterward), strength?: 0 to 100 (default: the current strength, 50 at first, halved to avoid folds; errors if no tried strength works)} Let the artwork follow the relief of the photographed surface. A linked picture that shows only its preview is an error. → {id}",
            has_doc,
            relief
        ),
        cmd!(
            "object.mockup.replaceArtwork",
            "Replace Artwork",
            ["Object", "Mockup"],
            None,
            "{id: a Mockup, ids?: the new artwork (default: the other selected objects)} or {ids?: the new artwork for the selected Mockup} lay other artwork on the surface in place of the artwork there, about the same center and turned the same way, with its own proportions; text wrap options that all of it has, also from an envelope or another live object it leaves, go to the Mockup's envelope when that has none, unless its outline is too large → {id}",
            can_replace,
            replace_artwork
        ),
        cmd!(
            "object.mockup.release",
            "Release Mockup",
            ["Object", "Mockup"],
            None,
            "{id?: a Mockup or an object in it (default: the selected one)} take the Mockup apart into the photo and the flat artwork above it; when the Mockup itself has transparency settings (opacity, blend mode, isolation, knockout, opacity mask), effects, fills or strokes, they stay in its group, which keeps those and is the one id → {ids, warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
            has_mockup,
            release
        ),
        cmd!(query
            "object.mockup.info",
            "Mockup Info",
            [],
            None,
            "{id?: a Mockup or an object in it (default: the selected one)} the settings of a Mockup → {id, photo: id, artwork: id of the envelope, corners: [[x, y] × 4] in the document, bend: [down, across], placement: {x, y, width, height, rotation}, strength: number|null (null without relief), editing: bool (is Edit Contents on for the artwork)}",
            has_doc,
            info
        ),
    ]
}

// ---------- which Mockup ----------

/// The innermost Mockup that `id` is or is in.
pub(crate) fn mockup_around(d: &Document, id: NodeId) -> Option<NodeId> {
    d.ancestry(id).unwrap_or_default().into_iter().rev().find(|a| d.node(*a).is_some_and(|n| parts(n).is_some()))
}

/// The one Mockup the selection holds or is in.
pub fn selected_mockup(s: &Session) -> Option<NodeId> {
    let st = s.active().filter(|st| st.selection.symbol_part.is_none() && !st.touches_none(super::ObjectKinds::MOCKUP))?;
    let mut found = st.selection.objects.iter().filter_map(|id| mockup_around(&st.doc, *id));
    let first = found.next()?;
    found.all(|id| id == first).then_some(first)
}

fn has_mockup(s: &Session) -> std::result::Result<(), String> {
    super::edit::no_symbol_part(s)?;
    selected_mockup(s).map(|_| ()).ok_or_else(|| "select a Mockup".into())
}

fn can_make(s: &Session) -> std::result::Result<(), String> {
    super::edit::no_symbol_part(s)?;
    let Some(st) = s.active() else { return Err("no document open".into()) };
    let roots = super::edit::selection_roots(st);
    let photo =
        !st.selects_none(super::ObjectKinds::IMAGE) && roots.iter().any(|id| st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Image(_))));
    if photo && roots.len() > 1 { Ok(()) } else { Err("select a photo and the artwork to lay on it".into()) }
}

fn can_replace(s: &Session) -> std::result::Result<(), String> {
    super::edit::no_symbol_part(s)?;
    let (Some(mockup), Some(st)) = (selected_mockup(s), s.active()) else { return Err("select a Mockup".into()) };
    let more = super::edit::selection_roots(st).iter().any(|id| !in_mockup(&st.doc, *id, mockup));
    if more { Ok(()) } else { Err("select a Mockup and the new artwork".into()) }
}

/// Whether `id` is the target Mockup or lies anywhere inside it.
fn in_mockup(d: &Document, id: NodeId, target: NodeId) -> bool {
    d.ancestry(id).is_some_and(|ids| ids.contains(&target))
}

/// The Mockup `p`'s `id` names or is in, else the selected one.
fn target(s: &Session, p: &Value, cmd: &str) -> Result<NodeId> {
    if let Some(id) = p.get("id") {
        let id = checked_id(s, id, cmd)?;
        return mockup_around(&s.doc()?.doc, id).ok_or_else(|| bad(cmd, format!("object {id} is not a Mockup or in one")));
    }
    super::edit::refuse_symbol_part(s)?;
    selected_mockup(s).ok_or_else(|| bad(cmd, "select one Mockup or give its `id`"))
}

/// Error unless each of `ids` is shown and unlocked.
fn check_editable(d: &Document, ids: &[NodeId], cmd: &str) -> Result<()> {
    let editable = d.editable();
    match ids.iter().find(|id| !editable(**id)) {
        Some(id) => Err(bad(cmd, format!("object {id} is hidden or locked"))),
        None => Ok(()),
    }
}

// ---------- parameters ----------

/// `corners` of `p`, points that `to_stored` takes to where the photo is stored, as shares of the photo.
/// `None` for a corner given as null.
fn corners_param(p: &Value, photo: &Node, to_stored: Affine, cmd: &str) -> Result<Option<[Option<Point>; 4]>> {
    let Some(v) = p.get("corners") else { return Ok(None) };
    let wrong = || bad(cmd, "`corners` must be four points, [[x, y], [x, y], [x, y], [x, y]]");
    let list = v.as_array().filter(|a| a.len() == 4).ok_or_else(wrong)?;
    let mut out = [None; 4];
    for (o, v) in out.iter_mut().zip(list) {
        if v.is_null() {
            continue;
        }
        let [x, y] = finite_numbers::<2>(v).ok_or_else(wrong)?;
        let share = vectorcraft_doc::mockup::photo_share(photo, to_stored * Point::new(x, y));
        *o = Some(share.ok_or_else(|| bad(cmd, "a corner has no place on the photo"))?);
    }
    Ok(Some(out))
}

/// `bend` of `p`, percent, as a share.
fn bend_param(p: &Value, cmd: &str) -> Result<Option<[f64; 2]>> {
    let Some(v) = p.get("bend") else { return Ok(None) };
    let bend = finite_numbers::<2>(v).ok_or_else(|| bad(cmd, "`bend` must be two numbers, [down, across]"))?;
    Ok(Some(bend.map(|b| b / 100.0)))
}

/// The values `placement` of `p` gives, percent, over those of `base`.
fn placement_param(p: &Value, base: Placement, cmd: &str) -> Result<Placement> {
    let Some(v) = p.get("placement") else { return Ok(base) };
    let keys = v.as_object().ok_or_else(|| bad(cmd, "`placement` must be an object"))?;
    if let Some(key) = keys.keys().find(|k| !["x", "y", "width", "height", "rotation"].contains(&k.as_str())) {
        return Err(bad(cmd, format!("`placement` has no `{key}`; it takes x, y, width, height and rotation")));
    }
    // A value left out keeps its bits, so that setting one of them leaves the others as they are.
    let share = |key: &str, now: f64| -> Result<f64> { if v.get(key).is_some() { Ok(number_or(v, key, 0.0, cmd)? / 100.0) } else { Ok(now) } };
    Ok(Placement {
        x: share("x", base.x)?,
        y: share("y", base.y)?,
        width: share("width", base.width)?,
        height: share("height", base.height)?,
        rotation: number_or(v, "rotation", base.rotation, cmd)?,
    })
}

// ---------- commands ----------

/// The artwork's box must have a width and a height for the envelope to map it.
fn art_box(art: &[Arc<Node>], cmd: &str) -> Result<Rect> {
    let bounds = live::envelope_content_bounds(art).ok_or_else(|| bad(cmd, "the artwork is empty"))?;
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return Err(bad(cmd, "the artwork needs a width and a height"));
    }
    Ok(bounds)
}

/// `spec` with its artwork, whose box is `art`, in the artwork's own proportions.
fn fitted(spec: MockupSpec, art: Rect) -> MockupSpec {
    MockupSpec { placement: spec.placement.fitting(art.width() / art.height(), spec.aspect), ..spec }
}

fn make(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mockup.make";
    let given = checked_ids_or_selection(s, p, C)?;
    let named = object_param(p, "photo", C)?;
    let d = &s.doc()?.doc;
    // A photo named on its own joins the artwork.
    let all: Vec<NodeId> = given.iter().copied().chain(named.filter(|id| !given.contains(id))).collect();
    let roots = super::edit::roots_in_paint_order(d, &all);
    let is_photo = |id: &NodeId| d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Image(_)));
    let photo = match named {
        Some(id) if !roots.contains(&id) || !is_photo(&id) => return Err(bad(C, "`photo` must be an image outside the artwork")),
        Some(id) => id,
        None => roots.iter().copied().find(is_photo).ok_or_else(|| bad(C, "select a photo and the artwork to lay on it"))?,
    };
    if roots.len() < 2 {
        return Err(bad(C, "select the artwork to lay on the photo too"));
    }
    check_editable(d, &roots, C)?;
    let image = d.node(photo).ok_or(EngineError::NoNode(photo))?;
    let art: Vec<Arc<Node>> = roots.iter().filter(|id| **id != photo).filter_map(|id| d.node(*id).cloned()).map(Arc::new).collect();
    let art = art_box(&art, C)?;
    let own_box = corners_under(image, art);
    let given_corners = match corners_param(p, image, Affine::IDENTITY, C)? {
        None => None,
        Some([Some(a), Some(b), Some(c), Some(d)]) => Some([a, b, c, d]),
        Some(_) => return Err(bad(C, "a new Mockup needs all four `corners`")),
    };
    let covers = given_corners.is_none() && own_box.is_some();
    let middle = [Point::new(0.2, 0.2), Point::new(0.8, 0.2), Point::new(0.8, 0.8), Point::new(0.2, 0.8)];
    let mut spec = MockupSpec {
        corners: given_corners.or(own_box).unwrap_or(middle),
        aspect: 1.0,
        bend: bend_param(p, C)?.unwrap_or_default(),
        relief: None,
        placement: Placement::FULL,
    };
    spec.check().map_err(|e| bad(C, e))?;
    spec = spec.measured(image);
    if !covers {
        spec = fitted(spec, art);
    }
    spec.placement = placement_param(p, spec.placement, C)?;
    let kind = spec.envelope_on_canvas(image, d.canvas).map_err(|e| bad(C, e))?;
    let (options, fidelity) = s.envelope_defaults.unwrap_or((EnvelopeOptions::NEW, live::default_fidelity()));
    let (id, artwork) = s.edit("Make Mockup", |d, sel| {
        super::intertwine::check_joining(d, &roots, C)?;
        let (id, artwork) = (d.alloc_id(), d.alloc_id());
        super::textwrap::wrap_objects(d, &roots, |nodes| {
            let (photo, art): (Vec<_>, Vec<_>) = nodes.into_iter().partition(|n| n.id == photo);
            let kind =
                NodeKind::Envelope { content: art, kind: Box::new(kind), fidelity, editing: false, options, frame: Box::new(Affine::IDENTITY) };
            let mut envelope = Node::new(artwork, kind);
            envelope.gather_text_wrap();
            let mut group = Node::group(id, photo.into_iter().chain([Arc::new(envelope)]).collect());
            group.extras_mut().mockup = Some(Box::new(spec));
            group
        })?;
        sel.set([id]);
        Ok((id, artwork))
    })?;
    Ok(json!({ "id": id.0, "artwork": artwork.0 }))
}

/// Give Mockup `id` the surface `spec`, as one undo step `label`. Nothing is recorded when it has it.
/// With `drawn`, what the edit does not change stays where a blend that turns the Mockup draws it.
fn put(s: &mut Session, id: NodeId, spec: MockupSpec, drawn: bool, label: &str, cmd: &str) -> Result<Value> {
    let d = &s.doc()?.doc;
    let (image, envelope, now) = d.node(id).and_then(parts).ok_or(EngineError::NoNode(id))?;
    if *now != spec {
        check_editable(d, &[id, envelope.id], cmd)?;
        let kind = spec.envelope_on_canvas(image, d.canvas).map_err(|e| bad(cmd, e))?;
        let envelope = envelope.id;
        holding(s, drawn.then_some(id), |s| {
            s.edit(label, |d, _| {
                d.node_mut(id).ok_or(EngineError::NoNode(id))?.extras_mut().mockup = Some(Box::new(spec));
                set_mesh(d, envelope, kind)
            })
        })?;
    }
    Ok(json!({ "id": id.0 }))
}

fn set_mesh(d: &mut Document, envelope: NodeId, mesh: EnvelopeKind) -> Result<()> {
    if let NodeKind::Envelope { kind, .. } = &mut d.node_mut(envelope).ok_or(EngineError::NoNode(envelope))?.kind {
        **kind = mesh;
    }
    Ok(())
}

/// Lay the artwork of the Mockup `id` on its surface, which a patch set without the mesh. An error
/// when it can't lie there. Nothing for a group that is no longer a photo with artwork on it.
pub(crate) fn lay(d: &mut Document, id: NodeId, cmd: &str) -> Result<()> {
    let Some((image, envelope, spec)) = d.node(id).and_then(parts) else { return Ok(()) };
    let mesh = spec.envelope_on_canvas(image, d.canvas).map_err(|e| bad(cmd, unusable(e)))?;
    let envelope = envelope.id;
    if mesh_of(d.node(envelope)) == Some(&mesh) { Ok(()) } else { set_mesh(d, envelope, mesh) }
}

/// Lay the artwork of the Mockups in `art`, the art of a symbol or a pattern from a client. It is in a
/// space of its own, without a canvas. An error when one can't lie there.
pub(crate) fn lay_stored(art: &mut Arc<Node>) -> std::result::Result<(), String> {
    if !holds_mockup(art) {
        return Ok(());
    }
    lay_in(Arc::make_mut(art), None, &|n, _| match parts(n) {
        Some((image, _, spec)) => spec.envelope(image).map(Some).map_err(unusable),
        None => Ok(None),
    })
}

/// The [`parts`] of the Mockups in the mask art of a document's layers, by the ids of the object that
/// has the mask and of the Mockup's group.
pub(crate) type MaskMockups<'a> = HashMap<(NodeId, NodeId), (&'a Node, &'a Node, &'a MockupSpec)>;

/// The [`MaskMockups`] of `d`.
pub(crate) fn mask_mockups(d: &Document) -> MaskMockups<'_> {
    let mut known = MaskMockups::new();
    d.visit_stored(|n, place| {
        if let (StoredRoot::Layer(_), Some(masked)) = (place.root, place.mask_of)
            && let Some(mockup) = parts(n)
        {
            known.insert((masked, n.id), mockup);
        }
    });
    known
}

/// Lay the artwork of the Mockups in the opacity-mask art of `sent`, an object from a client, where
/// [`refresh`] doesn't look. Leave an unchanged Mockup from `known` as it is. Return an error if the
/// artwork can't lie on its surface. If only the mesh of a known Mockup changed, accept it only if
/// the new mesh fits the surface, so a stale mesh can be repaired.
pub(crate) fn lay_masks(sent: &mut Node, known: &MaskMockups, canvas: CanvasKind, cmd: &str) -> Result<()> {
    if !holds_mockup(sent) {
        return Ok(());
    }
    lay_in(sent, None, &|n, masked| match masked {
        Some(masked) => mask_mesh(n, known.get(&(masked, n.id)), canvas),
        None => Ok(None),
    })
    .map_err(|e| bad(cmd, e))
}

/// The mesh to give a Mockup's envelope, `None` to leave it, or why its artwork can't be laid.
type NewMesh = std::result::Result<Option<EnvelopeKind>, String>;

/// Return the mesh that fits the surface of `n` in mask art, or `None` if `n` has no Mockup or its
/// Mockup is unchanged from `old`. For a mesh-only change, return an error unless the new mesh
/// fits the surface and repairs the stale mesh.
fn mask_mesh(n: &Node, old: Option<&(&Node, &Node, &MockupSpec)>, canvas: CanvasKind) -> NewMesh {
    let Some((image, envelope, spec)) = parts(n) else { return Ok(None) };
    let sent = mesh_of(Some(envelope));
    let old =
        old.filter(|(old_image, old_envelope, old_spec)| spec == *old_spec && on_page(image) == on_page(old_image) && envelope.id == old_envelope.id);
    if old.is_some_and(|(_, old_envelope, _)| sent == mesh_of(Some(old_envelope))) {
        return Ok(None);
    }
    let mesh = spec.envelope_on_canvas(image, canvas).map_err(unusable)?;
    if old.is_some() && sent != Some(&mesh) {
        return Err(STAYS_ON_SURFACE.into());
    }
    Ok(Some(mesh))
}

fn holds_mockup(art: &Node) -> bool {
    let mut found = false;
    walk_with_masks(art, &mut |n| found |= n.extras().mockup.is_some());
    found
}

/// Give each Mockup in `n`, mask art included, the mesh `mesh_for` has for it. `mesh_for` takes an
/// object and, in mask art, the id of the object that has the mask (`masked` for `n` itself).
fn lay_in(n: &mut Node, masked: Option<NodeId>, mesh_for: &dyn Fn(&Node, Option<NodeId>) -> NewMesh) -> std::result::Result<(), String> {
    if let Some(mesh) = mesh_for(n, masked)?
        && let Some(envelope) = n.children_mut().and_then(|children| children.get_mut(1))
        && let NodeKind::Envelope { kind, .. } = &mut Arc::make_mut(envelope).kind
    {
        **kind = mesh;
    }
    let id = n.id;
    if let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
        lay_in(Arc::make_mut(&mut mask.art), Some(id), mesh_for)?;
    }
    for child in n.children_mut().into_iter().flatten() {
        lay_in(Arc::make_mut(child), masked, mesh_for)?;
    }
    Ok(())
}

fn unusable(why: &str) -> String {
    format!("the settings of a Mockup can't be used: {why}")
}

/// The error for an edit that reshapes the envelope of a Mockup itself.
const STAYS_ON_SURFACE: &str = "the artwork of a Mockup stays on its surface; move it in the Mockup panel or by its center handle";

fn strength_param(p: &Value, default: f64, cmd: &str) -> Result<f64> {
    let strength = number_or(p, "strength", default, cmd)?;
    if (0.0..=100.0).contains(&strength) { Ok(strength) } else { Err(bad(cmd, "`strength` must be 0 to 100")) }
}

fn set(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mockup.set";
    let id = target(s, p, C)?;
    let drawn = switch_or(p, "drawn", false, C)?;
    let d = &s.doc()?.doc;
    let (image, _, now) = d.node(id).and_then(parts).ok_or(EngineError::NoNode(id))?;
    let mut spec = now.clone();
    let to_stored = if drawn { drawn_transform(d, id).inverse() } else { Affine::IDENTITY };
    if let Some(corners) = corners_param(p, image, to_stored, C)? {
        // A corner given as `object.mockup.info` reports it, which rounds it, stays as it is.
        for (corner, new) in spec.corners.iter_mut().zip(corners) {
            if let Some(new) = new
                && reported(image, new) != reported(image, *corner)
            {
                *corner = new;
            }
        }
        if spec.corners != now.corners {
            spec = spec.measured(image);
        }
    }
    spec.bend = bend_param(p, C)?.unwrap_or(spec.bend);
    spec.placement = placement_param(p, spec.placement, C)?;
    // Before the values given as they are reported are put back, so that one just out of range is an error.
    spec.check().map_err(|e| bad(C, e))?;
    let ([down, across], to, at) = (spec.bend, spec.placement, now.placement);
    spec.bend = [unless_reported(now.bend[0], down, PERCENT), unless_reported(now.bend[1], across, PERCENT)];
    spec.placement = Placement {
        x: unless_reported(at.x, to.x, PERCENT),
        y: unless_reported(at.y, to.y, PERCENT),
        width: unless_reported(at.width, to.width, PERCENT),
        height: unless_reported(at.height, to.height, PERCENT),
        rotation: unless_reported(at.rotation, to.rotation, 1.0),
    };
    // `object.mockup.info` reports `null` for a Mockup without a relief.
    if p.get("strength").is_some_and(|strength| !strength.is_null() || spec.relief.is_some()) {
        let relief = spec.relief.as_mut().ok_or_else(|| bad(C, "the Mockup has no relief; add it with object.mockup.relief first"))?;
        relief.strength = unless_reported(relief.strength, strength_param(p, relief.strength, C)?, 1.0);
    }
    put(s, id, spec, drawn, "Edit Mockup", C)
}

/// The relief that the light and dark of `blob` shows (`shading`), or that it gives as a depth
/// picture, on the grid a Mockup keeps.
fn offsets_of(blob: &ImageBlob, use_embedded_profile: bool, shading: bool, cmd: &str) -> Result<SurfaceOffsets> {
    let shown = super::colorcmds::shown_rgba(blob, use_embedded_profile).map_err(|e| bad(cmd, e.to_string()))?;
    let (w, h, rgba) = shown.ok_or_else(|| bad(cmd, "the picture's pixels can't be read; if it is linked, find its file first"))?;
    let (w, h) = (w as usize, h as usize);
    let (pixels, _) = rgba.as_chunks::<4>();
    let pixel = |x: usize, y: usize| pixels.get(y * w + x).map(|p| p.map(|v| f32::from(v) / 255.0));
    let read = if shading { SurfaceOffsets::from_shading(w, h, pixel) } else { SurfaceOffsets::from_height(w, h, pixel) };
    let small = read.map_err(|e| bad(cmd, e.to_string()))?.reduced(RELIEF_GRID);
    // Four decimals keep the file small.
    let rounded = small.offsets().iter().map(|o| o.map(|v| (v * 1e4).round() / 1e4)).collect();
    SurfaceOffsets::new(small.width(), small.height(), rounded).map_err(|e| bad(cmd, e.to_string()))
}

fn relief(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mockup.relief";
    let id = target(s, p, C)?;
    let d = &s.doc()?.doc;
    let (image, _, now) = d.node(id).and_then(parts).ok_or(EngineError::NoNode(id))?;
    let mut spec = now.clone();
    let current = spec.relief.as_ref().map_or(50.0, |r| r.strength);
    let strength = unless_reported(current, strength_param(p, current, C)?, 1.0);
    let source = text_param(p, "source", C)?;
    let depth = object_param(p, "depth", C)?;
    if depth.is_some() && source != Some("depth") {
        return Err(bad(C, "`depth` goes with source depth"));
    }
    let picture = match source {
        Some("none") => None,
        Some("photo") => Some(image),
        Some("depth") => {
            let id = depth.ok_or_else(|| bad(C, "source depth needs `depth`, the id of the depth picture"))?;
            Some(d.node(id).ok_or_else(|| bad(C, format!("no such object id {id}")))?)
        }
        _ => return Err(bad(C, "`source` must be photo, depth or none")),
    };
    spec.relief = match picture {
        None => None,
        Some(node) => {
            let NodeKind::Image(im) = &node.kind else { return Err(bad(C, "`depth` must be an image")) };
            let blob = d.images.get(&im.key).ok_or_else(|| bad(C, "the picture has no pixels in the document"))?;
            // The preview of a file that wasn't found can be a crossed-out tile, whose lines are no relief.
            if im.link.is_some() && blob.is_proxy() {
                return Err(bad(C, "the linked picture shows its preview: embed or relink it first"));
            }
            let own_profile = node.extras().embedded_profile && d.color_mode != ColorMode::Cmyk;
            let offsets = offsets_of(blob, own_profile, source == Some("photo"), C)?;
            Some(Relief { offsets, strength, uncropped: None })
        }
    };
    // Sharp folds need less strength than the default. A strength that was asked for is not changed.
    while p.get("strength").is_none() && spec.envelope(image).is_err() {
        match &mut spec.relief {
            Some(r) if r.strength >= 1.0 => r.strength /= 2.0,
            Some(r) if r.strength > 0.0 => {
                return Err(bad(C, "the artwork folds over itself on this relief. Make the artwork or the bend smaller."));
            }
            _ => break,
        }
    }
    put(s, id, spec, false, "Mockup Relief", C)
}

fn replace_artwork(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mockup.replaceArtwork";
    let id = target(s, p, C)?;
    let d = &s.doc()?.doc;
    let art = if p.get("ids").is_some() {
        let ids = checked_ids_param(s, p, "ids", C)?;
        if ids.iter().any(|a| in_mockup(d, *a, id)) {
            return Err(bad(C, "the new artwork must be outside the Mockup"));
        }
        super::edit::outermost(d, ids)
    } else {
        super::edit::selected_roots(s)?.into_iter().filter(|a| !in_mockup(d, *a, id)).collect()
    };
    let art = super::edit::roots_in_paint_order(d, &art);
    let around = d.ancestry(id).unwrap_or_default();
    if art.iter().any(|a| around.contains(a) || in_mockup(d, *a, id)) {
        return Err(bad(C, "the new artwork must be outside the Mockup"));
    }
    if art.is_empty() {
        return Err(bad(C, "select the new artwork too"));
    }
    let (image, envelope, now) = d.node(id).and_then(parts).ok_or(EngineError::NoNode(id))?;
    let (image, envelope) = (image.clone(), envelope.id);
    check_editable(d, &art, C)?;
    check_editable(d, &[id, envelope], C)?;
    // Artwork from an envelope or another live object takes that object's text wrap options along.
    let mut outlines = HashMap::new();
    let mut taken = |id: NodeId| {
        let wrap = d.parent_of(id).and_then(|from| super::textwrap::wrap_to_take_along_among(d, id, from, Some(envelope), &mut outlines));
        Some(Node::with_text_wrap(&Arc::new(d.node(id)?.clone()), wrap))
    };
    let nodes: Vec<Arc<Node>> = art.iter().filter_map(|a| taken(*a)).collect();
    if let Some(what) = nodes.iter().find_map(|n| super::intertwine::refused_in(d, Some(envelope), n)) {
        return Err(bad(C, format!("{what} can't be intertwined")));
    }
    let spec = fitted(now.clone().measured(&image), art_box(&nodes, C)?);
    let mesh = spec.envelope_on_canvas(&image, d.canvas).map_err(|e| bad(C, e))?;
    s.edit_keeping_template_sources("Replace Artwork", &art, |d, sel| {
        d.remove_many(&art)?;
        let n = d.node_mut(envelope).ok_or(EngineError::NoNode(envelope))?;
        if let NodeKind::Envelope { content, kind, editing, frame, options, .. } = &mut n.kind {
            (*content, **kind, *editing, **frame) = (nodes, mesh, false, Affine::IDENTITY);
            // The surface is fitted to the box of the new artwork.
            options.bounds_shift = [0.0; 4];
        }
        n.extras_mut().envelope_edit_margin = None;
        n.gather_text_wrap();
        d.node_mut(id).ok_or(EngineError::NoNode(id))?.extras_mut().mockup = Some(Box::new(spec));
        sel.set([id]);
        Ok(())
    })?;
    Ok(json!({ "id": id.0 }))
}

fn release(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mockup.release";
    let id = target(s, p, C)?;
    let d = &s.doc()?.doc;
    // Hidden or locked artwork is released hidden or locked.
    check_editable(d, &[id], C)?;
    let release = |d: &mut Document, sel: &mut Selection| {
        let before = d.clone();
        let group = d.node(id).cloned().ok_or(EngineError::NoNode(id))?;
        let mut out = vec![];
        // A group with a look of its own stays around the parts and keeps its text wrap options too.
        let look = &group.appearance;
        let stays = !group.has_default_transparency() || !look.effects.is_empty() || !look.items.is_empty();
        let members = if stays { group.children().cloned().unwrap_or_default() } else { group.members_with_text_wrap() };
        for member in members {
            match &member.kind {
                NodeKind::Envelope { content, .. } => {
                    let mut art = super::live::carry_look(d, &member, content.iter().map(|c| (**c).clone()).collect());
                    for node in &mut art {
                        node.visible &= member.visible;
                        node.locked |= member.locked;
                    }
                    out.extend(art);
                }
                _ => out.push(Arc::unwrap_or_clone(member)),
            }
        }
        let out = if stays {
            let mut plain = group;
            plain.extras_mut().mockup = None;
            if let Some(children) = plain.children_mut() {
                *children = out.into_iter().map(Arc::new).collect();
            }
            vec![plain]
        } else {
            // A blend keeps one key in the Mockup's place.
            as_one_key(d, id, out)
        };
        let ids: Vec<NodeId> = out.iter().map(|n| n.id).collect();
        let mut released = Beside::replacing(d, &[id]);
        released.put(d, id, out)?;
        released.finish(d)?;
        super::intertwine::fit_freed_wraps(&before, d, ids.iter().copied())?;
        // Artwork that stays hidden or locked is not selected, so the next command leaves it alone.
        let editable = d.editable();
        sel.set(ids.iter().copied().filter(|id| editable(*id)));
        Ok(ids)
    };
    let (ids, wrap_dropped) = with_dropped(|| s.edit_keeping_template_sources("Release Mockup", &[id], release))?;
    let mut reply = json!({ "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>() });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// A number for JSON, without the noise of its last bits.
fn tidy(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

/// Percent of a share.
const PERCENT: f64 = 100.0;

/// The setting `given`, or `now` when `object.mockup.info` reports the two alike, so that a reported
/// value given back changes nothing. It reports them times `scale`.
fn unless_reported(now: f64, given: f64, scale: f64) -> f64 {
    if tidy(now * scale) == tidy(given * scale) { now } else { given }
}

/// The place in the document that `object.mockup.info` gives for the point `share` of the photo `image`.
fn reported(image: &Node, share: Point) -> Option<[f64; 2]> {
    let NodeKind::Image(im) = &image.kind else { return None };
    let p = image.image_map()?.apply(Point::new(share.x * f64::from(im.width), share.y * f64::from(im.height)))?;
    Some([tidy(p.x), tidy(p.y)])
}

fn info(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mockup.info";
    let id = target(s, p, C)?;
    let (image, envelope, spec) = s.doc()?.doc.node(id).and_then(parts).ok_or(EngineError::NoNode(id))?;
    let corners = spec.corners.map(|c| reported(image, c));
    let q = spec.placement;
    let percent = |v: f64| tidy(v * PERCENT);
    Ok(json!({
        "id": id.0,
        "photo": image.id.0,
        "artwork": envelope.id.0,
        "corners": corners,
        "bend": spec.bend.map(percent),
        "placement": {"x": percent(q.x), "y": percent(q.y), "width": percent(q.width), "height": percent(q.height), "rotation": tidy(q.rotation)},
        "strength": spec.relief.as_ref().map(|r| tidy(r.strength)),
        "editing": matches!(envelope.kind, NodeKind::Envelope { editing: true, .. }),
    }))
}

// ---------- refresh ----------

/// After an edit: lay the artwork of each Mockup whose photo moved, or that has another envelope, on its
/// surface again, and forget the surface of a group that is no longer a photo with artwork on it. An error, which refuses the
/// edit, for one that reshapes the envelope itself. Only the parts of the tree that the edit
/// changed are searched. Returns whether anything changed.
pub(crate) fn refresh(before: &Document, doc: &mut Document) -> Result<bool> {
    let mut groups = vec![];
    changed_mockups(&before.layers, &doc.layers, &mut groups);
    let mut changed = false;
    for id in groups {
        let Some(n) = doc.node(id) else { continue };
        let Some((image, envelope, spec)) = parts(n) else {
            if let Some(n) = doc.node_mut(id) {
                n.extras_mut().mockup = None;
                changed = true;
            }
            continue;
        };
        // A new one (made, pasted or copied) has the mesh its command gave it.
        let Some((old_image, old_envelope, old_spec)) = before.node(id).and_then(parts) else { continue };
        // Another envelope, put in its place, has a mesh that may be from another surface.
        if on_page(image) != on_page(old_image) || envelope.id != old_envelope.id {
            let mesh = spec
                .envelope_on_canvas(image, doc.canvas)
                .map_err(|e| EngineError::Other(format!("the Mockup can't follow its photo there: {e}")))?;
            let envelope = envelope.id;
            if mesh_of(doc.node(envelope)) != Some(&mesh) {
                set_mesh(doc, envelope, mesh)?;
                changed = true;
            }
        } else if spec == old_spec && mesh_of(Some(envelope)) != mesh_of(Some(old_envelope)) {
            return Err(EngineError::Other(STAYS_ON_SURFACE.into()));
        }
    }
    Ok(changed)
}

/// After Crop Image cut the photo `before` of a Mockup: keep the surface and its relief where they were
/// on the page. [`refresh`] would take the cut for a photo that moved. An error, which refuses the
/// crop, when the surface would lie too far off the photo. Any other image is left alone.
pub(crate) fn photo_cropped(d: &mut Document, before: &Node) -> Result<()> {
    let Some(id) = mockup_around(d, before.id) else { return Ok(()) };
    let Some((cut, _, spec)) = d.node(id).and_then(parts).filter(|(photo, ..)| photo.id == before.id) else { return Ok(()) };
    let spec = spec.cropped(before, cut).filter(|spec| spec.check().is_ok()).ok_or_else(|| {
        bad(
            "object.cropImage",
            "the Mockup's surface would lie too far from what is left of its photo; keep more of the photo, or release the Mockup first",
        )
    })?;
    d.node_mut(id).ok_or(EngineError::NoNode(id))?.extras_mut().mockup = Some(Box::new(spec));
    Ok(())
}

/// Where a photo's pixels lie on the page.
fn on_page(image: &Node) -> Option<([Point; 4], (u32, u32))> {
    let NodeKind::Image(im) = &image.kind else { return None };
    Some((image.image_corners()?, (im.width, im.height)))
}

fn mesh_of(envelope: Option<&Node>) -> Option<&EnvelopeKind> {
    match &envelope?.kind {
        NodeKind::Envelope { kind, .. } => Some(kind),
        _ => None,
    }
}

/// The groups with a Mockup's surface among `after` and inside them that are not the same nodes as
/// before (`before`: the same list before the edit).
fn changed_mockups(before: &[Arc<Node>], after: &[Arc<Node>], out: &mut Vec<NodeId>) {
    for (_, a, b) in changed_nodes(before, after) {
        if a.extras().mockup.is_some() {
            out.push(a.id);
        }
        if let Some(children) = a.children() {
            changed_mockups(b.and_then(|b| b.children()).map_or(&[], Vec::as_slice), children, out);
        }
    }
}
