use super::node_parameter::{dynamic_parameter_xml, fallback};
use super::xml::{child_element, child_value, children_named};
use super::{
    function_graph,
    sbs_value::{constant_xml, sbs_constant, to_natural_value},
    sbs_writer::SbsWriter,
    warnings::Warnings,
};
use materialcraft_core::{BaseParameter, BaseParameters, ParameterInheritance};
use roxmltree::Node as XmlNode;
use std::fmt::Write as _;

pub(super) fn base_parameter(element: XmlNode) -> Option<BaseParameter> {
    let parameter = child_value(element, "name").and_then(BaseParameter::named)?;

    // Older saves mixed instance overrides with base controls. A mismatched constant cannot be a base value
    if element.parent_element().and_then(|parent| parent.parent_element()).is_some_and(|parent| parent.has_tag_name("compInstance"))
        && let Some(value) = child_element(element, "paramValue").and_then(sbs_constant)
        && materialcraft_core::ValueType::of(&to_natural_value(&value)) != Some(parameter.value_type())
    {
        return None;
    }

    Some(parameter)
}

pub(super) fn read_base_params(params: Option<XmlNode>, warnings: &mut Warnings) -> BaseParameters {
    let mut base = BaseParameters::default();
    for element in params.into_iter().flat_map(|parameters| children_named(parameters, "parameter")) {
        let Some(parameter) = base_parameter(element) else { continue };

        // SBS stores parent as 1 and input as 2, independently of our enum order
        let inheritance = match child_value(element, "relativeTo").unwrap_or("2") {
            "0" => ParameterInheritance::Absolute,
            "1" => ParameterInheritance::RelativeToParent,
            _ => ParameterInheritance::RelativeToInput,
        };
        let Some(value) = child_element(element, "paramValue") else { continue };

        if let Some(dynamic) = child_element(value, "dynamicValue") {
            match function_graph::read(dynamic) {
                Ok(function) => {
                    base.functions.insert(parameter, function);
                }
                Err(error) => warnings.add(format!("{} function: {error}", parameter.label())),
            }
        }
        if let Some(value) = sbs_constant(value).or_else(|| fallback(element))
            && let Err(error) = parameter.set_value(&mut base, &to_natural_value(&value))
        {
            warnings.add(error);
        }

        parameter.set_inheritance(&mut base, inheritance);
    }

    base
}

pub(super) fn base_params_xml(base: &BaseParameters, writer: &mut SbsWriter, include_default_format: bool) -> Result<String, String> {
    let mut output = String::new();
    let defaults = BaseParameters::default();

    for parameter in BaseParameter::ALL {
        let function = base.functions.get(&parameter);
        let value = parameter.value(base);
        let inheritance = parameter.inheritance(base);
        if function.is_none()
            && value == parameter.value(&defaults)
            && inheritance == parameter.inheritance(&defaults)
            && !(include_default_format && parameter == BaseParameter::Format)
        {
            continue;
        }

        let relative_to = match inheritance {
            ParameterInheritance::Absolute => 0,
            ParameterInheritance::RelativeToInput => 2,
            ParameterInheritance::RelativeToParent => 1,
        };
        if let Some(function) = function {
            output.push_str(&dynamic_parameter_xml(parameter.identifier(), relative_to, function, Some(&value), writer)?);
            continue;
        }

        let body = constant_xml(&value).ok_or("invalid base parameter value")?;
        let _ =
            write!(output, "<parameter><name v=\"{}\"/><relativeTo v=\"{relative_to}\"/><paramValue>{body}</paramValue></parameter>", parameter.identifier());
    }

    Ok(output)
}
