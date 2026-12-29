//! The images that raster effects were drawn as images without, as they failed to decode or the
//! document doesn't hold their pixels, and whether the art that a print job or an export writes
//! misses one of them. Also the images of raster effects that lose a blend mode.

use craft_geom::Rect;
use vectorcraft_doc::{Document, ImageBlob};
use vectorcraft_render::DecodeFailures;

use super::report::{FlattenReport, ObjectLoss, UNSIZED_SYMBOLS};
use super::{BlendLosses, Result, UNDECODED, Which, imaged};
use crate::cmd::fileio::HiddenArtwork;
use crate::cmd::fonts::{PrintedImage, PrintedObjects, exported_art};

/// The images left out while the raster effects of the document were rendered, those that
/// [`vectorcraft_render::decode_failures`] counts, and the images of effects that lose a blend mode.
/// With them, whether effects in symbols have another size for lack of room.
#[derive(Default)]
pub(in crate::cmd) struct LostImages {
    /// Whether any image was left out.
    any: bool,
    /// Which raster effects were drawn as images. `None` when none were.
    which: Option<Which>,
    /// Those of each object that lost any. A piece the flattening makes is listed as the innermost
    /// object of the document, or of the placed file, around it.
    by_object: Vec<ObjectLoss>,
    /// The images that staging makes for later effects to draw.
    staged_images: Vec<ImageBlob>,
    /// The images of effects that lose a blend mode.
    pub blends_lost: BlendLosses,
    /// [`FlattenReport::unsized_symbols`].
    unsized_symbols: bool,
}

impl LostImages {
    /// Add the warning about effects that have the size of a symbol's art to `warnings`, once.
    pub fn note_unsized_symbols(&self, warnings: &mut Vec<String>) {
        if self.unsized_symbols && !warnings.iter().any(|w| w == UNSIZED_SYMBOLS) {
            warnings.push(UNSIZED_SYMBOLS.into());
        }
    }

    /// The losses that `report` holds, of effects drawn since [`vectorcraft_render::decode_failures`]
    /// was `before`.
    pub(super) fn take(report: &mut FlattenReport, before: u64) -> Self {
        Self {
            any: vectorcraft_render::decode_failures() > before,
            which: Some(report.which),
            by_object: std::mem::take(&mut report.lost),
            staged_images: std::mem::take(&mut report.staged_images),
            blends_lost: report.blends_lost.clone(),
            unsized_symbols: report.unsized_symbols,
        }
    }

    /// Whether the raster effects of written art miss an image: one of `images` (the pixels that
    /// `art` writes) that raster effects draw cannot be decoded, or an effect of one of the written
    /// `objects` had no room to decode an image as [`Self::no_room`] describes.
    pub fn missing_from(&self, art: &Document, images: &[PrintedImage], objects: &PrintedObjects) -> Result<bool> {
        Ok(self.no_room(art, images, objects) || (self.any && any_undecodable(images.iter().filter(|image| image.in_effect))?))
    }

    /// Whether a raster effect had no room to decode an image that prints, one that staging makes
    /// for later effects, or one outside `art`'s images. Count losses of objects that print and
    /// pieces that the flattening cannot attribute to an object of `art`.
    fn no_room(&self, art: &Document, images: &[PrintedImage], objects: &PrintedObjects) -> bool {
        // An object that lost only unreadable images doesn't need the search through the images.
        self.written_loss(art, images, objects, DecodeFailures::any_no_room)
    }

    /// Whether [`Self::no_room`] holds for a raster effect that lost an image for want of memory for
    /// its inks or plates.
    pub fn no_inks(&self, art: &Document, images: &[PrintedImage], objects: &PrintedObjects) -> bool {
        self.written_loss(art, images, objects, DecodeFailures::no_memory_for_inks)
    }

    /// [`Self::no_room`], for the objects whose failures `counts` takes.
    fn written_loss(&self, art: &Document, images: &[PrintedImage], objects: &PrintedObjects, counts: fn(&DecodeFailures) -> bool) -> bool {
        self.written(objects).filter(|lost| counts(lost)).any(|lost| {
            images.iter().any(|image| image.in_effect && lost.no_room_for(&image.blob))
                || self.staged_images.iter().any(|blob| lost.no_room_for(blob))
                || lost.no_room_outside(art.images.values())
        })
    }

    /// The losses of `objects`, and those of pieces that belong to no object. Those in placed files,
    /// symbols and patterns that show in no written art are left out, whatever their ids: the objects
    /// of a file have ids of the file's own.
    fn written<'a>(&'a self, objects: &'a PrintedObjects) -> impl Iterator<Item = &'a DecodeFailures> {
        let shown = move |loss: &ObjectLoss| loss.art.as_ref().is_none_or(|art| !objects.unshown.contains(art));
        let written = move |loss: &&ObjectLoss| shown(loss) && (loss.piece || objects.ids.contains(&loss.id));
        self.by_object.iter().filter(written).map(|loss| &loss.images)
    }

    /// Add the undecoded image note to `warnings`, once, when an export of `doc` over `regions`
    /// (document space; `None`: all of it) misses an image that the raster effects of the art it
    /// writes draw: one as [`Self::missing_from`] describes, or one whose pixels `doc` doesn't
    /// hold. `hidden` names the hidden objects the file holds. With `omit_masks`, for a file without
    /// opacity masks, only those inside an object drawn as an image count. Raster effects are
    /// prepared for the whole document, and the writer finds only the finished pixels. An effect
    /// counts where it paints: the padding around its image holds only the background, with the lost
    /// image or without it. A canceled check adds no note, so the caller has to check for
    /// cancellation afterwards. [`Self::note_unsized_symbols`] adds its warning too.
    pub fn note_over(&self, doc: &Document, regions: Option<&[Rect]>, hidden: HiddenArtwork, omit_masks: bool, warnings: &mut Vec<String>) {
        self.note_unsized_symbols(warnings);
        if !self.by_object.is_empty()
            && !warnings.iter().any(|w| w == UNDECODED)
            && self.missing_over(doc, regions, hidden, omit_masks).unwrap_or(false)
        {
            warnings.push(UNDECODED.into());
        }
    }

    fn missing_over(&self, doc: &Document, regions: Option<&[Rect]>, hidden: HiddenArtwork, omit_masks: bool) -> Result<bool> {
        let Some(which) = self.which else { return Ok(false) };
        let mounted = doc.with_placed_art();
        let written = exported_art(&mounted, regions, hidden, omit_masks, &|n| imaged(n, which));
        // Effects that the preparation leaves alone (a hidden object's, or those SVG draws live)
        // lose nothing, whatever is lost in art the file leaves out.
        if self.written(&written.objects).next().is_none() {
            return Ok(false);
        }
        Ok(written.missing_in_effect || self.missing_from(doc, &written.images, &written.objects)?)
    }
}

/// Whether one of `images` can't be decoded, so the art it belongs to is written without it.
pub(in crate::cmd) fn any_undecodable<'a>(images: impl IntoIterator<Item = &'a PrintedImage>) -> Result<bool> {
    for image in images {
        vectorcraft_doc::cancel::check()?;
        if !vectorcraft_render::image_decodable(&image.blob) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::Affine;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, ImageObject, LinkInfo, Node, NodeId, NodeKind, OpacityMask, PatternDef, Symbol};

    use super::super::tests::placing;
    use super::*;
    use crate::cmd::fonts::SharedArt;

    /// What is left out where object `id` of the document, or of the placed file `file`, lost an image.
    fn lost_by(id: NodeId, file: Option<&str>, which: Which) -> LostImages {
        let art = file.map(|key| SharedArt::File(key.to_owned()));
        only(ObjectLoss { art, id, piece: false, images: DecodeFailures::default() }, which)
    }

    /// [`lost_by`] of `id`, a piece that the flattening made.
    fn lost_by_piece(id: NodeId, file: Option<&str>, which: Which) -> LostImages {
        let mut lost = lost_by(id, file, which);
        lost.by_object[0].piece = true;
        lost
    }

    fn only(loss: ObjectLoss, which: Which) -> LostImages {
        LostImages { any: true, which: Some(which), by_object: vec![loss], ..Default::default() }
    }

    /// An SVG draws a blur itself and names the linked file of the image under it, so a loss in a
    /// piece of another object doesn't put the note on an export of that image. A PDF draws the
    /// blur into an image, which misses the pixels.
    #[test]
    fn an_image_under_an_effect_the_file_draws_itself_is_not_noted() {
        let mut doc = Document::new(100.0, 100.0);
        let image = ImageObject {
            key: "none".into(),
            width: 20,
            height: 10,
            xf: Affine::translate((10.0, 10.0)),
            link: Some(LinkInfo::new("/nowhere/art.png")),
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
        n.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 2}), visible: true });
        doc.insert(Some(doc.layers[0].id), 0, n).unwrap();
        let piece = NodeId(doc.peek_next_id());
        for (which, count) in [(Which::Pixel { cmyk: false, filters: true }, 0), (Which::All, 1)] {
            let lost = lost_by_piece(piece, None, which);
            let mut warnings = vec![];
            lost.note_over(&doc, None, HiddenArtwork::Omitted, false, &mut warnings);
            assert_eq!(warnings.len(), count, "{warnings:?}");
        }
    }

    fn radial() -> Effect {
        Effect { id: "blur.radial".into(), params: serde_json::json!({"amount": 4}), visible: true }
    }

    /// An image without pixels, with a raster effect of its own.
    fn blurred_missing_image(doc: &mut Document) -> Node {
        let image = ImageObject {
            key: "none".into(),
            width: 20,
            height: 10,
            xf: Affine::translate((10.0, 10.0)),
            link: Some(LinkInfo::new("/nowhere/art.png")),
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
        n.appearance.effects.push(radial());
        n
    }

    /// A rectangle whose opacity mask is [`blurred_missing_image`].
    fn masked_rectangle(doc: &mut Document) -> Node {
        let mask = blurred_missing_image(doc);
        let shape = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 20.0));
        Node::path(doc.alloc_id(), shape, Appearance::default_art()).with_mask(Some(Box::new(OpacityMask::new(mask, true))))
    }

    /// The warnings of an export of `doc` that lost an image in a piece the flattening made.
    fn noted(doc: &Document, which: Which, omit_masks: bool) -> Vec<String> {
        let piece = NodeId(doc.peek_next_id());
        let lost = lost_by_piece(piece, None, which);
        let mut warnings = vec![];
        lost.note_over(doc, None, HiddenArtwork::Omitted, omit_masks, &mut warnings);
        warnings
    }

    const TINY: Which = Which::Pixel { cmyk: false, filters: false };

    #[test]
    fn painted_group_members_outside_the_exported_artboard_are_not_noted() {
        for appearance in [Appearance::default_art(), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0)] {
            let mut doc = Document::new(100.0, 100.0);
            let mut second = doc.artboards[0].clone();
            second.id += 1;
            second.rect = Rect::new(200.0, 0.0, 300.0, 100.0);
            doc.artboards.push(second);
            let shape = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 20.0));
            let member = Node::path(doc.alloc_id(), shape, Appearance::default_art());
            let mut missing = blurred_missing_image(&mut doc);
            if let NodeKind::Image(image) = &mut missing.kind {
                image.xf = Affine::translate((210.0, 10.0));
            }
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(member), Arc::new(missing)]);
            group.appearance = appearance.into();
            let id = group.id;
            doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
            for whole_image in [false, true] {
                if whole_image {
                    doc.node_mut(id).unwrap().appearance.effects.push(radial());
                }
                for which in [TINY, Which::Pixel { cmyk: false, filters: true }, Which::All] {
                    let lost = lost_by(id, None, which);
                    for board in 0..2 {
                        let mut warnings = vec![];
                        lost.note_over(&doc, Some(&[doc.artboards[board].rect]), HiddenArtwork::Omitted, false, &mut warnings);
                        let expected = if whole_image || board == 1 { vec![UNDECODED] } else { vec![] };
                        assert_eq!(warnings, expected, "board {board}, whole image: {whole_image}");
                    }
                }
            }
        }
    }

    /// A blurred group becomes one image across its artboards. An image missing in a member is noted on an
    /// artboard that the member's blur reaches, and not on one that shows only other members. A filter over
    /// the pixels of the whole group can draw the member anywhere.
    #[test]
    fn a_missing_image_in_a_blurred_group_is_noted_where_its_blur_reaches() {
        let blur = || Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 4}), visible: true };
        // Feather reads that far around a pixel, though it paints nothing outside the art.
        let feather = || Effect { id: "stylize.feather".into(), params: serde_json::json!({"radius": 4}), visible: true };
        // The pixels of a Rasterize after a blur are 72 points wide.
        let coarse = Effect { id: "rasterize".into(), params: serde_json::json!({"useDocumentResolution": false, "resolution": 1}), visible: true };
        // Where the image is, and whether it is noted on the artboard and beside it.
        let cases = [
            (vec![blur()], 210.0, [false, true]),
            (vec![blur()], 103.0, [true, false]),
            (vec![feather()], 210.0, [false, true]),
            (vec![feather()], 103.0, [true, false]),
            (vec![blur(), coarse], 150.0, [true, true]),
            (vec![radial()], 210.0, [true, true]),
        ];
        for (effects, x, noted) in cases {
            let mut doc = Document::new(100.0, 100.0);
            let shape = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 20.0));
            let member = Node::path(doc.alloc_id(), shape, Appearance::default_art());
            let mut missing = blurred_missing_image(&mut doc);
            missing.appearance.effects.clear();
            if let NodeKind::Image(image) = &mut missing.kind {
                image.xf = Affine::translate((x, 10.0));
            }
            // The effects of the group reach the members of a plain group in it.
            let inner = Node::group(doc.alloc_id(), vec![Arc::new(missing)]);
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(member), Arc::new(inner)]);
            let what: Vec<_> = effects.iter().map(|effect| effect.id.clone()).collect();
            group.appearance.effects = effects;
            let id = group.id;
            doc.insert(Some(doc.layers[0].id), 0, group).unwrap();

            let beside = Rect::new(200.0, 0.0, 300.0, 100.0);
            for (area, expected) in [doc.artboards[0].rect, beside].into_iter().zip(noted) {
                let mut warnings = vec![];
                lost_by(id, None, Which::All).note_over(&doc, Some(&[area]), HiddenArtwork::Omitted, false, &mut warnings);
                assert_eq!(warnings, vec![UNDECODED; usize::from(expected)], "{what:?} with the image at {x}, over {area:?}");
            }
        }
    }

    /// An object of a placed file and one of the document have one id. The loss of the first is noted
    /// where the file shows, and not where only the second does.
    #[test]
    fn a_loss_in_a_placed_file_is_noted_only_where_the_file_shows() {
        let shared = NodeId(50);
        let key = "engine-file-lost-image";
        let mut file = Document::new(100.0, 100.0);
        let mut in_file = blurred_missing_image(&mut file);
        in_file.id = shared;
        let (mut doc, placed) = placing(key, 63, file, vec![in_file]);
        let NodeKind::PlacedDocument(p) = &mut doc.node_mut(placed.id).unwrap().kind else { panic!("a placed document") };
        p.xf = Affine::translate((200.0, 0.0));
        doc.reserve_ids(shared.0 + 1);
        let mut own = blurred_missing_image(&mut doc);
        own.id = shared;
        doc.insert(Some(doc.layers[0].id), 0, own).unwrap();

        let (own_area, file_area) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(200.0, 0.0, 300.0, 100.0));
        for (file, area, expected) in [(None, own_area, vec![UNDECODED]), (Some(key), own_area, vec![]), (Some(key), file_area, vec![UNDECODED])] {
            let mut warnings = vec![];
            lost_by(shared, file, Which::All).note_over(&doc, Some(&[area]), HiddenArtwork::Omitted, false, &mut warnings);
            assert_eq!(warnings, expected, "{file:?} over {area:?}");
        }
    }

    /// The objects of a placed file have higher ids than the document gives out. A loss of one is noted
    /// where that object shows. A loss of a piece that is no object of the file is noted where any of
    /// the file shows.
    #[test]
    fn a_loss_in_a_placed_file_with_high_ids_is_noted_where_its_object_shows() {
        let key = "engine-file-lost-image-high-ids";
        let mut file = Document::new(100.0, 100.0);
        let (near, far, piece) = (NodeId(60), NodeId(61), NodeId(95));
        let art = [(near, 0.0), (far, 60.0)].map(|(id, moved)| {
            let mut n = blurred_missing_image(&mut file);
            n.id = id;
            if let NodeKind::Image(image) = &mut n.kind {
                image.xf = Affine::translate((10.0 + moved, 10.0 + moved));
            }
            n
        });
        let (doc, _) = placing(key, 64, file, art.into());
        assert!(doc.peek_next_id() < near.0);

        let (near_area, far_area) = (Rect::new(0.0, 0.0, 45.0, 45.0), Rect::new(55.0, 55.0, 100.0, 100.0));
        for (id, area, expected) in [
            (near, near_area, vec![UNDECODED]),
            (far, near_area, vec![]),
            (near, far_area, vec![]),
            (far, far_area, vec![UNDECODED]),
            (piece, near_area, vec![UNDECODED]),
        ] {
            let mut warnings = vec![];
            let lost = if id == piece { lost_by_piece(id, Some(key), Which::All) } else { lost_by(id, Some(key), Which::All) };
            lost.note_over(&doc, Some(&[area]), HiddenArtwork::Omitted, false, &mut warnings);
            assert_eq!(warnings, expected, "{id:?} over {area:?}");
        }
    }

    /// The objects in the symbols and patterns of a placed file have higher ids than the document gives
    /// out. A loss of one is noted where its symbol or pattern shows, and is no loss of a piece. A loss
    /// of a piece in the same art is noted there too, and nowhere else.
    #[test]
    fn a_loss_in_a_symbol_or_pattern_of_a_placed_file_is_noted_where_it_shows() {
        let mut file = Document::new(100.0, 100.0);
        let ids = [NodeId(60), NodeId(61), NodeId(62)];
        let [near, far, tile] = ids.map(|id| {
            let mut n = blurred_missing_image(&mut file);
            n.id = id;
            Arc::new(n)
        });
        file.symbols.push(Symbol { name: "Near".into(), art: near, dynamic: false });
        file.symbols.push(Symbol { name: "Far".into(), art: far, dynamic: false });
        file.patterns.push(PatternDef::new("Tile", vec![tile]));
        let instance = |id, name: &str, xf| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: name.into(), xf });
        let shape = craft_geom::shapes::rectangle(Rect::new(10.0, 70.0, 30.0, 80.0));
        let paint = Paint::Pattern { pattern: "Tile".into(), xf: Default::default() };
        let filled = Node::path(NodeId(72), shape, Appearance::basic(paint, Paint::None, 1.0));
        let art = vec![instance(70, "Near", Affine::IDENTITY), instance(71, "Far", Affine::translate((50.0, 50.0))), filled];
        let (doc, _) = placing("engine-file-lost-image-shared-art", 65, file, art);
        assert!(doc.peek_next_id() < ids[0].0);

        let (flat, lost) = super::super::flatten_raster_effects_noting(&doc, None);
        assert!(flat.unwrap().peek_next_id() > ids[2].0, "pieces get ids that no object of the file has");
        let areas = [Rect::new(0.0, 0.0, 45.0, 45.0), Rect::new(55.0, 55.0, 100.0, 100.0), Rect::new(0.0, 55.0, 45.0, 100.0)];
        let noted = |lost: &LostImages| {
            areas.map(|area| {
                let mut warnings = vec![];
                lost.note_over(&doc, Some(&[area]), HiddenArtwork::Omitted, false, &mut warnings);
                warnings == [UNDECODED]
            })
        };
        let (mut found, mut of_pieces) = (std::collections::BTreeMap::new(), std::collections::BTreeMap::new());
        for loss in lost.by_object {
            let (id, piece) = (loss.id, loss.piece);
            let mut lost = only(loss, Which::All);
            found.insert(id, (piece, noted(&lost)));
            // A piece has an id that is on no object.
            (lost.by_object[0].id, lost.by_object[0].piece) = (NodeId(1000), true);
            of_pieces.insert(id, noted(&lost));
        }
        let [near, far, tile] = ids;
        let expected = [(near, [true, false, false]), (far, [false, true, false]), (tile, [false, false, true])];
        assert_eq!(of_pieces.into_iter().collect::<Vec<_>>(), expected);
        assert_eq!(found.into_iter().collect::<Vec<_>>(), expected.map(|(id, areas)| (id, (false, areas))));
    }

    #[test]
    fn a_missing_image_under_a_raster_effect_in_an_omitted_mask_is_not_noted() {
        let mut doc = Document::new(100.0, 100.0);
        let masked = masked_rectangle(&mut doc);
        doc.insert(Some(doc.layers[0].id), 0, masked).unwrap();
        for (which, omit_masks, expected) in [
            (TINY, true, vec![]),
            (Which::Pixel { cmyk: false, filters: true }, false, vec![UNDECODED]),
            (Which::All, true, vec![]),
            (Which::All, false, vec![UNDECODED]),
        ] {
            assert_eq!(noted(&doc, which, omit_masks), expected);
        }
    }

    /// An effect on a group draws its members with their opacity masks into an image, also in a file
    /// without opacity masks. An effect on the group's own fill draws only that fill, except in a
    /// symbol, whose groups become images whole, and on a stroke without weight, which paints
    /// nothing beside the members.
    #[test]
    fn a_group_effect_counts_the_masks_of_its_members_and_a_fill_effect_does_not() {
        let mut on_group = Appearance::default();
        on_group.effects.push(radial());
        let mut on_fill = Appearance::default_art();
        on_fill.items[0].effects_mut().push(radial());
        let mut on_empty_stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
        on_empty_stroke.items[1].effects_mut().push(radial());
        let mut on_both = on_fill.clone();
        on_both.effects.push(radial());
        for (what, appearance, in_symbol, expected) in [
            ("group", &on_group, false, vec![UNDECODED]),
            ("fill", &on_fill, false, vec![]),
            ("fill in a symbol", &on_fill, true, vec![UNDECODED]),
            ("stroke without weight", &on_empty_stroke, false, vec![UNDECODED]),
            ("group and fill", &on_both, false, vec![UNDECODED]),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let masked = masked_rectangle(&mut doc);
            let mut art = Node::group(doc.alloc_id(), vec![Arc::new(masked)]);
            art.appearance = appearance.clone().into();
            if in_symbol {
                doc.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(art), dynamic: false });
                art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
            }
            doc.insert(Some(doc.layers[0].id), 0, art).unwrap();
            for which in [TINY, Which::All] {
                assert_eq!(noted(&doc, which, true), expected, "effect on the {what}");
                assert_eq!(noted(&doc, which, false), vec![UNDECODED], "effect on the {what}, in a file with opacity masks");
            }
        }
    }

    /// The pattern of a group's blurred fill is drawn into the image of that fill.
    #[test]
    fn a_missing_image_in_the_pattern_of_a_blurred_group_fill_is_noted() {
        let mut doc = Document::new(100.0, 100.0);
        let mut tile = blurred_missing_image(&mut doc);
        tile.appearance.effects.clear();
        doc.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let shape = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 20.0));
        let member = Node::path(doc.alloc_id(), shape, Appearance::default_art());
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
        let paint = Paint::Pattern { pattern: "Tile".into(), xf: Default::default() };
        group.appearance = Appearance::basic(paint, Paint::None, 1.0).into();
        let id = group.id;
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        assert_eq!(noted(&doc, Which::All, true), Vec::<String>::new());
        doc.node_mut(id).unwrap().appearance.items[0].effects_mut().push(radial());
        assert_eq!(noted(&doc, Which::All, true), vec![UNDECODED]);
    }
}
