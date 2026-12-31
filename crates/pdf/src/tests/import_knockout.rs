//! Elements of a knockout group that hold opacities and soft masks: each hides the art of the group
//! below it, whatever its opacity (ISO 32000-1, 11.4.6 and 11.6.4.4), and its objects stay paths.

use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::{Document, Knockout, Node, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
use vectorcraft_testkit::raster::{assert_rgb, render_artboard};

use crate::tests_import_fidelity::stream;
use crate::*;

/// A green square over the whole page, and a small black one in its top right corner.
const UNDER: &str = "0 0.5 0 rg 0 0 100 100 re f";
const BESIDE: &str = "0 g 90 90 5 5 re f";
/// The color of [`UNDER`].
const GREEN: [u8; 3] = [0, 128, 0];
const WHITE: [u8; 3] = [255; 3];

/// A page that draws `below` and then a knockout group, or a plain one without `knockout`: `other`, then
/// `ops`. /X1 is the group `inner`: its flags, the width of its box and what it draws. The graphics states
/// /H and /Q are 50% and 25% opaque, /M multiplies, /HM and /QM do both, and /A takes alpha as shape. The soft mask of /S is 50%
/// left of x = 30, that of /B hides what is right of x = 60, and that of /G goes from 25% at x = 0 to 75%
/// at x = 100. The pattern /L is a blue gradient along the same line, and /C one that paints only from x = 10
/// to 80.
fn page(below: &str, knockout: bool, other: &str, ops: &str, inner: (&str, u32, &str)) -> ImportReport {
    page_with(below, knockout, &format!("{other} {ops}"), &[inner])
}

/// [`page`] with several such groups: the group of the page draws `ops`, /X1 is the first of `forms`, /X2
/// the second and so on.
fn page_with(below: &str, knockout: bool, ops: &str, forms: &[(&str, u32, &str)]) -> ImportReport {
    let x = first_extra(1);
    let named: String = (1..=forms.len()).map(|i| format!("/X{i} {} 0 R ", x + i)).collect();
    let gradient = |space: &str, c0: &str, c1: &str| {
        format!(
            "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >> >>"
        )
    };
    let blue = gradient("/DeviceRGB", "0 0 1", "0 0 1");
    let cut = blue.replace("[0 0 100 0] /Extend [true true]", "[10 0 80 0] /Extend [false false]");
    let mask = |i: usize| format!("/SMask << /S /Luminosity /G {} 0 R >>", x + forms.len() + i);
    let resources = format!(
        "/XObject << {named} >> /Pattern << /L << /PatternType 2 /Shading {blue} >> /C << /PatternType 2 /Shading {cut} >> >> /ExtGState << /A << /AIS true >> /H << /ca 0.5 /CA 0.5 >> /Q << /ca 0.25 >> /M << /BM /Multiply >> /HM << /ca 0.5 /BM /Multiply >> /QM << /ca 0.25 /BM /Multiply >> /S << {} >> /B << {} >> /G << {} >> >>",
        mask(1),
        mask(2),
        mask(3)
    );
    let group = |flags: &str, width: u32, ops: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 {width} 100] /Group << /S /Transparency {flags} >> /Resources << {resources} >>"),
            ops,
        )
    };
    let mask_art = |ops: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Shading << /F {} >> >>",
                gradient("/DeviceGray", "0.25", "0.75")
            ),
            ops,
        )
    };
    let mut extra = vec![group(if knockout { "/K true" } else { "" }, 100, ops)];
    extra.extend(forms.iter().map(|(flags, width, ops)| group(flags, *width, ops)));
    extra.extend(["0.5 g 0 0 30 100 re f 1 g 30 0 70 100 re f", "1 g 0 0 60 100 re f", "/F sh"].map(mask_art));
    let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
    let page = PdfPage { resources: format!("/XObject << /X0 {x} 0 R >>"), ..PdfPage::new(100.0, 100.0, &format!("{below} /X0 Do")) };
    import_with_report(&pdf_with(&[page], &extra, None), &ImportOptions::default()).unwrap()
}

/// `ops` in the knockout group of [`page`] after `other`.
fn drawn_after(other: &str, ops: &str, inner: (&str, u32, &str)) -> Document {
    page("", true, other, ops, inner).document
}

fn all(d: &Document) -> Vec<Node> {
    let mut out = vec![];
    d.walk(|n| out.push(n.clone()));
    out
}

/// The colors at 50 pt of the height, each at its x.
fn assert_colors(d: &Document, colors: &[(u32, [u8; 3])]) {
    let drawn = render_artboard(d);
    for (at, want) in colors {
        assert_rgb(&drawn, *at, 50, *want, 5);
    }
}

/// How many objects of `d` have an opacity mask.
fn masks(d: &Document) -> usize {
    all(d).iter().filter(|n| n.extras().mask.is_some()).count()
}

/// How many objects each group of `d` with the knockout flag `knockout` holds, and how many images there
/// are.
fn groups(d: &Document, knockout: Knockout) -> (Vec<usize>, usize) {
    let nodes = all(d);
    let held = nodes.iter().filter(|n| n.knockout == knockout).filter_map(|n| n.children().map(Vec::len)).collect();
    (held, nodes.iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).count())
}

fn shows_below(r: &ImportReport) -> bool {
    r.warnings.iter().any(|w| w == crate::import::GROUP_SHOWS_BELOW)
}

/// A form with an opacity or a soft mask round one see-through object that the form's box cuts hides the
/// art below it, as it does when the box holds the object.
#[test]
fn a_see_through_object_cut_by_the_box_of_a_form_hides_the_art_of_a_knockout_group_below_it() {
    let blue = "/H gs 0 0 1 rg 10 40 70 20 re f";
    // Half of the opacity 50% is 25%, 255 - 0.25 * 255 = 191.
    let (quarter, half) = ([191, 191, 255], [128, 128, 255]);
    for (state, colors) in [("H", [quarter, quarter]), ("S", [quarter, half])] {
        for (other, beside) in [(UNDER, GREEN), (BESIDE, WHITE)] {
            for (width, at_70) in [(60, beside), (100, colors[1])] {
                let d = drawn_after(other, &format!("/{state} gs /X1 Do"), ("", width, blue));
                assert_colors(&d, &[(5, beside), (20, colors[0]), (50, colors[1]), (70, at_70), (85, beside)]);
                assert_eq!(groups(&d, Knockout::On), (vec![2], 0), "{state}, {width}");
            }
        }
    }
}

/// An object or a group with a soft mask, alone in a form with another one, hides the art of the knockout
/// group below it also where its own mask hides it: one opacity mask is both. The box of the form cuts it or
/// not.
#[test]
fn a_masked_object_or_group_alone_in_a_masked_form_hides_the_art_of_a_knockout_group_below_it() {
    let (quarter, half) = ([191, 191, 255], [128, 128, 255]);
    let blue = "0 0 1 rg 10 40 70 20 re f";
    for width in [50, 100] {
        let d = drawn_after(UNDER, "/S gs /X1 Do", ("", width, &format!("/B gs /H gs {blue}")));
        // Right of x = 60 its own mask hides the object.
        let [at_55, at_70] = if width == 50 { [GREEN; 2] } else { [half, WHITE] };
        assert_colors(&d, &[(5, GREEN), (20, quarter), (45, half), (55, at_55), (70, at_70), (85, GREEN)]);
        assert_eq!(masks(&d), 1, "{width}");
    }
    // The outer form and the inner one, each at 50% left of x = 30, round the object with its own mask.
    let d = page_with("", true, &format!("{UNDER} /S gs /X1 Do"), &[("", 100, "/S gs /X2 Do"), ("", 100, &format!("/B gs {blue}"))]).document;
    assert_colors(&d, &[(5, GREEN), (20, quarter), (45, [0, 0, 255]), (70, WHITE), (85, GREEN)]);
    assert_eq!(masks(&d), 1);
    // A group of two objects.
    let two = "0 0 1 rg 10 40 20 20 re f 1 0 0 rg 50 40 30 20 re f";
    let d = page_with("", true, &format!("{UNDER} /S gs /X1 Do"), &[("", 100, "/B gs /X2 Do"), ("", 100, two)]).document;
    assert_colors(&d, &[(5, GREEN), (20, half), (40, GREEN), (55, [255, 0, 0]), (70, WHITE), (85, GREEN)]);
    assert_eq!((masks(&d), groups(&d, Knockout::Off)), (1, (vec![2], 0)));
    // The same two drawn through that mask with no form of their own, in one masked form and in two.
    let masked = format!("/B gs {two}");
    for (outer, blue) in [(masked.as_str(), half), ("/S gs /X2 Do", quarter)] {
        let r = page_with("", true, &format!("{UNDER} /S gs /X1 Do"), &[("", 100, outer), ("", 100, &masked)]);
        assert!(!masks_apart(&r), "{outer}: {:?}", r.warnings);
        assert_colors(&r.document, &[(5, GREEN), (20, blue), (40, GREEN), (55, [255, 0, 0]), (70, WHITE), (85, GREEN)]);
        assert_eq!((masks(&r.document), groups(&r.document, Knockout::Off)), (1, (vec![2], 0)), "{outer}");
    }
}

/// An object that the import cuts with a clip group, a gradient that ends inside its path, hides the art below
/// it in the same way: alone in a masked form, in two of them, and where the box of the inner form cuts it. So
/// does a path that this box cuts.
#[test]
fn a_masked_object_in_a_clip_alone_in_a_masked_form_hides_the_art_of_a_knockout_group_below_it() {
    let _held = crate::tests_import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (eighth, quarter, half) = ([223, 223, 255], [191, 191, 255], [128, 128, 255]);
    let gradient = "/B gs /H gs /Pattern cs /C scn 0 40 100 20 re f";
    let path = "/B gs /H gs 0 0 1 rg 10 40 75 20 re f";
    let nested = "/S gs /X2 Do";
    for (outer, width, inner, blue) in
        [(gradient, 100, "", quarter), (nested, 100, gradient, eighth), (nested, 75, gradient, eighth), (nested, 75, path, eighth)]
    {
        let r = page_with("", true, &format!("{UNDER} /S gs /X1 Do"), &[("", 100, outer), ("", width, inner)]);
        let what = format!("{outer} {width} {inner}");
        assert!(!masks_apart(&r), "{what}: {:?}", r.warnings);
        assert_colors(&r.document, &[(5, GREEN), (20, blue), (45, half), (70, WHITE), (85, GREEN)]);
        assert_eq!(masks(&r.document), 1, "{what}");
    }
}

/// Does the import say that art with a soft mask stays in a form with a transparency of its own over other
/// art of a knockout group?
fn masks_apart(r: &ImportReport) -> bool {
    r.warnings.iter().any(|w| w == crate::import::MASKS_SHOW_BELOW)
}

/// A form and its only object keep their masks and blend modes when both blend. So do a form that blends and
/// its only group, whether that blends or not. The import warns when the form is over other art of the
/// knockout group.
#[test]
fn separate_soft_masks_over_other_art_of_a_knockout_group_are_noted() {
    let inner = ("", 100, "/B gs /QM gs 0 0 1 rg 10 40 70 20 re f");
    let group = ("", 100, "/B gs 0 0 1 rg 10 40 20 20 re f 1 0 0 rg 50 40 30 20 re f");
    for (inner, blended) in [(inner, 2), (group, 1)] {
        for (other, warns) in [(UNDER, true), (BESIDE, false)] {
            let r = page("", true, other, "/S gs /M gs /X1 Do", inner);
            assert_eq!(masks_apart(&r), warns, "{other} {}: {:?}", inner.2, r.warnings);
            let d = r.document;
            assert_eq!(masks(&d), 2, "{other} {}", inner.2);
            assert_eq!(all(&d).iter().filter(|n| n.blend == BlendMode::Multiply).count(), blended, "{other} {}", inner.2);
        }
        let r = page("", true, UNDER, "/S gs /X1 Do", inner);
        assert!(!masks_apart(&r), "{}: {:?}", inner.2, r.warnings);
    }
}

/// The import warns of a masked group that stays in a form that blends. A form with no mask stays round an
/// opaque group and round one that blends, also inside one more form. Round a see-through group in Normal
/// mode it does not, with or without a mask of its own, whether the objects have one opacity or two, and that
/// group hides the art below. There is no warning for art that is only between the objects of the group.
#[test]
fn a_masked_group_that_stays_in_a_blended_form_over_other_art_of_a_knockout_group_is_noted() {
    let even = "/H gs 0 0 1 rg 10 40 20 20 re f 1 0 0 rg 50 40 30 20 re f";
    let uneven = "/H gs 0 0 1 rg 10 40 20 20 re f /Q gs 1 0 0 rg 50 40 30 20 re f";
    let opaque = "0 0 1 rg 10 40 20 20 re f 1 0 0 rg 50 40 30 20 re f";
    let (even_run, uneven_run, opaque_run) = (format!("/B gs {even}"), format!("/B gs {uneven}"), format!("/B gs {opaque}"));
    let blended = "/B gs /M gs /X2 Do";
    // The color of the blue square where the group does not stay in the form.
    let (quarter, half) = ([191, 191, 255], [128, 128, 255]);
    let cases = [
        // The masks of the form and of the objects are one on each object.
        ("/S gs /M gs", even_run.as_str(), "", Some(quarter)),
        ("/S gs /M gs", uneven_run.as_str(), "", Some(quarter)),
        ("/M gs", opaque_run.as_str(), "", None),
        ("/M gs", blended, even, None),
        ("/M gs", even_run.as_str(), "", Some(half)),
        ("/M gs", uneven_run.as_str(), "", Some(half)),
    ];
    for (state, outer, inner, blue) in cases {
        for (other, over) in [(UNDER, true), (BESIDE, false)] {
            let r = page_with("", true, &format!("{other} {state} /X1 Do"), &[("", 100, outer), ("", 100, inner)]);
            assert_eq!(masks_apart(&r), blue.is_none() && over, "{other} {state} {outer}: {:?}", r.warnings);
            if let Some(blue) = blue {
                // Right of x = 60 the mask hides the group.
                let beside = if over { GREEN } else { WHITE };
                assert_colors(&r.document, &[(5, beside), (20, blue), (40, beside), (70, WHITE), (85, beside)]);
            }
        }
    }
    let between = "0 g 35 45 10 10 re f";
    for (other, over) in [(UNDER, true), (between, false)] {
        let forms = [("", 100, "/M gs /X2 Do"), ("", 100, "/B gs /M gs /X3 Do"), ("", 100, even)];
        let r = page_with("", true, &format!("{other} /H gs /X1 Do"), &forms);
        assert_eq!(masks_apart(&r), over, "{other}: {:?}", r.warnings);
        // The extra mark keeps the opacity of /X4 on its own group inside the masked /X3 form.
        let nested = [forms[0], forms[1], ("", 100, "0 g 10 10 5 5 re f /H gs /X4 Do"), ("", 100, opaque)];
        let r = page_with("", true, &format!("{other} /H gs /X1 Do"), &nested);
        assert_eq!(masks_apart(&r), over, "nested over {other}: {:?}", r.warnings);
        let r = page("", true, other, "/M gs /X1 Do", ("", 100, &opaque_run));
        assert_eq!(masks_apart(&r), over, "{other}: {:?}", r.warnings);
        for inner in [opaque_run.as_str(), even_run.as_str()] {
            let forms = [("", 100, "/M gs /X2 Do"), ("", 100, inner)];
            let r = page_with("", true, &format!("{other} /S gs /M gs /X1 Do"), &forms);
            assert_eq!(masks_apart(&r), over, "{other} {inner}: {:?}", r.warnings);
            // The knockout group takes the blended form apart when the form round it has only an opacity.
            let r = page_with("", true, &format!("{other} /H gs /X1 Do"), &forms);
            assert!(!masks_apart(&r), "{other} {inner}: {:?}", r.warnings);
        }
    }
}

/// Without a knockout group round it, the object in the box keeps its opacity and the form its own, and
/// the art below shows through both.
#[test]
fn a_see_through_object_in_the_box_of_a_form_outside_a_knockout_group_keeps_its_opacity() {
    let d = page("", false, UNDER, "/H gs /X1 Do", ("", 60, "/H gs 0 0 1 rg 10 40 70 20 re f")).document;
    assert_eq!(groups(&d, Knockout::On), (vec![], 0));
    let fills: Vec<f32> = all(&d).iter().filter_map(|n| n.appearance.fill().map(|f| (f.opacity * 100.0).round())).collect();
    assert_eq!(fills, [100.0, 50.0]);
    // A quarter of blue on the green.
    assert_colors(&d, &[(5, GREEN), (20, [0, 96, 64]), (50, [0, 96, 64]), (70, GREEN)]);
}

/// Objects drawn one after another through one soft mask hide the art below each of them. Those of one
/// opacity keep one mask on their group. Those that differ have a mask each.
#[test]
fn objects_that_share_a_soft_mask_hide_the_art_of_a_knockout_group_below_them() {
    let squares = |second: &str| format!("/S gs /H gs 1 0 0 rg 10 40 15 20 re f /{second} gs 0 0 1 rg 60 40 20 20 re f");
    // The mask takes half of the red.
    let red = [255, 191, 191];
    for (second, blue, apart) in [("H", [128, 128, 255], 1), ("Q", [191, 191, 255], 2)] {
        for (other, beside, masked) in [(UNDER, GREEN, apart), (BESIDE, WHITE, 1)] {
            let d = drawn_after(other, &squares(second), ("", 100, ""));
            assert_colors(&d, &[(5, beside), (17, red), (50, beside), (70, blue), (85, beside)]);
            assert_eq!(masks(&d), masked, "{second} after {other}");
            assert_eq!(groups(&d, Knockout::On).1, 0, "no image");
        }
    }
}

/// Objects that overlap under one mask that is only black and white, drawn straight in a knockout group
/// with nothing else in it, replace each other.
#[test]
fn objects_that_overlap_under_one_mask_in_a_knockout_group_replace_each_other() {
    let ops = "/B gs /H gs 1 0 0 rg 10 40 40 20 re f 0 0 1 rg 30 40 40 20 re f";
    let d = drawn_after("", ops, ("", 100, ""));
    assert_colors(&d, &[(5, WHITE), (20, [255, 128, 128]), (40, [128, 128, 255]), (55, [128, 128, 255]), (65, WHITE)]);
    assert_eq!((masks(&d), groups(&d, Knockout::On)), (1, (vec![2], 0)));
}

/// A gradient under a soft mask that is a gradient along the same line keeps the mask where other art of
/// its knockout group is below it: in the opacity of its stops it would let that art show. With no art
/// below, the stops take it.
#[test]
fn a_gradient_that_fades_in_a_knockout_group_hides_the_art_below_it() {
    let _held = crate::tests_import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let blue = "/Pattern cs /L scn 10 40 80 20 re f";
    for (ops, inner) in [(format!("/G gs {blue}"), ""), ("/G gs /X1 Do".to_string(), blue)] {
        for (other, beside, masked) in [(UNDER, GREEN, 1), (BESIDE, WHITE, 0)] {
            let d = drawn_after(other, &ops, ("", 100, inner));
            // The mask is 25% + 50% * x / 100: 35% at x = 20, half at 50 and 65% at 80.
            assert_colors(&d, &[(5, beside), (20, [165, 165, 255]), (50, [127, 127, 255]), (80, [88, 88, 255])]);
            assert_eq!(masks(&d), masked, "{ops} after {other}");
            let faded = all(&d)
                .iter()
                .filter_map(|n| n.appearance.fill())
                .filter(|f| matches!(&f.paint, Paint::Gradient(g) if g.gradient.stops.iter().any(|s| s.opacity < 0.999)))
                .count();
            assert_eq!(faded, 1 - masked, "{ops} after {other}");
        }
    }
}

/// The objects of a knockout group in another one that differ in opacity hide the art below them also when
/// the inner group is isolated, and when it has a blend mode or a soft mask and so has one of them.
#[test]
fn the_objects_of_an_isolated_or_blended_knockout_group_in_a_knockout_group_hide_the_art_below_them() {
    let yellow = "1 1 0 rg 0 0 100 100 re f";
    let two = |first: &str, first_color: &str, second: &str, second_color: &str| {
        format!("q {first} {first_color} rg 10 40 20 20 re f Q {second} {second_color} rg 60 40 20 20 re f")
    };
    let cases = [
        // Isolated, blue does not multiply with the yellow of the page: 50% of each. Red is at 25%.
        ("isolated", yellow, "", "/K true /I true", two("/HM gs", "0 0 1", "/Q gs", "1 0 0"), [[128, 128, 128], [255, 191, 0]]),
        // Blue multiplied with yellow is black, and cyan green.
        ("blended", yellow, "/M gs", "/K true", two("/HM gs", "0 0 1", "/QM gs", "0 1 1"), [[128, 128, 0], [191, 255, 0]]),
        // Half of blue at 50%, and red at 25%.
        ("masked", "", "/S gs", "/K true", two("/B gs /H gs", "0 0 1", "/Q gs", "1 0 0"), [[191, 191, 255], [255, 191, 191]]),
    ];
    for (case, below, state, flags, ops, [first, second]) in cases {
        let d = page(below, true, UNDER, &format!("{state} /X1 Do"), (flags, 100, &ops)).document;
        assert_colors(&d, &[(5, GREEN), (20, first), (50, GREEN), (70, second), (85, GREEN)]);
        let paths = all(&d).iter().filter(|n| matches!(n.kind, NodeKind::Path { clipping: false, .. })).count();
        assert_eq!(groups(&d, Knockout::On).1, 0, "{case}: no image");
        assert!(paths >= 3, "{case}: the square below and the two objects: {paths}");
    }
}

/// A knockout group with a soft mask stays whole when an object with a mask of its own overlaps an earlier
/// one of the group: that one is hidden also where the mask hides the object.
#[test]
fn a_masked_knockout_group_keeps_its_masked_object_from_revealing_an_earlier_sibling() {
    let art = "q /H gs 1 0 0 rg 10 40 75 20 re f Q /B gs /Q gs 0 0 1 rg 40 40 40 20 re f";
    let d = drawn_after(BESIDE, "/S gs /X1 Do", ("/K true", 100, art));
    assert_colors(&d, &[(35, [255, 128, 128]), (50, [191, 191, 255]), (70, WHITE)]);
    assert!(all(&d).iter().any(|n| n.knockout == Knockout::On && n.extras().mask.is_some() && n.children().is_some_and(|c| c.len() == 2)));
}

/// A see-through form whose objects do not overlap hides the art of the knockout group below each of them,
/// and stays one group where no art is below it.
#[test]
fn the_objects_of_a_see_through_form_hide_the_art_of_a_knockout_group_below_them() {
    let apart = "/H gs 0 0 1 rg 10 40 20 20 re f /Q gs 1 0 0 rg 60 40 20 20 re f";
    // At half of their own opacities: 25% and 12.5%.
    let (blue, red) = ([191, 191, 255], [255, 223, 223]);
    for (other, beside, elements, off) in [(UNDER, GREEN, vec![3], vec![]), (BESIDE, WHITE, vec![2], vec![2])] {
        let r = page("", true, other, "/H gs /X1 Do", ("", 100, apart));
        assert!(!shows_below(&r), "{other}: {:?}", r.warnings);
        let d = r.document;
        assert_colors(&d, &[(5, beside), (20, blue), (50, beside), (70, red), (85, beside)]);
        assert_eq!((groups(&d, Knockout::On).0, groups(&d, Knockout::Off).0), (elements, off), "{other}");
    }
    // The two overlap past the box of the form only.
    let past_the_box = "/H gs 0 0 1 rg 10 40 80 20 re f /Q gs 1 0 0 rg 60 40 35 20 re f";
    let r = page("", true, UNDER, "/H gs /X1 Do", ("", 55, past_the_box));
    assert!(!shows_below(&r), "{:?}", r.warnings);
    assert_colors(&r.document, &[(5, GREEN), (20, blue), (50, blue), (70, GREEN)]);
}

/// The objects of a see-through form drawn in another form hide the art of the knockout group below them
/// too: alone in that form, beside another object of it, in one with no transparency of its own, and
/// where the objects share a soft mask in place of the inner form. With no art below, the inner form
/// stays one group.
#[test]
fn the_objects_of_a_see_through_form_in_another_form_hide_the_art_of_a_knockout_group_below_them() {
    let apart = "/H gs 0 0 1 rg 10 40 20 20 re f /Q gs 1 0 0 rg 60 40 20 20 re f";
    let masked = format!("/S gs {apart}");
    let (faint_blue, faint_red) = ([223, 223, 255], [255, 239, 239]);
    // The black square at x = 84 is at 50% in the form that has 50%.
    let cases = [
        ("alone", "/H gs /X1 Do", "/H gs /X2 Do", faint_blue, faint_red, None, 3),
        ("beside another", "/H gs /X1 Do", "/H gs /X2 Do 0 g 84 40 8 20 re f", faint_blue, faint_red, Some([191; 3]), 4),
        ("in a plain form", "/X1 Do", "/H gs /X2 Do", [191, 191, 255], [255, 223, 223], None, 3),
        ("under one mask", "/H gs /X1 Do", masked.as_str(), faint_blue, [255, 223, 223], None, 3),
    ];
    for (case, ops, outer, blue, red, black, elements) in cases {
        let r = page_with("", true, &format!("{UNDER} {ops}"), &[("", 100, outer), ("", 100, apart)]);
        assert!(!shows_below(&r), "{case}: {:?}", r.warnings);
        assert_eq!(groups(&r.document, Knockout::On), (vec![elements], 0), "{case}");
        assert_colors(&r.document, &[(5, GREEN), (20, blue), (50, GREEN), (70, red), (88, black.unwrap_or(GREEN))]);
        let r = page_with("", true, &format!("{BESIDE} {ops}"), &[("", 100, outer), ("", 100, apart)]);
        assert!(!shows_below(&r), "{case}: {:?}", r.warnings);
        assert_colors(&r.document, &[(5, WHITE), (20, blue), (50, WHITE), (70, red), (88, black.unwrap_or(WHITE))]);
    }
    // Where the objects of the inner form overlap, both forms are one group, and the green shows.
    let overlapping = "/H gs 0 0 1 rg 10 40 40 20 re f 1 0 0 rg 30 40 40 20 re f";
    for (other, noted) in [(UNDER, true), (BESIDE, false)] {
        let r = page_with("", true, &format!("{other} /H gs /X1 Do"), &[("", 100, "/H gs /X2 Do"), ("", 100, overlapping)]);
        assert_eq!(shows_below(&r), noted, "{other}: {:?}", r.warnings);
        assert_eq!(groups(&r.document, Knockout::Off), (vec![2], 0), "{other}");
    }
}

/// An object with a soft mask beside another one in a see-through form hides the art of the knockout group
/// below it also where the mask hides the object.
#[test]
fn a_masked_object_beside_another_in_a_see_through_form_hides_the_art_of_a_knockout_group_below_it() {
    let art = "q /B gs 0 0 1 rg 50 40 20 20 re f Q 1 0 0 rg 80 40 10 20 re f";
    let above = "0 g 85 90 5 5 re f";
    // Right of the box of the form, under the part of the masked object that the box cuts off.
    let cut = "q /B gs 0 0 1 rg 50 40 20 20 re f Q 1 0 0 rg 10 40 10 20 re f";
    let r = page("", true, "0 g 62 45 5 10 re f", "/S gs /X1 Do", ("/K true", 60, cut));
    assert!(!masks_apart(&r), "{:?}", r.warnings);
    // An object that blends in a form that does too keeps its mask in the form.
    let blended = art.replace("/B gs", "/B gs /M gs");
    for flags in ["", "/K true"] {
        for (other, ops, art, warns) in [
            (UNDER, "/S gs /X1 Do", art, false),
            (UNDER, "/S gs /M gs /X1 Do", blended.as_str(), true),
            (above, "/S gs /M gs /X1 Do", blended.as_str(), false),
            (UNDER, "/H gs /X1 Do", art, false),
        ] {
            let r = page("", true, other, ops, (flags, 100, art));
            assert_eq!(masks_apart(&r), warns, "{flags} {other} {ops}: {:?}", r.warnings);
        }
        // The masks of the form and of the object are one on the object, and the red square has a copy.
        let d = drawn_after(UNDER, "/S gs /X1 Do", (flags, 100, art));
        assert_colors(&d, &[(40, GREEN), (55, [0, 0, 255]), (65, WHITE), (85, [255, 0, 0]), (95, GREEN)]);
        assert_eq!((groups(&d, Knockout::On), masks(&d)), ((vec![3], 0), 2), "{flags}");
    }
    let d = drawn_after(UNDER, "/H gs /X1 Do", ("", 100, art));
    assert_colors(&d, &[(30, GREEN), (55, [128, 128, 255]), (65, WHITE), (85, [255, 128, 128]), (95, GREEN)]);
    assert_eq!((groups(&d, Knockout::On), masks(&d)), ((vec![3], 0), 1));
    // A masked object over another one of the form keeps its mask in the form, which stays one object.
    let overlapping = "1 0 0 rg 40 40 20 20 re f /B gs 0 0 1 rg 50 40 20 20 re f";
    let r = page("", true, UNDER, "/S gs /X1 Do", ("/K true", 100, overlapping));
    assert!(masks_apart(&r), "{:?}", r.warnings);
    assert_eq!(groups(&r.document, Knockout::On), (vec![2, 2], 0));
}

/// A fill and a stroke drawn one after the other in a form show through each other when the form and the
/// path have a soft mask each, when the box of the form cuts the path and when the form holds another
/// object. The import says so when they are over other art of the knockout group.
#[test]
fn a_fill_shows_through_its_stroke_in_a_see_through_form_in_a_knockout_group() {
    let path = "0 0 1 rg 0 0 1 RG 20 w 20 30 40 40 re f 20 30 40 40 re S";
    // The stroke is from x = 50 to 70, half of it over the fill: 255 * 0.25 = 64, and halfway from there
    // to white in the form at 50%.
    let cases = [
        ("/S gs", 100, format!("/B gs /H gs {path}"), [[128, 128, 255], [64, 64, 255], WHITE]),
        ("/H gs", 65, format!("/H gs {path}"), [[191, 191, 255], [159, 159, 255], [191, 191, 255]]),
        ("/H gs", 100, format!("/H gs {path} 80 40 5 20 re f"), [[191, 191, 255], [159, 159, 255], [191, 191, 255]]),
    ];
    for (state, width, art, [fill, both, stroke]) in cases {
        let ops = format!("{state} /X1 Do");
        let r = page("", true, BESIDE, &ops, ("", width, &art));
        assert!(!shows_below(&r), "{art}: {:?}", r.warnings);
        assert_colors(&r.document, &[(45, fill), (55, both), (62, stroke), (95, WHITE)]);
        assert!(shows_below(&page("", true, UNDER, &ops, ("", width, &art))), "{art}");
    }
    let right_of_box = "0 g 66 40 3 20 re f";
    let art = format!("/H gs {path}");
    let r = page("", true, right_of_box, "/H gs /X1 Do", ("", 65, &art));
    assert!(!shows_below(&r), "{:?}", r.warnings);
    // Alone in a form that does not cut it, the path takes the opacity of the form and hides the green.
    let r = page("", true, UNDER, "/H gs /X1 Do", ("", 100, &art));
    assert!(!shows_below(&r), "{:?}", r.warnings);
    assert_colors(&r.document, &[(5, GREEN), (45, [191, 191, 255]), (85, GREEN)]);
}

/// A path with a blend mode takes the opacity of a form whose box cuts it. With one opacity for its fill
/// and its stroke it hides the art of the knockout group below it, and the import says nothing. With two
/// that art shows, and the import says so.
#[test]
fn a_blended_path_cut_by_a_see_through_form_is_noted_only_when_the_art_below_it_shows() {
    let path = "/M gs 0 0 1 rg 0 0 1 RG 20 w 20 30 40 40 re f 20 30 40 40 re S";
    let r = page("", true, UNDER, "/H gs /X1 Do", ("", 65, &format!("/H gs {path}")));
    assert!(!shows_below(&r), "{:?}", r.warnings);
    assert_colors(&r.document, &[(5, GREEN), (45, [191, 191, 255]), (62, [191, 191, 255]), (85, GREEN)]);
    // The fill is at 25% and the stroke at 50%.
    let r = page("", true, UNDER, "/H gs /X1 Do", ("", 65, &format!("/H gs /Q gs {path}")));
    assert!(shows_below(&r), "{:?}", r.warnings);
}

/// Where the see-through objects of such a form overlap, they show each other, the form stays one group,
/// and the import says that the art below it shows. It says nothing with no art below, nor where an opaque
/// object of the form hides that art.
#[test]
fn a_see_through_form_whose_objects_overlap_over_other_art_of_a_knockout_group_is_noted() {
    let overlapping = "/H gs 0 0 1 rg 10 40 40 20 re f 1 0 0 rg 30 40 40 20 re f";
    let on_opaque = "1 1 0 rg 10 30 70 40 re f /H gs 0 0 1 rg 20 40 30 20 re f";
    for (other, art, noted) in [(UNDER, overlapping, true), (BESIDE, overlapping, false), (UNDER, on_opaque, false)] {
        let r = page("", true, other, "/H gs /X1 Do", ("", 100, art));
        assert_eq!(shows_below(&r), noted, "{other} {art}: {:?}", r.warnings);
        assert_eq!(groups(&r.document, Knockout::Off), (vec![2], 0), "{other} {art}");
    }
}

/// With alpha as shape, the art below shows in the file too, so the import does not say that it shows: below a
/// path whose fill shows through its stroke in the box of a form, and below objects of a form that
/// overlap. It says so when one of these has its alpha as opacity.
#[test]
fn a_form_whose_see_through_art_is_a_shape_is_not_noted_over_other_art_of_a_knockout_group() {
    let path = "/A gs /H gs 0 0 1 rg 0 0 1 RG 20 w 20 30 40 40 re f 20 30 40 40 re S";
    let r = page("", true, UNDER, "/A gs /H gs /X1 Do", ("", 65, path));
    assert!(!shows_below(&r), "{:?}", r.warnings);
    // Blue at 25%, and at 37.5% where the stroke is over the fill, on the green.
    assert_colors(&r.document, &[(5, GREEN), (45, [0, 96, 64]), (55, [0, 80, 96]), (62, [0, 96, 64]), (85, GREEN)]);

    let (blue, red) = ("/H gs 0 0 1 rg 10 40 40 20 re f", "/H gs 1 0 0 rg 30 40 40 20 re f");
    for (art, noted) in [(format!("/A gs {blue} {red}"), false), (format!("q /A gs {blue} Q {red}"), true)] {
        let r = page("", true, UNDER, "/H gs /X1 Do", ("", 100, &art));
        assert_eq!(shows_below(&r), noted, "{art}: {:?}", r.warnings);
        // The blue at 50% leaves half of the green, and the form at 50% shows the white page in the other half.
        assert_colors(&r.document, &[(5, GREEN), (20, [64, 128, 128]), (85, GREEN)]);
    }
}

/// A form with alpha as shape, and so has each see-through object in it, leaves as much of the art below as its
/// opacity and theirs let through together: blue and red at 25% on the green, also where the objects overlap or
/// are in another form.
#[test]
fn a_form_and_its_objects_with_alpha_as_shape_leave_the_art_of_a_knockout_group_below() {
    let blue = "/A gs /H gs 0 0 1 rg 10 40 40 20 re f";
    let (overlapping, apart) = (format!("{blue} 1 0 0 rg 30 40 40 20 re f"), format!("{blue} 1 0 0 rg 55 40 15 20 re f"));
    for art in [&overlapping, &apart] {
        for (first, second) in [(art.as_str(), ""), ("/X2 Do", art.as_str())] {
            let r = page_with("", true, &format!("{UNDER} /A gs /H gs /X1 Do"), &[("", 100, first), ("", 100, second)]);
            assert!(!shows_below(&r), "{art} | {first}: {:?}", r.warnings);
            assert_colors(&r.document, &[(5, GREEN), (20, [0, 96, 64]), (62, [64, 96, 0]), (85, GREEN)]);
        }
    }
}
