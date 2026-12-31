use super::xml::{child_element, child_value, children_named};
use materialcraft_core::{ExposedParameter, GraphInputWidget, Value, ValueType};
use roxmltree::Node;

pub(super) fn read(element: Node<'_, '_>, input: &mut ExposedParameter) {
    input.description = child_element(element, "attributes").and_then(|attributes| child_value(attributes, "description")).unwrap_or("").into();
    let Some(widget) = ValueType::of(&input.default).and_then(|kind| read_widget(element, kind)) else { return };
    if widget.interprets_color() && matches!(input.default, Value::Float4(_)) {
        // Color defaults use the same displayed-to-linear conversion as node colors
        if let Some(value) = child_element(element, "materialcraftDefault")
            .or_else(|| child_element(element, "defaultValue"))
            .and_then(super::sbs_value::sbs_constant)
            .and_then(|value| super::sbs_value::to_param_value(&Value::Color([0.0; 4]), &value, 0))
        {
            input.default = value;
        }
    }
    widget.configure(input);
    if !matches!(widget.name.as_str(), "slider" | "inputfield" | "text" | "buttons" | "color" | "dropdownlist")
        || widget.options.iter().any(|(key, _)| !matches!(key.as_str(), "min" | "max" | "step" | "clamp" | "valueInterpretation" | "parameters"))
    {
        input.widget = Some(Box::new(widget.clone()));
    }

    // Connectable inputs retain integer wires even for zero-based lists
    if widget.name == "dropdownlist"
        && !input.options.is_empty()
        && input.option_values.iter().copied().eq(0..input.options.len() as i32)
        && let Some(value) = input.default.as_i32().filter(|value| *value >= 0)
    {
        input.default = Value::Enum(value as u32);
        input.option_values.clear();
        input.editor = None;
    }
}

pub(super) fn read_connectable(input: Node, value_type: ValueType) -> Option<GraphInputWidget> {
    read_widget(input, value_type).filter(|widget| !widget.name.is_empty() || !widget.options.is_empty())
}

fn read_widget(input: Node, value_type: ValueType) -> Option<GraphInputWidget> {
    let widget = child_element(input, "defaultWidget")?;
    let name = child_value(widget, "name").unwrap_or_default().to_owned();
    let options = child_element(widget, "options")
        .into_iter()
        .flat_map(|options| children_named(options, "option"))
        .filter_map(|entry| Some((child_value(entry, "name")?.to_owned(), child_value(entry, "value")?.to_owned())))
        .collect();
    let mut widget = GraphInputWidget { value_type, name, options };
    widget.normalize_range();
    Some(widget)
}
