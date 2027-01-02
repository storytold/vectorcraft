//! The art of the placed documents in an image with ink plates. A plate recolors object by object, and the
//! colors of a placed document are in its file.

use std::collections::BTreeSet;
use std::sync::Arc;

use vectorcraft_color::Paint;
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::inks::spot_color;
use vectorcraft_doc::swatches::{node_paints, override_paints};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeKind, live, symbol_overrides};
use vectorcraft_render::effects;

use super::definitions::{Definitions, Question, own_symbols, walk_with_enabled_masks};
use super::same_placed_ink;
use crate::analysis::{Faces, Scratch, carried_live_art};
use crate::options::FlattenOptions;
use crate::plates::rename_image_plates;

/// Opens mounted placed documents as groups in their file's inks and returns the art with its resources.
/// This includes placements in opacity masks, symbol instances, inline graphics, live objects and patterns.
/// Instances and live objects that mix inks stay as they are. Returns `None` if nothing opens, the art
/// exceeds the object limit, opening changes how effects draw, or image plates can't be read.
pub(crate) fn with_placed_art(doc: &Document, art: &Node) -> Option<(Document, Node)> {
    let mut opening = Opening { doc, definitions: Definitions::new(doc), scratch: None, refused: false };
    let (_, tiles) = drawn(doc, art);
    let mut art = art.clone();
    opening.open(&mut art, false, Faces::default(), 0);
    for name in tiles {
        let Some(pattern) = doc.pattern(name) else { continue };
        let mut tile = pattern.art.clone();
        for n in &mut tile {
            opening.open(Arc::make_mut(n), false, Faces::default(), 0);
        }
        let patterns = opening.scratch.iter_mut().flat_map(|sc| sc.doc.patterns.iter_mut());
        patterns.filter(|p| p.name == name).for_each(|p| p.art.clone_from(&tile));
    }
    let refused = opening.refused;
    let sc = opening.scratch.filter(|sc| !(refused || sc.live_refused || sc.symbols_refused || sc.effects_follow_axes))?;
    let mut opened = sc.doc;
    opened.swatches = doc.swatches.clone();
    name_image_plates(&mut opened, &art)?;
    Some((opened, art))
}

/// Gives the spot plates of the images that `art` of `doc` draws the names that the other art of their files
/// uses for these inks in `doc` ([`Document::private_image_plates`]). `None` when the plates of an image
/// can't be named.
fn name_image_plates(doc: &mut Document, art: &Node) -> Option<()> {
    let (mut shown, mut unnamed) = (BTreeSet::new(), false);
    for root in drawn(doc, art).0 {
        walk_with_enabled_masks(root, &mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                shown.insert(im.key.clone());
                // Pixels made from an image in a file do not tell which file it is.
                let plates = im.pixels.as_ref().map(|blob| blob.spot_plates()).unwrap_or_default();
                unnamed |= plates.iter().any(|(name, _)| spot_color(doc, name).is_none());
            }
        });
    }
    if unnamed {
        return None;
    }
    for (key, mut names) in doc.private_image_plates(&shown) {
        // An ink that several files define in one way is recolored as the first of its names.
        for name in names.values_mut() {
            if let Some(first) = doc.private_placed_swatches().keys().find(|first| same_placed_ink(doc, first, name)) {
                name.clone_from(first);
            }
        }
        let renamed = rename_image_plates(doc.images.get(&key)?, &names).ok()??;
        doc.images.insert(key, renamed);
    }
    Some(())
}

/// `art` of `doc` with the art of the symbols and pattern tiles that it draws at any depth, each once, and
/// the names of those patterns. A disabled opacity mask draws nothing.
fn drawn<'a>(doc: &'a Document, art: &'a Node) -> (Vec<&'a Node>, BTreeSet<&'a str>) {
    let (mut roots, mut symbols, mut patterns) = (vec![art], BTreeSet::new(), BTreeSet::new());
    let mut next = 0;
    while let Some(&root) = roots.get(next) {
        next += 1;
        walk_with_enabled_masks(root, &mut |n| {
            for name in own_symbols(n) {
                if symbols.insert(name) {
                    roots.extend(doc.symbol(name).map(|s| &*s.art));
                }
            }
            for paint in node_paints(n).chain(override_paints(n)) {
                if let Paint::Pattern { pattern, .. } = paint
                    && patterns.insert(pattern.as_str())
                {
                    roots.extend(doc.pattern(pattern).into_iter().flat_map(|p| &p.art).map(|n| &**n));
                }
            }
        });
    }
    (roots, patterns)
}

/// Detects visible raster effects in the art `n` draws.
fn has_raster_effect(n: &Node) -> bool {
    let raster = |effects: &[Effect]| effects.iter().any(|e| e.visible && effects::is_raster(&e.id));
    let in_appearance = |a: &Appearance| raster(&a.effects) || a.items.iter().any(|i| i.visible() && raster(i.effects()));
    in_appearance(&n.appearance)
        || matches!(&n.kind, NodeKind::Text(t) if t.type_path_appearance().is_some_and(in_appearance))
        || n.extras().mask.as_ref().is_some_and(|m| !m.disabled && has_raster_effect(&m.art))
        || has_inner_raster_effect(n)
}

/// Detects visible raster effects in an object's members.
fn has_inner_raster_effect(n: &Node) -> bool {
    n.children().into_iter().flatten().any(|c| c.visible && has_raster_effect(c))
}

struct Opening<'a> {
    doc: &'a Document,
    definitions: Definitions<'a>,
    /// Holds the resources of the opened art. Made for the first placed document.
    scratch: Option<Scratch>,
    /// The opened art exceeded its object limit or would change how raster effects draw.
    refused: bool,
}

impl Opening<'_> {
    fn scratch(&mut self) -> &mut Scratch {
        self.scratch.get_or_insert_with(|| {
            let mut resources = self.doc.clone();
            // Mounting a file adds its swatches under the names they have there too, which would be
            // taken for swatches that the document defines in the same way.
            resources.swatches.retain(|w| self.doc.is_own_swatch(w));
            let mut sc = Scratch::new(resources, FlattenOptions::default());
            // The files' swatches keep the names that the flattened regions give them.
            sc.alias_swatches = true;
            sc
        })
    }

    /// Opens the placed documents in `n`. `clipping`: `n` is in a clipping path, where a placed document
    /// clips by its frame. `faces`: what the objects around `n` make of 3D effects in it.
    fn open(&mut self, n: &mut Node, clipping: bool, faces: Faces, depth: usize) {
        if !n.visible || self.refused {
            return;
        }
        if depth >= MAX_DRAWN_DEPTH {
            self.refused = true;
            return;
        }
        let next = depth + 1;
        if let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled)
            && self.shows_placed_unmixed(&mask.art)
        {
            let was_visible = mask.art.visible;
            let mut art = mask.drawn_art();
            let root = Arc::make_mut(&mut art);
            let _shapes = effects::TypeOnOnePath::separate();
            self.open(root, false, Faces::default(), next);
            root.visible = was_visible;
            if let Some(mask) = n.extras_mut().mask.as_mut() {
                mask.art = art;
            }
        }
        if self.refused {
            return;
        }
        match &n.kind {
            NodeKind::PlacedDocument(_) if clipping => {
                if let Some(frame) = n.placed_frame() {
                    self.scratch();
                    *n = frame;
                }
            }
            NodeKind::PlacedDocument(p) => {
                if !self.doc.images.contains_key(&p.key) {
                    // The renderer draws nothing for a file that the document does not hold.
                    self.scratch();
                    *n = Node::group(n.id, vec![]);
                } else if let Some(read) = self.doc.mounted_placement(p) {
                    // The renderer draws raster effects in the file's coordinates, then places the pixels.
                    let translated = p.art_xf(read.frame).is_some_and(|xf| {
                        let [a, b, c, d, ..] = xf.as_coeffs();
                        [a - 1.0, b, c, d - 1.0].into_iter().all(|v| v.abs() <= 1e-6)
                    });
                    let (mut nested, mut raster) = (false, false);
                    for root in drawn(&read.doc, &read.art).0 {
                        walk_with_enabled_masks(root, &mut |n| nested |= matches!(n.kind, NodeKind::PlacedDocument(_)));
                        raster |= has_raster_effect(root);
                    }
                    let changes_raster =
                        !translated || nested || read.doc.raster_ppi() != self.doc.raster_ppi() || read.doc.raster_effects != self.doc.raster_effects;
                    if changes_raster && raster {
                        self.refused = true;
                        return;
                    }
                    let sc = self.scratch();
                    let made = sc.prepared_art_under(n, false, faces.inside(n));
                    // The copies that a live object makes of the document each hold its art.
                    match sc.symbol_nodes_left.checked_sub(made.count_with_masks() as u64) {
                        Some(left) => sc.symbol_nodes_left = left,
                        None => self.refused = true,
                    }
                    // A placement without art draws nothing.
                    *n = if matches!(made.kind, NodeKind::PlacedDocument(_)) { Node::group(n.id, vec![]) } else { made };
                    if matches!(n.kind, NodeKind::Group { .. }) {
                        self.open(n, false, faces, next);
                    }
                    self.refused |= changes_raster && has_inner_raster_effect(n);
                }
            }
            NodeKind::SymbolInstance { .. } | NodeKind::Text(_) => {
                if !clipping && self.shows_placed_unmixed(n) {
                    let sc = self.scratch();
                    let made = sc.prepared_art_under(n, false, faces.inside(n));
                    let (roots, _) = drawn(&sc.doc, &made);
                    self.refused |= has_inner_raster_effect(&made) || roots.into_iter().skip(1).any(has_raster_effect);
                    *n = made;
                    if matches!(n.kind, NodeKind::Group { .. }) {
                        self.open(n, false, faces, next);
                    }
                }
            }
            _ if live::is_live(n) => {
                if !clipping && self.shows_placed_unmixed(n) && !effects::keeping_spot_blends(|| effects::keeps_spot_blends(self.doc, n)) {
                    self.open_live(n, faces, next);
                }
            }
            _ => {
                let faces = faces.inside(n);
                let _shapes = effects::TypeOnOnePath::in_members_of(n);
                let clip_at = n.clipping_path_index();
                for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
                    self.open(Arc::make_mut(c), clipping || clip_at == Some(i), faces, next);
                }
            }
        }
    }

    /// Opens the placed documents in the art that live object `n` makes, in place of `n`.
    fn open_live(&mut self, n: &mut Node, faces: Faces, depth: usize) {
        let doc = self.doc;
        let before = live::generation_refusals();
        let sc = self.scratch();
        let mut left = usize::try_from(sc.symbol_nodes_left).unwrap_or(usize::MAX).min(live::MAX_GENERATED);
        let room = left;
        let made = live::with_inner_generation_budget(&mut left, || effects::expanded_live_group_for_drawing(Some(doc), n));
        sc.symbol_nodes_left -= (room - left) as u64;
        if live::generation_refusals() != before {
            self.refused = true;
            return;
        }
        let knockout = live::group_knockout(n, true);
        *n = Node { knockout, ..carried_live_art(doc, n, made, false) };
        self.open(n, false, faces, depth);
    }

    /// Whether `n` shows a placed document, and no instance in it mixes its paint with the art of its
    /// symbol: such a mix has no ink of its own once the instance is art.
    fn shows_placed_unmixed(&mut self, n: &Node) -> bool {
        let definitions = &mut self.definitions;
        let (mut shows, mut mixes) = (false, false);
        walk_with_enabled_masks(n, &mut |c| match &c.kind {
            NodeKind::PlacedDocument(_) => shows = true,
            NodeKind::SymbolInstance { symbol, .. } => {
                shows |= definitions.any(symbol, Question::PlacedDocuments);
                mixes |= symbol_overrides::mixes_paints(c) || definitions.any(symbol, Question::MixedPaints);
            }
            NodeKind::Text(t) => {
                for graphic in t.runs.iter().filter_map(|r| r.inline.as_ref()) {
                    shows |= definitions.any(&graphic.symbol, Question::PlacedDocuments);
                    mixes |= definitions.any(&graphic.symbol, Question::MixedPaints);
                }
            }
            NodeKind::Blend { .. } => mixes |= symbol_overrides::blends_a_stain(c),
            _ => {}
        });
        shows && !mixes
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::Color;
    use vectorcraft_doc::swatches::walk_with_masks;
    use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, ImageBlob, LinkInfo, NodeId, PlacedDocument, RepeatSpec, Symbol};

    use super::*;
    use crate::analysis::OBJECT_LIMIT;

    /// Sets the object limit back when it is dropped.
    struct Restore(u64);

    impl Drop for Restore {
        fn drop(&mut self) {
            OBJECT_LIMIT.set(self.0);
        }
    }

    fn square(id: u64, r: Rect) -> Arc<Node> {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    }

    /// Makes a group of `count` placements of a mounted file of three squares.
    fn placements(count: u64) -> (Document, Node) {
        placements_with_effect(count, None)
    }

    fn placements_with_effect(count: u64, effect: Option<Effect>) -> (Document, Node) {
        let key = if effect.is_some() { "opened-three-squares-with-effect" } else { "opened-three-squares" };
        let mut art = Node::group(NodeId(0), (1..4).map(|i| square(i, Rect::new(5.0, 5.0, 15.0, 15.0))).collect());
        if let Some(effect) = effect {
            Arc::make_mut(&mut art.children_mut().unwrap()[0]).appearance.effects.push(effect);
        }
        let mut d = Document::new(200.0, 200.0);
        let p = placed_file(&mut d, key, Document::new(40.0, 20.0), art);
        let placed = (0..count).map(|i| Arc::new(Node::new(NodeId(100 + i), NodeKind::PlacedDocument(Box::new(p.clone()))))).collect();
        let art = Node::group(NodeId(90), placed);
        d.insert(Some(d.layers[0].id), 0, art.clone()).unwrap();
        (d.with_placed_art().into_owned(), art)
    }

    /// Adds a file to the document and returns its placement.
    fn placed_file(d: &mut Document, key: &str, file: Document, art: Node) -> PlacedDocument {
        let p = PlacedDocument {
            link: LinkInfo::new("/art/three.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", p.key.as_bytes().to_vec());
        vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 40.0, 20.0)));
        d.images.insert(p.key.clone(), blob);
        p
    }

    fn blur() -> Effect {
        Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 4}), visible: true }
    }

    /// The placed documents left in `art`.
    fn left_in(art: &Node) -> usize {
        let mut left = 0;
        walk_with_masks(art, &mut |n| left += usize::from(matches!(n.kind, NodeKind::PlacedDocument(_))));
        left
    }

    /// A raster effect inside a placed document keeps the file's raster resolution.
    #[test]
    fn placed_raster_effects_keep_the_files_resolution() {
        let blur = blur();
        let (mut d, art) = placements_with_effect(1, Some(blur.clone()));
        assert_eq!(with_placed_art(&d, &art).map(|(_, art)| left_in(&art)), Some(0));
        d.raster_effects_ppi *= 2.0;
        assert!(with_placed_art(&d, &art).is_none());

        let (mut d, mut art) = placements(1);
        d.raster_effects_ppi *= 2.0;
        assert_eq!(with_placed_art(&d, &art).map(|(_, art)| left_in(&art)), Some(0));
        Arc::make_mut(&mut art.children_mut().unwrap()[0]).appearance.effects.push(blur);
        assert_eq!(with_placed_art(&d, &art).map(|(_, art)| left_in(&art)), Some(0));
    }

    /// An unrelated mounted file's raster resolution does not affect a moved placement.
    #[test]
    fn a_moved_placement_checks_its_own_files_resolution() {
        let (mut d, mut art) = placements_with_effect(1, Some(blur()));
        let mut file = Document::new(40.0, 20.0);
        file.raster_effects_ppi *= 2.0;
        let other = placed_file(&mut d, "opened-other-resolution", file, Node::group(NodeId(0), vec![]));
        d.mount_placed_resources([other.clone()]);
        assert_ne!(d.mounted_placement(&other).unwrap().doc.raster_ppi(), d.raster_ppi());

        let placed = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
        let NodeKind::PlacedDocument(p) = &mut placed.kind else { panic!("expected a placement") };
        p.xf = Affine::translate((10.0, 20.0));
        assert_eq!(with_placed_art(&d, &art).map(|(_, art)| left_in(&art)), Some(0));
    }

    /// A raster effect in a placed file's pattern tile prevents opening a scaled placement.
    #[test]
    fn a_scaled_placement_with_a_blurred_pattern_stays() {
        use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

        let rect = Rect::new(5.0, 5.0, 15.0, 15.0);
        let mut tile = square(1, rect);
        Arc::make_mut(&mut tile).appearance.effects.push(blur());
        let mut file = Document::new(40.0, 20.0);
        file.patterns.push(PatternDef::new("Tile", vec![tile]));
        let path = Node::path(NodeId(2), shapes::rectangle(rect), Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0));
        let mut d = Document::new(200.0, 200.0);
        let mut p = placed_file(&mut d, "opened-blurred-pattern", file, Node::group(NodeId(0), vec![Arc::new(path)]));
        d.mount_placed_resources([p.clone()]);
        assert!(d.mounted_placement(&p).is_some());
        p.width *= 2.0;
        p.height *= 2.0;
        let placed = Node::new(NodeId(100), NodeKind::PlacedDocument(Box::new(p)));
        assert!(with_placed_art(&d, &placed).is_none());
    }

    /// Adds what the art of an opacity mask shows to `file` and returns that art. Outside a mask, it keeps an
    /// unevenly scaled placement of the file from opening.
    fn refusing_mask_art(file: &mut Document, what: &str) -> Node {
        use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
        use vectorcraft_doc::separated::{InkPlate, Separated};
        use vectorcraft_doc::{ImageObject, InlineArt, TextObject, TextRun};

        let rect = Rect::new(5.0, 5.0, 15.0, 15.0);
        let mut blurred = square(10, rect);
        Arc::make_mut(&mut blurred).appearance.effects.push(blur());
        file.patterns.push(PatternDef::new("Tile", vec![blurred.clone()]));
        file.symbols.push(Symbol { name: "Badge".into(), art: blurred, dynamic: false });
        let kind = match what {
            "a symbol" => NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY },
            "an inline graphic" => {
                let mut text = TextObject::point((5.0, 15.0).into(), "", Default::default());
                text.runs = vec![TextRun::inline(InlineArt::new("Badge"), Default::default())];
                NodeKind::Text(Box::new(text))
            }
            "a pattern" => return Node::path(NodeId(11), shapes::rectangle(rect), Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0)),
            "an image with a plate of no swatch" => {
                let plates = vec![InkPlate { name: "Unknown Ink".into(), cmyk: [0.0, 0.9, 0.8, 0.0], data: vec![255] }];
                let pixels = ImageBlob::separated_tiff(&Separated::new(1, 1, plates).unwrap(), None, &[]).unwrap();
                NodeKind::Image(Box::new(ImageObject {
                    key: "plate".into(),
                    width: 1,
                    height: 1,
                    xf: Affine::scale(10.0),
                    link: None,
                    placement: Default::default(),
                    pixels: Some(Arc::new(pixels)),
                }))
            }
            "a geometry effect" => {
                let mut rough = Arc::unwrap_or_clone(square(11, rect));
                rough.appearance.effects.push(Effect { id: "distort.roughen".into(), params: serde_json::json!({}), visible: true });
                return rough;
            }
            _ => panic!("no such mask: {what}"),
        };
        Node::new(NodeId(11), kind)
    }

    /// What only a disabled opacity mask of a placed file shows does not keep the placement from opening:
    /// it opens as it does without the mask.
    #[test]
    fn a_placement_opens_with_a_disabled_mask_as_without_it() {
        for what in ["a symbol", "an inline graphic", "a pattern", "an image with a plate of no swatch", "a geometry effect"] {
            let open = |state: &str| {
                let mut file = Document::new(40.0, 20.0);
                let mut masked = square(1, Rect::new(5.0, 5.0, 15.0, 15.0));
                let art = refusing_mask_art(&mut file, what);
                if state != "removed" {
                    let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
                    mask.disabled = state == "disabled";
                    Arc::make_mut(&mut masked).extras_mut().mask = Some(Box::new(mask));
                }
                let mut d = Document::new(200.0, 200.0);
                let mut p = placed_file(&mut d, &format!("opened-mask-{state}-{what}"), file, Node::group(NodeId(0), vec![masked]));
                d.mount_placed_resources([p.clone()]);
                assert!(d.mounted_placement(&p).is_some(), "{what}, {state}");
                p.width *= 2.0;
                let placed = Node::new(NodeId(100), NodeKind::PlacedDocument(Box::new(p)));
                with_placed_art(&d, &placed).map(|(_, art)| (left_in(&art), art.count()))
            };
            let without = open("removed");
            assert_eq!(without.map(|(left, _)| left), Some(0), "{what}");
            // A geometry effect in an enabled mask is applied before the art is placed.
            assert_eq!(open("enabled"), without.filter(|_| what == "a geometry effect"), "{what}");
            assert_eq!(open("disabled"), without, "{what}");
        }
    }

    /// Opening a moved placement keeps its raster effects, and opening a scaled placement requires art without them.
    #[test]
    fn placed_raster_effects_allow_translation_only() {
        for effect in [Some(blur()), None] {
            let scaled = effect.is_none().then_some(0);
            let (d, mut art) = placements_with_effect(1, effect);
            for (scale, want) in [(1.0, Some(0)), (2.0, scaled)] {
                let placed = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
                let NodeKind::PlacedDocument(p) = &mut placed.kind else { panic!("expected a placement") };
                p.xf = Affine::translate((10.0, 20.0));
                p.width *= scale;
                p.height *= scale;
                assert_eq!(with_placed_art(&d, &art).map(|(_, art)| left_in(&art)), want);
            }
        }
    }

    /// Opening a symbol instance opens the placed art in its opacity mask too.
    #[test]
    fn an_instance_opens_placed_art_in_its_opacity_mask() {
        let (mut d, art) = placements(1);
        let mut placed = (*art.children().unwrap()[0]).clone();
        placed.visible = false;
        let mut art = square(91, Rect::new(0.0, 0.0, 40.0, 20.0));
        Arc::make_mut(&mut art).extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(placed, true)));
        d.symbols.push(Symbol { name: "Badge".into(), art, dynamic: false });
        let n = Node::new(NodeId(92), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
        let (_, opened) = with_placed_art(&d, &n).unwrap();
        assert_eq!(left_in(&opened), 0);
    }

    /// Opening an inline graphic opens the placed art of its symbol.
    #[test]
    fn an_inline_graphic_opens_placed_art() {
        use vectorcraft_doc::{InlineArt, TextObject, TextRun};

        let (mut d, art) = placements(1);
        d.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(art), dynamic: false });
        let mut text = TextObject::point((10.0, 40.0).into(), "", Default::default());
        text.runs = vec![TextRun::inline(InlineArt::new("Badge"), Default::default())];
        let n = Node::new(NodeId(92), NodeKind::Text(Box::new(text)));
        let (_, opened) = with_placed_art(&d, &n).unwrap();
        assert_eq!(left_in(&opened), 0);
        let mut squares = 0;
        opened.walk(&mut |n| squares += usize::from(matches!(n.kind, NodeKind::Path { .. }) && !n.is_clipping_path()));
        assert!(squares >= 3);
    }

    /// The art of a placed document draws the steps that its blend of a shape and type has.
    #[test]
    fn a_placed_blend_of_a_shape_and_type_keeps_its_steps() {
        use vectorcraft_doc::{BlendSpacing, BlendSpec, TextObject};

        let text = TextObject::point((26.0, 16.0).into(), "A", Default::default());
        let keys = vec![square(1, Rect::new(2.0, 4.0, 14.0, 16.0)), Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(text))))];
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
        let blend = Node::new(NodeId(3), NodeKind::Blend { children: keys, spec: spec.into() });
        let mut d = Document::new(200.0, 200.0);
        let p = placed_file(&mut d, "opened-blend-with-type", Document::new(40.0, 20.0), blend);
        let art = Node::new(NodeId(100), NodeKind::PlacedDocument(Box::new(p)));
        d.insert(Some(d.layers[0].id), 0, art.clone()).unwrap();
        let d = d.with_placed_art().into_owned();

        let (resources, opened) = with_placed_art(&d, &art).unwrap();
        assert_eq!(left_in(&opened), 0);
        let (covered, changed) = covered_pixels((&d, art), (&resources, opened));
        assert!(covered > 1000, "the blend draws: {covered} pixels");
        assert_eq!(changed, 0, "pixels that the opened art draws in another way");
    }

    /// How many pixels of a 40 × 20 pt page, at 4 pixels per point, `art` covers in its document, and how many of
    /// all of them `opened` covers in another way.
    fn covered_pixels((d, art): (&Document, Node), (resources, opened): (&Document, Node)) -> (usize, usize) {
        let mut renderer = vectorcraft_render::Renderer::new();
        let mut alphas = |d: &Document, n: Node| -> Vec<u8> {
            let page = renderer.render_region(&crate::isolated_doc(d, vec![n]), Rect::new(0.0, 0.0, 40.0, 20.0), 4.0, false);
            page.pixels.iter().skip(3).step_by(4).copied().collect()
        };
        let (live, opened) = (alphas(d, art), alphas(resources, opened));
        assert_eq!(live.len(), opened.len());
        let changed = live.iter().zip(&opened).filter(|(a, b)| a.abs_diff(**b) > 32).count();
        (live.iter().filter(|a| **a == 255).count(), changed)
    }

    /// An envelope in a placed document stays live when its blend becomes the steps that it draws. It maps from the
    /// same box: a blend measures as its keys and its spine, and the step at the bend of the spine reaches past them.
    #[test]
    fn an_envelope_around_a_placed_bent_blend_keeps_its_box() {
        use craft_geom::{PathData, Point, SubPath};
        use vectorcraft_doc::{BlendSpacing, BlendSpec, EnvelopeKind};

        let badge = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::translate((27.0, 10.0)) });
        let keys = vec![square(1, Rect::new(7.0, 10.0, 13.0, 16.0)), Arc::new(badge)];
        let bent = [Point::new(10.0, 13.0), Point::new(20.0, 5.0), Point::new(30.0, 13.0)];
        let spine = Some(PathData::single(SubPath::polyline(&bent, false)));
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), spine, key_anchors: vec![0, 2], ..Default::default() };
        let blend = Node::new(NodeId(3), NodeKind::Blend { children: keys, spec: spec.into() });
        let arc = EnvelopeKind::Warp { style: "arc".into(), bend: 60.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(blend)],
            kind: Box::new(arc),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::default(),
        };
        let envelope = Node::new(NodeId(4), envelope);
        let before = live::envelope_source(&envelope).unwrap().bounds;
        let mut file = Document::new(40.0, 20.0);
        file.symbols.push(Symbol { name: "Badge".into(), art: square(10, Rect::new(0.0, 0.0, 6.0, 6.0)), dynamic: false });
        let mut d = Document::new(200.0, 200.0);
        let p = placed_file(&mut d, "opened-envelope", file, envelope);
        let art = Node::new(NodeId(100), NodeKind::PlacedDocument(Box::new(p)));
        d.insert(Some(d.layers[0].id), 0, art.clone()).unwrap();
        let d = d.with_placed_art().into_owned();

        let (resources, opened) = with_placed_art(&d, &art).unwrap();
        assert_eq!(left_in(&opened), 0);
        let (mut after, mut blends) = (vec![], 0);
        walk_with_masks(&opened, &mut |n| {
            after.extend(live::envelope_source(n).map(|source| source.bounds));
            blends += usize::from(matches!(n.kind, NodeKind::Blend { .. }));
        });
        assert_eq!((after.len(), blends), (1, 0), "the envelope is live, and its blend is art");
        for (got, had) in [(after[0].x0, before.x0), (after[0].y0, before.y0), (after[0].x1, before.x1), (after[0].y1, before.y1)] {
            assert!((got - had).abs() < 1e-6, "{before:?} became {:?}", after[0]);
        }
        let (covered, changed) = covered_pixels((&d, art), (&resources, opened));
        assert!(covered > 500, "the envelope draws: {covered} pixels");
        assert_eq!(changed, 0, "pixels that the opened art draws in another way");
    }

    /// Art past the drawing depth limit prevents opening the whole group.
    #[test]
    fn opening_placed_art_respects_the_drawing_depth_limit() {
        let (d, mut art) = placements(1);
        assert_eq!(with_placed_art(&d, &art).map(|(_, art)| left_in(&art)), Some(0));
        let mut nested = square(200, Rect::new(5.0, 5.0, 15.0, 15.0));
        for depth in 0..MAX_DRAWN_DEPTH {
            nested = Arc::new(Node::group(NodeId(201 + depth as u64), vec![nested]));
        }
        art.children_mut().unwrap().push(nested);
        assert!(with_placed_art(&d, &art).is_none());
    }

    /// The art of all placed documents counts toward one object limit. Past it, nothing is opened.
    #[test]
    fn placed_documents_share_the_object_limit() {
        let (d, one) = placements(1);
        // Without the group around it.
        let count = with_placed_art(&d, &one).unwrap().1.count_with_masks() as u64 - 1;
        assert!(count > 3, "the group of the three squares: {count}");
        let (d, two) = placements(2);
        let _restore = Restore(OBJECT_LIMIT.get());
        for (limit, opens) in [(2 * count, true), (2 * count - 1, false)] {
            OBJECT_LIMIT.set(limit);
            let opened = with_placed_art(&d, &two);
            assert_eq!(opened.map(|(_, art)| left_in(&art)), opens.then_some(0), "limit {limit}");
        }
    }

    /// The copies that a repeat makes count toward that limit too.
    #[test]
    fn the_copies_of_a_repeat_share_the_object_limit() {
        let (d, art) = placements(1);
        let repeat = Node::new(NodeId(80), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(art)], 8, None)));
        let _restore = Restore(OBJECT_LIMIT.get());
        for (limit, opens) in [(100_000, true), (20, false)] {
            OBJECT_LIMIT.set(limit);
            assert_eq!(with_placed_art(&d, &repeat).map(|(_, art)| left_in(&art)), opens.then_some(0), "limit {limit}");
        }
    }

    /// Art without a placed document stays as it is, and a placed document in a clipping path becomes the
    /// frame that it clips by.
    #[test]
    fn a_placed_clipping_path_becomes_its_frame() {
        let (d, art) = placements(1);
        let below = square(91, Rect::new(0.0, 0.0, 100.0, 100.0));
        assert!(with_placed_art(&d, &below).is_none(), "no placed document");
        let clip = art.children().unwrap()[0].clone();
        let mut clipped = Node::group(NodeId(92), vec![clip, below]);
        clipped.set_clips(true);
        let (_, opened) = with_placed_art(&d, &clipped).unwrap();
        assert_eq!(left_in(&opened), 0);
        let region = |n: &Node| craft_geom::Shape::bounding_box(&effects::clip_outline(n).unwrap().0);
        assert_eq!(region(&opened), region(&clipped));
        assert_eq!(region(&opened), Rect::new(0.0, 0.0, 40.0, 20.0), "the frame, not the squares");
    }

    /// An instance that mixes its stain with the placed art of its symbol keeps the symbol, whose colors have
    /// no ink of their own once mixed. One without a stain is opened.
    #[test]
    fn an_instance_that_mixes_its_paint_stays() {
        let (mut d, art) = placements(1);
        d.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(art), dynamic: false });
        for (stain, opens) in [(None, true), (Some(0.5), false)] {
            let mut n = Node::new(NodeId(93), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
            if let Some(opacity) = stain {
                n.appearance.items.push(AppearanceItem::Fill(FillLayer { opacity, ..FillLayer::new(Paint::solid(Color::BLACK)) }));
            }
            assert_eq!(with_placed_art(&d, &n).map(|(_, art)| left_in(&art)), opens.then_some(0), "{stain:?}");
        }
    }
}
