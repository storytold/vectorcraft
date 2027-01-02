//! Names that art gives for a resource its document does not have: a pasted resource gets another name. Also the
//! random variation of a brush that is pasted under another name.

use serde_json::Map;
use vectorcraft_brush::{seed_name, set_seed_name};
use vectorcraft_doc::TextStyleDef;
use vectorcraft_doc::pattern::pattern_paint;

use super::*;

/// A kind of resource that objects use by name.
struct Kind {
    /// The kind in the `renamed` list of a paste.
    id: &'static str,
    name: &'static str,
    /// Makes an object that uses a new resource `name`, whose look depends on the size.
    make: fn(&mut Session, f64) -> NodeId,
    /// The name that an object gives.
    named: fn(&Node) -> Option<String>,
    /// The names of this kind that a document defines.
    defined: fn(&Document) -> Vec<String>,
    /// Removes the resource, while objects go on naming it.
    delete: fn(&mut Document),
}

fn kinds() -> [Kind; 4] {
    let image = Kind {
        id: "image",
        // The first image that Rasterize makes in a document.
        name: "raster-1",
        make: |s, size| {
            let r = rect(s, 20.0, 20.0, size, size);
            sel(s, &[r]);
            id_of(&s.execute("object.rasterize", &json!({"ppi": 72})).unwrap())
        },
        named: |n| match &n.kind {
            NodeKind::Image(im) => Some(im.key.clone()),
            _ => None,
        },
        defined: |d| d.images.keys().cloned().collect(),
        delete: |d| d.images.clear(),
    };
    let symbol = Kind {
        id: "symbol",
        name: "Mark",
        make: |s, size| {
            let r = rect(s, 20.0, 20.0, size, size);
            sel(s, &[r]);
            id_of(&s.execute("symbol.new", &json!({"name": "Mark"})).unwrap())
        },
        named: |n| match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => Some(symbol.clone()),
            _ => None,
        },
        defined: |d| d.symbols.iter().map(|s| s.name.clone()).collect(),
        delete: |d| d.symbols.clear(),
    };
    let pattern = Kind {
        id: "pattern",
        name: "Dots",
        make: |s, size| {
            dots(s, size, "#ff0000");
            let r = rect(s, 20.0, 20.0, 40.0, 40.0);
            s.execute("paint.setFill", &json!({"ids": [r.0], "swatch": "Dots"})).unwrap();
            r
        },
        named: |n| pattern_of(&n.appearance.fill_paint()).map(str::to_string),
        defined: |d| d.patterns.iter().map(|p| p.name.clone()).collect(),
        delete: |d| {
            d.patterns.clear();
            d.swatches.retain(|w| w.name != "Dots");
        },
    };
    let brush = Kind {
        id: "brush",
        name: "Nib",
        make: |s, size| {
            nib(s, size);
            brushed(s)
        },
        named: |n| n.appearance.stroke()?.brush.clone(),
        defined: nibs,
        delete: |d| {
            let mut library = vectorcraft_brush::library(d);
            library.retain(|b| b.name != "Nib");
            vectorcraft_brush::store(d, &library);
        },
    };
    [image, symbol, pattern, brush]
}

/// A calligraphic brush "Nib" whose strokes are about `size` points wide, each with a random difference.
fn nib(s: &mut Session, size: f64) {
    let params = json!({"size": size, "variation": [0.0, 0.0, size / 2.0], "modes": ["fixed", "fixed", "random"]});
    s.execute("brush.new", &json!({"type": "calligraphic", "name": "Nib", "params": params})).unwrap();
}

/// A rectangle stroked with the brush "Nib".
fn brushed(s: &mut Session) -> NodeId {
    let r = rect(s, 60.0, 60.0, 80.0, 40.0);
    s.execute("brush.apply", &json!({"name": "Nib", "ids": [r.0]})).unwrap();
    r
}

/// The names of the brushes that are "Nib" or a numbered copy of it.
fn nibs(d: &Document) -> Vec<String> {
    vectorcraft_brush::library(d).into_iter().map(|b| b.name).filter(|n| n.starts_with("Nib")).collect()
}

fn paste(s: &mut Session) -> Value {
    s.execute("edit.paste", &json!({})).unwrap()
}

/// An entry of [`renamed`].
fn entry(kind: &str, from: &str, to: &str) -> (String, String, String) {
    (kind.to_string(), from.to_string(), to.to_string())
}

/// An object here names a resource that its document does not have. A pasted resource of that name gets a number, so
/// the object does not show it. Pasting again uses the numbered resource.
#[test]
fn a_pasted_resource_takes_no_name_that_an_object_gives_for_a_missing_one() {
    for k in &kinds() {
        let mut s = session();
        let theirs = (k.make)(&mut s, 10.0);
        copy(&mut s, &[theirs]);
        new_doc(&mut s);
        let ours = (k.make)(&mut s, 30.0);
        (k.delete)(doc_mut(&mut s));
        let numbered = format!("{} 2", k.name);
        for added in [1, 0] {
            let v = paste(&mut s);
            assert_eq!((v["added"].as_u64(), renamed(&v)), (Some(added), vec![entry(k.id, k.name, &numbered)]), "{v}");
            let named = [ids_of(&v)[0], ours].map(|id| (k.named)(&node(&s, id)));
            assert_eq!(named, [Some(numbered.clone()), Some(k.name.to_string())], "{v}");
            assert_eq!((k.defined)(doc(&s)), [&*numbered], "{v}");
        }
    }
}

/// Pasted into the document it was copied from, a resource that was deleted in between comes back under its own name,
/// and the objects that still name it show it again. The same holds when the paste converts the copied colors.
#[test]
fn a_deleted_resource_comes_back_to_its_own_document_under_its_own_name() {
    for k in &kinds() {
        for convert in [false, true] {
            let mut s = session();
            let colored = rect(&mut s, 200.0, 20.0, 40.0, 40.0);
            s.execute("paint.setFill", &json!({"ids": [colored.0], "color": "#b08040"})).unwrap();
            let own = (k.make)(&mut s, 10.0);
            copy(&mut s, &[colored, own]);
            if convert {
                // The document had another RGB profile when the objects were copied.
                s.clipboard.source_profiles.as_mut().unwrap()[0] = vectorcraft_color::cms::WIDE_GAMUT_RGB.into();
            }
            (k.delete)(doc_mut(&mut s));
            let v = s.execute("edit.paste", &json!({"profileMismatch": "convert"})).unwrap();
            assert_eq!(v["renamed"], json!([]), "{}, converted: {convert}", k.id);
            assert_eq!((k.defined)(doc(&s)), [k.name], "converted: {convert}: {v}");
            assert_eq!(fill(&s, ids_of(&v)[0]) != fill(&s, colored), convert, "{}: {v}", k.id);
        }
    }
}

/// An image under the key made from its bytes keeps the key. An object here that gives this key names the same image.
#[test]
fn a_pasted_image_keeps_the_key_made_from_its_bytes() {
    let [image, ..] = kinds();
    let show = |d: &mut Document, id: NodeId, key: &str| {
        let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind else { panic!("not an image") };
        im.key = key.to_string();
    };
    let mut s = session();
    let theirs = (image.make)(&mut s, 10.0);
    let d = doc_mut(&mut s);
    let blob = d.images.remove(image.name).unwrap();
    let key = blob.content_key();
    d.images.insert(key.clone(), blob);
    show(d, theirs, &key);
    copy(&mut s, &[theirs]);
    new_doc(&mut s);
    let ours = (image.make)(&mut s, 30.0);
    let d = doc_mut(&mut s);
    (image.delete)(d);
    show(d, ours, &key);
    let v = paste(&mut s);
    assert_eq!(v["renamed"], json!([]), "{v}");
    assert_eq!((image.named)(&node(&s, ids_of(&v)[0])), Some(key.clone()));
    assert_eq!((image.defined)(doc(&s)), [key]);
}

/// A text style that paints with a missing pattern gives its name too, for the characters it sets and for those of its
/// paragraphs, whether or not type uses the style.
#[test]
fn a_pasted_pattern_takes_no_name_that_a_text_style_gives_for_a_missing_one() {
    let [_, _, pattern, _] = kinds();
    let mut s = session();
    let painted = (pattern.make)(&mut s, 10.0);
    copy(&mut s, &[painted]);
    let dotted = serde_json::to_value(pattern_paint("Dots")).unwrap();
    for (paint, of_paragraphs) in [("fill", false), ("stroke", false), ("fill", true), ("stroke", true)] {
        new_doc(&mut s);
        let attrs = Map::from_iter([(paint.to_string(), dotted.clone())]);
        let d = doc_mut(&mut s);
        if of_paragraphs {
            d.para_styles.push(TextStyleDef { char_attrs: attrs, ..TextStyleDef::new("Patterned", Map::new()) });
        } else {
            d.char_styles.push(TextStyleDef::new("Patterned", attrs));
        }
        let v = paste(&mut s);
        assert_eq!(renamed(&v), [entry("pattern", "Dots", "Dots 2")], "{paint}, of a paragraph style: {of_paragraphs}: {v}");
    }
}

/// Copied art can name a resource that its own document did not have. A pasted resource that gets a number does not get
/// that name either.
#[test]
fn a_pasted_resource_takes_no_name_that_the_copied_art_gives_for_a_missing_one() {
    let [_, _, pattern, _] = kinds();
    let mut s = session();
    let painted = (pattern.make)(&mut s, 10.0);
    let lacking = rect(&mut s, 80.0, 20.0, 40.0, 40.0);
    doc_mut(&mut s).node_mut(lacking).unwrap().appearance.set_fill(pattern_paint("Dots 2"));
    copy(&mut s, &[painted, lacking]);
    new_doc(&mut s);
    dots(&mut s, 30.0, "#0000ff");
    for added in [1, 0] {
        let v = paste(&mut s);
        assert_eq!((v["added"].as_u64(), renamed(&v)), (Some(added), vec![entry("pattern", "Dots", "Dots 3")]), "{v}");
        let named: Vec<Option<String>> = ids_of(&v).into_iter().map(|id| (pattern.named)(&node(&s, id))).collect();
        assert_eq!(named, [Some("Dots 3".to_string()), Some("Dots 2".to_string())], "{v}");
        assert_eq!((pattern.defined)(doc(&s)), ["Dots", "Dots 3"], "{v}");
    }
}

/// A symbol whose type is set in a character style that paints with a pattern whose tile shows the symbol. An object here
/// names a missing symbol of that name, so the symbol gets a number, and the tile of the pattern shows it under the new
/// name. The commands do not make that loop, so the style is edited directly.
#[test]
fn definitions_that_use_each_other_take_no_name_that_an_object_gives_for_a_missing_one() {
    let [_, symbol, pattern, _] = kinds();
    let mut s = session();
    let t = id_of(&s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Tile"})).unwrap());
    s.execute("charStyle.new", &json!({"name": "Accent", "attrs": {"kerning": 40}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Accent", "id": t.0})).unwrap();
    sel(&mut s, &[t]);
    let mark = id_of(&s.execute("symbol.new", &json!({"name": "Mark"})).unwrap());
    s.execute("object.pattern.make", &json!({"name": "Dots", "edit": false, "ids": [mark.0]})).unwrap();
    let accent = doc_mut(&mut s).char_styles.iter_mut().find(|x| x.name == "Accent").unwrap();
    accent.attrs.insert("fill".to_string(), serde_json::to_value(pattern_paint("Dots")).unwrap());
    copy(&mut s, &[mark]);
    new_doc(&mut s);
    let ours = (symbol.make)(&mut s, 30.0);
    (symbol.delete)(doc_mut(&mut s));
    for added in [3, 0] {
        let v = paste(&mut s);
        assert_eq!((v["added"].as_u64(), renamed(&v)), (Some(added), vec![entry("symbol", "Mark", "Mark 2")]), "{v}");
        let named = [ids_of(&v)[0], ours].map(|id| (symbol.named)(&node(&s, id)));
        assert_eq!(named, [Some("Mark 2".to_string()), Some("Mark".to_string())], "{v}");
        let d = doc(&s);
        assert_eq!(((symbol.defined)(d), (pattern.defined)(d)), (vec!["Mark 2".to_string()], vec!["Dots".to_string()]), "{v}");
        let NodeKind::Text(type_in_it) = &d.symbols[0].art.kind else { panic!("the symbol is type") };
        assert_eq!(type_in_it.runs[0].style.style_name.as_deref(), Some("Accent"), "{v}");
        assert_eq!(style_pattern(&s, "Accent").as_deref(), Some("Dots"), "{v}");
        let in_tile: Vec<String> = d.patterns[0].art.iter().filter_map(|n| (symbol.named)(n)).collect();
        assert_eq!(in_tile, ["Mark 2"], "{v}");
    }
}

/// A text style comes in before the pattern it paints with when the tile of the pattern uses the style. The name that
/// the style gives is not one for a missing pattern, so the pattern keeps it.
#[test]
fn a_pattern_keeps_its_name_when_a_style_that_paints_with_it_comes_in_first() {
    let mut s = session();
    let t = type_in_a_loop(&mut s);
    copy(&mut s, &[t]);
    new_doc(&mut s);
    let v = paste(&mut s);
    assert_eq!(v["renamed"], json!([]), "{v}");
    let patterns: Vec<&str> = doc(&s).patterns.iter().map(|p| p.name.as_str()).collect();
    assert_eq!((style_pattern(&s, "Accent").as_deref(), patterns), (Some("Dots"), vec!["Dots"]), "{v}");
}

/// A brush that gets a number keeps its random variation, which starts from the name it had: a stroke pasted in place
/// is drawn as before, also when it is copied on into a third document.
#[test]
fn a_renamed_brush_keeps_its_random_variation() {
    let mut s = session();
    nib(&mut s, 10.0);
    let stroked = brushed(&mut s);
    let before = render(&s);
    copy(&mut s, &[stroked]);
    new_doc(&mut s);
    nib(&mut s, 30.0);
    let v = s.execute("edit.pasteInPlace", &json!({})).unwrap();
    assert_eq!(renamed(&v), [entry("brush", "Nib", "Nib 2")]);
    assert_eq!([seed_name(doc(&s), "Nib"), seed_name(doc(&s), "Nib 2")], ["Nib", "Nib"]);
    assert!(render(&s) == before, "the stroke of the renamed brush differs");
    // Pasted again, the brush is the numbered one.
    let again = paste(&mut s);
    assert_eq!((again["added"].as_u64(), renamed(&again)), (Some(0), renamed(&v)), "{again}");
    assert_eq!(nibs(doc(&s)), ["Nib", "Nib 2"]);

    copy(&mut s, &ids_of(&v));
    new_doc(&mut s);
    let v = s.execute("edit.pasteInPlace", &json!({})).unwrap();
    assert_eq!((v["renamed"].clone(), nibs(doc(&s))), (json!([]), vec!["Nib 2".to_string()]));
    assert_eq!(seed_name(doc(&s), "Nib 2"), "Nib");
    assert!(render(&s) == before, "the stroke of the brush copied on differs");
}

/// A brush here that is equal to the pasted one but varies from another name is another brush. An art brush has no
/// random variation, so it is the same brush.
#[test]
fn a_brush_that_varies_from_another_name_is_another_brush() {
    for (kind, names) in [("calligraphic", vec!["Nib", "Nib 2"]), ("art", vec!["Nib"])] {
        let mut s = session();
        let art = rect(&mut s, 200.0, 200.0, 20.0, 10.0);
        s.execute("brush.new", &json!({"type": kind, "name": "Nib", "ids": [art.0]})).unwrap();
        let stroked = brushed(&mut s);
        copy(&mut s, &[stroked]);
        new_doc(&mut s);
        paste(&mut s);
        assert_eq!(nibs(doc(&s)), ["Nib"], "{kind}");
        set_seed_name(doc_mut(&mut s), "Nib", "Pen");
        for time in 1..=2 {
            let v = paste(&mut s);
            assert_eq!(nibs(doc(&s)), names, "{kind}, paste {time}: {v}");
            assert_eq!(seed_name(doc(&s), "Nib"), "Pen", "{kind}, paste {time}");
        }
    }
}

/// A document can keep the name that a deleted brush varied from. A brush pasted under the name of the deleted one
/// varies from its own.
#[test]
fn a_pasted_brush_does_not_vary_as_a_deleted_one_did() {
    let mut s = session();
    nib(&mut s, 10.0);
    let stroked = brushed(&mut s);
    copy(&mut s, &[stroked]);
    new_doc(&mut s);
    set_seed_name(doc_mut(&mut s), "Nib", "Pen");
    let v = paste(&mut s);
    assert_eq!((nibs(doc(&s)), v["renamed"].clone()), (vec!["Nib".to_string()], json!([])));
    assert_eq!(seed_name(doc(&s), "Nib"), "Nib");
}
