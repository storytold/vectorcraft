use materialcraft_core::{Curve, CurvePoint, Gradient, GradientKey, Node, Value};
use roxmltree::Node as XmlNode;
use std::collections::BTreeMap;

use super::sbs_value::{sbs_constant, to_natural_value};
use super::xml::{child_element, child_value, children_named};

const CURVE_ARRAYS: [(&str, &str); 5] = [
    ("curve", "curveluminance"),
    ("curve_red", "curvered"),
    ("curve_green", "curvegreen"),
    ("curve_blue", "curveblue"),
    ("curve_alpha", "curvealpha"),
];

const MAX_ARRAY_CELLS: usize = 4096;

type Cell<'a> = BTreeMap<&'a str, Value>;

fn curve_point(cell: &Cell) -> CurvePoint {
    let vector = |name| cell.get(name).and_then(Value::as_vec4).map(|value| [value[0], value[1]]);
    let flag = |name| cell.get(name).and_then(Value::as_bool).unwrap_or(false);
    let [x, y] = vector("position").unwrap_or([0.0; 2]);
    CurvePoint {
        x,
        y,
        left: vector("left").filter(|_| !flag("mcAutoLeft")),
        right: vector("right").filter(|_| !flag("mcAutoRight")),
        left_broken: flag("isLeftBroken"),
        right_broken: flag("isRightBroken"),
        locked: flag("isLocked"),
    }
}

fn gradient_key(cell: &Cell) -> GradientKey {
    let pos = cell.get("position").and_then(Value::as_f32).unwrap_or(0.0);
    let color = match cell.get("value") {
        Some(Value::Float(gray)) => [*gray, *gray, *gray, 1.0],
        Some(value) => value.as_vec4().unwrap_or([0.0; 4]),
        None => [0.0; 4],
    };

    // Map the signed SBS bias to the centered document control
    let bias = cell.get("midpoint").and_then(Value::as_f32).unwrap_or(0.0);
    GradientKey { pos, color, midpoint: 0.5 + 0.5 * bias.clamp(-1.0, 1.0) }
}

pub(super) fn read(node: &mut Node, implementation: XmlNode<'_, '_>, warnings: &mut super::warnings::Warnings) {
    for array in child_element(implementation, "paramsArrays").into_iter().flat_map(|arrays| children_named(arrays, "paramsArray")) {
        let array_name = child_value(array, "name");
        let key = CURVE_ARRAYS.iter().find(|(_, name)| Some(*name) == array_name).map(|(key, _)| *key);
        if key.is_none() && !matches!(array_name, Some("gradientrgba" | "gradientluminance")) {
            continue;
        }

        let mut rows = child_element(array, "paramsArrayCells").into_iter().flat_map(|cells| children_named(cells, "paramsArrayCell")).map(|cell| {
            child_element(cell, "parameters")
                .into_iter()
                .flat_map(|parameters| children_named(parameters, "parameter"))
                .filter_map(|parameter| {
                    Some((child_value(parameter, "name")?, to_natural_value(&sbs_constant(child_element(parameter, "paramValue")?)?)))
                })
                .collect::<Cell>()
        });
        let cells: Vec<_> = rows.by_ref().take(MAX_ARRAY_CELLS).collect();
        if rows.next().is_some() {
            warnings.add(format!("Only the first {MAX_ARRAY_CELLS} entries of a curve or gradient were loaded"));
        }

        if let Some(key) = key {
            let mut curve = Curve { points: cells.iter().map(curve_point).collect() };
            curve.sort();
            node.params.insert(key.into(), Value::Curve(curve));
        } else {
            let mut gradient = Gradient { keys: cells.iter().map(gradient_key).collect() };
            gradient.sort();
            node.params.insert("gradient".into(), Value::Gradient(gradient));
        }
    }
}
