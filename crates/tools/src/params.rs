//! Command params written by tools and panels: the inverse of the engine's paint parsers, so a
//! paint read from the document and sent back through a command arrives unchanged.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Freeform, FreeformPoint, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::Document;

/// A color as a `color` param in its own model: `[r,g,b]`, `{c,m,y,k}`, `{gray}` or `{l,a,b}`.
/// CMYK colors with any component above one and Gray values above one use percentages, matching
/// the command reader. Scale in f64 so the largest finite stored component stays finite here.
pub fn color_json(c: &Color) -> Value {
    match *c {
        Color::Rgb { r, g, b } => json!([r, g, b]),
        Color::Cmyk { c, m, y, k } => {
            let scale = if [c, m, y, k].iter().any(|v| *v > 1.0) { 100.0 } else { 1.0 };
            json!({"c": f64::from(c) * scale, "m": f64::from(m) * scale, "y": f64::from(y) * scale, "k": f64::from(k) * scale})
        }
        Color::Gray { k } => json!({"gray": f64::from(k) * if k > 1.0 { 100.0 } else { 1.0 }}),
        Color::Lab { l, a, b } => json!({"l": l, "a": a, "b": b}),
    }
}

/// Add solid `paint` to the `params` of a command that colors gradient mesh points: the `swatch`
/// of `doc` it is linked to and its `tint` %, or its `color` as it is when it has no link or shows
/// a materially different color than the swatch. Component rounding is accepted in the same
/// color model. Adds nothing for any other paint.
pub fn add_point_paint(params: &mut Value, doc: &Document, paint: &Paint) {
    let Paint::Solid { color, swatch, tint } = paint else { return };
    // Interpolation can round a component differently from recomputing its tint.
    // Compare in the stored model so a conversion cannot hide a different ink mix.
    let close = |a: f32, b: f32| a.is_finite() && b.is_finite() && (a - b).abs() <= 4.0 * f32::EPSILON * a.abs().max(b.abs()).max(1.0);
    let same_color = |other: Color| match (*color, other) {
        (Color::Rgb { r, g, b }, Color::Rgb { r: x, g: y, b: z }) => close(r, x) && close(g, y) && close(b, z),
        (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: a, m: b, y: d, k: e }) => close(c, a) && close(m, b) && close(y, d) && close(k, e),
        (Color::Gray { k }, Color::Gray { k: x }) => close(k, x),
        (Color::Lab { l, a, b }, Color::Lab { l: x, a: y, b: z }) => close(l, x) && close(a, y) && close(b, z),
        _ => false,
    };
    match swatch.as_deref().filter(|name| {
        matches!(doc.tint_paint(name, *tint), Some(Paint::Solid { color, swatch: Some(link), tint: t })
            if link == *name && t == *tint && same_color(color))
    }) {
        Some(name) => {
            params["swatch"] = json!(name);
            params["tint"] = json!(f64::from(*tint) * 100.0);
        }
        None => {
            params["color"] = color_json(color);
            params["keepModel"] = json!(true);
        }
    }
}

/// Gradient stops as the `stops` param of `paint.editGradient` / a `gradient` paint (a linked
/// stop also carries its `swatch` and `tint` %).
pub fn stops_json(stops: &[GradientStop]) -> Value {
    Value::Array(
        stops
            .iter()
            .map(|s| {
                let mut v = json!({"offset": s.offset, "color": color_json(&s.color), "opacity": s.opacity, "midpoint": s.midpoint});
                if let Some(n) = &s.swatch {
                    v["swatch"] = json!(n);
                    v["tint"] = json!(s.tint * 100.0);
                    if let Some(p) = s.plates {
                        v["plates"] = json!(p);
                    }
                }
                v
            })
            .collect(),
    )
}

/// A freeform point as its `paint.freeform.addPoint` / `freeform` param fields.
pub fn freeform_point_json(p: &FreeformPoint) -> Value {
    json!({"at": [p.at.x, p.at.y], "color": color_json(&p.color), "opacity": p.opacity, "spread": p.spread})
}

/// A freeform gradient as the `freeform` param of a `gradient` paint: points, lines and Draw mode.
pub fn freeform_json(f: &Freeform) -> Value {
    json!({
        "points": f.points.iter().map(freeform_point_json).collect::<Vec<_>>(),
        "lines": f.lines,
        "mode": f.mode.label().to_lowercase(),
    })
}

/// A gradient paint as the `gradient` param of `paint.setFill` / `swatch.new`: kind, stops (with
/// opacity and midpoint), angle, the linked swatch and, once placed, the vector, aspect (%) and
/// focal point, and the freeform points. One that is not placed has the aspect and the focal point it
/// keeps on each object ([`GradientPaint::shape`]), the latter as `focalOffset`: fractions of the
/// radius along the vector and of the radius across it.
pub fn gradient_params(g: &GradientPaint) -> Value {
    let mut v = json!({
        "kind": g.gradient.kind.label().to_lowercase(),
        "angle": g.angle,
        "stops": stops_json(&g.gradient.stops),
    });
    if let Some(geom) = g.geom.map(|geom| geom.drawn_as(g.gradient.kind)) {
        v["start"] = json!([geom.start.x, geom.start.y]);
        v["end"] = json!([geom.end.x, geom.end.y]);
        v["aspect"] = json!(geom.aspect * 100.0);
        if let Some(f) = geom.focal {
            v["focal"] = json!([f.x, f.y]);
        }
    } else if let Some(shape) = g.own_shape() {
        v["aspect"] = json!(shape.aspect * 100.0);
        if g.gradient.kind == GradientKind::Radial
            && let (Some(f), Some(frame)) = (shape.focal, shape.unit_frame())
        {
            let at = frame.inverse() * f;
            v["focalOffset"] = json!([at.x, at.y]);
        }
    }
    if let Some(s) = &g.swatch {
        v["swatch"] = json!(s);
    }
    if let Some(f) = &g.freeform {
        v["freeform"] = freeform_json(f);
    }
    if let Some(contour) = g.contour()
        && let Some(fields) = v.as_object_mut()
    {
        for key in ["angle", "start", "end", "aspect", "focal"] {
            fields.remove(key);
        }
        fields.insert("contour".into(), json!(contour));
    }
    if g.gradient.dither {
        v["dither"] = json!(true);
    }
    if !g.gradient.method.is_classic() {
        v["method"] = json!(g.gradient.method.id());
    }
    if !g.gradient.midpoints.is_straight() {
        v["midpoints"] = json!(g.gradient.midpoints.id());
    }
    // Freeform and contour gradients don't use the ramp's vector spread.
    if !g.gradient.spread.is_pad() && !matches!(g.gradient.kind, vectorcraft_color::GradientKind::Freeform | vectorcraft_color::GradientKind::Contour)
    {
        v["spread"] = json!(g.gradient.spread.label().to_lowercase());
    }
    // A gradient that pads keeps its count for later.
    if g.gradient.repeat_count() != 1 {
        v["repeats"] = json!(g.gradient.repeat_count());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::Point;
    use vectorcraft_color::{Gradient, GradientGeom};

    /// Reusing interpolated paint retains local links despite component rounding.
    #[test]
    fn point_paint_keeps_rounding_sized_differences_only() {
        use vectorcraft_color::Swatch;
        for base in [Color::cmyk(0.3, 0.5, 1.0, 0.0), Color::rgb(0.3, 0.5, 1.0), Color::gray(0.3), Color::lab(60.0, -20.0, 40.0)] {
            let mut doc = Document::new(100.0, 100.0);
            doc.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(base), global: true, spot: false });
            let mut mesh = vectorcraft_doc::GradientMesh::for_path_painted(
                &craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)),
                1,
                1,
                &doc.tint_paint("Ink", 0.37).unwrap(),
                vectorcraft_doc::live::MeshAppearance::Flat,
                0.0,
            )
            .unwrap();
            for i in [1, 3] {
                mesh.points[i].set_paint(&doc.tint_paint("Ink", 0.8).unwrap());
            }
            let sampled = mesh.paint_at(0, 0, 0.5, 0.5).0;
            let Paint::Solid { tint, .. } = sampled else { panic!("a solid mesh paint") };
            let mut params = json!({});
            add_point_paint(&mut params, &doc, &sampled);
            assert_eq!(params["swatch"], "Ink", "{sampled:?}");
            assert!(params.get("color").is_none());
            for color in [Color::BLACK, base.tinted(0.1), Color::rgb(f32::NAN, 0.0, 0.0), Color::cmyk(f32::INFINITY, 0.0, 0.0, 0.0)] {
                let mut params = json!({});
                add_point_paint(&mut params, &doc, &Paint::Solid { color, swatch: Some("Ink".into()), tint });
                assert!(params.get("swatch").is_none(), "a different color cannot attach to a local swatch");
                assert!(params.get("color").is_some());
            }
            doc.swatches.clear();
            let mut params = json!({});
            add_point_paint(&mut params, &doc, &sampled);
            assert!(params.get("swatch").is_none(), "a missing swatch cannot become a link");
        }
    }

    #[test]
    fn gradient_params_carry_placement_only_when_placed() {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Radial, ..Default::default() });
        let v = gradient_params(&g);
        assert_eq!(v["kind"], "radial");
        assert!(v.get("start").is_none() && v.get("aspect").is_none());
        assert_eq!(v["stops"][0]["midpoint"], json!(0.5));
        g.shape = Some(GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect: 0.25, focal: None });
        let v = gradient_params(&g);
        assert_eq!((v.get("start"), v["aspect"].clone()), (None, json!(25.0)), "an aspect for each object it fits");
        assert_eq!(v.get("focalOffset"), None, "a centered focal point");
        // A file can give a radial gradient a negative aspect, which the commands refuse.
        let focal = Some(Point::new(0.5, 0.125));
        let shape = GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect: -0.25, focal };
        g.shape = Some(shape);
        let v = gradient_params(&g);
        assert_eq!((v["aspect"].clone(), v["focalOffset"].clone()), (json!(25.0), json!([0.5, 0.5])));
        g.geom = Some(shape);
        let v = gradient_params(&g);
        assert_eq!((v["aspect"].clone(), v["focal"].clone(), v.get("focalOffset")), (json!(25.0), json!([0.5, 0.125]), None));
        g.geom = Some(GradientGeom { start: Point::new(1.0, 2.0), end: Point::new(3.0, 4.0), aspect: 0.5, focal: None });
        g.swatch = Some("Sky".into());
        let v = gradient_params(&g);
        assert_eq!((v["start"].clone(), v["end"].clone(), v["aspect"].clone()), (json!([1.0, 2.0]), json!([3.0, 4.0]), json!(50.0)));
        assert_eq!(v["swatch"], "Sky");
        assert!(v["stops"][0].get("swatch").is_none(), "unlinked stops carry no link");
        g.gradient.stops[1].swatch = Some("Ink".into());
        g.gradient.stops[1].tint = 0.25;
        let v = gradient_params(&g);
        assert_eq!((v["stops"][1]["swatch"].clone(), v["stops"][1]["tint"].clone()), (json!("Ink"), json!(25.0)));
        assert_eq!(color_json(&Color::gray(0.25)), json!({"gray": 0.25}));
    }
}
