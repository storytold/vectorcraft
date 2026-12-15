use std::collections::{BTreeMap, BTreeSet};

use craft_geom::hit::fill_contains;
use vectorcraft_color::cms::{IccProfile, ProfileKind};
use vectorcraft_doc::{ColorMode, ImageBlob, ImageObject, LineCap, StrokeAlign};
use vectorcraft_render::effects::stroke::is_closed;

use super::super::colormgmt::{CMYK_BPC_WARNING, doc_cms};
use super::common::{fix_ids, ids_json, is_mesh, replace_with, roots_param, selected_of};
use super::envelope::{outline_of, rows_cols};
use super::{
    Color, Document, EngineError, EnvelopeKind, GradientMesh, MeshAppearance, Node, NodeId, NodeKind, Paint, Point, Result, Session, Value, bad,
    check_numbers, color_param, f64_or, f64_req, finite_numbers, gradient_sampler, json, live, object_param, ok, str_param,
};

// ---------- Gradient mesh ----------

pub(super) fn mesh_create(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.create";
    let (rows, cols) = rows_cols(p, C, (4, 4))?;
    let app = match str_param(p, "appearance") {
        Some(a) => MeshAppearance::parse(a).ok_or_else(|| bad(C, "appearance must be flat|center|edge"))?,
        None => MeshAppearance::Flat,
    };
    check_numbers(p, &["highlight", "tolerance"], C)?;
    let highlight = f64_or(p, "highlight", 100.0).clamp(0.0, 100.0);
    let tol = f64_or(p, "tolerance", 0.0).max(0.0);
    let at = match p.get("at") {
        None | Some(Value::Null) => None,
        Some(v) => Some(finite_numbers(v).map(|[x, y]| Point::new(x, y)).ok_or_else(|| bad(C, "`at` must be [x, y]"))?),
    };
    let (rows, cols) = if at.is_some() { (1, 1) } else { (rows, cols) };
    let roots = roots_param(s, p)?;
    // The distorted images and compound paths left as they are, each with why.
    let mut skipped = vec![];
    let mut profile_warnings = Vec::new();
    let (ids, index) = s.edit("Create Gradient Mesh", |d, sel| {
        let mut out = vec![];
        let mut index = None;
        let mut refused = None;
        let mut last_image_samples = None;
        skipped.clear();
        profile_warnings.clear();
        for id in &roots {
            let Some(n) = d.node(*id).cloned() else { continue };
            let mut image_warnings = Vec::new();
            let m = if let NodeKind::Image(im) = &n.kind {
                if n.is_distorted_image() {
                    let e = super::super::xform::distorted_image_error(C, *id);
                    skipped.push(json!({"id": id.0, "reason": e.to_string()}));
                    refused.get_or_insert(e);
                    continue;
                }
                // An embedded image: the points take the picture's colours there.
                match image_mesh(d, im, n.extras().embedded_profile, (rows, cols), &mut last_image_samples) {
                    Ok((mut m, warnings)) => {
                        image_warnings = warnings;
                        m.highlight(app, highlight);
                        Some(m)
                    }
                    Err(why) => {
                        refused.get_or_insert_with(|| bad(C, why));
                        continue;
                    }
                }
            } else {
                let Some(path) = outline_of(&n) else { continue };
                let rule = match &n.kind {
                    NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => *rule,
                    _ => continue,
                };
                // A gradient mesh has one outline and no holes, so an object of more than one drawn
                // subpath stays as it is. A round or projecting cap can draw a closed one-anchor
                // subpath as a dot. With inside alignment on a closed path, the anchor must lie
                // in the fill area.
                let mut bp = None;
                let drawable_subpaths = path.subpaths.iter().filter(|sp| match (sp.anchors.len(), sp.anchors.first()) {
                    (0, _) => false,
                    (1, Some(anchor)) => {
                        sp.closed
                            && n.appearance
                                .painted_strokes()
                                .filter(|st| st.width > 0.0 && st.opacity > 0.0 && matches!(st.cap, LineCap::Round | LineCap::Square))
                                .any(|st| {
                                    if st.align != StrokeAlign::Inside {
                                        return true;
                                    }
                                    let bp = bp.get_or_insert_with(|| path.to_bezpath());
                                    !is_closed(bp) || fill_contains(bp, rule, anchor.p)
                                })
                    }
                    _ => true,
                });
                if drawable_subpaths.take(2).count() > 1 {
                    let e = bad(
                        C,
                        if matches!(n.kind, NodeKind::Compound { .. }) {
                            "a compound path can't become a gradient mesh: release it first"
                        } else {
                            "a path of several subpaths can't become a gradient mesh: release it first"
                        },
                    );
                    skipped.push(json!({"id": id.0, "reason": e.to_string()}));
                    refused.get_or_insert(e);
                    continue;
                }
                match n.appearance.fill_paint() {
                    // The points take the colours the gradient paints there.
                    Paint::Gradient(g) => {
                        path.bounds().and_then(|b| GradientMesh::for_path_shaded(&path, rows, cols, &*gradient_sampler(&g, b, d), app, highlight))
                    }
                    p => GradientMesh::for_path_painted(&path, rows, cols, &p, app, highlight),
                }
            };
            let Some(mut m) = m else { continue };
            if let Some(q) = at {
                // A point the new mesh can't place its lines at leaves the object as it is.
                match m.add_lines_at(q, tol) {
                    Some(i) => index = Some(i),
                    None => {
                        refused.get_or_insert_with(|| bad(C, "point is outside the object"));
                        continue;
                    }
                }
            }
            let mut mn = Node::new(n.id, NodeKind::Mesh(m));
            mn.name = n.name.clone();
            mn.opacity = n.opacity;
            mn.blend = n.blend;
            mn.locked = n.locked;
            mn.visible = n.visible;
            *d.node_mut(*id).ok_or(EngineError::NoNode(*id))? = mn;
            out.push(*id);
            profile_warnings.extend(image_warnings);
        }
        if out.is_empty() {
            return Err(refused.unwrap_or_else(|| bad(C, "select a path, a compound path or an embedded image")));
        }
        sel.set(out.iter().copied());
        Ok((out, index))
    })?;
    let mut r = ids_json(&ids);
    if let Some(i) = index {
        r["index"] = json!(i);
    }
    // The status bar shows both profile warnings and why any object was skipped.
    let mut reasons = Vec::new();
    for reason in profile_warnings.into_iter().chain(skipped.iter().filter_map(|k| k["reason"].as_str())) {
        if !reasons.contains(&reason) {
            reasons.push(reason);
        }
    }
    if !reasons.is_empty() {
        r["warning"] = json!(reasons.join("; "));
        r["warningDetails"] = json!(reasons);
    }
    if !skipped.is_empty() {
        r["skipped"] = json!(skipped);
    }
    Ok(r)
}

/// Create Gradient Mesh on an embedded image: a `rows` × `cols` mesh over the picture's rectangle
/// (placed with the image's transform), each point taking the average colour and opacity of the
/// area around it. A CMYK image's points take its ink amounts as CMYK colors. Other images' points
/// take their RGB pixels, which a CMYK document separates through its color settings. Linked
/// images are refused because the command requires an embedded image.
fn image_mesh(
    d: &Document,
    im: &ImageObject,
    embedded_profile: bool,
    (rows, cols): (u32, u32),
    last_samples: &mut Option<PreparedImageMesh>,
) -> std::result::Result<(GradientMesh, Vec<&'static str>), &'static str> {
    if im.link.is_some() {
        return Err("a linked image can't become a gradient mesh: embed it first");
    }
    let xf = im.xf.as_coeffs();
    if im.width == 0 || im.height == 0 || !xf.iter().all(|k| k.is_finite()) {
        return Err("the image has no usable size or position");
    }
    let blob = d.images.get(&im.key).ok_or("the image's pixels can't be read")?;
    let (w, h) = (im.width as f64, im.height as f64);
    let at = |u: f64, v: f64| im.xf * Point::new(u * w, v * h);
    if ![at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0), at(1.0, 1.0)].iter().all(|p| p.x.abs() < 1e15 && p.y.abs() < 1e15) {
        return Err("the image has no usable size or position");
    }
    // Grid dimensions and destination stay fixed during the command. Keep one grid for repeated
    // placements, whose transforms are applied below. The profile choice can affect the warning.
    if last_samples.as_ref().is_some_and(|last| last.key != im.key || last.embedded_profile != embedded_profile) {
        *last_samples = None;
    }
    let prepared = last_samples.get_or_insert_with(|| PreparedImageMesh {
        key: im.key.clone(),
        embedded_profile,
        samples: image_mesh_samples(d, blob, embedded_profile, rows, cols),
    });
    let (samples, warnings) = prepared.samples.as_ref().map_err(|&why| why)?;
    let cols_n = cols as usize + 1;
    let steps = |n: u32| (0..=n).map(|i| i as f64 / n as f64).collect::<Vec<_>>();
    let mesh = GradientMesh::from_grid(&steps(cols), &steps(rows), &at, &|r, c, _| samples[r * cols_n + c]);
    Ok((mesh, warnings.clone()))
}

type ImageMeshSamples = (Vec<(Color, f32)>, Vec<&'static str>);

struct PreparedImageMesh {
    key: String,
    embedded_profile: bool,
    samples: std::result::Result<ImageMeshSamples, &'static str>,
}

fn image_mesh_samples(
    d: &Document,
    blob: &ImageBlob,
    embedded_profile: bool,
    rows: u32,
    cols: u32,
) -> std::result::Result<ImageMeshSamples, &'static str> {
    const UNREADABLE: &str = "the image's pixels can't be read";
    const RECOVERED: &str = "The image's inks couldn't be read. The mesh uses the recovered RGB pixels.";
    let unit = |v| f32::from(v) / 255.0;
    let (ink_grid, recovered) = match blob.grid_cmyk_samples(rows, cols) {
        Ok(grid) => (grid, false),
        Err(_) => (None, true),
    };
    if let Some(grid) = ink_grid {
        let warning = embedded_profile.then(|| blob.cmyk_icc_profile()).flatten().and_then(|profile| {
            let cms = doc_cms(d);
            let same = cms.cmyk_icc_bytes().is_ok_and(|document| document.as_ref() == profile.as_slice());
            (!same && cms.with_cmyk_icc(&profile).is_ok())
                .then_some("The mesh uses the document's CMYK profile. Keeping the image's inks may change how its colors look.")
        });
        return Ok((grid.into_iter().map(|([c, m, y, k], alpha)| (Color::cmyk(c, m, y, k), alpha)).collect(), warning.into_iter().collect()));
    }
    if d.color_mode == ColorMode::Rgb {
        let grid = blob.grid_samples(rows, cols).ok_or(UNREADABLE)?;
        return Ok((
            grid.into_iter().map(|[r, g, b, alpha]| (Color::rgb8(r, g, b), unit(alpha))).collect(),
            recovered.then_some(RECOVERED).into_iter().collect(),
        ));
    }
    let (grid, profile, model) = blob.grid_samples_with_profile(rows, cols).ok_or(UNREADABLE)?;
    let cms = doc_cms(d);
    let intent = cms.settings().intent;
    let source =
        profile.as_deref().filter(|_| !recovered).and_then(|bytes| IccProfile::from_bytes(None, bytes).ok()).filter(|source| source.kind == model);
    let mut fallback = profile.is_some() && source.is_none() && !recovered;
    let mut bpc_skipped = false;
    let samples = grid
        .into_iter()
        .map(|(rgb, alpha)| {
            let profiled = source.as_ref().and_then(|source| {
                let values = if model == ProfileKind::Gray { &rgb[..1] } else { &rgb[..] };
                if let Some(separated) =
                    cms.profile_to_cmyk_with_status(source, values, intent).filter(|(inks, _)| inks.iter().all(|v| v.is_finite()))
                {
                    return Some(separated);
                }
                fallback = true;
                source
                    .to_srgb_into(values, intent)
                    .filter(|rgb| rgb.iter().all(|v| v.is_finite()))
                    .map(|rgb| cms.assumed_srgb_to_cmyk_with_status(rgb, intent))
            });
            let ([c, m, y, k], skipped) = profiled.unwrap_or_else(|| cms.assumed_srgb_to_cmyk_with_status(rgb, intent));
            bpc_skipped |= skipped;
            (Color::cmyk(c, m, y, k), alpha)
        })
        .collect();
    let warning = if recovered {
        Some(RECOVERED)
    } else {
        fallback.then_some("The image's color profile couldn't be used directly. Its colors were separated through sRGB.")
    };
    Ok((samples, warning.into_iter().chain(bpc_skipped.then_some(CMYK_BPC_WARNING)).collect()))
}

/// Run `f` on the gradient mesh `p.id` (one undo step `label`); with `envelopes`, a mesh
/// envelope's grid too (see [`edit_grid`]).
fn with_mesh<T>(s: &mut Session, p: &Value, cmd: &str, label: &str, envelopes: bool, f: impl FnOnce(&mut GradientMesh) -> Result<T>) -> Result<T> {
    let id = object_param(p, "id", cmd)?.ok_or_else(|| bad(cmd, "missing `id`"))?;
    s.edit(label, move |d, _| edit_grid(d, id, cmd, envelopes, f))
}

/// The grid an edit of envelope `n`'s points starts from: a mesh envelope's own grid, or a warp's
/// grid ([`live::warp_grid`]), which the edit turns into a mesh envelope. `None` for other nodes.
pub(super) fn envelope_edit_grid(n: &Node, cmd: &str) -> Option<Result<GradientMesh>> {
    let NodeKind::Envelope { kind, .. } = &n.kind else { return None };
    match &**kind {
        EnvelopeKind::Mesh { rows, cols, points, handles } => {
            Some(live::envelope_grid(*rows, *cols, points, handles).ok_or_else(|| bad(cmd, "the envelope's mesh is malformed")))
        }
        EnvelopeKind::Warp { .. } => {
            Some(live::warp_grid(n).ok_or_else(|| bad(cmd, "this warp's points can't be edited: use Reset with Mesh first")))
        }
        EnvelopeKind::TopObject { .. } => None,
    }
}

/// The mesh envelope kind of grid `m`, with its points' handles.
pub(super) fn mesh_envelope(m: &GradientMesh) -> EnvelopeKind {
    EnvelopeKind::Mesh {
        rows: m.rows,
        cols: m.cols,
        points: m.points.iter().map(|q| q.p).collect(),
        handles: m.points.iter().map(|q| q.handles).collect(),
    }
}

/// Does placing point `index` of warp envelope `id` of `d`, or that point's `handle` end, at `q`
/// leave it where it is? Such a placement is no edit. `false` for other objects and for an index
/// out of range, whose edits run as before.
pub(super) fn warp_point_stays(d: &Document, id: NodeId, index: usize, handle: Option<usize>, q: Point, cmd: &str) -> Result<bool> {
    let Some(n) = d.node(id).filter(|n| matches!(&n.kind, NodeKind::Envelope { kind, .. } if matches!(**kind, EnvelopeKind::Warp { .. }))) else {
        return Ok(false);
    };
    let grid = envelope_grid_to_edit(n, cmd, true)?;
    Ok(grid.points.get(index).is_some_and(|pt| match handle {
        // The caller sends a handle's end as point plus handle; `q - p` can round away from it.
        Some(h) => pt.handles.get(h).is_some_and(|v| pt.p + *v == q),
        None => pt.p == q,
    }))
}

/// The grid of envelope `n` that [`edit_grid`] edits (only `envelopes`), or the error it fails with.
fn envelope_grid_to_edit(n: &Node, cmd: &str, envelopes: bool) -> Result<GradientMesh> {
    match envelope_edit_grid(n, cmd).filter(|_| envelopes) {
        Some(grid) => grid,
        None => Err(bad(cmd, if envelopes { "not a gradient mesh or mesh envelope" } else { "not a gradient mesh" })),
    }
}

/// The grid of mesh `id` of `d` that [`edit_grid`] edits, as it is now.
fn grid_to_edit(d: &Document, id: NodeId, cmd: &str, envelopes: bool) -> Result<GradientMesh> {
    match d.node(id) {
        Some(Node { kind: NodeKind::Mesh(m), .. }) => Ok(m.clone()),
        Some(n) => envelope_grid_to_edit(n, cmd, envelopes),
        None => Err(EngineError::NoNode(id)),
    }
}

/// Run `f` on the gradient mesh `id` of `d`; with `envelopes`, a warp or mesh envelope's grid too
/// (see [`edit_node`]).
fn edit_grid<T>(d: &mut Document, id: NodeId, cmd: &str, envelopes: bool, f: impl FnOnce(&mut GradientMesh) -> Result<T>) -> Result<T> {
    edit_node(d.node_mut(id).ok_or(EngineError::NoNode(id))?, cmd, envelopes, f)
}

/// [`edit_grid`] on a node: with `envelopes`, a warp or mesh envelope's grid
/// ([`envelope_edit_grid`]) is edited too, and its points and handles are written back as a mesh
/// envelope (editing fills in the handles, and makes a warp a mesh envelope).
fn edit_node<T>(n: &mut Node, cmd: &str, envelopes: bool, f: impl FnOnce(&mut GradientMesh) -> Result<T>) -> Result<T> {
    if let NodeKind::Mesh(m) = &mut n.kind {
        return f(m);
    }
    let start = envelope_grid_to_edit(n, cmd, envelopes)?;
    let mut m = start.clone();
    let r = f(&mut m)?;
    // A warp stays a warp when the edit changed nothing.
    let warp = matches!(&n.kind, NodeKind::Envelope { kind, .. } if matches!(**kind, EnvelopeKind::Warp { .. }));
    if warp && m == start {
        return Ok(r);
    }
    if let NodeKind::Envelope { kind, .. } = &mut n.kind {
        **kind = mesh_envelope(&m);
    }
    Ok(r)
}

/// Most mesh points one command names, over all its meshes.
const MAX_POINTS: usize = 1 << 20;

/// The mesh points `p` names: `{id, index}`, `{id, points: [index…]}` or `{items: [{id, index |
/// points}…]}`. Each mesh comes once, with its points in order and without repeats.
fn point_items(p: &Value, cmd: &str) -> Result<Vec<(NodeId, BTreeSet<usize>)>> {
    let one = |q: &Value| -> Result<(NodeId, BTreeSet<usize>)> {
        let id = object_param(q, "id", cmd)?.ok_or_else(|| bad(cmd, "missing `id`"))?;
        let points = match q.get("points") {
            None | Some(Value::Null) => BTreeSet::from([index_param(q, "index", cmd)?]),
            Some(Value::Array(v)) if v.len() <= MAX_POINTS => v
                .iter()
                .map(|i| index_of(i.as_f64().ok_or_else(|| bad(cmd, "`points` must be point indexes"))?, "points", cmd))
                .collect::<Result<_>>()?,
            Some(_) => return Err(bad(cmd, "`points` must be a list of point indexes")),
        };
        Ok((id, points))
    };
    let items: Vec<(NodeId, BTreeSet<usize>)> = match p.get("items") {
        None | Some(Value::Null) => vec![one(p)?],
        Some(Value::Array(v)) if v.len() <= MAX_POINTS => v.iter().map(one).collect::<Result<_>>()?,
        Some(_) => return Err(bad(cmd, "`items` must be a list of {id, points}")),
    };
    let mut merged: BTreeMap<NodeId, BTreeSet<usize>> = BTreeMap::new();
    for (id, points) in items {
        merged.entry(id).or_default().extend(points);
    }
    if merged.values().map(BTreeSet::len).sum::<usize>() > MAX_POINTS {
        return Err(bad(cmd, format!("at most {MAX_POINTS} points")));
    }
    Ok(merged.into_iter().collect())
}

/// Run `f` on each mesh point `items` names, as one undo step `label` (an index out of range
/// fails it, changing nothing); with `envelopes`, on warp and mesh envelopes' points too. When `f`
/// changes no point, nothing changes and no undo step is recorded.
fn with_points(
    s: &mut Session,
    items: &[(NodeId, BTreeSet<usize>)],
    cmd: &str,
    label: &str,
    envelopes: bool,
    mut f: impl FnMut(&mut live::MeshPoint) -> Result<()>,
) -> Result<()> {
    let doc = &s.doc()?.doc;
    let mut changes = false;
    for (id, points) in items {
        let mut m = grid_to_edit(doc, *id, cmd, envelopes)?;
        for i in points {
            let q = m.points.get_mut(*i).ok_or_else(|| bad(cmd, "index out of range"))?;
            let before = q.clone();
            f(q)?;
            changes |= *q != before;
        }
    }
    if !changes {
        return Ok(());
    }
    s.edit(label, |d, _| {
        for (id, points) in items {
            edit_grid(d, *id, cmd, envelopes, |m| {
                for i in points {
                    f(m.points.get_mut(*i).ok_or_else(|| bad(cmd, "index out of range"))?)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    })
}

/// The `handle` parameter (0 right, 1 left, 2 down, 3 up), if any.
pub(super) fn handle_param(p: &Value, cmd: &str) -> Result<Option<usize>> {
    match p.get("handle") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_u64() {
            Some(h) if h <= 3 => Ok(Some(h as usize)),
            _ => Err(bad(cmd, "handle must be 0..3")),
        },
    }
}

pub(super) fn index_param(p: &Value, key: &str, cmd: &str) -> Result<usize> {
    index_of(f64_req(p, key, cmd)?, key, cmd)
}

/// `i`, the value of `key`, as an index: a whole number ≥ 0.
fn index_of(i: f64, key: &str, cmd: &str) -> Result<usize> {
    if i < 0.0 {
        return Err(bad(cmd, "index must be ≥ 0"));
    }
    Ok(whole(i, key, cmd)? as usize)
}

/// `x`, the value of `key`, when it is a whole number, and an error otherwise.
pub(super) fn whole(x: f64, key: &str, cmd: &str) -> Result<f64> {
    if x.fract() == 0.0 { Ok(x) } else { Err(bad(cmd, format!("`{key}` must be a whole number"))) }
}

/// The solid paint a command gives a mesh point: the color of `swatch` at `tint` (linked to it
/// when it is a global or spot color), else `color`; `None` without either.
fn point_paint(s: &Session, p: &Value, cmd: &str) -> Result<Option<Paint>> {
    let color = color_param(p, "color", cmd)?.map(|c| Paint::solid(crate::cmd::paint::new_color(s, p, c)));
    let tint = crate::cmd::paint::tint_param(p, cmd)?;
    match crate::cmd::text_param(p, "swatch", cmd)? {
        None if tint.is_some() => Err(bad(cmd, "`tint` goes with a global or spot `swatch`")),
        None => Ok(color),
        Some(name) => crate::cmd::paint::swatch_solid(&s.doc()?.doc, name, tint).map(Some).map_err(|e| bad(cmd, e)),
    }
}

pub(super) fn mesh_set_color(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.setPointColor";
    check_numbers(p, &["opacity"], C)?;
    crate::cmd::paint::check_keep_model(p, C)?;
    let items = point_items(p, C)?;
    let paint = point_paint(s, p, C)?;
    let opacity = p.get("opacity").and_then(Value::as_f64);
    if paint.is_none() && opacity.is_none() {
        return Err(bad(C, "missing `color` or `opacity`"));
    }
    with_points(s, &items, C, "Mesh Point Color", false, |pt| {
        if let Some(c) = &paint {
            pt.set_paint(c);
        }
        if let Some(o) = opacity {
            pt.opacity = o.clamp(0.0, 1.0) as f32;
        }
        Ok(())
    })?;
    ok()
}

pub(super) fn mesh_move_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.movePoint";
    let index = index_param(p, "index", C)?;
    let q = Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    let handle = handle_param(p, C)?;
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    if warp_point_stays(&s.doc()?.doc, id, index, handle, q, C)? {
        return ok();
    }
    with_mesh(s, p, C, "Move Mesh Point", true, |m| {
        let pt = m.points.get_mut(index).ok_or_else(|| bad(C, "index out of range"))?;
        match handle {
            Some(h) => pt.handles[h] = q - pt.p,
            None => pt.p = q,
        }
        Ok(())
    })?;
    ok()
}

pub(super) fn mesh_move_points(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.movePoints";
    let items = point_items(p, C)?;
    let (dx, dy) = (f64_req(p, "dx", C)?, f64_req(p, "dy", C)?);
    // `Session::edit` refuses a move past the canvas's coordinate range.
    with_points(s, &items, C, "Move Mesh Points", true, |pt| {
        pt.p = Point::new(pt.p.x + dx, pt.p.y + dy);
        Ok(())
    })?;
    ok()
}

pub(super) fn mesh_add_line(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.addLine";
    let q = Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    crate::cmd::paint::check_keep_model(p, C)?;
    check_numbers(p, &["tolerance"], C)?;
    let tol = f64_or(p, "tolerance", 0.0).max(0.0);
    let paint = point_paint(s, p, C)?;
    let add = move |m: &mut GradientMesh| {
        let i = m.add_lines_at(q, tol).ok_or_else(|| bad(C, "point is outside the mesh"))?;
        if let Some(c) = &paint {
            m.points[i].set_paint(c);
        }
        Ok(i)
    };
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    if s.script_running() {
        return Err(EngineError::Busy);
    }
    // The lines are added to a copy of the object. A point that is already a mesh point adds none:
    // when its color stays too, nothing changes and no undo step is recorded. The grid is compared,
    // not the node: a mesh envelope stored without handles takes them in any edit, a warp becomes
    // a mesh envelope, and neither keeps colors, so only their points and handles count.
    let orig = s.doc()?.doc.node(id).ok_or(EngineError::NoNode(id))?.clone();
    let colored = matches!(orig.kind, NodeKind::Mesh(_));
    let mut node = orig.clone();
    let (i, same) = edit_node(&mut node, C, true, |m| {
        let before = m.clone();
        let i = add(m)?;
        let shape = |g: &GradientMesh| (g.rows, g.cols, g.points.iter().map(|q| (q.p, q.handles)).collect::<Vec<_>>());
        Ok((i, if colored { *m == before } else { shape(m) == shape(&before) }))
    })?;
    if same {
        return Ok(json!({ "index": i }));
    }
    let index = s.edit("Add Mesh Line", move |d, _| {
        let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
        // Settling typed values before the edit may have changed the object: add the lines again.
        if n.kind != orig.kind {
            return edit_node(n, C, true, add);
        }
        n.kind = node.kind;
        Ok(i)
    })?;
    Ok(json!({ "index": index }))
}

pub(super) fn mesh_delete_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.deletePoint";
    let index = index_param(p, "index", C)?;
    with_mesh(s, p, C, "Delete Mesh Point", true, |m| {
        if m.remove_point_lines(index) { Ok(()) } else { Err(bad(C, "only interior mesh lines can be deleted")) }
    })?;
    ok()
}

/// The gradient meshes in the subtrees of `roots` of `d`, leaving out those that another live
/// object there still draws from, such as the keys a live blend interpolates.
pub(crate) fn meshes_under(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    fn collect(n: &Node, out: &mut Vec<NodeId>) {
        if is_mesh(n) {
            out.push(n.id);
        } else if !live::is_live(n) {
            for c in n.children().into_iter().flatten() {
                collect(c, out);
            }
        }
    }
    let mut meshes = vec![];
    for n in roots.iter().filter_map(|r| d.node(*r)) {
        collect(n, &mut meshes);
    }
    meshes
}

/// The status of an Expand that would make more from gradient meshes than a [`MeshBudget`] holds.
const TOO_MANY_MESH_PIECES: &str = "Expand: the gradient meshes would make too many objects or anchor points; nothing was expanded";

/// What expanding gradient meshes may still make.
#[derive(Clone, Copy)]
pub(crate) struct MeshBudget {
    objects: usize,
    anchors: usize,
}

impl MeshBudget {
    /// Spends a group of `pieces`, or is refused with [`TOO_MANY_MESH_PIECES`] when not enough is left.
    fn take(&mut self, pieces: &[live::MeshPiece]) -> Result<()> {
        let anchors = pieces.iter().map(|p| p.pts.len()).sum();
        // The group takes the place of the mesh, so only its children add objects.
        let left = self.objects.checked_sub(pieces.len()).zip(self.anchors.checked_sub(anchors));
        let (objects, anchors) = left.ok_or_else(|| EngineError::Other(TOO_MANY_MESH_PIECES.into()))?;
        *self = Self { objects, anchors };
        Ok(())
    }
}

/// Counts the saved art and path anchors that mesh expansion can grow.
fn saved_size(d: &Document) -> (usize, usize) {
    fn anchors(path: &craft_geom::PathData) -> usize {
        path.subpaths.iter().map(|sp| sp.anchors.len()).sum()
    }

    fn appearance_anchors(appearance: &vectorcraft_doc::Appearance) -> usize {
        appearance
            .items
            .iter()
            .filter_map(|item| match item {
                vectorcraft_doc::AppearanceItem::Stroke(stroke) => Some([&stroke.start_arrow, &stroke.end_arrow]),
                _ => None,
            })
            .flatten()
            .map(|arrow| match arrow {
                Some(vectorcraft_doc::Arrowhead::Custom(head)) => anchors(&head.path),
                _ => 0,
            })
            .sum()
    }

    let mut size = (0, d.graphic_styles.iter().map(|style| appearance_anchors(&style.appearance)).sum::<usize>());
    let mut layer_wrap_anchors = 0;
    d.visit_stored(|node, place| {
        // Mounted art is stored in an untyped field and does not use the reader's typed budgets.
        if matches!(place.root, vectorcraft_doc::StoredRoot::Mounted(_)) {
            return;
        }
        let extras = node.extras();
        size.0 += 1 + extras.intertwine_tiers.len() + extras.symbol_overrides.len();
        size.1 += appearance_anchors(&node.appearance);
        size.1 += extras.intertwine.as_deref().map_or(0, anchors) + extras.intertwine_tiers.iter().map(anchors).sum::<usize>();
        size.1 += match &node.kind {
            NodeKind::Path { path, live, .. } => {
                let base = match live.as_deref() {
                    Some(vectorcraft_doc::LiveShape::Path { base, .. }) => anchors(base),
                    _ => 0,
                };
                anchors(path) + base
            }
            NodeKind::Text(text) => {
                let frame = match &text.kind {
                    vectorcraft_doc::text::TextKind::Area { frame } => anchors(frame),
                    vectorcraft_doc::text::TextKind::OnPath { path, .. } => anchors(path),
                    vectorcraft_doc::text::TextKind::Point => 0,
                };
                let wrap = text.wrap.iter().map(|shape| anchors(&shape.path)).sum::<usize>();
                let stored_wrap = if place.in_layers() {
                    layer_wrap_anchors += wrap;
                    0
                } else {
                    wrap
                };
                frame + stored_wrap + text.type_path_paint.as_deref().map_or(0, appearance_anchors)
            }
            NodeKind::Blend { spec, .. } => spec.spine.as_ref().map_or(0, anchors),
            NodeKind::Envelope { kind, .. } => match kind.as_ref() {
                EnvelopeKind::TopObject { path, .. } => anchors(path),
                _ => 0,
            },
            _ => 0,
        };
    });
    let wrap_anchors = layer_wrap_anchors.max(vectorcraft_doc::text::wrap_work(d));
    (size.0, size.1.saturating_add(wrap_anchors))
}

/// What expanding gradient meshes in `d` may make: at most [`live::MAX_GENERATED`] objects, and no
/// more objects and anchor points than keep `d` ([`saved_size`]) within what a document is read
/// back with ([`vectorcraft_doc::node::MAX_READ_NODES`], [`craft_geom::path::MAX_READ_ANCHORS`]).
pub(crate) fn mesh_budget(d: &Document) -> MeshBudget {
    let (objects, anchors) = saved_size(d);
    MeshBudget {
        objects: live::MAX_GENERATED.min(vectorcraft_doc::node::MAX_READ_NODES.saturating_sub(objects)),
        anchors: craft_geom::path::MAX_READ_ANCHORS.saturating_sub(anchors),
    }
}

/// Checks the result after expansion and any other edits in the same undo step.
pub(crate) fn check_mesh_document_budget(d: &Document) -> Result<()> {
    check_saved_size(d, vectorcraft_doc::node::MAX_READ_NODES, craft_geom::path::MAX_READ_ANCHORS)
}

fn check_saved_size(d: &Document, max_objects: usize, max_anchors: usize) -> Result<()> {
    let (objects, anchors) = saved_size(d);
    if objects > max_objects || anchors > max_anchors {
        return Err(EngineError::Other(TOO_MANY_MESH_PIECES.into()));
    }
    Ok(())
}

/// The group of flat-colored pieces that the gradient mesh `n` of `d` expands into, with ids that
/// are free in `d`. The pieces are cut and colored as in SVG export, and those of an opaque mesh
/// reach under the pieces painted after them ([`GradientMesh::overlapping_pieces`]). Text wraps
/// around the outlines of a wrap object's members together by the even-odd rule, so in a mesh that
/// wraps text, or is in a group that does, the pieces meet without overlapping. The mesh's effects
/// and other object attributes, including its perspective plane and text wrap, stay on the group,
/// which is one element of a knockout group around it, as the mesh was. The pieces are taken from
/// `left` before any path is made.
fn mesh_group(d: &mut Document, n: &Node, left: &mut MeshBudget) -> Result<Node> {
    let NodeKind::Mesh(m) = &n.kind else {
        return Err(EngineError::NoNode(n.id));
    };
    if !m.is_valid() {
        return Err(EngineError::Other("Expand Gradient Mesh: the gradient mesh is damaged; nothing was expanded".into()));
    }
    let (mut wraps, mut knocked_out) = (false, d.page_knockout);
    for p in d.ancestry(n.id).unwrap_or_default().iter().filter_map(|i| d.node(*i)) {
        wraps |= p.extras().wrap.is_some();
        if p.id != n.id {
            knocked_out = p.knocks_out(knocked_out);
        }
    }
    let pieces = if wraps { m.pieces(8) } else { m.overlapping_pieces(8) };
    left.take(&pieces)?;
    let mut g = live::expanded_group_with_children(n, live::mesh_piece_nodes(m, pieces));
    // A mesh is one element. An explicit knockout setting on the leaf cannot become active
    // between its pieces when it becomes a group.
    if knocked_out || n.knockout == vectorcraft_doc::Knockout::On {
        g.knockout = vectorcraft_doc::Knockout::Off;
    }
    g.appearance.effects = n.appearance.effects.clone();
    g.extras = n.extras.clone();
    g.bbox_angle = n.bbox_angle;
    fix_ids(d, &mut g);
    Ok(g)
}

/// Object › Expand: each of `meshes` in `d` becomes a group of flat-colored pieces ([`mesh_group`])
/// in its place in the stacking order and with its id. All the meshes together stay within `left`;
/// past it nothing is expanded and the error is [`TOO_MANY_MESH_PIECES`]. Returns how many meshes
/// were expanded.
pub(crate) fn expand_meshes(d: &mut Document, meshes: &[NodeId], mut left: MeshBudget) -> Result<usize> {
    let mut groups = vec![];
    for id in meshes {
        let Some(n) = d.node(*id).filter(|n| is_mesh(n)).cloned() else { continue };
        groups.push((*id, mesh_group(d, &n, &mut left)?));
    }
    let count = groups.len();
    for (id, g) in groups {
        *d.node_mut(id).ok_or(EngineError::NoNode(id))? = g;
    }
    Ok(count)
}

pub(super) fn mesh_expand(s: &mut Session, _: &Value) -> Result<Value> {
    let meshes = selected_of(s, is_mesh);
    let ids = s.edit("Expand Gradient Mesh", |d, sel| {
        let mut out = vec![];
        let mut left = mesh_budget(d);
        for m in &meshes {
            let Some(n) = d.node(*m).cloned() else { continue };
            let g = mesh_group(d, &n, &mut left)?;
            out.extend(replace_with(d, *m, vec![g])?);
        }
        check_mesh_document_budget(d)?;
        sel.set(out.iter().copied());
        Ok(out)
    })?;
    Ok(ids_json(&ids))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn run(s: &mut Session, id: &str, p: Value) -> Value {
        s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
    }

    /// A selected 2 × 2 gradient mesh on a 40 pt square at `x`, its points shading across both sides.
    fn mesh(s: &mut Session, x: f64) -> NodeId {
        let id = run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40}))["id"].as_u64().unwrap_or_default();
        run(s, "object.mesh.create", json!({"rows": 2, "cols": 2}));
        for k in 0..9u32 {
            let color = format!("#{:02x}{:02x}40", (k % 3) * 120, (k / 3) * 120);
            run(s, "object.mesh.setPointColor", json!({"id": id, "index": k, "color": color}));
        }
        NodeId(id)
    }

    /// The objects and anchor points that expanding the meshes `ids` takes.
    fn need(d: &Document, ids: &[NodeId]) -> MeshBudget {
        let mut need = MeshBudget { objects: 0, anchors: 0 };
        for n in ids.iter().filter_map(|id| d.node(*id)) {
            let NodeKind::Mesh(m) = &n.kind else { continue };
            let pieces = m.overlapping_pieces(8);
            need.objects += pieces.len();
            need.anchors += pieces.iter().map(|p| p.pts.len()).sum::<usize>();
        }
        need
    }

    #[test]
    fn meshes_under_leaves_the_keys_of_a_live_blend() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let (a, b, free) = (mesh(&mut s, 10.0), mesh(&mut s, 60.0), mesh(&mut s, 120.0));
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let blend = run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().map(NodeId).unwrap_or(a);
        run(&mut s, "select.set", json!({"ids": [blend.0, free.0]}));
        let group = run(&mut s, "object.group", json!({}))["id"].as_u64().map(NodeId).unwrap_or(a);
        let d = s.doc().map(|st| (*st.doc).clone()).unwrap_or_else(|e| panic!("{e}"));
        assert!(d.node(blend).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. })));
        assert_eq!(meshes_under(&d, &[group]), vec![free]);
    }

    #[test]
    fn both_expand_commands_leave_valid_and_damaged_meshes_unchanged_on_error() {
        for command in ["object.expand", "object.mesh.expand"] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 200, "height": 200}));
            let (good, damaged) = (mesh(&mut s, 10.0), mesh(&mut s, 100.0));
            run(&mut s, "select.set", json!({"ids": [good.0, damaged.0]}));
            s.edit("Damage the second mesh", |d, _| {
                let node = d.node_mut(damaged).ok_or(EngineError::NoNode(damaged))?;
                if let NodeKind::Mesh(m) = &mut node.kind {
                    m.points.pop();
                }
                Ok(())
            })
            .unwrap();

            let before = s.doc().unwrap().doc.clone();
            let selection = s.doc().unwrap().selection.objects.clone();
            let undo = s.doc().unwrap().history.undo.len();
            let error = s.execute(command, &json!({})).unwrap_err();
            assert!(error.to_string().contains("gradient mesh is damaged"), "{command}: {error}");
            let after = s.doc().unwrap();
            assert_eq!(after.doc.layers, before.layers, "{command} rolls back the first mesh");
            assert_eq!(after.selection.objects, selection, "{command}");
            assert_eq!(after.history.undo.len(), undo, "{command}");
        }
    }

    #[test]
    fn a_mesh_in_a_group_that_wraps_text_expands_without_overlap() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let a = mesh(&mut s, 10.0);
        let group = run(&mut s, "object.group", json!({}))["id"].as_u64().map(NodeId).unwrap_or(a);
        let mut d = s.doc().map(|st| (*st.doc).clone()).unwrap_or_else(|e| panic!("{e}"));
        let NodeKind::Mesh(m) = d.node(a).map(|n| n.kind.clone()).unwrap_or_else(|| panic!("the mesh")) else { panic!("a mesh") };
        assert_ne!(m.pieces(8), m.overlapping_pieces(8));
        if let Some(n) = d.node_mut(group) {
            n.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
        }
        let budget = mesh_budget(&d);
        expand_meshes(&mut d, &[a], budget).unwrap_or_else(|e| panic!("{e}"));
        let outline = vectorcraft_doc::text::wrap_outline(d.node(group).unwrap_or_else(|| panic!("the group")));
        let anchors = |pieces: Vec<live::MeshPiece>| pieces.iter().map(|p| p.pts.len()).sum::<usize>();
        assert_eq!(outline.subpaths.iter().map(|sp| sp.anchors.len()).sum::<usize>(), anchors(m.pieces(8)));
    }

    #[test]
    fn the_saved_size_counts_masks_and_the_outlines_text_wraps_around() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "Area type", "area": {"width": 180, "height": 180}}));
        let a = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40}))["id"].as_u64().map(NodeId).unwrap_or(NodeId(0));
        let mut d = s.doc().map(|st| (*st.doc).clone()).unwrap_or_else(|e| panic!("{e}"));
        let (objects, anchors) = saved_size(&d);
        let copy = d.node(a).cloned().unwrap_or_else(|| panic!("the rectangle"));
        if let Some(n) = d.node_mut(a) {
            n.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
        }
        let wrapped = saved_size(&d);
        assert_eq!(wrapped, (objects, anchors + vectorcraft_doc::text::wrap_work(&d)));
        assert!(wrapped.1 > anchors, "the type copies the outline");
        assert!(check_saved_size(&d, objects, wrapped.1).is_ok());
        let err = check_saved_size(&d, objects, wrapped.1 - 1).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err.contains(TOO_MANY_MESH_PIECES), "{err}");
        if let Some(n) = d.node_mut(a) {
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(copy, true)));
        }
        let masked = saved_size(&d);
        assert_eq!(masked.0, wrapped.0 + 1, "the mask's art");
        assert!(masked.1 > wrapped.1);
    }

    #[test]
    fn the_saved_size_counts_graph_art_and_text_baselines() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let id = run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "Curve"}))["id"].as_u64().map(NodeId).unwrap();
        let mut d = (*s.doc().unwrap().doc).clone();
        let (objects, points) = saved_size(&d);
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 30.0));
        let NodeKind::Text(text) = &mut d.node_mut(id).unwrap().kind else { panic!("text fixture") };
        text.kind = vectorcraft_doc::text::TextKind::OnPath { path: path.clone(), start: 0.0, end: None };
        assert_eq!(saved_size(&d), (objects, points + 4));

        let art = Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::default_art());
        d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Marker".into(), art: std::sync::Arc::new(art) });
        assert_eq!(saved_size(&d), (objects + 1, points + 8));
        assert!(check_saved_size(&d, objects, points + 8).is_err());
        assert!(check_saved_size(&d, objects + 1, points + 7).is_err());
        assert!(check_saved_size(&d, objects + 1, points + 8).is_ok());
    }

    #[test]
    fn a_mesh_in_a_knockout_group_expands_into_one_element_of_it() {
        use vectorcraft_doc::Knockout;
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let a = mesh(&mut s, 10.0);
        let group = run(&mut s, "object.group", json!({}))["id"].as_u64().map(NodeId).unwrap_or(a);
        let base = s.doc().map(|st| (*st.doc).clone()).unwrap_or_else(|e| panic!("{e}"));
        for (around, elements) in [(Knockout::On, 1), (Knockout::Neutral, need(&base, &[a]).objects)] {
            let mut d = base.clone();
            if let Some(n) = d.node_mut(group) {
                n.knockout = around;
            }
            let budget = mesh_budget(&d);
            expand_meshes(&mut d, &[a], budget).unwrap_or_else(|e| panic!("{e}"));
            let members = d.node(group).and_then(|n| n.children()).unwrap_or_else(|| panic!("the group"));
            assert_eq!(Node::knockout_elements(members).len(), elements, "{around:?}");
        }
    }

    #[test]
    fn expanding_meshes_past_the_limit_expands_none_of_them() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let (a, b) = (mesh(&mut s, 10.0), mesh(&mut s, 100.0));
        let mut d = s.doc().map(|st| (*st.doc).clone()).unwrap_or_else(|e| panic!("{e}"));
        let (before_objects, _) = saved_size(&d);
        let both = need(&d, &[a, b]);
        assert!(need(&d, &[a]).objects > 2, "the shaded mesh is cut into several pieces");
        for short in [MeshBudget { objects: both.objects - 1, ..both }, MeshBudget { anchors: both.anchors - 1, ..both }] {
            let err = expand_meshes(&mut d, &[a, b], short).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(err.contains(TOO_MANY_MESH_PIECES), "{err}");
            for id in [a, b] {
                assert!(d.node(id).is_some_and(is_mesh), "the first mesh, which fits, stays a mesh too");
            }
        }
        assert_eq!(expand_meshes(&mut d, &[a, b], both).ok(), Some(2), "exactly enough");
        assert_eq!(saved_size(&d).0 - before_objects, both.objects, "only the new pieces use the budget");
        assert!(d.node(a).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. })));
    }

    #[test]
    fn both_expand_commands_keep_the_mesh_groups_object_attributes() {
        let plane = vectorcraft_doc::PerspectiveAttachment::new("right", 5.0);
        let wrap = vectorcraft_doc::TextWrap { offset: 12.0, invert: true };
        for command in ["object.expand", "object.mesh.expand"] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 200, "height": 200}));
            let id = mesh(&mut s, 10.0);
            if command == "object.mesh.expand" {
                let shadow = json!({"x": 10, "y": 0, "blur": 0, "opacity": 100});
                run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow}));
            }
            s.edit("Set fixture attributes", |d, _| {
                let node = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
                node.bbox_angle = 0.5;
                let mut extras = node.extras_mut();
                extras.perspective = Some(Box::new(plane.clone()));
                extras.wrap = Some(wrap);
                Ok(())
            })
            .unwrap();

            let result = run(&mut s, command, json!({}));
            let group = NodeId(result["ids"][0].as_u64().unwrap());
            let g = s.doc().unwrap().doc.node(group).unwrap();
            assert!(matches!(g.kind, NodeKind::Group { .. }), "{command}");
            assert_eq!(g.extras().perspective.as_deref(), Some(&plane), "{command}");
            assert_eq!(g.extras().wrap, Some(wrap), "{command}");
            assert_eq!(g.bbox_angle, 0.5, "{command}");
            if command == "object.mesh.expand" {
                assert_eq!(g.appearance.effects.len(), 1, "Expand Gradient Mesh keeps the shadow on the group");
            }
        }
    }
}
