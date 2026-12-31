use super::xml::{child_element, child_value, children_named, format_float, xml_escape};
use materialcraft_core::{ExposedParameter, GraphInputWidget, ParameterEditor, Value, ValueType};
use roxmltree::Node;
use std::fmt::Write;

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

pub(super) fn write(out: &mut String, input: &ExposedParameter, stored: &Value) {
    if let Some(widget) = &input.widget
        && let Some(original) = widget.parameter(&input.id, &input.default)
        && original.editor() == input.editor()
    {
        let mut widget = (**widget).clone();
        if original.min != input.min {
            widget.set_option("min", format_float(input.min));
        }
        if original.max != input.max {
            widget.set_option("max", format_float(input.max));
        }
        if original.clamp != input.clamp {
            widget.set_option("clamp", u8::from(input.clamp).to_string());
        }
        if original.step != input.step {
            widget.set_option("step", format_float(input.step()));
        }
        write_connectable(out, Some(&widget), stored, true);
        return;
    }

    let name = match input.editor() {
        ParameterEditor::Slider => "slider",
        ParameterEditor::Angle => "angle",
        ParameterEditor::Function => "functionbutton",
        ParameterEditor::Input => "inputfield",
        ParameterEditor::Color => "color",
        ParameterEditor::Dropdown => "dropdownlist",
        ParameterEditor::Toggle => "buttons",
        ParameterEditor::Text => "text",
    };
    let _ = write!(out, "<defaultWidget><name v=\"{name}\"/><options>");
    for (name, value) in [("min", format_float(input.min)), ("max", format_float(input.max)), ("clamp", u8::from(input.clamp).to_string())] {
        option(out, name, &value);
    }
    let interpretation = match input.editor() {
        ParameterEditor::Color => Some("color"),
        ParameterEditor::Angle => Some("angle"),
        ParameterEditor::Function => Some("functor"),
        _ if matches!(input.default, Value::Color(_)) => Some("color"),
        _ => None,
    };
    if let Some(interpretation) = interpretation {
        option(out, "valueInterpretation", interpretation);
    }
    if let Some(step) = input.step {
        option(out, "step", &format_float(step));
    }
    if !input.options.is_empty() {
        let default = stored.as_i32().unwrap_or(0);
        let mut values = input.option_values.iter().position(|value| *value == default).map_or_else(|| default.to_string(), |index| index.to_string());
        for (index, label) in input.options.iter().enumerate() {
            let value = input.option_values.get(index).copied().map_or(index as i64, i64::from);
            let _ = write!(values, ";{value};{label}");
        }
        option(out, "parameters", &values);
    }
    out.push_str("</options></defaultWidget>");
}

fn option(out: &mut String, name: &str, value: &str) {
    let _ = write!(out, "<option><name v=\"{}\"/><value v=\"{}\"/></option>", xml_escape(name), xml_escape(value));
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

pub(super) fn write_connectable(out: &mut String, widget: Option<&GraphInputWidget>, value: &Value, value_input: bool) {
    let kind = ValueType::of(value);
    let fallback;
    let widget = if let Some(widget) = widget.filter(|widget| Some(widget.value_type) == kind) {
        Some(widget)
    } else if value_input
        && widget.is_none()
        && let Some(kind) = kind
    {
        let mut generated = GraphInputWidget::for_type(kind);
        generated.select(generated.name.clone());
        fallback = generated;
        Some(&fallback)
    } else {
        None
    };
    let Some(widget) = widget else {
        out.push_str("<defaultWidget><name v=\"\"/><options/></defaultWidget>");
        return;
    };

    let _ = write!(out, "<defaultWidget><name v=\"{}\"/><options>", xml_escape(&widget.name));
    let default_text = || match value {
        Value::Float(x) => format_float(*x),
        Value::Float2(v) => v.map(format_float).join(";"),
        Value::Float3(v) => v.map(format_float).join(";"),
        Value::Float4(v) | Value::Color(v) => v.map(format_float).join(";"),
        Value::Int2(v) => v.map(|x| x.to_string()).join(";"),
        Value::Int3(v) => v.map(|x| x.to_string()).join(";"),
        Value::Int4(v) => v.map(|x| x.to_string()).join(";"),
        Value::Text(s) => s.clone(),
        _ => value.as_i32().unwrap_or_default().to_string(),
    };
    for (name, text) in &widget.options {
        if name == "parameters"
            && matches!(widget.name.as_str(), "dropdownlist" | "enumbuttons")
            && let Some(current) = value.as_i32()
            && let Some((_, rows)) = text.split_once(';')
            && let Some(index) = rows.split(';').step_by(2).position(|v| v.parse::<i32>().ok() == Some(current))
        {
            option(out, name, &format!("{index};{rows}"));
        } else if name == "default" && value_input {
            option(out, name, &default_text());
        } else {
            option(out, name, text);
        }
    }
    out.push_str("</options></defaultWidget>");
}
