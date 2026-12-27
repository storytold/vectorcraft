//! How many points the marks of selected objects have. The canvas uses the count to decide what it
//! draws, and the tools use it to give a press to the marks that show.

use std::sync::Arc;

use vectorcraft_doc::live::{self, GradientMesh};
use vectorcraft_doc::{Node, NodeKind, TextKind};

/// What the view hides among a selected object's members, which the selection marks leave out as
/// the canvas does ([`Node::hidden_by_view`]): template layers while View › Hide Template is on,
/// and paths made into guides while the guides are hidden. The default hides nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewHides {
    /// Template layers are hidden.
    pub templates: bool,
    /// Guides are hidden.
    pub guides: bool,
}

impl ViewHides {
    /// [`Node::drawn_children`] of `n` without the members the view leaves out. Every path of a
    /// compound path stays, since the compound path draws all of them, guides or not.
    pub fn children(self, n: &Node) -> impl Iterator<Item = &Arc<Node>> {
        let hide_guides = self.guides && !matches!(n.kind, NodeKind::Compound { .. });
        n.drawn_children().filter(move |c| !c.hidden_by_view(self.templates, hide_guides))
    }
}

/// Whether `n` is a linked image or a placed document, which the selection marks cross.
pub fn is_linked(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Image(im) => im.link.is_some(),
        NodeKind::PlacedDocument(_) => true,
        _ => false,
    }
}

/// Whether `nodes` have more than `limit` points (`overlay_points`, with the ends of the
/// crossing lines when `crosses`) in what the canvas marks: an envelope without its content, a clip
/// group's clipping path only, and no member that `hides` leaves out. Counting stops at the limit.
pub fn over_limit<'a>(nodes: impl IntoIterator<Item = &'a Node>, crosses: bool, hides: ViewHides, limit: usize) -> bool {
    fn over(n: &Node, left: &mut usize, crosses: bool, hides: ViewHides) -> bool {
        let ends = if crosses && is_linked(n) { 4 } else { 0 };
        match left.checked_sub(overlay_points(n) + ends) {
            Some(l) => *left = l,
            None => return true,
        }
        if n.clips() {
            return n.children().and_then(|children| children.first()).is_some_and(|clip| over(clip, left, crosses, hides));
        }
        !matches!(n.kind, NodeKind::Envelope { .. }) && hides.children(n).any(|c| over(c, left, crosses, hides))
    }
    let mut left = limit;
    nodes.into_iter().any(|n| over(n, &mut left, crosses, hides))
}

/// The anchors of [`GradientMesh::lines`], from the size of the mesh: two for each edge of a patch.
fn mesh_line_ends(m: &GradientMesh) -> usize {
    if !m.is_valid() {
        return 0;
    }
    let (rows, cols) = (m.rows as usize, m.cols as usize);
    2 * ((rows + 1) * cols + (cols + 1) * rows)
}

/// The points counted for `n` itself, without its children: a path's anchors; the anchors of area
/// type's frame or of type on a path's path; the four corners of the box that area type or type on
/// a path in perspective, images, symbol instances and placed documents show; six for point type,
/// its box's corners and the ends of the baseline marker a selected one shows; and the points and
/// the ends of the mesh lines of a gradient mesh or an envelope.
fn overlay_points(n: &Node) -> usize {
    match &n.kind {
        NodeKind::Path { path, .. } => path.anchor_count(),
        NodeKind::Text(t) => match &t.kind {
            TextKind::Point => 6,
            _ if n.extras().perspective.is_some() => 4,
            TextKind::Area { frame } => frame.anchor_count(),
            TextKind::OnPath { path, .. } => path.anchor_count(),
        },
        NodeKind::Image(_) | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) => 4,
        NodeKind::Mesh(m) => mesh_line_ends(m) + m.points.len(),
        NodeKind::Envelope { .. } => {
            let points = live::envelope_outline(n).map_or(0, |path| path.anchor_count());
            live::envelope_overlay(n).map_or(0, |(lines, grid)| lines.anchor_count() + grid.map_or(points, |g| g.points.len()))
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesh_line_ends_match_the_lines_drawn() {
        let at = |u: f64, v: f64| craft_geom::Point::new(u * 40.0, v * 30.0);
        let mut mesh = GradientMesh::from_surface(3, 5, &at, &|_, _| vectorcraft_color::Color::WHITE);
        assert_eq!(mesh_line_ends(&mesh), 76);
        assert_eq!(mesh.lines().anchor_count(), 76);
        // A mesh without all its points draws no lines.
        mesh.points.pop();
        assert_eq!((mesh_line_ends(&mesh), mesh.lines().anchor_count()), (0, 0));
    }
}
