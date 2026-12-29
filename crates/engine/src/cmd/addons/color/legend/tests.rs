use std::sync::Arc;

use serde_json::json;
use vectorcraft_color::{Color, cms};
use vectorcraft_doc::{NodeId, NodeKind};

use super::{legend, value_lines};
use crate::Session;

/// The CMYK and RGB values are the color's through the active color profiles, as in the Color
/// panel: a color of another model is converted as `color.convert` converts it, and a CMYK color
/// and a gray keep their own inks. Each number is rounded to a whole one.
#[test]
fn values_of_another_model_are_converted_through_the_profiles() {
    let line = |c: Color, value: &str| value_lines(c, &[value.to_string()], false).remove(0);
    let blue = Color::rgb8(0x33, 0x66, 0x99);
    let defaults = Arc::new(cms::Cms::new(&cms::ColorSettings::default()).unwrap());
    cms::with_active(defaults, || {
        assert_eq!(line(blue, "cmyk"), "C=87 M=61 Y=19 K=0", "the default color settings, as docs/mcp.md gives them");
    });
    let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() };
    let profiles = Arc::new(cms::Cms::new(&settings).unwrap());
    cms::with_active(profiles.clone(), || {
        assert_eq!(line(blue, "rgb"), "R=51 G=102 B=153", "the working space's own numbers");
        let lab = Color::lab(45.0, 40.0, -20.0);
        for c in [blue, lab] {
            let [cy, m, y, k] = profiles.to_cmyk(&c, settings.intent).map(|v| (v * 100.0).round() as i32);
            assert_eq!(line(c, "cmyk"), format!("C={cy} M={m} Y={y} K={k}"), "{c:?}");
        }
        assert_ne!(line(lab, "cmyk"), line(lab.in_model(cms::Model::Cmyk), "cmyk"), "not the profile-free inks");
        assert_eq!(line(Color::cmyk(0.0, 1.0, 1.0, 0.25), "cmyk"), "C=0 M=100 Y=100 K=25");
        assert_eq!(line(Color::gray(0.4), "cmyk"), "C=0 M=0 Y=0 K=40");
        assert_eq!(line(Color::cmyk(0.1234, 0.0, 0.0, 0.0), "cmyk"), "C=12 M=0 Y=0 K=0", "whole percents");
    });
}

/// A legend's values come through the profiles of the document that has the swatches, whatever
/// settings are active when it is drawn.
#[test]
fn labels_use_the_profiles_of_their_own_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s.execute("swatch.new", &json!({"name": "Profile Blue", "color": "#336699", "keepModel": true})).unwrap();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.color_profiles.rgb = Some(cms::SRGB.into());
    doc.color_profiles.cmyk = Some(cms::FOGRA51_CMYK.into());

    let document = cms::Cms::new(&cms::ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() }).unwrap();
    let other = Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() }).unwrap());
    let blue = Color::rgb8(0x33, 0x66, 0x99);
    let inks = |profiles: &cms::Cms| {
        let [c, m, y, k] = profiles.to_cmyk(&blue, profiles.settings().intent).map(|v| (v.clamp(0.0, 1.0) * 100.0).round() as i32);
        format!("C={c} M={m} Y={y} K={k}")
    };
    let expected = inks(&document);
    assert_ne!(expected, inks(&other), "the fixture needs settings that give other inks");

    let r = cms::with_active(other, || legend(&mut s, &json!({"names": ["Profile Blue"], "values": ["cmyk"]}))).unwrap();
    let g = s.doc().unwrap().doc.node(NodeId(r["id"].as_u64().unwrap())).unwrap();
    let label = g.children().unwrap().iter().find_map(|n| match &n.kind {
        NodeKind::Text(t) => Some(t.plain_text()),
        _ => None,
    });
    assert_eq!(label, Some(format!("Profile Blue\n{expected}")));
}
