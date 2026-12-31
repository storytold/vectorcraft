//! A placed document replaced by an editable copy of its art.

use std::collections::BTreeMap;
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use vectorcraft_color::Paint;
use vectorcraft_doc::placed_document::ReadDocument;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, PlacedDocument};
use vectorcraft_engine_base::{EngineError, Result, bad};

use super::StretchedStrokes;
use crate::gradient_inks::InkNotes;

/// `nodes` as one group, clipped to `clip` (its own ids: what drawing reads).
pub fn group(nodes: Vec<Node>, clip: Option<Rect>) -> Node {
    let mut children: Vec<Arc<Node>> = nodes.into_iter().map(Arc::new).collect();
    if let Some(r) = clip {
        children.insert(0, Arc::new(crate::placed::clip_path(NodeId(0), r)));
    }
    Node::new(NodeId(0), NodeKind::Group { children, clip: clip.is_some() })
}

/// `nodes` (art of `src`, which placed document `id` shows) as one group of `d`, placed by `m`
/// ([`crate::placed::place_art`]), the resources they use joining `d`; with `clip`, a clip group that clips
/// to that box of the file. Threaded frames stay apart, each with the text it shows.
fn editable_art(
    d: &mut Document,
    id: NodeId,
    src: &mut Document,
    mut nodes: Vec<Node>,
    clip: Option<Rect>,
    m: Affine,
    cmd: &str,
) -> Result<EditableArt> {
    let random_blend_refused = crate::placed::settle_random(&mut nodes);
    crate::placed::symbols::fit(src, &mut nodes, m, cmd)?;
    let (renamed, definition_blend_refused) = crate::placed::adopt::adopt(d, src, &mut nodes, cmd)?;
    let (mut children, _) = crate::placed::copies(d, &nodes, &[]);
    if let Some(r) = clip {
        children.insert(0, Arc::new(crate::placed::clip_path(d.alloc_id(), r)));
    }
    let art = Node::new(d.alloc_id(), NodeKind::Group { children, clip: clip.is_some() });
    let (art, strokes) = crate::placed::place_art(d, id, art, m)?;
    Ok(EditableArt { art, renamed, strokes, random_blend_refused: random_blend_refused || definition_blend_refused })
}

/// A placed document's art as a group of another document ([`editable_art`]).
struct EditableArt {
    /// The group.
    art: Node,
    /// The keys of placed documents and images that changed ([`crate::placed::adopt::adopt`]).
    renamed: BTreeMap<String, String>,
    /// What became of the stretched strokes ([`crate::placed::place_art`]).
    strokes: StretchedStrokes,
    /// Whether a blend's random keys stayed live ([`crate::placed::settle_random`]).
    random_blend_refused: bool,
}

/// How many objects [`expand_read`] adds with `boxed` to give the art of `p`, read as `read`, the box
/// around `p`: none to art clipped to an upright box, a path to art that isn't clipped, and a path
/// and a group to art clipped to a turned box.
pub fn box_nodes(p: &PlacedDocument, read: &ReadDocument) -> u64 {
    let [a, b, c, d, _, _] = p.xf.as_coeffs();
    let none = |v: f64| v.abs() < 1e-9;
    match read.art.clips() {
        true if (none(b) && none(c)) || (none(a) && none(d)) => 0,
        true => 2,
        false => 1,
    }
}

/// Placed document `id` in the object tree of `d` replaced by an editable copy of its art, as
/// the engine's `expand` gives, from its file as `read` already. Its own fills and strokes are dropped: a
/// placed document draws only its file's art, and a group would paint them. So are its visible
/// Pathfinder effects, unless its 3D effect builds faces for them
/// ([`settle_object_pieces`](vectorcraft_render::effects::settle_object_pieces)). With `boxed`, art whose
/// clipping path isn't the box around the placed document ([`box_nodes`]) gets an unpainted path of
/// that box, so that an envelope around it and type wrapped around it measure what they measured
/// before. Art that nests too deep in `d` is merged or left out, as the engine's `expand` does, and
/// `notes` get what was done, each once. `None` when the art has no size to be placed by, and otherwise
/// what outlining its stretched strokes changed about the inks of their gradients
/// ([`StretchedStrokes::inks`]).
pub fn expand_read(
    d: &mut Document,
    id: NodeId,
    read: &ReadDocument,
    boxed: bool,
    notes: &mut Vec<String>,
    cmd: &str,
) -> Result<Option<Vec<(NodeId, InkNotes)>>> {
    let n = d.node(id).cloned().ok_or(EngineError::NoNode(id))?;
    let NodeKind::PlacedDocument(p) = &n.kind else { return Err(bad(cmd, format!("object {} is not a placed document", id.0))) };
    let Some(m) = p.art_xf(read.frame) else { return Ok(None) };
    // The art as read is one group, clipped to the frame by its clipping path unless the art's
    // bounds are shown.
    let clips = read.art.clips();
    let nodes: Vec<Node> = read.art.children_over_clipping_path().skip(usize::from(clips)).map(|n| Node::clone(n)).collect();
    // Threaded frames stay apart: a thread would flow again.
    let EditableArt { mut art, renamed, strokes, random_blend_refused } =
        editable_art(d, id, &mut Document::clone(&read.doc), nodes, clips.then_some(read.frame), m, cmd)?;
    super::strokes::note_strokes_kept(notes, strokes.kept);
    crate::placed::note_random_blend_refused(notes, random_blend_refused);
    d.keep_placed_reads_of(read, &renamed);
    if boxed && box_nodes(p, read) > 0 {
        let around = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(p.bounds()), Appearance::basic(Paint::None, Paint::None, 0.0));
        if clips {
            // Type wraps by a clip group's clipping path alone.
            art = Node::group(d.alloc_id(), vec![Arc::new(around), Arc::new(art)]);
        } else if let Some(children) = art.children_mut() {
            children.insert(0, Arc::new(around));
        }
    }
    let mut out = n.clone();
    out.appearance.items.clear();
    out.appearance.contents_index = None;
    out.kind = art.kind;
    out.drop_marks_of_other_kinds();
    out.take_effects_as_group(&n);
    // The parts of a placed document never knock each other out.
    out.knockout = vectorcraft_doc::live::group_knockout(&n, crate::envelope::in_knockout_group(d, id));
    if let Some(depth) = d.stored_depth(id) {
        super::limit_placed(d, &mut out, depth, notes)?;
    }
    vectorcraft_render::effects::settle_object_pieces(d, &mut out, crate::analysis::in_clipping_path(d, id));
    *d.node_mut(id).ok_or(EngineError::NoNode(id))? = out;
    Ok(Some(strokes.inks))
}
