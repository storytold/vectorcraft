//! The values the Control bar's shape fields show: a shape tool's options with the selected shape's own values over
//! them, or with the Selection tool the values the selected live shapes share.

use std::sync::Arc;

use craft_geom::shapes::EllipseMode;
use serde_json::{Map, Value, json};
use vectorcraft_tools::addons::box3d::CustomShape;

use crate::VectorcraftApp;

/// The selected live shapes, which are all of one kind.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SelectedShapes {
    /// `rectangle`, `ellipse`, `polygon`, `star`, `spiral` or `box3d`.
    pub(super) kind: &'static str,
    /// Their values by tool option key, null where the shapes differ.
    pub(super) values: Map<String, Value>,
}

/// What a memo of [`selected_shapes`] is for (the document's uid and revision), and its answer.
pub(crate) type SelectedShapesCache = ((u64, u64), Option<Arc<SelectedShapes>>);

/// The kind of `shape`, named as the tool that draws it.
fn kind_of(shape: &CustomShape) -> &'static str {
    match shape {
        CustomShape::Rectangle { .. } => "rectangle",
        CustomShape::Ellipse { .. } => "ellipse",
        CustomShape::Polygon { spoke_ratio: Some(_), .. } => "star",
        CustomShape::Polygon { .. } => "polygon",
        CustomShape::Spiral { .. } => "spiral",
        CustomShape::Box3d { .. } => "box3d",
    }
}

/// The kind whose fields the shape tool or kind `shape` shows: a star's are a polygon's.
fn family(shape: &str) -> &str {
    match shape {
        "roundedRectangle" => "rectangle",
        "star" => "polygon",
        other => other,
    }
}

fn mode_str(mode: EllipseMode) -> &'static str {
    match mode {
        EllipseMode::Slice => "pie",
        EllipseMode::Chord => "chord",
        EllipseMode::Arc => "arc",
        EllipseMode::Whole => "whole",
    }
}

/// The values of `shape` by the key of the tool option each stands for. A rectangle's radii are document lengths,
/// whatever way it stores them, and a polygon that is no star has no ratio.
fn values_of(shape: &CustomShape) -> Map<String, Value> {
    let arc = |(start, end): (f64, f64), mode: EllipseMode| json!({ "arcStart": start, "arcEnd": end, "arcMode": mode_str(mode) });
    let mut values = match shape {
        CustomShape::Rectangle { pie, arc_mode, .. } => {
            let mut values = arc(*pie, *arc_mode);
            if let Some(lengths) = shape.corner_lengths() {
                values["cornerRadii"] = json!(lengths);
            }
            values
        }
        CustomShape::Ellipse { pie, arc_mode, .. } => arc(*pie, *arc_mode),
        CustomShape::Polygon { sides, spoke_ratio, rounded, randomized, pie, arc_mode, .. } => {
            let mut values = arc(*pie, *arc_mode);
            values["sides"] = json!(sides);
            values["points"] = json!(sides);
            values["polyIsStar"] = json!(spoke_ratio.is_some());
            if let Some(ratio) = spoke_ratio {
                values["starRatio"] = json!(ratio);
            }
            values["rounded"] = json!(rounded);
            values["randomized"] = json!(randomized);
            values
        }
        CustomShape::Spiral { turns, divergence, inner_radius, .. } => {
            json!({ "turns": turns, "divergence": divergence, "innerRadius": inner_radius })
        }
        CustomShape::Box3d { angle_x, angle_y, angle_z, parallel_x, parallel_y, parallel_z, .. } => json!({
            "angleX": angle_x,
            "angleY": angle_y,
            "angleZ": angle_z,
            "parallelX": parallel_x,
            "parallelY": parallel_y,
            "parallelZ": parallel_z,
        }),
    };
    values.as_object_mut().map(std::mem::take).unwrap_or_default()
}

/// Leaves in `shared` what `other` has too and null for the rest, each corner of an array by itself. Numbers a
/// rounding apart are the same.
fn keep_shared(shared: &mut Value, other: &Value) {
    let same = match (&mut *shared, other) {
        (Value::Array(ours), Value::Array(theirs)) if ours.len() == theirs.len() => {
            for (ours, theirs) in ours.iter_mut().zip(theirs) {
                keep_shared(ours, theirs);
            }
            true
        }
        (Value::Number(ours), Value::Number(theirs)) => {
            let (a, b) = (ours.as_f64().unwrap_or(f64::NAN), theirs.as_f64().unwrap_or(f64::NAN));
            (a - b).abs() <= 1e-9 * a.abs().max(1.0)
        }
        (ours, theirs) => *ours == *theirs,
    };
    if !same {
        *shared = Value::Null;
    }
}

/// The selected objects as live shapes of one kind with the values they share, `None` when nothing is selected or an
/// object is something else. Read once per (document uid, revision): the bar asks every frame, and Select All can
/// select hundreds of thousands of shapes.
pub(crate) fn selected_shapes(app: &mut VectorcraftApp) -> Option<Arc<SelectedShapes>> {
    let st = app.session.active()?;
    let key = (st.uid, st.revision);
    if let Some((kept, shapes)) = &app.canvas.selected_shapes
        && *kept == key
    {
        return shapes.clone();
    }
    let mut shapes = st.selection.objects.iter().map(|&id| st.doc.node(id).and_then(CustomShape::read_live));
    let selected = shapes.next().flatten().and_then(|first| {
        let kind = kind_of(&first);
        let mut values = values_of(&first);
        for shape in shapes {
            let shape = shape.filter(|shape| kind_of(shape) == kind)?;
            let theirs = values_of(&shape);
            for (key, value) in &mut values {
                keep_shared(value, theirs.get(key).unwrap_or(&Value::Null));
            }
        }
        Some(Arc::new(SelectedShapes { kind, values }))
    });
    app.canvas.selected_shapes = Some((key, selected.clone()));
    selected
}

/// The values the fields of a shape tool drawing `shape` show: its options `opts`, and over them the values of the
/// selected shape `selected` when it is of the kind the tool draws.
pub(super) fn tool_values(shape: &str, opts: &Value, selected: Option<&CustomShape>) -> Value {
    let mut values = json!({
        "cornerRadius": 12.0, "cornerSymmetry": true,
        "arcStart": 0.0, "arcEnd": 0.0, "arcMode": "whole",
        "sides": 6, "points": 5, "polyIsStar": false, "starRatio": 0.5, "rounded": 0.0, "randomized": 0.0,
        "turns": 3.0, "divergence": 1.0, "innerRadius": 0.0,
        "angleX": 30.0, "angleY": 30.0, "angleZ": 0.0, "parallelX": false, "parallelY": true, "parallelZ": false,
    });
    for (key, value) in opts.as_object().into_iter().flatten().filter(|(_, value)| !value.is_null()) {
        values[key] = value.clone();
    }
    if values["cornerRadii"].as_array().is_none_or(|radii| radii.len() != 4) {
        values["cornerRadii"] = json!([values["cornerRadius"], values["cornerRadius"], values["cornerRadius"], values["cornerRadius"]]);
    }
    if shape == "star" {
        values["polyIsStar"] = json!(true);
    }
    if let Some(selected) = selected.filter(|selected| family(kind_of(selected)) == family(shape)) {
        for (key, value) in values_of(selected) {
            values[key] = value;
        }
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shapes share a value that a rounding separates and leave a value that differs blank, one corner at a time.
    #[test]
    fn a_value_that_differs_is_left_out_alone() {
        let mut radii = json!([4.0, 0.1 + 0.2, 6.0, 7.0]);
        keep_shared(&mut radii, &json!([4.0, 0.3, 8.0, 7.0]));
        assert_eq!(radii, json!([4.0, 0.1 + 0.2, null, 7.0]));
        let mut mode = json!("pie");
        keep_shared(&mut mode, &json!("chord"));
        assert_eq!(mode, Value::Null);
        keep_shared(&mut mode, &json!("pie"));
        assert_eq!(mode, Value::Null, "a value that differed once stays blank");
    }

    /// A selected shape of another kind leaves the tool's own options in the fields.
    #[test]
    fn a_tools_fields_take_the_values_of_a_shape_of_its_kind() {
        let spiral = CustomShape::Spiral {
            center: craft_geom::Point::ZERO,
            radius: 10.0,
            turns: 7.0,
            divergence: 2.0,
            inner_radius: 0.5,
            clockwise: true,
            xf: craft_geom::Affine::IDENTITY,
        };
        let opts = json!({ "turns": 4.0 });
        assert_eq!(tool_values("spiral", &opts, Some(&spiral))["turns"], json!(7.0));
        assert_eq!(tool_values("star", &opts, Some(&spiral))["turns"], json!(4.0));
    }
}
