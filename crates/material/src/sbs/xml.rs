pub(super) use craft_sbs::xml::{child_element, child_value, children_named, parse_floats};

use roxmltree::Node as XmlNode;

pub(super) fn string_parameter<'a>(implementation: XmlNode<'a, '_>, name: &str) -> Option<&'a str> {
    let parameters = child_element(implementation, "parameters")?;
    let parameter = children_named(parameters, "parameter").find(|p| child_value(*p, "name") == Some(name))?;
    child_value(child_element(parameter, "paramValue")?, "constantValueString")
}
