use super::xml::child_value;
use materialcraft_core::Attributes;
use roxmltree::Node;

pub(super) fn read(element: Node<'_, '_>) -> Attributes {
    let text = |tag| child_value(element, tag).unwrap_or_default().to_string();
    Attributes {
        label: text("label"),
        category: text("category"),
        description: text("description"),
        author: text("author"),
        author_url: text("authorURL"),
        tags: text("tags"),
        hide_in_library: child_value(element, "hideInLibrary") == Some("1"),
        group: text("group"),
        user_data: text("userdata"),
        graph_type: String::new(),
    }
}
