//! The Repeater (Object › Repeat › Repeater, the Repeater panel and tool), driven through
//! `Session::execute`.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeKind, RepeatKind};
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::clip::{id_of, select};
use crate::*;

mod last_settings;
mod plugin_boundary;

include!("support/repeater.rs");

#[test]
fn make_refuses_when_mask_writeback_would_exceed_the_depth_limit() {
    use std::sync::Arc;

    let mut s = session();
    let host = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    // A third object keeps the mask's art a group once the other two are wrapped, so the wrap makes it deeper.
    let art = [rect(&mut s, 0.0, 0.0, 100.0, 100.0), rect(&mut s, 0.0, 0.0, 20.0, 10.0), rect(&mut s, 50.0, 50.0, 5.0, 5.0)];
    s.edit("Make mask", |d, sel| {
        let parts = art.iter().map(|id| d.remove(*id)).collect::<std::result::Result<Vec<_>, _>>()?;
        let mask = vectorcraft_doc::OpacityMask::new(cmd::maskedit::mask_group(parts), true);
        d.node_mut(host).unwrap().extras_mut().mask = Some(Box::new(mask));
        sel.set([host]);
        Ok(())
    })
    .unwrap();
    let stopped = (0..=vectorcraft_doc::MAX_DEPTH).find_map(|_| s.execute("object.group", &json!({})).err());
    let err = stopped.expect("grouping stops at the depth limit");
    assert!(err.to_string().contains(TOO_DEEP), "{err}");

    let editing = s.execute("transparency.editOpacityMask", &json!({"id": host.0})).unwrap();
    let layer = NodeId(editing["layer"].as_u64().unwrap());
    let parts: Vec<NodeId> = s.doc().unwrap().doc.node(layer).unwrap().children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(parts.len(), art.len(), "the editing layer holds the mask's objects");
    select(&mut s, &parts[..2]);
    let before = s.doc().unwrap().doc.clone();
    assert!(!before.too_deep(None), "the document starts within the depth limit");
    assert_eq!(cmd::can_make_repeater(&s).unwrap_err(), TOO_DEEP);
    let err = s.execute("object.repeater.make", &json!({})).unwrap_err();
    assert!(err.to_string().contains(TOO_DEEP), "{err}");
    assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc), "the document is unchanged");
}

/// A backdrop isn't sampled without the memory for the inks of a CMYK image in it, where the white
/// drawn for the image left out would be read, and is once there is memory.
#[test]
fn a_backdrop_is_not_sampled_without_the_memory_for_an_images_inks() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node};

    let mut d = Document::new_with_mode(40.0, 40.0, vectorcraft_doc::ColorMode::Cmyk);
    d.images.insert("inks".into(), ImageBlob::cmyk_tiff(&Inks::new(4, 4, [0, 214, 199, 9].repeat(16)).unwrap()).unwrap());
    let xf = craft_geom::Affine::scale(10.0);
    let im = ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
    let boundary = Node::new(NodeId(70), NodeKind::Image(Box::new(im)));
    let sample = || crate::cmd::repeater::sample_backdrop(&d, &boundary);
    let e = with_image_room(1, sample).unwrap_err().to_string();
    assert!(e.contains("there isn't enough memory for the inks of a CMYK image in the art"), "{e}");
    assert!(sample().unwrap().is_some(), "the image's colors");
}

/// A Repeater in an opacity mask that objects of a layer share is sampled once for all of them, and so is one that
/// objects of a pattern share. They go on sharing the mask.
#[test]
fn the_backdrop_refresh_keeps_opacity_masks_shared() {
    use std::collections::HashSet;
    use std::sync::Arc;
    use vectorcraft_doc::repeater::BackdropMode;
    use vectorcraft_doc::{Appearance, Document, Node, OpacityMask, PatternDef, RepeatSpec};

    let square = |id| {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        Arc::new(Node::path(NodeId(id), path, Appearance::default_art()))
    };
    let mut repeat = RepeatSpec::repeater(vec![square(100)], square(101));
    let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
    grid.backdrop.colorizer = BackdropMode::BackdropContent;
    let mask = OpacityMask::new(Node::new(NodeId(102), NodeKind::Repeat(repeat)), true);
    let masked = |id| Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone())));

    let before = Document::new(100.0, 100.0);
    let mut doc = before.clone();
    for id in 200..203 {
        doc.insert(doc.default_layer(), 0, masked(id)).unwrap();
    }
    doc.patterns.push(PatternDef::new("Marks", vec![Arc::new(masked(210)), Arc::new(masked(211))]));
    let tile = doc.patterns.len() - 1;
    let mut doc = Arc::new(doc);
    let mut wrap = cmd::textwrap::WrapRefreshBudget::new();
    let refreshed = cmd::repeater::refresh_backdrops(&before, &mut doc, &HashSet::new(), &mut wrap, None).unwrap();
    assert!(refreshed.is_some());

    let layer: Vec<_> = doc.layers.iter().filter_map(|l| l.children()).flatten().collect();
    for (objects, count) in [(layer, 3), (doc.patterns[tile].art.iter().collect(), 2)] {
        let arts: Vec<_> = objects.iter().filter_map(|n| n.extras().mask.as_deref()).map(|m| &m.art).collect();
        assert_eq!(arts.iter().filter(|art| Arc::ptr_eq(art, arts[0])).count(), count);
        let NodeKind::Repeat(repeat) = &arts[0].kind else { panic!("expected a Repeater") };
        let RepeatKind::Repeater(grid) = &repeat.kind else { panic!("expected a Repeater") };
        assert!(grid.backdrop.sample.is_some());
    }
}

#[test]
fn the_backdrop_refresh_opens_only_the_changed_layer_of_shapes() {
    let mut s = session();
    let ids: Vec<_> = (0..20).map(|i| rect(&mut s, f64::from(i) * 4.0, 0.0, 3.0, 3.0)).collect();
    let visits = crate::cmd::repeater::backdrop_visits();
    s.execute("paint.setFill", &json!({"ids": [ids[10].0], "color": "#ff0000"})).unwrap();
    assert!(crate::cmd::repeater::backdrop_visits() <= visits + 1, "at most the changed layer is opened, not its shapes");
    let visits = crate::cmd::repeater::backdrop_visits();
    // Removing the first object shifts every sibling after it.
    let maps = crate::cmd::repeater::matching_id_maps();
    s.execute("edit.clear", &json!({"ids": [ids[0].0]})).unwrap();
    assert!(crate::cmd::repeater::backdrop_visits() <= visits + 1, "shifted shapes are not opened either");
    assert_eq!(crate::cmd::repeater::matching_id_maps(), maps, "shifted shapes need no id map");
}

#[test]
fn the_backdrop_refresh_passes_over_groups_the_edit_kept() {
    let mut s = session();
    for i in 0..5 {
        let x = f64::from(i) * 10.0;
        let pair = [rect(&mut s, x, 0.0, 3.0, 3.0), rect(&mut s, x + 4.0, 0.0, 3.0, 3.0)];
        select(&mut s, &pair);
        s.execute("object.group", &json!({})).unwrap();
    }
    let loose = rect(&mut s, 0.0, 50.0, 3.0, 3.0);
    let visits = crate::cmd::repeater::backdrop_visits();
    s.execute("paint.setFill", &json!({"ids": [loose.0], "color": "#ff0000"})).unwrap();
    assert!(crate::cmd::repeater::backdrop_visits() <= visits + 1, "at most the changed layer is opened, not the unchanged groups");
}
