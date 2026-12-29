//! The color values of a legend's chips.

#[cfg(test)]
mod tests;

use vectorcraft_color::Color;
use vectorcraft_color::cms::{self, Model};

/// The label lines of colour `c`: the values `values` names, else those of its own model.
pub fn value_lines(c: Color, values: &[String], spot: bool) -> Vec<String> {
    let own = match c.model() {
        Model::Rgb => "rgb",
        Model::Cmyk => "cmyk",
        Model::Gray => "gray",
        Model::Lab => "lab",
    };
    let picked: Vec<&str> = if values.is_empty() { vec![own] } else { values.iter().map(String::as_str).collect() };
    let pct = |v: f32| (v * 100.0).round() as i32;
    let mut lines: Vec<String> = picked
        .into_iter()
        .map(|v| match v {
            "hex" => c.to_hex().to_uppercase(),
            "rgb" => {
                // The numbers of the working RGB space, as in the Color panel, rounded.
                let cms = cms::active();
                let rgb = cms.convert(&c, Model::Rgb, cms.settings().intent).to_rgb_uncalibrated();
                let [r, g, b] = rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
                format!("R={r} G={g} B={b}")
            }
            "cmyk" => {
                let [cy, m, y, k] = c.inks().map(|v| pct(v.clamp(0.0, 1.0)));
                format!("C={cy} M={m} Y={y} K={k}")
            }
            "lab" => {
                let l = c.to_lab();
                format!("L={} a={} b={}", l.l.round() as i32, l.a.round() as i32, l.b.round() as i32)
            }
            _ => {
                // As Edit Colors › Convert to Grayscale and the Color panel convert it.
                let k = match c.in_model(Model::Gray) {
                    Color::Gray { k } => k,
                    _ => 1.0 - c.to_lab().l / 100.0,
                };
                format!("K={}%", pct(k.clamp(0.0, 1.0)))
            }
        })
        .collect();
    if spot {
        lines.insert(0, "Spot".into());
    }
    lines
}
