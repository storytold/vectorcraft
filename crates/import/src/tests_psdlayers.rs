//! The layers of PSD and PSB files: merges, knockouts, masks and inks within the memory allowed for
//! one image, layer comps, vector masks, and damaged files read without a panic.

use super::psdcomps::LayerComp as PsdLayerComp;
use super::psdsource::{Part, PsdSource};
use super::*;
use craft_psd::path::{PsdKnot, PsdSubpath, VectorMaskBlock};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::source::{Chunks, SPARE_MEMORY, SourceError, with_free};
use vectorcraft_doc::{Node, NodeKind};

include!("../../engine/src/tests/support/cmd/fileio/tests_psdlayers_readers.rs");
include!("../../engine/src/tests/support/cmd/fileio/tests_psdlayers_import.rs");

/// A merge whose canvases would need more memory than allowed leaves the layer in the Normal mode,
/// with a warning.
#[test]
fn a_merge_past_the_memory_allowed_leaves_the_layer_normal() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [layer("Bottom", [0, 0, 2, 2], [100, 50, 0, 255]), L { blend: b"lddg", ..layer("Dodge", [2, 2, 4, 4], [100, 100, 100, 255]) }];
    let f = file(4, 4, &layers, 8, false, false);
    // Each 2 × 2 layer fits 128 bytes (16 a pixel), and so does the first canvas of the merge with
    // the layer beside it; the 4 × 4 canvas of both doesn't.
    let (doc, warnings) = psdlayers::import(&f, false, 128, cms).unwrap().unwrap();
    let got: Vec<(&str, BlendMode)> = doc.layers.iter().map(|l| (name(l), l.blend)).collect();
    assert_eq!(got, [("Bottom", BlendMode::Normal), ("Dodge", BlendMode::Normal)]);
    assert_eq!(warnings, ["1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed"]);
    // With room for it, the merge is made.
    let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Bottom + Dodge"]);
    // A merge onto a canvas that already covers the layer holds both: two 4 × 4 canvases take 512
    // bytes, past 300, although the canvas of the two 1 × 1 layers below fits (288 bytes).
    let layers = [
        layer("Bottom", [0, 0, 1, 1], [100, 50, 0, 255]),
        layer("Corner", [3, 3, 4, 4], [0, 50, 100, 255]),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 4, 4], [100, 100, 100, 255]) },
    ];
    let f = file(4, 4, &layers, 8, false, false);
    let (doc, warnings) = psdlayers::import(&f, false, 300, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Bottom", "Corner", "Dodge"]);
    assert_eq!(warnings, ["1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed"]);
    let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Bottom + Corner + Dodge"]);
    // A group below whose layers each fit, but whose canvas (4 × 4 with both 1 × 1 layers held, 288
    // bytes) doesn't fit 100: the layers stay, and the layer comes in Normal.
    let layers = [
        group_end(),
        layer("Left", [0, 0, 1, 1], [100, 50, 0, 255]),
        layer("Right", [3, 3, 4, 4], [0, 50, 100, 255]),
        group("Pair", b"norm"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [100, 100, 100, 255]) },
    ];
    let f = file(4, 4, &layers, 8, false, false);
    let (doc, warnings) = psdlayers::import(&f, false, 100, cms).unwrap().unwrap();
    let got: Vec<(&str, BlendMode)> = doc.layers.iter().map(|l| (name(l), l.blend)).collect();
    assert_eq!(got, [("Pair", BlendMode::Normal), ("Dodge", BlendMode::Normal)]);
    assert_eq!(doc.layers[0].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Left", "Right"]);
    assert_eq!(warnings, ["1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed"]);
    let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Pair + Dodge"]);
    // A layer below whose pixels fit (128 bytes) but whose canvas (16 bytes a pixel, 256) doesn't
    // fit 200: the same.
    let layers = [layer("Big", [0, 0, 4, 4], [100, 50, 0, 255]), L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [100, 100, 100, 255]) }];
    let f = file(4, 4, &layers, 8, false, false);
    let (doc, warnings) = psdlayers::import(&f, false, 200, cms).unwrap().unwrap();
    let got: Vec<(&str, BlendMode)> = doc.layers.iter().map(|l| (name(l), l.blend)).collect();
    assert_eq!(got, [("Big", BlendMode::Normal), ("Dodge", BlendMode::Normal)]);
    assert_eq!(warnings, ["1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed"]);
    // A clipped layer whose merge doesn't fit (the base's canvas and its transparency, 20 bytes a
    // pixel, beside the clipped layer's canvas, 16: 576 bytes, past 300) comes in unclipped.
    let layers = [layer("Base", [0, 0, 4, 4], [255, 0, 0, 255]), L { clipped: true, ..layer("Clipped", [0, 0, 4, 4], [0, 0, 255, 255]) }];
    let f = file(4, 4, &layers, 8, false, false);
    let (doc, warnings) = psdlayers::import(&f, false, 300, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Base", "Clipped"]);
    assert_eq!(warnings, ["1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed"]);
    let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Base + Clipped"]);
}

/// A merge that can't be made counts nothing that the merges inside it counted: here the merge
/// in a group at half opacity fails inside the outer merge's attempt (the copy of what is below the
/// group takes the room) and succeeds when the group comes in.
#[test]
fn a_merge_that_cant_be_made_counts_only_itself() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [
        layer("Under", [0, 0, 2, 2], [100, 50, 0, 255]),
        group_end(),
        layer("Inner", [0, 0, 2, 2], [10, 10, 10, 255]),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 2, 2], [20, 20, 20, 255]) },
        L { opacity: 128, ..group("Pass", b"pass") },
        L { blend: b"diss", ..layer("Top", [0, 0, 2, 2], [0, 0, 0, 255]) },
    ];
    let (doc, warnings) = psdlayers::import(&file(2, 2, &layers, 8, false, false), false, 150, cms).unwrap().unwrap();
    let got: Vec<(&str, BlendMode)> = doc.layers.iter().map(|l| (name(l), l.blend)).collect();
    assert_eq!(got, [("Under", BlendMode::Normal), ("Pass", BlendMode::Normal), ("Top", BlendMode::Normal)]);
    assert_eq!(doc.layers[1].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Inner + Dodge"]);
    assert_eq!(
        warnings,
        [
            "layers in blend modes VectorCraft doesn't have (Linear Dodge) were merged with the layers below them",
            "1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed",
        ]
    );
}

/// Layers in modes VectorCraft lacks, one after another, merge onto the canvas the first merge made
/// without copying it: 300 of them over a 64 × 64 canvas (64 KiB) open within an allowance that a
/// copy for each would pass. Merges that need a copy of that canvas each, past the allowance, open
/// the merged image instead.
#[test]
fn merges_onto_a_merge_reuse_its_canvas() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let dodge = |rect: [i32; 4]| L { blend: b"lddg", ..layer("d", rect, [1, 1, 1, 255]) };
    let mut layers = vec![layer("Bottom", [0, 0, 1, 1], [0, 0, 0, 255]), dodge([63, 63, 64, 64])];
    layers.extend((0..300).map(|_| dodge([1, 1, 2, 2])));
    let (doc, warnings) = psdlayers::import(&file(64, 64, &layers, 8, false, false), false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!((doc.layers.len(), warnings.len()), (1, 1), "{warnings:?}");
    assert!(name(&doc.layers[0]).starts_with("Bottom + d + d") && name(&doc.layers[0]).matches(" + d").count() == 301);
    // A Normal layer between each pair: every merge copies the 64 KiB canvas, and 150 of them pass
    // eight times the allowance of 1 MiB.
    let mut layers = vec![layer("Bottom", [0, 0, 1, 1], [0, 0, 0, 255]), dodge([63, 63, 64, 64])];
    for _ in 0..150 {
        layers.extend([layer("n", [1, 1, 2, 2], [1, 1, 1, 255]), dodge([2, 2, 3, 3])]);
    }
    let e = psdlayers::import(&file(64, 64, &layers, 8, false, false), false, 1 << 20, cms).err();
    assert!(e.as_deref().is_some_and(|e| e.contains("take more memory to read than allowed")), "{e:?}");
}

/// A knockout's merge whose canvases would need more memory than allowed leaves the layers apart,
/// with a warning. One at 0 fill beside the painted pixels below it cuts nothing, and stays apart
/// whatever the memory.
#[test]
fn a_knockout_merge_past_the_memory_allowed_leaves_the_layers_apart() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let stack = |cut: [i32; 4]| {
        let layers = [
            group_end(),
            layer("Lower", [0, 0, 2, 2], [255, 0, 0, 255]),
            knockout(layer("Cut", cut, [0, 0, 255, 255]), 1, 0),
            group("Group", b"norm"),
        ];
        file(4, 4, &layers, 8, false, false)
    };
    let names = |doc: &vectorcraft_doc::Document| doc.layers[0].children().unwrap().iter().map(|c| name(c).to_string()).collect::<Vec<_>>();
    let f = stack([1, 1, 3, 3]);
    // Each 2 × 2 layer fits 128 bytes (16 a pixel), but not the canvas of the layer below with the
    // knockout's canvas held beside it.
    let (doc, warnings) = psdlayers::import(&f, false, 128, cms).unwrap().unwrap();
    assert_eq!(names(&doc), ["Lower", "Cut"]);
    assert_eq!(warnings, ["the knockout of 1 layer wasn't applied"]);
    let (doc, warnings) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(names(&doc), ["Lower + Cut"]);
    assert!(warnings.is_empty(), "{warnings:?}");
    for max_alloc in [128, 1 << 20] {
        let (doc, warnings) = psdlayers::import(&stack([2, 2, 4, 4]), false, max_alloc, cms).unwrap().unwrap();
        assert_eq!(names(&doc), ["Lower", "Cut"], "{max_alloc}");
        assert!(warnings.is_empty(), "{max_alloc}: {warnings:?}");
    }
}

/// A knockout that cuts nothing gives back what drawing the layers below it counted: here a
/// knockout at 0 fill beside a group, whose own knockout doesn't fit 192 bytes while the outer
/// knockout's canvas is held, but merges when the group comes in.
#[test]
fn a_knockout_that_cuts_nothing_doesnt_keep_what_drawing_below_it_counted() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [
        group_end(),
        group_end(),
        layer("Opaque", [0, 0, 2, 2], [255, 0, 0, 255]),
        knockout(layer("Inner cut", [0, 0, 1, 2], [0, 0, 255, 255]), 1, 0),
        group("Inner", b"norm"),
        knockout(layer("Outer cut", [2, 2, 4, 4], [0, 0, 255, 255]), 1, 0),
        group("Outer", b"norm"),
    ];
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 192, cms).unwrap().unwrap();
    let outer = doc.layers[0].children().unwrap();
    assert_eq!(outer.iter().map(|c| name(c)).collect::<Vec<_>>(), ["Inner", "Outer cut"], "{warnings:?}");
    assert_eq!(outer[0].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Opaque + Inner cut"], "{warnings:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A knockout merge that can't be made leaves the import the whole allowance for reading the layers
/// apart: here the merge decodes 22 layers over one another before the layer beside them makes its
/// canvas too large, which used up nearly all of eight times 64 KiB. The merge has that allowance
/// also after five layers below the group were read, and a knockout at 0 fill over 22 transparent
/// layers, which cuts no paint after they are drawn, leaves the same room.
#[test]
fn a_knockout_merge_not_made_leaves_room_to_read_the_layers() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let mut layers = vec![group_end()];
    layers.extend((0..22).map(|_| layer("Lower", [0, 0, 32, 32], [255, 0, 0, 255])));
    layers.push(layer("Beside", [0, 64, 32, 96], [0, 255, 0, 255]));
    layers.extend([knockout(layer("Cut", [0, 0, 32, 32], [0, 0, 255, 255]), 1, 0), group("Group", b"norm")]);
    let (doc, warnings) = psdlayers::import(&file(96, 32, &layers, 8, false, false), false, 64 << 10, cms).unwrap().unwrap();
    assert_eq!(doc.layers[0].children().unwrap().len(), 24, "{warnings:?}");
    assert_eq!(warnings, ["the knockout of 1 layer wasn't applied"]);
    let mut after_five = vec![layer("Outside", [0, 0, 32, 32], [0, 0, 0, 255]); 5];
    after_five.extend(layers);
    let (doc, warnings) = psdlayers::import(&file(96, 32, &after_five, 8, false, false), false, 64 << 10, cms).unwrap().unwrap();
    assert_eq!((doc.layers.len(), doc.layers[5].children().unwrap().len()), (6, 24), "{warnings:?}");
    assert_eq!(warnings, ["the knockout of 1 layer wasn't applied"]);
    let mut layers = vec![group_end()];
    layers.extend((0..22).map(|_| layer("Lower", [0, 0, 32, 32], [255, 0, 0, 0])));
    layers.extend([knockout(layer("Cut", [0, 0, 32, 32], [0, 0, 255, 255]), 1, 0), group("Group", b"norm")]);
    let (doc, warnings) = psdlayers::import(&file(32, 32, &layers, 8, false, false), false, 64 << 10, cms).unwrap().unwrap();
    assert_eq!(doc.layers[0].children().unwrap().len(), 23, "{warnings:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A hidden knockout in a mode VectorCraft lacks is left out without being drawn, hidden layers
/// asked for: here its pixels are larger than the memory allowed for one image.
#[test]
fn a_hidden_knockout_in_a_mode_vectorcraft_lacks_is_left_out_unread() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [
        group_end(),
        layer("Lower", [0, 0, 2, 2], [255, 0, 0, 255]),
        L { hidden: true, blend: b"diss", ..knockout(layer("Cut", [0, 0, 8, 8], [0, 0, 255, 255]), 1, 255) },
        group("Group", b"norm"),
    ];
    let (doc, warnings) = psdlayers::import(&file(8, 8, &layers, 8, false, false), true, 128, cms).unwrap().unwrap();
    assert_eq!(doc.layers[0].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Lower"]);
    assert_eq!(warnings, [HIDDEN_1]);
}

/// The knockout of a layer that another is clipped to isn't applied, also when the clipped layer's
/// merge with it needs more memory than allowed and the two come in apart.
#[test]
fn a_clipping_base_knockout_isnt_applied_when_its_clip_doesnt_fit() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    // The 4 × 4 clipped layer and its 2 × 2 base don't fit 320 bytes together for the clip; the
    // base's knockout merge with the 2 × 2 layer below would.
    let layers = [
        group_end(),
        layer("Lower", [0, 0, 2, 2], [255, 0, 0, 255]),
        knockout(layer("Base", [0, 0, 2, 2], [0, 0, 255, 255]), 1, 0),
        L { clipped: true, ..layer("Clipped", [0, 0, 4, 4], [0, 255, 0, 255]) },
        group("Group", b"norm"),
    ];
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 320, cms).unwrap().unwrap();
    assert_eq!(doc.layers[0].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Lower", "Base", "Clipped"], "{warnings:?}");
    assert_eq!(
        warnings,
        ["the knockout of 1 layer wasn't applied", "1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed"]
    );
}

/// A knockout group that comes in as a layer counts each layer clipped in it once in the warnings,
/// though its layers are also drawn for the knockout: one clipped to a fill that isn't drawn, and
/// one that a merge past the memory allowed leaves unclipped.
#[test]
fn a_knockout_group_that_comes_in_as_a_layer_counts_its_clipped_layers_once() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let empty = L { bare: true, ..layer("Empty", [0, 0, 2, 2], [0, 0, 0, 0]) };
    // A fill whose vector mask can't be read, with a layer clipped to it: neither is drawn.
    let mut soco = vec![0; 8];
    for (key, v) in [(b"Rd  doub", 255.0f64), (b"Grn doub", 0.0), (b"Bl  doub", 51.0)] {
        soco.extend(key);
        soco.extend(v.to_be_bytes());
    }
    let mut outline = layer("Outline", [0, 0, 0, 0], [0; 4]);
    outline.blocks.push((*b"SoCo", soco));
    outline.blocks.push((*b"vsms", vec![0; 8]));
    let on_outline = L { clipped: true, ..layer("On outline", [0, 0, 2, 2], [1, 1, 1, 255]) };
    // Each 2 × 2 layer fits 128 bytes, and so do the two drawn together, but not the merge of the
    // clipped one with the one below.
    let base = layer("Base", [0, 0, 2, 2], [255, 0, 0, 255]);
    let clipped = L { clipped: true, ..layer("Clipped", [0, 0, 2, 2], [0, 0, 255, 255]) };
    for (inner, said) in [
        (vec![outline, on_outline], "1 layer clipped to a fill layer that wasn't drawn was left out"),
        (vec![base, clipped], "1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed"),
    ] {
        let mut layers = vec![layer("Outside", [0, 0, 4, 4], [0, 255, 0, 255]), group_end(), empty.clone(), group_end()];
        layers.extend(inner);
        layers.extend([knockout(group("Cut", b"norm"), 1, 255), group("Group", b"norm")]);
        let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 128, cms).unwrap().unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Outside", "Group"]);
        assert!(warnings.iter().any(|w| w == said), "{said}: {warnings:?}");
    }
}

/// A pass-through group that draws nothing still counts what its layers count in it, also when it
/// is drawn again inside a group that merges: a knockout above a Multiply layer isn't applied in a
/// pass-through group, though drawn alone it would be.
#[test]
fn a_pass_through_group_that_draws_nothing_still_counts_its_unapplied_knockouts() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let empty = |name: &'static str, blend: &'static [u8; 4]| L { bare: true, blend, ..layer(name, [0, 0, 2, 2], [0, 0, 0, 0]) };
    let layers = [
        layer("Lower", [0, 0, 4, 4], [255, 0, 0, 255]),
        group_end(),
        empty("Empty", b"norm"),
        group_end(),
        empty("Multiplied", b"mul "),
        knockout(empty("Cut", b"norm"), 1, 255),
        knockout(group("Through", b"pass"), 1, 255),
        group("Dissolved", b"diss"),
    ];
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Lower + Dissolved"], "{warnings:?}");
    assert_eq!(warnings, ["the knockout of 1 layer wasn't applied".to_string(), psdlayers::MERGED_WARNING.replace("{modes}", "Dissolve")]);
}

/// A group that draws nothing is drawn once, however deep the groups like it nest: here each holds
/// a layer that stores no pixels and, above it, the next group, with a knockout. The import walks
/// at most as many layer lists as the file has records, with isolated groups, with groups that
/// alternate with pass-through ones, with pass-through groups inside the outermost one (whose
/// knockouts aren't applied), and with a layer in a mode VectorCraft lacks in each (a merge of
/// nothing, a canvas without pixels).
#[test]
fn groups_that_draw_nothing_are_drawn_once_however_deep_they_nest() {
    const LEVELS: usize = 48;
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let empty = |name: &'static str, blend: &'static [u8; 4]| L { bare: true, blend, ..layer(name, [0, 0, 2, 2], [0, 0, 0, 0]) };
    // Which levels are pass-through groups.
    let none: fn(usize) -> bool = |_| false;
    let odd: fn(usize) -> bool = |k| k % 2 == 1;
    let all: fn(usize) -> bool = |k| k > 0;
    for (case, pass, dissolve, warned) in [
        ("isolated", none, false, vec![]),
        ("alternating", odd, false, vec![]),
        ("pass-through", all, false, vec![format!("the knockout of {} layers wasn't applied", LEVELS - 1)]),
        ("dissolved", none, true, vec![psdlayers::MERGED_WARNING.replace("{modes}", "Dissolve")]),
    ] {
        let mut layers = vec![layer("Outside", [0, 0, 4, 4], [0, 255, 0, 255])];
        for _ in 0..=LEVELS {
            layers.push(group_end());
            if dissolve {
                layers.push(empty("Dissolved", b"diss"));
            }
            layers.push(empty("Empty", b"norm"));
        }
        for k in (0..=LEVELS).rev() {
            let g = group("Group", if pass(k) { b"pass" } else { b"norm" });
            layers.push(if k == 0 { g } else { knockout(g, 1, 255) });
        }
        psdlayers::WALKS.set((0, layers.len()));
        let imported = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 1 << 20, cms);
        let (walked, _) = psdlayers::WALKS.replace((0, usize::MAX));
        let (doc, warnings) = imported.unwrap().unwrap();
        assert!(walked <= layers.len(), "{case}: {walked} walks for {} records", layers.len());
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Outside", "Group"], "{case}");
        let mut expected = warned;
        expected.push(vectorcraft_doc::depth::merged_note());
        assert_eq!(warnings, expected, "{case}");
    }
}

/// An adjustment layer whose merge needs more memory than allowed isn't applied: the layers below
/// it stay as they are, with a warning.
#[test]
fn an_adjustment_merge_past_the_memory_allowed_isnt_applied() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [layer("Under", [0, 0, 2, 2], [10, 20, 30, 255]), layer("Beside", [2, 2, 4, 4], [1, 2, 3, 255]), adjustment("Invert", b"nvrt", &[])];
    let f = file(4, 4, &layers, 8, false, false);
    // Each 2 × 2 layer fits 128 bytes; the 4 × 4 canvas of both doesn't.
    let (doc, warnings) = psdlayers::import(&f, false, 128, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under", "Beside"]);
    assert_eq!(warnings, ["1 adjustment layer was not applied"]);
    let (doc, warnings) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Beside + Invert"]);
    assert!(warnings.is_empty(), "{warnings:?}");
    // Clipped: the base's canvas with its shape doesn't fit 300 bytes, so the adjustment is left
    // out rather than applied to everything below.
    let layers = [layer("Base", [0, 0, 4, 4], [10, 20, 30, 255]), L { clipped: true, ..adjustment("Invert", b"nvrt", &[]) }];
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 300, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Base"]);
    assert_eq!(warnings, ["1 adjustment layer was not applied"]);
    // A layer clipped to an Invert layer whose merge doesn't fit comes in unclipped, and the Invert
    // layer isn't applied to the layers below it.
    let layers = [
        layer("Under", [0, 0, 2, 2], [10, 20, 30, 255]),
        adjustment("Invert", b"nvrt", &[]),
        L { clipped: true, ..layer("Photo", [0, 0, 4, 4], [1, 2, 3, 255]) },
    ];
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 128, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under", "Photo"], "{warnings:?}");
    assert!(warnings.iter().any(|w| w == "1 adjustment layer was not applied"), "{warnings:?}");
}

/// An adjustment layer whose layer mask is too large for the memory allowed isn't applied, merged
/// with the layers below it or clipped to one, and the file still opens with its layers.
#[test]
fn an_adjustment_mask_past_the_memory_allowed_isnt_applied() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    // The 100 × 100 mask takes more than 128 bytes; the 1-pixel layer below it doesn't.
    let masked = |clipped: bool| L { clipped, mask: Some(([0, 0, 100, 100], 255, 0, vec![0; 10_000])), ..adjustment("Invert", b"nvrt", &[]) };
    for clipped in [false, true] {
        let f = file(1, 1, &[layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]), masked(clipped)], 8, false, false);
        let (doc, warnings) = psdlayers::import(&f, false, 128, cms).unwrap_or_else(|e| panic!("{clipped}: {e}")).unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under"], "{clipped}: {warnings:?}");
        assert_eq!(warnings, ["1 adjustment layer was not applied"], "{clipped}");
        // With the memory for it, the mask's black leaves the layer as it was.
        let (doc, warnings) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Invert"], "{clipped}: {warnings:?}");
        assert!(warnings.is_empty(), "{clipped}: {warnings:?}");
    }
}

/// An adjustment layer's mask is read beside the canvases it changes: a 100 × 1 mask fits 256 bytes
/// alone, but not beside a 6 × 1 canvas, so the layer isn't applied. With the memory for both, it is.
#[test]
fn an_adjustment_mask_counts_the_canvas_it_changes() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let masked = |clipped: bool| L { clipped, mask: Some(([0, 0, 1, 100], 255, 0, vec![255; 100])), ..adjustment("Invert", b"nvrt", &[]) };
    for clipped in [false, true] {
        let f = file(6, 1, &[layer("Under", [0, 0, 1, 6], [10, 20, 30, 255]), masked(clipped)], 8, false, false);
        let (doc, warnings) = psdlayers::import(&f, false, 256, cms).unwrap_or_else(|e| panic!("{clipped}: {e}")).unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under"], "{clipped}: {warnings:?}");
        assert_eq!(warnings, ["1 adjustment layer was not applied"], "{clipped}");
        let (doc, warnings) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Invert"], "{clipped}: {warnings:?}");
        assert!(warnings.is_empty(), "{clipped}: {warnings:?}");
    }
}

/// An adjustment layer whose mask is too large to read is left out without stopping the clip or the
/// merge around it: a layer clipped above it still clips to the base, and a layer in a mode
/// VectorCraft lacks above a pass-through group holding it still merges in its mode.
#[test]
fn an_adjustment_mask_too_large_leaves_the_clip_and_merge_around_it() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let masked = |clipped: bool| L { clipped, mask: Some(([0, 0, 100, 100], 255, 0, vec![255; 10_000])), ..adjustment("Invert", b"nvrt", &[]) };
    let layers = [layer("Base", [0, 0, 1, 1], [200, 0, 0, 255]), masked(true), L { clipped: true, ..layer("Photo", [0, 0, 1, 2], [0, 0, 255, 255]) }];
    let (doc, warnings) = psdlayers::import(&file(2, 1, &layers, 8, false, false), false, 128, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Base + Photo"], "{warnings:?}");
    assert_eq!(warnings, ["1 adjustment layer was not applied"]);
    // Gray 100 under Linear Dodge's gray 20 gives gray 120.
    let layers = [
        layer("Under", [0, 0, 1, 1], [100, 100, 100, 255]),
        group_end(),
        masked(false),
        group("Folder", b"pass"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [20, 20, 20, 255]) },
    ];
    let (doc, warnings) = psdlayers::import(&file(1, 1, &layers, 8, false, false), false, 128, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Folder + Dodge"], "{warnings:?}");
    let merged = "layers in blend modes VectorCraft doesn't have (Linear Dodge) were merged with the layers below them";
    assert_eq!(warnings, ["1 adjustment layer was not applied", merged]);
    let Some([c]) = doc.layers[0].children().map(Vec::as_slice) else { panic!("the merged layer holds one image") };
    let NodeKind::Image(img) = &c.kind else { panic!("the merged layer holds an image") };
    let px = craft_image_codecs::decode(&doc.images[&img.key].bytes).unwrap().to_rgba8();
    assert_eq!(px, [120, 120, 120, 255]);
}

/// What is decoded to find out whether a group's mask hides its layers has an allowance for the
/// whole import. Past it nothing more is decoded for that, the layers are taken to draw, and a
/// warning says so.
#[test]
fn decoding_to_find_what_a_group_mask_hides_is_limited() {
    let photo = || layer("Photo", [0, 0, 1, 3], [100, 100, 100, 255]);
    let holed = || L { alpha: Some(vec![255, 0, 255]), ..photo() };
    let inside = [holed(), holed(), holed(), holed(), photo()];
    let count = inside.len();
    let f = file(3, 1, &in_masked_groups(1, inside), 8, false, false);
    // Each transparency takes 3 bytes: 8 bytes are room for two at most.
    for (allowance, decoded, warned) in [(u64::MAX, count..=count + 2, false), (8, 1..=2, true)] {
        psdlayers::LOOK_DECODES.set(0);
        psdlayers::LOOK_ALLOWANCE.set(allowance);
        let imported = psdlayers::import(&f, false, 1 << 20, |c| [c[0], c[1], c[2]]);
        psdlayers::LOOK_ALLOWANCE.set(u64::MAX);
        let decodes = psdlayers::LOOK_DECODES.get();
        assert!(decoded.contains(&decodes), "{allowance}: {decodes} decodes");
        let (doc, warnings) = imported.unwrap().unwrap();
        assert!(!doc.layers.is_empty(), "{allowance}");
        assert_eq!(warnings.iter().any(|w| w == psdlayers::UNCHECKED_WARNING), warned, "{allowance}: {warnings:?}");
    }
}

/// Visibility scans beyond the first chunk require free memory.
#[cfg(not(target_family = "wasm"))]
#[test]
fn visibility_scans_check_memory_before_decoding_more_planes() {
    // Clear where the mask shows, so that the mask hides each and the scan goes on to the next.
    let holed = || L { alpha: Some(vec![255, 0, 255]), ..layer("Photo", [0, 0, 1, 3], [100, 100, 100, 255]) };
    let f = file(3, 1, &in_masked_groups(1, [holed(), holed(), holed(), holed(), holed()]), 8, false, false);
    let scan = |free| {
        let old = psdlayers::LOOK_ALLOWANCE.replace(3);
        psdlayers::LOOK_DECODES.set(0);
        let imported = with_free(free, None, || psdlayers::import(&f, false, 4096, |c| [c[0], c[1], c[2]]));
        psdlayers::LOOK_ALLOWANCE.set(old);
        let (_, warnings) = imported.unwrap().unwrap();
        (psdlayers::LOOK_DECODES.get(), warnings.iter().any(|w| w == psdlayers::UNCHECKED_WARNING))
    };
    let (enough, warned) = scan(Some(1 << 40));
    assert!(enough > 0);
    assert!(!warned);
    let (limited, warned) = scan(Some(SPARE_MEMORY + 4));
    assert!(limited < enough);
    assert!(warned);
    assert_eq!(scan(None), (limited, true));
}

/// A visibility scan can read a mask after the layer budget crosses its first chunk.
#[cfg(not(target_family = "wasm"))]
#[test]
fn visibility_mask_reads_use_the_visibility_budget() {
    let photo = layer("Photo", [0, 0, 1, 1], [100, 100, 100, 255]);
    let mut masked = group("Masked", b"norm");
    masked.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.5, 0.0, 1.0, 1.0)])));
    // The first 65 layers decode 260 bytes. The visibility scan reads a 16-byte mask.
    let mut layers = vec![photo.clone(); 65];
    layers.extend([group_end(), group_end(), photo, masked, adjustment("Invert", b"nvrt", &[]), group("Outer", b"norm")]);
    let f = file(32, 1, &layers, 8, false, false);
    let (doc, warnings) = with_free(Some(SPARE_MEMORY + 8), None, || psdlayers::import(&f, false, 32, |c| [c[0], c[1], c[2]])).unwrap().unwrap();
    let outer = doc.layers.last().unwrap();
    assert_eq!(name(outer), "Outer");
    assert_eq!(name(&outer.children().unwrap()[0]), "Masked");
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// Whether a group's mask hides its layers is asked for the group and again for the adjustment
/// layers kept below it: a mask whose data is cut short is read for that once, as an intact one is.
#[test]
fn a_damaged_group_mask_is_read_once_to_find_what_it_hides() {
    let layers = in_masked_groups(1, [layer("Photo", [0, 0, 1, 3], [100, 100, 100, 255])]);
    let cut_short = |l: &L| L { mask: l.mask.clone().map(|(rect, default, flags, _)| (rect, default, flags, vec![])), ..l.clone() };
    for layers in [layers.clone(), layers.iter().map(cut_short).collect()] {
        psdlayers::LOOK_MASKS.set(0);
        // A damaged mask may leave the file without layers: only the reads matter here.
        let _ = psdlayers::import(&file(3, 1, &layers, 8, false, false), false, 1 << 20, |c| [c[0], c[1], c[2]]);
        assert_eq!(psdlayers::LOOK_MASKS.get(), 1);
    }
}

/// An import that is canceled stops with an error before it decodes a layer.
#[test]
fn a_canceled_layer_import_decodes_nothing() {
    use vectorcraft_doc::cancel::{CancelToken, scope};
    let f = file(3, 1, &in_masked_groups(1, [layer("Photo", [0, 0, 1, 3], [100, 100, 100, 255])]), 8, false, false);
    let token = CancelToken::new();
    token.cancel();
    psdlayers::LOOK_DECODES.set(0);
    let imported = scope(&token, None, || psdlayers::import(&f, false, 1 << 20, |c| [c[0], c[1], c[2]]));
    assert_eq!(imported.err().as_deref(), Some("cancelled"));
    assert_eq!(psdlayers::LOOK_DECODES.get(), 0);

    // An opaque CMYK layer, which nothing asks about before it is drawn.
    let opaque = L { inks: Some([191, 127, 63, 223]), ..layer("Opaque", [0, 0, 1, 1], [0, 0, 0, 255]) };
    let f = cmyk_file(1, 1, &[opaque], 8, &[]);
    psdlayers::ALPHA_DECODES.set(0);
    let imported = scope(&token, None, || psdlayers::import(&f, false, 1 << 20, |c| [c[0], c[1], c[2]]));
    assert_eq!(imported.err().as_deref(), Some("cancelled"));
    assert_eq!(psdlayers::ALPHA_DECODES.get(), 0);
}

/// A transparency is read to find what a group mask hides only when it fits the memory allowed
/// together with the bits made from it.
#[test]
fn the_bits_of_the_shown_pixels_count_against_the_memory_allowed() {
    let mut layers = in_masked_groups(1, [layer("Photo", [0, 0, 1, 100], [100, 100, 100, 255])]);
    // One pixel each, so that both fit where the wide layer doesn't.
    for l in layers.iter_mut().filter(|l| ["Under", "Dodge"].contains(&l.name)) {
        *l = L { blend: l.blend, ..layer(l.name, [0, 0, 1, 1], [10, 20, 30, 255]) };
    }
    let f = file(100, 1, &layers, 8, false, false);
    let reads = |allowed: u64| {
        psdlayers::LOOK_DECODES.set(0);
        // The wide layer is too large to draw either way: only the reads matter here.
        let _ = psdlayers::import(&f, false, allowed, |c| [c[0], c[1], c[2]]);
        psdlayers::LOOK_DECODES.get()
    };
    // The wide layer has 100 bytes of transparency and up to 14 of bits.
    assert_eq!(reads(114), reads(113) + 1);
}

/// Two sets of pixels meet where both have one, whichever columns of the canvas they start at and
/// whether either has all of its place.
#[test]
fn shown_pixels_meet_where_both_have_one() {
    let rows = |pattern: &'static [&'static str]| move |x: usize, y: usize| pattern[y].as_bytes()[x] == b'#';
    let (ring, dot): (&[&str], &[&str]) = (&["###########", "#.........#", "###########"], &["...", ".#.", "..."]);
    let block: &[&str] = &["##", "##"];
    let read = |pattern: &'static [&'static str], left: i64, top: i64| {
        let place = [left, top, left + pattern[0].len() as i64, top + pattern.len() as i64];
        psdlayers::Shown::read(place, rows(pattern)).unwrap()
    };
    let has = |pattern: &'static [&'static str], x: i64, y: i64| {
        let (w, h) = (pattern[0].len() as i64, pattern.len() as i64);
        (0..w).contains(&x) && (0..h).contains(&y) && rows(pattern)(x as usize, y as usize)
    };
    for other in [dot, block, ring] {
        for (left, top) in (-13..=13).flat_map(|left| (-3..=3).map(move |top| (left, top))) {
            let expected = (0..3).any(|y| (0..11).any(|x| has(ring, x, y) && has(other, x - left, y - top)));
            // The same offset from a canvas column that is a multiple of eight, and from one that isn't.
            for at in [-8, 5] {
                let (a, b) = (read(ring, at, 0), read(other, at + left, top));
                assert_eq!((a.meets(&b), b.meets(&a)), (expected, expected), "{other:?} at {left}, {top} from {at}");
            }
        }
    }
    assert!(!read(&["..", ".."], 0, 0).meets(&psdlayers::Shown::solid([0, 0, 2, 2])));
}

/// Damaged Invert, Threshold and Posterize layers, masked and clipped, open without a panic.
#[test]
fn damaged_adjustment_layers_never_panic() {
    let layers = [
        layer("A", [0, 0, 2, 2], [255, 0, 0, 255]),
        L { mask: Some(([0, 0, 1, 1], 0, 0, vec![200])), ..adjustment("Invert", b"nvrt", &[]) },
        L { clipped: true, ..adjustment("Threshold", b"thrs", &[0, 128, 0, 0]) },
        adjustment("Posterize", b"post", &[0, 3, 0, 0]),
    ];
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let good = file(2, 2, &layers, 8, false, false);
    assert!(psdlayers::import(&good, true, 1 << 30, cms).unwrap().is_some());
    for i in 0..good.len() {
        for v in [0, 1, 0x7f, 0x80, 0xff] {
            let mut f = good.clone();
            f[i] = v;
            let _ = psdlayers::import(&f, true, 1 << 30, cms);
            let _ = psdlayers::import(&f, false, 64, cms);
        }
    }
    for n in 0..good.len() {
        let _ = psdlayers::import(&good[..n], true, 1 << 30, cms);
    }
}

/// The copies of the gray profile the layers carry take at most the memory allowed for one image:
/// with room for one and a half, one of two layers carries it, and the other holds the sRGB grays the
/// profile shows (128 as 146 at a gamma of 1.8).
#[test]
fn gray_layers_past_the_profile_allowance_are_srgb() {
    use super::tests_psdread::{gray_profile, icc_resource, near, tagged_png};
    let icc = gray_profile(&[461]);
    let layers = ["One", "Two"].map(|title| layer(title, [0, 0, 1, 1], [128, 0, 0, 255]));
    let f = file_in(1, 1, &layers, 8, (false, false), 1, &icc_resource(&icc));
    let (doc, warnings) = psdlayers::import(&f, false, icc.len() as u64 * 3 / 2, |c| [c[0], c[1], c[2]]).unwrap().unwrap();
    assert_eq!((doc.layers.len(), warnings), (2, vec![]));
    for (l, (tagged, gray)) in doc.layers.iter().zip([(true, 128), (false, 146)]) {
        let (stored, px) = tagged_png(cmyk_blob(&doc, &l.children().unwrap()[0]));
        assert!(stored.as_ref() == tagged.then_some(&icc), "{}: the profile", name(l));
        let got = px.get_pixel(0, 0).0;
        assert!(near(got, [gray, gray, gray, 255], 1), "{}: {got:?}, not {gray}", name(l));
    }
}

/// A fill that can't be converted into the file's profile, whose merge needs more memory than
/// allowed, leaves the merge below it with the file's numbers and profile.
#[test]
fn a_merge_not_made_with_an_unconvertible_fill_keeps_the_profile_below() {
    use super::tests_psdread::{icc_resource, one_way_rgb_profile, tagged_png};
    let icc = one_way_rgb_profile();
    let layers = [
        layer("Low", [0, 0, 1, 1], [128, 40, 90, 255]),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [10, 0, 0, 255]) },
        L { blend: b"lddg", blocks: vec![(*b"SoCo", descriptor(&[(b"Gry ", 50.0)]))], ..layer("Fill", [0, 0, 0, 0], [0; 4]) },
    ];
    // The fill's 32 × 32 canvas takes 16,384 bytes, and the merge's another 16,384 beside it.
    let allowed = 20_000;
    assert!(icc.len() < allowed, "the profile fits: {}", icc.len());
    let f = file_in(32, 32, &layers, 8, (false, false), 3, &icc_resource(&icc));
    let (doc, warnings) = psdlayers::import(&f, false, allowed as u64, |c| [c[0], c[1], c[2]]).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Low + Dodge", "Fill"], "{warnings:?}");
    let (stored, px) = tagged_png(cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]));
    assert!(stored.as_deref() == Some(&icc[..]), "the merge below keeps the profile");
    assert_eq!(px.get_pixel(0, 0).0, [138, 40, 90, 255]);
}

/// The layer mask of a fill that can't be converted into the file's profile is read once for all the
/// layers clipped to the fill: reading its 1,024 bytes for each of 200 empty ones would take more than
/// the import's allowance, 8 times the 20,000 bytes allowed for one image.
#[test]
fn a_clipping_base_mask_is_read_once_for_its_clipped_layers() {
    use super::tests_psdread::{icc_resource, one_way_rgb_profile};
    let icc = one_way_rgb_profile();
    let mut layers = vec![L {
        blocks: vec![(*b"SoCo", descriptor(&[(b"Gry ", 50.0)]))],
        mask: Some(([0, 0, 32, 32], 0, 0, vec![255; 1024])),
        ..layer("Fill", [0, 0, 0, 0], [0; 4])
    }];
    layers.extend((0..200).map(|_| L { clipped: true, ..layer("Empty", [0, 0, 0, 0], [0; 4]) }));
    let f = file_in(32, 32, &layers, 8, (false, false), 3, &icc_resource(&icc));
    let (doc, warnings) = psdlayers::import(&f, false, 20_000, |c| [c[0], c[1], c[2]]).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Fill"], "{warnings:?}");
}

/// The copies of the RGB profile the layers of one chunk carry take at most the memory allowed for one
/// image: with room for two and a half, two of four layers carry it, and the others hold sRGB pixels.
#[test]
fn layer_profiles_fit_the_allowance_for_one_image() {
    use super::tests_psdread::{icc_resource, near, swapped_rgb_profile, tagged_png};
    let icc = swapped_rgb_profile();
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [60, 90, 120, 150].map(|b| layer("Layer", [0, 0, 1, 1], [200, 40, b, 255]));
    let f = file_in(1, 1, &layers, 8, (false, false), 3, &icc_resource(&icc));
    let tagged = |allowed: usize| {
        let (doc, warnings) = psdlayers::import(&f, false, allowed as u64, cms).unwrap().unwrap();
        assert_eq!((doc.layers.len(), warnings), (4, vec![]));
        let mut tagged = 0;
        for (l, b) in doc.layers.iter().zip([60, 90, 120, 150]) {
            let (stored, px) = tagged_png(cmyk_blob(&doc, &l.children().unwrap()[0]));
            let got = px.get_pixel(0, 0).0;
            if let Some(stored) = stored {
                assert!(stored == icc);
                assert_eq!(got, [200, 40, b, 255]);
                tagged += 1;
            } else {
                assert!(near(got, [40, 200, b, 255], 1), "{got:?} for blue {b}");
            }
        }
        tagged
    };
    assert_eq!(tagged(icc.len() * 5 / 2), 2);
    assert_eq!(tagged(icc.len() * 4), 4);
    assert_eq!(with_free(Some(1 << 40), None, || tagged(icc.len() * 5 / 2)), 4, "with memory for another chunk");
}

/// Every layer kept as inks holds its own copy of the file's profile, which counts against the
/// import's memory allowance (eight times the allowance for one image): as many 1 × 1 layers as
/// that allowance holds, with 4 bytes of inks and a profile each, fit, and one more doesn't.
#[test]
fn kept_inks_count_their_profile_against_the_allowance() {
    let (profile, resources) = cmyk_profile_resource();
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers =
        |n: usize| -> Vec<L> { (0..n as i32).map(|x| L { inks: Some([0, 0, 0, 0]), ..layer("Ink", [0, x, 1, x + 1], [0, 0, 0, 255]) }).collect() };
    // Room for one layer's inks and their TIFF, with three copies of the profile.
    let allowed = psdlayers::ink_tiff_bytes(4, profile.len() as u64);
    let fit = (8 * allowed / (profile.len() as u64 + 4)) as usize;
    let file = |n: usize| cmyk_file(n as u32, 1, &layers(n), 8, &resources);
    let (doc, _) = psdlayers::import(&file(fit), false, allowed, cms).unwrap().unwrap();
    assert_eq!(doc.images.values().filter(|b| b.is_cmyk()).count(), 1, "the identical layers share one image");
    assert_eq!(doc.layers.len(), fit);
    let e = psdlayers::import(&file(fit + 1), false, allowed, cms).err();
    assert!(e.as_deref().is_some_and(|e| e.contains("take more memory to read than allowed")), "{e:?}");
}

/// The layers of a file are read within the limit one image has now.
#[test]
fn layers_are_read_within_the_current_limit() {
    let f = file(64, 64, &[layer("Art", [0, 0, 64, 64], [10, 20, 30, 255])], 8, false, false);
    let read = |max: u64| vectorcraft_doc::with_max_raster_alloc(max, || psdlayers::import_active(&f, false, None)).map(|d| d.is_some());
    assert_eq!(read(1 << 20), Ok(true));
    assert_eq!(read(1 << 10), Err("a layer of the PSD file is too large to read".into()));
}

/// Inks are kept only when they, the TIFF made from them and three copies of the profile fit the
/// allowance for one image together: beside the profiles and the TIFF's headroom, 8 bytes for a
/// 1 × 1 layer and 16 for a fill over a 2 × 1 canvas. Past that, each comes in as RGB.
#[test]
fn kept_inks_and_their_tiff_fit_the_allowance_for_one_image() {
    let (profile, resources) = cmyk_profile_resource();
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let mut fill = layer("Fill", [0, 0, 0, 0], [0; 4]);
    fill.blocks.push((*b"SoCo", descriptor(&[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 60.0), (b"Blck", 20.0)])));
    let layers = [fill, L { inks: Some([0, 0, 0, 0]), ..layer("Ink", [0, 0, 1, 1], [0, 0, 0, 255]) }];
    let f = cmyk_file(2, 1, &layers, 8, &resources);
    let kept = |extra: u64| -> Vec<bool> {
        let allowed = 3 * profile.len() as u64 + 16 + (1 << 20) + extra;
        let (doc, _) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
        doc.layers.iter().map(|l| cmyk_blob(&doc, &l.children().unwrap()[0]).is_cmyk()).collect()
    };
    assert_eq!(kept(7), [false, false]);
    assert_eq!(kept(8), [false, true]);
    assert_eq!(kept(16), [true, true]);
}

/// The allowance covers the TIFF writer's reservation (its samples, 16 bytes of strip tables per
/// MiB of samples and one more, and 1 MiB of headroom) beside the inks, for samples spanning more
/// than one strip, at either depth.
#[test]
fn kept_inks_allow_for_the_tiff_strip_tables() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for depth in [8, 16] {
        let ink = L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 513, 512], [0, 0, 0, 255]) };
        let f = cmyk_file(512, 513, &[ink], depth, &[]);
        let samples = 4 * 512 * 513 * u64::from(depth / 8);
        let allowed = 2 * samples + 16 * (samples / (1 << 20) + 1) + (1 << 20);
        for (limit, kept) in [(allowed - 1, false), (allowed, true)] {
            let (doc, warnings) = psdlayers::import(&f, false, limit, cms).unwrap().unwrap();
            assert_eq!(cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]).is_cmyk(), kept, "{depth}: {warnings:?}");
        }
    }
}

/// Opaque layers use Deflate when its growing output fits the allowance, or an uncompressed
/// TIFF when only that writer fits. Both keep the same inks at either depth.
#[test]
fn kept_inks_compress_only_when_the_writer_fits() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for depth in [8, 16] {
        let ink = L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 512, 512], [0, 0, 0, 255]) };
        let f = cmyk_file(512, 512, &[ink], depth, &[]);
        let pixel = if depth == 8 { vec![64, 128, 192, 32] } else { [64u16, 128, 192, 32].iter().flat_map(|v| (v * 257).to_ne_bytes()).collect() };
        let expected = pixel.repeat(512 * 512);
        let samples = expected.len() as u64;
        for (allowed, compressed) in [(32 << 20, true), (psdlayers::ink_tiff_bytes(samples, 0), false)] {
            let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
            assert!(warnings.is_empty(), "{depth}: {warnings:?}");
            let blob = cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]);
            assert!(blob.is_cmyk());
            assert_eq!(blob.is_cmyk16(), depth == 16);
            if compressed {
                assert!(blob.bytes.len() < expected.len() / 10, "a solid layer compresses well");
            } else {
                assert!(blob.bytes.len() >= expected.len(), "the TIFF is uncompressed");
            }
            assert_eq!(craft_image_codecs::decode(&blob.bytes).unwrap().data(), expected);
        }
    }
}

/// PackBits-compressed channels in a CMYK PSB keep all four inks at either depth.
#[test]
fn packbits_cmyk_psb_layers_keep_their_inks() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for depth in [8, 16] {
        let ink = L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 2, 3], [0, 0, 0, 255]) };
        let f = file_in(3, 2, &[ink], depth, (true, true), 4, &[]);
        let (doc, warnings) = psdlayers::import(&f, false, 16 << 20, cms).unwrap().unwrap();
        assert!(warnings.is_empty(), "{depth}: {warnings:?}");
        let blob = cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]);
        assert!(blob.is_cmyk());
        assert_eq!(blob.is_cmyk16(), depth == 16);
        let pixel = if depth == 8 { vec![64, 128, 192, 32] } else { [64u16, 128, 192, 32].iter().flat_map(|v| (v * 257).to_ne_bytes()).collect() };
        assert_eq!(craft_image_codecs::decode(&blob.bytes).unwrap().data(), pixel.repeat(6));
    }
}

/// Memory fallbacks count opaque layers and canvas fills once each, in both warning forms.
/// Transparent layers are RGB without that warning, even when their inks wouldn't fit.
#[test]
fn cmyk_memory_fallbacks_warn_but_transparency_does_not() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let mut fill = layer("Fill", [0; 4], [0; 4]);
    fill.blocks.push((*b"SoCo", descriptor(&[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 60.0), (b"Blck", 20.0)])));
    let opaque = L { inks: Some([191, 127, 63, 223]), ..layer("Opaque", [0, 0, 1, 1], [0, 0, 0, 255]) };
    let faded = L { rgba: [0, 0, 0, 128], ..opaque.clone() };
    for depth in [8, 16] {
        for (layers, expected) in [
            (vec![faded.clone()], vec![]),
            (vec![opaque.clone(), faded.clone()], vec!["1 CMYK layer came in as RGB: its inks need more memory than allowed"]),
            (vec![fill.clone(), opaque.clone(), faded.clone()], vec!["2 CMYK layers came in as RGB: their inks need more memory than allowed"]),
        ] {
            let (doc, warnings) = psdlayers::import(&cmyk_file(1, 1, &layers, depth, &[]), false, 256, cms).unwrap().unwrap();
            assert_eq!(warnings, expected, "{depth}");
            assert_eq!(doc.layers.len(), layers.len());
            assert!(doc.layers.iter().all(|l| !cmyk_blob(&doc, &l.children().unwrap()[0]).is_cmyk()));
            let faded = cmyk_blob(&doc, &doc.layers.last().unwrap().children().unwrap()[0]);
            assert_eq!(craft_image_codecs::decode(&faded.bytes).unwrap().data()[3], 128);
        }
    }
    let (doc, warnings) =
        psdlayers::import(&file(1, 1, &[layer("RGB", [0, 0, 1, 1], [64, 128, 192, 255])], 8, false, false), false, 256, cms).unwrap().unwrap();
    assert_eq!(doc.layers.len(), 1);
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// When the inks don't fit, the transparency read respects the RGBA path's allowance before
/// allocating a decoded plane.
#[test]
fn cmyk_transparency_is_not_read_past_the_allowance() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for (depth, allowed) in [(8, 9), (16, 14)] {
        let faded = L { inks: Some([191, 127, 63, 223]), ..layer("Faded", [0, 0, 1, 1], [0, 0, 0, 128]) };
        let f = cmyk_file(1, 1, &[faded], depth, &[]);
        psdlayers::ALPHA_DECODES.set(0);
        let e = psdlayers::import(&f, false, allowed - 1, cms).err();
        assert!(e.as_deref().is_some_and(|e| e.contains("too large to read")), "{depth}: {e:?}");
        assert_eq!(psdlayers::ALPHA_DECODES.get(), 0);
        let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
        assert_eq!(psdlayers::ALPHA_DECODES.get(), 1);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(doc.layers.len(), 1);
    }
}

/// The CMYK transparency read checks memory past the first chunk.
#[cfg(not(target_family = "wasm"))]
#[test]
fn cmyk_transparency_checks_free_memory_before_decoding() {
    let layer = L { inks: Some([191, 127, 63, 223]), ..layer("Faded", [0, 0, 8, 8], [0, 0, 0, 128]) };
    let read = |count, free| {
        let f = cmyk_file(8, 8, &vec![layer.clone(); count], 8, &[]);
        psdlayers::ALPHA_DECODES.set(0);
        let imported = with_free(Some(free), None, || psdlayers::import(&f, false, 576, |c| [c[0], c[1], c[2]]));
        (imported, psdlayers::ALPHA_DECODES.get())
    };
    let (first, decodes) = read(18, 0);
    assert_eq!(first.unwrap().unwrap().0.layers.len(), 18);
    assert_eq!(decodes, 18);
    let (limited, decodes) = read(19, SPARE_MEMORY + 63);
    assert_eq!(limited.err(), Some(SourceError::Memory.to_string()));
    assert_eq!(decodes, 18);
    // The remaining RGBA allocation is 512 bytes after the transparency plane is decoded.
    let (enough, decodes) = read(19, SPARE_MEMORY + 512);
    assert_eq!(enough.unwrap().unwrap().0.layers.len(), 19);
    assert_eq!(decodes, 19);
}

/// Hide channel `index` of the first layer in synthetic PSD layer info.
fn hide_channel(f: &mut [u8], info: &[u8], index: usize) {
    let start = f.windows(info.len()).position(|b| b == info).unwrap();
    // After the layer count, bounds and channel count, each entry is a 2-byte id and a 4-byte
    // length. Change the channel's id to an unused id so its samples are no longer read.
    let at = start + 20 + index * 6;
    f[at..at + 2].copy_from_slice(&(-3i16).to_be_bytes());
}

/// An opaque layer keeps its inks without a warning when the native read fits but the RGBA read
/// doesn't, with or without a transparency channel. A transparent layer still needs the RGBA read.
#[test]
fn cmyk_native_read_fits_without_room_for_rgba() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let mut layers = [L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 1000, 1200], [0, 0, 0, 255]) }];
    let allowed = psdlayers::ink_tiff_bytes(4 * 1200 * 1000, 0);
    for zip in [None, Some(false), Some(true)] {
        layers[0].zip = zip;
        let mut f = cmyk_file(1200, 1000, &layers, 8, &[]);
        for transparency in [true, false] {
            if !transparency {
                hide_channel(&mut f, &layer_info(&layers, 8, false, false), 0);
            }
            let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
            let blob = cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]);
            assert!(blob.is_cmyk(), "{transparency}: {zip:?}");
            assert_eq!(craft_image_codecs::decode(&blob.bytes).unwrap().data(), [64, 128, 192, 32].repeat(1200 * 1000));
            assert!(warnings.is_empty(), "{transparency}: {zip:?}: {warnings:?}");
        }
    }
    layers[0].rgba[3] = 128;
    for zip in [None, Some(false), Some(true)] {
        layers[0].zip = zip;
        let f = cmyk_file(1200, 1000, &layers, 8, &[]);
        let e = psdlayers::import(&f, false, allowed, cms).err();
        assert!(e.as_deref().is_some_and(|e| e.contains("too large to read")), "{zip:?}: {e:?}");
    }
}

/// ZIP planes retain only the admitted sample bytes, including at sizes where a growing
/// decoder would reserve more. Prediction and raw channels use the same bound.
#[test]
fn zipped_layer_planes_stay_within_the_sample_budget() {
    for depth in [8, 16] {
        for zip in [None, Some(false), Some(true)] {
            let data = channel(191, 1200 * 1000, 1200, depth, false, false, zip);
            let plane = super::psdread::layer_channel(&Part::from(&data[..]), 1000, 1200 * usize::from(depth / 8), false, depth).unwrap();
            let raw = channel(191, 1200 * 1000, 1200, depth, false, false, None);
            assert_eq!(plane, raw[2..], "{depth}: {zip:?}");
            assert!(plane.capacity() <= raw.len() - 2, "the admitted sample bytes cover the retained plane: {depth} {zip:?}");
        }
    }
}

/// ZIP reads stop at the admitted length and reject short or corrupt streams rather than
/// returning a partially initialized plane, with and without prediction.
#[test]
fn zipped_layer_planes_bound_output_and_reject_damaged_data() {
    for zip in [Some(false), Some(true)] {
        let data = channel(191, 4, 4, 8, false, false, zip);
        let plane = super::psdread::layer_channel(&Part::from(&data[..]), 1, 2, false, 8).unwrap();
        assert_eq!(plane, [191, 191]);
        assert!(plane.capacity() <= 2);
        let short = super::psdread::layer_channel(&Part::from(&data[..]), 1, 5, false, 8).unwrap_err();
        assert!(short.contains("cut short"), "{short}");
        let mut corrupt = data;
        corrupt[2] = 0;
        let error = super::psdread::layer_channel(&Part::from(&corrupt[..]), 1, 4, false, 8).unwrap_err();
        assert!(error.contains("can't be read"), "{error}");
    }
}

/// Without a transparency channel, an opaque layer still keeps its inks when they fit, or warns
/// when it comes in as RGB, without reading a transparency plane.
#[test]
fn cmyk_memory_fallback_without_a_transparency_channel() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 1, 1], [0, 0, 0, 255]) }];
    let info = layer_info(&layers, 8, false, false);
    let mut f = cmyk_file(1, 1, &layers, 8, &[]);
    hide_channel(&mut f, &info, 0);
    for (allowed, kept) in [(256, false), (psdlayers::ink_tiff_bytes(4, 0), true)] {
        psdlayers::ALPHA_DECODES.set(0);
        let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
        assert_eq!(psdlayers::ALPHA_DECODES.get(), 0);
        assert_eq!(cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]).is_cmyk(), kept);
        assert_eq!(warnings.is_empty(), kept, "{warnings:?}");
    }
}

/// Opaque CMYK layers whose inks don't fit are read in RGB within 2 GiB at most, also where one
/// image may take more; inks that fit get the larger allowance. The layers declare 30,000 × 20,000
/// pixels and store one, so nothing of that size is made.
#[test]
fn cmyk_layers_past_the_usual_limit_are_not_read_in_rgb() {
    const GB: u64 = 1 << 30;
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let read = |f: &[u8], max: u64| vectorcraft_doc::with_max_raster_alloc(16 * GB, || psdlayers::import(f, false, max, cms)).err();
    let too_large = Some("a layer of the PSD file is too large to read".to_string());
    let layers = [L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 1, 1], [0, 0, 0, 255]) }];
    let huge = |depth: u16| {
        let info = layer_info(&layers, depth, false, false);
        let mut f = cmyk_file(1, 1, &layers, depth, &[]);
        let start = f.windows(info.len()).position(|b| b == info).unwrap();
        hide_channel(&mut f, &info, 0);
        // After the layer count: top, left, bottom and right.
        f[start + 10..start + 18].copy_from_slice(&[20_000u32.to_be_bytes(), 30_000u32.to_be_bytes()].concat());
        f
    };
    // 16-bit inks take 4.8 billion bytes, which don't fit 8 GB with their TIFF, and the RGBA read 8.4
    // billion.
    assert_eq!(read(&huge(16), 8 * GB), too_large);
    // 8-bit inks take 2.4 billion bytes and fit: their one stored pixel is then too short.
    assert_eq!(read(&huge(8), 16 * GB).as_deref(), Some(super::psdread::TRUNCATED));
    // The 16-bit inks and their BigTIFF also fit in 16 GB.
    assert_eq!(read(&huge(16), 16 * GB).as_deref(), Some(super::psdread::TRUNCATED));

    // A solid color over the canvas: its inks and their TIFF don't fit 4 GB, and its RGBA takes 2.4
    // billion bytes.
    let mut fill = layer("Fill", [0; 4], [0; 4]);
    fill.blocks.push((*b"SoCo", descriptor(&[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 60.0), (b"Blck", 20.0)])));
    let mut f = cmyk_file(1, 1, &[fill], 8, &[]);
    // The header's height and width.
    f[14..22].copy_from_slice(&[20_000u32.to_be_bytes(), 30_000u32.to_be_bytes()].concat());
    assert_eq!(read(&f, 4 * GB), too_large);
}

/// A missing ink channel takes the RGB path without a memory warning, even under a small allowance.
#[test]
fn cmyk_layer_with_a_missing_ink_channel_is_rgb_without_a_warning() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for depth in [8, 16] {
        let layers = [L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 1, 1], [0, 0, 0, 255]) }];
        let mut f = cmyk_file(1, 1, &layers, depth, &[]);
        // Transparency is entry 0; magenta is entry 2. The RGB path reads a missing channel as
        // zero, which CMYK's inversion turns into full magenta ink before conversion.
        hide_channel(&mut f, &layer_info(&layers, depth, false, false), 2);
        for allowed in [256, 16 << 20] {
            let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
            assert!(warnings.is_empty(), "{depth}: {warnings:?}");
            let blob = cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]);
            assert!(!blob.is_cmyk());
            assert_eq!(craft_image_codecs::decode(&blob.bytes).unwrap().data(), [64, 255, 192, 255]);
        }
    }
}

/// A merge reads RGB without an ink warning. When its canvas doesn't fit, the layers kept apart
/// count once each, after the failed trial's drawing has been rolled back.
#[test]
fn cmyk_memory_warnings_count_only_layers_kept_after_merge_trials() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for (left, merged) in [(1, true), (100, false)] {
        let lower = L { inks: Some([191, 127, 63, 223]), ..layer("Lower", [0, 0, 1, 1], [0, 0, 0, 255]) };
        let top = L { blend: b"diss", rect: [0, left, 1, left + 1], ..lower.clone() };
        let (doc, warnings) = psdlayers::import(&cmyk_file(101, 1, &[lower, top], 8, &[]), false, 256, cms).unwrap().unwrap();
        assert_eq!(doc.layers.len(), if merged { 1 } else { 2 }, "{warnings:?}");
        let expected = if merged {
            vec![psdlayers::MERGED_WARNING.replace("{modes}", "Dissolve")]
        } else {
            vec![
                "1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed".to_string(),
                "2 CMYK layers came in as RGB: their inks need more memory than allowed".to_string(),
            ]
        };
        assert_eq!(warnings, expected);
    }
}

#[test]
fn damaged_layers_never_panic() {
    let mut masked = layer("Masked", [0, 0, 3, 3], [1, 2, 3, 255]);
    // A vector mask of two subpaths, drawn in channel −2, the user mask on its own, and densities.
    masked.mask = Some(([1, 1, 2, 2], 0, 8 | 16, vec![200]));
    masked.mask_tail = [&user_place([1, 1, 2, 2], 0, 0)[..], &[1 | 4, 200, 100]].concat();
    masked.user_mask = Some(vec![90]);
    masked.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.0, 0.0, 1.0, 1.0), square(2, 0.25, 0.25, 0.5, 0.5)])));
    let layers = [
        layer("A", [0, 0, 3, 3], [255, 0, 0, 255]),
        group_end(),
        masked,
        solid_shape("Shape", 0, &[square(1, 0.0, 0.0, 0.5, 0.5)]),
        L { clipped: true, ..layer("C", [0, 0, 3, 3], [0, 0, 255, 255]) },
        L { blend: b"lbrn", ..layer("D", [0, 0, 2, 2], [9, 9, 9, 255]) },
        group("G", b"pass"),
    ];
    for (rle, psb) in [(false, false), (true, true)] {
        let good = file(3, 3, &layers, 8, rle, psb);
        let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
        assert!(psdlayers::import(&good, true, 1 << 30, cms).unwrap().is_some());
        for i in 0..good.len() {
            for v in [0, 1, 0x7f, 0x80, 0xff] {
                let mut f = good.clone();
                f[i] = v;
                let _ = psdlayers::import(&f, true, 1 << 30, cms);
                let _ = psdlayers::info(&f);
            }
        }
        for n in 0..good.len() {
            let _ = psdlayers::import(&good[..n], true, 1 << 30, cms);
            let _ = psdlayers::info(&good[..n]);
        }
        // A layer past the memory allowed is refused, not read.
        assert!(psdlayers::import(&good, true, 64, cms).unwrap_err().contains("too large"));
    }
    // Many layers that each fit the memory allowed for one image, but not all together (8 bytes a
    // pixel to read an 8 × 8 layer; 4 a pixel decoded, against 8 times the allowance).
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let many: Vec<L> = (0..20).map(|_| layer("x", [0, 0, 8, 8], [1, 2, 3, 255])).collect();
    assert!(psdlayers::import(&file(8, 8, &many[..16], 8, false, false), false, 512, cms).unwrap().is_some());
    let e = psdlayers::import(&file(8, 8, &many, 8, false, false), false, 512, cms).err();
    assert!(e.as_deref().is_some_and(|e| e.contains("take more memory to read than allowed")), "{e:?}");
    // Looking through those layers' transparency for pixels that draw, below an adjustment layer,
    // takes nothing from the allowance.
    let mut clear: Vec<L> = (0..16).map(|_| layer("x", [0, 0, 8, 8], [1, 2, 3, 0])).collect();
    clear.push(adjustment("Invert", b"nvrt", &[]));
    let opened = psdlayers::import(&file(8, 8, &clear, 8, false, false), false, 512, cms);
    assert!(opened.as_ref().is_ok_and(Option::is_some), "{:?}", opened.err());
}

/// A file whose comps or layer settings are damaged, or cut short, reads without a panic: the comps
/// listed, and the layers as each comp records them.
#[test]
fn damaged_layer_comps_never_panic() {
    let good = comps_file();
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let comp = |id| PsdLayerComp { id, name: String::new(), comment: String::new(), visibility: true, position: true, appearance: true };
    let read = |f: &[u8]| {
        let _ = super::psdcomps::comps(f);
        for id in [1, 2, 3] {
            let _ = psdlayers::import_comp(&PsdSource::from(f), true, Some(&comp(id)), 1 << 30, cms);
        }
    };
    assert_eq!(super::psdcomps::comps(&good).unwrap().len(), 3);
    for i in 0..good.len() {
        for v in [0, 1, 0x7f, 0x80, 0xff] {
            let mut f = good.clone();
            f[i] = v;
            read(&f);
        }
    }
    for n in 0..good.len() {
        read(&good[..n]);
    }
}

/// The canvas of a 16 × 16 file, for reading a vector mask alone.
const FRAME: psdvector::Frame = psdvector::Frame { size: (16.0, 16.0), shift: (0.0, 0.0), limit: (1000.0, 1000.0) };

/// The subpaths of a vector mask add, subtract, intersect and exclude in order; one that says −1
/// belongs to the component before it. A first one that subtracts or intersects cuts a full canvas.
#[test]
fn vector_mask_subpaths_combine_as_their_operations_say() {
    // Only in the first square, in both, only in the second, and in neither.
    let points = [(2, 2), (6, 6), (10, 10), (14, 14)];
    let cases = [
        (0, [1, 1], [true, true, true, false]),
        (0, [1, 2], [true, false, false, false]),
        (0, [1, 3], [false, true, false, false]),
        (0, [1, 0], [true, false, true, false]),
        (0, [1, -1], [true, false, true, false]),
        (0, [2, 1], [false, true, true, true]),
        (0, [2, 2], [false, false, false, true]),
        (0, [3, 1], [true, true, true, false]),
        (1, [1, 2], [false, true, true, true]),
    ];
    for (flags, [a, b], want) in cases {
        let data = vector_mask(flags, false, &[square(a, 0.0, 0.0, 0.5, 0.5), square(b, 0.25, 0.25, 0.75, 0.75)]);
        let mask = psdvector::VectorMask::read(&data, FRAME, 255, &mut 100).unwrap().unwrap();
        let (left, top, gray, outside) = mask.gray([0, 0, 16, 16]).unwrap();
        let got = points.map(|(x, y): (i64, i64)| {
            let at = (u32::try_from(x - left), u32::try_from(y - top));
            let v = match at {
                (Ok(x), Ok(y)) if x < gray.width() && y < gray.height() => gray.get_pixel(x, y).0[0],
                _ => outside,
            };
            assert!(matches!(v, 0 | 255), "{flags} {a} {b}: {v} at {x}, {y}");
            v == 255
        });
        assert_eq!(got, want, "flags {flags}, operations {a} and {b}");
    }
}

/// A vector mask without a path hides the layer, unless it starts filled or is inverted. One of
/// another version, cut short, with an unknown operation or a point past the coordinate limit, and
/// one whose subpaths need more knots combined than allowed, can't be read.
#[test]
fn a_vector_mask_that_cant_be_read_is_told_from_an_empty_one() {
    let read = |data: &[u8], allowance: usize| psdvector::VectorMask::read(data, FRAME, 255, &mut { allowance });
    let empty = read(&vector_mask(0, false, &[]), 0).unwrap().expect("an empty path hides the layer");
    assert_eq!(empty.gray([0, 0, 16, 16]).unwrap().3, 0);
    assert!(!empty.is_plain());
    assert!(read(&vector_mask(0, true, &[]), 0).unwrap().is_none());
    assert!(read(&vector_mask(1, false, &[]), 0).unwrap().is_none());
    let one = vector_mask(0, false, &[square(1, 0.0, 0.0, 0.5, 0.5)]);
    assert!(read(&one, 0).unwrap().is_some(), "one component needs no combining");
    let mut version = one.clone();
    version[3] = 2;
    let far = vector_mask(0, false, &[square(1, 0.0, 0.0, 100.0, 0.5)]);
    let operation = vector_mask(0, false, &[square(7, 0.0, 0.0, 0.5, 0.5)]);
    for (what, data) in
        [("version", &version[..]), ("cut short", &one[..one.len() - 26]), ("far", &far), ("operation", &operation), ("no flags", &one[..4])]
    {
        assert!(read(data, 100).is_err(), "{what}");
    }
    let two = vector_mask(0, false, &[square(1, 0.0, 0.0, 0.5, 0.5), square(2, 0.25, 0.25, 0.75, 0.75)]);
    assert!(read(&two, 5).is_err() && read(&two, 100).is_ok());
}

/// The masks of a file that use up the knots one chunk may combine start another while there is
/// memory. One mask never combines more.
#[test]
fn vector_masks_combine_another_chunk_of_knots_when_there_is_memory() {
    let two = vector_mask(0, false, &[square(1, 0.0, 0.0, 0.5, 0.5), square(2, 0.25, 0.25, 0.75, 0.75)]);
    let read = |data: &[u8], free: u64, allowance: &mut usize| {
        with_free(Some(free), None, || psdvector::VectorMask::read(data, FRAME, 255, allowance).is_ok())
    };
    let mut left = 100;
    assert!(read(&two, 0, &mut left), "the first chunk needs no look at the memory");
    let taken = 100 - left;
    let mut left = taken - 1;
    assert!(!read(&two, 0, &mut left));
    assert!(read(&two, 1 << 40, &mut left));
    assert_eq!(left, psdvector::MAX_COMBINED - taken);
    let before = left;
    let many: Vec<PsdSubpath> = (0..psdvector::MAX_COMBINED / 4).map(|_| square(1, 0.0, 0.0, 0.5, 0.5)).collect();
    assert!(!read(&vector_mask(0, false, &many), 1 << 40, &mut left));
    assert_eq!(left, before);
}

/// The layers of a file may decode to more than one chunk's allowance when there is memory for each.
/// Without it, the error says that memory ran out. A file has chunks only for what its data can hold.
#[test]
fn layers_past_one_chunk_open_with_free_memory() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let many: Vec<L> = (0..20).map(|_| layer("x", [0, 0, 8, 8], [1, 2, 3, 255])).collect();
    let bytes = file(8, 8, &many, 8, false, false);
    let read = |free| with_free(Some(free), None, || psdlayers::import(&bytes, false, 512, cms));
    let (doc, warnings) = read(1 << 40).unwrap().unwrap();
    assert_eq!((doc.layers.len(), warnings), (20, vec![]));
    assert_eq!(read(0).err(), Some(SourceError::Memory.to_string()));
    let held = vectorcraft_doc::most_decoded(bytes.len() as u64);
    assert_eq!([held, held - 1].map(|limit| PsdSource::from(&bytes[..]).chunks(limit)), [Chunks::of(1, 1), Chunks::of(2, 1)]);
}

/// Discarded merges can cross the first chunk when free memory is known.
#[cfg(not(target_family = "wasm"))]
#[test]
fn discarded_merges_past_one_chunk_require_known_free_memory() {
    let group_layers = [
        group_end(),
        layer("Clear", [0, 0, 2, 2], [255, 0, 0, 0]),
        knockout(layer("Cut", [0, 0, 2, 2], [0, 0, 255, 255]), 1, 0),
        group("Group", b"norm"),
    ];
    // Each trial spends 224 bytes. Seven trials exceed the 1,536-byte first chunk.
    let layers: Vec<_> = (0..7).flat_map(|_| group_layers.clone()).collect();
    let f = file(2, 2, &layers, 8, false, false);
    let read = |free| with_free(free, None, || psdlayers::import(&f, false, 192, |c| [c[0], c[1], c[2]]));
    assert_eq!(read(Some(1 << 40)).unwrap().unwrap().0.layers.len(), 7);
    assert_eq!(read(None).err().as_deref(), Some("the PSD file's layers take more memory to read than allowed"));
}

/// A merged layer reports a memory error when its cropped image buffer cannot fit.
#[cfg(not(target_family = "wasm"))]
#[test]
fn merged_layers_check_room_for_the_cropped_image() {
    // The first 24 layers decode 768 bytes. The merge allocates a 64-byte canvas and needs
    // another 16 bytes for the cropped image.
    let mut layers = vec![layer("Outside", [0, 0, 2, 4], [1, 2, 3, 255]); 24];
    layers.extend([
        group_end(),
        layer("Left", [0, 0, 1, 1], [1, 2, 3, 255]),
        L { blend: b"lddg", ..layer("Right", [0, 3, 1, 4], [1, 2, 3, 255]) },
        group("Group", b"norm"),
    ]);
    let f = file(4, 2, &layers, 8, false, false);
    let read = |free| with_free(Some(SPARE_MEMORY + free), None, || psdlayers::import(&f, false, 96, |c| [c[0], c[1], c[2]]));
    assert_eq!(read(79).err(), Some(SourceError::Memory.to_string()));
    let (doc, _) = read(80).unwrap().unwrap();
    assert_eq!(name(&doc.layers.last().unwrap().children().unwrap()[0]), "Left + Right");
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn raster_opacity_masks_check_room_for_rgba_past_the_first_chunk() {
    let mut masked = layer("Masked", [0, 0, 4, 4], [1, 2, 3, 255]);
    masked.mask = Some(([0, 0, 10, 10], 0, 0, vec![128; 100]));
    let bytes = file(10, 10, &vec![masked; 26], 8, false, false);
    let read = |free| with_free(Some(SPARE_MEMORY + free), None, || psdlayers::import(&bytes, false, 512, |c| [c[0], c[1], c[2]]));

    assert_eq!(read(499).err(), Some(SourceError::Memory.to_string()));
    assert_eq!(read(800).unwrap().unwrap().0.layers.len(), 26);
}

/// Canceling a layer comp read stops the import.
#[test]
fn canceled_layer_comp_settings_stop_the_import() {
    use vectorcraft_doc::cancel::{CancelToken, Cancelled, scope};

    let one = with_comps(layer("One", [0, 0, 4, 4], [255, 0, 0, 255]), vec![comp_setting(&[1], vec![("enab", D::Bool(false))])]);
    let f = file_in(4, 4, &[one], 8, (false, false), 3, &comps_resource(&[(1, "Hide One", "", 1)]));
    let comp = super::psdcomps::comps(&f).unwrap().remove(0);
    let token = CancelToken::new();
    token.cancel();
    let imported = scope(&token, None, || psdlayers::import_comp(&PsdSource::from(&f), false, Some(&comp), 1 << 20, |c| [c[0], c[1], c[2]]));
    assert_eq!(imported.err(), Some(Cancelled.to_string()));
}

fn slices_file(count: usize) -> Vec<u8> {
    let slices = (0..count).map(|_| D::Obj(vec![("origin", D::Enum("origin", "autoGenerated"))])).collect();
    let data = [7u32.to_be_bytes().as_slice(), &16u32.to_be_bytes(), &desc(&[("slices", D::List(slices))])].concat();
    let mut resource = [b"8BIM".as_slice(), &1050u16.to_be_bytes(), &[0, 0], &(data.len() as u32).to_be_bytes(), &data].concat();
    resource.resize(resource.len().next_multiple_of(2), 0);
    file_in(1, 1, &[], 8, (false, false), 3, &resource)
}

#[test]
fn a_canceled_slice_read_stops_import_and_counting() {
    use vectorcraft_doc::cancel::{CancelToken, Cancelled, scope};

    let bytes = slices_file(1);
    let file = PsdSource::from(&bytes);
    let canvas = craft_geom::Rect::new(0.0, 0.0, 1.0, 1.0);
    let token = CancelToken::new();
    token.cancel();
    scope(&token, None, || {
        assert_eq!(super::psdslices::over(&file, canvas).err(), Some(Cancelled));
        assert_eq!(super::psdslices::count(&file), Err(Cancelled.to_string()));
    });
}

/// A file lists more comps than one chunk holds when there is memory for them, and the settings that a
/// layer has for them may hold more values together than one comp's may.
#[test]
fn a_file_has_more_layer_comps_than_one_chunk_when_there_is_memory_for_them() {
    let comps: Vec<_> = (1..=10_001).map(|id| (id, "Comp", "", 1)).collect();
    // 2,100 entries of more than 100 values each, then the one of the last comp.
    let mut settings: Vec<D> = (0..2_100).map(|_| comp_setting(&[1; 100], vec![])).collect();
    settings.push(comp_setting(&[10_001], vec![("enab", D::Bool(false))]));
    let layers = [with_comps(layer("One", [0, 0, 4, 4], [255, 0, 0, 255]), settings), layer("Two", [0, 0, 4, 4], [0, 255, 0, 255])];
    let f = file_in(16, 16, &layers, 8, (false, false), 3, &comps_resource(&comps));
    let read = |free| with_free(Some(free), None, || super::psdcomps::comps(&f));
    assert_eq!(read(0), Err(SourceError::Memory.to_string()));
    let listed = read(1 << 40).unwrap();
    assert_eq!((listed.len(), listed.last().map(|comp| comp.id)), (10_001, Some(10_001)));
    let read = psdlayers::import_comp(&PsdSource::from(&f[..]), false, listed.last(), 1 << 30, |c| [c[0], c[1], c[2]]).unwrap().unwrap();
    assert_eq!(read.doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Two"], "the comp hides One: {:?}", read.warnings);
}

/// A closed subpath of one knot with both handles drawn out is a loop that shows what it encloses.
/// An open one, and a closed one without both handles, encloses nothing.
#[test]
fn a_loop_of_one_knot_is_part_of_the_vector_mask() {
    let anchor = (0.25, 0.25);
    let read = |closed: bool, pre: (f64, f64), post: (f64, f64)| {
        let knot = PsdKnot { linked: false, pre, anchor, post };
        let data = vector_mask(0, false, &[PsdSubpath { closed, operation: 1, knots: vec![knot] }]);
        psdvector::VectorMask::read(&data, FRAME, 255, &mut 100).unwrap().unwrap()
    };
    // From (4, 4) out to (7, 7) and back.
    let mask = read(true, (0.25, 0.75), (0.75, 0.25));
    assert!(mask.is_plain());
    let (left, top, gray, outside) = mask.gray([0, 0, 16, 16]).unwrap();
    assert_eq!((left, top, outside), (4, 4, 0));
    assert_eq!(gray.get_pixel(1, 1).0[0], 255, "the pixel at 5, 5 is inside the loop");
    for (closed, pre, post) in [(false, (0.25, 0.75), (0.75, 0.25)), (true, anchor, anchor), (true, anchor, (0.75, 0.25))] {
        assert!(!read(closed, pre, post).is_plain(), "{closed} {pre:?} {post:?}");
    }
}

/// A merge whose layer has a vector mask too large to read in the memory allowed isn't made: the
/// layers stay apart and keep their masks. Below a layer in a mode VectorCraft lacks, in an
/// isolated and in a pass-through group, and clipped to a layer.
#[test]
fn a_vector_mask_past_the_memory_allowed_leaves_the_merge_unmade() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let folder = |mode: &'static [u8; 4]| {
        let mut g = group("Folder", mode);
        g.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.0, 0.0, 1.0, 1.0)])));
        g
    };
    let small = |name: &'static str| layer(name, [0, 0, 2, 2], [100, 50, 0, 255]);
    let burn = || L { blend: b"lbrn", ..small("Burn") };
    let normal = "1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed";
    let unclipped = "1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed";
    let cases = [
        ("isolated", vec![group_end(), small("In"), folder(b"norm"), burn()], ["Folder", "Burn"], 0, normal),
        ("pass-through", vec![group_end(), small("In"), folder(b"pass"), burn()], ["Folder", "Burn"], 0, normal),
        ("clipped", vec![small("Base"), group_end(), small("In"), L { clipped: true, ..folder(b"norm") }], ["Base", "Folder"], 1, unclipped),
    ];
    for (what, layers, names, masked, said) in cases {
        let f = file(16, 16, &layers, 8, false, false);
        // The mask's 16 × 16 pixels take 256 bytes; each layer's canvas takes 64.
        let (doc, warnings) = psdlayers::import(&f, false, 200, cms).unwrap_or_else(|e| panic!("{what}: {e}")).unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), names, "{what}: {warnings:?}");
        assert_eq!(warnings, [said], "{what}");
        let mask = doc.layers[masked].extras().mask.as_deref().unwrap_or_else(|| panic!("{what}: no mask"));
        assert_eq!(path_of(&mask.art).0, [0.0, 0.0, 16.0, 16.0], "{what}");
        // With the memory for it, the merge is made.
        let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), [names.join(" + ")], "{what}");
    }
    // A pass-through group that draws nothing doesn't need its mask: the merge around it is made.
    let nothing = |name: &'static str| L { bare: true, ..layer(name, [0, 0, 1, 1], [0; 4]) };
    let f = file(16, 16, &[small("Base"), group_end(), nothing("In"), folder(b"pass"), burn()], 8, false, false);
    let (doc, warnings) = psdlayers::import(&f, false, 200, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Base + Folder + Burn"], "{warnings:?}");
}

/// A merge that would draw a solid color shape without stored pixels in more memory than allowed
/// isn't made: the shape still comes in as its path. Below and in a mode VectorCraft lacks, in a
/// group, on both sides of a clip, and as a knockout.
#[test]
fn a_shape_past_the_memory_allowed_leaves_the_merge_unmade() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let shape = || solid_shape("Shape", 0, &[square(1, 0.0, 0.0, 1.0, 1.0)]);
    let small = |name: &'static str| layer(name, [0, 0, 2, 2], [100, 50, 0, 255]);
    let burn = || L { blend: b"lbrn", ..small("Burn") };
    let normal = "1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed";
    let unclipped = "1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed";
    let cases = [
        ("below", vec![shape(), burn()], ["Shape", "Burn"], 0, normal),
        ("in the mode", vec![small("Base"), L { blend: b"lbrn", ..shape() }], ["Base", "Shape"], 1, normal),
        ("in a group", vec![group_end(), shape(), group("Folder", b"norm"), burn()], ["Folder", "Burn"], 0, normal),
        ("clip base", vec![shape(), L { clipped: true, ..small("Top") }], ["Shape", "Top"], 0, unclipped),
        ("clipped", vec![small("Base"), L { clipped: true, ..shape() }], ["Base", "Shape"], 1, unclipped),
    ];
    let whole = |mut n: &Node| {
        while let Some(kids) = n.children() {
            n = &kids[0];
        }
        assert_eq!(path_of(n), ([0.0, 0.0, 16.0, 16.0], vectorcraft_color::Color::from_display_rgb([1.0, 0.0, 0.0])));
    };
    for (what, layers, names, at, said) in cases {
        let f = file(16, 16, &layers, 8, false, false);
        // The shape's 16 × 16 pixels take 1,024 bytes; each other layer's canvas takes 64.
        let (doc, warnings) = psdlayers::import(&f, false, 200, cms).unwrap_or_else(|e| panic!("{what}: {e}")).unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), names, "{what}: {warnings:?}");
        assert_eq!(warnings, [said], "{what}");
        whole(&doc.layers[at]);
        // With the memory for it, the merge is made.
        let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), [names.join(" + ")], "{what}");
    }
    let layers = [group_end(), small("Lower"), knockout(shape(), 1, 255), group("Group", b"norm")];
    let (doc, warnings) = psdlayers::import(&file(16, 16, &layers, 8, false, false), false, 200, cms).unwrap().unwrap();
    assert_eq!(warnings, ["the knockout of 1 layer wasn't applied"]);
    whole(sublayer(&doc.layers[0], "Shape"));
}

/// A group holding a shape or a mask that never fits the memory allowed isn't drawn again for each
/// merge around it: 40 nested groups, each with a layer in a mode VectorCraft lacks above the next
/// group, walk at most as many layer lists as the file has records.
#[test]
fn groups_past_the_memory_allowed_are_drawn_once_however_deep_they_nest() {
    const LEVELS: usize = 40;
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let small = |name: &'static str| layer(name, [0, 0, 2, 2], [100, 50, 0, 255]);
    let all = [square(1, 0.0, 0.0, 1.0, 1.0)];
    let masked = |blend: &'static [u8; 4]| {
        let mut g = group("Masked", blend);
        g.blocks.push((*b"vmsk", vector_mask(0, false, &all)));
        vec![group_end(), small("In"), g]
    };
    // On a canvas 16 pixels wide, the shape takes 1,024 bytes to read and 4,096 for its canvas, and
    // the mask 256; on one 64 pixels wide, the mask takes 4,096. The last case has a layer below the
    // next group in each one.
    for (case, blend, inner, side, allowed, below) in [
        ("a shape in isolated groups", b"norm", vec![solid_shape("Shape", 0, &all)], 16, 200, false),
        ("a shape in pass-through groups", b"pass", vec![solid_shape("Shape", 0, &all)], 16, 200, false),
        ("a shape whose canvas doesn't fit", b"norm", vec![solid_shape("Shape", 0, &all)], 16, 1500, false),
        ("the mask of an isolated group", b"norm", masked(b"norm"), 16, 200, false),
        ("the mask of a pass-through group", b"pass", masked(b"pass"), 16, 200, false),
        ("the mask of a pass-through group above layers", b"pass", masked(b"pass"), 64, 4000, true),
    ] {
        let mut layers = vec![];
        for _ in 0..LEVELS {
            layers.push(group_end());
            layers.extend(below.then(|| small("Below")));
        }
        layers.extend(inner);
        for _ in 0..LEVELS {
            layers.extend([L { blend: b"lbrn", ..small("Burn") }, group("Group", blend)]);
        }
        psdlayers::WALKS.set((0, layers.len()));
        let imported = psdlayers::import(&file(side, side, &layers, 8, false, false), false, allowed, cms);
        let (walked, _) = psdlayers::WALKS.replace((0, usize::MAX));
        let (doc, warnings) = imported.unwrap_or_else(|e| panic!("{case}: {e}, after {walked} walks for {} records", layers.len())).unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Group"], "{case}: {warnings:?}");
    }
}

/// A group that can't be drawn beside a knockout's canvas is drawn again for a merge that holds
/// less: beside "K", the knockout inside "M" isn't made and leaves pixels for M's mask, which is too
/// large to read; for "Burn" it is made and leaves none.
#[test]
fn a_group_too_large_beside_a_knockout_still_merges_without_it() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let small = |name: &'static str| layer(name, [0, 0, 2, 2], [100, 50, 0, 255]);
    let mut masked = group("M", b"norm");
    masked.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.0, 0.0, 1.0, 1.0)])));
    let layers = [
        group_end(),
        group_end(),
        group_end(),
        small("Lower"),
        knockout(small("Cut"), 1, 0),
        masked,
        group("Folder", b"norm"),
        knockout(small("K"), 1, 255),
        L { blend: b"lbrn", ..small("Burn") },
        group("Outer", b"norm"),
    ];
    let (doc, warnings) = psdlayers::import(&file(16, 16, &layers, 8, false, false), false, 200, cms).unwrap().unwrap();
    let names: Vec<&str> = doc.layers[0].children().unwrap().iter().map(|c| name(c)).collect();
    assert_eq!(names, ["Folder + K + Burn"], "{warnings:?}");
}

/// The same with the mask of a pass-through group: beside "K", "Top" isn't clipped to "P", whose
/// mask is too large to read; for "Burn" it is, and the two leave no pixels for the mask to hide.
#[test]
fn a_pass_through_mask_too_large_beside_a_knockout_still_merges_without_it() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let small = |name: &'static str| layer(name, [0, 0, 2, 2], [100, 50, 0, 255]);
    let mut pass = group("P", b"pass");
    pass.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.0, 0.0, 1.0, 1.0)])));
    let layers = [
        group_end(),
        group_end(),
        group_end(),
        layer("Clear", [0, 0, 2, 2], [100, 50, 0, 0]),
        pass,
        L { clipped: true, ..small("Top") },
        group("Folder", b"norm"),
        knockout(small("K"), 1, 255),
        L { blend: b"lbrn", ..small("Burn") },
        group("Outer", b"norm"),
    ];
    let (doc, warnings) = psdlayers::import(&file(16, 16, &layers, 8, false, false), false, 200, cms).unwrap().unwrap();
    let names: Vec<&str> = doc.layers[0].children().unwrap().iter().map(|c| name(c)).collect();
    assert_eq!(names, ["Folder + K + Burn"], "{warnings:?}");
}

/// A pass-through group that can't be drawn beside the copy of what is below it is still drawn
/// alone: "Cut", a knockout at 0 fill between "Left" and "Right", cuts nothing and isn't said.
#[test]
fn a_group_too_large_onto_a_canvas_is_still_drawn_alone() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let small = |name: &'static str, rect: [i32; 4]| layer(name, rect, [100, 50, 0, 255]);
    let layers = [
        group_end(),
        small("Left", [0, 0, 1, 1]),
        small("Right", [0, 15, 1, 16]),
        group_end(),
        small("Middle", [0, 7, 2, 9]),
        knockout(group("Cut", b"pass"), 1, 0),
        group("Folder", b"norm"),
        L { blend: b"lbrn", ..small("Burn", [0, 0, 1, 1]) },
    ];
    // The canvas of "Left" and "Right" takes 256 bytes, and 32 more while it is made; beside a copy
    // of it, the 64 bytes of Middle's canvas don't fit.
    let (doc, warnings) = psdlayers::import(&file(16, 16, &layers, 8, false, false), false, 288, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Folder", "Burn"], "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("knockout")), "{warnings:?}");
}

/// A merge that would read an opaque CMYK layer as RGBA past the memory allowed isn't made when the
/// layer's inks fit: both layers come in with their inks.
#[test]
fn a_cmyk_layer_whose_rgba_read_doesnt_fit_leaves_the_merge_unmade() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let lower = L { inks: Some([191, 127, 63, 223]), ..layer("Lower", [0, 0, 1000, 1200], [0, 0, 0, 255]) };
    let top = L { blend: b"diss", rect: [0, 0, 1, 1], name: "Top", ..lower.clone() };
    let allowed = psdlayers::ink_tiff_bytes(4 * 1200 * 1000, 0);
    let (doc, warnings) = psdlayers::import(&cmyk_file(1200, 1000, &[lower, top], 8, &[]), false, allowed, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Lower", "Top"], "{warnings:?}");
    assert_eq!(warnings, ["1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed"]);
    let inks: Vec<bool> = doc.layers.iter().map(|l| cmyk_blob(&doc, &l.children().unwrap()[0]).is_cmyk()).collect();
    assert_eq!(inks, [true, true], "each layer keeps its inks");
}

/// A layer left out or drawn without a part of its look is a loss, for one layer and for more. Type that
/// came in as pixels and inks that came in as RGB are not.
#[test]
fn layer_warnings_that_change_the_picture_are_losses() {
    let kept = ["type layer", "CMYK layer"];
    for (one, many) in psdlayers::LAYER_WARNINGS {
        let lost = !kept.iter().any(|k| one.contains(k));
        for note in [one.to_string(), many.replace("{n}", "3")] {
            assert_eq!(psdlayers::is_loss(&note), lost, "{note}");
        }
        assert!(!psdlayers::is_loss(many), "{many}");
    }
}

/// The pixels that a PackBits row of a layer lacks are white, have no ink, and are transparent in the
/// transparency channel. A warning counts the layers.
#[test]
fn pixels_missing_from_rows_of_a_layer_are_blank() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    // The one row of two samples of `v` gives the first one only, in as many bytes as before.
    let shorten = |f: &mut [u8], v: u8| {
        let rows: Vec<usize> = f.windows(7).enumerate().filter(|(_, w)| *w == [0, 1, 0, 3, 1, v, v]).map(|(at, _)| at).collect();
        let [at] = rows[..] else { panic!("{} rows of {v}", rows.len()) };
        f[at + 4..at + 7].copy_from_slice(&[0, v, 128]);
    };
    let layers = [layer("Colors", [0, 0, 1, 2], [10, 20, 40, 201]), layer("Transparency", [0, 0, 1, 2], [60, 70, 80, 202])];
    let mut f = file(2, 1, &layers, 8, true, false);
    for v in [10, 20, 202] {
        shorten(&mut f, v);
    }
    let (doc, warnings) = psdlayers::import(&f, false, 1 << 30, cms).unwrap().unwrap();
    assert_eq!(warnings, ["this PSD file is damaged: the pixels missing from 2 layers came in blank"]);
    let pixels = doc.layers.iter().map(|l| {
        let NodeKind::Image(img) = &l.children().unwrap()[0].kind else { panic!("{} isn't an image", name(l)) };
        craft_image_codecs::decode(&doc.images[&img.key].bytes).unwrap().to_rgba8()
    });
    let pixels: Vec<Vec<u8>> = pixels.collect();
    assert_eq!(pixels[0], [10, 20, 40, 201, 255, 255, 40, 201]);
    assert_eq!((pixels[1][3], pixels[1][7]), (202, 0));

    let inked = L { inks: Some([55, 155, 254, 253]), ..layer("Inks", [0, 0, 1, 2], [0, 0, 0, 255]) };
    let mut f = file_in(2, 1, &[inked], 8, (true, false), 4, &[]);
    shorten(&mut f, 55);
    let (doc, warnings) = psdlayers::import(&f, false, 1 << 30, cms).unwrap().unwrap();
    assert_eq!(warnings, ["this PSD file is damaged: the pixels missing from 1 layer came in blank"]);
    assert_eq!(cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]).cmyk().unwrap().data, [200, 100, 1, 2, 0, 100, 1, 2]);
}

/// The samples that a PackBits row of a layer mask lacks hide the layer, also in an inverted mask, and the same
/// warning counts it.
#[test]
fn samples_missing_from_a_row_of_a_layer_mask_hide_the_layer() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    // Flag bit 2: the mask's values are read inverted.
    for (flags, v) in [(0, 203), (4, 52)] {
        let masked = L { mask: Some(([0, 0, 1, 4], 0, flags, vec![203; 4])), ..layer("Masked", [0, 0, 1, 4], [10, 20, 40, 255]) };
        let mut f = file(4, 1, &[masked], 8, true, false);
        // The four samples are stored raw. A PackBits row with only the first one takes as many bytes.
        let raw: Vec<usize> = f.windows(6).enumerate().filter(|(_, w)| *w == [0, 0, 203, 203, 203, 203]).map(|(at, _)| at).collect();
        let [at] = raw[..] else { panic!("{} masks", raw.len()) };
        f[at..at + 6].copy_from_slice(&[0, 1, 0, 2, 0, 203]);
        let (doc, warnings) = psdlayers::import(&f, false, 1 << 30, cms).unwrap().unwrap();
        assert_eq!(warnings, ["this PSD file is damaged: the pixels missing from 1 layer came in blank"], "flags {flags}");
        let NodeKind::Image(mask) = &doc.layers[0].extras().mask.as_deref().unwrap().art.kind else { panic!("the mask isn't an image") };
        let pixels = craft_image_codecs::decode(&doc.images[&mask.key].bytes).unwrap().to_rgba8();
        assert_eq!(pixels.as_chunks::<4>().0, [[v, v, v, 255], [0, 0, 0, 255], [0, 0, 0, 255], [0, 0, 0, 255]], "flags {flags}");
    }
}

/// The solid color shapes that come in as paths have their colors in the file's own numbers, with the
/// profile of the numbers: RGB in an RGB file and ink amounts in a CMYK file. A shape of a gray file has none.
#[test]
fn the_colors_of_solid_color_shapes_are_in_the_files_numbers() {
    use super::psdlayers::ShapeColor;
    use super::tests_psdread::{gray_profile, icc_resource, swapped_rgb_profile};
    let outline = [square(1, 0.25, 0.25, 0.75, 0.5)];
    let read = |f: &[u8]| psdlayers::import_active(f, false, None).unwrap().unwrap();
    let path = |read: &psdlayers::Layers| read.doc.layers[0].children().unwrap()[0].id;
    let red = [solid_shape("Red", 0, &outline)];

    let icc = swapped_rgb_profile();
    let rgb = read(&file_in(16, 16, &red, 8, (false, false), 3, &icc_resource(&icc)));
    let fills: Vec<_> = rgb.shapes.fills.iter().collect();
    let [(id, ShapeColor::Rgb { numbers, srgb })] = fills[..] else { panic!("{fills:?}") };
    assert_eq!((*id, *numbers), (path(&rgb), Some([1.0, 0.0, 0.0])));
    assert!(srgb[1] > 0.99 && srgb[0] < 0.01, "the profile shows the numbers as green: {srgb:?}");
    assert!(rgb.shapes.icc == icc);

    // Without a profile, a Grayscale color has no numbers of the file's. All colors of a 32-bit file are sRGB.
    let mut half = layer("Gray", [0; 4], [0; 4]);
    half.blocks.push((*b"SoCo", descriptor(&[(b"Gry ", 50.0)])));
    half.blocks.push((*b"vmsk", vector_mask(0, false, &outline)));
    for (depth, gray_numbers) in [(8, None), (16, None), (32, Some([0.5; 3]))] {
        let untagged = read(&file(16, 16, &[solid_shape("Red", 0, &outline), half.clone()], depth, false, false));
        let fills: Vec<_> = untagged.shapes.fills.values().copied().collect();
        let red = ShapeColor::Rgb { numbers: Some([1.0, 0.0, 0.0]), srgb: [1.0, 0.0, 0.0] };
        assert_eq!(fills, [red, ShapeColor::Rgb { numbers: gray_numbers, srgb: [0.5; 3] }], "{depth} bits");
    }

    let mut inks = layer("Inks", [0; 4], [0; 4]);
    inks.blocks.push((*b"SoCo", descriptor(&[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 50.0), (b"Blck", 0.0)])));
    inks.blocks.push((*b"vmsk", vector_mask(0, false, &outline)));
    let (profile, resources) = cmyk_profile_resource();
    let cmyk = read(&cmyk_file(16, 16, &[inks], 8, &resources));
    let fills: Vec<_> = cmyk.shapes.fills.iter().collect();
    let [(id, ShapeColor::Cmyk(amounts))] = fills[..] else { panic!("{fills:?}") };
    assert_eq!((*id, *amounts), (path(&cmyk), [0.0, 1.0, 0.5, 0.0]));
    assert!(cmyk.shapes.icc == *profile);

    let gray = read(&file_in(16, 16, &red, 8, (false, false), 1, &icc_resource(&gray_profile(&[461]))));
    assert!(matches!(gray.doc.layers[0].children().unwrap()[0].kind, NodeKind::Path { .. }));
    assert!(gray.shapes.fills.is_empty() && gray.shapes.icc.is_empty(), "{:?}", gray.shapes);
}

/// Parts of the chosen layer comp that weren't applied, layers that couldn't be checked and slices that
/// can't be read are losses. A slice without a place on the canvas is not.
#[test]
fn comp_check_and_slice_warnings_are_losses() {
    for (one, many) in [psdlayers::COMP_SETTINGS_UNREAD, psdlayers::PLACED_LAYER_COMPS] {
        for note in [one.to_string(), many.replace("{n}", "3")] {
            assert!(psdlayers::is_loss(&note), "{note}");
        }
        assert!(!psdlayers::is_loss(many), "{many}");
    }
    assert!(psdlayers::is_loss(psdlayers::UNCHECKED_WARNING));
    assert!(psdlayers::is_loss(&format!("{}cut short) and were left out", psdslices::SLICES_UNREAD)));
    assert!(!psdlayers::is_loss("1 slice lies outside the canvas or has no size and was left out"));
}

/// The vector masks of the layers that show are read before those of hidden layers and of the
/// layers in hidden groups, which would otherwise use up what the file's masks may take.
#[test]
fn layers_that_show_come_before_hidden_ones() {
    use psdlayers::Item;
    let items = [Item::Group(2, vec![Item::Layer(0), Item::Layer(1)]), Item::Layer(3), Item::Group(5, vec![Item::Layer(4)])];
    assert_eq!(psdlayers::shown_first(&items, &|i| matches!(i, 2 | 4)), [3, 5, 2, 0, 1, 4]);
}
