use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Node, NodeId, NodeKind};
use vectorcraft_engine::{
    Session,
    cmd::{byte_size, ppi_number},
};

mod tests {
    use super::*;

    #[test]
    fn info_counts_objects_fonts_and_selection_only() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let r = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let gradient = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
        s.execute("paint.setFill", &json!({"gradient": gradient})).unwrap();
        let t = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi"})).unwrap()["id"].clone();
        // New type starts black (#7975); filled with the gradient, its characters make it a gradient object too.
        s.execute("paint.setFill", &json!({"gradient": gradient, "ids": [t]})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(
            (i["objects"]["paths"].as_u64(), i["objects"]["textObjects"].as_u64(), i["objects"]["gradients"].as_u64()),
            (Some(1), Some(1), Some(2))
        );
        assert_eq!((i["gradientObjects"][0]["id"].clone(), i["gradientObjects"][1]["id"].clone()), (r.clone(), t));
        assert_eq!(i["fonts"][0], "Source Sans 3 Regular");
        assert_eq!(i["document"]["artboards"][0]["width"], 200.0);
        s.execute("select.set", &json!({"ids": [r]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert!(i["objects"]["textObjects"].is_null() && i["objects"]["paths"] == 1);
    }

    /// The Document category's rows from `info`, as (label, value) pairs.
    fn document_rows(i: &Value) -> Vec<(String, String)> {
        let doc = i["sections"].as_array().unwrap().iter().find(|s| s["id"] == "document").unwrap();
        doc["rows"].as_array().unwrap().iter().map(|r| (r[0].as_str().unwrap().to_string(), r[1].as_str().unwrap().to_string())).collect()
    }

    /// Document lists File › Document Setup's transparency settings: the grid's size and colors
    /// (a preset's name, else both colors), Simulate Colored Paper and the flattener preset.
    #[test]
    fn info_lists_the_transparency_settings() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        let t = &i["document"]["transparency"];
        assert_eq!(
            (t["gridSize"].clone(), t["gridColorsName"].clone(), t["simulatePaper"].clone(), t["flattenerPreset"].clone()),
            (json!("medium"), json!("Light"), json!(false), json!("Medium Resolution"))
        );
        let rows = document_rows(&i);
        let at = rows.iter().position(|(l, _)| l == "Raster Effects").unwrap();
        let expected =
            [("Grid Size", "Medium"), ("Grid Colors", "Light"), ("Simulate Colored Paper", "Off"), ("Flattener Preset", "Medium Resolution")];
        assert_eq!(rows[at + 1..at + 5], expected.map(|(l, v)| (l.to_string(), v.to_string())), "{rows:?}");
        s.execute(
            "document.setup",
            &json!({"gridSize": "large", "gridColors": ["#ff0000", "#00ff00"], "simulatePaper": true, "flattenerPreset": "High Resolution"}),
        )
        .unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(i["document"]["transparency"]["gridColors"], json!(["#ff0000", "#00ff00"]));
        assert_eq!(i["document"]["transparency"]["gridColorsName"], "Custom");
        let rows = document_rows(&i);
        let expected =
            [("Grid Size", "Large"), ("Grid Colors", "#ff0000, #00ff00"), ("Simulate Colored Paper", "On"), ("Flattener Preset", "High Resolution")];
        assert_eq!(rows[at + 1..at + 5], expected.map(|(l, v)| (l.to_string(), v.to_string())), "{rows:?}");
        let report = s.execute("document.info", &json!({"category": "document", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(report.contains("Grid Colors: #ff0000, #00ff00\nSimulate Colored Paper: On\nFlattener Preset: High Resolution\n"), "{report}");
    }

    /// While the Artboard tool is the current tool, Document lists each artboard it has selected
    /// after the artboards: its name, width, height and the X and Y of its top-left corner from the
    /// ruler origin of the tool's active artboard. With another tool it lists none.
    #[test]
    fn info_lists_the_artboards_the_artboard_tool_selected() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute("artboard.new", &json!({"x": 150, "y": 40, "width": 60, "height": 80})).unwrap();
        s.execute("artboard.new", &json!({"x": 400, "y": 10, "width": 100, "height": 50})).unwrap();
        s.execute("artboard.setProps", &json!({"index": 2, "name": "Back"})).unwrap();
        let before = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(before["document"]["selectedArtboards"], json!([]));
        s.select_tool("artboard", crate::tooling::ViewInfo::default()).unwrap();
        s.set_tool_option("selected", &json!([2, 1, 7]));
        let i = s.execute("document.info", &json!({})).unwrap();
        // Artboard 2 is active: positions are measured from its top-left corner.
        assert_eq!(
            i["document"]["selectedArtboards"],
            json!([
                {"index": 1, "name": "Artboard 2", "width": 60.0, "height": 80.0, "x": -250.0, "y": 30.0},
                {"index": 2, "name": "Back", "width": 100.0, "height": 50.0, "x": 0.0, "y": 0.0},
            ])
        );
        let rows = document_rows(&i);
        let at = rows.iter().position(|(l, _)| l == "Artboards").unwrap() + 4;
        let expected = [
            ("Artboard", "Artboard 2"),
            ("Width", "60 pt"),
            ("Height", "80 pt"),
            ("X", "-250 pt"),
            ("Y", "30 pt"),
            ("Artboard", "Back"),
            ("Width", "100 pt"),
            ("Height", "50 pt"),
            ("X", "0 pt"),
            ("Y", "0 pt"),
            ("Raster Effects", "72 ppi"),
        ];
        assert_eq!(rows[at..at + 11], expected.map(|(l, v)| (l.to_string(), v.to_string())), "{rows:?}");
        // The rows follow the document's units and its ruler origin.
        s.execute("document.setup", &json!({"units": "Millimeters"})).unwrap();
        s.execute("document.setRulerOrigin", &json!({"x": 390, "y": 0, "artboard": 2})).unwrap();
        s.set_tool_option("selected", &json!([2]));
        let i = s.execute("document.info", &json!({"category": "document"})).unwrap();
        let entry = &i["document"]["selectedArtboards"];
        assert_eq!((entry.as_array().unwrap().len(), entry[0]["index"].clone()), (1, json!(2)));
        assert!((entry[0]["x"].as_f64().unwrap() - 10.0 * 25.4 / 72.0).abs() < 1e-9, "{entry}");
        let rows = document_rows(&i);
        assert!(rows.contains(&("X".into(), "3.5278 mm".into())) && rows.contains(&("Y".into(), "3.5278 mm".into())), "{rows:?}");
        // Another tool: no artboard rows.
        s.select_tool("selection", crate::tooling::ViewInfo::default()).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(i["document"]["selectedArtboards"], json!([]));
        assert!(!document_rows(&i).iter().any(|(l, _)| l == "X"), "{:?}", document_rows(&i));
    }

    /// Document Info's fonts include the type in an opacity mask, in a symbol's art and in a
    /// pattern swatch that nothing paints with; with `selectionOnly`, only the selected type's.
    #[test]
    fn info_fonts_include_masks_symbols_and_patterns() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
        let text = |s: &mut Session, font: &str| id(s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi", "font": font})).unwrap());
        let rect = |s: &mut Session| id(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
        let (masked, in_symbol) = (rect(&mut s), rect(&mut s));
        for (owner, font) in [(masked, "Mask Family"), (in_symbol, "Symbol Mask Family")] {
            let t = text(&mut s, font);
            s.edit("Mask", |d, _| {
                let art = d.remove(t)?;
                d.node_mut(owner).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
                Ok(())
            })
            .unwrap();
        }
        s.execute("symbol.new", &json!({"name": "Mark", "ids": [in_symbol.0]})).unwrap();
        let t = text(&mut s, "Pattern Family");
        s.execute("object.pattern.make", &json!({"ids": [t.0], "name": "Unused", "edit": false})).unwrap();
        s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let plain = text(&mut s, "Source Sans 3");
        let fonts = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap()["fonts"].clone();
        assert_eq!(
            fonts(&mut s, json!({})),
            json!(["Mask Family Regular", "Pattern Family Regular", "Source Sans 3 Regular", "Symbol Mask Family Regular"])
        );
        s.execute("select.set", &json!({"ids": [plain.0]})).unwrap();
        assert_eq!(fonts(&mut s, json!({"selectionOnly": true})), json!(["Source Sans 3 Regular"]));
    }

    /// Fonts gives each font's type and its number of uses: the text objects set in it, each once
    /// however many of its runs use the font. The type in a symbol's art counts once however many
    /// instances show it, and the type in an opacity mask once. With Selection Only it counts the
    /// selected type alone. A font that is not installed has an unknown type. The rows, the report
    /// and `fontUses` give the same facts, in the order of `fonts`.
    #[test]
    fn info_fonts_give_each_font_s_type_and_uses() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
        let text =
            |s: &mut Session, font: &str, y: f64| id(s.execute("text.create", &json!({"x": 10, "y": y, "text": "Hello", "font": font})).unwrap());
        // Two runs in Source Sans 3 Regular in one text object, a second object in it, and one in Inter.
        let twice = text(&mut s, "Source Sans 3", 20.0);
        s.execute("text.setRangeStyle", &json!({"id": twice.0, "start": 0, "end": 2, "size": 30})).unwrap();
        assert!(matches!(&s.doc().unwrap().doc.node(twice).unwrap().kind, NodeKind::Text(t) if t.runs.len() == 2));
        let other = text(&mut s, "Source Sans 3", 50.0);
        text(&mut s, "Inter", 80.0);
        text(&mut s, "Qx Absent Family", 110.0);
        // A symbol whose art holds type in Inter, shown by two instances, and a mask holding type in Inter.
        let in_symbol = text(&mut s, "Inter", 140.0);
        s.execute("symbol.new", &json!({"name": "Mark", "ids": [in_symbol.0]})).unwrap();
        s.execute("symbol.place", &json!({"name": "Mark", "x": 100, "y": 100})).unwrap();
        let masked = id(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
        let in_mask = text(&mut s, "Inter", 170.0);
        s.edit("Mask", |d, _| {
            let art = d.remove(in_mask)?;
            d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
            Ok(())
        })
        .unwrap();
        let i = s.execute("document.info", &json!({"category": "fonts"})).unwrap();
        assert_eq!(i["fonts"], json!(["Inter Regular", "Qx Absent Family Regular", "Source Sans 3 Regular"]));
        assert_eq!(
            i["fontUses"],
            json!([
                {"font": "Inter Regular", "type": "truetype", "uses": 3},
                {"font": "Qx Absent Family Regular", "type": "unknown", "uses": 1},
                {"font": "Source Sans 3 Regular", "type": "truetype", "uses": 2},
            ])
        );
        assert_eq!(
            i["sections"][0]["rows"],
            json!([
                ["Inter Regular", "TrueType; 3 uses"],
                ["Qx Absent Family Regular", "unknown type; 1 use"],
                ["Source Sans 3 Regular", "TrueType; 2 uses"],
            ])
        );
        let report = s.execute("document.info", &json!({"category": "fonts", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(report.contains("\nFONTS\nInter Regular: TrueType; 3 uses\nQx Absent Family Regular: unknown type; 1 use\n"), "{report}");
        // Selection Only: the selected type's fonts and uses.
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "fonts"})).unwrap();
        assert_eq!(i["fontUses"], json!([{"font": "Source Sans 3 Regular", "type": "truetype", "uses": 1}]));
        assert_eq!(i["sections"][0]["rows"], json!([["Source Sans 3 Regular", "TrueType; 1 use"]]));
        s.execute("select.none", &json!({})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "fonts"})).unwrap();
        assert_eq!((i["fontUses"].clone(), i["sections"][0]["rows"].clone()), (json!([]), json!([])));
    }

    /// Type set in a composite font counts as a use of the fonts of the parts its characters fall
    /// in, as Find Font lists them, not of the composite font's name.
    #[test]
    fn info_fonts_count_the_parts_of_a_composite_font() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let font = json!({"name": "DI Uses Composite", "parts": {
            "kanji": {"font": "Source Sans 3"},
            "roman": {"font": "JetBrains Mono"},
            "numerals": {"font": "Inter"},
        }});
        s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab1", "font": "DI Uses Composite"})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 50, "text": "12", "font": "DI Uses Composite"})).unwrap();
        let i = s.execute("document.info", &json!({"category": "fonts"})).unwrap();
        assert_eq!(i["fonts"], json!(["Inter Regular", "JetBrains Mono Regular"]));
        assert_eq!(
            i["fontUses"],
            json!([
                {"font": "Inter Regular", "type": "truetype", "uses": 2},
                {"font": "JetBrains Mono Regular", "type": "truetype", "uses": 1},
            ])
        );
    }

    /// Document Info › Objects gives the paths' total length in the document's units (#1958): an
    /// open line, a closed rectangle's perimeter and a compound path's pieces count, a guide doesn't.
    #[test]
    fn info_gives_the_paths_total_length() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400, "units": "Millimeters"})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 72, "y2": 0})).unwrap()["id"].clone();
        let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 10, "height": 20})).unwrap()["id"].clone();
        let length = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap()["pathLength"].as_f64().unwrap();
        assert!((length(&mut s, json!({})) - 132.0).abs() < 1e-6);
        s.execute("select.set", &json!({"ids": [line]})).unwrap();
        assert!((length(&mut s, json!({"selectionOnly": true})) - 72.0).abs() < 1e-6);
        let rows = s.execute("document.info", &json!({"selectionOnly": true, "category": "objects"})).unwrap()["sections"][0]["rows"].clone();
        assert_eq!(rows, json!([["Paths", "1"], ["Path Length", "25.4 mm"]]));
        // A compound path's pieces are paths: their lengths count.
        let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 5, "height": 5})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [rect, other]})).unwrap();
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        assert!((length(&mut s, json!({"selectionOnly": true})) - 80.0).abs() < 1e-6);
        // Nothing with no paths, and no length row.
        s.execute("select.none", &json!({})).unwrap();
        assert_eq!(length(&mut s, json!({"selectionOnly": true})), 0.0);
    }

    /// Document Info › Objects gives the paths' total area in the document's units: an open line
    /// counts 0, a closed rectangle encloses its area, and a compound path's holes are subtracted.
    #[test]
    fn info_gives_the_paths_total_area() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400, "units": "Points"})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 72, "y2": 0})).unwrap()["id"].clone();
        let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 10, "height": 20})).unwrap()["id"].clone();
        let area = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap()["pathArea"].as_f64().unwrap();
        // The rectangle encloses 200 pt²; the open line encloses 0.
        assert!((area(&mut s, json!({})) - 200.0).abs() < 1e-6);
        // An open line selected: pathArea is 0, so no "Path Area" row is inserted.
        s.execute("select.set", &json!({"ids": [line]})).unwrap();
        assert_eq!(area(&mut s, json!({"selectionOnly": true})), 0.0);
        let rows = s.execute("document.info", &json!({"selectionOnly": true, "category": "objects"})).unwrap()["sections"][0]["rows"].clone();
        assert_eq!(rows, json!([["Paths", "1"], ["Path Length", "72 pt"]]));
        // The rectangle selected: "Path Area" row follows "Path Length".
        s.execute("select.set", &json!({"ids": [rect]})).unwrap();
        assert!((area(&mut s, json!({"selectionOnly": true})) - 200.0).abs() < 1e-6);
        let rows = s.execute("document.info", &json!({"selectionOnly": true, "category": "objects"})).unwrap()["sections"][0]["rows"].clone();
        assert_eq!(rows, json!([["Paths", "1"], ["Path Length", "60 pt"], ["Path Area", "200 pt²"]]));
        // A compound path's pieces are paths: their areas count.
        let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 5, "height": 5})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [rect, other]})).unwrap();
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        assert!((area(&mut s, json!({"selectionOnly": true})) - 225.0).abs() < 1e-6);
        // A compound path (a 10x10 outer contour with a 6x6 inner hole) subtracts the hole:
        let mut s2 = Session::new();
        s2.execute("file.new", &json!({"width": 100, "height": 100, "units": "Points"})).unwrap();
        let outer = s2.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
        let inner = s2.execute("shape.rectangle", &json!({"x": 12, "y": 12, "width": 6, "height": 6})).unwrap()["id"].clone();
        s2.execute("select.set", &json!({"ids": [outer, inner]})).unwrap();
        let cp1 = s2.execute("object.compoundPath.make", &json!({})).unwrap()["id"].clone();
        assert!((area(&mut s2, json!({"selectionOnly": true})) - 64.0).abs() < 1e-6);
        // A nested compound path (cp1 compounded with another disjoint 5x5 rectangle) does not double-count cp1:
        let extra = s2.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 5, "height": 5})).unwrap()["id"].clone();
        s2.execute("select.set", &json!({"ids": [cp1, extra]})).unwrap();
        s2.execute("object.compoundPath.make", &json!({})).unwrap();
        assert!((area(&mut s2, json!({"selectionOnly": true})) - 89.0).abs() < 1e-6);
        // A guide path is left out.
        let guide = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if let NodeKind::Path { guide: g, .. } = &mut d.node_mut(NodeId(guide)).unwrap().kind {
            *g = true;
        }
        s.execute("select.set", &json!({"ids": [guide]})).unwrap();
        assert_eq!(area(&mut s, json!({"selectionOnly": true})), 0.0);
        // A compound path whose members are guides is left out.
        let g1 = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        let g2 = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if let NodeKind::Path { guide: g, .. } = &mut d.node_mut(NodeId(g1)).unwrap().kind {
            *g = true;
        }
        if let NodeKind::Path { guide: g, .. } = &mut d.node_mut(NodeId(g2)).unwrap().kind {
            *g = true;
        }
        s.execute("select.set", &json!({"ids": [g1, g2]})).unwrap();
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        assert_eq!(area(&mut s, json!({"selectionOnly": true})), 0.0);
        // Nothing with no paths, and no area row.
        s.execute("select.none", &json!({})).unwrap();
        assert_eq!(area(&mut s, json!({"selectionOnly": true})), 0.0);
    }

    /// The area pass normalizes every closed path, so `document.info` leaves it out (`pathArea`
    /// null) for a request that does not cover the Objects category or turns it off, and still
    /// gives it for Objects and for every category.
    #[test]
    fn info_works_out_the_path_area_only_for_the_objects_category() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 20})).unwrap();
        let area = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap()["pathArea"].as_f64();
        assert!(area(&mut s, json!({})).is_some_and(|a| a > 0.0));
        assert!(area(&mut s, json!({"category": "objects"})).is_some_and(|a| a > 0.0));
        assert_eq!(area(&mut s, json!({"category": "fonts"})), None);
        assert_eq!(area(&mut s, json!({"pathArea": false})), None);
        // Without the area, Objects has no Path Area row and keeps its other rows.
        let rows = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap()["sections"][0]["rows"].clone();
        let without = rows(&mut s, json!({"category": "objects", "pathArea": false}));
        let with = rows(&mut s, json!({"category": "objects"}));
        assert!(without.as_array().unwrap().iter().all(|r| r[0] != "Path Area"), "{without}");
        assert!(with.as_array().unwrap().iter().any(|r| r[0] == "Path Area"), "{with}");
        assert_eq!(with.as_array().unwrap().len(), without.as_array().unwrap().len() + 1);
    }

    #[test]
    fn info_puts_path_area_last_for_a_compound_path_of_text() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100, "units": "Points"})).unwrap();
        let a = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
        let b = s.execute("shape.rectangle", &json!({"x": 30, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        let text = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "H", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut text = d.node(NodeId(text)).unwrap().clone();
        let NodeKind::Compound { children, .. } = &mut d.node_mut(NodeId(compound)).unwrap().kind else { panic!("expected a compound path") };
        text.id = children[0].id;
        *children = vec![std::sync::Arc::new(text)];

        s.execute("select.set", &json!({"ids": [compound]})).unwrap();
        let info = s.execute("document.info", &json!({"selectionOnly": true, "category": "objects"})).unwrap();
        let rows = info["sections"][0]["rows"].as_array().unwrap();
        assert!(rows.iter().all(|row| row[0] != "Paths"), "{rows:?}");
        assert_eq!(rows.last().unwrap()[0], "Path Area");
    }

    /// A selection containing both a compound and its member counts the member once; selecting
    /// only the member still reports that path's area.
    #[test]
    fn info_path_area_counts_selected_compound_members_once() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let p = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        let q = s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 5, "height": 5})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [p, q]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        let st = s.doc_mut().unwrap();
        let NodeKind::Compound { children, .. } = &st.doc.node(NodeId(compound)).unwrap().kind else { panic!("not a compound path") };
        let member = children.iter().find(|child| child.id.0 == p).unwrap().id;
        let area = |s: &mut Session| s.execute("document.info", &json!({"selectionOnly": true})).unwrap()["pathArea"].as_f64().unwrap();
        let picked = s.execute("select.set", &json!({"ids": [member.0]})).unwrap();
        assert_eq!(picked["count"], 1);
        assert!((area(&mut s) - 100.0).abs() < 1e-6);
        let picked = s.execute("select.set", &json!({"ids": [member.0, compound]})).unwrap();
        assert_eq!(picked["count"], 2);
        assert!((area(&mut s) - 125.0).abs() < 1e-6);
    }

    /// A closed path whose area cannot be measured is counted in `pathAreaUnmeasured` and in a row of its own, and the
    /// area of the other paths stays.
    #[test]
    fn info_counts_the_paths_whose_area_is_not_measured() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100, "units": "Points"})).unwrap();
        let measured = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        let refused = s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        // Coordinates this large leave the area no precision.
        let far = 1e14;
        let corners = [(0.0, 0.0), (far, 0.0), (far, far)].map(|(x, y)| craft_geom::Point::new(x, y));
        let outline = craft_geom::PathData::single(craft_geom::SubPath::polyline(&corners, true));
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { path, .. } = &mut d.node_mut(NodeId(refused)).unwrap().kind else { panic!("not a path") };
        *path = outline;
        // (the selection, the area, the paths left out, the labels of the rows about the area)
        for (ids, area, unmeasured, labels) in [
            (json!([measured]), 100.0, 0, json!(["Path Area"])),
            (json!([refused]), 0.0, 1, json!(["Path Areas Not Measured"])),
            (json!([measured, refused]), 100.0, 1, json!(["Path Area", "Path Areas Not Measured"])),
        ] {
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            let info = s.execute("document.info", &json!({"selectionOnly": true, "category": "objects"})).unwrap();
            assert!((info["pathArea"].as_f64().unwrap() - area).abs() < 1e-6, "{ids}: {}", info["pathArea"]);
            assert_eq!(info["pathAreaUnmeasured"], json!(unmeasured), "{ids}");
            let rows = info["sections"][0]["rows"].as_array().unwrap();
            let shown: Vec<&Value> = rows.iter().map(|r| &r[0]).filter(|l| l.as_str().is_some_and(|l| l.starts_with("Path Area"))).collect();
            assert_eq!(json!(shown), labels, "{ids}");
            assert_eq!(s.selection_path_metrics().unwrap().unmeasured, unmeasured, "{ids}");
        }
        s.execute("select.set", &json!({"ids": [refused]})).unwrap();
        for params in [json!({"selectionOnly": true, "pathArea": false}), json!({"selectionOnly": true, "category": "fonts"})] {
            let info = s.execute("document.info", &params).unwrap();
            assert_eq!(info.get("pathAreaUnmeasured"), Some(&Value::Null), "{params}");
        }
    }

    #[test]
    fn info_refuses_switches_that_are_not_true_or_false() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        for (key, value) in [("pathArea", json!("false")), ("selectionOnly", json!(1))] {
            let err = s.execute("document.info", &json!({ key: value })).unwrap_err().to_string();
            assert!(err.contains(key), "{key}: {err}");
        }
    }

    /// Document Info › Brushes lists the brushes the art's strokes use, each once with its type, and
    /// leaves out the Brushes panel's brushes no art uses (`panelBrushNames` lists those). With
    /// Selection Only it lists the brushes the selected objects' strokes use.
    #[test]
    fn info_lists_the_brushes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let panel: Vec<Value> =
            s.execute("brush.list", &json!({})).unwrap()["brushes"].as_array().unwrap().iter().map(|b| b["name"].clone()).collect();
        let brushes = |s: &mut Session, p: Value| s.execute("document.info", &p).unwrap();
        // No art uses a brush: the category is empty.
        let i = brushes(&mut s, json!({"category": "brushes"}));
        assert_eq!((i["brushNames"].clone(), i["brushes"].clone(), i["panelBrushNames"].clone()), (json!([]), json!([]), json!(panel)));
        assert_eq!((i["sections"][0]["id"].as_str(), i["sections"][0]["title"].as_str()), (Some("brushes"), Some("Brushes")));
        assert_eq!(i["sections"][0]["rows"], json!([]));
        let a = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let b = s.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let c = s.execute("shape.rectangle", &json!({"x": 40, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("brush.apply", &json!({"ids": [a], "name": "Charcoal"})).unwrap();
        s.execute("brush.apply", &json!({"ids": [b], "name": "Dots"})).unwrap();
        s.execute("brush.apply", &json!({"ids": [c], "name": "Charcoal"})).unwrap();
        // The whole document: the two brushes the art uses, each once, with their types; "3 pt. Round" (a Calligraphic
        // brush in the panel) is left out.
        let i = brushes(&mut s, json!({"category": "brushes"}));
        assert_eq!(i["brushNames"], json!(["Charcoal", "Dots"]));
        assert_eq!(i["brushes"], json!([{"name": "Charcoal", "type": "art"}, {"name": "Dots", "type": "scatter"}]));
        assert_eq!(i["sections"][0]["rows"], json!([["Charcoal", "Art Brush"], ["Dots", "Scatter Brush"]]));
        assert!(panel.contains(&json!("3 pt. Round")) && i["panelBrushNames"] == json!(panel));
        let text = brushes(&mut s, json!({"category": "brushes", "format": "text"}))["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nBRUSHES\nCharcoal: Art Brush\nDots: Scatter Brush\n") && !text.contains("3 pt. Round"), "{text}");
        assert!(!text.contains("OBJECTS"), "{text}");
        // Selection Only: the brushes the selected objects' strokes use.
        let selected = |s: &mut Session| brushes(s, json!({"selectionOnly": true, "category": "brushes"}));
        s.execute("select.set", &json!({"ids": [a, b, c]})).unwrap();
        assert_eq!(selected(&mut s)["brushNames"], json!(["Charcoal", "Dots"]));
        s.execute("select.set", &json!({"ids": [b]})).unwrap();
        let i = selected(&mut s);
        assert_eq!(
            (i["brushes"].clone(), i["sections"][0]["rows"].clone()),
            (json!([{"name": "Dots", "type": "scatter"}]), json!([["Dots", "Scatter Brush"]]))
        );
        let text = brushes(&mut s, json!({"selectionOnly": true, "category": "brushes", "format": "text"}))["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nBRUSHES\nDots: Scatter Brush\n") && !text.contains("Charcoal"), "{text}");
        // A stroke without a brush lists none.
        let plain = s.execute("shape.rectangle", &json!({"x": 60, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [plain]})).unwrap();
        assert_eq!(selected(&mut s)["brushNames"], json!([]));
    }

    /// Document Info › Brushes leaves out brushes on strokes that draw nothing (hidden, at an
    /// opacity of 0, with no width or paint, a guide's, a compound path member's, a path's with no segment, type's that
    /// draws no characters, a group's own), lists a brush the Brushes panel does
    /// not hold with no type, and gives a name two panel brushes share the type the renderer uses.
    #[test]
    fn info_brushes_skip_undrawn_strokes_and_name_missing_brushes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let square = |s: &mut Session, x: f64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap()
        };
        let (hidden, thin, guide, missing) = (square(&mut s, 0.0), square(&mut s, 20.0), square(&mut s, 40.0), square(&mut s, 60.0));
        let (empty, faint) = (square(&mut s, 80.0), square(&mut s, 200.0));
        s.execute("brush.apply", &json!({"ids": [hidden, thin, guide, missing, empty, faint], "name": "Charcoal"})).unwrap();
        let (p, q) = (square(&mut s, 100.0), square(&mut s, 120.0));
        s.execute("select.set", &json!({"ids": [p, q]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        // A compound path's member: the compound path's own stroke draws it.
        let NodeKind::Compound { children, .. } = &mut d.node_mut(NodeId(compound)).unwrap().kind else { panic!("not a compound path") };
        let member = &mut std::sync::Arc::make_mut(&mut children[0]).appearance;
        member.set_stroke(Paint::solid(vectorcraft_color::Color::BLACK));
        member.stroke_mut().unwrap().brush = Some("Dots".into());
        d.node_mut(NodeId(hidden)).unwrap().appearance.stroke_mut().unwrap().visible = false;
        d.node_mut(NodeId(thin)).unwrap().appearance.stroke_mut().unwrap().width = 0.0;
        // A stroke at an opacity of 0 draws nothing.
        d.node_mut(NodeId(faint)).unwrap().appearance.stroke_mut().unwrap().opacity = 0.0;
        if let NodeKind::Path { guide: g, .. } = &mut d.node_mut(NodeId(guide)).unwrap().kind {
            *g = true;
        }
        // A path with no segment: its stroke follows nothing.
        if let NodeKind::Path { path, .. } = &mut d.node_mut(NodeId(empty)).unwrap().kind {
            *path = craft_geom::PathData::default();
        }
        d.node_mut(NodeId(missing)).unwrap().appearance.stroke_mut().unwrap().brush = Some("Gone".into());
        let i = s.execute("document.info", &json!({"category": "brushes"})).unwrap();
        assert_eq!(i["brushes"], json!([{"name": "Gone", "type": null}]));
        assert_eq!(i["sections"][0]["rows"], json!([["Gone", "missing from the Brushes panel"]]));
        // A stroke with no paint draws nothing.
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(NodeId(missing)).unwrap().appearance.stroke_mut().unwrap().paint = Paint::None;
        assert_eq!(s.execute("document.info", &json!({"category": "brushes"})).unwrap()["brushes"], json!([]));
        // Two panel brushes with one name: the type is the one the renderer draws with, the first one's.
        let twin = square(&mut s, 140.0);
        s.execute("brush.apply", &json!({"ids": [twin], "name": "Charcoal"})).unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut lib = vectorcraft_brush::library(d);
        let kinds: Vec<vectorcraft_brush::BrushKind> =
            ["Charcoal", "Dots"].iter().map(|n| lib.iter().find(|b| b.name == *n).unwrap().kind.clone()).collect();
        lib.extend(kinds.into_iter().map(|kind| vectorcraft_brush::Brush { name: "Twin".into(), kind }));
        vectorcraft_brush::store(d, &lib);
        d.node_mut(NodeId(twin)).unwrap().appearance.stroke_mut().unwrap().brush = Some("Twin".into());
        assert_eq!(s.execute("document.info", &json!({"category": "brushes"})).unwrap()["brushes"], json!([{"name": "Twin", "type": "art"}]));
        // Type: a brushed stroke on drawn characters is listed, one on spaces alone is not.
        let blank = s.execute("text.create", &json!({"x": 10, "y": 60, "text": "  "})).unwrap()["id"].as_u64().unwrap();
        let word = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        for (id, name) in [(blank, "Dots"), (word, "Arrow")] {
            let ap = &mut d.node_mut(NodeId(id)).unwrap().appearance;
            ap.set_stroke(Paint::solid(vectorcraft_color::Color::BLACK));
            ap.stroke_mut().unwrap().brush = Some(name.into());
        }
        let names = s.execute("document.info", &json!({"category": "brushes"})).unwrap()["brushNames"].clone();
        assert_eq!(names, json!(["Twin", "Arrow"]));
        // A group's own stroke: the group draws its members.
        let (m1, m2) = (square(&mut s, 160.0), square(&mut s, 180.0));
        s.execute("select.set", &json!({"ids": [m1, m2]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let ap = &mut d.node_mut(NodeId(group)).unwrap().appearance;
        ap.set_stroke(Paint::solid(vectorcraft_color::Color::BLACK));
        ap.stroke_mut().unwrap().brush = Some("Leaves".into());
        let names = s.execute("document.info", &json!({"category": "brushes"})).unwrap()["brushNames"].clone();
        assert_eq!(names, json!(["Twin", "Arrow"]));
    }

    /// Document Info › Repeat Objects lists each Repeat object by name with its kind and the number
    /// of instances it makes (for a grid, its rows and columns, followed by the number it draws when
    /// that is fewer), one in a group included. With Selection Only it lists the Repeat objects in
    /// the selection, each once when the selection holds a group and a Repeat object inside it.
    #[test]
    fn info_lists_the_repeat_objects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let (a, b, c, d) = (square(&mut s, 0.0), square(&mut s, 100.0), square(&mut s, 200.0), square(&mut s, 300.0));
        let radial = s.execute("object.repeat.radial", &json!({"ids": [a], "instances": 6})).unwrap()["id"].clone();
        let grid = s.execute("object.repeat.grid", &json!({"ids": [b], "rows": 2, "cols": 1})).unwrap()["id"].clone();
        s.execute("layer.setProps", &json!({"id": grid, "name": "Tiles"})).unwrap();
        let mirror = s.execute("object.repeat.mirror", &json!({"ids": [c]})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [mirror, d]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        let i = s.execute("document.info", &json!({"category": "repeats"})).unwrap();
        assert_eq!(
            i["repeatObjects"],
            json!([
                {"id": radial, "name": "<Radial Repeat>", "type": "radial", "instances": 6},
                {"id": grid, "name": "Tiles", "type": "grid", "rows": 2, "cols": 1, "instances": 2},
                {"id": mirror, "name": "<Mirror Repeat>", "type": "mirror", "instances": 2},
            ])
        );
        assert_eq!((i["sections"][0]["id"].as_str(), i["sections"][0]["title"].as_str()), (Some("repeats"), Some("Repeat Objects")));
        assert_eq!(
            i["sections"][0]["rows"],
            json!([
                ["<Radial Repeat>", "Radial Repeat, 6 instances"],
                ["Tiles", "Grid Repeat, 2 rows × 1 column"],
                ["<Mirror Repeat>", "Mirror Repeat, 2 instances"],
            ])
        );
        let names = |s: &mut Session| -> Vec<Value> {
            let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "repeats"})).unwrap();
            i["repeatObjects"].as_array().unwrap().iter().map(|r| r["name"].clone()).collect()
        };
        s.execute("select.set", &json!({"ids": [grid, group]})).unwrap();
        assert_eq!(names(&mut s), ["Tiles", "<Mirror Repeat>"]);
        // A selection that holds the group and the Repeat object inside it lists that object once.
        for ids in [json!([group, mirror]), json!([mirror, group])] {
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            assert_eq!(names(&mut s), ["<Mirror Repeat>"], "{ids}");
        }
        s.execute("select.set", &json!({"ids": [radial]})).unwrap();
        assert_eq!(names(&mut s), ["<Radial Repeat>"]);
        s.execute("select.set", &json!({"ids": [d]})).unwrap();
        assert!(names(&mut s).is_empty());
        let text = s.execute("document.info", &json!({"category": "repeats", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nREPEAT OBJECTS\n<Radial Repeat>: Radial Repeat, 6 instances\nTiles: Grid Repeat, 2 rows × 1 column\n"), "{text}");
        assert!(!text.contains("\nOBJECTS\n"), "{text}");
        // A radial of 1,000 copies of a 500 × 500 grid draws one copy within the instance budget,
        // and Document Info reports 1 instance.
        let e = square(&mut s, 350.0);
        let big = s.execute("object.repeat.grid", &json!({"ids": [e], "rows": 500, "cols": 500})).unwrap()["id"].clone();
        let outer = s.execute("object.repeat.radial", &json!({"ids": [big], "instances": 1000})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [outer]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "repeats"})).unwrap();
        assert_eq!((i["repeatObjects"][0]["id"].clone(), i["repeatObjects"][0]["instances"].clone()), (outer, json!(1)));
        assert_eq!((i["repeatObjects"][1]["id"].clone(), i["repeatObjects"][1]["instances"].clone()), (big, json!(250_000)));
        assert_eq!(i["sections"][0]["rows"][0], json!(["<Radial Repeat>", "Radial Repeat, 1 instance"]));
        // A 500 × 500 grid of a mirror draws 125,000 copies within the budget, and its row gives
        // that number after its rows and columns.
        let f = square(&mut s, 380.0);
        let pair = s.execute("object.repeat.mirror", &json!({"ids": [f]})).unwrap()["id"].clone();
        let tiles = s.execute("object.repeat.grid", &json!({"ids": [pair], "rows": 500, "cols": 500})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [tiles]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "repeats"})).unwrap();
        assert_eq!((i["repeatObjects"][0]["id"].clone(), i["repeatObjects"][0]["instances"].clone()), (tiles, json!(125_000)));
        assert_eq!(i["sections"][0]["rows"][0], json!(["<Grid Repeat>", "Grid Repeat, 500 rows × 500 columns, 125000 instances"]));
    }

    /// Document Info › Pattern Objects lists each object filled or stroked with a pattern once,
    /// with the patterns it uses, one in a group and a type object whose characters use a pattern
    /// included; a pattern no art uses adds no row, and Objects counts the listed objects. With
    /// Selection Only it lists the patterned objects in the selection, and the report writes the
    /// same rows.
    #[test]
    fn info_lists_the_pattern_objects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let tile = square(&mut s, 0.0);
        s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Dots", "edit": false})).unwrap();
        let spare = square(&mut s, 20.0);
        s.execute("object.pattern.make", &json!({"ids": [spare], "name": "Unused", "edit": false})).unwrap();
        let (a, b, c) = (square(&mut s, 100.0), square(&mut s, 200.0), square(&mut s, 300.0));
        s.execute("paint.setFill", &json!({"ids": [a], "swatch": "Dots"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [a], "swatch": "Dots"})).unwrap();
        s.execute("layer.setProps", &json!({"id": a, "name": "Both"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [b], "swatch": "Dots"})).unwrap();
        s.execute("select.set", &json!({"ids": [b, c]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        // A type object whose characters are filled with the pattern.
        let t = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [t], "swatch": "Dots"})).unwrap();
        s.execute("layer.setProps", &json!({"id": t, "name": "Type"})).unwrap();
        // A hidden pattern fill and a pattern stroke with no width paint nothing, so neither object is listed.
        let (d, e) = (square(&mut s, 100.0), square(&mut s, 200.0));
        s.execute("paint.setStroke", &json!({"ids": [d], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [d], "swatch": "Dots"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [d], "index": 0, "visible": false})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [e], "none": true})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [e], "swatch": "Dots"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [e], "index": 1, "weight": 0})).unwrap();
        // Nor does a pattern fill at an opacity of 0.
        let clear = square(&mut s, 220.0);
        s.execute("paint.setStroke", &json!({"ids": [clear], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [clear], "swatch": "Dots"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [clear], "index": 0, "opacity": 0})).unwrap();
        // A type object with no characters paints nothing either.
        let empty = s.execute("text.create", &json!({"x": 0, "y": 300, "text": ""})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [empty], "swatch": "Dots"})).unwrap();
        // Its own fill (a copy of its characters' pattern fill) paints on its characters, so it paints nothing.
        s.execute("appearance.addFill", &json!({"ids": [empty]})).unwrap();
        // Nor does type of only spaces and a line break, or a guide made from a patterned path.
        let blank = s.execute("text.create", &json!({"x": 0, "y": 320, "text": " \n"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [blank], "swatch": "Dots"})).unwrap();
        let guide = square(&mut s, 300.0);
        s.execute("paint.setFill", &json!({"ids": [guide], "swatch": "Dots"})).unwrap();
        s.execute("select.set", &json!({"ids": [guide]})).unwrap();
        s.execute("view.guides.make", &json!({})).unwrap();
        // Nor does a compound path's member's own pattern fill: the compound path's own fill paints it.
        let (m1, m2) = (square(&mut s, 320.0), square(&mut s, 340.0));
        s.execute("select.set", &json!({"ids": [m1, m2]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [compound], "color": "#000000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [compound], "none": true})).unwrap();
        let node = |s: &Session, id: &Value| s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().clone();
        let (member, paint) = (node(&s, &compound).children().unwrap()[0].id, node(&s, &a).appearance);
        // Nor does an image's pattern fill without an effect that gives it a shape.
        let pic = square(&mut s, 360.0);
        s.execute("select.set", &json!({"ids": [pic]})).unwrap();
        s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
        let image = s.doc().unwrap().selection.objects[0];
        s.edit("own paint", |d, _| {
            d.node_mut(member).unwrap().appearance = paint.clone();
            d.node_mut(image).unwrap().appearance = paint;
            Ok(())
        })
        .unwrap();
        // Underlined spaces draw a bar in the pattern, so that type object is listed.
        let bar = s.execute("text.create", &json!({"x": 0, "y": 340, "text": "  "})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [bar], "swatch": "Dots"})).unwrap();
        s.execute("select.set", &json!({"ids": [bar]})).unwrap();
        s.execute("text.setFormat", &json!({"underline": true})).unwrap();
        s.execute("layer.setProps", &json!({"id": bar, "name": "Bar"})).unwrap();
        // A list marker set in an inline graphic's run draws in that run's pattern, so that type object is listed.
        s.execute("shape.ellipse", &json!({"x": 300, "y": 300, "width": 10, "height": 10})).unwrap();
        s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let listed = s.execute("text.create", &json!({"x": 0, "y": 360, "text": ""})).unwrap()["id"].clone();
        s.execute("text.insertInline", &json!({"id": listed, "at": 0, "symbol": "Mark"})).unwrap();
        s.execute("text.setFormat", &json!({"ids": [listed], "list": "bullet"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [listed], "swatch": "Dots"})).unwrap();
        s.execute("layer.setProps", &json!({"id": listed, "name": "Listed"})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(
            i["patternObjects"],
            json!([
                {"id": a, "name": "Both", "patterns": ["Dots"]},
                {"id": b, "name": "<Rectangle>", "patterns": ["Dots"]},
                {"id": t, "name": "Type", "patterns": ["Dots"]},
                {"id": bar, "name": "Bar", "patterns": ["Dots"]},
                {"id": listed, "name": "Listed", "patterns": ["Dots"]},
            ])
        );
        assert_eq!(i["patternNames"], json!(["Dots"]));
        // Objects counts the objects that Pattern Objects lists.
        assert_eq!(i["objects"]["patterns"].as_u64(), Some(5), "{}", i["objects"]);
        s.execute("select.set", &json!({"ids": [d, e, clear, empty, blank, guide, compound, image.0]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert!(i["objects"]["patterns"].is_null() && i["patternObjects"] == json!([]), "{}", i["objects"]);
        let i = s.execute("document.info", &json!({"category": "patterns"})).unwrap();
        assert_eq!((i["sections"][0]["id"].as_str(), i["sections"][0]["title"].as_str()), (Some("patterns"), Some("Pattern Objects")));
        assert_eq!(
            i["sections"][0]["rows"],
            json!([["Both", "Dots"], ["<Rectangle>", "Dots"], ["Type", "Dots"], ["Bar", "Dots"], ["Listed", "Dots"]])
        );
        s.execute("select.set", &json!({"ids": [b]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "patterns"})).unwrap();
        assert_eq!(i["sections"][0]["rows"], json!([["<Rectangle>", "Dots"]]));
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "patterns"})).unwrap();
        assert_eq!((i["sections"][0]["rows"].clone(), i["patternNames"].clone()), (json!([["Type", "Dots"]]), json!(["Dots"])));
        let text = s.execute("document.info", &json!({"category": "patterns", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nPATTERN OBJECTS\nBoth: Dots\n<Rectangle>: Dots\nType: Dots\nBar: Dots\nListed: Dots\n"), "{text}");
        assert!(!text.contains("Unused"), "{text}");
    }

    /// Document Info › Gradient Objects lists each object filled or stroked with a gradient once,
    /// with the gradients it uses (a linked swatch by name, else the gradient's kind), one in a
    /// group and a type object whose characters use a gradient included; a gradient swatch no art
    /// uses adds no row, paint that draws nothing is left out by the rules Pattern Objects follows,
    /// and Objects counts the listed objects. With Selection Only it lists the objects in the
    /// selection, each once, and the report writes the same rows.
    #[test]
    fn info_lists_the_gradient_objects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let ramp = |kind: &str| json!({"kind": kind, "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
        s.execute("swatch.new", &json!({"name": "Ramp", "gradient": ramp("linear")})).unwrap();
        s.execute("swatch.new", &json!({"name": "Spare", "gradient": ramp("radial")})).unwrap();
        let (a, b, c, f) = (square(&mut s, 100.0), square(&mut s, 200.0), square(&mut s, 300.0), square(&mut s, 0.0));
        s.execute("paint.setFill", &json!({"ids": [a], "swatch": "Ramp"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [a], "gradient": ramp("linear")})).unwrap();
        s.execute("layer.setProps", &json!({"id": a, "name": "Both"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [b], "gradient": ramp("radial")})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [f], "gradient": ramp("freeform")})).unwrap();
        s.execute("select.set", &json!({"ids": [b, c]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        // A type object whose characters are filled with the gradient.
        let t = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [t], "swatch": "Ramp"})).unwrap();
        s.execute("layer.setProps", &json!({"id": t, "name": "Type"})).unwrap();
        // A hidden gradient fill and a gradient stroke with no width paint nothing, so neither object is listed.
        let (d, e) = (square(&mut s, 100.0), square(&mut s, 200.0));
        s.execute("paint.setStroke", &json!({"ids": [d], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [d], "swatch": "Ramp"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [d], "index": 0, "visible": false})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [e], "none": true})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [e], "gradient": ramp("linear")})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [e], "index": 1, "weight": 0})).unwrap();
        // Type with no characters, or of only spaces and a line break, paints nothing, and neither
        // does a guide made from a path with a gradient.
        let empty = s.execute("text.create", &json!({"x": 0, "y": 300, "text": ""})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [empty], "swatch": "Ramp"})).unwrap();
        s.execute("appearance.addFill", &json!({"ids": [empty]})).unwrap();
        let blank = s.execute("text.create", &json!({"x": 0, "y": 320, "text": " \n"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [blank], "swatch": "Ramp"})).unwrap();
        let guide = square(&mut s, 300.0);
        s.execute("paint.setFill", &json!({"ids": [guide], "swatch": "Ramp"})).unwrap();
        s.execute("select.set", &json!({"ids": [guide]})).unwrap();
        s.execute("view.guides.make", &json!({})).unwrap();
        // Nor does a compound path's member's own gradient fill, or an image's gradient fill
        // without an effect that gives it a shape.
        let (m1, m2) = (square(&mut s, 320.0), square(&mut s, 340.0));
        s.execute("select.set", &json!({"ids": [m1, m2]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [compound], "color": "#000000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [compound], "none": true})).unwrap();
        let node = |s: &Session, id: &Value| s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().clone();
        let (member, paint) = (node(&s, &compound).children().unwrap()[0].id, node(&s, &a).appearance);
        let pic = square(&mut s, 360.0);
        s.execute("select.set", &json!({"ids": [pic]})).unwrap();
        s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
        let image = s.doc().unwrap().selection.objects[0];
        s.edit("own paint", |d, _| {
            d.node_mut(member).unwrap().appearance = paint.clone();
            d.node_mut(image).unwrap().appearance = paint;
            Ok(())
        })
        .unwrap();
        // Underlined spaces draw a bar in the gradient, so that type object is listed.
        let bar = s.execute("text.create", &json!({"x": 0, "y": 340, "text": "  "})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [bar], "swatch": "Ramp"})).unwrap();
        s.execute("select.set", &json!({"ids": [bar]})).unwrap();
        s.execute("text.setFormat", &json!({"underline": true})).unwrap();
        s.execute("layer.setProps", &json!({"id": bar, "name": "Bar"})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(
            i["gradientObjects"],
            json!([
                {"id": a, "name": "Both", "gradients": ["Ramp", "Linear gradient"], "kinds": [null, "linear"]},
                {"id": b, "name": "<Rectangle>", "gradients": ["Radial gradient"], "kinds": ["radial"]},
                {"id": f, "name": "<Rectangle>", "gradients": ["Freeform gradient"], "kinds": ["freeform"]},
                {"id": t, "name": "Type", "gradients": ["Ramp"], "kinds": [null]},
                {"id": bar, "name": "Bar", "gradients": ["Ramp"], "kinds": [null]},
            ])
        );
        assert_eq!(i["gradientNames"], json!(["Freeform gradient", "Linear gradient", "Radial gradient", "Ramp"]));
        // Objects counts the objects that Gradient Objects lists.
        assert_eq!(i["objects"]["gradients"].as_u64(), Some(5), "{}", i["objects"]);
        s.execute("select.set", &json!({"ids": [d, e, empty, blank, guide, compound, image.0]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert!(i["objects"]["gradients"].is_null() && i["gradientObjects"] == json!([]), "{}", i["objects"]);
        let i = s.execute("document.info", &json!({"category": "gradients"})).unwrap();
        assert_eq!((i["sections"][0]["id"].as_str(), i["sections"][0]["title"].as_str()), (Some("gradients"), Some("Gradient Objects")));
        assert_eq!(
            i["sections"][0]["rows"],
            json!([
                ["Both", "Ramp, Linear gradient"],
                ["<Rectangle>", "Radial gradient"],
                ["<Rectangle>", "Freeform gradient"],
                ["Type", "Ramp"],
                ["Bar", "Ramp"]
            ])
        );
        // A selection that holds the group and the object inside it lists that object once.
        for ids in [json!([group, b]), json!([b, group])] {
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "gradients"})).unwrap();
            assert_eq!(i["sections"][0]["rows"], json!([["<Rectangle>", "Radial gradient"]]), "{ids}");
            assert_eq!(i["objects"]["gradients"].as_u64(), Some(1), "{ids}");
        }
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "gradients"})).unwrap();
        assert_eq!((i["sections"][0]["rows"].clone(), i["gradientNames"].clone()), (json!([["Type", "Ramp"]]), json!(["Ramp"])));
        let text = s.execute("document.info", &json!({"category": "gradients", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(
            text.contains("\nGRADIENT OBJECTS\nBoth: Ramp, Linear gradient\n<Rectangle>: Radial gradient\n<Rectangle>: Freeform gradient\nType: Ramp\nBar: Ramp\n"),
            "{text}"
        );
        assert!(!text.contains("Spare"), "{text}");
    }

    /// Document Info › Spot Color Objects lists each object filled or stroked with a spot color once,
    /// with the spot colors it uses, as a solid color or in a gradient's stops, one in a group and a
    /// type object whose characters use one included. A spot swatch no art uses adds no row; a
    /// process color that looks the same, Registration and a tint of 0 are not spot colors; paint
    /// that draws nothing is left out by the rules Pattern Objects follows; and Objects counts the
    /// listed objects. With Selection Only it lists the objects in the selection, each once, and the
    /// report writes the same rows.
    #[test]
    fn info_lists_the_spot_color_objects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        // An empty document lists none.
        let i = s.execute("document.info", &json!({"category": "spotColors"})).unwrap();
        assert_eq!((i["spotObjects"].clone(), i["spotColorNames"].clone(), i["spotColors"].clone()), (json!([]), json!([]), json!([])));
        assert!(i["objects"]["spots"].is_null() && i["sections"][0]["rows"] == json!([]), "{i}");
        let text = s.execute("document.info", &json!({"category": "spotColors", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nSPOT COLOR OBJECTS\nNone\n"), "{text}");
        let ink = |c: f64| json!({"model": "cmyk", "c": c, "m": 0.5, "y": 0.0, "k": 0.0});
        s.execute("swatch.new", &json!({"name": "Ink", "color": ink(1.0), "spot": true})).unwrap();
        s.execute("swatch.new", &json!({"name": "Gold", "color": ink(0.2), "spot": true})).unwrap();
        s.execute("swatch.new", &json!({"name": "Spare", "color": ink(0.4), "spot": true})).unwrap();
        // A global process color of the same color as Ink.
        s.execute("swatch.new", &json!({"name": "Look", "color": ink(1.0), "global": true})).unwrap();
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let ramp = |a: &str, b: &str| json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000", "swatch": a}, {"offset": 1, "color": "#fff", "swatch": b}]});
        let (a, b, c, f, g, h) =
            (square(&mut s, 0.0), square(&mut s, 20.0), square(&mut s, 40.0), square(&mut s, 60.0), square(&mut s, 80.0), square(&mut s, 100.0));
        s.execute("paint.setFill", &json!({"ids": [a], "swatch": "Ink"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [a], "swatch": "Gold", "tint": 40})).unwrap();
        s.execute("layer.setProps", &json!({"id": a, "name": "Both"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [b], "swatch": "Look"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [b], "swatch": "Ink", "tint": 50})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [c], "swatch": "Ink", "tint": 0})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [f], "gradient": ramp("Gold", "Look")})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [g], "gradient": ramp("Look", "Look")})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [h], "swatch": "[Registration]"})).unwrap();
        for id in [&c, &g, &h] {
            s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
        }
        s.execute("select.set", &json!({"ids": [b, c]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        // A type object whose characters are filled with a spot color.
        let t = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [t], "swatch": "Ink"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [t], "none": true})).unwrap();
        s.execute("layer.setProps", &json!({"id": t, "name": "Type"})).unwrap();
        // A hidden spot fill and a spot stroke with no width paint nothing, so neither object is listed.
        let (d, e) = (square(&mut s, 120.0), square(&mut s, 140.0));
        s.execute("paint.setStroke", &json!({"ids": [d], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [d], "swatch": "Ink"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [d], "index": 0, "visible": false})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [e], "none": true})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [e], "swatch": "Ink"})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [e], "index": 1, "weight": 0})).unwrap();
        // Type with no characters, or of only spaces and a line break, paints nothing, and neither
        // does a guide made from a path with a spot color.
        let empty = s.execute("text.create", &json!({"x": 0, "y": 300, "text": ""})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [empty], "swatch": "Ink"})).unwrap();
        s.execute("appearance.addFill", &json!({"ids": [empty]})).unwrap();
        let blank = s.execute("text.create", &json!({"x": 0, "y": 320, "text": " \n"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [blank], "swatch": "Ink"})).unwrap();
        let guide = square(&mut s, 300.0);
        s.execute("paint.setFill", &json!({"ids": [guide], "swatch": "Ink"})).unwrap();
        s.execute("select.set", &json!({"ids": [guide]})).unwrap();
        s.execute("view.guides.make", &json!({})).unwrap();
        // Nor does a compound path's member's own spot fill, or an image's spot fill without an
        // effect that gives it a shape.
        let (m1, m2) = (square(&mut s, 320.0), square(&mut s, 340.0));
        s.execute("select.set", &json!({"ids": [m1, m2]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [compound], "color": "#000000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [compound], "none": true})).unwrap();
        let node = |s: &Session, id: &Value| s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().clone();
        let (member, paint) = (node(&s, &compound).children().unwrap()[0].id, node(&s, &a).appearance);
        let pic = square(&mut s, 360.0);
        s.execute("select.set", &json!({"ids": [pic]})).unwrap();
        s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
        let image = s.doc().unwrap().selection.objects[0];
        s.edit("own paint", |d, _| {
            d.node_mut(member).unwrap().appearance = paint.clone();
            d.node_mut(image).unwrap().appearance = paint;
            Ok(())
        })
        .unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!(
            i["spotObjects"],
            json!([
                {"id": a, "name": "Both", "spotColors": ["Ink", "Gold"]},
                {"id": b, "name": "<Rectangle>", "spotColors": ["Ink"]},
                {"id": f, "name": "<Rectangle>", "spotColors": ["Gold"]},
                {"id": t, "name": "Type", "spotColors": ["Ink"]},
            ])
        );
        assert_eq!((i["spotColorNames"].clone(), i["spotColors"].clone()), (json!(["Gold", "Ink"]), json!(["Gold", "Ink"])));
        // Objects counts the objects that Spot Color Objects lists.
        assert_eq!(i["objects"]["spots"].as_u64(), Some(4), "{}", i["objects"]);
        let objects = s.execute("document.info", &json!({"category": "objects"})).unwrap()["sections"][0]["rows"].clone();
        assert!(objects.as_array().unwrap().contains(&json!(["Spot Color Objects", "4"])), "{objects}");
        s.execute("select.set", &json!({"ids": [c, g, h, d, e, empty, blank, guide, compound, image.0]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert!(i["objects"]["spots"].is_null() && i["spotObjects"] == json!([]) && i["spotColors"] == json!([]), "{i}");
        let i = s.execute("document.info", &json!({"category": "spotColors"})).unwrap();
        assert_eq!((i["sections"][0]["id"].as_str(), i["sections"][0]["title"].as_str()), (Some("spotColors"), Some("Spot Color Objects")));
        assert_eq!(i["sections"][0]["rows"], json!([["Both", "Ink, Gold"], ["<Rectangle>", "Ink"], ["<Rectangle>", "Gold"], ["Type", "Ink"]]));
        // A selection that holds the group and the object inside it lists that object once.
        for ids in [json!([group, b]), json!([b, group])] {
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "spotColors"})).unwrap();
            assert_eq!(i["sections"][0]["rows"], json!([["<Rectangle>", "Ink"]]), "{ids}");
            assert_eq!((i["objects"]["spots"].as_u64(), i["spotColorNames"].clone()), (Some(1), json!(["Ink"])), "{ids}");
        }
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        let i = s.execute("document.info", &json!({"selectionOnly": true, "category": "spotColors"})).unwrap();
        assert_eq!((i["sections"][0]["rows"].clone(), i["spotColors"].clone()), (json!([["Type", "Ink"]]), json!(["Ink"])));
        let text = s.execute("document.info", &json!({"category": "spotColors", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nSPOT COLOR OBJECTS\nBoth: Ink, Gold\n<Rectangle>: Ink\n<Rectangle>: Gold\nType: Ink\n"), "{text}");
        assert!(!text.contains("Spare") && !text.contains("Look"), "{text}");
    }

    /// Spot Color Objects lists a grayscale image colorized with a spot color, and leaves out a
    /// gradient whose stops are all at an opacity of 0, which draws nothing.
    #[test]
    fn spot_color_objects_take_colorized_images_and_skip_clear_gradients() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ink", "color": {"model": "cmyk", "c": 0, "m": 1, "y": 1, "k": 0}, "spot": true})).unwrap();
        let mut bytes = Vec::new();
        {
            let __dyn: image::DynamicImage = image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap());
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
                .map(|__b| bytes.extend_from_slice(&__b))
        }
        .unwrap();
        let image = s
            .edit("Place", |d, sel| {
                d.images.insert("gray".into(), vectorcraft_doc::ImageBlob::png(bytes));
                let id = d.alloc_id();
                let im = vectorcraft_doc::ImageObject {
                    key: "gray".into(),
                    width: 2,
                    height: 1,
                    xf: Default::default(),
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
                sel.set([id]);
                Ok(id)
            })
            .unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
        assert!(s.doc().unwrap().doc.node(image).unwrap().extras().colorize.is_some());
        let clear = s.execute("shape.rectangle", &json!({"x": 0, "y": 50, "width": 10, "height": 10})).unwrap()["id"].clone();
        let stops =
            json!([{"offset": 0, "color": "#000", "swatch": "Ink", "opacity": 0}, {"offset": 1, "color": "#fff", "swatch": "Ink", "opacity": 0}]);
        s.execute("paint.setFill", &json!({"ids": [clear], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [clear], "none": true})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        let name = s.doc().unwrap().doc.node(image).unwrap().display_name();
        assert_eq!(i["spotObjects"], json!([{"id": image.0, "name": name, "spotColors": ["Ink"]}]), "{i}");
        assert_eq!(i["objects"]["spots"].as_u64(), Some(1), "{}", i["objects"]);
    }

    /// Spot Color Objects leaves out a fill or stroke at an opacity of 0, which prints no ink, and
    /// keeps the object while another of its fills or strokes prints the spot color. Gradient
    /// Objects leaves out a clear gradient fill as well.
    #[test]
    fn spot_color_objects_skip_clear_fills_and_strokes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ink", "color": {"model": "cmyk", "c": 0, "m": 1, "y": 1, "k": 0}, "spot": true})).unwrap();
        let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [rect], "swatch": "Ink"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [rect], "swatch": "Ink"})).unwrap();
        let ramp = s.execute("shape.rectangle", &json!({"x": 50, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let stops = json!([{"offset": 0, "color": "#000", "swatch": "Ink"}, {"offset": 1, "color": "#fff", "swatch": "Ink"}]);
        s.execute("paint.setFill", &json!({"ids": [ramp], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [ramp], "none": true})).unwrap();
        let items = |s: &Session, id: &Value| s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().appearance.items.clone();
        let spots = |s: &mut Session| {
            let i = s.execute("document.info", &json!({})).unwrap();
            let mut ids: Vec<u64> = i["spotObjects"].as_array().unwrap().iter().map(|o| o["id"].as_u64().unwrap()).collect();
            ids.sort_unstable();
            (ids, i["objects"]["spots"].as_u64(), i["objects"]["gradients"].as_u64())
        };
        // The rectangle's fill at an opacity of 0: its stroke still prints the spot color.
        s.execute("select.set", &json!({"ids": [rect]})).unwrap();
        let fill = items(&s, &rect).iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
        s.execute("appearance.setItem", &json!({"index": fill, "opacity": 0})).unwrap();
        assert_eq!(spots(&mut s), (vec![rect.as_u64().unwrap(), ramp.as_u64().unwrap()], Some(2), Some(1)));
        // Every fill and stroke of both objects at an opacity of 0.
        for id in [&rect, &ramp] {
            s.execute("select.set", &json!({"ids": [id]})).unwrap();
            for index in 0..items(&s, id).len() {
                s.execute("appearance.setItem", &json!({"index": index, "opacity": 0})).unwrap();
            }
        }
        assert_eq!(spots(&mut s), (vec![], None, None));
    }

    /// Spot Color Objects leaves out a spot color linked only from gradient stops at an opacity of 0
    /// whose stretches all lead to other stops at an opacity of 0 or have no width, while another
    /// part of the gradient draws: an inner stop, an end stop and a stop at the offset of an opaque
    /// stop. A clear stop next to an opaque stop tints the stretch between them, so it stays listed.
    /// Type whose characters draw such a gradient follows the same rule, with and without Selection
    /// Only, and the report writes the same rows.
    #[test]
    fn spot_color_objects_skip_spot_stops_only_in_clear_stretches() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let ink = |c: f64| json!({"model": "cmyk", "c": c, "m": 0.5, "y": 0.0, "k": 0.0});
        for (k, name) in ["Ink", "Near", "Far", "Edge", "Seam"].into_iter().enumerate() {
            s.execute("swatch.new", &json!({"name": name, "color": ink(0.2 * k as f64), "spot": true})).unwrap();
        }
        let stop = |offset: f64, swatch: Option<&str>, opacity: f64| match swatch {
            Some(sw) => json!({"offset": offset, "color": "#000", "swatch": sw, "opacity": opacity}),
            None => json!({"offset": offset, "color": "#fff", "opacity": opacity}),
        };
        let fill = |s: &mut Session, id: &Value, stops: Value| {
            s.execute("paint.setFill", &json!({"ids": [id], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
            s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
        };
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        // Near borders the opaque Ink stop; Far sits between clear stops; Edge ends the ramp after a
        // clear stop.
        let ramp = square(&mut s, 0.0);
        fill(
            &mut s,
            &ramp,
            json!([stop(0.0, Some("Ink"), 1.0), stop(0.4, Some("Near"), 0.0), stop(0.6, Some("Far"), 0.0), stop(1.0, Some("Edge"), 0.0)]),
        );
        s.execute("layer.setProps", &json!({"id": ramp, "name": "Ramp"})).unwrap();
        // Seam meets the opaque half only at one offset, where nothing between them has width.
        let seam = square(&mut s, 20.0);
        fill(&mut s, &seam, json!([stop(0.0, None, 0.0), stop(0.5, Some("Seam"), 0.0), stop(0.5, None, 1.0), stop(1.0, None, 1.0)]));
        let t = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
        fill(&mut s, &t, json!([stop(0.0, Some("Ink"), 1.0), stop(0.5, None, 0.0), stop(1.0, Some("Far"), 0.0)]));
        s.execute("layer.setProps", &json!({"id": t, "name": "Type"})).unwrap();
        let check = |s: &mut Session, params: Value| {
            let i = s.execute("document.info", &params).unwrap();
            let listed: Vec<(String, Value)> =
                i["spotObjects"].as_array().unwrap().iter().map(|o| (o["name"].as_str().unwrap().to_string(), o["spotColors"].clone())).collect();
            assert_eq!(listed, vec![("Ramp".to_string(), json!(["Ink", "Near"])), ("Type".to_string(), json!(["Ink"]))], "{params}");
            assert_eq!((i["spotColorNames"].clone(), i["objects"]["spots"].as_u64()), (json!(["Ink", "Near"]), Some(2)), "{params}");
            let rows = i["sections"].as_array().unwrap().iter().find(|c| c["id"] == "spotColors").unwrap()["rows"].clone();
            assert_eq!(rows, json!([["Ramp", "Ink, Near"], ["Type", "Ink"]]), "{params}");
        };
        check(&mut s, json!({}));
        s.execute("select.set", &json!({"ids": [ramp, seam, t]})).unwrap();
        check(&mut s, json!({"selectionOnly": true}));
        let text = s.execute("document.info", &json!({"category": "spotColors", "format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nSPOT COLOR OBJECTS\nRamp: Ink, Near\nType: Ink\n"), "{text}");
        assert!(!["Far", "Edge", "Seam"].iter().any(|n| text.contains(n)), "{text}");
    }

    /// Gradient Objects leaves out a gradient whose stops are all at an opacity of 0, linked to a
    /// swatch or not, as a fill, a stroke or the fill of type, with and without Selection Only. The
    /// object stays listed for another gradient that draws, and so does one whose gradient has a stop
    /// above an opacity of 0. A freeform gradient follows its own points when it has them, and one
    /// without points or stops (it paints black) stays listed. Objects counts the listed objects.
    #[test]
    fn gradient_objects_skip_gradients_with_only_clear_stops() {
        use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, GradientStop};
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let stop = |offset: f64, opacity: f64| json!({"offset": offset, "color": "#000", "opacity": opacity});
        let ramp = |kind: &str, first: f64, last: f64| json!({"kind": kind, "stops": [stop(0.0, first), stop(1.0, last)]});
        s.execute("swatch.new", &json!({"name": "Glass", "gradient": ramp("linear", 0.0, 0.0)})).unwrap();
        let mut square = |x: f64, name: &str| {
            let id = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
            s.execute("layer.setProps", &json!({"id": id, "name": name})).unwrap();
            s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
            id
        };
        let [glass, free, both, fade] = [(0.0, "Glass"), (20.0, "Free"), (40.0, "Both"), (60.0, "Fade")].map(|(x, name)| square(x, name));
        let [bare, dots, clear_dots] = [(80.0, "Bare"), (100.0, "Dots"), (120.0, "Clear Dots")].map(|(x, name)| square(x, name));
        s.execute("paint.setFill", &json!({"ids": [glass], "swatch": "Glass"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [free], "gradient": ramp("freeform", 0.0, 0.0)})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [both], "gradient": ramp("linear", 0.0, 0.0)})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [both], "gradient": ramp("radial", 1.0, 1.0)})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [fade], "gradient": ramp("linear", 1.0, 0.0)})).unwrap();
        let clear_type = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [clear_type], "swatch": "Glass"})).unwrap();
        // Freeform gradients without stops, and with a point whose opacity differs from the stops'.
        let freeform = |stops: &[f32], point: Option<f32>| {
            let stop = |&opacity: &f32| GradientStop { opacity, ..GradientStop::new(0.0, Color::BLACK) };
            let mut g = GradientPaint::new(Gradient::new(GradientKind::Freeform, stops.iter().map(stop).collect()));
            g.freeform = point.map(|opacity| Freeform {
                points: vec![FreeformPoint { opacity, ..FreeformPoint::new(craft_geom::Point::ZERO, Color::BLACK) }],
                ..Default::default()
            });
            Paint::Gradient(Box::new(g))
        };
        s.edit("freeform fills", |d, _| {
            for (id, paint) in [(&bare, freeform(&[], None)), (&dots, freeform(&[0.0], Some(1.0))), (&clear_dots, freeform(&[1.0], Some(0.0)))] {
                d.node_mut(NodeId(id.as_u64().unwrap())).unwrap().appearance.set_fill(paint);
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [glass, free, both, fade, bare, dots, clear_dots, clear_type]})).unwrap();
        for selection_only in [false, true] {
            let i = s.execute("document.info", &json!({"selectionOnly": selection_only, "category": "gradients"})).unwrap();
            assert_eq!(
                i["gradientObjects"],
                json!([
                    {"id": both, "name": "Both", "gradients": ["Radial gradient"], "kinds": ["radial"]},
                    {"id": fade, "name": "Fade", "gradients": ["Linear gradient"], "kinds": ["linear"]},
                    {"id": bare, "name": "Bare", "gradients": ["Freeform gradient"], "kinds": ["freeform"]},
                    {"id": dots, "name": "Dots", "gradients": ["Freeform gradient"], "kinds": ["freeform"]},
                ]),
                "selectionOnly {selection_only}"
            );
            assert_eq!(i["gradientNames"], json!(["Freeform gradient", "Linear gradient", "Radial gradient"]), "selectionOnly {selection_only}");
            assert_eq!(i["objects"]["gradients"].as_u64(), Some(4), "selectionOnly {selection_only}: {}", i["objects"]);
            let rows =
                json!([["Both", "Radial gradient"], ["Fade", "Linear gradient"], ["Bare", "Freeform gradient"], ["Dots", "Freeform gradient"]]);
            assert_eq!(i["sections"][0]["rows"], rows, "selectionOnly {selection_only}");
        }
    }

    /// Brushes, Spot Color Objects, Pattern Objects and Gradient Objects leave out a hidden object,
    /// an object at an opacity of 0 and the objects inside a hidden layer or a group at an opacity of
    /// 0, with Selection Only too: their fills, strokes, characters and colorized pixels paint no
    /// color. Objects still counts them.
    #[test]
    fn info_skips_paints_on_hidden_and_clear_objects_and_their_members() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ink", "color": {"model": "cmyk", "c": 0, "m": 1, "y": 1, "k": 0}, "spot": true})).unwrap();
        let square = |s: &mut Session, x: f64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap()
        };
        let tile = square(&mut s, 0.0);
        s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Dots", "edit": false})).unwrap();
        // A patterned square that stays drawn, an object at an opacity of 0 and a hidden one.
        let (shown, clear, hidden) = (square(&mut s, 20.0), square(&mut s, 40.0), square(&mut s, 60.0));
        s.execute("paint.setFill", &json!({"ids": [shown, clear], "swatch": "Dots"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [hidden], "swatch": "Ink"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [shown, clear, hidden], "none": true})).unwrap();
        // A brushed square in a group.
        let (brushed, other) = (square(&mut s, 80.0), square(&mut s, 100.0));
        s.execute("brush.apply", &json!({"ids": [brushed], "name": "Charcoal"})).unwrap();
        s.execute("select.set", &json!({"ids": [brushed, other]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        // Type whose characters are filled with the spot color.
        let word = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [word], "swatch": "Ink"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [word], "none": true})).unwrap();
        // A grayscale image colorized with the spot color.
        let mut bytes = Vec::new();
        {
            let __dyn: image::DynamicImage = image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap());
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
                .map(|__b| bytes.extend_from_slice(&__b))
        }
        .unwrap();
        let image = s
            .edit("Place", |d, sel| {
                d.images.insert("gray".into(), vectorcraft_doc::ImageBlob::png(bytes));
                let id = d.alloc_id();
                let im = vectorcraft_doc::ImageObject {
                    key: "gray".into(),
                    width: 2,
                    height: 1,
                    xf: Default::default(),
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
                sel.set([id]);
                Ok(id)
            })
            .unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
        // A square with a gradient on a layer of its own.
        let layer = s.execute("layer.new", &json!({"name": "Back"})).unwrap()["id"].as_u64().unwrap();
        let ramp = square(&mut s, 120.0);
        s.execute(
            "paint.setFill",
            &json!({"ids": [ramp], "gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]}}),
        )
        .unwrap();
        s.execute("paint.setStroke", &json!({"ids": [ramp], "none": true})).unwrap();
        let listed = |s: &mut Session, p: Value| {
            let i = s.execute("document.info", &p).unwrap();
            let ids = |k: &str| -> Vec<u64> {
                let mut ids: Vec<u64> = i[k].as_array().unwrap().iter().map(|o| o["id"].as_u64().unwrap()).collect();
                ids.sort_unstable();
                ids
            };
            (i["brushNames"].clone(), ids("spotObjects"), ids("patternObjects"), ids("gradientObjects"), i["objects"].clone())
        };
        // Everything drawn: each object is listed.
        let (brushes, spots, patterns, gradients, before) = listed(&mut s, json!({}));
        assert_eq!(brushes, json!(["Charcoal"]));
        // New squares take the new spot color as their fill, the group's members included.
        assert_eq!((spots, patterns, gradients), (vec![hidden, brushed, other, word, image.0], vec![shown, clear], vec![ramp]));
        s.edit("hide", |d, _| {
            d.node_mut(NodeId(clear)).unwrap().opacity = 0.0;
            d.node_mut(NodeId(hidden)).unwrap().visible = false;
            d.node_mut(NodeId(group)).unwrap().opacity = 0.0;
            d.node_mut(NodeId(word)).unwrap().opacity = 0.0;
            d.node_mut(image).unwrap().opacity = 0.0;
            d.node_mut(NodeId(layer)).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        let (brushes, spots, patterns, gradients, after) = listed(&mut s, json!({}));
        assert_eq!((brushes, spots, patterns, gradients), (json!([]), vec![], vec![shown], vec![]));
        // Objects counts the listed objects, and every object as before.
        assert_eq!((after["spots"].clone(), after["patterns"].clone(), after["gradients"].clone()), (Value::Null, json!(1), Value::Null));
        for k in ["paths", "groups", "textObjects", "images"] {
            assert_eq!(after[k], before[k], "{k}: {after}");
        }
        let rows = s.execute("document.info", &json!({"category": "brushes"})).unwrap()["sections"][0]["rows"].clone();
        assert_eq!(rows, json!([]));
        // Selection Only: an object selected inside a group at an opacity of 0 or a hidden layer paints nothing either.
        s.execute("select.set", &json!({"ids": [brushed, ramp]})).unwrap();
        let (brushes, _, _, gradients, after) = listed(&mut s, json!({"selectionOnly": true}));
        assert_eq!((brushes, gradients, after["paths"].clone()), (json!([]), vec![], json!(2)));
        // Drawn again, the group's brush and the layer's gradient are listed.
        s.edit("show", |d, _| {
            d.node_mut(NodeId(group)).unwrap().opacity = 1.0;
            d.node_mut(NodeId(layer)).unwrap().visible = true;
            Ok(())
        })
        .unwrap();
        let (brushes, _, _, gradients, _) = listed(&mut s, json!({"selectionOnly": true}));
        assert_eq!((brushes, gradients), (json!(["Charcoal"]), vec![ramp]));
    }

    /// Document Info › Objects counts an object with a gradient or a pattern on both its fill and
    /// its stroke once, and with Selection Only a selection that holds a group and an object inside
    /// it counts that object once.
    #[test]
    fn info_counts_each_object_once() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let square =
            |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let tile = square(&mut s, 0.0);
        s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Dots", "edit": false})).unwrap();
        let (g, p) = (square(&mut s, 100.0), square(&mut s, 200.0));
        let gradient = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
        s.execute("paint.setFill", &json!({"ids": [g], "gradient": gradient})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [g], "gradient": gradient})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [p], "swatch": "Dots"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [p], "swatch": "Dots"})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!((i["objects"]["gradients"].as_u64(), i["objects"]["patterns"].as_u64()), (Some(1), Some(1)), "{}", i["objects"]);
        // A group of the two squares, selected together with one of them.
        s.execute("select.set", &json!({"ids": [g, p]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        for ids in [json!([group, p]), json!([p, group])] {
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            let i = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
            let o = &i["objects"];
            assert_eq!(
                (o["paths"].as_u64(), o["groups"].as_u64(), o["gradients"].as_u64(), o["patterns"].as_u64()),
                (Some(2), Some(1), Some(1), Some(1)),
                "{ids}: {o}"
            );
            assert!((i["pathLength"].as_f64().unwrap() - 80.0).abs() < 1e-6, "{ids}: {}", i["pathLength"]);
        }
    }

    /// Document Info › Objects counts two objects that share an id (as a damaged file can hold) as
    /// two, in the whole document and in a selected group that holds both.
    #[test]
    fn info_counts_objects_that_share_an_id() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let square = |s: &mut Session, x: f64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap()
        };
        let (a, b) = (square(&mut s, 0.0), square(&mut s, 100.0));
        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [group]})).unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(NodeId(b)).unwrap().id = NodeId(a);
        for p in [json!({}), json!({"selectionOnly": true})] {
            let i = s.execute("document.info", &p).unwrap();
            let o = &i["objects"];
            assert_eq!((o["paths"].as_u64(), o["groups"].as_u64()), (Some(2), Some(1)), "{p}: {o}");
            assert!((i["pathLength"].as_f64().unwrap() - 80.0).abs() < 1e-6, "{p}: {}", i["pathLength"]);
        }
    }

    /// `document.unitId` names the document's units as Preferences › Units does, beside the English
    /// `units`, and `imageObjects` lists the image objects in the order Embedded Images and Linked
    /// Images list them, with the file a linked one shows (null for an embedded one).
    #[test]
    fn info_exposes_ordered_images_and_unit_id() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.edit("Units", |d, _| {
            d.units = vectorcraft_doc::Unit::Millimeters;
            Ok(())
        })
        .unwrap();
        for x in [0.0, 50.0] {
            let r = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 20, "height": 10})).unwrap()["id"].clone();
            s.execute("select.set", &json!({"ids": [r]})).unwrap();
            s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
        }
        let i = s.execute("document.info", &json!({})).unwrap();
        assert_eq!((i["document"]["units"].as_str(), i["document"]["unitId"].as_str()), (Some("Millimeters"), Some("millimeters")));
        let section = |id: &str| i["sections"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap()["rows"].as_array().unwrap().clone();
        assert!(section("document").iter().any(|r| *r == json!(["Units", "Millimeters"])));
        let embedded = section("embeddedImages");
        let objects = i["imageObjects"].as_array().unwrap();
        assert_eq!(objects.len(), 2, "{objects:?}");
        for (o, r) in objects.iter().zip(&embedded) {
            assert_eq!((o["linked"].clone(), o["file"].clone(), o["name"].clone()), (json!(false), Value::Null, r[0].clone()), "{o}");
            let memory = byte_size(o["memoryBytes"].as_u64().unwrap());
            assert_eq!(r[1], format!("{}; {} × {} px; estimated memory {memory}", o["format"].as_str().unwrap(), o["width"], o["height"]));
        }
        assert!(section("linkedImages").is_empty());
    }

    /// An image object to place: (key, MIME type, linked path, width, height, transform).
    type Placed<'a> = (&'a str, &'a str, Option<&'a str>, u32, u32, Affine);

    /// Image objects `images` placed in a new document, with a blob of `100 + n` bytes of type
    /// `mime` for each new key; their ids in order.
    fn images_in(s: &mut Session, images: &[Placed]) -> Vec<NodeId> {
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.edit("Place", |d, _| {
            let mut ids = vec![];
            for (n, (key, mime, link, width, height, xf)) in images.iter().enumerate() {
                if !d.images.contains_key(*key) {
                    d.images.insert((*key).into(), vectorcraft_doc::ImageBlob::new(*mime, vec![0; 100 + n]));
                }
                let id = d.alloc_id();
                let im = vectorcraft_doc::ImageObject {
                    key: (*key).into(),
                    width: *width,
                    height: *height,
                    xf: *xf,
                    link: link.map(vectorcraft_doc::LinkInfo::new),
                    placement: Default::default(),
                    pixels: None,
                };
                d.insert(d.default_layer(), usize::MAX, Node::new(id, NodeKind::Image(Box::new(im))))?;
                ids.push(id);
            }
            Ok(ids)
        })
        .unwrap()
    }

    /// Linked Images gives each linked image's format, size in pixels, resolution at the size it is
    /// placed at and file, and Embedded Images each embedded image's format, size and the memory
    /// its pixels take; `imageObjects` gives the same facts with the bytes the document holds for an
    /// embedded image, the text report writes the same rows, and Selection Only lists the selected
    /// images alone.
    #[test]
    fn image_rows_give_format_resolution_and_memory() {
        let mut s = Session::new();
        let half = Affine::scale(0.5);
        let ids = images_in(
            &mut s,
            &[
                ("a", "image/png", None, 1200, 800, half),
                ("b", "image/jpeg", None, 10, 10, half),
                ("c", "image/x-unheard-of", None, 3, 2, half),
                ("a", "image/png", Some("/art/photo.png"), 1200, 800, Affine::scale(0.48)),
                ("a", "image/png", Some("/art/photo.png"), 1200, 800, Affine::scale(0.24)),
                ("a", "image/png", Some("/art/wide.png"), 1200, 800, Affine::scale_non_uniform(0.5, 1.0)),
                ("a", "image/png", Some("/art/scan.tif"), 1200, 800, half),
                ("a", "image/png", Some("/art/flat.png"), 1200, 800, Affine::scale_non_uniform(0.5, 0.0)),
                // Both pixel axes on one line: neither has length 0, but the image has no area.
                ("a", "image/png", Some("/art/line.png"), 1200, 800, Affine::new([0.5, 0.5, 1.0, 1.0, 0.0, 0.0])),
                ("c", "image/x-unheard-of", Some("/art/odd.qqq"), 3, 2, half),
            ],
        );
        let i = s.execute("document.info", &json!({})).unwrap();
        let rows = |i: &Value, id: &str| -> Vec<(String, String)> {
            let section = i["sections"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone();
            section["rows"].as_array().unwrap().iter().map(|r| (r[0].as_str().unwrap().into(), r[1].as_str().unwrap().into())).collect()
        };
        let embedded = rows(&i, "embeddedImages");
        let values: Vec<&str> = embedded.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(
            values,
            [
                "PNG; 1200 × 800 px; estimated memory 3.7 MiB",
                "JPEG; 10 × 10 px; estimated memory 400 B",
                "Unknown format; 3 × 2 px; estimated memory 24 B"
            ]
        );
        let linked = rows(&i, "linkedImages");
        assert_eq!(
            linked,
            [
                ("photo.png", "PNG; 1200 × 800 px; 150 ppi — /art/photo.png"),
                ("photo.png", "PNG; 1200 × 800 px; 300 ppi — /art/photo.png"),
                ("wide.png", "PNG; 1200 × 800 px; 144 × 72 ppi — /art/wide.png"),
                ("scan.tif", "TIFF; 1200 × 800 px; 144 ppi — /art/scan.tif"),
                ("flat.png", "PNG; 1200 × 800 px; resolution unavailable — /art/flat.png"),
                ("line.png", "PNG; 1200 × 800 px; resolution unavailable — /art/line.png"),
                ("odd.qqq", "Unknown format; 3 × 2 px; 144 ppi — /art/odd.qqq"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
        let objects = i["imageObjects"].as_array().unwrap();
        assert_eq!(objects.len(), 10);
        assert_eq!(
            (objects[0]["format"].clone(), objects[0]["effectivePpi"].clone(), objects[0]["memoryBytes"].clone(), objects[0]["storedBytes"].clone()),
            (json!("PNG"), json!([144.0, 144.0]), json!(1200 * 800 * 4), json!(100))
        );
        assert_eq!((objects[1]["format"].clone(), objects[1]["storedBytes"].clone()), (json!("JPEG"), json!(101)));
        assert_eq!(objects[2]["format"], Value::Null);
        // A linked image gives no memory and no stored bytes: the document holds only its preview.
        assert_eq!((objects[3]["memoryBytes"].clone(), objects[3]["storedBytes"].clone()), (Value::Null, Value::Null));
        let ppi = |o: &Value| -> Vec<f64> { o["effectivePpi"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect() };
        assert_eq!(ppi(&objects[3]).len(), 2, "{}", objects[3]);
        assert!(ppi(&objects[3]).iter().all(|v| (v - 150.0).abs() < 1e-9), "{}", objects[3]);
        assert_eq!(ppi(&objects[5]), [144.0, 72.0]);
        assert_eq!((objects[7]["effectivePpi"].clone(), objects[8]["effectivePpi"].clone()), (Value::Null, Value::Null));
        let text = s.execute("document.info", &json!({"format": "text"})).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.contains("\nphoto.png: PNG; 1200 × 800 px; 150 ppi — /art/photo.png\n"), "{text}");
        assert!(text.contains(": JPEG; 10 × 10 px; estimated memory 400 B\n"), "{text}");
        // Selection Only lists the selected images alone, with the same rows.
        s.execute("select.set", &json!({"ids": [ids[1].0, ids[5].0]})).unwrap();
        let selected = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert_eq!(rows(&selected, "embeddedImages").iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>(), [values[1]]);
        assert_eq!(rows(&selected, "linkedImages"), [linked[2].clone()]);
    }

    /// An image placed at a very small size still has an area, so its row gives a resolution.
    #[test]
    fn a_tiny_placement_still_gives_a_resolution() {
        let mut s = Session::new();
        images_in(&mut s, &[("a", "image/png", Some("/art/huge.png"), 100_000, 100_000, Affine::scale(1e-7))]);
        let i = s.execute("document.info", &json!({})).unwrap();
        let ppi = i["imageObjects"][0]["effectivePpi"].as_array().map(|v| v.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect::<Vec<_>>());
        let ppi = ppi.unwrap_or_default();
        assert!(ppi.len() == 2 && ppi.iter().all(|v| (v / 7.2e8 - 1.0).abs() < 1e-9), "{}", i["imageObjects"][0]);
    }

    /// An image with no pixels across or down has no area, so its row gives no resolution whatever
    /// its transform.
    #[test]
    fn a_zero_pixel_image_has_no_resolution() {
        let mut s = Session::new();
        let half = Affine::scale(0.5);
        images_in(&mut s, &[("a", "image/png", Some("/art/none.png"), 0, 800, half), ("a", "image/png", Some("/art/flat.png"), 1200, 0, half)]);
        let i = s.execute("document.info", &json!({})).unwrap();
        let objects = i["imageObjects"].as_array().cloned().unwrap_or_default();
        assert_eq!(objects.iter().map(|o| o["effectivePpi"].clone()).collect::<Vec<_>>(), [Value::Null, Value::Null], "{objects:?}");
        let text = s.execute("document.info", &json!({"format": "text"})).unwrap()["text"].as_str().unwrap_or_default().to_string();
        assert!(text.contains("none.png: PNG; 0 × 800 px; resolution unavailable — /art/none.png\n"), "{text}");
        assert!(text.contains("flat.png: PNG; 1200 × 0 px; resolution unavailable — /art/flat.png\n"), "{text}");
    }

    /// A number of bytes reads in B below 1 KiB, else in KiB, MiB or GiB to a tenth, and a
    /// resolution to a tenth without a trailing `.0`.
    #[test]
    fn byte_sizes_and_resolutions_read_to_a_tenth() {
        let shown = [0, 1023, 1024, 1536, 1024 * 1024 - 1, 3_840_000, 5 << 30, u64::MAX].map(byte_size);
        assert_eq!(shown, ["0 B", "1023 B", "1 KiB", "1.5 KiB", "1 MiB", "3.7 MiB", "5 GiB", "17179869184 GiB"]);
        assert_eq!([150.0, 72.0 / 0.48, 205.714, 0.04, 0.001].map(ppi_number), ["150", "150", "205.7", "0.04", "0"]);
    }

    /// A `gradientObjects` entry's `kinds` gives the kind of each gradient listed by its kind
    /// rather than by a swatch, and null for a swatch's name, even one that reads like a kind and
    /// one an object's gradient of that kind shares; a type object's characters count as its own.
    #[test]
    fn gradient_kinds_tell_kinds_from_swatch_names() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let ramp = |kind: &str| json!({"kind": kind, "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
        s.execute("swatch.new", &json!({"name": "Radial gradient", "gradient": ramp("linear")})).unwrap();
        let r = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [r], "swatch": "Radial gradient"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [r], "gradient": ramp("conic")})).unwrap();
        let t = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi"})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [t], "gradient": ramp("diamond")})).unwrap();
        // The swatch's name and a radial gradient's kind name are listed once, as the name.
        let both = s.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [both], "swatch": "Radial gradient"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [both], "gradient": ramp("radial")})).unwrap();
        let i = s.execute("document.info", &json!({})).unwrap();
        let entry = |id: &Value| i["gradientObjects"].as_array().unwrap().iter().find(|e| e["id"] == *id).unwrap().clone();
        assert_eq!(
            (entry(&r)["gradients"].clone(), entry(&r)["kinds"].clone()),
            (json!(["Radial gradient", "Conic gradient"]), json!([null, "conic"]))
        );
        assert_eq!((entry(&t)["gradients"].clone(), entry(&t)["kinds"].clone()), (json!(["Diamond gradient"]), json!(["diamond"])));
        assert_eq!((entry(&both)["gradients"].clone(), entry(&both)["kinds"].clone()), (json!(["Radial gradient"]), json!([null])));
    }

    #[test]
    fn pixel_perfect_snaps_edges_and_strokes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let id = s.execute("shape.rectangle", &json!({"x": 10.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap()["id"].as_u64().unwrap();
        s.execute("stroke.set", &json!({"weight": 0.8})).unwrap();
        s.execute("object.makePixelPerfect", &json!({})).unwrap();
        let n = s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone();
        let b = n.geometric_bounds().unwrap();
        // 1 pt (odd) stroke → edges on half pixels, whole-pixel size.
        assert_eq!((b.x0, b.y0, b.width(), b.height()), (10.5, 20.5, 30.0, 10.0));
        assert_eq!(n.appearance.stroke_width(), 1.0);
        s.execute("stroke.set", &json!({"weight": 2})).unwrap();
        s.execute("object.makePixelPerfect", &json!({})).unwrap();
        let b = s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap();
        assert_eq!((b.x0.fract(), b.y0.fract()), (0.0, 0.0));
    }
}
