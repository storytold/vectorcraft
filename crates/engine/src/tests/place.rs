//! File → Place (`file.place`, `file.place.info`, `image.info`) and the place cursor
//! (`file.place.queue` and the `place` tool).

use std::sync::Arc;

use craft_geom::{Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Knockout, Node, NodeKind};

use crate::*;

include!("support/place.rs");

/// `image.info` reads a PNG's colour mode from its header without decoding its pixels: a grayscale
/// PNG whose compressed pixel data is unreadable still says Grayscale. The Control bar asks again
/// after every step of a drag, so a decode there redid a large image's whole decode each step.
#[test]
fn image_color_mode_reads_the_header_without_decoding_the_pixels() {
    let raw: Vec<u8> = (0..64u32 * 64).map(|i| (i * 7 % 251) as u8).collect();
    let gray = craft_image_codecs::Image::from_raw(64, 64, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, raw).unwrap();
    let mut png = craft_image_codecs::encode(&gray, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    assert_eq!(cmd::place::color_mode(&png), "Grayscale");
    // Each IDAT chunk's data zeroed (an invalid zlib stream) under a correct CRC.
    let mut at = 8;
    let mut idat = 0;
    while at + 12 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        if &png[at + 4..at + 8] == b"IDAT" {
            png[at + 8..at + 8 + len].fill(0);
            let crc = crc32fast::hash(&png[at + 4..at + 8 + len]);
            png[at + 8 + len..at + 12 + len].copy_from_slice(&crc.to_be_bytes());
            idat += 1;
        }
        at += 12 + len;
    }
    assert!(idat > 0, "the PNG has pixel data");
    assert!(craft_image_codecs::decode(&png).is_err(), "the pixels no longer decode");
    assert_eq!(cmd::place::color_mode(&png), "Grayscale", "the header alone gives the colour mode");
}

/// The colour mode read from a file's header is the one its decoded pixels have, in every format
/// and channel layout the codecs write.
#[test]
fn image_color_mode_from_the_header_matches_the_decoded_pixels() {
    use craft_image_codecs::{ChannelLayout as L, Format as F};
    let decoded = |bytes: &[u8]| match craft_image_codecs::decode(bytes).map(|i| i.layout()) {
        Ok(L::Gray | L::GrayA) => "Grayscale",
        Ok(L::Cmyk | L::CmykA) => "CMYK",
        Ok(_) => "RGB",
        Err(e) => panic!("the written file decodes: {e}"),
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut checked = 0;
    for format in [F::Png, F::Jpeg, F::Tiff, F::Gif, F::Bmp, F::WebP] {
        for layout in [L::Gray, L::GrayA, L::Rgb, L::Rgba, L::Cmyk] {
            let n = 16 * 16 * layout.channels();
            let raw: Vec<u8> = (0..n).map(|i| (i * 13 % 256) as u8).collect();
            let img = craft_image_codecs::Image::from_raw(16, 16, layout, craft_image_codecs::SampleType::U8, raw).unwrap();
            let Ok(bytes) = craft_image_codecs::encode(&img, format, &craft_image_codecs::EncodeOptions::default()) else { continue };
            let want = decoded(&bytes);
            assert_eq!(cmd::place::color_mode(&bytes), want, "{format:?} written from {layout:?}");
            seen.insert(want);
            checked += 1;
        }
    }
    assert!(checked >= 12, "{checked} files written");
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), ["CMYK", "Grayscale", "RGB"]);
}

/// A command that keeps the preview that made the group and then panics brings the preview back. When
/// the next preview fails and the interaction ends with nothing to keep, the group is gone: a file
/// read for it goes nowhere, even when a new group has its id.
#[test]
fn a_file_read_for_a_parent_whose_kept_preview_was_rolled_back_is_not_placed() {
    let mut s = session();
    s.begin_interaction("Group").unwrap();
    let parent = s.preview("object.newGroup", &json!({})).unwrap()["id"].clone();
    let read = read_for(&mut s, &parent);
    let r = s.run_guarded("test.panic", |s| {
        s.commit_interaction()?;
        s.run_nested(|_| panic!("boom"))
    });
    assert!(matches!(r, Err(crate::EngineError::Internal { .. })), "the panic is returned as an internal error");
    assert!(s.in_interaction(), "the preview is back");
    assert!(s.preview("unknown.command", &json!({})).is_err(), "an unknown preview command returns an error");
    s.commit_interaction().unwrap();
    assert_eq!(s.execute("object.newGroup", &json!({})).unwrap()["id"], parent, "the next group takes the id");
    let before = snapshot(&s);
    let err = s.place_read(read).unwrap_err();
    assert!(err.to_string().contains("the id may name another layer or group"), "{err}");
    assert!(snapshot(&s) == before, "nothing placed, selected or journaled");
}

/// A command that draws and then panics puts the preview that made the group back as it was: a file read
/// for the group goes into it once the preview is kept, and nowhere when another preview replaced it.
#[test]
fn a_file_read_for_a_previewed_parent_goes_into_it_after_a_command_panicked() {
    for replaced in [false, true] {
        let mut s = session();
        s.begin_interaction("Group").unwrap();
        let parent = s.preview("object.newGroup", &json!({})).unwrap()["id"].clone();
        let read = read_for(&mut s, &parent);
        let (rollbacks, shown) = (s.doc().unwrap().rollbacks, s.doc().unwrap().doc.clone());
        let r = s.run_guarded("test.panic", |s| {
            s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 10, "height": 10}))?;
            panic!("boom")
        });
        assert!(matches!(r, Err(crate::EngineError::Internal { .. })), "the panic is returned as an internal error");
        let st = s.doc().unwrap();
        assert_eq!(st.rollbacks, rollbacks + 1, "the rectangle was taken back");
        assert!(Arc::ptr_eq(&st.doc, &shown), "the same preview is on show again");
        if replaced {
            assert_eq!(s.preview("object.newGroup", &json!({})).unwrap()["id"], parent, "the next preview's group takes the id");
        }
        s.commit_interaction().unwrap();
        if replaced {
            let before = snapshot(&s);
            let err = s.place_read(read).unwrap_err();
            assert!(err.to_string().contains("the id may name another layer or group"), "{err}");
            assert!(snapshot(&s) == before, "nothing placed, selected or journaled");
        } else {
            let placed = s.place_read(read).unwrap()["ids"][0].clone();
            assert_eq!(node(&s, &parent).children().unwrap().last().map(|n| json!(n.id.0)), Some(placed));
        }
    }
}

/// A command from outside a tool's drag that puts the drag's preview back, keeps it and then panics takes
/// the group the preview made away again: a file read for it goes nowhere, even when a new group has its id.
#[test]
fn a_file_read_for_a_parent_whose_set_aside_preview_was_kept_and_rolled_back_is_not_placed() {
    let mut s = session();
    s.begin_interaction("Group").unwrap();
    s.active_mut().unwrap().interaction.as_mut().unwrap().tool = true;
    let parent = s.preview("object.newGroup", &json!({})).unwrap()["id"].clone();
    let read = read_for(&mut s, &parent);
    let r = s.outside_interaction("test.panic", &json!({}), |s| {
        s.run_guarded("test.panic", |s| {
            s.put_back_interaction();
            s.commit_interaction()?;
            s.run_nested(|_| panic!("boom"))
        })
    });
    assert!(matches!(r, Err(crate::EngineError::Internal { .. })), "the panic is returned as an internal error");
    assert!(!s.in_interaction(), "the command kept the preview before it panicked");
    assert_eq!(s.execute("object.newGroup", &json!({})).unwrap()["id"], parent, "the next group takes the id");
    let before = snapshot(&s);
    let err = s.place_read(read).unwrap_err();
    assert!(err.to_string().contains("the id may name another layer or group"), "{err}");
    assert!(snapshot(&s) == before, "nothing placed, selected or journaled");
}

/// A group made in a step of its own while a symbol is edited, in another layer, stays when symbol
/// editing ends, and when it is entered again and left with no change: a file read for it goes into it.
#[test]
fn a_file_read_for_a_parent_goes_into_it_after_a_later_symbol_editing_is_left() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].clone();
    let outside = json!({"parent": s.doc().unwrap().doc.default_layer().unwrap().0});
    s.execute("symbol.edit", &json!({"id": instance})).unwrap();
    let parent = s.execute("object.newGroup", &outside).unwrap()["id"].clone();
    let read = read_for(&mut s, &parent);
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let taken_back = s.doc().unwrap().symbol_entries_taken_back.len();
    s.execute("symbol.edit", &json!({"id": instance})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().symbol_entries_taken_back.len(), taken_back + 1, "the second entry is taken back");
    let placed = s.place_read(read).unwrap()["ids"][0].clone();
    assert_eq!(node(&s, &parent).children().unwrap().last().map(|n| json!(n.id.0)), Some(placed));
}

/// A file can hold a group whose id is past every id that new nodes get. Entering symbol editing and
/// leaving it with no change frees only the ids that entering took: a file read for that group goes
/// into it.
#[test]
fn a_file_read_for_a_parent_with_an_id_past_the_new_ones_goes_into_it_after_symbol_editing_is_left() {
    let mut s = session();
    let st = s.active_mut().unwrap();
    let layer = st.doc.default_layer();
    let past = NodeId((1 << 62) + 1);
    let group = Node::new(past, NodeKind::Group { children: vec![], clip: false });
    Arc::make_mut(&mut st.doc).insert(layer, usize::MAX, group).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].clone();
    let parent = json!(past.0);
    let read = read_for(&mut s, &parent);
    assert!(s.doc().unwrap().doc.peek_next_id() < past.0, "new nodes get lower ids");
    let taken_back = s.doc().unwrap().symbol_entries_taken_back.len();
    s.execute("symbol.edit", &json!({"id": instance})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().symbol_entries_taken_back.len(), taken_back + 1, "the entry is taken back");
    let placed = s.place_read(read).unwrap()["ids"][0].clone();
    assert_eq!(node(&s, &parent).children().unwrap().last().map(|n| json!(n.id.0)), Some(placed));
}

/// A command from outside a tool's drag that changes nothing sets the drag's preview aside and puts it
/// back as it was, before and after a file is read for the group the preview made: the file goes into
/// the group once the preview is kept, and nowhere when another preview replaced it.
#[test]
fn a_file_read_for_a_previewed_parent_goes_into_it_after_the_preview_was_set_aside() {
    for replaced in [false, true] {
        let mut s = session();
        s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
        s.begin_interaction("Group").unwrap();
        s.active_mut().unwrap().interaction.as_mut().unwrap().tool = true;
        let parent = s.preview("object.newGroup", &json!({})).unwrap()["id"].clone();
        let set_aside = |s: &mut Session| {
            let (rollbacks, shown) = (s.doc().unwrap().rollbacks, s.doc().unwrap().doc.clone());
            s.execute("css.export", &json!({"scope": "all", "unnamed": true})).unwrap();
            let st = s.doc().unwrap();
            assert_eq!(st.rollbacks, rollbacks + 1, "the export set the preview aside");
            assert!(Arc::ptr_eq(&st.doc, &shown), "the same preview is on show again");
        };
        set_aside(&mut s);
        let read = read_for(&mut s, &parent);
        set_aside(&mut s);
        if replaced {
            assert_eq!(s.preview("object.newGroup", &json!({})).unwrap()["id"], parent, "the next preview's group takes the id");
        }
        s.commit_interaction().unwrap();
        if replaced {
            let before = snapshot(&s);
            let err = s.place_read(read).unwrap_err();
            assert!(err.to_string().contains("the id may name another layer or group"), "{err}");
            assert!(snapshot(&s) == before, "nothing placed, selected or journaled");
        } else {
            let placed = s.place_read(read).unwrap()["ids"][0].clone();
            assert_eq!(node(&s, &parent).children().unwrap().last().map(|n| json!(n.id.0)), Some(placed));
        }
    }
}

/// A linked image keeps the preview its file was read with ([`cmd::place::PlaceJob::read`] makes
/// it), so placing the read file does not decode the image again; an embedded image has none.
#[test]
fn a_linked_image_keeps_the_preview_made_when_its_file_was_read() {
    let blob = vectorcraft_doc::ImageBlob::new("image/png", png(600, 300, [9, 9, 9, 255], None)).with_proxy();
    let made = blob.proxy.clone().unwrap();
    let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
    cmd::links::store_image(&mut d, "linked", blob.clone(), true);
    assert!(d.images["linked"].proxy.as_ref().is_some_and(|p| Arc::ptr_eq(p, &made)), "the preview it was read with");
    cmd::links::store_image(&mut d, "embedded", blob, false);
    assert!(d.images["embedded"].proxy.is_none());
}

/// Keeping an image's pixels decodes nothing: a linked image read without a preview keeps none,
/// and pixels already in the document take the preview the file was read with.
#[test]
fn keeping_an_image_decodes_nothing() {
    let bytes = png(600, 300, [9, 9, 9, 255], None);
    let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
    cmd::links::store_image(&mut d, "k", vectorcraft_doc::ImageBlob::new("image/png", bytes.clone()), true);
    assert!(d.images["k"].proxy.is_none(), "no preview is made here");
    let read = vectorcraft_doc::ImageBlob::new("image/png", bytes).with_proxy();
    let made = read.proxy.clone().unwrap();
    cmd::links::store_image(&mut d, "k", read, true);
    assert!(d.images["k"].proxy.as_ref().is_some_and(|p| Arc::ptr_eq(p, &made)), "the preview it was read with");
}

/// The group that takes the place of a knockout layer adds a level: art that was as deep as a
/// document allows is merged to fit, with a warning, so that it can still be pasted.
/// `clipboard.importSvg` lists the warning. Import leaves out paths without paint, and a group that
/// takes the layer's setting is part of the layer's group, so the path is painted and the groups
/// have Knockout off.
#[test]
fn grouping_a_knockout_layer_keeps_its_art_within_the_depth_limit() {
    let mut d = Document::new(100.0, 100.0);
    let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), look);
    for i in 0..vectorcraft_doc::MAX_DEPTH - 2 {
        art = Node::group(d.alloc_id(), vec![art.into()]);
        art.name = Some(format!("Group {i}"));
        art.knockout = Knockout::Off;
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, art).unwrap();
    Arc::make_mut(&mut d.layers[0]).knockout = Knockout::On;
    assert!(!d.too_deep(None), "as deep as allowed");
    let native = vectorcraft_format::save(&d, false);
    let opts = vectorcraft_svg::ExportOptions { preserve_editing: true, ..Default::default() };
    let svg = vectorcraft_svg::export_full(&d, &opts, Some(&native)).svg;
    let mut warnings = vec![];
    crate::cmd::place::group_styled_layers(&mut d, false, &mut warnings);
    assert!(!d.too_deep(None));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let [group] = d.layers[0].children().unwrap().as_slice() else { panic!("one group") };
    assert!(matches!(group.kind, NodeKind::Group { clip: false, .. }) && group.knockout == Knockout::On, "{group:?}");

    let mut s = session();
    let loaded = s.execute("clipboard.importSvg", &json!({"svg": svg})).unwrap();
    assert_eq!(loaded, json!({"count": 1, "warnings": warnings}));
    s.execute("edit.pasteInPlace", &json!({})).unwrap();
    let pasted = &s.doc().unwrap().doc;
    let (mut knockouts, mut paths) = (0, 0);
    pasted.walk(|n| {
        knockouts += usize::from(n.knockout == Knockout::On);
        paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
    });
    assert_eq!((knockouts, paths), (1, 1));
    assert!(!pasted.too_deep(None));
}

/// The objects of a layer arrive without the layer's lock and setting to show, and pasting takes those
/// of hidden layers too: so does the group that takes the place of a knockout layer. Place leaves a
/// hidden layer out, so its objects stay as they are.
#[test]
fn the_group_of_a_hidden_or_locked_knockout_layer_arrives_as_other_objects_do() {
    for (visible, placed, grouped) in [(true, true, true), (true, false, true), (false, true, false), (false, false, true)] {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        for inset in [10.0, 25.0] {
            let path = shapes::rectangle(Rect::new(inset, inset, 100.0 - inset, 100.0 - inset));
            let n = Node::path(d.alloc_id(), path, Appearance::default());
            d.insert(Some(layer), usize::MAX, n).unwrap();
        }
        let l = Arc::make_mut(&mut d.layers[0]);
        (l.knockout, l.visible, l.locked) = (Knockout::On, visible, true);
        crate::cmd::place::group_styled_layers(&mut d, placed, &mut vec![]);
        let art: Vec<_> = d.layers[0].children().unwrap().iter().map(|n| (n.knockout, n.visible, n.locked)).collect();
        let want = if grouped { vec![(Knockout::On, true, false)] } else { vec![(Knockout::Neutral, true, false); 2] };
        assert_eq!(art, want, "visible {visible}, placed {placed}");
    }
}

/// The objects of a layer that links to a URL arrive in one group with the link, pasted or placed, also
/// when the layer knocks out. Those of the layer below it have no link.
#[test]
fn a_linked_layer_arrives_as_one_group_with_its_link() {
    const URL: &str = "https://example.com/layer";
    for knockout in [Knockout::Neutral, Knockout::On] {
        let mut d = Document::new(100.0, 100.0);
        d.add_layer(Some("Linked"));
        for layer in [d.layers[0].id, d.layers[1].id] {
            for x in [10.0, 40.0] {
                let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
                let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), look);
                d.insert(Some(layer), usize::MAX, n).unwrap();
            }
        }
        let linked = Arc::make_mut(&mut d.layers[1]);
        linked.knockout = knockout;
        linked.edit_attrs(|a| a.url = URL.into());
        let svg = vectorcraft_svg::export(&d, &vectorcraft_svg::ExportOptions::default());

        let mut pasted = session();
        pasted.execute("clipboard.importSvg", &json!({ "svg": svg })).unwrap();
        pasted.execute("edit.pasteInPlace", &json!({})).unwrap();
        let mut placed = session();
        placed.execute("file.place", &file("linked.svg", svg.as_bytes())).unwrap();
        for (how, s) in [("pasted", pasted), ("placed", placed)] {
            let mut links = vec![];
            s.doc().unwrap().doc.walk(|n| links.extend(n.url().map(|url| (url.to_string(), n.knockout, n.children().map(|c| c.len())))));
            assert_eq!(links, [(URL.to_string(), knockout, Some(2))], "{how}, knockout {knockout:?}: {svg}");
        }
    }
}
