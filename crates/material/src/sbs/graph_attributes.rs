use super::xml::{child_value, xml_escape};
use materialcraft_core::{Attributes, Graph};
use roxmltree::Node;
use std::fmt::Write;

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

pub(super) fn write(output: &mut String, graph: &Graph) {
    output.push_str("<attributes>");
    write_fields(output, &graph.attributes);
    if graph.function.is_none() && graph.physical_size != [0.0; 3] {
        let [x, y, z] = graph.physical_size;
        let _ = write!(output, "<physicalSize v=\"{x} {y} {z}\"/>");
    }
    output.push_str("</attributes>");
    for (tag, value) in [
        ("materialcraftMaterialModel", &graph.material_model),
        ("materialcraftGraphIcon", &graph.icon),
        ("materialcraftTemplateCategory", &graph.template.category),
        ("materialcraftTemplateDescription", &graph.template.description),
    ] {
        if !value.is_empty() {
            let _ = write!(output, "<{tag} v=\"{}\"/>", xml_escape(value));
        }
    }
    if graph.template.enabled {
        output.push_str(r#"<materialcraftTemplate v="1"/>"#);
    }
    if graph.exclude_from_publication {
        output.push_str(r#"<materialcraftExcludeFromPublication v="1"/>"#);
    }
}

pub(super) fn write_fields(output: &mut String, attributes: &Attributes) {
    for (tag, value) in [
        ("category", &attributes.category),
        ("description", &attributes.description),
        ("author", &attributes.author),
        ("tags", &attributes.tags),
        ("label", &attributes.label),
        ("authorURL", &attributes.author_url),
        ("group", &attributes.group),
        ("userdata", &attributes.user_data),
    ] {
        if !value.is_empty() {
            let _ = write!(output, "<{tag} v=\"{}\"/>", xml_escape(value));
        }
    }
    if attributes.hide_in_library {
        output.push_str("<hideInLibrary v=\"1\"/>");
    }
}
