use super::xml::child_value;
use materialcraft_core::Graph;
use roxmltree::Node as XmlNode;

const IMAGE_PREFIX: &str = "materialcraft.previewImage.";
const LINEAR_PREFIX: &str = "materialcraft.previewLinear.";

pub(super) fn read_resource(graph: &mut Graph, identifier: &str, resource: Option<String>) {
    // A matching preview option retains the interpretation explicitly chosen for this resource.
    if resource.is_some() && graph.input_images.get(identifier) == resource.as_ref() {
        return;
    }
    graph.input_images_linear.remove(identifier);
    if let Some(name) = resource {
        graph.input_images.insert(identifier.to_string(), name);
        graph.input_images_from_file.insert(identifier.to_string());
    } else {
        graph.input_images.remove(identifier);
        graph.input_images_from_file.remove(identifier);
    }
}

pub(super) fn read(option: XmlNode, graph: &mut Graph) {
    let Some(name) = child_value(option, "name") else { return };
    let Some(value) = child_value(option, "value") else { return };

    if let Some(identifier) = name.strip_prefix(IMAGE_PREFIX) {
        graph.input_images.insert(identifier.to_string(), value.to_string());
    } else if let Some(identifier) = name.strip_prefix(LINEAR_PREFIX)
        && value == "1"
    {
        graph.input_images_linear.insert(identifier.to_string());
    }
}

#[cfg(test)]
mod tests {
    use crate::sbs::tests::read;
    use materialcraft_core::Graph;

    #[test]
    fn image_bridge_binding_takes_precedence_over_a_legacy_preview_name() {
        let xml = br#"<package><dependencies><dependency><filename v="?himself"/><uid v="1"/></dependency></dependencies>
            <content><group><identifier v="Masks"/><content><resource><identifier v="grain"/><type v="bitmap"/>
            <format v="png"/><filepath v="grain.png"/></resource></content></group>
            <graph><identifier v="Paint"/><paraminputs><paraminput><identifier v="height"/><uid v="12"/><type v="2"/></paraminput></paraminputs>
            <options><option><name v="materialcraft.previewImage.height"/><value v="old"/></option></options>
            <compNodes><compNode><uid v="13"/><compImplementation><compInputBridge><entry v="12"/><parameters>
            <parameter><name v="bitmapresourcepath"/><relativeTo v="0"/><paramValue><constantValueString v="pkg:///Masks/grain?dependency=1"/>
            </paramValue></parameter></parameters></compInputBridge></compImplementation></compNode></compNodes></graph></content></package>"#;
        let package = read(xml).pkg;
        assert_eq!(package.graphs[0].input_images.get("height").map(String::as_str), Some("grain"));
        assert!(package.graphs[0].input_images_from_file.contains("height"));
    }

    #[test]
    fn clearing_the_bridge_resource_clears_its_preview_interpretation() {
        let mut graph = Graph::new("Paint");
        graph.input_images.insert("height".into(), "grain".into());
        graph.input_images_linear.insert("height".into());
        super::read_resource(&mut graph, "height", Some("grain".into()));
        assert!(graph.input_images_linear.contains("height"));
        super::read_resource(&mut graph, "height", Some("different".into()));
        assert!(graph.input_images_linear.is_empty());
        assert!(graph.input_images_from_file.contains("height"));
        super::read_resource(&mut graph, "height", None);
        assert!(graph.input_images.is_empty());
        assert!(graph.input_images_from_file.is_empty());
    }
}
