//! Command params written by tools and panels: the inverse of the engine's paint parsers, so a
//! paint read from the document and sent back through a command arrives unchanged.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Freeform, FreeformPoint, GradientPaint, GradientStop};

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
/// focal point, and the freeform points.
pub fn gradient_params(g: &GradientPaint) -> Value {
    let mut v = json!({
        "kind": g.gradient.kind.label().to_lowercase(),
        "angle": g.angle,
        "stops": stops_json(&g.gradient.stops),
    });
    if let Some(geom) = g.geom {
        v["start"] = json!([geom.start.x, geom.start.y]);
        v["end"] = json!([geom.end.x, geom.end.y]);
        v["aspect"] = json!(geom.aspect * 100.0);
        if let Some(f) = geom.focal {
            v["focal"] = json!([f.x, f.y]);
        }
    }
    if let Some(s) = &g.swatch {
        v["swatch"] = json!(s);
    }
    if let Some(f) = &g.freeform {
        v["freeform"] = freeform_json(f);
    }
    if g.gradient.dither {
        v["dither"] = json!(true);
    }
    if !g.gradient.method.is_classic() {
        v["method"] = json!(g.gradient.method.id());
    }
    // A freeform gradient has no ends to spread past (`paint.setFill` refuses a spread for one).
    if !g.gradient.spread.is_pad() && g.gradient.kind != vectorcraft_color::GradientKind::Freeform {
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
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind};

    #[test]
    fn gradient_params_carry_placement_only_when_placed() {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Radial, ..Default::default() });
        let v = gradient_params(&g);
        assert_eq!(v["kind"], "radial");
        assert!(v.get("start").is_none() && v.get("aspect").is_none());
        assert_eq!(v["stops"][0]["midpoint"], json!(0.5));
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
