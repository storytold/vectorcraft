//! What a pass over an SVG keeps for its XML nodes.

use craft_svg::tree::usvg::roxmltree;

/// A value for each node of a document, by the node's place in it. The ids it is asked for are those of
/// that document: an id holds only the place.
pub(super) struct ByNode<T>(Vec<T>);

impl<T: Copy> ByNode<T> {
    /// `value` for each node of `xml`.
    pub(super) fn new(xml: &roxmltree::Document, value: T) -> Self {
        ByNode(vec![value; xml.descendants().len()])
    }

    /// The value of node `id`; `None` past the last node.
    pub(super) fn get(&self, id: roxmltree::NodeId) -> Option<T> {
        self.0.get(id.get_usize()).copied()
    }

    /// Sets the value of node `id`, and gives the one it had; `None` past the last node.
    pub(super) fn replace(&mut self, id: roxmltree::NodeId, value: T) -> Option<T> {
        self.0.get_mut(id.get_usize()).map(|kept| std::mem::replace(kept, value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_node_keeps_its_own_value() {
        let xml = roxmltree::Document::parse("<svg>a<g><rect/></g><!--b--><path/></svg>").unwrap();
        let mut places = ByNode::new(&xml, usize::MAX);
        for (at, n) in xml.descendants().enumerate() {
            assert_eq!(places.replace(n.id(), at), Some(usize::MAX));
        }
        let kept: Vec<_> = xml.descendants().map(|n| places.get(n.id())).collect();
        assert_eq!(kept, (0..7).map(Some).collect::<Vec<_>>(), "the root, <svg>, its text, <g>, <rect>, the comment and <path>");
    }
}
