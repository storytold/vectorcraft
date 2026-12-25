//! The anchor points and segments picked with Direct Selection, as plug-ins are given them.

use serde_json::{Value, json};
use vectorcraft_doc::{AnchorRef, Node, NodeKind, SegmentRef, Selection};

/// What `selection` has picked on path or compound path `n`: `{"anchors": [[subpath, anchor], …],
/// "segments": [[subpath, segment], …]}`, numbered as in the `path` of [`super::encode`] (a compound
/// path's subpaths are its members' in order). `anchors` leaves out the ends of the picked segments,
/// which the selection holds only to move them. `None` when nothing is picked on it, and for other
/// objects; picks its path does not have are left out.
pub(super) fn selected(n: &Node, selection: &Selection) -> Option<Value> {
    if selection.anchors.is_empty() && selection.segments.is_empty() {
        return None;
    }
    let (mut anchors, mut segments) = (Vec::new(), Vec::new());
    match &n.kind {
        NodeKind::Path { .. } => {
            add(n, selection, 0, &mut anchors, &mut segments);
        }
        NodeKind::Compound { children, .. } => {
            children.iter().fold(0, |first, member| first + add(member, selection, first, &mut anchors, &mut segments));
        }
        _ => return None,
    }
    (!anchors.is_empty() || !segments.is_empty()).then(|| json!({"anchors": anchors, "segments": segments}))
}

/// Adds the picks on path `n`, whose first subpath is number `first`, and returns how many subpaths
/// it has (none for another object).
fn add(n: &Node, selection: &Selection, first: usize, anchors: &mut Vec<AnchorRef>, segments: &mut Vec<SegmentRef>) -> usize {
    let Some(path) = n.path_data() else { return 0 };
    let has_segment = |&(sub, segment): &SegmentRef| path.subpaths.get(sub).is_some_and(|s| segment < s.segment_count());
    let picked = selection.segments.get(&n.id);
    let is_picked = |segment: SegmentRef| has_segment(&segment) && picked.is_some_and(|p| p.contains(&segment));
    for &(sub, anchor) in selection.anchors.get(&n.id).into_iter().flatten() {
        let Some(count) = path.subpaths.get(sub).map(|s| s.anchors.len()).filter(|count| anchor < *count) else { continue };
        let before = anchor.checked_sub(1).unwrap_or(count - 1);
        if !is_picked((sub, anchor)) && !is_picked((sub, before)) {
            anchors.push((first + sub, anchor));
        }
    }
    segments.extend(picked.into_iter().flatten().filter(|s| has_segment(s)).map(|&(sub, segment)| (first + sub, segment)));
    path.subpaths.len()
}
