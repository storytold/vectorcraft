//! The images that raster effects were drawn as images without, as they failed to decode or the
//! document doesn't hold their pixels, and whether the art that a print job or an export writes
//! misses one of them. Also the images of raster effects that lose a blend mode, those that mix a stain
//! by the amounts of each ink, those that a size limit made coarser than they were asked for, and the
//! objects that hold more turned images than an export makes.

use std::cell::OnceCell;
use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_color::Paint;
use vectorcraft_doc::swatches::{node_paints, node_paints_mut};
use vectorcraft_doc::{Document, ImageBlob, Node, NodeId};
use vectorcraft_render::DecodeFailures;

use super::report::{FlattenReport, MembersLeft, ObjectLoss, Reduction, UNSIZED_SYMBOLS, reduction_warnings, unturned_warning};
use super::{BlendLosses, Result, UNDECODED, Which, imaged};
use crate::cmd::fileio::{HiddenArtwork, OverriddenArt, UndrawnInDefinitions, drawn_definitions, drawn_ids, shown_art, with_changed_instances_apart};
use crate::cmd::fonts::{PrintedImage, PrintedObjects, SharedArt, exported_art, image_holds_members};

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
    /// The images of effects that mix a stain by the amounts of each ink ([`super::INKS_MIXED`]).
    pub inks_mixed: BlendLosses,
    /// The live objects, and the groups in place of some, whose members have raster effects that the export
    /// had no room for ([`FlattenReport::members_left`]).
    pub members_left: MembersLeft,
    /// The objects with more turned images than staging makes ([`FlattenReport::take_unturned`]), listed as
    /// those of `by_object` are, without lost images.
    unturned: Vec<ObjectLoss>,
    /// The images that a size limit made coarser than they were asked for.
    reductions: Vec<Reduction>,
    /// [`FlattenReport::first_piece_id`].
    first_piece_id: u64,
    /// Whether the writer uses a solid color for patterns outside raster effects.
    omit_pattern_tiles: bool,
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
    /// was `before`. The report keeps its reductions.
    pub(super) fn take(report: &mut FlattenReport, before: u64) -> Self {
        Self {
            any: vectorcraft_render::decode_failures() > before,
            which: Some(report.which),
            by_object: report.take_lost(),
            staged_images: std::mem::take(&mut report.staged_images),
            blends_lost: report.blends_lost.clone(),
            inks_mixed: report.inks_mixed.clone(),
            members_left: std::mem::take(&mut report.members_left),
            unturned: report.take_unturned(),
            reductions: report.reductions.clone(),
            first_piece_id: report.first_piece_id(),
            omit_pattern_tiles: false,
            unsized_symbols: report.unsized_symbols,
        }
    }

    /// The warning about the written `objects`, and pieces that belong to no object, that hold more turned
    /// images than staging makes. An object that several instances of its symbol show counts once.
    pub fn unturned_from(&self, objects: &PrintedObjects) -> Option<String> {
        let unturned: HashSet<_> = Self::written(&self.unturned, objects).map(|loss| (&loss.art, loss.id)).collect();
        unturned_warning(unturned.len())
    }

    /// Add the warning of [`Self::unturned_from`] for an export of `doc` to `warnings`. The other arguments
    /// are those of [`Self::note_over`].
    pub fn note_unturned(&self, doc: &Document, regions: Option<&[Rect]>, hidden: HiddenArtwork, omit_masks: bool, warnings: &mut Vec<String>) {
        if let Some(which) = self.which.filter(|_| !self.unturned.is_empty()) {
            let written = exported_art(&doc.with_placed_art(), regions, hidden, omit_masks, false, &|n| imaged(n, which));
            warnings.extend(self.unturned_from(&written.objects));
        }
    }

    /// The warnings about the images that a size limit made coarser than they were asked for, one for
    /// each of the written `objects` of `doc`. An image made for a symbol instance that has raster effects
    /// of its own counts with the instance. An object in a symbol or pattern counts when `draws` says that
    /// the written art uses the symbol (`false`) or pattern (`true`) with that name and draws the object in it.
    /// It is also told whether staging made the image, which can be drawn into another image. An object of a
    /// placed file counts when that file's own objects with its id print, and a piece of no object when any of
    /// the file does.
    pub fn resolution_warnings(
        &self,
        doc: &Document,
        objects: &PrintedObjects,
        draws: impl Fn(bool, &(bool, String), NodeId) -> bool,
    ) -> Vec<String> {
        let first_new_id = doc.peek_next_id();
        let written = |r: &&Reduction| {
            let id = r.instance.unwrap_or(r.id);
            if let Some(made) = r.definition.as_ref().filter(|_| r.file.is_none()) {
                return draws(made.staged, &made.key, id);
            }
            match &r.file {
                Some(file) => {
                    let in_file = objects.in_files.get(file).is_some_and(|ids| ids.contains(&id));
                    (in_file || id.0 >= self.first_piece_id) && !objects.unshown.contains(&SharedArt::File(file.clone()))
                }
                None => objects.ids.contains(&id) || id.0 >= first_new_id,
            }
        };
        reduction_warnings(self.reductions.iter().filter(written).cloned())
    }

    /// Leave out the reduced images in the tiles of patterns, for a format that writes one color in place
    /// of the tiles, except for staged tiles drawn into the images of other objects.
    pub fn omit_pattern_tiles(&mut self) {
        self.omit_pattern_tiles = true;
        self.reductions.retain(|r| r.definition.as_ref().is_none_or(|made| made.staged || !made.key.0));
    }

    /// Add [`Self::resolution_warnings`] to `warnings` for an export of `doc`, with the arguments of
    /// [`Self::note_over`]. `prepared` is `doc` with its raster effects as images. The padding of an image
    /// can reach a region that the object does not.
    pub fn note_resolution_over(
        &self,
        doc: &Document,
        prepared: &Document,
        regions: Option<&[Rect]>,
        hidden: HiddenArtwork,
        omit_masks: bool,
        warnings: &mut Vec<String>,
    ) {
        let Some(which) = self.which.filter(|_| !self.reductions.is_empty()) else { return };
        // Flattening mounts the files that brushes place, too.
        let scoped = vectorcraft_brush::with_placed_brushes(doc);
        let mounted = scoped.with_placed_art();
        let mounted = mounted.without_template_layers();
        let written = exported_art(&mounted, regions, hidden, omit_masks, self.omit_pattern_tiles, &|n| imaged(n, which));
        let mut objects = written.objects;
        let art = |doc: &Document| {
            let shown = shown_art(doc, regions.unwrap_or_default(), hidden);
            let omits = omit_masks || self.omit_pattern_tiles;
            let omitted = Omitted { which, masks: omit_masks, pattern_tiles: self.omit_pattern_tiles };
            let without = omits.then(|| omitted.taken_from(&shown));
            WrittenArt { shown, without }
        };
        let after = art(&prepared.without_template_layers());
        objects.ids.extend(drawn_ids(after.art()));
        let (before, used_before, used_after) = (OnceCell::new(), OnceCell::new(), OnceCell::new());
        let art_before = || before.get_or_init(|| art(&mounted));
        let undrawn = UndrawnInDefinitions::default();
        let draws = |staged: bool, key: &(bool, String), id: NodeId| {
            if self.omit_pattern_tiles && key.0 {
                // The art before the export has no tiles here, so they are looked up in the document.
                return written.raster_patterns.contains(&key.1) && undrawn.draws(&mounted, key, id);
            }
            let used = if staged { used_before.get_or_init(|| art_before().definitions()) } else { used_after.get_or_init(|| after.definitions()) };
            used.contains(key) && undrawn.draws(&art_before().shown, key, id)
        };
        // Each is of another object, also where files with one name give two of them the same text.
        warnings.extend(self.resolution_warnings(doc, &objects, draws));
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
        Self::written(&self.by_object, objects).map(|loss| &loss.images).filter(|lost| counts(lost)).any(|lost| {
            images.iter().any(|image| image.in_effect && lost.no_room_for(&image.blob))
                || self.staged_images.iter().any(|blob| lost.no_room_for(blob))
                || lost.no_room_outside(art.images.values())
        })
    }

    /// Those of `losses` that are of `objects`, and those of pieces that belong to no object. Those in
    /// placed files, symbols and patterns that show in no written art are left out, whatever their ids:
    /// the objects of a file have ids of the file's own. A loss in the art of a symbol instance counts where
    /// that instance prints.
    fn written<'a>(losses: &'a [ObjectLoss], objects: &'a PrintedObjects) -> impl Iterator<Item = &'a ObjectLoss> {
        let shown = move |loss: &ObjectLoss| loss.art.as_ref().is_none_or(|art| !objects.unshown.contains(art));
        let prints = move |loss: &ObjectLoss| {
            let id = loss.shown_id();
            match &loss.art {
                Some(SharedArt::File(file)) => objects.in_files.get(file).is_some_and(|ids| ids.contains(&id)),
                _ if loss.own => objects.ids.contains(&id),
                // The document holds the symbols and patterns of its files too. Baking can put the art of a
                // file in the layers.
                _ => objects.ids.contains(&id) || objects.in_files.values().any(|ids| ids.contains(&id)),
            }
        };
        losses.iter().filter(move |loss| shown(loss) && ((loss.piece && loss.instance.is_none()) || prints(loss)))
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
        let written = exported_art(&mounted, regions, hidden, omit_masks, false, &|n| imaged(n, which));
        // Effects that the preparation leaves alone (a hidden object's, or those SVG draws live)
        // lose nothing, whatever is lost in art the file leaves out.
        if Self::written(&self.by_object, &written.objects).next().is_none() {
            return Ok(false);
        }
        Ok(written.missing_in_effect || self.missing_from(doc, &written.images, &written.objects)?)
    }
}

/// The symbols (`false`) and patterns (`true`), by name, and the keys of the placed files that art shows, as
/// [`drawn_definitions`] gives them.
type Shown = (HashSet<(bool, String)>, HashSet<String>);

/// The art of a document that an export shows.
struct WrittenArt {
    shown: Document,
    /// `shown` without the art that the format leaves out ([`Omitted::taken_from`]), when it leaves out any.
    without: Option<(Document, OverriddenArt)>,
}

impl WrittenArt {
    fn art(&self) -> &Document {
        self.without.as_ref().map_or(&self.shown, |(art, _)| art)
    }

    /// The symbols (`false`) and patterns (`true`) that this art draws, by their names in the document.
    fn definitions(&self) -> HashSet<(bool, String)> {
        let (drawn, _) = drawn_definitions(self.art());
        match &self.without {
            Some((_, changed)) => changed.names(drawn),
            None => drawn,
        }
    }
}

/// The art that a format leaves out where it writes vector objects. An object drawn into an image draws it.
#[derive(Clone, Copy)]
struct Omitted {
    /// The raster effects that are drawn as images.
    which: Which,
    masks: bool,
    pattern_tiles: bool,
}

impl Omitted {
    /// `art`, a document with its placed files mounted, without this art in its vector objects and in its
    /// symbols, patterns and placed files. Those that an object drawn into an image shows keep it. Each
    /// instance that changes its symbol's art has a symbol of its own ([`with_changed_instances_apart`]),
    /// since the change can show or hide what is drawn into images.
    fn taken_from(self, art: &Document) -> (Document, OverriddenArt) {
        let (mut art, changed) = with_changed_instances_apart(art);
        // What the file shows once this art is gone. Images in other definitions and files are not written.
        let mut written = art.clone();
        self.take_except(&mut written, &Default::default());
        let in_images = self.drawn_in_images(&art, &drawn_definitions(&written));
        self.take_except(&mut art, &in_images);
        (art, changed)
    }

    /// Take this art out of `art` as [`Self::taken_from`] does, where the symbols and patterns of `drawn` and the
    /// placed files of `files` keep it.
    fn take_except(self, art: &mut Document, (drawn, files): &Shown) {
        let prune = |root: &mut Arc<Node>, own: bool| {
            if let Some(node) = self.without(root, own) {
                *root = Arc::new(node);
            }
        };
        art.layers.iter_mut().for_each(|root| prune(root, true));
        for symbol in art.symbols.iter_mut().filter(|symbol| !drawn.contains(&(false, symbol.name.clone()))) {
            prune(&mut symbol.art, false);
        }
        for pattern in art.patterns.iter_mut().filter(|pattern| !drawn.contains(&(true, pattern.name.clone()))) {
            pattern.art.iter_mut().for_each(|root| prune(root, false));
        }
        for key in art.placed_files_where(|_| true).into_iter().filter(|key| !files.contains(key)) {
            if let Some(node) = art.placed_file_art(&key).and_then(|root| self.without(&root, false)) {
                art.bake_placed_art(&key, node);
            }
        }
    }

    /// The symbols, patterns and placed files that objects drawn into images show: those in the layers of
    /// `art` and in the symbols, patterns and placed files of `written`.
    fn drawn_in_images(self, art: &Document, (drawn, files): &Shown) -> Shown {
        let mut images = vec![];
        art.layers.iter().for_each(|root| self.images_in(root, true, false, &mut images));
        for symbol in art.symbols.iter().filter(|symbol| drawn.contains(&(false, symbol.name.clone()))) {
            // The root of a symbol draws at any opacity.
            let root = Node { opacity: 1.0, ..Node::clone(&symbol.art) };
            self.images_in(&root, false, false, &mut images);
        }
        for pattern in art.patterns.iter().filter(|pattern| drawn.contains(&(true, pattern.name.clone()))) {
            pattern.art.iter().for_each(|root| self.images_in(root, false, false, &mut images));
        }
        // This art names the resources as `art` does.
        for root in files.iter().filter_map(|key| art.placed_file_art(key)) {
            self.images_in(&root, false, false, &mut images);
        }
        if images.is_empty() {
            return Default::default();
        }
        let mut shown = art.clone();
        shown.layers = images;
        drawn_definitions(&shown)
    }

    /// Add what the images of `n` and of the objects in it draw to `images`. `own` tells whether `n` is in the
    /// layers of the document ([`image_holds_members`]). The opacity mask of an object is not in its image.
    /// Objects at 0% opacity draw nothing, unless they are `in_blend`, whose steps can show them.
    fn images_in(self, n: &Node, own: bool, in_blend: bool, images: &mut Vec<Arc<Node>>) {
        if !in_blend && n.opacity <= 0.0 {
            return;
        }
        let whole = self.holds_members(n, own);
        if whole || imaged(n, self.which) {
            let mut image = n.clone().with_mask(None);
            image.opacity = 1.0;
            if !whole && let Some(children) = image.children_mut() {
                children.clear();
            }
            images.push(Arc::new(image));
        }
        if !whole {
            let members = vectorcraft_doc::live::shows_hidden_members(n, in_blend);
            n.children().into_iter().flatten().for_each(|child| self.images_in(child, own, members, images));
        }
    }

    /// Whether the members of `n` are drawn into its image.
    fn holds_members(self, n: &Node, own: bool) -> bool {
        let drawn = |n: &Node| imaged(n, self.which);
        if own { image_holds_members(n, &drawn) } else { drawn(n) }
    }

    /// `n` without this art, `None` when it has none. `own` is as in [`Self::images_in`].
    fn without(self, n: &Node, own: bool) -> Option<Node> {
        let mut out = None;
        if self.masks && n.extras().mask.is_some() {
            out.insert(n.clone()).extras_mut().mask = None;
        }
        if self.holds_members(n, own) {
            return out;
        }
        if let Some(mask) = n.extras().mask.as_ref().filter(|_| !self.masks)
            && let Some(art) = self.without(&mask.art, false)
            && let Some(mask) = &mut out.get_or_insert_with(|| n.clone()).extras_mut().mask
        {
            mask.art = Arc::new(art);
        }
        // The image of a fill or stroke draws its pattern.
        if self.pattern_tiles && !imaged(n, self.which) && node_paints(n).any(|paint| matches!(paint, Paint::Pattern { .. })) {
            for paint in node_paints_mut(out.get_or_insert_with(|| n.clone())) {
                if matches!(paint, Paint::Pattern { .. }) {
                    *paint = Paint::None;
                }
            }
        }
        for (i, child) in n.children().into_iter().flatten().enumerate() {
            if let Some(child) = self.without(child, own)
                && let Some(children) = out.get_or_insert_with(|| n.clone()).children_mut()
            {
                children[i] = Arc::new(child);
            }
        }
        out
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

    /// The warning about too many turned images counts the objects that an export writes: not one in the
    /// art of a symbol that no instance shows, or one outside the exported area. SVG export and PDF export
    /// count the same objects.
    #[test]
    fn unturned_images_are_noted_for_the_written_objects_alone() {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let black = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let square = |x: f64| craft_geom::shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0));
        let (shown, member) = (doc.alloc_id(), doc.alloc_id());
        doc.insert(Some(layer), 0, Node::path(shown, square(10.0), black())).unwrap();
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(Node::path(member, square(10.0), black())) });

        let noted = |doc: &Document, regions: Option<&[Rect]>| {
            [Which::Pixel { cmyk: false, filters: true }, Which::All].map(|which| {
                let unturned = [shown, member].map(|id| lost_by(id, None, which).by_object.remove(0)).into();
                let lost = LostImages { which: Some(which), unturned, ..Default::default() };
                let mut warnings = vec![];
                lost.note_unturned(doc, regions, HiddenArtwork::Omitted, false, &mut warnings);
                warnings.iter().map(|w| w.split_whitespace().next().unwrap_or_default().to_owned()).collect::<Vec<_>>()
            })
        };
        assert_eq!(noted(&doc, None), [["One"], ["One"]]);
        assert_eq!(noted(&doc, Some(&[Rect::new(60.0, 60.0, 90.0, 90.0)])), [[""; 0]; 2]);

        let kind = NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((40.0, 0.0)) };
        let instance = Node::new(doc.alloc_id(), kind);
        doc.insert(Some(layer), 0, instance).unwrap();
        assert_eq!(noted(&doc, None), [["2"], ["2"]]);
    }

    /// What is left out where object `id` of the document, or of the placed file `file`, lost an image.
    fn lost_by(id: NodeId, file: Option<&str>, which: Which) -> LostImages {
        let art = file.map(|key| SharedArt::File(key.to_owned()));
        only(ObjectLoss { own: art.is_none(), art, id, piece: false, instance: None, images: DecodeFailures::default() }, which)
    }

    /// What is recorded for the art of a symbol instance counts where that instance prints, and not where
    /// another instance of the symbol shows the same object. An object that both miss counts once.
    #[test]
    fn a_loss_in_the_art_of_an_instance_counts_where_that_instance_prints() {
        let mut doc = Document::new(100.0, 100.0);
        let member = blurred_missing_image(&mut doc);
        doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(member.clone()) });
        let [near, far] = [0.0, 60.0].map(|moved| {
            let kind = NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((moved, moved)) };
            let instance = Node::new(doc.alloc_id(), kind);
            doc.insert(Some(doc.layers[0].id), 0, instance.clone()).unwrap();
            instance
        });
        let areas = [Some([Rect::new(0.0, 0.0, 45.0, 45.0)]), Some([Rect::new(55.0, 55.0, 100.0, 100.0)]), None];

        let piece = Node::group(NodeId(doc.peek_next_id()), vec![]);
        for (failed, expected) in [(vec![&near], [1, 0, 1]), (vec![&far], [0, 1, 1]), (vec![&near, &far], [1, 1, 1])] {
            // An instance that the flattening makes counts as the one that it is made of.
            for made in [false, true] {
                let mut report = FlattenReport::new(Which::All, &doc);
                for &instance in &failed {
                    let checkpoint = report.checkpoint();
                    let noted = if made { NodeId(piece.id.0 + 1) } else { instance.id };
                    report.in_instance(noted, |report| {
                        report.record_staging_fallback(&piece);
                        report.attribute_since(checkpoint, &member);
                    });
                    report.attribute_since(checkpoint, instance);
                }
                let lost = LostImages::take(&mut report, vectorcraft_render::decode_failures());
                let counts = areas.map(|area| {
                    let mut warnings = vec![];
                    lost.note_unturned(&doc, area.as_ref().map(|area| &area[..]), HiddenArtwork::Omitted, false, &mut warnings);
                    // The warning starts with the number of objects.
                    warnings.iter().filter(|w| w.starts_with("One ")).count()
                });
                let failed: Vec<_> = failed.iter().map(|instance| instance.id).collect();
                assert_eq!(counts, expected, "no room for {failed:?} of {:?} and {:?}, made {made}", near.id, far.id);
            }
        }

        for (instance, expected) in [(near.id, [true, false, true]), (far.id, [false, true, true])] {
            let mut lost = lost_by(member.id, None, Which::All);
            lost.by_object[0].instance = Some(instance);
            let noted = areas.map(|area| {
                let mut warnings = vec![];
                lost.note_over(&doc, area.as_ref().map(|area| &area[..]), HiddenArtwork::Omitted, false, &mut warnings);
                warnings == [UNDECODED]
            });
            assert_eq!(noted, expected, "an image lost for {instance:?} of {:?} and {:?}", near.id, far.id);
        }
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
        let lost = lost_by_piece(NodeId(doc.peek_next_id()), None, which);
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

    /// A loss of an object that a placed file has outside the exported area is not noted because an object
    /// of the document with the same id shows there, beside another object of the file. Nor is that of an
    /// object of the document there because one of the file with its id shows.
    #[test]
    fn a_loss_of_a_cropped_object_in_a_placed_file_is_not_noted_for_an_object_with_its_id() {
        let key = "engine-file-lost-image-shared-id";
        let mut file = Document::new(100.0, 100.0);
        let (near, far) = (NodeId(60), NodeId(61));
        let art = [(near, 0.0), (far, 60.0)].map(|(id, moved)| {
            let mut n = blurred_missing_image(&mut file);
            n.id = id;
            if let NodeKind::Image(image) = &mut n.kind {
                image.xf = Affine::translate((10.0 + moved, 10.0 + moved));
            }
            n
        });
        let (mut doc, _) = placing(key, 65, file, art.into());
        doc.reserve_ids(far.0 + 1);
        let mut own = blurred_missing_image(&mut doc);
        own.id = far;
        let mut own_far = own.clone();
        own_far.id = near;
        if let NodeKind::Image(image) = &mut own_far.kind {
            image.xf = Affine::translate((70.0, 70.0));
        }
        for n in [own, own_far] {
            doc.insert(Some(doc.layers[0].id), 0, n).unwrap();
        }

        let near_area = Rect::new(0.0, 0.0, 45.0, 45.0);
        for (id, file, expected) in [(far, Some(key), vec![]), (near, Some(key), vec![UNDECODED]), (far, None, vec![UNDECODED]), (near, None, vec![])]
        {
            let mut warnings = vec![];
            lost_by(id, file, Which::All).note_over(&doc, Some(&[near_area]), HiddenArtwork::Omitted, false, &mut warnings);
            assert_eq!(warnings, expected, "{id:?} of {file:?}");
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
