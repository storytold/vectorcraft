//! The layers of an Illustrator EPS or `.ai`.
//!
//! Besides the page it prints, such a file carries the app's own copy of the art: an EPS after its
//! `%%EOF`, a `.ai` in its `AIPrivateData` streams (see `ai` for the containers). A file in the
//! legacy format (a `.ai` in PostScript form: versions 3 to 8, and the apps that still write it)
//! is that copy itself: its program has the layers, and the prolog it names defines the operators
//! for printing (other apps name it without including it, so their files can't be run).
//!
//! The copy has what the page doesn't: the layers with their names and options, the groups,
//! compound paths and clipping groups, the objects' names, the hidden objects and layers, the art
//! outside the artboards and every artboard. `ai` reads that structure into a document, with the
//! colours, gradients, transparency and images of the art.
//!
//! Text objects are slots in that document: their characters, fonts and places are in the file's
//! text document (see `ate`). When the text document has the type of every text object that shows,
//! all the type is made from it, each text object in its own place, and the page's type is only
//! compared with it. Otherwise the type it has is still made from it, and the page's type that
//! lies elsewhere goes into the text objects it can't make, by where the text document puts their
//! lines or else in painting order. A text object whose type neither has (a frame of a kind it
//! doesn't read, on a hidden layer or object) is left out, with a warning.
//!
//! What a layer that shows has that `ai` doesn't read makes the file come in as its page, as it did
//! before; on a layer that doesn't show it is left out of that layer, with a warning. The page is
//! also the safety net: when the layers' art looks different from it (one draws an object the
//! other doesn't, or much of it differs; an EPS whose page is its art's box has nothing printed
//! outside it), the page is used. Type of the page that layers read completely have only as
//! outlines isn't such a difference: the page is then another version of the art. A `.ai` whose text document makes all of its type, with no
//! object unread and nothing else that the page would decide, opens from its layers without its
//! PDF part being imported, so nothing is compared ([`ai_layers_alone`]).
//!
//! Where a file doesn't match what this module expects, it is left alone and its page is imported.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect, Vec2};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind, Scaling, TextKind, Unit, VariableKind};

use super::Imported;
use super::ai::{self, Structure, slot_of};
use super::ate::{Story, Texts};

mod build;
pub(super) mod compare;
pub(super) mod layers;
mod mask_type;
mod page_on_layers;
mod page_pictures;
mod plan;
mod slots;
mod stored_wrap;
mod symbol_type;
mod symbols_left_out;
mod tile_words;

#[cfg(test)]
pub(super) use build::placed_documents;
#[cfg(test)]
use build::{Frame, MADE, prune_unseen};
pub use build::{MAX_WRAP_WORK, scale_art, scale_blend_distances, scale_document};
#[cfg(test)]
pub(crate) use build::{PAGE_TYPE_ALONE, PAGE_TYPE_AS_OUTLINES, READ_AFRESH, StepsRead, ready_blends, waiting_art};
pub(crate) use build::{
    data_effect_scaling, keep_steps_in_symbols, place_instances_by, place_instances_in, put_back_in_symbols, scale_read_symbols, scale_symbol_art,
};
#[cfg(test)]
use compare::{
    MAX_DIFFERENCE, MAX_SOLID_DIFFERENCE, PageView, Shares, compare, compared, comparison_render, comparison_samples, differ, differ_in_colour,
};
pub use layers::{
    AiLayers, ai_alone, ai_alone_decoded, ai_alone_decoded_with_fonts, ai_alone_on_page, ai_alone_on_page_decoded, ai_alone_with, ai_layers_alone,
    ai_layers_alone_decoded, ai_layers_alone_decoded_with_fonts, ai_named_artboard, ai_opened_artboard, ai_opened_artboard_decoded,
    ai_pdf_part_again, decode_ai_private, layered_ai, layered_ai_from, layered_ai_with_mismatch,
};
#[cfg(test)]
pub(crate) use layers::{EPS_LEFT_EMPTY, FROM_PDF_PART, HOLD_EPS_ART, HOLD_PAGE_ART, PAGES_APART, PAGES_IN_A_ROW};
pub(super) use layers::{layered, on_header_artboard, program_alone};
pub(super) use page_on_layers::letters;
#[cfg(test)]
pub(crate) use page_pictures::{PICTURE_PAIRS, PICTURE_PIXELS};
pub use page_pictures::{is_page_picture, page_picture_key};
#[cfg(test)]
use slots::join_pieces;
#[cfg(test)]
pub(crate) use slots::{LAYERS_UNREAD, SHOWN_ART_LEFT_OUT, SYMBOLS_LEFT_OUT, with_mask_copies};
pub use slots::{MAX_TEXT, is_loss};
#[cfg(test)]
pub(crate) use symbols_left_out::SYMBOL_TYPE_UNREAD;

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::{CharStyle, TextObject};

    /// `doc` with a square ring round (20, 20)–(80, 80) (or at `at`), stroked `color` `width` wide,
    /// named `name`.
    fn ring(doc: &mut Document, name: Option<&str>, color: vectorcraft_color::Color, width: f64, at: Rect) {
        let stroke = vectorcraft_color::Paint::solid(color);
        let mut n = Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(at),
            vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, stroke, width),
        );
        n.name = name.map(str::to_string);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }

    /// A text object's red stroke drawn over a dark red one of about the same lightness is drawn
    /// by the page: it isn't taken out as unseen (#1102). An object the page doesn't draw still is.
    #[test]
    fn a_stroke_over_one_as_light_is_not_taken_for_unseen() {
        let (dark, red) = (vectorcraft_color::Color::rgb(0.55, 0.0, 0.0), vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let square = Rect::new(20.0, 20.0, 80.0, 80.0);
        let mut page = Document::new(100.0, 100.0);
        ring(&mut page, None, dark, 12.0, square);
        ring(&mut page, None, red, 6.0, square);
        let mut layers = Document::new(100.0, 100.0);
        ring(&mut layers, Some(MADE), dark, 12.0, square);
        ring(&mut layers, Some(MADE), red, 6.0, square);
        ring(&mut layers, Some(MADE), red, 2.0, Rect::new(40.0, 40.0, 60.0, 60.0));
        let rect = page.artboards[0].rect;
        let frame = Frame::alone(&page, rect);
        let mut view = PageView::new(&frame);
        assert_eq!(prune_unseen(&frame, &mut view, &mut layers, false), 1, "only the ring the page doesn't draw");
        let widths: Vec<f64> = layers.layers[0].children().unwrap().iter().filter_map(|n| n.appearance.stroke().map(|s| s.width)).collect();
        assert_eq!(widths, [12.0, 6.0]);
        // Taken by lightness alone, the red and the dark red are alike.
        let px = |c: vectorcraft_color::Color| {
            let [r, g, b] = c.to_rgb().map(|v| (v * 255.0).round() as u8);
            [r, g, b, 255]
        };
        assert!(!differ(&px(dark), &px(red)) && differ_in_colour(&px(dark), &px(red)));
    }

    /// Small made type whose lines the page draws in one text object of its own, several of the
    /// layers' objects in one (a column of figures, #13055), differs from the page in too few of the
    /// compared pixels to weigh: it isn't taken out as unseen. Made type the page has no line of
    /// still is.
    #[test]
    fn small_type_the_page_draws_in_one_of_its_text_objects_is_not_taken_for_unseen() {
        let figures = |at: Point, text: &str| {
            let mut t = TextObject::point(at, text, CharStyle { size: 6.0, ..CharStyle::default() });
            for r in &mut t.runs {
                r.style.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
            }
            t
        };
        let mut page = Document::new(2000.0, 2000.0);
        let column = figures(Point::new(100.0, 100.0), "12 mm\n34 mm");
        let (id, layer) = (page.alloc_id(), page.layers[0].id);
        page.insert(Some(layer), 0, Node::new(id, NodeKind::Text(Box::new(column.clone())))).unwrap();
        let mut layers = Document::new(2000.0, 2000.0);
        let lines = vectorcraft_text::layout(&vectorcraft_text::FontDb::with_font_dirs(vec![]), &column).lines;
        let mut made = vec![];
        for (line, text) in lines.iter().zip(["12 mm", "34 mm"]).chain([(&lines[0], "56 mm")]) {
            let at = if text == "56 mm" { Point::new(1500.0, 1500.0) } else { Point::new(100.0, 100.0 + line.baseline) };
            let (id, layer) = (layers.alloc_id(), layers.layers[0].id);
            let mut n = Node::new(id, NodeKind::Text(Box::new(figures(at, text))));
            n.name = Some(MADE.into());
            made.push(n.id);
            layers.insert(Some(layer), usize::MAX, n).unwrap();
        }
        let rect = page.artboards[0].rect;
        let frame = Frame::alone(&page, rect);
        let mut view = PageView::new(&frame);
        assert_eq!(prune_unseen(&frame, &mut view, &mut layers, false), 1, "only the figure the page doesn't draw");
        assert!(layers.node(made[0]).is_some() && layers.node(made[1]).is_some() && layers.node(made[2]).is_none());
    }

    /// The page's lines spare made type only where they lie and once each, and only lines that draw
    /// (#13055): made type that repeats a line of the page between its lines, a second made copy of
    /// a line the page draws once, and made type under a page line nothing paints or whose glyphs a
    /// clipping path hides are taken out as unseen.
    #[test]
    fn made_type_the_page_has_no_drawn_line_for_is_taken_for_unseen() {
        // How the page's type is drawn: only stroked (`stroked`, as thick as it says), and in a
        // clipping layer instead of a clip group (`in_layer`).
        let (stroked, in_layer) = (std::cell::Cell::new(None::<f64>), std::cell::Cell::new(false));
        let figures = |at: Point, text: &str| {
            let style = CharStyle { size: 6.0, leading: Some(40.0), ..CharStyle::default() };
            let mut t = TextObject::point(at, text, style);
            for r in &mut t.runs {
                r.style.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
            }
            t
        };
        // How many of the made objects at `made` (text and baseline) stay, over a page that draws
        // `drawn` at (100, 100) with opacity `opacity`.
        // `clip`: a clipping path the page's text is in, if any.
        let kept_in = |drawn: &str, opacity: f32, clip: Option<&[&[(f64, f64)]]>, made: &[(&str, f64)]| {
            let mut page = Document::new(2000.0, 2000.0);
            let (id, layer) = (page.alloc_id(), page.layers[0].id);
            let mut shown = figures(Point::new(100.0, 100.0), drawn);
            if let Some(width) = stroked.get() {
                for r in &mut shown.runs {
                    r.style.stroke = std::mem::replace(&mut r.style.fill, vectorcraft_color::Paint::None);
                    r.style.stroke_width = width;
                }
            }
            let mut n = Node::new(id, NodeKind::Text(Box::new(shown)));
            n.opacity = opacity;
            if let Some(shapes) = clip {
                let mut outline = kurbo::BezPath::new();
                for corners in shapes {
                    for (k, &(x, y)) in corners.iter().enumerate() {
                        if k == 0 { outline.move_to((x, y)) } else { outline.line_to((x, y)) }
                    }
                    outline.close_path();
                }
                let path = NodeKind::Path {
                    path: PathData::from_bezpath(&outline),
                    rule: craft_geom::FillRule::NonZero,
                    live: None,
                    clipping: true,
                    guide: false,
                };
                let path = Node::new(page.alloc_id(), path);
                if in_layer.get() {
                    page.insert(Some(layer), 0, path).unwrap();
                    if let NodeKind::Layer { clip, .. } = &mut Arc::make_mut(&mut page.layers[0]).kind {
                        *clip = true;
                    }
                } else {
                    let children = vec![Arc::new(path), Arc::new(n)];
                    n = Node::new(page.alloc_id(), NodeKind::Group { children, clip: true });
                }
            }
            page.insert(Some(layer), usize::MAX, n).unwrap();
            let mut layers = Document::new(2000.0, 2000.0);
            for (text, y) in made {
                let (id, layer) = (layers.alloc_id(), layers.layers[0].id);
                let mut n = Node::new(id, NodeKind::Text(Box::new(figures(Point::new(100.0, *y), text))));
                n.name = Some(MADE.into());
                layers.insert(Some(layer), usize::MAX, n).unwrap();
            }
            let rect = page.artboards[0].rect;
            let frame = Frame::alone(&page, rect);
            let mut view = PageView::new(&frame);
            made.len() - prune_unseen(&frame, &mut view, &mut layers, false)
        };
        let kept = |drawn: &str, opacity: f32, made: &[(&str, f64)]| kept_in(drawn, opacity, None, made);
        // Drawn where they lie, the page's lines keep the made ones.
        assert_eq!(kept("12 mm\n34 mm", 1.0, &[("12 mm", 100.0), ("34 mm", 140.0)]), 2);
        // A line the page draws doesn't keep a made copy between its lines.
        assert_eq!(kept("12 mm\n34 mm", 1.0, &[("12 mm", 120.0)]), 0);
        // A line the page draws once keeps one made copy.
        assert_eq!(kept("12 mm", 1.0, &[("12 mm", 100.0), ("12 mm", 100.0)]), 1);
        // A line nothing paints keeps none.
        assert_eq!(kept("12 mm", 0.0, &[("12 mm", 100.0)]), 0);
        // Inside a clipping path's box but outside its shape, a line isn't drawn and keeps none;
        // inside the shape, it keeps its copy.
        let wedge = [(90.0, 40.0), (300.0, 40.0), (300.0, 130.0)];
        assert_eq!(kept_in("12 mm", 1.0, Some(&[&wedge]), &[("12 mm", 100.0)]), 0);
        let square = [(90.0, 40.0), (300.0, 40.0), (300.0, 130.0), (90.0, 130.0)];
        assert_eq!(kept_in("12 mm", 1.0, Some(&[&square]), &[("12 mm", 100.0)]), 1);
        // A clip that shows the tops and feet of the letters but not the middle of the line still
        // lets the line draw; one that shows only the gap between its words doesn't.
        let tops = [(90.0, 90.0), (300.0, 90.0), (300.0, 96.5), (90.0, 96.5)];
        let feet = [(90.0, 99.5), (300.0, 99.5), (300.0, 105.0), (90.0, 105.0)];
        assert_eq!(kept_in("12 mm", 1.0, Some(&[&tops, &feet]), &[("12 mm", 100.0)]), 1);
        let column = figures(Point::new(100.0, 100.0), "12 mm");
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &column);
        let at = |byte: usize| {
            lay.glyphs.iter().find(|g| g.byte == byte).map(|g| ((column.xf * g.origin).x, (column.xf * g.origin).x + g.advance)).unwrap()
        };
        let (gap_from, gap_to) = (at(1).1 + 0.05, at(3).0 - 0.05);
        assert!(gap_from < gap_to, "{gap_from} {gap_to}");
        let gap = [(gap_from, 90.0), (gap_to, 90.0), (gap_to, 105.0), (gap_from, 105.0)];
        assert_eq!(kept_in("12 mm", 1.0, Some(&[&gap]), &[("12 mm", 100.0)]), 0);
        // A clip small enough to lie inside one glyph, holding none of its outline's points, still
        // shows it.
        let one = lay.glyphs.iter().find(|g| g.byte == 0).map(|g| column.xf * &g.outline).unwrap();
        let bounds = kurbo::Shape::bounding_box(&one);
        let inside = |p: kurbo::Point| kurbo::Shape::winding(&one, p) != 0;
        let speck = (0..400)
            .map(|k| {
                kurbo::Point::new(
                    bounds.x0 + bounds.width() * ((k % 20) as f64 + 0.5) / 20.0,
                    bounds.y0 + bounds.height() * ((k / 20) as f64 + 0.5) / 20.0,
                )
            })
            .find(|p| [(-0.04, -0.04), (0.04, -0.04), (0.04, 0.04), (-0.04, 0.04)].iter().all(|(dx, dy)| inside(*p + kurbo::Vec2::new(*dx, *dy))))
            .unwrap();
        let speck =
            [(speck.x - 0.03, speck.y - 0.03), (speck.x + 0.03, speck.y - 0.03), (speck.x + 0.03, speck.y + 0.03), (speck.x - 0.03, speck.y + 0.03)];
        assert_eq!(kept_in("12 mm", 1.0, Some(&[&speck]), &[("12 mm", 100.0)]), 1);
        // A clipping layer hides what lies outside its clipping path as a clip group does.
        in_layer.set(true);
        assert_eq!(kept_in("12 mm", 1.0, Some(&[&wedge]), &[("12 mm", 100.0)]), 0);
        assert_eq!(kept_in("12 mm", 1.0, Some(&[&square]), &[("12 mm", 100.0)]), 1);
        in_layer.set(false);
        // Type that is only stroked paints a band along its outlines: a clip inside a glyph, clear of
        // that band, shows none of it, while one over the band does.
        let clear = 0.12;
        let deep = (0..400)
            .map(|k| {
                kurbo::Point::new(
                    bounds.x0 + bounds.width() * ((k % 20) as f64 + 0.5) / 20.0,
                    bounds.y0 + bounds.height() * ((k / 20) as f64 + 0.5) / 20.0,
                )
            })
            .find(|p| (0..8).all(|k| inside(*p + kurbo::Vec2::from_angle(k as f64 * std::f64::consts::FRAC_PI_4) * clear)))
            .unwrap();
        let deep = [(deep.x - 0.03, deep.y - 0.03), (deep.x + 0.03, deep.y - 0.03), (deep.x + 0.03, deep.y + 0.03), (deep.x - 0.03, deep.y + 0.03)];
        stroked.set(Some(0.05));
        assert_eq!(kept_in("12 mm", 1.0, Some(&[&deep]), &[("12 mm", 100.0)]), 0);
        stroked.set(Some(0.5));
        assert_eq!(kept_in("12 mm", 1.0, Some(&[&deep]), &[("12 mm", 100.0)]), 1);
    }

    /// The share of a rectangle's pixels in the areas, however many areas there are: none for one
    /// that only shares their edge, lies off the drawing or isn't a number.
    #[test]
    fn the_share_of_a_rectangle_in_the_areas_counts_its_pixels() {
        let in_areas = |areas: &[Rect], w: usize, h: usize| {
            let marks: Vec<bool> = (0..w * h)
                .map(|k| {
                    let (x, y) = ((k % w) as f64 + 0.5, (k / w) as f64 + 0.5);
                    areas.iter().any(|a| a.contains(Point::new(x, y)))
                })
                .collect();
            let shares = Shares::of(&marks, w, h);
            move |r: &Rect| shares.share(r)
        };
        let share = in_areas(&[Rect::new(10.0, 10.0, 20.0, 20.0), Rect::new(30.0, 0.0, 31.0, 1.0)], 40, 40);
        assert_eq!((share(&Rect::new(12.0, 12.0, 22.0, 18.0)), share(&Rect::new(10.0, 10.0, 30.0, 20.0))), (0.8, 0.5));
        assert_eq!((share(&Rect::new(15.0, 15.0, 30.0, 30.0)), share(&Rect::new(30.2, 0.2, 30.8, 0.8))), (25.0 / 225.0, 1.0));
        assert_eq!(
            [share(&Rect::new(20.0, 20.0, 30.0, 30.0)), share(&Rect::new(0.0, 0.0, 5.0, 5.0)), share(&Rect::new(50.0, 50.0, 60.0, 60.0))],
            [0.0; 3]
        );
        assert_eq!(share(&Rect::new(f64::NAN, 0.0, 39.0, 39.0)), 0.0);
        let many: Vec<Rect> = (0..5000).map(|i| Rect::new(f64::from(i % 70), 50.0, f64::from(i % 70) + 1.0, 51.0)).collect();
        let share = in_areas(&many, 80, 80);
        assert_eq!((share(&Rect::new(60.0, 50.0, 75.0, 51.0)), share(&Rect::new(70.0, 50.0, 75.0, 51.0))), (10.0 / 15.0, 0.0));
    }

    fn piece(text: &str, x: f64, y: f64) -> Arc<Node> {
        Arc::new(Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(x, y), text, CharStyle::default())))))
    }

    /// Lines that the page draws in pieces, the pieces of one between those of the other, are each
    /// joined, and only their own pieces go.
    #[test]
    fn interleaved_lines_are_joined_without_taking_each_others_pieces() {
        let mut parts = vec![piece("He", 0.0, 0.0), piece("ab", 0.0, -20.0), piece("cd", 16.0, -20.0), piece("llo", 20.0, 0.0)];
        let lines = [("Hello".to_string(), Point::new(0.0, 0.0)), ("abcd".to_string(), Point::new(0.0, -20.0))];
        join_pieces(&mut parts, &lines);
        let texts: Vec<String> = parts.iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.plain_text()) } else { None }).collect();
        assert_eq!(texts, ["Hello", "abcd"]);
    }

    #[test]
    fn joined_page_text_keeps_the_fonts_of_its_fragments() {
        use vectorcraft_doc::text::{FileFont, FileFonts};

        let fragment = |text: &str, x, family: &str, key: &str| {
            let mut node = piece(text, x, 0.0);
            let NodeKind::Text(t) = &mut Arc::make_mut(&mut node).kind else { panic!("piece makes a text node") };
            t.runs[0].style.font_family = family.into();
            let font = FileFont { family: family.into(), style: t.runs[0].style.font_style.clone(), key: key.into() };
            t.file_fonts = Some(Box::new(FileFonts::new(vec![font], text)));
            node
        };
        let lines = [("Hello world".to_owned(), Point::new(0.0, 0.0))];
        let first = fragment("Hello", 0.0, "First", "first-font");
        let second = fragment("world", 30.0, "Second", "second-font");
        let mut parts = vec![first.clone(), second];
        join_pieces(&mut parts, &lines);
        assert_eq!(parts.len(), 1);
        let NodeKind::Text(t) = &parts[0].kind else { panic!("the joined fragments make a text node") };
        assert_eq!(t.plain_text(), "Hello world");
        assert_eq!(t.file_fonts_in_use().iter().map(|f| f.key.as_str()).collect::<Vec<_>>(), ["first-font", "second-font"]);
        let mut edited = (**t).clone();
        edited.runs[0].text.push('!');
        assert!(edited.file_fonts_in_use().is_empty(), "a later user edit still drops the file's font association");

        let mut conflicting = vec![first, fragment("world", 30.0, "First", "different-font")];
        join_pieces(&mut conflicting, &lines);
        assert_eq!(conflicting.len(), 2, "distinct subsets of the same named font cannot share one mapping");
    }
    /// A flattened page samples a fine stripe pattern once per comparison pixel; that
    /// aliases to white although vector coverage is gray. Shared minification avoids the
    /// false fallback, while genuinely missing art must still be rejected.
    #[test]
    fn raster_page_comparison_filters_minification_without_accepting_missing_art() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, ImageBlob, ImageObject};
        let mut vector = Document::new(1000.0, 500.0);
        let layer = vector.layers[0].id;
        for i in 0..400 {
            let x = f64::from(i) * 2.5 + 0.5;
            let n = Node::path(
                vector.alloc_id(),
                craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 1.0, 500.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            );
            vector.insert(Some(layer), usize::MAX, n).unwrap();
        }
        let rect = vector.artboards[0].rect;
        let source = vectorcraft_render::Renderer::new().render_region(&vector, rect, 1.6, true);
        let raw = craft_image_codecs::Image::from_raw(
            source.width,
            source.height,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            source.to_straight(),
        )
        .unwrap();
        let png = craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
        let blob = ImageBlob::new("image/png", png);
        let key = blob.content_key();
        let mut page = Document::new(1000.0, 500.0);
        page.images.insert(key.clone(), blob);
        let image = Node::new(
            page.alloc_id(),
            NodeKind::Image(Box::new(ImageObject {
                key,
                width: source.width,
                height: source.height,
                xf: Affine::scale(1.0 / 1.6),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        page.insert(Some(page.layers[0].id), usize::MAX, image).unwrap();
        assert_eq!(comparison_samples(&page), 4);
        assert_eq!(comparison_samples(&vector), 1, "ordinary vector pages retain their comparison");
        let mut renderer = vectorcraft_render::Renderer::new();
        let a = comparison_render(&mut renderer, &page, rect, 0.4, 1);
        let b = comparison_render(&mut vectorcraft_render::Renderer::new(), &vector, rect, 0.4, 1);
        assert!(compared(&a, &b, &[], &[]).solid > MAX_SOLID_DIFFERENCE, "the old point sampling falsely refused this page");
        let frame = Frame::alone(&page, rect);
        let mut view = PageView::new(&frame);
        assert!(compare(&frame, &mut view, &vector, false).is_ok());
        assert!(compare(&frame, &mut view, &Document::new(1000.0, 500.0), false).is_err(), "missing artwork remains an error");
        let shifted = Rect::new(0.0, 0.0, 500.0, 500.0);
        assert!(view.difference_on_every_page(&vector, shifted, false).any > MAX_DIFFERENCE, "wrong framing remains an error");
    }

    /// The boxes `solid_regions_on_every_page` gives for a page of images are in the page's points: the
    /// comparison is drawn at a multiple of the scale and resized, and the two sizes round
    /// differently on the short side, so a box at the far edge does not drift out of the object
    /// that makes it.
    #[test]
    fn solid_regions_of_a_raster_page_lie_in_the_object_that_differs() {
        for bottom in (884..=900).map(f64::from) {
            let object = Rect::new(1000.0, 0.0, 3000.0, bottom);
            for r in raster_page_regions(object, 4000.0, 1006.0) {
                assert!(
                    r.x0 >= object.x0 - 1.0 && r.y0 >= object.y0 - 1.0 && r.x1 <= object.x1 + 1.0 && r.y1 <= object.y1 + 1.0,
                    "{r:?} lies outside {object:?}"
                );
            }
        }
    }

    /// The boxes `solid_regions_on_every_page` gives for a `width` × `height` page that is one image of a black
    /// `object`, compared with layers that hold nothing.
    fn raster_page_regions(object: Rect, width: f64, height: f64) -> Vec<Rect> {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, ImageBlob, ImageObject};
        let mut vector = Document::new(width, height);
        let layer = vector.layers[0].id;
        let n = Node::path(vector.alloc_id(), craft_geom::shapes::rectangle(object), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        vector.insert(Some(layer), usize::MAX, n).unwrap();
        let rect = vector.artboards[0].rect;
        let source = vectorcraft_render::Renderer::new().render_region(&vector, rect, 1.0, true);
        let raw = craft_image_codecs::Image::from_raw(
            source.width,
            source.height,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            source.to_straight(),
        )
        .unwrap();
        let png = craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
        let blob = ImageBlob::new("image/png", png);
        let key = blob.content_key();
        let mut page = Document::new(width, height);
        page.images.insert(key.clone(), blob);
        let image = Node::new(
            page.alloc_id(),
            NodeKind::Image(Box::new(ImageObject {
                key,
                width: source.width,
                height: source.height,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        page.insert(Some(page.layers[0].id), usize::MAX, image).unwrap();
        assert_eq!(comparison_samples(&page), 4);
        let frame = Frame::alone(&page, rect);
        let mut view = PageView::new(&frame);
        let (_, regions) = view.solid_regions_on_every_page(&Document::new(width, height), false).unwrap();
        assert!(!regions.is_empty());
        regions
    }
}
