use std::sync::Arc;

use serde_json::json;
use vectorcraft_color::{Color, cms};
use vectorcraft_doc::{NodeId, NodeKind};

use super::legend;
use crate::Session;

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
