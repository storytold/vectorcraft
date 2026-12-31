use super::type_code;
pub(super) use craft_sbs::value::{SbsValue, sbs_constant, sbs_constant_element};
use materialcraft_core::Value;

pub(super) fn to_param_value(like: &Value, value: &SbsValue, options: usize) -> Option<Value> {
    let f = |i| value.float(i);

    Some(match like {
        Value::Float(_) => Value::Float(f(0)),
        Value::Float2(_) => Value::Float2([f(0), f(1)]),
        Value::Float3(_) => Value::Float3([f(0), f(1), f(2)]),
        Value::Float4(_) => Value::Float4([f(0), f(1), f(2), f(3)]),
        // These are graph components, including grayscale data and function inputs
        // Applying a display transfer here changes the arithmetic performed by nodes
        Value::Color(_) if value.component_count() >= 3 => {
            let alpha = if value.component_count() >= 4 { f(3) } else { 1.0 };

            Value::Color([f(0), f(1), f(2), alpha])
        }
        Value::Color(_) => {
            let gray = f(0);
            Value::Color([gray, gray, gray, 1.0])
        }
        Value::Int(_) => Value::Int(value.int(0)),
        Value::Int2(_) => Value::Int2([value.int(0), value.int(1)]),
        Value::Int3(_) => Value::Int3([value.int(0), value.int(1), value.int(2)]),
        Value::Int4(_) => Value::Int4([value.int(0), value.int(1), value.int(2), value.int(3)]),
        Value::Bool(_) => Value::Bool(value.truthy()),
        Value::Enum(_) => {
            let last = options.saturating_sub(1).min(i32::MAX as usize) as i32;
            Value::Enum(value.int(0).clamp(0, last) as u32)
        }
        Value::Text(_) => match value {
            SbsValue::Text(s) => Value::Text(s.clone()),
            _ => return None,
        },
        Value::Curve(_) | Value::Gradient(_) | Value::Function(_) | Value::PatternGraph(_) => return None,
    })
}

pub(super) fn to_natural_value(value: &SbsValue) -> Value {
    let f = |i| value.float(i);

    match value {
        SbsValue::Bool(b) => Value::Bool(*b),
        SbsValue::Text(s) => Value::Text(s.clone()),
        SbsValue::Ints(v) if v.len() <= 1 => Value::Int(value.int(0)),
        SbsValue::Ints(v) if v.len() == 2 => Value::Int2([value.int(0), value.int(1)]),
        SbsValue::Ints(v) if v.len() == 3 => Value::Int3([value.int(0), value.int(1), value.int(2)]),
        SbsValue::Ints(_) => Value::Int4([value.int(0), value.int(1), value.int(2), value.int(3)]),
        SbsValue::Floats(v) => match v.len() {
            0 | 1 => Value::Float(f(0)),
            2 => Value::Float2([f(0), f(1)]),
            3 => Value::Float3([f(0), f(1), f(2)]),
            _ => Value::Float4([f(0), f(1), f(2), f(3)]),
        },
    }
}

pub(super) fn exposed_default(code: i64, value: Option<&SbsValue>) -> Value {
    use type_code::{BOOL, FLOAT1, FLOAT2, FLOAT3, FLOAT4, INT1, INT2, INT3, INT4, STRING};

    let value = value.cloned().unwrap_or(SbsValue::Floats(vec![0.0]));
    let f = |i| value.float(i);
    match code {
        BOOL => Value::Bool(value.truthy()),
        INT1 => Value::Int(value.int(0)),
        INT2 => Value::Int2([value.int(0), value.int(1)]),
        INT3 => Value::Int3([value.int(0), value.int(1), value.int(2)]),
        INT4 => Value::Int4([value.int(0), value.int(1), value.int(2), value.int(3)]),
        FLOAT1 => Value::Float(f(0)),
        FLOAT2 => Value::Float2([f(0), f(1)]),
        FLOAT3 => Value::Float3([f(0), f(1), f(2)]),
        FLOAT4 => Value::Float4([f(0), f(1), f(2), f(3)]),
        STRING => match &value {
            SbsValue::Text(s) => Value::Text(s.clone()),
            _ => Value::Text(String::new()),
        },
        _ => to_natural_value(&value),
    }
}

/// Report fallbacks once per XML element, including constants inside functions and arrays.
pub(super) fn warn_invalid_values(root: roxmltree::Node, warnings: &mut super::warnings::Warnings) {
    for element in root.descendants().filter(roxmltree::Node::is_element) {
        let tag = element.tag_name().name();
        let raw = element.attribute("v").unwrap_or_default();
        if tag == "relativeTo" && element.parent_element().is_some_and(|parent| parent.has_tag_name("parameter")) && !matches!(raw, "0" | "1" | "2") {
            warnings.add(format!("Unknown relativeTo value `{raw}`."));
        } else if invalid_number(tag, raw) {
            warnings.add(format!("Invalid numeric constant `{tag}`. The fallback value is used."));
        }
    }
}

fn invalid_number(tag: &str, raw: &str) -> bool {
    let mut parts = raw.split_whitespace().take(16).peekable();
    if tag.starts_with("constantValueFloat") {
        parts.peek().is_none() || parts.any(|part| !part.parse::<f32>().is_ok_and(f32::is_finite))
    } else if tag.starts_with("constantValueInt") || tag == "constantValueBool" {
        if tag == "constantValueBool" && ["true", "false"].iter().any(|value| raw.trim().eq_ignore_ascii_case(value)) {
            return false;
        }
        parts.peek().is_none() || parts.any(|part| !part.parse::<f64>().is_ok_and(f64::is_finite))
    } else {
        false
    }
}
