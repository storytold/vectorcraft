use serde_json::json;
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::separated::{InkPlate, Separated};
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeId, NodeKind};

use super::adopt::adopt;

#[test]
fn editable_placement_and_swatch_edit_keep_the_raster_spot_plate() {
    let mut source = Document::new(10.0, 10.0);
    let plate = InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128] };
    let blob = ImageBlob::separated_tiff(&Separated::new(1, 1, vec![plate]).unwrap(), None, &[]).unwrap();
    let source_key = blob.content_key();
    source.images.insert(source_key.clone(), blob);
    source.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
    let mut art = Node::new(
        NodeId(0),
        NodeKind::Image(Box::new(ImageObject {
            key: source_key.clone(),
            width: 1,
            height: 1,
            xf: craft_geom::Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let mut s = crate::Session::new();
    s.execute("file.new", &json!({"width": 10, "height": 10})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#0000ff", "spot": true})).unwrap();
    s.edit("Place", |d, _| {
        let mut second = art.clone();
        adopt(d, &source, std::slice::from_mut(&mut art), "file.place")?;
        adopt(d, &source, std::slice::from_mut(&mut second), "file.place")?;
        assert!(d.swatch("Ink 3").is_none());
        art.id = d.alloc_id();
        d.insert(d.default_layer(), 0, art).unwrap();
        Ok(())
    })
    .unwrap();
    let check = |s: &crate::Session, name: &str| {
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(image) = &d.layers[0].children().unwrap()[0].kind else { panic!("placed image") };
        assert_eq!(image.key, d.images[&image.key].content_key());
        let separated = d.images[&image.key].separated().unwrap();
        assert_eq!(separated.plates[0].name, name);
        assert_eq!(separated.plates[0].data, [128]);
        assert!(d.swatch(name).unwrap().spot);
    };
    check(&s, "Ink 2");
    s.execute("swatch.edit", &json!({"name": "Ink 2", "newName": "Print Ink"})).unwrap();
    check(&s, "Print Ink");
    s.execute("edit.undo", &json!({})).unwrap();
    check(&s, "Ink 2");
}
