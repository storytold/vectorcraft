use super::sbs_value::{SbsValue, sbs_constant};
use super::xml::child_element;
use roxmltree::Node as XmlNode;

pub(super) fn fallback(param: XmlNode) -> Option<SbsValue> {
    child_element(param, "materialcraftFallback").and_then(sbs_constant)
}
