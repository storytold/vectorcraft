use materialcraft_core::{BaseParameter, Value, ValueType};
use materialcraft_nodes::function::{EvaluationContext, EvaluationState, FunctionScope, GpuFunction, Program, gpu_parameter};
use materialcraft_nodes::{NodeDefinition, clamp_params};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(crate) enum ParameterMode {
    Opaque,
    RandomSeed,
    Broadcast,
    UniformColor,
    GrayPatternOpacity,
    Levels { normalized: bool },
}

impl ParameterMode {
    pub(crate) fn for_base(parameter: BaseParameter) -> Self {
        if parameter == BaseParameter::RandomSeed { Self::RandomSeed } else { Self::Opaque }
    }
}

fn node_frame(variables: &BTreeMap<String, Value>, size: [u32; 2]) -> EvaluationContext<'_> {
    EvaluationContext {
        image_formats: &[],
        scope: FunctionScope::Node,
        position: [0.5; 2],
        size: size.map(|side| side as f32),
        images: &[],
        tile: true,
        variables,
    }
}

pub(crate) fn material_scalar(
    program: &Program,
    variables: &BTreeMap<String, Value>,
    base: crate::ResolvedBaseParameters,
    definition: &NodeDefinition,
    parameters: &BTreeMap<String, Value>,
    parameter: &str,
) -> Option<GpuFunction> {
    let levels = definition.id == "levels" && matches!(parameter, "out_low" | "out_high");
    if levels && parameters.get("clamp_intermediate") != Some(&Value::Bool(true)) {
        return None;
    }

    let frame = node_frame(variables, base.size);
    let shader = gpu_parameter(program, &frame)?;
    let expected = ValueType::of(parameters.get(parameter)?)?;
    let uniform = (definition.id, parameter) == ("uniform", "color");
    let widened = uniform || levels && expected == ValueType::Float4;
    if !(shader.kind == expected || widened && matches!(shader.kind, ValueType::Float | ValueType::Float3)) || !shader.bindings.is_empty() {
        return None;
    }

    // Combined weights take precedence over individual channel values
    if definition.id == "grayscale_conversion" && parameters.contains_key("weights") && matches!(parameter, "red" | "green" | "blue" | "alpha") {
        return None;
    }

    // These controls consume the raw function result without a shader clamp
    if matches!(definition.id, "warp" | "hsl" | "sharpen" | "normal" | "gradient_dynamic" | "grayscale_conversion")
        || (definition.id, parameter) == ("directional_warp", "angle")
        || definition.id == "blend" && parameters.get("mode")?.as_i32()? > 8
    {
        // The combined weights vector shares the hard limits of each channel
        let control = if parameter == "weights" { "red" } else { parameter };
        let (lo, hi) = definition.params.iter().find(|setting| setting.id == control)?.hard_limits();
        if !shader.magnitude.is_finite() || -shader.magnitude < lo || shader.magnitude > hi {
            return None;
        }
    }

    Some(shader)
}

pub(crate) fn restore_scalar(
    definition: &NodeDefinition,
    parameter: &str,
    program: &Program,
    variables: &BTreeMap<String, Value>,
    size: [u32; 2],
    parameters: &mut BTreeMap<String, Value>,
) -> Result<(), String> {
    let frame = node_frame(variables, size);
    let mut state = EvaluationState::default();
    let value = if definition.id == "levels" && matches!(parameter, "out_low" | "out_high") {
        // Normalize before averaging grayscale endpoints, retaining scalar luminance
        let value = program.evaluate_normalized_color(&frame, &mut state)?;
        match value {
            Value::Float4([level, _, _, _]) if program.output_type() == ValueType::Float as u32 => Value::Float(level),
            value => value,
        }
    } else {
        program.evaluate(&frame, &mut state)?
    };
    let value = match value {
        Value::Float4(rgba) if definition.id == "uniform" && program.uses_fixed_uniform_color(variables) => Value::Color(rgba),
        value => value,
    };
    parameters.insert(parameter.into(), value);
    clamp_params(definition, parameters);
    Ok(())
}

pub(crate) fn evaluate(
    program: &Program,
    expected: ValueType,
    variables: &mut BTreeMap<String, Value>,
    size: [u32; 2],
    mode: ParameterMode,
    fallback: Option<&Value>,
    assigned_integers: Option<&mut Vec<String>>,
) -> Result<(Value, bool), String> {
    let widened = expected == ValueType::Float4 && [ValueType::Float as u32, ValueType::Float3 as u32].contains(&program.output_type());
    if program.output_type() != expected as u32 && !widened {
        return Err(format!("output must be {}", expected.label()));
    }
    // A direct link with a missing user input leaves the property's stored setting in effect.
    if let Some(value) = fallback
        && program.input_identifier().is_some_and(|name| !name.starts_with('$') && !variables.contains_key(name))
    {
        return Ok((value.clone(), matches!(mode, ParameterMode::UniformColor)));
    }

    let context = EvaluationContext {
        scope: if matches!(mode, ParameterMode::RandomSeed) { FunctionScope::RandomSeed } else { FunctionScope::Node },
        ..node_frame(variables, size)
    };
    let mut state = EvaluationState::default();
    let value = match mode {
        ParameterMode::Levels { normalized: true } => program.evaluate_normalized_color(&context, &mut state)?,
        ParameterMode::GrayPatternOpacity => Value::Float(program.evaluate_pattern_opacity(&context, &mut state)?),
        _ => program.evaluate(&context, &mut state)?,
    };
    // A scalar level is already luminance. Its RGB expansion would introduce a second rounding.
    let scalar_level = matches!(mode, ParameterMode::Levels { .. }) && program.output_type() == ValueType::Float as u32;
    let value = match value {
        value if matches!(mode, ParameterMode::UniformColor) => value,
        Value::Float(level) | Value::Float4([level, _, _, _]) if scalar_level => Value::Float(level),
        Value::Float(level) if widened && matches!(mode, ParameterMode::Broadcast) => Value::Float4([level; 4]),
        Value::Float(level) if widened => Value::Float4([level, level, level, 1.0]),
        Value::Float3([red, green, blue]) if widened => Value::Float4([red, green, blue, 1.0]),
        value => value,
    };

    let fixed = match mode {
        ParameterMode::UniformColor => program.uses_fixed_uniform_color(variables),
        _ => program.output_is_literal(),
    };
    if let Some(names) = assigned_integers {
        for (name, value) in state.assignments() {
            if matches!(value, Value::Int(_)) && !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    variables.extend(state.assignments().clone());
    Ok((value, fixed))
}
