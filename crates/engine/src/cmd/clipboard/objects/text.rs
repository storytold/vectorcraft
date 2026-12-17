//! Text nodes: VectorCraft type as craft-objects text and stories, and back.
//!
//! Type goes out as its outlines, painted as the type is, and craft-objects text pastes as its
//! fallback.

use craft_objects::model::{self as co, Group, NodeKind as CoKind};
use vectorcraft_doc::{Node, TextObject};

use super::read::Reader;
use super::write::{Mode, Writer, needs};

/// Copy: the kind of type object `n` (its type `t`). In [`Mode::Core`] it is drawn with core
/// kinds only (a fallback holds no text). What the core can't carry goes to `own`.
pub(super) fn to_objects(w: &mut Writer<'_>, n: &Node, _t: &TextObject, mode: Mode, own: &mut Vec<&'static str>) -> Option<CoKind> {
    // The outlines group carries the node's transparency, which the node itself keeps: only its
    // members are drawn here.
    let Some(outlines) = crate::cmd::flatten::outlined_text(n) else {
        own.push(needs::TEXT);
        return Some(CoKind::Group(Group::default()));
    };
    let mut children = Vec::new();
    for c in outlines.children().into_iter().flatten() {
        let mut lost = Vec::new();
        children.extend(w.node(c, false, mode, &mut lost));
        own.extend(lost);
    }
    Some(CoKind::Group(Group { children, ..Group::default() }))
}

/// Paste: VectorCraft's node for text node `node` (its kind `text`, its story in the reader's
/// payload), in the node's own space; the reader places it by the node's transform. `None`: the
/// reader draws the node's fallback.
pub(super) fn from_objects(r: &mut Reader, _node: &co::Node, _text: &co::Text) -> Option<Node> {
    r.report.drop_feature(co::Feature::Text);
    None
}
